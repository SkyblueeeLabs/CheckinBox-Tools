//! 商汤小浣熊（Raccoon / xiaohuanxiong.com）适配器。
//!
//! 产品标识：`xiaohuanxiong`，官网 `https://www.xiaohuanxiong.com/`。
//!
//! 协议说明（综合开源项目 `AIcivilization/dsh-checkin-all` 与 `aimod-cc/Agent2API` 整理）：
//!   * **本机导入（只读，不回写）**：
//!     桌面客户端（`@raccoon/office-desktop`）明文登录态位于
//!     `<roaming>/office-raccoon/agent/config/auth.json`、`~/.office-raccoon/agent/config/auth.json`
//!     或 `~/.box-agent/config/auth.json`（含 `accessToken` / `refreshToken` / `userId` / `officeIdentity`）。
//!   * **内置登录窗导入**：
//!     在 CheckinBox 内打开独立数据目录的 Tauri WebView 登录
//!     `https://xiaohuanxiong.com/login?product_code=work&redirect_url=%2Fwork%2Fhome`，
//!     登录后提取 `xhx_token` 或 `*raccoon_token` Cookie，调用余额/资料接口校验身份。
//!   * **业务接口**（`https://xiaohuanxiong.com`，同时带 `Authorization: Bearer <token>` 与 `Cookie`）：
//!     - `GET  /api/web/auth/v1/user_info` — 账号昵称与 uid；
//!     - `GET  /api/web/points/v1/balance` — 可用积分与企业充值积分；
//!     - `GET  /api/web/points/v2/bills?paging.limit=20&type=all` — 积分流水（`daily_grant` / `daily_expire`）；
//!     - `GET  /api/web/office/v3/setting_info`（团队号 `/api/web/org/user/office/v1/setting_info`）
//!       — 激活当日 Web 会话并返回 `daily_point_claim`；
//!   * **每日 300 积分机制（2026-12-23 真机核实）**：
//!     上游已将每日 300 积分迁至 `POST /api/web/points/v2/daily-claim/prepare` +
//!     阿里云 Captcha 2.0 人机验证 + `POST /api/web/points/v2/daily-claim`，强制校验非空
//!     `captcha_param`；旧接口 `/api/web/desktop/v1/login/points/grant` 仅负责一次性桌面端登录奖励。
//!     因此本适配器采用 `ClaimMode::Manual`（需手动领取）：自动监测每日待领状态与分桶余额，
//!     不绕过人机验证、也不假报已领取。

use anyhow::{anyhow, Result};
use async_trait::async_trait;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chrono::{FixedOffset, TimeZone, Utc};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

use crate::core::platform::appdata;
use crate::core::provider::{
    Account, AccountProfile, CheckinStatus, ClaimMode, ClaimOutcome, ClaimState, CreditGroup,
    CreditItem, Provider, Quota, CREDIT_KIND_ADDON, CREDIT_KIND_BENEFIT,
};

const BASE_URL: &str = "https://xiaohuanxiong.com";
const USER_INFO_PATH: &str = "/api/web/auth/v1/user_info";
const BALANCE_PATH: &str = "/api/web/points/v1/balance";
const BILLS_PATH: &str = "/api/web/points/v2/bills?paging.limit=20&type=all";
const SETTING_PATH: &str = "/api/web/office/v3/setting_info";
const SETTING_ORG_PATH: &str = "/api/web/org/user/office/v1/setting_info";
const DEFAULT_CLIENT_VERSION: &str = "v1.3.3";
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

pub const LOGIN_WINDOW_URL: &str =
    "https://xiaohuanxiong.com/login?product_code=work&redirect_url=%2Fwork%2Fhome";

#[derive(Debug, Clone)]
struct LocalAuth {
    token: String,
    refresh_token: String,
    user_id: String,
    org_code: String,
    org_name: String,
    expires_at_ms: i64,
}

#[derive(Debug, Clone)]
struct AuthMaterial {
    token: String,
    cookie_header: String,
    org_code: String,
    device_id: String,
}

pub struct XiaohuanxiongProvider {
    http: reqwest::Client,
}

impl XiaohuanxiongProvider {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .user_agent(UA)
            .build()
            .unwrap_or_default();
        Self { http }
    }

    /// 按官方桌面端目录约定探测 `auth.json` 候选路径（只做只读 stat）。
    pub fn candidate_auth_files() -> Vec<PathBuf> {
        let mut files = Vec::new();
        if let Some(roaming) = appdata::roaming() {
            files.push(roaming.join("office-raccoon/agent/config/auth.json"));
            files.push(roaming.join("office-raccoon/config/auth.json"));
        }
        if let Some(home) = dirs::home_dir() {
            files.push(home.join(".office-raccoon/agent/config/auth.json"));
            files.push(home.join(".box-agent/config/auth.json"));
        }
        files
    }

    fn read_local_auth() -> Option<LocalAuth> {
        for path in Self::candidate_auth_files() {
            if !path.is_file() {
                continue;
            }
            let Ok(raw) = std::fs::read_to_string(&path) else {
                continue;
            };
            if let Some(parsed) = parse_local_auth_json(&raw) {
                return Some(parsed);
            }
        }
        None
    }

    fn auth_from_cred(account: &Account, cred: &Value) -> Result<AuthMaterial> {
        // 优先复查本机客户端同一账号的新鲜 token
        if let Some(local) = Self::read_local_auth() {
            if !local.user_id.is_empty() && local.user_id == account.id && !local.token.is_empty() {
                let device_id = format!("cb-{}", hash_short(&local.token));
                return Ok(AuthMaterial {
                    cookie_header: format!("xhx_token={}", local.token),
                    token: local.token,
                    org_code: local.org_code,
                    device_id,
                });
            }
        }
        let raw_cookie = cred["cookie"].as_str().unwrap_or("").trim().to_string();
        let token = cred["token"]
            .as_str()
            .or_else(|| cred["access_token"].as_str())
            .map(strip_bearer)
            .filter(|s| !s.is_empty())
            .or_else(|| token_from_cookie(&raw_cookie))
            .ok_or_else(|| anyhow!("缺少商汤小浣熊登录态，请重新导入或使用内置登录窗登录"))?;
        let cookie_header = if raw_cookie.is_empty() {
            format!("xhx_token={token}")
        } else {
            raw_cookie
        };
        let org_code = normalize_org_code(
            cred["org_code"]
                .as_str()
                .or_else(|| cred["office_identity"].as_str())
                .unwrap_or(""),
        );
        let device_id = cred["device_id"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("cb-{}", hash_short(&token)));
        Ok(AuthMaterial {
            token,
            cookie_header,
            org_code,
            device_id,
        })
    }

    fn build_headers(
        auth: &AuthMaterial,
        platform_header: Option<&str>,
    ) -> Result<reqwest::header::HeaderMap> {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(reqwest::header::ACCEPT, "application/json".parse().unwrap());
        headers.insert(
            reqwest::header::ACCEPT_LANGUAGE,
            "zh-CN,zh;q=0.9".parse().unwrap(),
        );
        headers.insert(reqwest::header::ORIGIN, BASE_URL.parse().unwrap());
        headers.insert(
            reqwest::header::REFERER,
            format!("{BASE_URL}/work/home").parse().unwrap(),
        );
        let bearer = format!("Bearer {}", auth.token)
            .parse::<reqwest::header::HeaderValue>()
            .map_err(|_| anyhow!("商汤小浣熊 token 含非法字符"))?;
        let cookie = auth
            .cookie_header
            .parse::<reqwest::header::HeaderValue>()
            .map_err(|_| anyhow!("商汤小浣熊 Cookie 含非法字符"))?;
        headers.insert(reqwest::header::AUTHORIZATION, bearer);
        headers.insert(reqwest::header::COOKIE, cookie);
        headers.insert("x-raccoon-language", "zh".parse().unwrap());
        if let Some(plat) = platform_header {
            headers.insert("x-client-platform", plat.parse().unwrap());
            headers.insert("x-client-version", DEFAULT_CLIENT_VERSION.parse().unwrap());
            headers.insert(
                "x-client-device-id",
                auth.device_id.parse().unwrap_or_else(|_| "cb-desktop".parse().unwrap()),
            );
        }
        if !auth.org_code.is_empty() {
            if let Ok(v) = auth.org_code.parse() {
                headers.insert("x-org-code", v);
            }
        }
        Ok(headers)
    }

    async fn get_json(
        &self,
        path: &str,
        auth: &AuthMaterial,
        platform_header: Option<&str>,
        action: &str,
    ) -> Result<Value> {
        let url = format!("{BASE_URL}{path}");
        let resp = self
            .http
            .get(&url)
            .headers(Self::build_headers(auth, platform_header)?)
            .send()
            .await
            .map_err(|e| anyhow!("{action}失败：{e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        check_raccoon_response(status.as_u16(), &text, action)
    }

    async fn fetch_user_info(&self, auth: &AuthMaterial) -> Option<(Option<String>, Option<String>)> {
        let body = self
            .get_json(USER_INFO_PATH, auth, Some("web"), "查询商汤小浣熊资料")
            .await
            .ok()?;
        Some(parse_user_info(&body))
    }

    /// 实时拉取商汤小浣熊内置模型目录（`GET /api/web/llm/v2/model_catalog`）。
    pub async fn fetch_model_catalog(&self, account: &Account, cred: &Value) -> Result<Value> {
        let auth = Self::auth_from_cred(account, cred)?;
        self.get_json(
            "/api/web/llm/v2/model_catalog",
            &auth,
            Some("web"),
            "查询商汤小浣熊内置模型",
        )
        .await
    }

    /// 内置登录窗提取 Cookie 后校验余额/身份并构建账号条目。
    pub async fn verify_cookies(&self, pairs: &[(String, String)]) -> Result<(Account, Value)> {
        let cookie_header: String = pairs
            .iter()
            .filter(|(k, v)| !k.trim().is_empty() && !v.trim().is_empty())
            .map(|(k, v)| format!("{}={}", k.trim(), v.trim()))
            .collect::<Vec<_>>()
            .join("; ");
        let token = token_from_cookie(&cookie_header)
            .ok_or_else(|| anyhow!("尚未检测到商汤小浣熊登录态（xhx_token）"))?;
        let auth = AuthMaterial {
            device_id: format!("cb-{}", hash_short(&token)),
            token: token.clone(),
            cookie_header: cookie_header.clone(),
            org_code: String::new(),
        };
        // 用余额接口验活（最权威，未登录直接 401）
        let _ = self
            .get_json(BALANCE_PATH, &auth, None, "校验商汤小浣熊登录态")
            .await?;
        let (info_uid, info_name) = self
            .fetch_user_info(&auth)
            .await
            .unwrap_or((None, None));
        let uid = info_uid
            .filter(|s| !s.is_empty())
            .or_else(|| jwt_user_id(&token))
            .unwrap_or_else(|| hash_short(&token));
        let label = info_name
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("小浣熊 {}", &uid[..uid.len().min(8)]));

        let account = Account {
            id: uid.clone(),
            provider: "xiaohuanxiong".to_string(),
            label: label.clone(),
            created_at: Utc::now().timestamp(),
            last_used: None,
            origin: "内置登录窗".to_string(),
        };
        let cred = json!({
            "token": token,
            "cookie": cookie_header,
            "uid": uid,
            "device_id": auth.device_id,
        });
        Ok((account, cred))
    }
}

#[async_trait]
impl Provider for XiaohuanxiongProvider {
    fn id(&self) -> &'static str {
        "xiaohuanxiong"
    }

    fn display_name(&self) -> &'static str {
        "商汤小浣熊"
    }

    fn accent(&self) -> &'static str {
        "#ff7a1a"
    }

    fn docs_url(&self) -> &'static str {
        "https://www.xiaohuanxiong.com/pricing"
    }

    fn claim_mode(&self) -> ClaimMode {
        ClaimMode::Manual
    }

    fn claim_blocked_reason(&self) -> Option<&'static str> {
        Some("商汤小浣熊每日 300 积分需在客户端或官网完成阿里云人机验证后手动领取，工具仅自动监测待领状态与余额")
    }

    async fn discover(&self) -> Result<Vec<(Account, Value)>> {
        let Some(local) = Self::read_local_auth() else {
            return Ok(Vec::new());
        };
        let auth = AuthMaterial {
            device_id: format!("cb-{}", hash_short(&local.token)),
            cookie_header: format!("xhx_token={}", local.token),
            token: local.token.clone(),
            org_code: local.org_code.clone(),
        };
        let (info_uid, info_name) = self
            .fetch_user_info(&auth)
            .await
            .unwrap_or((None, None));
        let uid = info_uid
            .filter(|s| !s.is_empty())
            .or_else(|| (!local.user_id.is_empty()).then(|| local.user_id.clone()))
            .or_else(|| jwt_user_id(&local.token))
            .unwrap_or_else(|| hash_short(&local.token));
        let label = info_name
            .filter(|s| !s.is_empty())
            .or_else(|| (!local.org_name.is_empty()).then(|| local.org_name.clone()))
            .unwrap_or_else(|| format!("小浣熊 {}", &uid[..uid.len().min(8)]));

        let account = Account {
            id: uid.clone(),
            provider: "xiaohuanxiong".to_string(),
            label,
            created_at: Utc::now().timestamp(),
            last_used: None,
            origin: "本机商汤小浣熊登录态".to_string(),
        };
        let cred = json!({
            "token": local.token,
            "refresh_token": local.refresh_token,
            "uid": uid,
            "org_code": local.org_code,
            "expires_at_ms": local.expires_at_ms,
            "device_id": auth.device_id,
        });
        Ok(vec![(account, cred)])
    }

    async fn profile(&self, account: &Account, cred: &Value) -> Result<Option<AccountProfile>> {
        let auth = Self::auth_from_cred(account, cred)?;
        let Some((_, name)) = self.fetch_user_info(&auth).await else {
            return Ok(None);
        };
        Ok(name.map(|n| AccountProfile {
            name: Some(n),
            email: None,
            avatar: None,
        }))
    }

    async fn status(&self, account: &Account, cred: &Value) -> Result<CheckinStatus> {
        let auth = Self::auth_from_cred(account, cred)?;
        let setting_path = if auth.org_code.is_empty() {
            SETTING_PATH
        } else {
            SETTING_ORG_PATH
        };
        let setting = self
            .get_json(setting_path, &auth, Some("web"), "查询商汤小浣熊签到状态")
            .await?;
        let bills = self
            .get_json(BILLS_PATH, &auth, None, "查询商汤小浣熊流水")
            .await
            .ok();
        let today = beijing_today_str(Utc::now().timestamp_millis());
        Ok(parse_checkin_status(&setting, bills.as_ref(), &today))
    }

    async fn claim(&self, account: &Account, cred: &Value) -> Result<ClaimOutcome> {
        // 上游每日领取强制要求阿里云人机验证，不能代签；这里只复查最新状态并如实反馈，
        // 避免假报「已领取」。
        let status = self.status(account, cred).await?;
        if status.state == ClaimState::Claimed {
            return Ok(ClaimOutcome::already(
                status.points,
                format!("今日每日积分 +{} 已领取", status.points),
            ));
        }
        Err(anyhow!(
            "商汤小浣熊每日 300 积分需完成人机验证，请前往客户端或官网手动领取后刷新"
        ))
    }

    async fn quota(&self, account: &Account, cred: &Value) -> Result<Quota> {
        let auth = Self::auth_from_cred(account, cred)?;
        let balance = self
            .get_json(BALANCE_PATH, &auth, None, "查询商汤小浣熊余额")
            .await?;
        let bills = self
            .get_json(BILLS_PATH, &auth, None, "查询商汤小浣熊流水")
            .await
            .ok();
        let now_ms = Utc::now().timestamp_millis();
        Ok(parse_balance_quota(&balance, bills.as_ref(), now_ms))
    }
}

// ---------------------------------------------------------------------------
// 协议解析（纯函数，便于单测）
// ---------------------------------------------------------------------------

fn strip_bearer(raw: &str) -> String {
    let mut s = raw.trim();
    loop {
        if let Some(rest) = s
            .get(..6)
            .filter(|p| p.eq_ignore_ascii_case("bearer"))
            .map(|_| &s[6..])
        {
            if rest.starts_with(char::is_whitespace) {
                s = rest.trim_start();
                continue;
            }
        }
        break;
    }
    s.to_string()
}

fn normalize_org_code(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("personal") {
        String::new()
    } else {
        trimmed.to_string()
    }
}

fn hash_short(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    format!("{digest:x}")[..16].to_string()
}

fn token_from_cookie(cookie: &str) -> Option<String> {
    let mut fallback: Option<String> = None;
    for part in cookie.split(';') {
        let Some((k, v)) = part.trim().split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        if val.is_empty() {
            continue;
        }
        if key == "xhx_token" {
            return Some(val.to_string());
        }
        if key.ends_with("raccoon_token") && fallback.is_none() {
            fallback = Some(val.to_string());
        }
    }
    fallback
}

fn jwt_user_id(token: &str) -> Option<String> {
    let payload = token.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    let claims: Value = serde_json::from_slice(&bytes).ok()?;
    for key in ["sub", "id", "user_id", "uid", "sid"] {
        if let Some(s) = claims[key].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            return Some(s.to_string());
        }
        if let Some(n) = claims[key].as_i64() {
            return Some(n.to_string());
        }
    }
    None
}

fn parse_local_auth_json(raw: &str) -> Option<LocalAuth> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let pick_str = |keys: &[&str]| -> String {
        for k in keys {
            if let Some(s) = v[*k]
                .as_str()
                .or_else(|| v["auth"][*k].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return s.to_string();
            }
            if let Some(n) = v[*k].as_i64().or_else(|| v["auth"][*k].as_i64()) {
                return n.to_string();
            }
        }
        String::new()
    };
    let token = strip_bearer(&pick_str(&[
        "accessToken",
        "access_token",
        "token",
        "auth_token",
    ]));
    if token.is_empty() {
        return None;
    }
    let refresh_token = strip_bearer(&pick_str(&["refreshToken", "refresh_token"]));
    let user_id = pick_str(&["userId", "user_id", "uid"]);
    let org_code = normalize_org_code(&pick_str(&["officeIdentity", "office_identity"]));
    let org_name = pick_str(&["officeOrgName", "office_org_name"]);
    let exp_val = v
        .get("expiresAt")
        .or_else(|| v.get("tokenExpiresAt"))
        .or_else(|| v["auth"].get("expiresAt"));
    let expires_at_ms = exp_val
        .and_then(|e| {
            e.as_i64().map(|n| if n < 100_000_000_000 { n * 1000 } else { n }).or_else(|| {
                e.as_str()
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s.trim()).ok())
                    .map(|dt| dt.timestamp_millis())
            })
        })
        .unwrap_or(0);

    Some(LocalAuth {
        token,
        refresh_token,
        user_id,
        org_code,
        org_name,
        expires_at_ms,
    })
}

fn check_raccoon_response(status: u16, body_text: &str, action: &str) -> Result<Value> {
    if status == 401 || status == 403 {
        return Err(anyhow!(
            "商汤小浣熊登录态已失效（HTTP {status}），请重新导入或使用内置登录窗登录"
        ));
    }
    let parsed: Value = serde_json::from_str(body_text).unwrap_or(Value::Null);
    if !(200..300).contains(&status) {
        return Err(anyhow!("{action}失败（HTTP {status}）"));
    }
    if let Some(code) = parsed["code"].as_i64() {
        if code != 0 && code != 200 {
            let msg = parsed["message"]
                .as_str()
                .or_else(|| parsed["msg"].as_str())
                .unwrap_or("");
            if code == 401 || msg.contains("登录") || msg.contains("token") {
                return Err(anyhow!("商汤小浣熊登录态已失效：{msg}"));
            }
            return Err(anyhow!("{action}失败（code={code}）：{msg}"));
        }
    }
    Ok(parsed)
}

fn parse_user_info(body: &Value) -> (Option<String>, Option<String>) {
    let data = body.get("data").unwrap_or(body);
    let uid = ["user_id", "id", "uid"]
        .iter()
        .find_map(|k| {
            data[*k]
                .as_str()
                .map(str::to_string)
                .or_else(|| data[*k].as_i64().map(|n| n.to_string()))
        });
    let name = ["nickname", "name", "username", "phone"]
        .iter()
        .find_map(|k| data[*k].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    (uid, name)
}

fn beijing_today_str(now_ms: i64) -> String {
    let tz = FixedOffset::east_opt(8 * 3600).expect("UTC+8 valid");
    Utc.timestamp_millis_opt(now_ms)
        .single()
        .unwrap_or_else(Utc::now)
        .with_timezone(&tz)
        .format("%Y-%m-%d")
        .to_string()
}

fn json_f64(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_i64().map(|n| n as f64))
        .or_else(|| v.as_u64().map(|n| n as f64))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        .filter(|n| n.is_finite())
}

fn extract_daily_claim(setting: &Value) -> Option<(bool, String, i64)> {
    let data = setting.get("data").unwrap_or(setting);
    let raw = data.get("daily_point_claim")?.as_object()?;
    let enabled = raw.get("enabled").and_then(Value::as_bool).unwrap_or(true);
    let status = raw
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let points = raw
        .get("points")
        .and_then(json_f64)
        .map(|n| n.round() as i64)
        .unwrap_or(300);
    Some((enabled, status, points))
}

fn find_today_bill_grant(bills: &Value, today_bj: &str) -> Option<i64> {
    let data = bills.get("data").unwrap_or(bills);
    let items = data["items"]
        .as_array()
        .or_else(|| data["list"].as_array())
        .or_else(|| data["bills"].as_array())?;
    for item in items {
        if item["biz_type"].as_str() != Some("daily_grant") {
            continue;
        }
        let at = item["grant_at"]
            .as_str()
            .or_else(|| item["created_at"].as_str())
            .unwrap_or("");
        let is_today = if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(at) {
            beijing_today_str(dt.timestamp_millis()) == today_bj
        } else {
            at.starts_with(today_bj)
        };
        if is_today {
            let pts = json_f64(&item["points"])
                .or_else(|| json_f64(&item["amount"]))
                .or_else(|| json_f64(&item["change_points"]))
                .map(|n| n.abs().round() as i64)
                .unwrap_or(300);
            return Some(pts);
        }
    }
    None
}

fn parse_checkin_status(setting: &Value, bills: Option<&Value>, today_bj: &str) -> CheckinStatus {
    let claim = extract_daily_claim(setting);
    let today_bill = bills.and_then(|b| find_today_bill_grant(b, today_bj));

    if let Some((enabled, status, points)) = claim {
        if !enabled {
            return CheckinStatus {
                state: ClaimState::NotAvailable,
                points: 0,
                streak_days: 0,
                message: "当前账号未开启每日积分活动".to_string(),
                day_index: None,
                bonus_points: 0,
                days: Vec::new(),
            };
        }
        if status == "claimed" || today_bill.is_some() {
            let pts = today_bill.unwrap_or(points);
            return CheckinStatus {
                state: ClaimState::Claimed,
                points: pts,
                streak_days: 0,
                message: format!("今日每日积分 +{pts} 已到账"),
                day_index: None,
                bonus_points: 0,
                days: Vec::new(),
            };
        }
        return CheckinStatus {
            state: ClaimState::Claimable,
            points,
            streak_days: 0,
            message: format!("今日可领 +{points} 每日积分"),
            day_index: None,
            bonus_points: 0,
            days: Vec::new(),
        };
    }

    if let Some(pts) = today_bill {
        CheckinStatus {
            state: ClaimState::Claimed,
            points: pts,
            streak_days: 0,
            message: format!("今日每日积分 +{pts} 已到账"),
            day_index: None,
            bonus_points: 0,
            days: Vec::new(),
        }
    } else {
        CheckinStatus {
            state: ClaimState::Claimable,
            points: 300,
            streak_days: 0,
            message: "今日每日积分待领取".to_string(),
            day_index: None,
            bonus_points: 0,
            days: Vec::new(),
        }
    }
}

fn parse_balance_quota(balance: &Value, bills: Option<&Value>, now_ms: i64) -> Quota {
    let data = balance.get("data").unwrap_or(balance);
    let available = json_f64(&data["available_points"]).unwrap_or(0.0).max(0.0);
    let daily_pts = json_f64(&data["daily_points"]).unwrap_or(0.0).max(0.0);
    let monthly_pts = json_f64(&data["monthly_points"]).unwrap_or(0.0).max(0.0);
    let reward_pts = json_f64(&data["reward_points"]).unwrap_or(0.0).max(0.0);
    let personal_topup = json_f64(&data["topup_points"]).unwrap_or(0.0).max(0.0);
    let ent_topup = json_f64(&data["enterprise_topup_points"])
        .unwrap_or(0.0)
        .max(0.0);
    let topup = personal_topup + ent_topup;
    let total_remaining = available.max(daily_pts + monthly_pts + reward_pts + topup);

    let today_bj = beijing_today_str(now_ms);
    let today_grant = bills
        .and_then(|b| find_today_bill_grant(b, &today_bj))
        .unwrap_or(0) as f64;

    let mut groups = Vec::new();
    let mut items = Vec::new();
    let mut total_consumed = 0.0_f64;
    if daily_pts > 0.0 || today_grant > 0.0 {
        let daily_total = daily_pts.max(today_grant);
        let daily_used = (daily_total - daily_pts).max(0.0);
        total_consumed += daily_used;
        groups.push(CreditGroup {
            kind: CREDIT_KIND_BENEFIT.to_string(),
            name: "每日积分".to_string(),
            total: daily_total,
            used: daily_used,
            remaining: daily_pts,
            count: 1,
            time_ms: 0,
            uses_expiry: false,
        });
        items.push(CreditItem {
            credit_type: CREDIT_KIND_BENEFIT.to_string(),
            granted: daily_total,
            consumed: daily_used,
            remaining: daily_pts,
            granted_at_ms: 0,
            expire_at_ms: 0,
            package_name: "每日积分（登录保留 7 天）".to_string(),
            refresh_at_ms: 0,
        });
    }
    if monthly_pts > 0.0 {
        groups.push(CreditGroup {
            kind: crate::core::provider::CREDIT_KIND_PLAN_BASE.to_string(),
            name: "月度套餐积分".to_string(),
            total: monthly_pts,
            used: 0.0,
            remaining: monthly_pts,
            count: 1,
            time_ms: 0,
            uses_expiry: false,
        });
        items.push(CreditItem {
            credit_type: crate::core::provider::CREDIT_KIND_PLAN_BASE.to_string(),
            granted: monthly_pts,
            consumed: 0.0,
            remaining: monthly_pts,
            granted_at_ms: 0,
            expire_at_ms: 0,
            package_name: "月度套餐积分".to_string(),
            refresh_at_ms: 0,
        });
    }
    if reward_pts > 0.0 {
        groups.push(CreditGroup {
            kind: crate::core::provider::CREDIT_KIND_PLAN_BONUS.to_string(),
            name: "活动 / 奖励积分".to_string(),
            total: reward_pts,
            used: 0.0,
            remaining: reward_pts,
            count: 1,
            time_ms: 0,
            uses_expiry: false,
        });
        items.push(CreditItem {
            credit_type: crate::core::provider::CREDIT_KIND_PLAN_BONUS.to_string(),
            granted: reward_pts,
            consumed: 0.0,
            remaining: reward_pts,
            granted_at_ms: 0,
            expire_at_ms: 0,
            package_name: "新人礼包 / 奖励积分".to_string(),
            refresh_at_ms: 0,
        });
    }
    if topup > 0.0 {
        groups.push(CreditGroup {
            kind: CREDIT_KIND_ADDON.to_string(),
            name: if ent_topup > 0.0 && personal_topup == 0.0 {
                "企业充值积分".to_string()
            } else {
                "充值积分".to_string()
            },
            total: topup,
            used: 0.0,
            remaining: topup,
            count: 1,
            time_ms: 0,
            uses_expiry: false,
        });
        items.push(CreditItem {
            credit_type: CREDIT_KIND_ADDON.to_string(),
            granted: topup,
            consumed: 0.0,
            remaining: topup,
            granted_at_ms: 0,
            expire_at_ms: 0,
            package_name: "充值积分".to_string(),
            refresh_at_ms: 0,
        });
    }
    if groups.is_empty() && available > 0.0 {
        let fallback_used = (today_grant - available).max(0.0);
        total_consumed += fallback_used;
        groups.push(CreditGroup {
            kind: CREDIT_KIND_BENEFIT.to_string(),
            name: "可用积分".to_string(),
            total: available.max(today_grant),
            used: fallback_used,
            remaining: available,
            count: 1,
            time_ms: 0,
            uses_expiry: false,
        });
        items.push(CreditItem {
            credit_type: CREDIT_KIND_BENEFIT.to_string(),
            granted: available.max(today_grant),
            consumed: fallback_used,
            remaining: available,
            granted_at_ms: 0,
            expire_at_ms: 0,
            package_name: "每日 / 赠送积分".to_string(),
            refresh_at_ms: 0,
        });
    }
    groups.sort_by_key(|g| CreditGroup::kind_order(&g.kind));

    let category = data["user_category"].as_str().unwrap_or("").trim();
    let message = if !category.is_empty() {
        format!("账号类型：{category}")
    } else {
        String::new()
    };

    Quota {
        total_granted: total_remaining + total_consumed,
        total_consumed,
        total_remaining,
        items,
        message,
        expiring_amount: 0.0,
        refresh_at_ms: 0,
        credit_groups: groups,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 解析本机桌面端auth_json() {
        let raw = r#"{
            "accessToken": "Bearer eyJ.abc.def",
            "refreshToken": "ref_123",
            "userId": "10086",
            "officeIdentity": "personal",
            "expiresAt": 1790000000
        }"#;
        let auth = parse_local_auth_json(raw).expect("应解析成功");
        assert_eq!(auth.token, "eyJ.abc.def");
        assert_eq!(auth.refresh_token, "ref_123");
        assert_eq!(auth.user_id, "10086");
        assert_eq!(auth.org_code, "");
        assert_eq!(auth.expires_at_ms, 1_790_000_000_000);
    }

    #[test]
    fn 从cookie提取xhx_token优先于旧版raccoon_token() {
        let c = "foo=1; prod_raccoon_token=old_tok; xhx_token=new_tok";
        assert_eq!(token_from_cookie(c).as_deref(), Some("new_tok"));
        let c2 = "prod_raccoon_token=legacy_tok";
        assert_eq!(token_from_cookie(c2).as_deref(), Some("legacy_tok"));
    }

    #[test]
    fn 解析setting_info待领与已领状态() {
        let setting = json!({
            "code": 0,
            "data": {"daily_point_claim": {"enabled": true, "status": "claimable", "points": 300}}
        });
        let st = parse_checkin_status(&setting, None, "2026-12-23");
        assert_eq!(st.state, ClaimState::Claimable);
        assert_eq!(st.points, 300);

        let claimed_setting = json!({
            "code": 0,
            "data": {"daily_point_claim": {"enabled": true, "status": "claimed", "points": 300}}
        });
        let st2 = parse_checkin_status(&claimed_setting, None, "2026-12-23");
        assert_eq!(st2.state, ClaimState::Claimed);
        assert_eq!(st2.points, 300);
    }

    #[test]
    fn 解析余额与企业充值分组() {
        let bal = json!({
            "code": 0,
            "data": {
                "available_points": 6300,
                "daily_points": 300,
                "reward_points": 6000,
                "enterprise_topup_points": 1000,
                "user_category": "free"
            }
        });
        let q = parse_balance_quota(&bal, None, 1_760_000_000_000);
        assert_eq!(q.total_remaining, 7300.0);
        assert_eq!(q.credit_groups.len(), 3);
    }

    #[test]
    fn 每日积分消耗计入总额且用完仍保留分组() {
        let bills = json!({
            "code": 0,
            "data": {
                "list": [{
                    "biz_type": "daily_grant",
                    "created_at": "2026-12-24T10:00:00+08:00",
                    "points": 300
                }]
            }
        });
        let now_ms = 1_798_084_800_000_i64; // 2026-12-24 12:00 +08:00
        let bal = json!({
            "code": 0,
            "data": {
                "available_points": 6200,
                "daily_points": 200,
                "reward_points": 6000,
                "user_category": "free"
            }
        });
        let q = parse_balance_quota(&bal, Some(&bills), now_ms);
        assert_eq!(q.total_remaining, 6200.0);
        assert_eq!(q.total_consumed, 100.0);
        assert_eq!(q.total_granted, 6300.0);
        let daily = q
            .credit_groups
            .iter()
            .find(|g| g.name == "每日积分")
            .expect("应保留每日积分分组");
        assert_eq!((daily.total, daily.used, daily.remaining), (300.0, 100.0, 200.0));

        // 每日 300 已全部用完（daily_points=0）时，仍应展示「已使用 300/300」
        let spent = json!({
            "code": 0,
            "data": {
                "available_points": 6000,
                "daily_points": 0,
                "reward_points": 6000,
                "user_category": "free"
            }
        });
        let q2 = parse_balance_quota(&spent, Some(&bills), now_ms);
        assert_eq!(q2.total_remaining, 6000.0);
        assert_eq!(q2.total_consumed, 300.0);
        assert_eq!(q2.total_granted, 6300.0);
        let daily2 = q2
            .credit_groups
            .iter()
            .find(|g| g.name == "每日积分")
            .expect("每日积分用完也应保留分组");
        assert_eq!((daily2.total, daily2.used, daily2.remaining), (300.0, 300.0, 0.0));
    }

    #[tokio::test]
    #[ignore = "验证本机商汤小浣熊状态、分桶余额与 manual 领取护栏，只读"]
    async fn 本机小浣熊实测状态与余额() {
        let p = XiaohuanxiongProvider::new();
        let found = p.discover().await.expect("discover failed");
        let (acc, cred) = found.first().expect("no local raccoon account");
        let q = p.quota(acc, cred).await.expect("quota");
        let s = p.status(acc, cred).await.expect("status");
        println!(
            "RACCOON id={} label={} status={:?} remaining={} groups={:?}",
            acc.id, acc.label, s.state, q.total_remaining, q.credit_groups
        );
    }

    #[tokio::test]
    #[ignore = "依赖本机商汤小浣熊登录态与真实网络，只读探测"]
    async fn 本机小浣熊只读探测() {
        let p = XiaohuanxiongProvider::new();
        let found = p.discover().await.expect("discover failed");
        println!("DISCOVER count={}", found.len());
        for (acc, cred) in &found {
            println!("  account id={} label={} origin={}", acc.id, acc.label, acc.origin);
            let auth = XiaohuanxiongProvider::auth_from_cred(acc, cred).expect("auth");
            let setting = p.get_json(SETTING_PATH, &auth, Some("web"), "setting_info").await;
            println!("  RAW setting_info ok={}", setting.is_ok());
            if let Ok(v) = &setting {
                println!("  RAW daily_point_claim={}", v["data"]["daily_point_claim"]);
            }
            let bal = p.get_json(BALANCE_PATH, &auth, None, "balance").await;
            println!("  RAW balance={:?}", bal);
            let bills = p.get_json(BILLS_PATH, &auth, None, "bills").await;
            if let Ok(v) = &bills {
                let s = v.to_string();
                println!("  RAW bills(trunc)={}", &s[..s.len().min(800)]);
            }
            let st = p.status(acc, cred).await;
            println!("  STATUS={:?}", st);
            let q = p.quota(acc, cred).await;
            println!("  QUOTA={:?}", q);
        }
    }
}
