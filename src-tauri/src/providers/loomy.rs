//! 讯飞 Loomy（iFlytek Loomy）适配器。
//!
//! 产品标识：`loomy`，官网 `https://loomy.xunfei.cn/`。
//!
//! 协议说明（综合开源项目 `hxgh776/dsh-connect-loomy`、`L0NE-6/Loomy-Daily`、
//! `NextAgentX/qoder-trae-workbuddy-switch` 实测协议整理）：
//!   * **本机登录态（只读，不回写）**：
//!     - **现行 v2（2.x）**：`<userData>/Cache/official-models/session.enc`
//!       （Electron `safeStorage` `v10` 加密 JSON，macOS 钥匙串服务 `Loomy Safe Storage`），
//!       结构为 `{ version, account: { userId, serviceUrl }, value: { userId, session, baseUrl, expiresAt } }`；
//!       可选读取 `<userData>/Cache/auth/profile.json` 补全昵称/手机号。
//!     - **旧版 v1（0.9.x）**：`<userData>/auth-session.json`（明文 JSON：
//!       `{ session, userid, phone, updatedAt }`），Windows 常见路径为
//!       `C:\Users\Public\Loomy\<sha256(username)前12位>\userData\auth-session.json`。
//!   * **积分与签到网关**：`https://loomyad.xunfei.cn`
//!     - 鉴权头同时带 `Authorization: Bearer <session>` 与 `token: <session>`，
//!       并附带 W3C `traceparent`（官方网关缺失可能挂起）；
//!     - `GET  /api/v1/user/identity` — 轻量鉴权探针；
//!     - `GET  /api/v1/points/records?pageNo=1&pageSize=20&recordType=all` — 余额与流水
//!       （`balance` 常驻余额、`dailyBalance` 当日赠送余额、`availableBalance` 总可用余额、`list[]`）；
//!     - `POST /api/v1/points/first-login` — 刷新/领取每日赠送积分（按天幂等，`code == "000000"`）；
//!     - 登录失效判定：HTTP 401/403，或业务码 `code` 为 `"020002"` / `"100002"`。

use anyhow::{anyhow, Result};
use async_trait::async_trait;
use chrono::{FixedOffset, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::core::os_crypt;
use crate::core::platform::appdata;
use crate::core::provider::{
    Account, CheckinStatus, ClaimMode, ClaimOutcome, ClaimState, CreditGroup, CreditItem, Provider,
    Quota, CREDIT_KIND_BENEFIT, CREDIT_KIND_PLAN_BASE,
};

const DEFAULT_BASE_URL: &str = "https://loomyad.xunfei.cn";
const RECORDS_PATH: &str = "/api/v1/points/records";
const RECORDS_PAGE_SIZE: u32 = 100;
const RECORDS_MAX_PAGES: u32 = 50;
const FIRST_LOGIN_PATH: &str = "/api/v1/points/first-login";
const IDENTITY_PATH: &str = "/api/v1/user/identity";
const LOOMY_VERSION_HEADER: &str = "0.9.39";

const LEGACY_SESSION_FILE: &str = "auth-session.json";
const V2_SESSION_CANDIDATES: [&str; 2] = [
    "Cache/official-models/session.enc",
    "cache/official-models/session.enc",
];
const V2_PROFILE_CANDIDATES: [&str; 2] = ["Cache/auth/profile.json", "cache/auth/profile.json"];

/// 串行化 Loomy 当日 `first-login` 确认记录的读写，避免多账号并发相互覆盖。
static DAILY_CLAIMS_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct DailyClaimRecord {
    /// 已由服务端 `first-login` 确认过当日周期的北京日期（`YYYY-MM-DD`）
    date: String,
    /// 当日每日赠送额度（来自 `first-login` 的 `dailyQuota` 或 `dailyBalance`）
    #[serde(default)]
    daily_quota: i64,
}

fn daily_claims_file() -> PathBuf {
    crate::core::paths::data_dir().join("loomy_daily_claims.json")
}

fn load_daily_claims(path: &Path) -> BTreeMap<String, DailyClaimRecord> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn record_daily_claim_at(path: &Path, account_id: &str, date: &str, daily_quota: i64) {
    let mut records = load_daily_claims(path);
    let next = DailyClaimRecord {
        date: date.to_string(),
        daily_quota: daily_quota.max(0),
    };
    if records.get(account_id) == Some(&next) {
        return;
    }
    records.insert(account_id.to_string(), next);
    if let Ok(text) = serde_json::to_string_pretty(&records) {
        let _ = crate::core::paths::atomic_write(path, text.as_bytes());
    }
}

fn confirmed_today_record(account_id: &str, today_bj: &str) -> Option<DailyClaimRecord> {
    let _guard = DAILY_CLAIMS_LOCK.lock().unwrap();
    load_daily_claims(&daily_claims_file())
        .remove(account_id)
        .filter(|r| r.date == today_bj)
}

fn mark_daily_claim_confirmed(account_id: &str, today_bj: &str, daily_quota: i64) {
    let _guard = DAILY_CLAIMS_LOCK.lock().unwrap();
    record_daily_claim_at(&daily_claims_file(), account_id, today_bj, daily_quota);
}

/// Loomy 平台内部路径辅助（遵循 AGENTS.md：平台分支只留在 platform 层或 provider 内部子模块）。
mod platform_paths {
    use super::*;

    /// Windows 旧版 Loomy（0.9.x）把配置放在 `C:\Users\Public\Loomy\<sha256(username)[0..12]>\userData`。
    #[cfg(windows)]
    pub(super) fn legacy_public_roots() -> Vec<PathBuf> {
        let username = std::env::var("USERNAME").unwrap_or_default();
        let trimmed = username.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        let digest = Sha256::digest(trimmed.as_bytes());
        let short_hash = format!("{digest:x}");
        let prefix = &short_hash[..12];
        let public = std::env::var_os("PUBLIC")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Users\Public"));
        let root = public.join("Loomy").join(prefix);
        vec![root.join("userData"), root]
    }

    #[cfg(not(windows))]
    pub(super) fn legacy_public_roots() -> Vec<PathBuf> {
        Vec::new()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LocalSession {
    user_id: String,
    session: String,
    label: String,
    phone: String,
    base_url: String,
    expires_at_ms: i64,
    origin: &'static str,
}

pub struct LoomyProvider {
    http: reqwest::Client,
}

impl LoomyProvider {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .user_agent(format!("Loomy/{LOOMY_VERSION_HEADER}"))
            .build()
            .unwrap_or_default();
        Self { http }
    }

    /// 候选 userData 目录（只做 stat，不做全盘扫描）。
    pub fn candidate_roots() -> Vec<PathBuf> {
        let mut roots = Vec::new();
        if let Some(home) = dirs::home_dir() {
            roots.push(home.join(".loomy"));
        }
        if let Some(roaming) = appdata::roaming() {
            for rel in [
                "Loomy",
                "loomy",
                "iFlytek/Loomy",
                "iFlytek/loomy",
                "讯飞办公助手",
                "iflytek-loomy",
            ] {
                roots.push(roaming.join(rel));
            }
        }
        roots.extend(platform_paths::legacy_public_roots());
        roots
    }

    fn discover_local_session() -> Option<LocalSession> {
        for root in Self::candidate_roots() {
            if !root.is_dir() {
                continue;
            }
            if let Some(found) = Self::read_v2_session(&root) {
                return Some(found);
            }
            if let Some(found) = Self::read_v1_session(&root) {
                return Some(found);
            }
        }
        None
    }

    fn read_v2_session(root: &Path) -> Option<LocalSession> {
        let enc_path = V2_SESSION_CANDIDATES
            .iter()
            .map(|rel| root.join(rel))
            .find(|p| p.is_file())?;
        let raw = std::fs::read(&enc_path).ok()?;
        let local_state = root.join("Local State");
        let plain = if raw.starts_with(b"v10") {
            let key = os_crypt::read_key(&local_state).ok()?;
            os_crypt::decrypt(&key, &raw).ok()?
        } else {
            raw
        };
        let text = String::from_utf8(plain).ok()?;
        let profile = V2_PROFILE_CANDIDATES
            .iter()
            .map(|rel| root.join(rel))
            .find_map(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str::<Value>(&s).ok());
        parse_v2_session_json(&text, profile.as_ref())
    }

    fn read_v1_session(root: &Path) -> Option<LocalSession> {
        let path = root.join(LEGACY_SESSION_FILE);
        if !path.is_file() {
            return None;
        }
        let text = std::fs::read_to_string(&path).ok()?;
        parse_v1_session_json(&text)
    }

    /// 优先用本机同一账号的新鲜 session，避免客户端轮换后池中旧值过期。
    fn current_session(account: &Account, cred: &Value) -> Result<(String, String)> {
        if let Some(local) = Self::discover_local_session() {
            if !local.user_id.is_empty() && local.user_id == account.id && !local.session.is_empty()
            {
                return Ok((local.session, sanitize_base_url(&local.base_url)));
            }
        }
        let session = cred["session"]
            .as_str()
            .or_else(|| cred["token"].as_str())
            .or_else(|| cred["access_token"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("缺少 Loomy 登录 session，请重新从本机导入"))?
            .to_string();
        let base_url = cred["base_url"]
            .as_str()
            .map(sanitize_base_url)
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
        Ok((session, base_url))
    }

    fn auth_headers(session: &str) -> Result<reqwest::header::HeaderMap> {
        let mut headers = reqwest::header::HeaderMap::new();
        let bearer = format!("Bearer {session}")
            .parse::<reqwest::header::HeaderValue>()
            .map_err(|_| anyhow!("Loomy session 含非法字符"))?;
        let token_val = session
            .parse::<reqwest::header::HeaderValue>()
            .map_err(|_| anyhow!("Loomy session 含非法字符"))?;
        headers.insert(reqwest::header::AUTHORIZATION, bearer);
        headers.insert("token", token_val);
        headers.insert(
            "traceparent",
            generate_traceparent()
                .parse()
                .expect("traceparent format is valid ASCII"),
        );
        headers.insert("loomy-version", LOOMY_VERSION_HEADER.parse().unwrap());
        headers.insert(reqwest::header::ACCEPT, "application/json".parse().unwrap());
        Ok(headers)
    }

    async fn fetch_records_page(
        &self,
        session: &str,
        base_url: &str,
        page: u32,
    ) -> Result<Value> {
        let url = format!(
            "{}{}?pageNo={}&pageSize={}&recordType=all",
            base_url.trim_end_matches('/'),
            RECORDS_PATH,
            page.max(1),
            RECORDS_PAGE_SIZE
        );
        let resp = self
            .http
            .get(&url)
            .headers(Self::auth_headers(session)?)
            .send()
            .await
            .map_err(|e| anyhow!("请求 Loomy 积分记录失败：{e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        check_http_and_envelope(status.as_u16(), &text, "查询 Loomy 积分")
    }

    async fn fetch_records(&self, session: &str, base_url: &str) -> Result<Value> {
        self.fetch_records_page(session, base_url, 1).await
    }

    /// 拉全量流水：常驻积分的累计消耗需要汇总历史扣分记录，单页会漏算且越用越漂。
    async fn fetch_all_records(&self, session: &str, base_url: &str) -> Result<Value> {
        let mut body = self.fetch_records_page(session, base_url, 1).await?;
        let total = body["data"]["total"].as_i64().unwrap_or(0).max(0) as usize;
        let mut rows = body["data"]["list"].as_array().cloned().unwrap_or_default();
        let mut page = 2u32;
        while rows.len() < total && page <= RECORDS_MAX_PAGES {
            let next = self.fetch_records_page(session, base_url, page).await?;
            let part = next["data"]["list"].as_array().cloned().unwrap_or_default();
            if part.is_empty() {
                break;
            }
            rows.extend(part);
            page += 1;
        }
        if let Some(data) = body.get_mut("data").and_then(Value::as_object_mut) {
            data.insert("list".to_string(), Value::Array(rows));
        }
        Ok(body)
    }

    #[allow(dead_code)]
    async fn probe_identity(&self, session: &str, base_url: &str) -> Result<Value> {
        let url = format!("{}{}", base_url.trim_end_matches('/'), IDENTITY_PATH);
        let resp = self
            .http
            .get(&url)
            .headers(Self::auth_headers(session)?)
            .send()
            .await
            .map_err(|e| anyhow!("请求 Loomy 身份接口失败：{e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        check_http_and_envelope(status.as_u16(), &text, "核验 Loomy 登录态")
    }
}

#[async_trait]
impl Provider for LoomyProvider {
    fn id(&self) -> &'static str {
        "loomy"
    }

    fn display_name(&self) -> &'static str {
        "讯飞 Loomy"
    }

    fn accent(&self) -> &'static str {
        "#2f6bff"
    }

    fn docs_url(&self) -> &'static str {
        "https://loomy.xunfei.cn/docs/user-guide/credits"
    }

    fn claim_mode(&self) -> ClaimMode {
        ClaimMode::Auto
    }

    async fn discover(&self) -> Result<Vec<(Account, Value)>> {
        let Some(local) = Self::discover_local_session() else {
            return Ok(Vec::new());
        };
        let account_id = if local.user_id.is_empty() {
            hash_short(&local.session)
        } else {
            local.user_id.clone()
        };
        let account = Account {
            id: account_id,
            provider: "loomy".to_string(),
            label: local.label,
            created_at: Utc::now().timestamp(),
            last_used: None,
            origin: local.origin.to_string(),
        };
        let cred = json!({
            "session": local.session,
            "uid": local.user_id,
            "phone": local.phone,
            "base_url": sanitize_base_url(&local.base_url),
            "expires_at_ms": local.expires_at_ms,
        });
        Ok(vec![(account, cred)])
    }

    async fn status(&self, account: &Account, cred: &Value) -> Result<CheckinStatus> {
        let (session, base_url) = Self::current_session(account, cred)?;
        let payload = self.fetch_records(&session, &base_url).await?;
        let today = beijing_today_str(Utc::now().timestamp_millis());
        let confirmed = confirmed_today_record(&account.id, &today);
        Ok(parse_status_from_records(&payload, &today, confirmed.as_ref()))
    }

    async fn claim(&self, account: &Account, cred: &Value) -> Result<ClaimOutcome> {
        let (session, base_url) = Self::current_session(account, cred)?;
        let today = beijing_today_str(Utc::now().timestamp_millis());
        let confirmed = confirmed_today_record(&account.id, &today);
        let before_daily = self
            .fetch_records(&session, &base_url)
            .await
            .ok()
            .map(|v| {
                let s = parse_status_from_records(&v, &today, confirmed.as_ref());
                (s.state == ClaimState::Claimed, s.points)
            });

        let url = format!("{}{}", base_url.trim_end_matches('/'), FIRST_LOGIN_PATH);
        let resp = self
            .http
            .post(&url)
            .headers(Self::auth_headers(&session)?)
            .json(&json!({}))
            .send()
            .await
            .map_err(|e| anyhow!("请求 Loomy 每日积分接口失败：{e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        let payload = check_http_and_envelope(status.as_u16(), &text, "领取 Loomy 每日积分")?;
        let outcome = parse_claim_outcome(&payload, &today, before_daily);
        if outcome.state == ClaimState::Claimed {
            let quota = extract_claim_daily_quota(&payload).max(outcome.points);
            mark_daily_claim_confirmed(&account.id, &today, quota);
        }
        Ok(outcome)
    }

    async fn quota(&self, account: &Account, cred: &Value) -> Result<Quota> {
        let (session, base_url) = Self::current_session(account, cred)?;
        let payload = self.fetch_all_records(&session, &base_url).await?;
        let now_ms = Utc::now().timestamp_millis();
        Ok(parse_quota_from_records(&payload, now_ms))
    }
}

// ---------------------------------------------------------------------------
// 协议解析（纯函数，便于单测）
// ---------------------------------------------------------------------------

fn generate_traceparent() -> String {
    let u1 = uuid::Uuid::new_v4().simple().to_string();
    let u2 = uuid::Uuid::new_v4().simple().to_string();
    format!("00-{u1}-{}-01", &u2[..16])
}

fn hash_short(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    let hex = format!("{digest:x}");
    hex[..16].to_string()
}

fn mask_phone(phone: &str) -> String {
    let digits: String = phone.trim().chars().collect();
    if digits.len() >= 7 {
        format!("{}****{}", &digits[..3], &digits[digits.len() - 4..])
    } else {
        digits
    }
}

fn sanitize_base_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    // 仅允许官方域，防止配置异常时把 session 发往未知主机
    if trimmed.starts_with("https://loomyad.xunfei.cn") {
        trimmed
            .strip_suffix("/api/v1")
            .unwrap_or(trimmed)
            .to_string()
    } else {
        DEFAULT_BASE_URL.to_string()
    }
}

fn json_f64(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_i64().map(|n| n as f64))
        .or_else(|| v.as_u64().map(|n| n as f64))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        .filter(|n| n.is_finite())
}

fn json_i64(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_u64().and_then(|u| i64::try_from(u).ok()))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
}

fn parse_iso_or_ms(v: &Value) -> i64 {
    if let Some(n) = json_i64(v) {
        return if n <= 0 {
            0
        } else if n < 100_000_000_000 {
            n * 1000
        } else {
            n
        };
    }
    if let Some(s) = v.as_str() {
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s.trim()) {
            return dt.timestamp_millis();
        }
    }
    0
}

fn parse_v1_session_json(raw: &str) -> Option<LocalSession> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let session = v["session"].as_str()?.trim();
    if session.is_empty() {
        return None;
    }
    let user_id = v["userid"]
        .as_str()
        .or_else(|| v["userId"].as_str())
        .or_else(|| v["user_id"].as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let phone = v["phone"].as_str().unwrap_or("").trim().to_string();
    let label = if !phone.is_empty() {
        mask_phone(&phone)
    } else if !user_id.is_empty() {
        format!("Loomy {}", &user_id[..user_id.len().min(8)])
    } else {
        "Loomy 账号".to_string()
    };
    Some(LocalSession {
        user_id,
        session: session.to_string(),
        label,
        phone,
        base_url: DEFAULT_BASE_URL.to_string(),
        expires_at_ms: 0,
        origin: "本机 Loomy 登录态",
    })
}

fn parse_v2_session_json(raw: &str, profile: Option<&Value>) -> Option<LocalSession> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let val = v.get("value").unwrap_or(&v);
    let session = val["session"].as_str()?.trim();
    if session.is_empty() {
        return None;
    }
    let user_id = val["userId"]
        .as_str()
        .or_else(|| v["account"]["userId"].as_str())
        .or_else(|| val["userid"].as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let base_url = val["baseUrl"]
        .as_str()
        .or_else(|| v["account"]["serviceUrl"].as_str())
        .map(sanitize_base_url)
        .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
    let expires_at_ms = parse_iso_or_ms(&val["expiresAt"]);

    let profile_name = profile.and_then(|p| {
        ["nickname", "name", "nickName", "userName", "username"]
            .iter()
            .find_map(|k| {
                p["profile"][k]
                    .as_str()
                    .or_else(|| p[k].as_str())
                    .or_else(|| p["user"][k].as_str())
            })
            .map(str::trim)
            .filter(|s| !s.is_empty())
    });
    let phone = profile
        .and_then(|p| {
            p["identity"]["maskedPhone"]
                .as_str()
                .or_else(|| p["phone"].as_str())
                .or_else(|| p["mobile"].as_str())
                .or_else(|| p["user"]["phone"].as_str())
        })
        .unwrap_or("")
        .trim()
        .to_string();

    let label = if let Some(name) = profile_name {
        name.to_string()
    } else if !phone.is_empty() {
        mask_phone(&phone)
    } else if !user_id.is_empty() {
        format!("Loomy {}", &user_id[..user_id.len().min(8)])
    } else {
        "Loomy 账号".to_string()
    };

    Some(LocalSession {
        user_id,
        session: session.to_string(),
        label,
        phone,
        base_url,
        expires_at_ms,
        origin: "本机 Loomy 登录态",
    })
}

fn check_http_and_envelope(status: u16, body_text: &str, action: &str) -> Result<Value> {
    let parsed: Value = serde_json::from_str(body_text).unwrap_or(Value::Null);
    let code = parsed["code"]
        .as_str()
        .map(str::trim)
        .unwrap_or_default()
        .to_string();
    if status == 401 || status == 403 || matches!(code.as_str(), "020002" | "100002") {
        return Err(anyhow!(
            "Loomy 登录态已失效，请在 Loomy 客户端重新登录后再导入"
        ));
    }
    if !(200..300).contains(&status) {
        return Err(anyhow!("{action}失败（HTTP {status}）"));
    }
    if !code.is_empty() && code != "000000" {
        let desc = parsed["desc"]
            .as_str()
            .or_else(|| parsed["message"].as_str())
            .unwrap_or("");
        return Err(anyhow!("{action}失败（code={code}）：{desc}"));
    }
    Ok(parsed)
}

fn beijing_offset() -> FixedOffset {
    FixedOffset::east_opt(8 * 3600).expect("UTC+8 valid")
}

fn beijing_today_str(now_ms: i64) -> String {
    let dt = Utc
        .timestamp_millis_opt(now_ms)
        .single()
        .unwrap_or_else(Utc::now)
        .with_timezone(&beijing_offset());
    dt.format("%Y-%m-%d").to_string()
}

fn row_created_is_today(created: &Value, today_bj: &str) -> bool {
    if let Some(s) = created.as_str() {
        return s.starts_with(today_bj);
    }
    if let Some(n) = json_i64(created) {
        let ms = if n < 100_000_000_000 { n * 1000 } else { n };
        return beijing_today_str(ms) == today_bj;
    }
    false
}

fn beijing_end_of_day_ms(now_ms: i64) -> i64 {
    let tz = beijing_offset();
    let dt = Utc
        .timestamp_millis_opt(now_ms)
        .single()
        .unwrap_or_else(Utc::now)
        .with_timezone(&tz);
    let date = dt.date_naive();
    let end = date.and_hms_opt(23, 59, 59).unwrap();
    tz.from_local_datetime(&end)
        .single()
        .map(|d| d.timestamp_millis())
        .unwrap_or(0)
}

fn parse_status_from_records(
    payload: &Value,
    today_bj: &str,
    confirmed: Option<&DailyClaimRecord>,
) -> CheckinStatus {
    let data = payload.get("data").unwrap_or(payload);
    let daily_balance = json_f64(&data["dailyBalance"]).unwrap_or(0.0).max(0.0);
    let daily_balance_int = daily_balance.round() as i64;
    let mut today_daily_credit: i64 = 0;
    let mut has_today_daily_record = false;

    if let Some(list) = data["list"].as_array() {
        for row in list {
            let cycle = row["dailyCycleDate"].as_str().unwrap_or("");
            let is_today = cycle == today_bj || row_created_is_today(&row["createdAt"], today_bj);
            if !is_today {
                continue;
            }
            let dir = row["direction"].as_str().unwrap_or("");
            let src = row["consumeSource"].as_str().unwrap_or("").to_lowercase();
            let desc = row["description"].as_str().unwrap_or("");
            // 只有带每日来源的流水才算每日赠送：当天其它入账（如注册奖励）也带 dailyCycleDate，不能混算
            let is_daily = src.contains("daily") || desc.contains("每日") || desc.contains("签到");
            if dir.eq_ignore_ascii_case("credit") && is_daily {
                has_today_daily_record = true;
                today_daily_credit += json_f64(&row["pointsActual"])
                    .unwrap_or(0.0)
                    .abs()
                    .round() as i64;
            } else if dir.eq_ignore_ascii_case("debit") && src.contains("daily") {
                // 今天已经花过今日每日池，说明今日每日积分已经发放过了
                has_today_daily_record = true;
            }
        }
    }

    // `GET /api/v1/points/records` 不返回顶层 `dailyCycleDate`，且服务端不落每日赠送流水。
    // 跨零点后仅凭 `dailyBalance > 0` 无法区分昨日残余与今日已刷新，必须具备今日流水或
    // 今日 `first-login` 服务端确认记录才判为已领取，避免 0 点直接误显「已签到」并跳过刷新。
    let confirmed_today = confirmed.filter(|r| r.date == today_bj);
    if has_today_daily_record || confirmed_today.is_some() {
        let confirmed_quota = confirmed_today.map(|r| r.daily_quota).unwrap_or(0);
        let pts = if today_daily_credit > 0 {
            today_daily_credit
        } else if confirmed_quota > 0 {
            confirmed_quota
        } else {
            daily_balance_int
        };
        CheckinStatus {
            state: ClaimState::Claimed,
            points: pts,
            streak_days: 0,
            message: format!("今日每日积分已领取（当前今日剩余 {daily_balance_int}）"),
            day_index: None,
            bonus_points: 0,
            days: Vec::new(),
        }
    } else {
        let message = if daily_balance_int > 0 {
            format!("今日每日积分待刷新确认（每日池当前 {daily_balance_int}）")
        } else {
            "今日每日赠送积分待领取".to_string()
        };
        CheckinStatus {
            state: ClaimState::Claimable,
            points: daily_balance_int,
            streak_days: 0,
            message,
            day_index: None,
            bonus_points: 0,
            days: Vec::new(),
        }
    }
}

fn extract_claim_daily_quota(payload: &Value) -> i64 {
    let data = payload.get("data").unwrap_or(payload);
    json_f64(&data["dailyQuota"])
        .or_else(|| json_f64(&data["data"]["dailyQuota"]))
        .or_else(|| json_f64(&data["dailyBalance"]))
        .or_else(|| json_f64(&data["data"]["dailyBalance"]))
        .map(|n| n.round() as i64)
        .unwrap_or(0)
        .max(0)
}

fn parse_claim_outcome(
    payload: &Value,
    today_bj: &str,
    before: Option<(bool, i64)>,
) -> ClaimOutcome {
    let data = payload.get("data").unwrap_or(payload);
    let cycle_date = data["dailyCycleDate"]
        .as_str()
        .or_else(|| data["data"]["dailyCycleDate"].as_str())
        .map(str::trim)
        .unwrap_or("");
    if !cycle_date.is_empty() && cycle_date != today_bj {
        return ClaimOutcome::failed(format!(
            "Loomy 服务端尚未切日（当前周期 {cycle_date}），请稍后重试"
        ));
    }

    let daily = json_f64(&data["dailyBalance"])
        .or_else(|| json_f64(&data["data"]["dailyBalance"]))
        .map(|n| n.round() as i64)
        .unwrap_or(0)
        .max(0);
    let quota = extract_claim_daily_quota(payload);
    let already_processed = data["alreadyProcessed"]
        .as_bool()
        .or_else(|| data["data"]["alreadyProcessed"].as_bool())
        .unwrap_or(false);
    let was_claimed = before.map(|(c, _)| c).unwrap_or(false);
    let points = if quota > 0 {
        quota
    } else if daily > 0 {
        daily
    } else {
        before.map(|(_, p)| p).unwrap_or(0)
    };

    if was_claimed {
        let message = if daily > 0 {
            format!("今日已领取过每日赠送积分（当前今日剩余 {daily}）")
        } else {
            "今日已领取过每日赠送积分".to_string()
        };
        ClaimOutcome::already(0, message)
    } else if already_processed {
        let message = if daily > 0 {
            format!("今日每日积分已确认到账（当前今日剩余 {daily}）")
        } else {
            "今日每日积分已确认到账".to_string()
        };
        ClaimOutcome::claimed(points, message)
    } else if daily > 0 {
        ClaimOutcome::claimed(
            points,
            format!("已领取每日赠送积分（当前今日剩余 {daily}）"),
        )
    } else {
        ClaimOutcome::claimed(points, "每日赠送积分已刷新".to_string())
    }
}

fn parse_quota_from_records(payload: &Value, now_ms: i64) -> Quota {
    let data = payload.get("data").unwrap_or(payload);
    let permanent = json_f64(&data["balance"]).unwrap_or(0.0).max(0.0);
    let daily = json_f64(&data["dailyBalance"]).unwrap_or(0.0).max(0.0);
    let available = json_f64(&data["availableBalance"])
        .unwrap_or(permanent + daily)
        .max(0.0);

    let today_bj = beijing_today_str(now_ms);
    let eod_ms = beijing_end_of_day_ms(now_ms);
    let mut today_daily_spent = 0.0_f64;
    let mut permanent_spent = 0.0_f64;

    if let Some(list) = data["list"].as_array() {
        for row in list {
            let dir = row["direction"].as_str().unwrap_or("");
            if !dir.eq_ignore_ascii_case("debit") {
                continue;
            }
            let src = row["consumeSource"].as_str().unwrap_or("").to_lowercase();
            let spent = json_f64(&row["pointsActual"]).unwrap_or(0.0).abs();
            if spent <= 0.0 {
                continue;
            }
            if src.contains("daily") {
                let cycle = row["dailyCycleDate"].as_str().unwrap_or("");
                let is_today = if !cycle.is_empty() {
                    cycle == today_bj
                } else {
                    row_created_is_today(&row["createdAt"], &today_bj)
                };
                if is_today {
                    today_daily_spent += spent;
                }
            } else if src.contains("permanent") {
                // 常驻池没有有效期，历史上所有常驻扣分都算累计消耗
                permanent_spent += spent;
            }
        }
    }
    let total_consumed = permanent_spent + today_daily_spent;

    let mut groups = Vec::new();
    let mut items = Vec::new();

    if daily > 0.0 || today_daily_spent > 0.0 {
        let daily_total = (daily + today_daily_spent).max(daily);
        groups.push(CreditGroup {
            kind: CREDIT_KIND_BENEFIT.to_string(),
            name: "每日赠送积分".to_string(),
            total: daily_total,
            used: today_daily_spent,
            remaining: daily,
            count: 1,
            time_ms: eod_ms,
            uses_expiry: true,
        });
        items.push(CreditItem {
            credit_type: CREDIT_KIND_BENEFIT.to_string(),
            granted: daily_total,
            consumed: today_daily_spent,
            remaining: daily,
            granted_at_ms: 0,
            expire_at_ms: eod_ms,
            package_name: "每日赠送积分（当日有效）".to_string(),
            refresh_at_ms: 0,
        });
    }

    if permanent > 0.0 || permanent_spent > 0.0 || groups.is_empty() {
        let permanent_total = permanent + permanent_spent;
        groups.push(CreditGroup {
            kind: CREDIT_KIND_PLAN_BASE.to_string(),
            name: "常驻积分".to_string(),
            total: permanent_total,
            used: permanent_spent,
            remaining: permanent,
            count: 1,
            time_ms: 0,
            uses_expiry: false,
        });
        items.push(CreditItem {
            credit_type: CREDIT_KIND_PLAN_BASE.to_string(),
            granted: permanent_total,
            consumed: permanent_spent,
            remaining: permanent,
            granted_at_ms: 0,
            expire_at_ms: 0,
            package_name: "常驻积分".to_string(),
            refresh_at_ms: 0,
        });
    }

    groups.sort_by_key(|g| CreditGroup::kind_order(&g.kind));

    Quota {
        total_granted: available + total_consumed,
        total_consumed,
        total_remaining: available,
        items,
        message: if daily > 0.0 {
            format!("含今日每日积分 {}（当日有效）", daily.round() as i64)
        } else {
            String::new()
        },
        expiring_amount: 0.0,
        refresh_at_ms: 0,
        credit_groups: groups,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v1明文会话能解析并脱敏手机号() {
        let raw = r#"{"session":"tok-abc-123","userid":"u_987654","phone":"13812345678","updatedAt":1760000000}"#;
        let s = parse_v1_session_json(raw).expect("应解析成功");
        assert_eq!(s.user_id, "u_987654");
        assert_eq!(s.session, "tok-abc-123");
        assert_eq!(s.label, "138****5678");
        assert_eq!(s.base_url, DEFAULT_BASE_URL);
    }

    #[test]
    fn v2解密会话能解析并合并profile昵称() {
        let raw = r#"{
            "version": 1,
            "account": {"userId": "u_v2_01", "serviceUrl": "https://loomyad.xunfei.cn/api/v1"},
            "value": {"userId": "u_v2_01", "session": "sess_v2", "baseUrl": "https://loomyad.xunfei.cn/api/v1", "expiresAt": "2026-12-30T00:00:00Z"}
        }"#;
        let profile = json!({"nickname": "星火测试号", "phone": "13900001111"});
        let s = parse_v2_session_json(raw, Some(&profile)).expect("应解析成功");
        assert_eq!(s.user_id, "u_v2_01");
        assert_eq!(s.session, "sess_v2");
        assert_eq!(s.label, "星火测试号");
        assert_eq!(s.base_url, "https://loomyad.xunfei.cn");
        assert!(s.expires_at_ms > 0);
    }

    #[test]
    fn 积分记录能拆出每日池与常驻池并判定今日已领() {
        let payload = json!({
            "code": "000000",
            "desc": "成功",
            "data": {
                "balance": 2000,
                "dailyBalance": 350,
                "availableBalance": 2350,
                "list": [
                    {
                        "direction": "credit",
                        "description": "每日赠送积分",
                        "pointsActual": 500,
                        "dailyCycleDate": "2026-12-22"
                    },
                    {
                        "direction": "debit",
                        "description": "DeepSeek 调用",
                        "pointsActual": 150,
                        "consumeSource": "daily",
                        "dailyCycleDate": "2026-12-22"
                    },
                    {
                        "direction": "debit",
                        "description": "历史扣分（不应计入今日）",
                        "pointsActual": 99,
                        "consumeSource": "daily",
                        "dailyCycleDate": "2026-11-12"
                    }
                ]
            }
        });
        let status = parse_status_from_records(&payload, "2026-12-22", None);
        assert_eq!(status.state, ClaimState::Claimed);
        assert_eq!(status.points, 500);

        let now_ms = chrono::DateTime::parse_from_rfc3339("2026-12-22T12:00:00+08:00")
            .unwrap()
            .timestamp_millis();
        let quota = parse_quota_from_records(&payload, now_ms);
        assert_eq!(quota.total_remaining, 2350.0);
        assert_eq!(quota.total_consumed, 150.0);
        assert_eq!(quota.credit_groups.len(), 2);
        let daily_group = quota
            .credit_groups
            .iter()
            .find(|g| g.kind == CREDIT_KIND_BENEFIT)
            .unwrap();
        assert_eq!(daily_group.total, 500.0);
        assert_eq!(daily_group.used, 150.0);
        assert_eq!(daily_group.remaining, 350.0);
        assert!(daily_group.uses_expiry && daily_group.time_ms > now_ms);
    }

    #[test]
    fn 常驻积分消耗计入已用且不影响每日池() {
        let payload = json!({
            "code": "000000",
            "data": {
                "balance": 3495,
                "dailyBalance": 5000,
                "availableBalance": 8495,
                "list": [
                    {"direction": "debit", "consumeSource": "permanent", "description": "模型调用扣分", "pointsActual": 1, "dailyCycleDate": "", "createdAt": 1798080627},
                    {"direction": "debit", "consumeSource": "permanent", "description": "模型调用扣分", "pointsActual": 1, "dailyCycleDate": "", "createdAt": 1798080626},
                    {"direction": "credit", "description": "新手任务-发送第一条消息", "pointsActual": 500, "dailyCycleDate": "2026-12-24", "createdAt": 1798080606},
                    {"direction": "debit", "consumeSource": "permanent", "description": "模型调用扣分", "pointsActual": 2, "dailyCycleDate": "", "createdAt": 1798080605},
                    {"direction": "debit", "consumeSource": "permanent", "description": "模型调用扣分", "pointsActual": 1, "dailyCycleDate": "", "createdAt": 1798080603},
                    {"direction": "credit", "description": "注册奖励", "pointsActual": 3000, "dailyCycleDate": "2026-12-24", "createdAt": 1798079153}
                ]
            }
        });
        let now_ms = 1_798_084_800_000_i64; // 2026-12-24 12:00 +08:00
        let quota = parse_quota_from_records(&payload, now_ms);
        assert_eq!(quota.total_remaining, 8495.0);
        assert_eq!(quota.total_consumed, 5.0);
        assert_eq!(quota.total_granted, 8500.0);
        let permanent = quota
            .credit_groups
            .iter()
            .find(|g| g.kind == CREDIT_KIND_PLAN_BASE)
            .unwrap();
        assert_eq!((permanent.total, permanent.used, permanent.remaining), (3500.0, 5.0, 3495.0));
        let daily = quota
            .credit_groups
            .iter()
            .find(|g| g.kind == CREDIT_KIND_BENEFIT)
            .unwrap();
        assert_eq!((daily.total, daily.used, daily.remaining), (5000.0, 0.0, 5000.0));
    }

    #[test]
    fn 注册奖励不会被误算成每日赠送积分() {
        let payload = json!({
            "code": "000000",
            "data": {
                "balance": 3000,
                "dailyBalance": 5000,
                "availableBalance": 8000,
                "list": [
                    {
                        "direction": "credit",
                        "description": "注册奖励",
                        "pointsActual": 3000,
                        "dailyCycleDate": "2026-12-24",
                        "createdAt": 1798079153
                    }
                ]
            }
        });
        let confirmed = DailyClaimRecord {
            date: "2026-12-24".to_string(),
            daily_quota: 5000,
        };
        let status = parse_status_from_records(&payload, "2026-12-24", Some(&confirmed));
        assert_eq!(status.state, ClaimState::Claimed);
        assert_eq!(status.points, 5000, "今日已领积分应取每日池额度，不能混入注册奖励");

        let unconfirmed = parse_status_from_records(&payload, "2026-12-24", None);
        assert_eq!(
            unconfirmed.state,
            ClaimState::Claimable,
            "无今日每日流水且未经 first-login 确认时，即使 dailyBalance > 0 也应待刷新确认"
        );
        assert_eq!(unconfirmed.points, 5000);

        let no_daily = json!({
            "code": "000000",
            "data": {
                "balance": 3000,
                "dailyBalance": 0,
                "availableBalance": 3000,
                "list": [
                    {
                        "direction": "credit",
                        "description": "注册奖励",
                        "pointsActual": 3000,
                        "dailyCycleDate": "2026-12-24",
                        "createdAt": 1798079153
                    }
                ]
            }
        });
        let pending = parse_status_from_records(&no_daily, "2026-12-24", None);
        assert_eq!(
            pending.state,
            ClaimState::Claimable,
            "非每日类入账不能把今日状态误判为已领取"
        );
    }

    #[test]
    fn 跨零点仅有昨日每日余额时判为待刷新_确认后判为已领取() {
        let payload = json!({
            "code": "000000",
            "data": {
                "balance": 6500,
                "dailyBalance": 5000,
                "availableBalance": 11500,
                "list": [
                    {
                        "direction": "debit",
                        "consumeSource": "daily",
                        "description": "模型调用扣分",
                        "pointsActual": 2,
                        "dailyCycleDate": "2026-12-23",
                        "createdAt": 1798012352
                    }
                ]
            }
        });
        let yesterday = DailyClaimRecord {
            date: "2026-12-25".to_string(),
            daily_quota: 5000,
        };
        let midnight = parse_status_from_records(&payload, "2026-12-26", Some(&yesterday));
        assert_eq!(
            midnight.state,
            ClaimState::Claimable,
            "跨零点后昨日确认记录失效，不能直接显示今日已签到"
        );
        assert_eq!(midnight.points, 5000);

        let today = DailyClaimRecord {
            date: "2026-12-26".to_string(),
            daily_quota: 5000,
        };
        let after = parse_status_from_records(&payload, "2026-12-26", Some(&today));
        assert_eq!(after.state, ClaimState::Claimed);
        assert_eq!(after.points, 5000);
    }

    #[test]
    fn first_login解析区分首次刷新_已处理确认与服务端未切日() {
        let fresh = json!({
            "code": "000000",
            "data": {
                "alreadyProcessed": false,
                "dailyBalance": 5000,
                "dailyQuota": 5000,
                "dailyCycleDate": "2026-12-26"
            }
        });
        let o1 = parse_claim_outcome(&fresh, "2026-12-26", Some((false, 5000)));
        assert_eq!(o1.state, ClaimState::Claimed);
        assert_eq!(o1.points, 5000);

        let confirmed = json!({
            "code": "000000",
            "data": {
                "alreadyProcessed": true,
                "dailyBalance": 5000,
                "dailyQuota": 5000,
                "dailyCycleDate": "2026-12-26"
            }
        });
        let o2 = parse_claim_outcome(&confirmed, "2026-12-26", Some((false, 5000)));
        assert_eq!(o2.state, ClaimState::Claimed);
        assert_eq!(o2.points, 5000);
        assert!(o2.message.contains("已确认到账"));

        let repeat = parse_claim_outcome(&confirmed, "2026-12-26", Some((true, 5000)));
        assert_eq!(repeat.state, ClaimState::Claimed);
        assert_eq!(repeat.points, 0);

        let not_rolled = json!({
            "code": "000000",
            "data": {
                "alreadyProcessed": true,
                "dailyBalance": 5000,
                "dailyQuota": 5000,
                "dailyCycleDate": "2026-12-25"
            }
        });
        let o3 = parse_claim_outcome(&not_rolled, "2026-12-26", Some((false, 5000)));
        assert_eq!(o3.state, ClaimState::Unknown);
        assert!(o3.message.contains("尚未切日"));
    }

    #[test]
    fn 当日确认记录能落盘并跨天覆盖() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loomy_daily_claims.json");
        assert!(load_daily_claims(&path).is_empty());

        record_daily_claim_at(&path, "u1", "2026-12-25", 5000);
        assert_eq!(
            load_daily_claims(&path).get("u1"),
            Some(&DailyClaimRecord {
                date: "2026-12-25".to_string(),
                daily_quota: 5000,
            })
        );
        record_daily_claim_at(&path, "u1", "2026-12-26", 5000);
        assert_eq!(
            load_daily_claims(&path).get("u1"),
            Some(&DailyClaimRecord {
                date: "2026-12-26".to_string(),
                daily_quota: 5000,
            })
        );
    }

    #[test]
    fn 今日无每日余额与流水时判为待领取() {
        let payload = json!({
            "code": "000000",
            "data": {"balance": 1000, "dailyBalance": 0, "availableBalance": 1000, "list": []}
        });
        let status = parse_status_from_records(&payload, "2026-12-22", None);
        assert_eq!(status.state, ClaimState::Claimable);
    }

    #[test]
    fn 鉴权失效错误码给出清晰提示() {
        let err = check_http_and_envelope(200, r#"{"code":"100002","desc":"登录已失效"}"#, "查询")
            .unwrap_err();
        assert!(err.to_string().contains("登录态已失效"));
    }

    #[test]
    fn traceparent符合w3c格式() {
        let tp = generate_traceparent();
        let parts: Vec<&str> = tp.split('-').collect();
        assert_eq!(parts.len(), 4);
        assert_eq!(parts[0], "00");
        assert_eq!(parts[1].len(), 32);
        assert_eq!(parts[2].len(), 16);
        assert_eq!(parts[3], "01");
    }

    #[tokio::test]
    #[ignore = "依赖本机讯飞 Loomy 登录态与真实网络，只读探测"]
    async fn 本机loomy只读探测() {
        let p = LoomyProvider::new();
        let local = LoomyProvider::discover_local_session();
        println!(
            "LOCAL_SESSION found={} origin={:?} base_url={:?}",
            local.is_some(),
            local.as_ref().map(|s| s.origin),
            local.as_ref().map(|s| &s.base_url),
        );
        let found = p.discover().await.expect("discover failed");
        println!("DISCOVER count={}", found.len());
        for (acc, cred) in &found {
            println!("  account id={} label={} origin={}", acc.id, acc.label, acc.origin);
            let (session, base_url) = LoomyProvider::current_session(acc, cred).expect("session");
            let id_res = p.probe_identity(&session, &base_url).await;
            println!("  RAW identity={:?}", id_res);
            let rec_res = p.fetch_records(&session, &base_url).await;
            if let Ok(v) = &rec_res {
                let mut meta = v.clone();
                if let Some(d) = meta.get_mut("data").and_then(Value::as_object_mut) {
                    let count = d.get("list").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
                    let first = d.get("list").and_then(Value::as_array).and_then(|a| a.first()).cloned();
                    d.insert("list".to_string(), json!({"len": count, "first": first}));
                }
                println!("  RAW records_meta={}", meta);
            } else {
                println!("  RAW records err={:?}", rec_res);
            }
            let st = p.status(acc, cred).await;
            println!("  STATUS={:?}", st);
            let q = p.quota(acc, cred).await;
            println!("  QUOTA={:?}", q);
        }
    }

    #[tokio::test]
    #[ignore = "真实领取本机讯飞 Loomy 每日积分，需显式运行"]
    async fn 本机loomy实测领取每日积分() {
        let p = LoomyProvider::new();
        let found = p.discover().await.expect("discover failed");
        let (acc, cred) = found.first().expect("no local loomy account");
        let before_q = p.quota(acc, cred).await.expect("before quota");
        let before_s = p.status(acc, cred).await.expect("before status");
        println!("BEFORE status={:?} quota={:?}", before_s, before_q);
        let outcome = p.claim(acc, cred).await.expect("claim failed");
        println!("CLAIM outcome={:?}", outcome);
        let after_q = p.quota(acc, cred).await.expect("after quota");
        let after_s = p.status(acc, cred).await.expect("after status");
        println!("AFTER status={:?} quota={:?}", after_s, after_q);
    }
}
