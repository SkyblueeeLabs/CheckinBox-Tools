//! WPS 灵犀（lingxi.wps.cn）适配器。
//!
//! 产品标识：`lingxi`，官网 `https://lingxi.wps.cn/`。
//!
//! 协议说明（综合开源项目 `AIcivilization/dsh-checkin-all` 与 `mzhz666/dsh-plugin-lingxi` 整理）：
//!   * **本机导入（只读，不碰 WPS Office 主程序）**：
//!     桌面客户端数据目录独立位于 `WPS 灵犀/Cookies`（或 `Network/Cookies`），
//!     只读读取 SQLite 中 `wps_sid` / `kso_sid` / `uid` Cookie（明文优先，
//!     加密 Cookie 经 `core/os_crypt` + `platform::safe_storage` 解密）。
//!   * **内置登录窗导入**：
//!     在 CheckinBox 内打开独立数据目录的 Tauri WebView 登录 `https://lingxi.wps.cn/`，
//!     登录后提取 `wps_sid` / `kso_sid` / `uid` 并调用 `/api/public/v1/account/profile` 校验。
//!   * **业务接口**（`https://lingxi.wps.cn`，按北京时间跨天）：
//!     - `GET  /api/public/v1/account/profile` — 账号昵称与 uid；
//!     - `GET  /api/public/v1/credits/balance` — 智点可用总额与逐笔赠送明细（含 `expire_time`）；
//!     - `GET  /api/public/v1/tasks?date=YYYY-MM-DD` — 7 天签到表（前 6 天 100 智点，第 7 天 200 智点）；
//!     - `POST /api/public/v1/tasks/daily_check_in/claim?date=YYYY-MM-DD` — 领取今日智点（幂等）。

use anyhow::{anyhow, Result};
use async_trait::async_trait;
use chrono::{FixedOffset, Utc};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

use crate::core::os_crypt;
use crate::core::platform::appdata;
use crate::core::provider::{
    Account, AccountProfile, CheckinDay, CheckinStatus, ClaimMode, ClaimOutcome, ClaimState,
    CreditGroup, CreditItem, Provider, Quota, CREDIT_KIND_ADDON, CREDIT_KIND_BENEFIT,
};

const BASE_URL: &str = "https://lingxi.wps.cn";
const PROFILE_PATH: &str = "/api/public/v1/account/profile";
const BALANCE_PATH: &str = "/api/public/v1/credits/balance";
const TASKS_PATH: &str = "/api/public/v1/tasks";
const TASK_DAILY_CHECK_IN: &str = "daily_check_in";
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) WPSLingxi/1.3.31 Chrome/120.0.0.0 Safari/537.36";

pub const LOGIN_WINDOW_URL: &str = "https://lingxi.wps.cn/";

#[derive(Debug, Clone, Default)]
struct LingxiCookies {
    wps_sid: String,
    kso_sid: String,
    uid: String,
}

impl LingxiCookies {
    fn to_cookie_header(&self) -> String {
        let mut parts = Vec::new();
        if !self.kso_sid.is_empty() {
            parts.push(format!("kso_sid={}", self.kso_sid));
        }
        if !self.wps_sid.is_empty() {
            parts.push(format!("wps_sid={}", self.wps_sid));
        }
        if !self.uid.is_empty() {
            parts.push(format!("uid={}", self.uid));
        }
        parts.join("; ")
    }
}

pub struct LingxiProvider {
    http: reqwest::Client,
}

impl LingxiProvider {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .user_agent(UA)
            .build()
            .unwrap_or_default();
        Self { http }
    }

    pub fn candidate_roots() -> Vec<PathBuf> {
        let mut roots = Vec::new();
        if let Some(roaming) = appdata::roaming() {
            for name in ["WPS 灵犀", "WPSLingxi", "wps-lingxi"] {
                roots.push(roaming.join(name));
            }
        }
        if let Some(local) = appdata::local() {
            for name in ["WPS 灵犀", "WPSLingxi"] {
                let p = local.join(name);
                if !roots.contains(&p) {
                    roots.push(p);
                }
            }
        }
        roots
    }

    fn read_local_cookies() -> Result<Option<LingxiCookies>> {
        let mut locked_any = false;
        for root in Self::candidate_roots() {
            if !root.is_dir() {
                continue;
            }
            let mut db_paths = Vec::new();
            // 灵犀把主登录态（kso_sid / wps_sid / uid）优先放在 Partitions/lingxi-business-* 与 passport-* 分区
            let partitions_dir = root.join("Partitions");
            if let Ok(entries) = std::fs::read_dir(&partitions_dir) {
                let mut part_dirs: Vec<PathBuf> = entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_dir())
                    .collect();
                part_dirs.sort_by_key(|p| {
                    let name = p
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if name.starts_with("lingxi-business") {
                        0
                    } else if name.starts_with("lingxi-passport") {
                        1
                    } else {
                        2
                    }
                });
                for dir in part_dirs {
                    for rel in ["Network/Cookies", "Cookies"] {
                        let cand = dir.join(rel);
                        if cand.is_file() {
                            db_paths.push(cand);
                        }
                    }
                }
            }
            for rel in ["Network/Cookies", "Cookies"] {
                let cand = root.join(rel);
                if cand.is_file() {
                    db_paths.push(cand);
                }
            }

            let mut merged = LingxiCookies::default();
            for db_path in db_paths {
                match read_cookies_from_sqlite(&root, &db_path) {
                    Ok(Some(c)) => {
                        if merged.wps_sid.is_empty() && !c.wps_sid.is_empty() {
                            merged.wps_sid = c.wps_sid;
                        }
                        if merged.kso_sid.is_empty() && !c.kso_sid.is_empty() {
                            merged.kso_sid = c.kso_sid;
                        }
                        if merged.uid.is_empty() && !c.uid.is_empty() {
                            merged.uid = c.uid;
                        }
                    }
                    Ok(None) => {}
                    Err(true) => locked_any = true,
                    Err(false) => {}
                }
            }
            if !merged.wps_sid.is_empty() {
                return Ok(Some(merged));
            }
        }
        if locked_any {
            return Err(anyhow!(
                "WPS 灵犀客户端正在运行，其 Cookies 数据库被独占锁定。请先完全退出 WPS 灵犀（含托盘图标）后重试「从本机导入」，或直接点「添加账号」通过内置登录窗登录"
            ));
        }
        Ok(None)
    }

    fn cookies_from_cred(account: &Account, cred: &Value) -> Result<LingxiCookies> {
        let mut out = LingxiCookies {
            wps_sid: cred["wps_sid"].as_str().unwrap_or("").trim().to_string(),
            kso_sid: cred["kso_sid"].as_str().unwrap_or("").trim().to_string(),
            uid: cred["uid"].as_str().unwrap_or("").trim().to_string(),
        };
        if out.wps_sid.is_empty() {
            if let Some(raw_cookie) = cred["cookie"].as_str() {
                out = parse_cookie_header(raw_cookie);
            }
        }
        // 本机客户端同一账号若有更新后的 sid，顺带刷新（被锁时静默回退池中凭据）
        if let Ok(Some(local)) = Self::read_local_cookies() {
            let same_uid = !local.uid.is_empty() && local.uid == account.id;
            if same_uid && !local.wps_sid.is_empty() {
                return Ok(local);
            }
        }
        if out.wps_sid.is_empty() {
            return Err(anyhow!("缺少 WPS 灵犀登录态（wps_sid），请重新导入或登录"));
        }
        Ok(out)
    }

    fn headers_for(cookies: &LingxiCookies) -> Result<reqwest::header::HeaderMap> {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(reqwest::header::ACCEPT, "application/json".parse().unwrap());
        headers.insert(
            reqwest::header::CONTENT_TYPE,
            "application/json".parse().unwrap(),
        );
        headers.insert(
            reqwest::header::REFERER,
            format!("{BASE_URL}/").parse().unwrap(),
        );
        let cookie_val = cookies
            .to_cookie_header()
            .parse::<reqwest::header::HeaderValue>()
            .map_err(|_| anyhow!("WPS 灵犀 Cookie 含非法字符"))?;
        headers.insert(reqwest::header::COOKIE, cookie_val);
        Ok(headers)
    }

    async fn get_json(&self, path: &str, cookies: &LingxiCookies, action: &str) -> Result<Value> {
        let url = format!("{BASE_URL}{path}");
        let resp = self
            .http
            .get(&url)
            .headers(Self::headers_for(cookies)?)
            .send()
            .await
            .map_err(|e| anyhow!("{action}失败：{e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        check_lingxi_response(status.as_u16(), &text, action)
    }

    async fn post_json(&self, path: &str, cookies: &LingxiCookies, action: &str) -> Result<Value> {
        let url = format!("{BASE_URL}{path}");
        let resp = self
            .http
            .post(&url)
            .headers(Self::headers_for(cookies)?)
            .json(&json!({}))
            .send()
            .await
            .map_err(|e| anyhow!("{action}失败：{e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        check_lingxi_response(status.as_u16(), &text, action)
    }

    async fn fetch_profile(&self, cookies: &LingxiCookies) -> Result<(Option<String>, Option<String>)> {
        let body = self.get_json(PROFILE_PATH, cookies, "读取 WPS 灵犀账号资料").await?;
        Ok(parse_profile_response(&body))
    }

    /// 实时拉取 WPS 灵犀「模型选择器」内置模型列表（`GET /api/aioffice/v1/sessions/plans`）。
    pub async fn fetch_plans_payload(&self, account: &Account, cred: &Value) -> Result<Value> {
        let cookies = Self::cookies_from_cred(account, cred)?;
        self.get_json(
            "/api/aioffice/v1/sessions/plans",
            &cookies,
            "查询 WPS 灵犀内置模型",
        )
        .await
    }

    /// 内置登录窗提取 Cookie 后校验身份并构建账号条目。
    pub async fn verify_cookies(&self, pairs: &[(String, String)]) -> Result<(Account, Value)> {
        let mut cookies = LingxiCookies::default();
        for (k, v) in pairs {
            let val = v.trim();
            if val.is_empty() {
                continue;
            }
            match k.as_str() {
                "wps_sid" if cookies.wps_sid.is_empty() => cookies.wps_sid = val.to_string(),
                "kso_sid" if cookies.kso_sid.is_empty() => cookies.kso_sid = val.to_string(),
                "uid" if cookies.uid.is_empty() => cookies.uid = val.to_string(),
                _ => {}
            }
        }
        if cookies.wps_sid.is_empty() {
            return Err(anyhow!("尚未检测到 WPS 灵犀登录态（wps_sid）"));
        }

        // 先用 profile / tasks 核验登录态确实有效
        let (profile_uid, profile_name) = match self.fetch_profile(&cookies).await {
            Ok(pair) => pair,
            Err(_) => {
                // 部分账号仅带 wps_sid 时 profile 可能缺 kso_sid，用 tasks 兜底验活
                let today = beijing_today_str(Utc::now().timestamp_millis());
                let _ = self
                    .get_json(&format!("{TASKS_PATH}?date={today}"), &cookies, "校验灵犀登录态")
                    .await?;
                (None, None)
            }
        };

        let uid = profile_uid
            .filter(|s| !s.is_empty())
            .or_else(|| (!cookies.uid.is_empty()).then(|| cookies.uid.clone()))
            .unwrap_or_else(|| hash_short(&cookies.wps_sid));
        let label = profile_name
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("灵犀 {}", &uid[..uid.len().min(8)]));

        let account = Account {
            id: uid.clone(),
            provider: "lingxi".to_string(),
            label: label.clone(),
            created_at: Utc::now().timestamp(),
            last_used: None,
            origin: "内置登录窗".to_string(),
        };
        let cred = json!({
            "wps_sid": cookies.wps_sid,
            "kso_sid": cookies.kso_sid,
            "uid": uid,
            "nickname": label,
            "cookie": cookies.to_cookie_header(),
        });
        Ok((account, cred))
    }
}

#[async_trait]
impl Provider for LingxiProvider {
    fn id(&self) -> &'static str {
        "lingxi"
    }

    fn display_name(&self) -> &'static str {
        "WPS 灵犀"
    }

    fn accent(&self) -> &'static str {
        "#e8453c"
    }

    fn docs_url(&self) -> &'static str {
        "https://lingxi.wps.cn/official/docs"
    }

    fn claim_mode(&self) -> ClaimMode {
        ClaimMode::Auto
    }

    async fn discover(&self) -> Result<Vec<(Account, Value)>> {
        let Some(cookies) = Self::read_local_cookies()? else {
            return Ok(Vec::new());
        };
        let (profile_uid, profile_name) = self
            .fetch_profile(&cookies)
            .await
            .unwrap_or((None, None));
        let uid = profile_uid
            .filter(|s| !s.is_empty())
            .or_else(|| (!cookies.uid.is_empty()).then(|| cookies.uid.clone()))
            .unwrap_or_else(|| hash_short(&cookies.wps_sid));
        let label = profile_name
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("灵犀 {}", &uid[..uid.len().min(8)]));

        let account = Account {
            id: uid.clone(),
            provider: "lingxi".to_string(),
            label: label.clone(),
            created_at: Utc::now().timestamp(),
            last_used: None,
            origin: "本机 WPS 灵犀登录态".to_string(),
        };
        let cred = json!({
            "wps_sid": cookies.wps_sid,
            "kso_sid": cookies.kso_sid,
            "uid": uid,
            "nickname": label,
            "cookie": cookies.to_cookie_header(),
        });
        Ok(vec![(account, cred)])
    }

    async fn profile(&self, account: &Account, cred: &Value) -> Result<Option<AccountProfile>> {
        let cookies = Self::cookies_from_cred(account, cred)?;
        let Ok((_, name)) = self.fetch_profile(&cookies).await else {
            return Ok(None);
        };
        Ok(name.map(|n| AccountProfile {
            name: Some(n),
            email: None,
            avatar: None,
        }))
    }

    async fn status(&self, account: &Account, cred: &Value) -> Result<CheckinStatus> {
        let cookies = Self::cookies_from_cred(account, cred)?;
        let today = beijing_today_str(Utc::now().timestamp_millis());
        let body = self
            .get_json(&format!("{TASKS_PATH}?date={today}"), &cookies, "查询 WPS 灵犀签到状态")
            .await?;
        Ok(parse_tasks_status(&body))
    }

    async fn claim(&self, account: &Account, cred: &Value) -> Result<ClaimOutcome> {
        let cookies = Self::cookies_from_cred(account, cred)?;
        let today = beijing_today_str(Utc::now().timestamp_millis());
        let before = self
            .get_json(&format!("{TASKS_PATH}?date={today}"), &cookies, "查询 WPS 灵犀签到状态")
            .await?;
        let status = parse_tasks_status(&before);
        if status.state == ClaimState::Claimed {
            return Ok(ClaimOutcome::already(
                status.points,
                format!("今日已签到（连签 {} 天）", status.streak_days.max(1)),
            ));
        }

        let claim_path = format!("{TASKS_PATH}/{TASK_DAILY_CHECK_IN}/claim?date={today}");
        let body = self
            .post_json(&claim_path, &cookies, "WPS 灵犀每日签到")
            .await?;
        let reward = status.points.max(
            body["data"]["reward"]
                .as_i64()
                .or_else(|| body["reward"].as_i64())
                .unwrap_or(100),
        );
        let streak = (status.streak_days + 1).max(1);
        Ok(ClaimOutcome::claimed(
            reward,
            format!("WPS 灵犀签到成功 +{reward} 智点（连签 {streak} 天）"),
        ))
    }

    async fn quota(&self, account: &Account, cred: &Value) -> Result<Quota> {
        let cookies = Self::cookies_from_cred(account, cred)?;
        let now_ms = Utc::now().timestamp_millis();
        match self
            .get_json(BALANCE_PATH, &cookies, "查询 WPS 灵犀智点余额")
            .await
        {
            Ok(body) => Ok(parse_balance_quota(&body, now_ms)),
            Err(err) => {
                // 若只带 wps_sid 时 balance 拒绝，回退 tasks 里的累计已领智点避免完全白屏
                let today = beijing_today_str(now_ms);
                if let Ok(tasks) = self
                    .get_json(&format!("{TASKS_PATH}?date={today}"), &cookies, "查询灵犀任务")
                    .await
                {
                    let total_claimed = tasks["data"]["total_claimed_credits"]
                        .as_f64()
                        .or_else(|| tasks["total_claimed_credits"].as_f64())
                        .unwrap_or(0.0);
                    if total_claimed > 0.0 {
                        return Ok(Quota {
                            total_granted: total_claimed,
                            total_consumed: 0.0,
                            total_remaining: total_claimed,
                            items: Vec::new(),
                            message: "累计已领智点（完整余额需包含 kso_sid）".to_string(),
                            expiring_amount: 0.0,
                            refresh_at_ms: 0,
                            credit_groups: Vec::new(),
                        });
                    }
                }
                Err(err)
            }
        }
    }
}

// ---------------------------------------------------------------------------
// SQLite 只读 Cookies 提取（支持明文与 Electron OSCrypt v10 加密）
// ---------------------------------------------------------------------------

/// 返回 `Ok(Some(_))` 表示读到 Cookies；`Ok(None)` 表示库里暂无目标键；
/// `Err(true)` 表示文件被运行中的客户端独占锁定；`Err(false)` 表示其他 IO/SQLite 失败。
fn read_cookies_from_sqlite(root: &Path, db_path: &Path) -> std::result::Result<Option<LingxiCookies>, bool> {
    // 优先复制到临时文件再只读打开，避免客户端运行时锁库
    let temp_dir = tempfile::tempdir().ok();
    let target = if let Some(dir) = &temp_dir {
        let copy = dir.path().join("Cookies");
        match std::fs::copy(db_path, &copy) {
            Ok(_) => {
                for suffix in ["-wal", "-shm"] {
                    let src = PathBuf::from(format!("{}{suffix}", db_path.display()));
                    if src.is_file() {
                        let _ = std::fs::copy(&src, dir.path().join(format!("Cookies{suffix}")));
                    }
                }
                copy
            }
            Err(err) => {
                let locked = err.kind() == std::io::ErrorKind::PermissionDenied
                    || err.raw_os_error() == Some(32)
                    || err.raw_os_error() == Some(33);
                if locked {
                    return Err(true);
                }
                db_path.to_path_buf()
            }
        }
    } else {
        db_path.to_path_buf()
    };

    let conn = match Connection::open_with_flags(&target, OpenFlags::SQLITE_OPEN_READ_ONLY) {
        Ok(c) => c,
        Err(_) => return Err(false),
    };
    let mut stmt = match conn.prepare(
        "SELECT host_key, name, value, encrypted_value FROM cookies \
         WHERE name IN ('wps_sid', 'kso_sid', 'uid')",
    ) {
        Ok(s) => s,
        Err(_) => return Err(false),
    };
    let rows = match stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0).unwrap_or_default(),
            row.get::<_, String>(1).unwrap_or_default(),
            row.get::<_, String>(2).unwrap_or_default(),
            row.get::<_, Vec<u8>>(3).unwrap_or_default(),
        ))
    }) {
        Ok(r) => r,
        Err(_) => return Err(false),
    };

    let local_state = root.join("Local State");
    let mut os_key: Option<Option<os_crypt::Key>> = None;
    let mut best_wps: Option<(u8, String)> = None;
    let mut best_kso: Option<(u8, String)> = None;
    let mut best_uid: Option<(u8, String)> = None;

    for row in rows.flatten() {
        let (host, name, plain, enc) = row;
        let priority = host_priority(&host);
        let value = if !plain.trim().is_empty() {
            plain.trim().to_string()
        } else if enc.starts_with(b"v10") {
            let key_opt = os_key.get_or_insert_with(|| os_crypt::read_key(&local_state).ok());
            let Some(key) = key_opt.as_ref() else {
                continue;
            };
            let Ok(decrypted) = os_crypt::decrypt(key, &enc) else {
                continue;
            };
            extract_cookie_plaintext(&decrypted, &host)
        } else {
            continue;
        };
        if value.is_empty() {
            continue;
        }
        let slot = match name.as_str() {
            "wps_sid" => &mut best_wps,
            "kso_sid" => &mut best_kso,
            "uid" => &mut best_uid,
            _ => continue,
        };
        if slot.as_ref().map(|(p, _)| priority > *p).unwrap_or(true) {
            *slot = Some((priority, value));
        }
    }

    let out = LingxiCookies {
        wps_sid: best_wps.map(|(_, v)| v).unwrap_or_default(),
        kso_sid: best_kso.map(|(_, v)| v).unwrap_or_default(),
        uid: best_uid.map(|(_, v)| v).unwrap_or_default(),
    };
    if out.wps_sid.is_empty() && out.kso_sid.is_empty() && out.uid.is_empty() {
        Ok(None)
    } else {
        Ok(Some(out))
    }
}

fn host_priority(host: &str) -> u8 {
    let h = host.trim().to_ascii_lowercase();
    if h == "lingxi.wps.cn" {
        3
    } else if h.ends_with(".wps.cn") || h == "wps.cn" {
        2
    } else {
        1
    }
}

/// Chromium 130+ 在 Cookie 明文前拼了 32 字节 `sha256(host_key)`，这里兼容剥离。
fn extract_cookie_plaintext(raw: &[u8], host_key: &str) -> String {
    if raw.len() > 32 {
        let host_hash = Sha256::digest(host_key.as_bytes());
        if &raw[..32] == host_hash.as_slice() {
            return String::from_utf8_lossy(&raw[32..]).trim().to_string();
        }
    }
    String::from_utf8_lossy(raw).trim().to_string()
}

fn parse_cookie_header(header: &str) -> LingxiCookies {
    let mut out = LingxiCookies::default();
    for part in header.split(';') {
        let Some((k, v)) = part.trim().split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        match key {
            "wps_sid" => out.wps_sid = val.to_string(),
            "kso_sid" => out.kso_sid = val.to_string(),
            "uid" => out.uid = val.to_string(),
            _ => {}
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 响应解析（纯函数，便于单测）
// ---------------------------------------------------------------------------

fn hash_short(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    format!("{digest:x}")[..16].to_string()
}

fn beijing_today_str(now_ms: i64) -> String {
    let tz = FixedOffset::east_opt(8 * 3600).expect("UTC+8 valid");
    chrono::TimeZone::timestamp_millis_opt(&Utc, now_ms)
        .single()
        .unwrap_or_else(Utc::now)
        .with_timezone(&tz)
        .format("%Y-%m-%d")
        .to_string()
}

fn check_lingxi_response(status: u16, body_text: &str, action: &str) -> Result<Value> {
    if status == 401 || status == 403 {
        return Err(anyhow!(
            "WPS 灵犀登录态已失效（HTTP {status}），请重新从本机导入或登录"
        ));
    }
    let parsed: Value = serde_json::from_str(body_text).unwrap_or(Value::Null);
    if !(200..300).contains(&status) {
        return Err(anyhow!("{action}失败（HTTP {status}）"));
    }
    if let Some(res) = parsed["result"].as_str() {
        if res != "ok" {
            let msg = parsed["hint"]
                .as_str()
                .or_else(|| parsed["msg"].as_str())
                .unwrap_or(res);
            if res.contains("login") || res.contains("auth") || msg.contains("登录") {
                return Err(anyhow!("WPS 灵犀登录态已失效：{msg}"));
            }
            return Err(anyhow!("{action}失败：{msg}"));
        }
    }
    Ok(parsed)
}

fn parse_profile_response(body: &Value) -> (Option<String>, Option<String>) {
    let data = body.get("data").unwrap_or(body);
    let uid = data["uid"]
        .as_str()
        .map(str::to_string)
        .or_else(|| data["uid"].as_i64().map(|n| n.to_string()))
        .or_else(|| data["user_id"].as_str().map(str::to_string));
    let name = ["name", "nickname", "nickName"]
        .iter()
        .find_map(|k| data[*k].as_str())
        .or_else(|| body["name"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    (uid, name)
}

fn parse_tasks_status(body: &Value) -> CheckinStatus {
    let data = body.get("data").unwrap_or(body);
    let tasks = data["tasks"].as_array().cloned().unwrap_or_default();
    let Some(task) = tasks
        .iter()
        .find(|t| t["task_key"].as_str() == Some(TASK_DAILY_CHECK_IN))
    else {
        return CheckinStatus {
            state: ClaimState::NotAvailable,
            points: 0,
            streak_days: 0,
            message: "未找到 WPS 灵犀每日签到任务".to_string(),
            day_index: None,
            bonus_points: 0,
            days: Vec::new(),
        };
    };

    let extra = &task["extra"];
    let today_day = extra["today_day"].as_i64().map(|n| n as i32);
    let streak_days = extra["consecutive_days"].as_i64().unwrap_or(0) as i32;

    let mut days: Vec<CheckinDay> = extra["check_in_days"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|d| {
                    let day_no = d["day"].as_i64().unwrap_or(0) as i32;
                    let reward = d["reward"].as_i64().unwrap_or(0);
                    let status = d["status"].as_str().unwrap_or("");
                    CheckinDay {
                        day_no,
                        is_today: today_day == Some(day_no),
                        points: reward,
                        bonus_points: 0,
                        claimed: status == "claimed",
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    days.sort_by_key(|d| d.day_no);

    let today_entry = days.iter().find(|d| d.is_today);
    let task_status = task["status"].as_str().unwrap_or("").to_ascii_lowercase();
    let claimed = matches!(task_status.as_str(), "claimed" | "done" | "finished")
        || today_entry.map(|d| d.claimed).unwrap_or(false);
    let today_points = extra["today_reward"]
        .as_i64()
        .filter(|n| *n > 0)
        .or_else(|| today_entry.map(|d| d.points))
        .unwrap_or(100);

    let state = if claimed {
        ClaimState::Claimed
    } else {
        ClaimState::Claimable
    };
    let message = if claimed {
        format!("今日已签 +{today_points} 智点（连签 {} 天）", streak_days.max(1))
    } else {
        format!("今日可领 +{today_points} 智点（已连签 {streak_days} 天）")
    };

    CheckinStatus {
        state,
        points: today_points,
        streak_days,
        message,
        day_index: today_day,
        bonus_points: 0,
        days,
    }
}

fn parse_expire_ms(v: &Value) -> i64 {
    if let Some(n) = v.as_i64() {
        return if n <= 0 {
            0
        } else if n < 100_000_000_000 {
            n * 1000
        } else {
            n
        };
    }
    if let Some(s) = v.as_str() {
        let trimmed = s.trim();
        if let Ok(n) = trimmed.parse::<i64>() {
            return if n < 100_000_000_000 { n * 1000 } else { n };
        }
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(trimmed) {
            return dt.timestamp_millis();
        }
    }
    0
}

fn parse_balance_quota(body: &Value, now_ms: i64) -> Quota {
    let data = body.get("data").unwrap_or(body);
    let total_balance = data["total_balance"]
        .as_f64()
        .or_else(|| data["total_balance"].as_i64().map(|n| n as f64))
        .unwrap_or(0.0)
        .max(0.0);

    let mut items = Vec::new();
    let (bonus_granted, bonus_consumed, bonus_expiry) = collect_lingxi_items(
        data.get("bonus_credits"),
        CREDIT_KIND_BENEFIT,
        "灵犀智点",
        now_ms,
        &mut items,
    );
    let (purchased_granted, purchased_consumed, purchased_expiry) = collect_lingxi_items(
        data.get("purchased_credits"),
        CREDIT_KIND_ADDON,
        "购买智点",
        now_ms,
        &mut items,
    );
    let granted_sum = bonus_granted + purchased_granted;
    let consumed_sum = bonus_consumed + purchased_consumed;
    let nearest_expiry = bonus_expiry.min(purchased_expiry);

    items.sort_by_key(|i| {
        if i.expire_at_ms > 0 {
            i.expire_at_ms
        } else {
            i64::MAX
        }
    });

    let total_granted = granted_sum.max(total_balance + consumed_sum);
    let credit_groups = if !items.is_empty() {
        vec![CreditGroup {
            kind: CREDIT_KIND_BENEFIT.to_string(),
            name: "灵犀智点".to_string(),
            total: total_granted,
            used: consumed_sum,
            remaining: total_balance,
            count: items.len() as i64,
            time_ms: if nearest_expiry != i64::MAX {
                nearest_expiry
            } else {
                0
            },
            uses_expiry: nearest_expiry != i64::MAX,
        }]
    } else {
        Vec::new()
    };

    Quota {
        total_granted,
        total_consumed: consumed_sum,
        total_remaining: total_balance,
        items,
        message: String::new(),
        expiring_amount: 0.0,
        refresh_at_ms: 0,
        credit_groups,
    }
}

/// 收集赠送 / 购买智点批次，返回 (发放合计, 已消耗合计, 最近到期毫秒)。
fn collect_lingxi_items(
    grants: Option<&Value>,
    credit_type: &str,
    fallback_name: &str,
    now_ms: i64,
    items: &mut Vec<CreditItem>,
) -> (f64, f64, i64) {
    let mut granted_sum = 0.0_f64;
    let mut consumed_sum = 0.0_f64;
    let mut nearest_expiry = i64::MAX;
    let Some(grants) = grants.and_then(Value::as_array) else {
        return (granted_sum, consumed_sum, nearest_expiry);
    };
    for g in grants {
        let remaining = g["balance"].as_f64().unwrap_or(0.0).max(0.0);
        let granted = g["value"]
            .as_f64()
            .or_else(|| g["total"].as_f64())
            .unwrap_or(remaining)
            .max(remaining);
        let consumed = g["consumed"]
            .as_f64()
            .unwrap_or((granted - remaining).max(0.0))
            .max(0.0);
        let expire_ms = parse_expire_ms(&g["expire_time"]);
        if remaining <= 0.0 && consumed <= 0.0 {
            continue;
        }
        if remaining > 0.0 && expire_ms > now_ms {
            nearest_expiry = nearest_expiry.min(expire_ms);
        }
        granted_sum += granted;
        consumed_sum += consumed;
        let name = g["name"]
            .as_str()
            .or_else(|| g["source"].as_str())
            .unwrap_or(fallback_name)
            .to_string();
        items.push(CreditItem {
            credit_type: credit_type.to_string(),
            granted,
            consumed,
            remaining,
            granted_at_ms: parse_expire_ms(&g["create_time"]),
            expire_at_ms: expire_ms,
            package_name: name,
            refresh_at_ms: 0,
        });
    }
    (granted_sum, consumed_sum, nearest_expiry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 解析七天签到表与待领取状态() {
        let body = json!({
            "result": "ok",
            "data": {
                "total_claimed_credits": 500,
                "tasks": [
                    {
                        "task_key": "daily_check_in",
                        "status": "incomplete",
                        "extra": {
                            "today_day": 3,
                            "consecutive_days": 2,
                            "check_in_days": [
                                {"day": 1, "reward": 100, "status": "claimed"},
                                {"day": 2, "reward": 100, "status": "claimed"},
                                {"day": 3, "reward": 100, "status": "available"},
                                {"day": 7, "reward": 200, "status": "locked"}
                            ]
                        }
                    }
                ]
            }
        });
        let status = parse_tasks_status(&body);
        assert_eq!(status.state, ClaimState::Claimable);
        assert_eq!(status.points, 100);
        assert_eq!(status.streak_days, 2);
        assert_eq!(status.day_index, Some(3));
        assert_eq!(status.days.len(), 4);
        assert!(status.days[2].is_today && !status.days[2].claimed);
    }

    #[test]
    fn 解析智点余额与逐笔到期明细() {
        let now_ms = 1_760_000_000_000_i64;
        let body = json!({
            "result": "ok",
            "data": {
                "total_balance": 260,
                "bonus_credits": [
                    {"balance": 100, "value": 100, "consumed": 0, "expire_time": 1_760_200_000, "name": "签到奖励"},
                    {"balance": 160, "value": 200, "consumed": 40, "expire_time": 1_760_100_000, "name": "体验智点"}
                ]
            }
        });
        let quota = parse_balance_quota(&body, now_ms);
        assert_eq!(quota.total_remaining, 260.0);
        assert_eq!(quota.total_consumed, 40.0);
        assert_eq!(quota.total_granted, 300.0);
        assert_eq!(quota.items.len(), 2);
        assert_eq!(quota.items[0].package_name, "体验智点");
        assert_eq!(quota.credit_groups[0].time_ms, 1_760_100_000_000);
        assert!(quota.credit_groups[0].uses_expiry);
    }

    #[test]
    fn 购买智点也计入发放与消耗() {
        let now_ms = 1_760_000_000_000_i64;
        let body = json!({
            "result": "ok",
            "data": {
                "total_balance": 280,
                "bonus_credits": [
                    {"balance": 100, "value": 100, "consumed": 0, "expire_time": 1_760_200_000}
                ],
                "purchased_credits": [
                    {"balance": 180, "value": 200, "consumed": 20, "expire_time": 1_760_300_000}
                ]
            }
        });
        let quota = parse_balance_quota(&body, now_ms);
        assert_eq!(quota.total_remaining, 280.0);
        assert_eq!(quota.total_consumed, 20.0);
        assert_eq!(quota.total_granted, 300.0);
        assert_eq!(quota.items.len(), 2);
        assert!(quota
            .items
            .iter()
            .any(|i| i.credit_type == CREDIT_KIND_ADDON && i.consumed == 20.0));
        assert_eq!(quota.credit_groups[0].used, 20.0);
        assert_eq!(quota.credit_groups[0].remaining, 280.0);
    }

    #[test]
    fn 兼容剥离chromium130域哈希前缀() {
        let host = "lingxi.wps.cn";
        let mut raw = Sha256::digest(host.as_bytes()).to_vec();
        raw.extend_from_slice(b"V02S_test_sid");
        assert_eq!(extract_cookie_plaintext(&raw, host), "V02S_test_sid");
        assert_eq!(extract_cookie_plaintext(b"plain_sid", host), "plain_sid");
    }

    #[test]
    fn 认证失效返回清晰错误() {
        let err = check_lingxi_response(401, "", "查询").unwrap_err();
        assert!(err.to_string().contains("登录态已失效"));
    }

    #[tokio::test]
    #[ignore = "依赖本机 WPS 灵犀登录态与真实网络，只读探测"]
    async fn 本机灵犀只读探测() {
        let p = LingxiProvider::new();
        let local = LingxiProvider::read_local_cookies();
        match &local {
            Ok(Some(c)) => println!(
                "LOCAL_COOKIES found=true has_wps={} has_kso={} has_uid={}",
                !c.wps_sid.is_empty(),
                !c.kso_sid.is_empty(),
                !c.uid.is_empty()
            ),
            Ok(None) => println!("LOCAL_COOKIES found=false"),
            Err(e) => println!("LOCAL_COOKIES err={e}"),
        }
        let found = p.discover().await;
        println!("DISCOVER={:?}", found.as_ref().map(|v| v.len()));
        let Ok(found) = found else { return; };
        for (acc, cred) in &found {
            println!("  account id={} label={} origin={}", acc.id, acc.label, acc.origin);
            let cookies = LingxiProvider::cookies_from_cred(acc, cred).expect("cookies");
            let today = beijing_today_str(Utc::now().timestamp_millis());
            let prof = p.get_json(PROFILE_PATH, &cookies, "profile").await;
            println!("  RAW profile={:?}", prof);
            let bal = p.get_json(BALANCE_PATH, &cookies, "balance").await;
            println!("  RAW balance={:?}", bal);
            let tasks = p.get_json(&format!("{TASKS_PATH}?date={today}"), &cookies, "tasks").await;
            if let Ok(v) = &tasks {
                let s = v.to_string();
                println!("  RAW tasks(trunc)={}", &s[..s.len().min(1000)]);
            } else {
                println!("  RAW tasks err={:?}", tasks);
            }
            let st = p.status(acc, cred).await;
            println!("  STATUS={:?}", st);
            let q = p.quota(acc, cred).await;
            println!("  QUOTA={:?}", q);
        }
    }

    #[tokio::test]
    #[ignore = "真实领取本机 WPS 灵犀今日智点，需显式运行"]
    async fn 本机灵犀实测领取今日智点() {
        let p = LingxiProvider::new();
        let found = p.discover().await.expect("discover failed");
        let (acc, cred) = found.first().expect("no local lingxi account");
        let before_q = p.quota(acc, cred).await;
        let before_s = p.status(acc, cred).await.expect("before status");
        println!("BEFORE status={:?} quota={:?}", before_s, before_q);
        let outcome = p.claim(acc, cred).await.expect("claim failed");
        println!("CLAIM outcome={:?}", outcome);
        let after_q = p.quota(acc, cred).await;
        let after_s = p.status(acc, cred).await.expect("after status");
        println!("AFTER status={:?} quota={:?}", after_s, after_q);
    }
}
