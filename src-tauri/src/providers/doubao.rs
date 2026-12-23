//! 豆包（Doubao / 豆包工作）适配器。
//!
//! 产品标识：`doubao`，客户端 `Doubao.exe`，数据目录 `%LOCALAPPDATA%\Doubao\User Data`。
//!
//! **能力（2026-12-17 重新接入自动签到，本地观察阶段）**：账号导入 + 签到状态 + 额度 + 自动签到。
//!
//! 历史坑：2026-11-27 纯 HTTP 领取只带旧参数信封、也没做 click 上报，被 HTTP 200 +
//! `code=710010702` 拒绝并下线代签。2026-12-17 复测发现：即使补齐新信封、`landing/report`
//! 与完整 Cookie，本机账号仍然 `710010702`；L0NE-6/DoubaoWork-Daily 2026-12-14 的更新也确认
//! `biz_params` 仍依赖官方活动页 SDK，并且**未签到时反复直接请求 `landing/checkin` 收到
//! 710010702 有概率吃掉当天额度且不可回滚**。
//!
//! 因此现在只通过本机 Edge/Chrome 无头模式打开官方活动页、让页面自己的 JS 点击签到，
//! 不再直接调用 `landing/checkin`；同一账号每天最多点击一次，未确认到账则回退为手动确认。
//!
//! 协议说明（综合开源方案与本机实测）：
//!   * **本机导入**：豆包桌面端（Chromium 147）对 `Cookies` SQLite 做了客户端级二次加密，
//!     但把当前所有已登录账号的明文 `uid:sessionid` 与昵称缓存在
//!     `%LOCALAPPDATA%\Doubao\User Data\Local State` → `saman.local_storage_app_for_web.enterprise`
//!     的 `x-tt-multi-sids` 与 `samantha-web-multi-user-profile-store.multiUserProfiles` 中。
//!     读取 `Local State` 不受客户端运行时的文件锁影响。
//!   * **内置登录窗导入**：在 CheckinBox 内打开独立隔离数据目录的 Tauri WebView 登录 `doubao.com`，
//!     登录后直接读取 `sessionid` / `sessionid_ss` 等认证 Cookie，并调用
//!     `POST /passport/account/info/v2/` 取权威 `user_id_str` 与真实昵称 `screen_name`。
//!   * **签到链路**：
//!     1. `POST /alice/user/launch` 取当前账号实际投放的活动组 `data.ug_campaign_info.campaign_group_code`；
//!     2. `POST /alice/ug/campaign/v3/detail/`（非 v3 组走 `/alice/ug/campaign/list/`）查询每日签到任务与状态；
//!     3. 未签时用本机 Edge/Chrome 无头模式加载 `https://www.doubao.com/pc/agent-explore`，
//!        注入账号 Cookie 后用真实鼠标事件点击页面上的「立即签到」按钮（由页面 SDK 生成签名参数）；
//!     4. 用详情与 `POST /alice/ug/campaign/quota/records/` 复核，确认真的到账才报成功。
//!   * **额度查询**：
//!     并行请求 `POST /alice/commerce/sale/subscription/quota/summary/` 与
//!     `POST /alice/commerce/sale/subscription/quota_balance/detail/`（`{"product_line":"membership"}`）；
//!     注意带 `agw-js-conv: str` 时上游会把 int64 序列化成字符串（如 `"200"`、`"1,200"`、`"<1"`）。
//!     优先解析 `quota_balance/detail/` 里的逐包未过期明细（按来源拆分组与批次），
//!     失败时回退 `quota/summary/` 的 `incentive_quota_section` / `quota_blance_usage`。

use anyhow::{anyhow, Result};
use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use crate::core::provider::{
    Account, AccountProfile, CheckinStatus, ClaimOutcome, ClaimState, CreditGroup, CreditItem,
    Provider, Quota,
};

const BASE_URL: &str = "https://www.doubao.com";
const DEFAULT_SCENE: &str = "pc_incentive_task_mvp_v3";
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/147.0.0.0 Safari/537.36 SamanthaDoubao/2.33.3";
const REFERER: &str = "https://www.doubao.com/pc/agent-explore";
const LAUNCH_QUERY: &str = "aid=1044603&real_aid=1044603&device_platform=web&version_code=20800&samantha_web=1&web_platform=desktop&doubao_device_platform=desktop&client_platform=pc_client&pkg_type=release_version&runtime=web&runtime_version=3.42.2&pc_version=2.33.3&doubao_pc_version=2.33.3&use-olympus-account=1&language=zh&region=CN&sys_region=CN";
/// 活动接口的客户端信封参数；缺了会被判 invalid param 或落到风控拒绝。
const DESKTOP_QUERY: &str = "version_code=20800&language=zh&device_platform=web&doubao_device_platform=web&aid=497858&real_aid=497858&pkg_type=release_version&pc_version=2.33.3&doubao_pc_version=5.76.11&region=CN&sys_region=CN&samantha_web=1&web_platform=desktop&use-olympus-account=1&runtime_version=5.76.11&runtime=web&web_tab_id=0";
const DETAIL_PATH_V3: &str = "/alice/ug/campaign/v3/detail/";
const DETAIL_PATH_LIST: &str = "/alice/ug/campaign/list/";
const RECORDS_PATH: &str = "/alice/ug/campaign/quota/records/";
const QUOTA_SUMMARY_PATH: &str = "/alice/commerce/sale/subscription/quota/summary/";
const QUOTA_DETAIL_PATH: &str = "/alice/commerce/sale/subscription/quota_balance/detail/";

/// 认证失效业务码（会话已过期或被吊销）
const CODE_AUTH_EXPIRED: i64 = 710012001;
/// 风控验证码业务码
const CODE_RATE_LIMIT: i64 = 710022004;
/// 平台侧灰度/风控/时段临时拒绝签到（接口和登录态本身正常）
const CODE_SIGNIN_CLOSED: i64 = 710010702;

pub const LOGIN_WINDOW_URL: &str = "https://www.doubao.com/chat/";

const SIGNIN_CLOSED_MESSAGE: &str =
    "豆包平台暂时拒绝签到（710010702，可能是灰度/风控/时段限制），稍后重试";

// ---------------------------------------------------------------------------
// 数值解析（兼容 agw-js-conv: str 的字符串数值与常规 JSON 数字）
// ---------------------------------------------------------------------------

fn json_f64(v: &Value) -> Option<f64> {
    if let Some(n) = v.as_f64() {
        return n.is_finite().then_some(n);
    }
    if let Some(i) = v.as_i64() {
        return Some(i as f64);
    }
    if let Some(u) = v.as_u64() {
        return Some(u as f64);
    }
    // 豆包额度接口在数值较大时会用千分位字符串（实测 `"1,200"`），
    // 直接 parse 会失败并被当成 0，导致「剩余 0 / 累计发放正确」的假象。
    v.as_str()
        .map(|s| {
            s.trim()
                .chars()
                .filter(|c| *c != ',' && *c != '，' && !c.is_whitespace())
                .collect::<String>()
        })
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|n| n.is_finite())
}

fn json_i64(v: &Value) -> Option<i64> {
    if let Some(i) = v.as_i64() {
        return Some(i);
    }
    if let Some(u) = v.as_u64() {
        return i64::try_from(u).ok();
    }
    if let Some(s) = v.as_str() {
        if let Ok(i) = s.trim().parse::<i64>() {
            return Some(i);
        }
    }
    json_f64(v).map(|n| n.round() as i64)
}

fn normalize_ms(raw: i64) -> i64 {
    if raw <= 0 {
        0
    } else if raw < 1_000_000_000_000 {
        raw * 1000
    } else {
        raw
    }
}

// ---------------------------------------------------------------------------
// Local State 读取（本机导入：多账号 sessionid + 真实昵称）
// ---------------------------------------------------------------------------

/// 客户端 userData 目录。
///
/// 布局跟着平台走：Windows `%LOCALAPPDATA%\Doubao\User Data`；
/// macOS 是 `~/Library/Application Support/Doubao`（**没有** `User Data` 这一层，
/// `Local State` 直接躺在应用目录里）。两处都探，谁在就用谁。
pub fn user_data_dir() -> Option<PathBuf> {
    let root = crate::core::platform::appdata::local()?.join("Doubao");
    let with_user_data = root.join("User Data");
    if with_user_data.is_dir() {
        return Some(with_user_data);
    }
    root.is_dir().then_some(root)
}

fn local_state_path() -> Option<PathBuf> {
    user_data_dir().map(|d| d.join("Local State"))
}

/// URL 百分比解码（处理 `%XX`，零额外依赖）。
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let h1 = (bytes[i + 1] as char).to_digit(16);
            let h2 = (bytes[i + 2] as char).to_digit(16);
            if let (Some(a), Some(b)) = (h1, h2) {
                out.push(((a << 4) | b) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 从 `Local State` JSON 中提取 `x-tt-multi-sids`（`uid -> sessionid` 映射）。
pub fn parse_multi_sids_from_local_state(raw: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Ok(data) = serde_json::from_str::<Value>(raw) else {
        return out;
    };
    let Some(ent) = data
        .get("saman")
        .and_then(|s| s.get("local_storage_app_for_web"))
        .and_then(|s| s.get("enterprise"))
        .and_then(Value::as_str)
    else {
        return out;
    };
    let encoded_owned;
    let encoded = if let Ok(ent_json) = serde_json::from_str::<Value>(ent) {
        if let Some(v) = ent_json.get("x-tt-multi-sids").and_then(Value::as_str) {
            encoded_owned = v.to_string();
            encoded_owned.as_str()
        } else {
            return out;
        }
    } else {
        let marker = "x-tt-multi-sids\":\"";
        let Some(idx) = ent.find(marker) else {
            return out;
        };
        let after = &ent[(idx + marker.len()).min(ent.len())..];
        after.split('"').next().unwrap_or("")
    };
    let decoded = percent_decode(encoded);
    for pair in decoded.split('|') {
        if let Some((uid, sid)) = pair.split_once(':') {
            let uid = uid.trim();
            let sid = sid.trim();
            if !uid.is_empty() && uid.bytes().all(|b| b.is_ascii_digit()) && !sid.is_empty() {
                out.insert(uid.to_string(), sid.to_string());
            }
        }
    }
    out
}

/// 从 `Local State` 的 `samantha-web-multi-user-profile-store` 读取 `entity_id -> 昵称`。
pub fn parse_local_nicknames_from_local_state(raw: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Ok(data) = serde_json::from_str::<Value>(raw) else {
        return out;
    };
    let Some(ent) = data
        .get("saman")
        .and_then(|s| s.get("local_storage_app_for_web"))
        .and_then(|s| s.get("enterprise"))
        .and_then(Value::as_str)
    else {
        return out;
    };
    let Ok(ent_json) = serde_json::from_str::<Value>(ent) else {
        return out;
    };
    let Some(profiles) = ent_json
        .get("samantha-web-multi-user-profile-store")
        .and_then(|s| s.get("multiUserProfiles"))
        .and_then(Value::as_array)
    else {
        return out;
    };
    for p in profiles {
        let uid = p
            .get("entity_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let nick = p
            .get("nickname")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                p.get("user_name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            });
        if let (Some(u), Some(n)) = (uid, nick) {
            out.insert(u.to_string(), n.to_string());
        }
    }
    out
}

fn read_local_state(path: &Path) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return (BTreeMap::new(), BTreeMap::new());
    };
    (
        parse_multi_sids_from_local_state(&raw),
        parse_local_nicknames_from_local_state(&raw),
    )
}

fn format_account_label(uid: &str) -> String {
    let tail: String = uid
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if tail.is_empty() {
        "豆包账号".to_string()
    } else {
        format!("豆包 {tail}")
    }
}

/// 从凭据 JSON 组装 Cookie 头。
pub(crate) fn cookie_header_from_cred(cred: &Value) -> Result<String> {
    if let Some(cookie) = cred.get("cookie").and_then(Value::as_str) {
        let trimmed = cookie.trim();
        if !trimmed.is_empty()
            && (trimmed.contains("sessionid=") || trimmed.contains("sessionid_ss="))
        {
            return Ok(trimmed.to_string());
        }
    }
    if let Some(sid) = cred.get("sessionid").and_then(Value::as_str) {
        let sid = sid.trim();
        if !sid.is_empty() {
            return Ok(format!("sessionid={sid}; sessionid_ss={sid}"));
        }
    }
    Err(anyhow!("豆包凭据缺少 sessionid，请重新导入或登录"))
}

/// 由一组 Cookie（如 WebView 登录窗读取结果）构造 `(Account, Value)`。
pub fn build_account_from_cookies(
    cookies: &[(String, String)],
    uid_hint: Option<&str>,
    label_hint: Option<&str>,
    origin: &str,
) -> Result<(Account, Value)> {
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in cookies {
        let k = k.trim();
        let v = v.trim();
        if !k.is_empty() && !v.is_empty() {
            map.insert(k.to_string(), v.to_string());
        }
    }
    let sid = map
        .get("sessionid")
        .or_else(|| map.get("sessionid_ss"))
        .cloned()
        .ok_or_else(|| anyhow!("未读取到豆包登录态 Cookie（sessionid）"))?;
    map.entry("sessionid".to_string())
        .or_insert_with(|| sid.clone());
    map.entry("sessionid_ss".to_string())
        .or_insert_with(|| sid.clone());

    let cookie_str = map
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ");

    let id = uid_hint
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| map.get("uid_tt").cloned())
        .or_else(|| map.get("uid_tt_ss").cloned())
        .unwrap_or_else(|| {
            use sha2::{Digest, Sha256};
            let digest = Sha256::digest(sid.as_bytes());
            format!("db_{:x}", digest)[..15].to_string()
        });

    let label = label_hint
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format_account_label(&id));

    let now = chrono::Utc::now().timestamp();
    let account = Account {
        id: id.clone(),
        provider: "doubao".to_string(),
        label,
        created_at: now,
        last_used: None,
        origin: origin.to_string(),
    };
    let cred = json!({
        "uid": id,
        "sessionid": sid,
        "cookie": cookie_str,
    });
    Ok((account, cred))
}

// ---------------------------------------------------------------------------
// 响应解析辅助
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct DailyTaskInfo {
    checked_in_today: bool,
    points: i64,
    streak_days: i32,
}

fn find_daily_task(detail: &Value) -> Option<DailyTaskInfo> {
    let data = detail.get("data").filter(|d| d.is_object())?;

    let tasks = data.get("tasks").and_then(Value::as_array)?;
    for t in tasks {
        let is_daily = t.get("task_kind").and_then(Value::as_str) == Some("daily_signin")
            || t.get("daily_checkin").and_then(Value::as_object).is_some();
        if !is_daily {
            continue;
        }
        let dc = t.get("daily_checkin").and_then(Value::as_object);
        let checked = dc
            .and_then(|d| d.get("checked_in_today"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let streak = dc
            .and_then(|d| d.get("continuous_days"))
            .and_then(json_i64)
            .unwrap_or(0) as i32;
        let points = dc
            .and_then(|d| d.get("reward"))
            .and_then(|r| r.get("reward_amount"))
            .and_then(json_i64)
            .or_else(|| {
                t.get("reward_summaries")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .and_then(|r| r.get("reward_amount"))
                    .and_then(json_i64)
            })
            .unwrap_or(0);
        return Some(DailyTaskInfo {
            checked_in_today: checked,
            points,
            streak_days: streak,
        });
    }
    None
}

fn resp_code(raw: &Value) -> Option<i64> {
    raw.get("code").and_then(json_i64)
}

fn resp_msg(raw: &Value) -> String {
    raw.get("message")
        .or_else(|| raw.get("msg"))
        .or_else(|| raw.get("error_detail").and_then(|d| d.get("message")))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

fn check_response_error(path: &str, status: u16, raw: &Value) -> Result<()> {
    let code = resp_code(raw);
    let msg = resp_msg(raw);
    let ok_code =
        matches!(code, None | Some(0)) || (code == Some(200) && path.starts_with("/alice/ug/"));
    if (200..300).contains(&status) && ok_code {
        return Ok(());
    }
    if status == 401
        || code == Some(CODE_AUTH_EXPIRED)
        || msg.to_ascii_lowercase().contains("not logged in")
    {
        return Err(anyhow!("豆包登录态已失效（HTTP 401），请重新导入或登录"));
    }
    if status == 429 || code == Some(CODE_RATE_LIMIT) {
        return Err(anyhow!("豆包触发风控或限流，请在豆包客户端验证后再试"));
    }
    if code == Some(CODE_SIGNIN_CLOSED) {
        return Err(anyhow!("{SIGNIN_CLOSED_MESSAGE}"));
    }
    let detail = if msg.is_empty() {
        format!("HTTP {status} / code={}", code.unwrap_or(-1))
    } else {
        format!("{msg}（code={}）", code.unwrap_or(-1))
    };
    Err(anyhow!("豆包接口错误：{detail}"))
}

/// 北京时间当天 0 点的毫秒时间戳（豆包签到按 +8 重置）。
fn cn_day_start_ms() -> i64 {
    let offset = chrono::FixedOffset::east_opt(8 * 3600).expect("+8 时区");
    let now = chrono::Utc::now().with_timezone(&offset);
    now.date_naive()
        .and_hms_opt(0, 0, 0)
        .expect("零点")
        .and_local_timezone(offset)
        .single()
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(0)
}

/// 额度流水里是否有今天的 `daily_signin` 入账记录，有则返回奖励额度。
fn today_signin_record_amount(records: &Value) -> Option<i64> {
    let start = cn_day_start_ms();
    let end = start + 86_400_000;
    let list = records
        .get("data")
        .and_then(|d| d.get("records"))
        .or_else(|| records.get("records"))
        .and_then(Value::as_array)?;
    for rec in list {
        if rec.get("task_code").and_then(Value::as_str) != Some("daily_signin") {
            continue;
        }
        let ts = rec
            .get("create_time_ms")
            .and_then(json_i64)
            .unwrap_or(0);
        if ts >= start && ts < end {
            return Some(rec.get("amount").and_then(json_i64).unwrap_or(0));
        }
    }
    None
}

fn parse_quota_summary(summary: &Value, detail: Option<&Value>) -> Quota {
    let data = summary.get("data").filter(|d| d.is_object());
    let detail_data = detail.and_then(|d| d.get("data")).filter(|d| d.is_object());
    let mut remaining = detail_data
        .and_then(|d| d.get("total_remaining_amount"))
        .and_then(json_f64)
        .or_else(|| {
            data.and_then(|d| d.get("quota_remaining_amount"))
                .and_then(json_f64)
        })
        .unwrap_or(0.0);

    let sub_name = data
        .and_then(|d| d.get("current_subscription"))
        .and_then(|s| s.get("display"))
        .and_then(|disp| {
            disp.get("short_name")
                .or_else(|| disp.get("product_name"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            data.and_then(|d| d.get("membership_display_name"))
                .and_then(Value::as_str)
        })
        .unwrap_or("");

    let mut credit_groups = Vec::new();
    let mut items = Vec::new();
    let mut granted_sum = 0.0_f64;
    let mut used_sum = 0.0_f64;
    let mut detail_remaining_sum = 0.0_f64;
    let mut used_detail_items = false;

    // 1) 优先从 quota_balance/detail/ 解析逐包未过期明细（每笔活动赠送 / 每日签到 / 套餐包
    //    各自独立的 total_amount / used_amount / end_time，避免把多笔混成一条汇总）。
    if let Some(groups) = detail_data
        .and_then(|d| d.get("groups"))
        .and_then(Value::as_array)
    {
        // 按 (category, display_name) 保持出现顺序聚合成积分分组，避免把「活动赠送额度」与
        // 「每日签到赠送」混到同一张分组卡。
        struct GroupBucket {
            kind: String,
            name: String,
            total: f64,
            used: f64,
            remaining: f64,
            count: i64,
            earliest_live_ms: i64,
            earliest_any_ms: i64,
            uses_expiry: bool,
        }
        let mut buckets: Vec<GroupBucket> = Vec::new();
        let mut key_to_idx: BTreeMap<(i64, String), usize> = BTreeMap::new();

        for group in groups {
            let group_cat = group.get("category").and_then(json_i64).unwrap_or(3);
            let group_title = group
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("活动赠送额度");
            let Some(group_items) = group.get("items").and_then(Value::as_array) else {
                continue;
            };
            for row in group_items {
                let total = row.get("total_amount").and_then(json_f64).unwrap_or(0.0);
                // 上游极小消耗会返回 "<1"，按 0 计以与 total_remaining_amount 保持整数一致。
                let used = row.get("used_amount").and_then(json_f64).unwrap_or(0.0);
                let rem = (total - used).max(0.0);
                if total <= 0.0 && rem <= 0.0 {
                    continue;
                }
                let cat = row.get("category").and_then(json_i64).unwrap_or(group_cat);
                let name = row
                    .get("display_name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(group_title)
                    .to_string();
                let time_type = row.get("time_type").and_then(json_i64).unwrap_or(2);
                let uses_expiry = time_type != 1;
                let end_ms = row
                    .get("end_time")
                    .and_then(json_i64)
                    .map(normalize_ms)
                    .unwrap_or(0);
                let start_ms = row
                    .get("start_time")
                    .and_then(json_i64)
                    .map(normalize_ms)
                    .unwrap_or(0);

                let key = (cat, name.clone());
                let bucket_idx = if let Some(&idx) = key_to_idx.get(&key) {
                    idx
                } else {
                    let idx = buckets.len();
                    let kind = format!("doubao_{cat}_{idx}");
                    buckets.push(GroupBucket {
                        kind,
                        name: name.clone(),
                        total: 0.0,
                        used: 0.0,
                        remaining: 0.0,
                        count: 0,
                        earliest_live_ms: 0,
                        earliest_any_ms: 0,
                        uses_expiry,
                    });
                    key_to_idx.insert(key, idx);
                    idx
                };

                let bucket = &mut buckets[bucket_idx];
                bucket.total += total;
                bucket.used += used;
                bucket.remaining += rem;
                bucket.count += 1;
                if end_ms > 0 {
                    if bucket.earliest_any_ms == 0 || end_ms < bucket.earliest_any_ms {
                        bucket.earliest_any_ms = end_ms;
                    }
                    if rem > 0.0
                        && (bucket.earliest_live_ms == 0 || end_ms < bucket.earliest_live_ms)
                    {
                        bucket.earliest_live_ms = end_ms;
                    }
                }

                let kind = bucket.kind.clone();
                granted_sum += total;
                used_sum += used;
                detail_remaining_sum += rem;
                items.push(CreditItem {
                    credit_type: kind,
                    granted: total,
                    consumed: used,
                    remaining: rem,
                    granted_at_ms: start_ms,
                    expire_at_ms: if uses_expiry { end_ms } else { 0 },
                    package_name: name,
                    refresh_at_ms: if uses_expiry { 0 } else { end_ms },
                });
            }
        }

        if !items.is_empty() {
            used_detail_items = true;
            // 按最近到期/刷新时间升序排列，与官网可用额度页顺序一致。
            items.sort_by_key(|it| {
                let ts = if it.expire_at_ms > 0 {
                    it.expire_at_ms
                } else {
                    it.refresh_at_ms
                };
                (ts == 0, ts)
            });
            for b in buckets {
                let time_ms = if b.earliest_live_ms > 0 {
                    b.earliest_live_ms
                } else {
                    b.earliest_any_ms
                };
                credit_groups.push(CreditGroup {
                    kind: b.kind,
                    name: b.name,
                    total: b.total,
                    used: b.used,
                    remaining: b.remaining,
                    count: b.count,
                    time_ms,
                    uses_expiry: b.uses_expiry && time_ms > 0,
                });
            }
        }
    }

    // 2) 回退：若 detail 接口未返回明细，使用 summary 的 incentive_quota_section 与 quota_blance_usage。
    if !used_detail_items {
        if let Some(groups) = data
            .and_then(|d| d.get("incentive_quota_section"))
            .and_then(|w| w.get("window_limit_groups"))
            .and_then(Value::as_array)
        {
            for group in groups {
                let gname = group
                    .get("feature_group_name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("活动赠送额度");
                let gkind = group
                    .get("feature_group")
                    .and_then(Value::as_str)
                    .unwrap_or("incentive");
                for (idx, w) in group
                    .get("window_limits")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    let total = w.get("total_amount").and_then(json_f64).unwrap_or(0.0);
                    let used = w.get("used_amount").and_then(json_f64).unwrap_or(0.0);
                    let rem = (total - used).max(0.0);
                    if total <= 0.0 && rem <= 0.0 {
                        continue;
                    }
                    let start_ms = w.get("start_time").and_then(json_i64).map(normalize_ms).unwrap_or(0);
                    let end_ms = w.get("end_time").and_then(json_i64).map(normalize_ms).unwrap_or(0);
                    granted_sum += total;
                    used_sum += used;
                    detail_remaining_sum += rem;
                    credit_groups.push(CreditGroup {
                        kind: format!("{gkind}_{idx}"),
                        name: gname.to_string(),
                        total,
                        used,
                        remaining: rem,
                        count: 1,
                        time_ms: end_ms,
                        uses_expiry: end_ms > 0,
                    });
                    items.push(CreditItem {
                        credit_type: "free".to_string(),
                        granted: total,
                        consumed: used,
                        remaining: rem,
                        granted_at_ms: start_ms,
                        expire_at_ms: end_ms,
                        package_name: gname.to_string(),
                        refresh_at_ms: 0,
                    });
                }
            }
        }

        // 汇总余额明细（quota_blance_usage，上游字段拼写就是 blance）
        if let Some(usages) = data
            .and_then(|d| d.get("quota_blance_usage"))
            .or_else(|| data.and_then(|d| d.get("quota_balance_usage")))
            .and_then(Value::as_array)
        {
            let mut usage_total = 0.0_f64;
            let mut usage_used = 0.0_f64;
            for row in usages {
                usage_total += row.get("total_amount").and_then(json_f64).unwrap_or(0.0);
                usage_used += row.get("used_amount").and_then(json_f64).unwrap_or(0.0);
            }
            if usage_total > granted_sum {
                granted_sum = usage_total;
            }
            if usage_used > used_sum {
                used_sum = usage_used;
            }
            if remaining <= 0.0 && usage_total > usage_used {
                remaining = (usage_total - usage_used).max(0.0);
            }
        }
    }

    // 3) 订阅周期窗口（window_limit_section：按使用百分比展示）
    //    仅在逐包明细缺失时兜底：detail 已包含套餐与赠送分组（含精确金额），
    //    再叠加 window_limit_section 会重复展示套餐额度（例如 monthly_quota / 窗口 4）。
    if !used_detail_items {
        if let Some(groups) = data
            .and_then(|d| d.get("window_limit_section"))
            .and_then(|w| w.get("window_limit_groups"))
            .and_then(Value::as_array)
        {
            for group in groups {
                let gname = group
                    .get("feature_group_name")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                for w in group
                    .get("window_limits")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let Some(used_pct) = w.get("used_percent").and_then(json_f64) else {
                        continue;
                    };
                    let wt = w.get("window_type").and_then(json_i64).unwrap_or(0);
                    let label = match wt {
                        1 => "当前时段".to_string(),
                        2 => "近 7 天".to_string(),
                        4 => "月度额度".to_string(),
                        _ if !gname.is_empty() => format!("{gname}·窗口{wt}"),
                        _ => format!("窗口 {wt}"),
                    };
                    let end_ms = w
                        .get("end_time")
                        .and_then(json_i64)
                        .map(normalize_ms)
                        .unwrap_or(0);
                    let clamped_used = used_pct.clamp(0.0, 100.0);
                    credit_groups.push(CreditGroup {
                        kind: format!("window_{wt}"),
                        name: label,
                        total: 100.0,
                        used: clamped_used,
                        remaining: (100.0 - clamped_used).max(0.0),
                        count: 1,
                        time_ms: end_ms,
                        uses_expiry: false,
                    });
                }
            }
        }
    }

    // 顶层 remaining 缺失或为 0（例如刚领取活动额度后），但明细/分组里仍有剩余时兜底。
    if detail_remaining_sum > remaining {
        remaining = detail_remaining_sum;
    }

    // 仅以当前有效积分包口径计算总额与已用，避免把活动历史累计（含已过期额度）混进来导致
    // `剩余 + 已用 != 总额` 与消耗百分比失真（见 Issue #12）。
    let granted = granted_sum.max(remaining + used_sum).max(remaining);
    let consumed = if used_sum > 0.0 {
        used_sum
    } else {
        (granted - remaining).max(0.0)
    };
    let message = if !sub_name.is_empty() {
        format!("当前套餐：{sub_name}")
    } else {
        String::new()
    };

    Quota {
        total_granted: granted,
        total_consumed: consumed,
        total_remaining: remaining,
        items,
        message,
        expiring_amount: 0.0,
        refresh_at_ms: 0,
        credit_groups,
    }
}

/// 从 `POST /passport/account/info/v2/` 响应中提取 `(uid, nickname, avatar)`。
fn parse_passport_info(raw: &Value) -> (Option<String>, Option<String>, Option<String>) {
    let Some(data) = raw.get("data").filter(|d| d.is_object()) else {
        return (None, None, None);
    };
    let uid = data
        .get("user_id_str")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| data.get("user_id").and_then(json_i64).filter(|&i| i > 0).map(|i| i.to_string()));
    let name = data
        .get("screen_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            data.get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .map(str::to_string);
    let avatar = data
        .get("avatar_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    (uid, name, avatar)
}

// ---------------------------------------------------------------------------
// Provider 实现
// ---------------------------------------------------------------------------

/// 串行化点击尝试记录的读写，避免多账号并发签到互相覆盖。
static DOUBAO_CLICK_ATTEMPTS_LOCK: Mutex<()> = Mutex::new(());

fn click_attempts_file() -> PathBuf {
    crate::core::paths::data_dir().join("doubao_click_attempts.json")
}

fn load_click_attempts(path: &Path) -> BTreeMap<String, String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn cn_today_key() -> String {
    let offset = chrono::FixedOffset::east_opt(8 * 3600).expect("+8 时区");
    chrono::Utc::now()
        .with_timezone(&offset)
        .format("%Y-%m-%d")
        .to_string()
}

fn click_attempted_today(account_id: &str, today: &str) -> bool {
    let _guard = DOUBAO_CLICK_ATTEMPTS_LOCK.lock().unwrap();
    load_click_attempts(&click_attempts_file())
        .get(account_id)
        .map(|date| date == today)
        .unwrap_or(false)
}

fn mark_click_attempted_at(path: &Path, account_id: &str, today: &str) {
    let mut attempts = load_click_attempts(path);
    if attempts.get(account_id).map(String::as_str) == Some(today) {
        return;
    }
    attempts.insert(account_id.to_string(), today.to_string());
    if let Ok(text) = serde_json::to_string_pretty(&attempts) {
        let _ = crate::core::paths::atomic_write(path, text.as_bytes());
    }
}

fn mark_click_attempted(account_id: &str, today: &str) {
    let _guard = DOUBAO_CLICK_ATTEMPTS_LOCK.lock().unwrap();
    mark_click_attempted_at(&click_attempts_file(), account_id, today);
}

fn find_system_browser() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    {
        for var in ["PROGRAMFILES(X86)", "PROGRAMFILES", "LOCALAPPDATA"] {
            if let Ok(root) = std::env::var(var) {
                let root = PathBuf::from(root);
                candidates.push(
                    root.join("Microsoft")
                        .join("Edge")
                        .join("Application")
                        .join("msedge.exe"),
                );
                candidates.push(
                    root.join("Google")
                        .join("Chrome")
                        .join("Application")
                        .join("chrome.exe"),
                );
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        candidates.push(PathBuf::from(
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        ));
        candidates.push(PathBuf::from(
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        ));
        candidates.push(PathBuf::from(
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
        ));
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn free_local_port() -> Result<u16> {
    let listener =
        std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(|e| anyhow!("取本地空闲端口失败：{e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| anyhow!("读取本地端口失败：{e}"))?
        .port();
    drop(listener);
    Ok(port)
}

fn terminate_browser(child: &mut std::process::Child) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = std::process::Command::new("taskkill");
        cmd.args(["/PID", &child.id().to_string(), "/T", "/F"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(0x0800_0000);
        let _ = cmd.status();
    }
    #[cfg(not(windows))]
    {
        let _ = child.kill();
    }
    let _ = child.wait();
}

fn spawn_headless_browser(exe: &Path, profile: &Path, port: u16) -> Result<std::process::Child> {
    let mut cmd = std::process::Command::new(exe);
    cmd.args([
        "--headless=new",
        &format!("--remote-debugging-port={port}"),
        &format!("--user-data-dir={}", profile.display()),
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-gpu",
        "--window-size=1280,900",
        &format!("--user-agent={UA}"),
        "about:blank",
    ])
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.spawn().map_err(|e| anyhow!("启动无头浏览器失败：{e}"))
}

struct CdpClient {
    ws: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    next_id: u64,
}

impl CdpClient {
    async fn connect(ws_url: &str) -> Result<Self> {
        let (ws, _) = tokio_tungstenite::connect_async(ws_url)
            .await
            .map_err(|e| anyhow!("连接无头浏览器调试端口失败：{e}"))?;
        Ok(Self { ws, next_id: 0 })
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next_id += 1;
        let id = self.next_id;
        let payload = json!({ "id": id, "method": method, "params": params }).to_string();
        self.ws
            .send(tokio_tungstenite::tungstenite::Message::Text(payload.into()))
            .await
            .map_err(|e| anyhow!("发送无头浏览器指令失败：{e}"))?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let remain = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remain.is_zero() {
                return Err(anyhow!("等待无头浏览器响应超时（{method}）"));
            }
            let next = tokio::time::timeout(remain, self.ws.next())
                .await
                .map_err(|_| anyhow!("等待无头浏览器响应超时（{method}）"))?;
            let Some(msg) = next else {
                return Err(anyhow!("无头浏览器连接已断开"));
            };
            let msg = msg.map_err(|e| anyhow!("无头浏览器通信失败：{e}"))?;
            let text = match msg {
                tokio_tungstenite::tungstenite::Message::Text(t) => t.to_string(),
                tokio_tungstenite::tungstenite::Message::Binary(b) => {
                    String::from_utf8_lossy(&b).into_owned()
                }
                tokio_tungstenite::tungstenite::Message::Close(_) => {
                    return Err(anyhow!("无头浏览器连接已关闭"))
                }
                _ => continue,
            };
            let Ok(val) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            if val.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(err) = val.get("error") {
                return Err(anyhow!("无头浏览器操作失败（{method}）：{err}"));
            }
            return Ok(val.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    async fn eval(&mut self, expr: &str) -> Result<Value> {
        let res = self
            .call(
                "Runtime.evaluate",
                json!({ "expression": expr, "returnByValue": true, "awaitPromise": true }),
            )
            .await?;
        if let Some(exc) = res.get("exceptionDetails") {
            return Err(anyhow!("页面脚本执行失败：{exc}"));
        }
        Ok(res
            .get("result")
            .and_then(|r| r.get("value"))
            .cloned()
            .unwrap_or(Value::Null))
    }

    async fn eval_text(&mut self, expr: &str) -> String {
        self.eval(expr)
            .await
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default()
    }
}

async fn wait_devtools_ws(port: u16) -> Result<String> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap_or_default();
    for _ in 0..80 {
        if let Ok(resp) = client
            .get(format!("http://127.0.0.1:{port}/json/list"))
            .send()
            .await
        {
            if let Ok(v) = resp.json::<Value>().await {
                if let Some(items) = v.as_array() {
                    for item in items {
                        if item.get("type").and_then(Value::as_str) == Some("page") {
                            if let Some(ws) = item.get("webSocketDebuggerUrl").and_then(Value::as_str)
                            {
                                return Ok(ws.to_string());
                            }
                        }
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Err(anyhow!("等待无头浏览器调试端口超时"))
}

fn parse_cookie_header(cookie: &str) -> Vec<(String, String)> {
    cookie
        .split(';')
        .filter_map(|part| {
            let (k, v) = part.split_once('=')?;
            let k = k.trim();
            let v = v.trim();
            if k.is_empty() || v.is_empty() {
                None
            } else {
                Some((k.to_string(), v.to_string()))
            }
        })
        .collect()
}

pub struct DoubaoProvider {
    http: reqwest::Client,
}

impl DoubaoProvider {
    pub fn new() -> Self {
        // 国内域名直连，避免系统代理导致 TLS 握手超时（与 DoubaoWork-Daily trust_env=False 一致）
        let http = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { http }
    }

    async fn post_raw(
        &self,
        path: &str,
        query: &str,
        cookie: &str,
        body: &Value,
    ) -> Result<(u16, Value)> {
        let url = format!("{BASE_URL}{path}?{query}");
        let resp = self
            .http
            .post(&url)
            .header("Cookie", cookie)
            .header("User-Agent", UA)
            .header("Referer", REFERER)
            .header("Origin", BASE_URL)
            .header("Accept", "application/json, text/plain, */*")
            .header("Content-Type", "application/json")
            .header("agw-js-conv", "str")
            .json(body)
            .send()
            .await
            .map_err(|e| anyhow!("请求豆包接口失败：{e}"))?;

        let status = resp.status().as_u16();
        let text = resp
            .text()
            .await
            .map_err(|e| anyhow!("读取豆包响应失败：{e}"))?;
        if status == 401 {
            return Err(anyhow!("豆包登录态已失效（HTTP 401），请重新导入或登录"));
        }
        if status == 429 {
            return Err(anyhow!("豆包触发风控或限流，请在豆包客户端验证后再试"));
        }
        let raw: Value = serde_json::from_str(&text)
            .map_err(|_| anyhow!("豆包接口未返回有效 JSON（HTTP {status}）"))?;
        Ok((status, raw))
    }

    async fn post_json(
        &self,
        path: &str,
        query: &str,
        cookie: &str,
        body: &Value,
    ) -> Result<Value> {
        let (status, raw) = self.post_raw(path, query, cookie, body).await?;
        check_response_error(path, status, &raw)?;
        Ok(raw)
    }

    /// 调 `/passport/account/info/v2/` 取权威 `user_id_str`、昵称与头像。
    async fn fetch_passport_profile(
        &self,
        cookie: &str,
    ) -> Result<(Option<String>, Option<String>, Option<String>)> {
        let raw = self
            .post_json("/passport/account/info/v2/", DESKTOP_QUERY, cookie, &json!({}))
            .await?;
        Ok(parse_passport_info(&raw))
    }

    /// 调 `/alice/user/launch` 取投放的活动组代码与 `sec_user_id`。
    async fn fetch_launch(&self, cookie: &str) -> Result<(Option<String>, Option<String>)> {
        let raw = self
            .post_json("/alice/user/launch", LAUNCH_QUERY, cookie, &json!({}))
            .await?;
        let data = raw.get("data");
        let group = data
            .and_then(|d| d.get("ug_campaign_info"))
            .and_then(|u| u.get("campaign_group_code"))
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string());
        let sec_uid = data
            .and_then(|d| d.get("sec_user_id"))
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        Ok((group, sec_uid))
    }

    async fn fetch_campaign_detail(&self, cookie: &str, group: &str) -> Result<Value> {
        let path = if group == DEFAULT_SCENE {
            DETAIL_PATH_V3
        } else {
            DETAIL_PATH_LIST
        };
        self.post_json(
            path,
            DESKTOP_QUERY,
            cookie,
            &json!({ "campaign_group_code": group }),
        )
        .await
    }

    async fn resolve_campaign_group(&self, cookie: &str) -> String {
        match self.fetch_launch(cookie).await {
            Ok((Some(g), _)) if !g.trim().is_empty() => g,
            _ => DEFAULT_SCENE.to_string(),
        }
    }

    async fn fetch_campaign_records(&self, cookie: &str) -> Result<Value> {
        self.post_json(
            RECORDS_PATH,
            DESKTOP_QUERY,
            cookie,
            &json!({ "page_size": 100 }),
        )
        .await
    }

    /// 用详情 + 额度流水复核今天是否真的签到成功，返回 `(已签, 到账额度)`。
    async fn verify_claimed_today(&self, cookie: &str, group: &str) -> (bool, i64) {
        if let Ok(detail) = self.fetch_campaign_detail(cookie, group).await {
            if let Some(task) = find_daily_task(&detail) {
                if task.checked_in_today {
                    return (true, task.points);
                }
            }
        }
        if let Ok(records) = self.fetch_campaign_records(cookie).await {
            if let Some(amount) = today_signin_record_amount(&records) {
                return (true, amount);
            }
        }
        (false, 0)
    }

    /// 用系统 Edge/Chrome 无头模式打开豆包官方活动页，走页面自己的 SDK 点击签到。
    async fn browser_claim(
        &self,
        account: &Account,
        cred: &Value,
    ) -> Result<ClaimOutcome> {
        let cookie = cookie_header_from_cred(cred)?;
        let group = self.resolve_campaign_group(&cookie).await;

        // 先查详情：已签直接返回，绝不重复点击
        if let Ok(detail) = self.fetch_campaign_detail(&cookie, &group).await {
            if let Some(task) = find_daily_task(&detail) {
                if task.checked_in_today {
                    return Ok(ClaimOutcome::already(task.points, "今日已签到"));
                }
            } else {
                return Ok(ClaimOutcome::failed("当前账号未投放每日签到活动"));
            }
        }

        let today = cn_today_key();
        if click_attempted_today(&account.id, &today) {
            return Ok(ClaimOutcome::failed(
                "今日已尝试过豆包自动签到但未确认到账；为避免重复触发平台限制，今天不再重复点击，请稍后刷新或在客户端确认",
            ));
        }

        let Some(exe) = find_system_browser() else {
            return Ok(ClaimOutcome::failed(
                "未找到可用的 Edge / Chrome 浏览器；豆包自动签到需要浏览器环境打开官方活动页",
            ));
        };
        let profile = tempfile::tempdir().map_err(|e| anyhow!("创建临时浏览器目录失败：{e}"))?;
        let port = free_local_port()?;
        let mut child = spawn_headless_browser(&exe, profile.path(), port)?;
        let outcome = self
            .browser_claim_inner(&cookie, &group, port, &account.id, &today)
            .await;
        terminate_browser(&mut child);
        tokio::time::sleep(Duration::from_millis(300)).await;
        drop(profile);
        outcome
    }

    async fn browser_claim_inner(
        &self,
        cookie: &str,
        group: &str,
        port: u16,
        account_id: &str,
        today: &str,
    ) -> Result<ClaimOutcome> {
        let ws_url = wait_devtools_ws(port).await?;
        let mut cdp = CdpClient::connect(&ws_url).await?;
        cdp.call("Network.enable", json!({})).await?;
        cdp.call("Page.enable", json!({})).await?;
        for (name, value) in parse_cookie_header(cookie) {
            let _ = cdp
                .call(
                    "Network.setCookie",
                    json!({
                        "name": name,
                        "value": value,
                        "domain": ".doubao.com",
                        "path": "/",
                        "secure": true,
                        "httpOnly": true,
                    }),
                )
                .await;
        }
        cdp.call(
            "Page.navigate",
            json!({ "url": "https://www.doubao.com/pc/agent-explore" }),
        )
        .await?;

        let mut clicked = false;
        let mut block_reason: Option<String> = None;

        for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let text = cdp
                .eval_text("document.body ? document.body.innerText : ''")
                .await;
            if text.contains("仅支持在豆包电脑版") {
                block_reason = Some("页面提示仅支持在豆包电脑版参与".to_string());
                break;
            }
            if text.contains("当前暂不符合领取条件") {
                block_reason = Some("页面提示当前暂不符合领取条件".to_string());
                break;
            }
            if !text.contains("每日签到") {
                continue;
            }
            if text.contains("今日已签到") || text.contains("明日再来") {
                let (claimed, pts) = self.verify_claimed_today(cookie, group).await;
                if claimed {
                    let points = if pts > 0 { pts } else { 200 };
                    return Ok(ClaimOutcome::already(points, "今日已签到"));
                }
            }

            let rect = cdp
                .eval(
                    r#"(()=>{
                        const wants=['立即签到','立即领取','立即领','去签到','领取'];
                        const nodes=[...document.querySelectorAll('button,[role=button],a')];
                        let target=null;
                        for(const w of wants){
                            target=nodes.find(e=>((e.innerText||'').trim()===w)||((e.innerText||'').includes(w)&&(e.innerText||'').trim().length<=8));
                            if(target) break;
                        }
                        if(!target) return null;
                        target.scrollIntoView({block:'center'});
                        const r=target.getBoundingClientRect();
                        if(r.width<=0||r.height<=0) return null;
                        return {x:r.left+r.width/2,y:r.top+r.height/2,text:(target.innerText||'').trim()};
                    })()"#,
                )
                .await
                .unwrap_or(Value::Null);
            if rect.is_object() {
                if let (Some(x), Some(y)) = (rect["x"].as_f64(), rect["y"].as_f64()) {
                    mark_click_attempted(account_id, today);
                    let _ = cdp
                        .call(
                            "Input.dispatchMouseEvent",
                            json!({ "type": "mouseMoved", "x": x, "y": y }),
                        )
                        .await;
                    tokio::time::sleep(Duration::from_millis(80)).await;
                    let _ = cdp
                        .call(
                            "Input.dispatchMouseEvent",
                            json!({ "type": "mousePressed", "x": x, "y": y, "button": "left", "clickCount": 1 }),
                        )
                        .await;
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    let _ = cdp
                        .call(
                            "Input.dispatchMouseEvent",
                            json!({ "type": "mouseReleased", "x": x, "y": y, "button": "left", "clickCount": 1 }),
                        )
                        .await;
                    clicked = true;
                    break;
                }
            }
        }

        if !clicked {
            let reason = block_reason.unwrap_or_else(|| {
                "未找到可点击的签到按钮（可能活动改版、登录态未生效或账号无签到任务）"
                    .to_string()
            });
            let (claimed, pts) = self.verify_claimed_today(cookie, group).await;
            if claimed {
                let points = if pts > 0 { pts } else { 200 };
                return Ok(ClaimOutcome::already(points, "今日已签到"));
            }
            return Ok(ClaimOutcome::failed(format!("豆包自动签到：{reason}")));
        }

        // 点击后用详情 + 流水复核到账，最多等 10 秒
        for _ in 0..20 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let (claimed, pts) = self.verify_claimed_today(cookie, group).await;
            if claimed {
                let points = if pts > 0 { pts } else { 200 };
                return Ok(ClaimOutcome::claimed(
                    points,
                    format!("签到成功 +{points} 额度"),
                ));
            }
        }
        let text = cdp
            .eval_text("document.body ? document.body.innerText.slice(0,500) : ''")
            .await;
        if text.contains("暂不符合领取条件") || text.contains("系统错误") {
            return Ok(ClaimOutcome::failed(
                "豆包平台暂未接受本次签到（可能灰度/风控/时段限制）；今天不再重复点击，请稍后手动确认",
            ));
        }
        Ok(ClaimOutcome::failed(
            "已在豆包活动页点击签到，但暂未确认到账；今天不再重复点击，请稍后刷新查看",
        ))
    }

    /// 校验内置登录窗拿到的 Cookie 是否有效，并返回带权威 uid 与真实昵称的账号。
    pub async fn verify_cookies(&self, cookies: &[(String, String)]) -> Result<(Account, Value)> {
        let (_, temp_cred) = build_account_from_cookies(cookies, None, None, "内置登录窗")?;
        let cookie = cookie_header_from_cred(&temp_cred)?;

        // 优先用 passport/account/info/v2 拿权威 user_id_str 和真实昵称（与本机导入同一 id，不重复入池）
        let (passport_uid, passport_name, _) = self
            .fetch_passport_profile(&cookie)
            .await
            .unwrap_or((None, None, None));

        // 顺带验证业务接口可访问
        let (_, sec_uid) = self.fetch_launch(&cookie).await?;

        let fallback_uid = sec_uid.map(|sec| {
            let short: String = sec
                .chars()
                .rev()
                .take(12)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            format!("db_{short}")
        });
        let uid_hint = passport_uid.as_deref().or(fallback_uid.as_deref());
        build_account_from_cookies(cookies, uid_hint, passport_name.as_deref(), "内置登录窗")
    }
}

#[async_trait]
impl Provider for DoubaoProvider {
    fn id(&self) -> &'static str {
        "doubao"
    }

    fn display_name(&self) -> &'static str {
        "豆包"
    }

    fn accent(&self) -> &'static str {
        "#1664ff"
    }

    fn docs_url(&self) -> &'static str {
        LOGIN_WINDOW_URL
    }

    async fn discover(&self) -> Result<Vec<(Account, Value)>> {
        let Some(path) = local_state_path() else {
            return Ok(Vec::new());
        };
        if !path.is_file() {
            return Ok(Vec::new());
        }
        let (sids, nicknames) = read_local_state(&path);
        let mut out = Vec::new();
        for (uid, sid) in sids {
            let pairs = vec![
                ("sessionid".to_string(), sid.clone()),
                ("sessionid_ss".to_string(), sid),
            ];
            let nick = nicknames.get(&uid).map(String::as_str);
            if let Ok(entry) =
                build_account_from_cookies(&pairs, Some(&uid), nick, "本机豆包登录态")
            {
                out.push(entry);
            }
        }
        Ok(out)
    }

    async fn status(&self, _account: &Account, cred: &Value) -> Result<CheckinStatus> {
        let cookie = cookie_header_from_cred(cred)?;
        let (launch_group, _) = self.fetch_launch(&cookie).await?;

        let group = match launch_group.as_deref() {
            Some("") => {
                // 服务端显式返回空活动组：再试一次默认 v3 组确认；若返回 campaign not found 则为未投放
                match self.fetch_campaign_detail(&cookie, DEFAULT_SCENE).await {
                    Ok(detail) => {
                        return Ok(status_from_detail(&detail));
                    }
                    Err(_) => {
                        return Ok(CheckinStatus {
                            state: ClaimState::NotAvailable,
                            points: 0,
                            streak_days: 0,
                            message: "当前账号未投放每日签到活动（可在豆包客户端「免费用豆包」查看）"
                                .to_string(),
                            ..Default::default()
                        });
                    }
                }
            }
            Some(g) => g.to_string(),
            None => DEFAULT_SCENE.to_string(),
        };

        let detail = self.fetch_campaign_detail(&cookie, &group).await?;
        Ok(status_from_detail(&detail))
    }

    /// 豆包每日签到：用本机无头浏览器打开官方活动页点击（页面 SDK 生成 biz_params/Agw 参数）。
    ///
    /// 纯 HTTP 链路（`claim_http`）在部分账号上固定被 `710010702` 拒绝，且反复请求有
    /// 吃掉当天额度的风险，所以默认不走纯 HTTP；保留作排障参考。
    async fn claim(&self, account: &Account, cred: &Value) -> Result<ClaimOutcome> {
        self.browser_claim(account, cred).await
    }

    async fn quota(&self, _account: &Account, cred: &Value) -> Result<Quota> {
        let cookie = cookie_header_from_cred(cred)?;
        let body = json!({ "product_line": "membership" });
        let (summary_res, detail_res) = tokio::join!(
            self.post_json(QUOTA_SUMMARY_PATH, DESKTOP_QUERY, &cookie, &body),
            self.post_json(QUOTA_DETAIL_PATH, DESKTOP_QUERY, &cookie, &body),
        );
        let summary = summary_res?;
        let detail = detail_res.ok();
        Ok(parse_quota_summary(&summary, detail.as_ref()))
    }

    async fn profile(&self, _account: &Account, cred: &Value) -> Result<Option<AccountProfile>> {
        let cookie = cookie_header_from_cred(cred)?;
        let (_, name, avatar) = self.fetch_passport_profile(&cookie).await?;
        if name.is_none() && avatar.is_none() {
            return Ok(None);
        }
        Ok(Some(AccountProfile {
            name,
            email: None,
            avatar,
        }))
    }
}

fn status_from_detail(detail: &Value) -> CheckinStatus {
    let Some(task) = find_daily_task(detail) else {
        return CheckinStatus {
            state: ClaimState::NotAvailable,
            points: 0,
            streak_days: 0,
            message: "当前活动未提供每日签到任务".to_string(),
            ..Default::default()
        };
    };
    if task.checked_in_today {
        CheckinStatus {
            state: ClaimState::Claimed,
            points: task.points,
            streak_days: task.streak_days,
            message: if task.streak_days > 0 {
                format!("今日已签（连签 {} 天）", task.streak_days)
            } else {
                "今日已签".to_string()
            },
            ..Default::default()
        }
    } else {
        CheckinStatus {
            state: ClaimState::Claimable,
            points: task.points,
            streak_days: task.streak_days,
            message: if task.points > 0 {
                format!("可领 +{} 额度", task.points)
            } else {
                "今日可签到".to_string()
            },
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 解析local_state里的multi_sids与真实昵称() {
        let raw = r#"{
            "saman": {
                "local_storage_app_for_web": {
                    "enterprise": "{\"x-tt-multi-sids\":\"59804565116907%3Asid_demo_1%7C123456%3Asid_demo_2\",\"samantha-web-multi-user-profile-store\":{\"multiUserProfiles\":[{\"entity_id\":\"59804565116907\",\"nickname\":\"Skyblueee\",\"user_name\":\"Skyblueee_1024\"}]}}"
                }
            }
        }"#;
        let map = parse_multi_sids_from_local_state(raw);
        assert_eq!(map.len(), 2);
        assert_eq!(map.get("59804565116907").map(String::as_str), Some("sid_demo_1"));
        assert_eq!(map.get("123456").map(String::as_str), Some("sid_demo_2"));

        let nicks = parse_local_nicknames_from_local_state(raw);
        assert_eq!(nicks.get("59804565116907").map(String::as_str), Some("Skyblueee"));
    }

    #[test]
    fn 豆包支持自动签到_能力声明() {
        let provider = DoubaoProvider::new();
        assert!(provider.supports_claim());
        assert!(provider.claim_blocked_reason().is_none());
    }

    #[test]
    fn 点击尝试记录落盘且跨天重置() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("doubao_click_attempts.json");
        assert!(!load_click_attempts(&path).contains_key("acc-1"));

        mark_click_attempted_at(&path, "acc-1", "2026-12-18");
        // 模拟重启后重新读盘，仍能记住今天已经点过
        assert_eq!(
            load_click_attempts(&path).get("acc-1").map(String::as_str),
            Some("2026-12-18")
        );
        // 次日日期不同，不算今日已尝试
        assert_ne!(
            load_click_attempts(&path).get("acc-1").map(String::as_str),
            Some("2026-12-19")
        );
        mark_click_attempted_at(&path, "acc-1", "2026-12-19");
        assert_eq!(
            load_click_attempts(&path).get("acc-1").map(String::as_str),
            Some("2026-12-19")
        );
    }

    #[test]
    fn 当日签到流水按北京时间识别() {
        let offset = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
        let now = chrono::Utc::now().with_timezone(&offset);
        let today_start = now
            .date_naive()
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_local_timezone(offset)
            .single()
            .unwrap()
            .timestamp_millis();
        let records = json!({
            "data": { "records": [
                { "task_code": "daily_signin", "create_time_ms": today_start - 86_400_000, "amount": 200 },
                { "task_code": "daily_signin", "create_time_ms": today_start + 1000, "amount": 400 },
            ]}
        });
        assert_eq!(today_signin_record_amount(&records), Some(400));
        let none = json!({ "data": { "records": [
            { "task_code": "c2b_guide", "create_time_ms": today_start + 1000, "amount": 100 },
            { "task_code": "daily_signin", "create_time_ms": today_start - 1000, "amount": 200 },
        ]}});
        assert_eq!(today_signin_record_amount(&none), None);
    }

    /// 只读/真机探针：用本机账号跑一遍 status → claim → status。
    /// 手动跑：`cargo test --lib -- --ignored 豆包真机签到探针 --nocapture`
    #[tokio::test]
    #[ignore = "依赖本机豆包账号与网络，手动跑"]
    async fn 豆包真机签到探针() {
        let store = crate::core::store::AccountStore::load().expect("加载账号池失败");
        let account = store
            .list_of("doubao")
            .into_iter()
            .next()
            .expect("账号池里没有 doubao 账号");
        let cred = store
            .credential("doubao", &account.id)
            .expect("凭据解密失败");
        let provider = DoubaoProvider::new();
        match provider.status(&account, &cred).await {
            Ok(st) => eprintln!("[probe] before: {:?} points={} msg={}", st.state, st.points, st.message),
            Err(e) => eprintln!("[probe] before ERROR: {e}"),
        }
        match provider.claim(&account, &cred).await {
            Ok(out) => eprintln!("[probe] claim: {:?} points={} msg={}", out.state, out.points, out.message),
            Err(e) => eprintln!("[probe] claim ERROR: {e}"),
        }
        match provider.status(&account, &cred).await {
            Ok(st) => eprintln!("[probe] after: {:?} points={} msg={}", st.state, st.points, st.message),
            Err(e) => eprintln!("[probe] after ERROR: {e}"),
        }
    }

    /// 无头浏览器只读探针：验证 Edge/Chrome CDP 链路能加载官方活动页（不点击）。
    #[tokio::test]
    #[ignore = "依赖本机浏览器/豆包 cookie，手动跑"]
    async fn 豆包无头浏览器探针() {
        let store = crate::core::store::AccountStore::load().expect("加载账号池失败");
        let account = store
            .list_of("doubao")
            .into_iter()
            .next()
            .expect("账号池里没有 doubao 账号");
        let cred = store
            .credential("doubao", &account.id)
            .expect("凭据解密失败");
        let cookie = cookie_header_from_cred(&cred).expect("cookie");
        let exe = find_system_browser().expect("未找到 Edge/Chrome");
        let profile = tempfile::tempdir().unwrap();
        let port = free_local_port().unwrap();
        let mut child = spawn_headless_browser(&exe, profile.path(), port).unwrap();
        let ws = wait_devtools_ws(port).await.expect("debug ws");
        let mut cdp = CdpClient::connect(&ws).await.expect("connect cdp");
        cdp.call("Network.enable", json!({})).await.unwrap();
        cdp.call("Page.enable", json!({})).await.unwrap();
        for (name, value) in parse_cookie_header(&cookie) {
            let _ = cdp
                .call(
                    "Network.setCookie",
                    json!({
                        "name": name, "value": value,
                        "domain": ".doubao.com", "path": "/",
                        "secure": true, "httpOnly": true,
                    }),
                )
                .await;
        }
        cdp.call(
            "Page.navigate",
            json!({"url": "https://www.doubao.com/pc/agent-explore"}),
        )
        .await
        .unwrap();
        let mut text = String::new();
        for _ in 0..30 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            text = cdp
                .eval_text("document.body ? document.body.innerText : ''")
                .await;
            if text.contains("每日签到") {
                break;
            }
        }
        eprintln!(
            "[browser-probe] 每日签到={} 立即签到={} 已签到={} textLen={}",
            text.contains("每日签到"),
            text.contains("立即签到"),
            text.contains("今日已签到"),
            text.len()
        );
        terminate_browser(&mut child);
    }

    #[test]
    fn 签到响应错误分类() {
        let auth = json!({"code": 710012001, "msg": "not logged in"});
        assert!(check_response_error("/alice/ug/campaign/v3/detail/", 200, &auth)
            .unwrap_err()
            .to_string()
            .contains("登录态已失效"));
        let closed = json!({"code": 710010702, "msg": "SigninClosed"});
        assert!(check_response_error("/alice/ug/campaign/landing/checkin", 200, &closed)
            .unwrap_err()
            .to_string()
            .contains("稍后重试"));
        let ok = json!({"code": 0, "data": {}});
        assert!(check_response_error("/alice/ug/campaign/landing/checkin", 200, &ok).is_ok());
    }

    #[test]
    fn 解析签到详情_未签与已签() {
        let raw = json!({
            "code": 0,
            "data": {
                "progress": { "total_amount": "1200" },
                "tasks": [{
                    "task_kind": "daily_signin",
                    "campaign_code": "daily_signin",
                    "task_status": 1,
                    "daily_checkin": {
                        "checked_in_today": false,
                        "continuous_days": 3,
                        "reward": { "reward_amount": "200" }
                    }
                }]
            }
        });
        let st = status_from_detail(&raw);
        assert_eq!(st.state, ClaimState::Claimable);
        assert_eq!(st.points, 200);
        assert_eq!(st.streak_days, 3);
    }

    #[test]
    fn 解析额度汇总_兼容字符串数值与活动赠送额度() {
        // 真实抓包结构（agw-js-conv: str 下数字字段为字符串）
        let summary = json!({
            "code": 0,
            "data": {
                "quota_remaining_amount": "200",
                "current_subscription": {
                    "display": { "short_name": "免费体验", "product_name": "个人订阅" }
                },
                "incentive_quota_section": {
                    "entitlement_count": 1,
                    "window_limit_groups": [{
                        "feature_group": "doubao_activity_reward_quota",
                        "feature_group_name": "活动赠送额度",
                        "window_limits": [{
                            "end_time": 1798298067170i64,
                            "start_time": 0,
                            "total_amount": "200",
                            "used_amount": "0",
                            "used_percent": 0,
                            "window_type": 3
                        }]
                    }]
                },
                "quota_blance_usage": [{
                    "category": 3,
                    "title": "赠送",
                    "total_amount": "200",
                    "used_amount": "0",
                    "used_percent": 0
                }],
                "window_limit_section": {}
            }
        });
        let q = parse_quota_summary(&summary, None);
        assert_eq!(q.total_remaining, 200.0);
        assert_eq!(q.total_granted, 200.0);
        assert_eq!(q.total_consumed, 0.0);
        assert_eq!(q.message, "当前套餐：免费体验");
        assert_eq!(q.credit_groups.len(), 1);
        assert_eq!(q.credit_groups[0].name, "活动赠送额度");
        assert_eq!(q.credit_groups[0].remaining, 200.0);
        assert_eq!(q.credit_groups[0].time_ms, 1798298067170);
        assert!(q.credit_groups[0].uses_expiry);
        assert_eq!(q.items.len(), 1);
        assert_eq!(q.items[0].expire_at_ms, 1798298067170);
    }

    #[test]
    fn 解析额度汇总_千分位字符串不会显示成零() {
        // 2026-11-30 实测：手动领取活动额度后，接口返回 "1,200"（带千分位）。
        // 旧逻辑 parse 失败 → 剩余被当成 0，但累计发放仍从活动接口取到 1,200。
        let summary = json!({
            "code": 0,
            "data": {
                "quota_remaining_amount": "1,200",
                "current_subscription": {
                    "display": { "short_name": "免费体验", "product_name": "个人订阅" }
                },
                "incentive_quota_section": {
                    "entitlement_count": 5,
                    "window_limit_groups": [{
                        "feature_group": "doubao_activity_reward_quota",
                        "feature_group_name": "活动赠送额度",
                        "window_limits": [{
                            "end_time": 1798298067170i64,
                            "start_time": 0,
                            "total_amount": "1,200",
                            "used_amount": "0",
                            "used_percent": 0,
                            "window_type": 3
                        }]
                    }]
                },
                "quota_blance_usage": [{
                    "category": 3,
                    "title": "赠送",
                    "total_amount": "1,200",
                    "used_amount": "0",
                    "used_percent": 0
                }],
                "window_limit_section": {}
            }
        });
        let q = parse_quota_summary(&summary, None);
        assert_eq!(q.total_remaining, 1200.0);
        assert_eq!(q.total_granted, 1200.0);
        assert_eq!(q.total_consumed, 0.0);
        assert_eq!(q.credit_groups[0].remaining, 1200.0);
        assert_eq!(q.items[0].remaining, 1200.0);
    }

    #[test]
    fn 解析额度汇总_顶层剩余为0时用分组剩余兜底() {
        let summary = json!({
            "code": 0,
            "data": {
                "quota_remaining_amount": "0",
                "incentive_quota_section": {
                    "window_limit_groups": [{
                        "feature_group": "doubao_activity_reward_quota",
                        "feature_group_name": "活动赠送额度",
                        "window_limits": [{
                            "total_amount": "1,200",
                            "used_amount": "0",
                            "window_type": 3
                        }]
                    }]
                },
                "quota_blance_usage": []
            }
        });
        let q = parse_quota_summary(&summary, None);
        assert_eq!(q.total_remaining, 1200.0);
        assert_eq!(q.total_granted, 1200.0);
    }

    #[test]
    fn 解析passport资料_取真实昵称与uid() {
        let raw = json!({
            "data": {
                "user_id": 59804565116907i64,
                "user_id_str": "59804565116907",
                "screen_name": "Skyblueee",
                "name": "Skyblueee",
                "avatar_url": "https://example.com/a.png"
            }
        });
        let (uid, name, avatar) = parse_passport_info(&raw);
        assert_eq!(uid.as_deref(), Some("59804565116907"));
        assert_eq!(name.as_deref(), Some("Skyblueee"));
        assert_eq!(avatar.as_deref(), Some("https://example.com/a.png"));
    }

    #[test]
    fn 解析逐包额度明细_拆分活动赠送与每日签到且总额自洽() {
        // 复现 Issue #12：多笔不同到期时间与消耗的积分包应逐条保留，并按名称分组，
        // 总额 = 已用 + 剩余，不再被历史活动累计发放（含已过期）污染。
        let summary = json!({
            "code": 0,
            "data": {
                "quota_remaining_amount": "4,562",
                "current_subscription": {
                    "display": { "short_name": "免费体验", "product_name": "个人订阅" }
                },
                "incentive_quota_section": {
                    "entitlement_count": 5,
                    "window_limit_groups": [{
                        "feature_group": "doubao_activity_reward_quota",
                        "feature_group_name": "活动赠送额度",
                        "window_limits": [{
                            "end_time": 1798600200000i64,
                            "total_amount": "5,300",
                            "used_amount": "738",
                            "window_type": 3
                        }]
                    }]
                }
            }
        });
        let detail = json!({
            "code": 0,
            "data": {
                "total_remaining_amount": "4,562",
                "groups": [{
                    "category": 3,
                    "title": "赠送",
                    "items": [
                        {
                            "category": 3,
                            "display_name": "每日签到赠送",
                            "end_time": 1799395260000i64,
                            "time_type": 2,
                            "total_amount": "200",
                            "used_amount": "0"
                        },
                        {
                            "category": 3,
                            "display_name": "活动赠送额度",
                            "end_time": 1798600200000i64,
                            "time_type": 2,
                            "total_amount": "1,000",
                            "used_amount": "738"
                        },
                        {
                            "category": 3,
                            "display_name": "活动赠送额度",
                            "end_time": 1798601640000i64,
                            "time_type": 2,
                            "total_amount": "400",
                            "used_amount": "0"
                        },
                        {
                            "category": 3,
                            "display_name": "活动赠送额度",
                            "end_time": 1798705080000i64,
                            "time_type": 2,
                            "total_amount": "3,700",
                            "used_amount": "<1"
                        }
                    ]
                }]
            }
        });

        let q = parse_quota_summary(&summary, Some(&detail));
        assert_eq!(q.total_granted, 5300.0);
        assert_eq!(q.total_consumed, 738.0);
        assert_eq!(q.total_remaining, 4562.0);
        assert_eq!(q.message, "当前套餐：免费体验");

        // 4 条逐包明细按到期时间升序排列，首条为已消耗 738/1,000（剩余 262）
        assert_eq!(q.items.len(), 4);
        assert_eq!(q.items[0].package_name, "活动赠送额度");
        assert_eq!(q.items[0].granted, 1000.0);
        assert_eq!(q.items[0].consumed, 738.0);
        assert_eq!(q.items[0].remaining, 262.0);
        assert_eq!(q.items[0].expire_at_ms, 1798600200000);
        assert_eq!(q.items[1].granted, 400.0);
        assert_eq!(q.items[1].remaining, 400.0);
        assert_eq!(q.items[2].granted, 3700.0);
        assert_eq!(q.items[2].consumed, 0.0); // "<1" 不破坏整数余额自洽
        assert_eq!(q.items[3].package_name, "每日签到赠送");
        assert_eq!(q.items[3].granted, 200.0);
        assert_eq!(q.items[3].remaining, 200.0);

        // 积分分组按展示名拆出「每日签到赠送」与「活动赠送额度」两组
        assert_eq!(q.credit_groups.len(), 2);
        let activity = q.credit_groups.iter().find(|g| g.name == "活动赠送额度").unwrap();
        assert_eq!(activity.total, 5100.0);
        assert_eq!(activity.used, 738.0);
        assert_eq!(activity.remaining, 4362.0);
        assert_eq!(activity.count, 3);
        assert_eq!(activity.time_ms, 1798600200000);
        assert!(activity.uses_expiry);

        let signin = q.credit_groups.iter().find(|g| g.name == "每日签到赠送").unwrap();
        assert_eq!(signin.total, 200.0);
        assert_eq!(signin.used, 0.0);
        assert_eq!(signin.remaining, 200.0);
        assert_eq!(signin.count, 1);
        assert_eq!(signin.time_ms, 1799395260000);
    }

    #[test]
    fn 有逐包明细时不再重复追加月度额度窗口() {
        // 2026-12-22 实测：detail 已返回「套餐」与「赠送」分组，summary 的
        // window_limit_section 仍会带一份 monthly_quota（window_type=4）百分比窗口，
        // 旧逻辑会多出一个「窗口 4」分组且把金额显示成 100。
        let summary = json!({
            "code": 0,
            "data": {
                "quota_remaining_amount": "2,342",
                "current_subscription": {
                    "display": { "short_name": "免费体验" }
                },
                "window_limit_section": {
                    "window_limit_groups": [{
                        "feature_group": "monthly_quota",
                        "feature_group_name": "",
                        "window_limits": [{
                            "end_time": 1799043295597i64,
                            "total_amount": "2,142",
                            "used_amount": "0",
                            "used_percent": 0,
                            "window_type": 4
                        }]
                    }]
                }
            }
        });
        let detail = json!({
            "code": 0,
            "data": {
                "total_remaining_amount": "2,342",
                "groups": [
                    {
                        "category": 1,
                        "title": "套餐",
                        "items": [{
                            "category": 1,
                            "display_name": "豆包工作体验套餐",
                            "end_time": 1799043295597i64,
                            "time_type": 2,
                            "total_amount": "2,142",
                            "used_amount": "0"
                        }]
                    },
                    {
                        "category": 3,
                        "title": "赠送",
                        "items": [{
                            "category": 3,
                            "display_name": "每日签到赠送",
                            "end_time": 1799395260000i64,
                            "time_type": 2,
                            "total_amount": "200",
                            "used_amount": "0"
                        }]
                    }
                ]
            }
        });

        let q = parse_quota_summary(&summary, Some(&detail));
        assert_eq!(q.total_granted, 2342.0);
        assert_eq!(q.total_consumed, 0.0);
        assert_eq!(q.total_remaining, 2342.0);
        assert_eq!(q.credit_groups.len(), 2);
        assert!(q.credit_groups.iter().any(|g| g.name == "豆包工作体验套餐"));
        assert!(q.credit_groups.iter().any(|g| g.name == "每日签到赠送"));
        assert!(q.credit_groups.iter().all(|g| !g.name.contains("窗口")));
    }

    #[test]
    fn 无逐包明细时月度窗口回退为月度额度() {
        let summary = json!({
            "code": 0,
            "data": {
                "quota_remaining_amount": "0",
                "window_limit_section": {
                    "window_limit_groups": [{
                        "feature_group": "monthly_quota",
                        "feature_group_name": "",
                        "window_limits": [{
                            "end_time": 1799043295597i64,
                            "total_amount": "2,142",
                            "used_amount": "0",
                            "used_percent": 0,
                            "window_type": 4
                        }]
                    }]
                }
            }
        });
        let q = parse_quota_summary(&summary, None);
        assert_eq!(q.credit_groups.len(), 1);
        assert_eq!(q.credit_groups[0].name, "月度额度");
    }

    #[tokio::test]
    #[ignore = "只读探针：验证本机豆包账号拉取逐包额度明细"]
    async fn 豆包本机额度明细验证() {
        let store = crate::core::store::AccountStore::load().expect("加载账号池失败");
        let account = store
            .list_of("doubao")
            .into_iter()
            .next()
            .expect("账号池里没有 doubao 账号");
        let cred = store
            .credential("doubao", &account.id)
            .expect("凭据解密失败");
        let provider = DoubaoProvider::new();
        let q = provider.quota(&account, &cred).await.expect("quota 失败");
        eprintln!(
            "remaining={} used={} granted={} groups={} items={}",
            q.total_remaining,
            q.total_consumed,
            q.total_granted,
            q.credit_groups.len(),
            q.items.len()
        );
        for g in &q.credit_groups {
            eprintln!(
                "  group: {} count={} used={}/{} rem={} time={}",
                g.name, g.count, g.used, g.total, g.remaining, g.time_ms
            );
        }
        for (i, it) in q.items.iter().take(6).enumerate() {
            eprintln!(
                "  item[{i}]: {} used={}/{} rem={} exp={}",
                it.package_name, it.consumed, it.granted, it.remaining, it.expire_at_ms
            );
        }
        assert!(!q.items.is_empty());
        assert_eq!(q.total_granted, q.total_consumed + q.total_remaining);
    }
}
