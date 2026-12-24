//! 百度搭子 DuMate 适配器。
//!
//! 产品标识：`dumate`，官网 `https://www.dumate.cn/`。
//!
//! 登录态来自本机 DuMate 桌面端（Electron）：
//!   * `<roaming>/qianfan-desktop-app/auth.json`：`accountProfiles[]`（多账号）或顶层 `cookies`（旧版单账号）；
//!   * `<roaming>/qianfan-desktop-app/.cookie-key`：32 字节 AES-256-GCM 密钥；
//!   * 密文布局为 base64(`[12B iv][16B auth_tag][ciphertext]`)，解密后是 Electron cookies JSON 数组。
//!
//! 业务接口按官方桌面端 `BceConsoleRequest` 优先走 `console.bce.baidu.com`，
//! 失败时按顺序回退 `dumate.baidu.com` 与 `www.dumate.cn`；空 200 绝不当作余额 0。
//! 签到写接口必须携带整套桌面端请求头与 `riskContext` 请求体，积分按签到前后 `totalPoints` 差值记账。

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use base64::engine::general_purpose::STANDARD as B64_STANDARD;
use base64::Engine;
use chrono::{DateTime, NaiveDateTime, Utc};
use hmac::{Hmac, Mac};
use reqwest::header::{
    HeaderMap, HeaderName, HeaderValue, ACCEPT, ACCEPT_LANGUAGE, COOKIE, ORIGIN, REFERER,
    USER_AGENT,
};
use serde_json::{json, Value};
use sha2::Sha256;
use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use crate::core::platform::appdata;
use crate::core::provider::{
    Account, AccountProfile, CheckinStatus, ClaimMode, ClaimOutcome, ClaimState, CreditGroup,
    CreditItem, Provider, Quota,
};

const DEFAULT_DUMATE_VERSION: &str = "1.0.104";

/// 生产域名，按优先级排列：主域返回完整 JSON 时才采用，否则回退备用域。
/// 官方桌面端 `BceConsoleRequest` 统一请求 `console.bce.baidu.com`。
const HOSTS: [&str; 3] = [
    "https://console.bce.baidu.com",
    "https://dumate.baidu.com",
    "https://www.dumate.cn",
];

const LOGIN_BONUS_INFO_PATH: &str = "/api/dumate/points/loginBonusInfo";
const LOGIN_BONUS_PATH: &str = "/api/dumate/points/loginBonus";
const QUOTA_OVERVIEW_PATH: &str =
    "/api/dumate/points/quota_overview?clientType=desktop&timezone=Asia%2FShanghai&ignoreLoginBonus=true";
const USER_INFO_PATH: &str = "/api/dumate/user/info";

const CHROME_DESKTOP_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// 统计 / 广告类域名下的 Cookie 不参与业务请求。
const SKIP_COOKIE_DOMAINS: [&str; 6] = [
    ".hm.baidu.com",
    "hao123.com",
    ".hao123.com",
    "yoojia.com",
    ".yoojia.com",
    "xlab.baidu.com",
];

type HmacSha256 = Hmac<Sha256>;

/// 单次请求尝试结果：可回退到备用域，或已成功拿到 JSON。
enum Attempt {
    Success(Value),
    Failover(String),
}

pub struct DumateProvider {
    http: reqwest::Client,
}

impl DumateProvider {
    pub fn new() -> Self {
        // 不自动跟随 302：登录态失效会跳到 HTML 登录页，且轮换 Cookie 需要通过
        // Set-Cookie 头显式合并后重试。
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_default();
        Self { http }
    }

    /// 主域尝试失败（网络错误 / 裸 403 / GET 空 200）时按顺序切换备用域。
    async fn get_json(
        &self,
        path: &str,
        cookie: &mut String,
        desktop_ctx: Option<(&str, &Value)>,
    ) -> Result<Value> {
        let mut failures = Vec::new();
        for host in HOSTS {
            match self.get_on_host(host, path, cookie, desktop_ctx).await? {
                Attempt::Success(value) => return Ok(value),
                Attempt::Failover(reason) => failures.push(format!("{host}: {reason}")),
            }
        }
        Err(anyhow!(
            "DuMate 接口请求失败（{}）",
            failures.join("；")
        ))
    }

    async fn get_on_host(
        &self,
        host: &str,
        path: &str,
        cookie: &mut String,
        desktop_ctx: Option<(&str, &Value)>,
    ) -> Result<Attempt> {
        let url = format!("{host}{path}");
        let mut retried_with_rotated_cookie = false;
        loop {
            let headers = match desktop_ctx {
                Some((account_id, cred)) => desktop_request_headers(host, cookie, account_id, cred)?,
                None => web_headers(host, cookie)?,
            };
            let resp = match self.http.get(&url).headers(headers).send().await {
                Ok(resp) => resp,
                Err(e) => return Ok(Attempt::Failover(format!("网络错误：{e}"))),
            };
            let status = resp.status().as_u16();
            let set_cookies = collect_set_cookies(&resp);
            let text = resp.text().await.unwrap_or_default();

            if status == 401 {
                return Err(auth_expired());
            }
            if (300..400).contains(&status) {
                // 上游可能通过 302 + Set-Cookie 轮换登录态：同一域名合并 Cookie 后重试一次。
                if !retried_with_rotated_cookie && !set_cookies.is_empty() {
                    let merged =
                        merge_set_cookies(cookie, &set_cookies, Utc::now().timestamp_millis());
                    *cookie = merged;
                    retried_with_rotated_cookie = true;
                    continue;
                }
                return Err(auth_expired());
            }
            if status == 403 {
                if is_bare_forbidden(&text) {
                    return Ok(Attempt::Failover("HTTP 403（裸 forbidden）".to_string()));
                }
                return Err(anyhow!("DuMate 请求被拒绝（HTTP 403）"));
            }
            if status == 200 {
                if text.trim().is_empty() {
                    // 空 200 是备用域故障形态，不能当成余额 0，直接尝试下一个域名。
                    return Ok(Attempt::Failover("HTTP 200 空响应".to_string()));
                }
                if looks_like_html(&text) {
                    return Err(auth_expired());
                }
                let payload = parse_json_body(&text)?;
                check_business_auth(&payload)?;
                return Ok(Attempt::Success(payload));
            }
            return Err(anyhow!("DuMate 请求失败（HTTP {status}）"));
        }
    }

    async fn post_checkin_json(
        &self,
        path: &str,
        cookie: &str,
        account_id: &str,
        cred: &Value,
    ) -> Result<Value> {
        let mut failures = Vec::new();
        for host in HOSTS {
            match self
                .post_on_host(host, path, cookie, account_id, cred)
                .await?
            {
                Attempt::Success(value) => return Ok(value),
                Attempt::Failover(reason) => failures.push(format!("{host}: {reason}")),
            }
        }
        Err(anyhow!(
            "DuMate 签到请求失败（{}）",
            failures.join("；")
        ))
    }

    async fn post_on_host(
        &self,
        host: &str,
        path: &str,
        cookie: &str,
        account_id: &str,
        cred: &Value,
    ) -> Result<Attempt> {
        let url = format!("{host}{path}");
        let headers = desktop_request_headers(host, cookie, account_id, cred)?;
        let body = build_login_bonus_body(cookie, account_id, cred);

        let resp = match self
            .http
            .post(&url)
            .headers(headers)
            .json(&body)
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(e) => return Ok(Attempt::Failover(format!("网络错误：{e}"))),
        };
        let status = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();

        if status == 401 {
            return Err(auth_expired());
        }
        if (300..400).contains(&status) {
            return Err(auth_expired());
        }
        if status == 403 {
            if is_bare_forbidden(&text) {
                return Ok(Attempt::Failover("HTTP 403（裸 forbidden）".to_string()));
            }
            return Err(anyhow!("DuMate 签到请求被拒绝（HTTP 403）"));
        }
        if status == 200 {
            if text.trim().is_empty() {
                return Err(anyhow!("DuMate 签到接口返回空响应"));
            }
            if looks_like_html(&text) {
                return Err(auth_expired());
            }
            let payload = parse_json_body(&text)?;
            check_business_auth(&payload)?;
            return Ok(Attempt::Success(payload));
        }
        Err(anyhow!("DuMate 签到请求失败（HTTP {status}）"))
    }
}

#[async_trait]
impl Provider for DumateProvider {
    fn id(&self) -> &'static str {
        "dumate"
    }

    fn display_name(&self) -> &'static str {
        "百度搭子 DuMate"
    }

    fn accent(&self) -> &'static str {
        "#3b6cff"
    }

    fn docs_url(&self) -> &'static str {
        "https://www.dumate.cn/"
    }

    fn claim_mode(&self) -> ClaimMode {
        ClaimMode::Auto
    }

    async fn discover(&self) -> Result<Vec<(Account, Value)>> {
        discover_local_accounts()
    }

    async fn status(&self, account: &Account, cred: &Value) -> Result<CheckinStatus> {
        let mut cookie = cred_cookie(cred)?;
        let effective_cred = enrich_cred_from_local(cred);
        let body = self
            .get_json(
                LOGIN_BONUS_INFO_PATH,
                &mut cookie,
                Some((&account.id, &effective_cred)),
            )
            .await?;
        let (status, _total) = parse_login_bonus_info(&body)?;
        Ok(status)
    }

    async fn claim(&self, account: &Account, cred: &Value) -> Result<ClaimOutcome> {
        let mut cookie = cred_cookie(cred)?;
        let effective_cred = enrich_cred_from_local(cred);
        let before_body = self
            .get_json(
                LOGIN_BONUS_INFO_PATH,
                &mut cookie,
                Some((&account.id, &effective_cred)),
            )
            .await?;
        let (before_status, before_total) = parse_login_bonus_info(&before_body)?;
        if before_status.state == ClaimState::Claimed {
            return Ok(ClaimOutcome::already(0, before_status.message));
        }

        let post_body = self
            .post_checkin_json(LOGIN_BONUS_PATH, &cookie, &account.id, &effective_cred)
            .await?;
        if let Some(code) = post_body.get("code").and_then(value_to_i64) {
            if code == 410105 {
                let msg = response_error_message(&post_body);
                if msg.is_empty() {
                    return Err(anyhow!(
                        "签到受客户端版本限制（410105），请更新 DuMate 客户端后重新导入"
                    ));
                }
                return Err(anyhow!(
                    "签到受客户端版本限制（410105）：{msg}，请更新 DuMate 客户端后重新导入"
                ));
            }
            if code != 0 {
                let msg = response_error_message(&post_body);
                if msg.is_empty() {
                    return Err(anyhow!("DuMate 签到失败（code={code}）"));
                }
                return Err(anyhow!("DuMate 签到失败（code={code}）：{msg}"));
            }
        }
        if post_body.get("success").and_then(Value::as_bool) == Some(false) {
            let msg = response_error_message(&post_body);
            if msg.is_empty() {
                return Err(anyhow!("DuMate 签到失败"));
            }
            return Err(anyhow!("DuMate 签到失败：{msg}"));
        }

        let after_body = self
            .get_json(
                LOGIN_BONUS_INFO_PATH,
                &mut cookie,
                Some((&account.id, &effective_cred)),
            )
            .await?;
        let (_after_status, after_total) = parse_login_bonus_info(&after_body)?;
        let delta = (after_total - before_total).max(0);
        let message = if delta > 0 {
            format!("签到成功 +{delta} 积分")
        } else {
            "签到成功".to_string()
        };
        Ok(ClaimOutcome::claimed(delta, message))
    }

    async fn quota(&self, _account: &Account, cred: &Value) -> Result<Quota> {
        let mut cookie = cred_cookie(cred)?;
        let body = self.get_json(QUOTA_OVERVIEW_PATH, &mut cookie, None).await?;
        parse_quota_overview(&body, Utc::now().timestamp_millis())
    }

    async fn profile(&self, _account: &Account, cred: &Value) -> Result<Option<AccountProfile>> {
        let mut cookie = cred_cookie(cred)?;
        let body = self.get_json(USER_INFO_PATH, &mut cookie, None).await?;
        let name = body
            .get("result")
            .and_then(|r| r.get("displayName"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        Ok(name.map(|name| AccountProfile {
            name: Some(name),
            ..Default::default()
        }))
    }
}

// ---------------------------------------------------------------------------
// 本机登录态发现与 Cookie 解密
// ---------------------------------------------------------------------------

fn discover_local_accounts() -> Result<Vec<(Account, Value)>> {
    let Some(data_dir) = appdata::roaming().map(|d| d.join("qianfan-desktop-app")) else {
        return Ok(Vec::new());
    };
    let auth_path = data_dir.join("auth.json");
    if !auth_path.is_file() {
        return Ok(Vec::new());
    }
    let auth_text = std::fs::read_to_string(&auth_path)
        .map_err(|e| anyhow!("读取 DuMate auth.json 失败：{e}"))?;
    let auth: Value = serde_json::from_str(&auth_text)
        .map_err(|e| anyhow!("解析 DuMate auth.json 失败：{e}"))?;
    let key_path = data_dir.join(".cookie-key");
    let key = std::fs::read(&key_path)
        .map_err(|e| anyhow!("读取 DuMate .cookie-key 失败：{e}"))?;
    if key.len() != 32 {
        return Err(anyhow!(
            "DuMate .cookie-key 长度非法（期望 32 字节，实际 {} 字节）",
            key.len()
        ));
    }
    let dumate_version = read_dumate_version(&data_dir);
    let local_device_id = read_local_device_id(&data_dir);
    let local_channel = read_local_channel(&data_dir);
    let now_sec = Utc::now().timestamp() as f64;

    // 每项：(account_id, label, cookie_header)
    let mut found: Vec<(String, String, String)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    if let Some(profiles) = auth.get("accountProfiles").and_then(Value::as_array) {
        for profile in profiles {
            let login_type = value_text(profile, "loginType");
            if !login_type.is_empty() && !login_type.eq_ignore_ascii_case("bce") {
                continue;
            }
            let encrypted = value_text(profile, "encryptedCookies");
            if encrypted.is_empty() {
                continue;
            }
            let Ok(cookies) = decrypt_cookie_blob(&encrypted, &key) else {
                continue;
            };
            let cookie = cookies_to_header(&cookies, now_sec);
            if cookie.is_empty() {
                continue;
            }
            let account_id = first_non_empty([
                value_text(profile, "bceAccountId"),
                value_text(profile, "bceUserId"),
                extract_cookie_value(&cookie, "bce-login-accountid").unwrap_or_default(),
                value_text(profile, "profileId"),
            ]);
            if account_id.is_empty() {
                continue;
            }
            let label = first_non_empty([
                value_text(profile, "displayName"),
                extract_cookie_value(&cookie, "bce-login-display-name").unwrap_or_default(),
                account_id.clone(),
            ]);
            if seen.insert(account_id.clone()) {
                found.push((account_id, label, cookie));
            }
        }
    }

    // 旧版单账号格式：顶层 auth["cookies"] 是当前活跃账号的加密 Cookie。
    if found.is_empty() {
        let encrypted = value_text(&auth, "cookies");
        if !encrypted.is_empty() {
            if let Ok(cookies) = decrypt_cookie_blob(&encrypted, &key) {
                let cookie = cookies_to_header(&cookies, now_sec);
                if !cookie.is_empty() {
                    let account_id = first_non_empty([
                        extract_cookie_value(&cookie, "bce-login-accountid").unwrap_or_default(),
                        extract_cookie_value(&cookie, "bce-login-userid").unwrap_or_default(),
                    ]);
                    if !account_id.is_empty() {
                        let label = first_non_empty([
                            extract_cookie_value(&cookie, "bce-login-display-name")
                                .unwrap_or_default(),
                            account_id.clone(),
                        ]);
                        if seen.insert(account_id.clone()) {
                            found.push((account_id, label, cookie));
                        }
                    }
                }
            }
        }
    }

    let mut result = Vec::new();
    for (account_id, label, cookie) in found {
        let device_id = local_device_id
            .clone()
            .unwrap_or_else(|| derive_device_id(&format!("dumate-{}", account_id)));
        let account = Account {
            id: account_id.clone(),
            provider: "dumate".to_string(),
            label: label.clone(),
            created_at: Utc::now().timestamp(),
            last_used: None,
            origin: "本机 DuMate 桌面端".to_string(),
        };
        let mut cred_map = serde_json::Map::new();
        cred_map.insert("cookie".to_string(), json!(cookie));
        cred_map.insert("bce_account_id".to_string(), json!(account_id.clone()));
        cred_map.insert("device_id".to_string(), json!(device_id));
        cred_map.insert("dumate_version".to_string(), json!(dumate_version.clone()));
        cred_map.insert("display_name".to_string(), json!(label.clone()));
        if let Some(ref channel) = local_channel {
            cred_map.insert("channel".to_string(), json!(channel));
        }
        result.push((account, Value::Object(cred_map)));
    }
    Ok(result)
}

fn read_dumate_version(data_dir: &Path) -> String {
    read_dumate_version_opt(data_dir).unwrap_or_else(|| DEFAULT_DUMATE_VERSION.to_string())
}

fn read_dumate_version_opt(data_dir: &Path) -> Option<String> {
    let path = data_dir.join("app.json");
    let text = std::fs::read_to_string(path).ok()?;
    let value = serde_json::from_str::<Value>(&text).ok()?;
    value
        .get("fileAssociationSyncVersion")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn read_local_device_id(data_dir: &Path) -> Option<String> {
    let path = data_dir
        .join("qianfan_desk_xdg")
        .join("data")
        .join("sts")
        .join("device_id.json");
    let text = std::fs::read_to_string(path).ok()?;
    let value = serde_json::from_str::<Value>(&text).ok()?;
    value
        .get("device_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| is_valid_device_id(s))
        .map(str::to_string)
}

fn read_local_channel(data_dir: &Path) -> Option<String> {
    let path = data_dir.join("channel_distributor");
    let text = std::fs::read_to_string(path).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return None;
    }
    Some(trimmed.to_string())
}

/// 兼容老版本已导入凭据：若本机安装了 DuMate 桌面端，自动补齐最新版本号、真实设备 ID 与渠道号，
/// 用户无需重新导入即可通过新版签到校验。
fn enrich_cred_from_local(cred: &Value) -> Value {
    let Some(data_dir) = appdata::roaming().map(|d| d.join("qianfan-desktop-app")) else {
        return cred.clone();
    };
    let mut enriched = cred.clone();
    let Some(obj) = enriched.as_object_mut() else {
        return enriched;
    };
    if let Some(ver) = read_dumate_version_opt(&data_dir) {
        obj.insert("dumate_version".to_string(), json!(ver));
    }
    if let Some(dev_id) = read_local_device_id(&data_dir) {
        obj.insert("device_id".to_string(), json!(dev_id));
    }
    let has_channel = obj
        .get("channel")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some();
    if !has_channel {
        if let Some(channel) = read_local_channel(&data_dir) {
            obj.insert("channel".to_string(), json!(channel));
        }
    }
    enriched
}

/// 解密 Electron Cookie 密文：base64(`[12B iv][16B auth_tag][ciphertext]`)。
///
/// GCM 的认证标签在密文之前，而 `aes_gcm::decrypt` 要求 `[ciphertext, tag]`，
/// 因此这里需要先把 tag 拼回密文尾部。
pub fn decrypt_cookie_blob(encrypted_b64: &str, key: &[u8]) -> Result<Vec<Value>> {
    if key.len() != 32 {
        return Err(anyhow!(
            "DuMate cookie-key 长度非法（期望 32 字节，实际 {} 字节）",
            key.len()
        ));
    }
    let trimmed = encrypted_b64.trim();
    let raw = B64_STANDARD
        .decode(trimmed)
        .map_err(|e| anyhow!("DuMate Cookie 密文不是合法 base64：{e}"))?;
    if raw.len() < 12 + 16 + 1 {
        return Err(anyhow!(
            "DuMate Cookie 密文长度不足（实际 {} 字节）",
            raw.len()
        ));
    }
    let iv = &raw[..12];
    let tag = &raw[12..28];
    let ciphertext = &raw[28..];
    let mut payload = Vec::with_capacity(ciphertext.len() + 16);
    payload.extend_from_slice(ciphertext);
    payload.extend_from_slice(tag);

    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|_| anyhow!("DuMate cookie-key 长度非法"))?;
    let plaintext = cipher
        .decrypt(Nonce::from_slice(iv), payload.as_slice())
        .map_err(|_| anyhow!("DuMate Cookie 解密失败（密钥不匹配或密文损坏）"))?;
    let text = String::from_utf8(plaintext)
        .map_err(|_| anyhow!("DuMate Cookie 明文不是合法 UTF-8"))?;
    let parsed: Value = serde_json::from_str(&text)
        .map_err(|e| anyhow!("DuMate Cookie 明文不是合法 JSON：{e}"))?;
    parsed
        .as_array()
        .cloned()
        .ok_or_else(|| anyhow!("DuMate Cookie 明文不是 JSON 数组"))
}

/// 把 Electron Cookie 对象数组拼成请求头 Cookie 字符串。
pub fn cookies_to_header(cookies: &[Value], now_sec: f64) -> String {
    let mut parts = Vec::new();
    for cookie in cookies {
        let domain = cookie
            .get("domain")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if SKIP_COOKIE_DOMAINS.iter().any(|d| *d == domain) {
            continue;
        }
        if let Some(expire) = cookie.get("expirationDate").and_then(value_to_f64) {
            if expire <= now_sec {
                continue;
            }
        }
        let name = cookie
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if name.is_empty() {
            continue;
        }
        let Some(value) = cookie.get("value").and_then(Value::as_str) else {
            continue;
        };
        parts.push(format!("{name}={}", format_cookie_value(value)));
    }
    parts.join("; ")
}

fn strip_outer_quotes(value: &str) -> &str {
    value.trim().trim_matches(|c| c == '"' || c == '\'')
}

/// 对齐官方桌面端 `buildCookieHeader`：先剥离首尾已存在的引号，
/// 仅在含 `:` / `|` / `;` / `=` / 空白时用双引号包裹，避免把 Electron 自带的双引号值二次包成 `'"..."'`。
fn format_cookie_value(value: &str) -> String {
    let inner = strip_outer_quotes(value);
    let needs_quote = inner
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, ':' | '|' | ';' | '='));
    if !needs_quote {
        return inner.to_string();
    }
    if !inner.contains('"') {
        format!("\"{inner}\"")
    } else if !inner.contains('\'') {
        format!("'{inner}'")
    } else {
        inner.to_string()
    }
}

/// 规范化整条 Cookie 请求头：修复旧版本已保存凭据中可能出现的 `'"..."'` 双重引号，
/// 使老用户无需重新导入即可兼容 `console.bce.baidu.com`。
pub fn normalize_cookie_header(header: &str) -> String {
    split_cookie_header(header)
        .into_iter()
        .filter_map(|part| {
            let (name, value) = part.split_once('=')?;
            let name = name.trim();
            if name.is_empty() {
                None
            } else {
                Some(format!("{name}={}", format_cookie_value(value)))
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// 按分号切分 Cookie 头（引号内的分号不切）。
pub fn split_cookie_header(header: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for ch in header.chars() {
        match quote {
            Some(q) => {
                current.push(ch);
                if ch == q {
                    quote = None;
                }
            }
            None => {
                if ch == ';' {
                    let trimmed = current.trim();
                    if !trimmed.is_empty() {
                        parts.push(trimmed.to_string());
                    }
                    current.clear();
                } else {
                    if ch == '"' || ch == '\'' {
                        quote = Some(ch);
                    }
                    current.push(ch);
                }
            }
        }
    }
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        parts.push(trimmed.to_string());
    }
    parts
}

/// 取第一个同名 Cookie 的值（剥离外层所有成对或嵌套引号）。
pub fn extract_cookie_value(header: &str, name: &str) -> Option<String> {
    for part in split_cookie_header(header) {
        if let Some((key, value)) = part.split_once('=') {
            if key.trim() == name {
                return Some(strip_outer_quotes(value).to_string());
            }
        }
    }
    None
}

/// CSRF token 取自 `bce-user-info` Cookie 的值。
pub fn extract_csrf_token(cookie: &str) -> Option<String> {
    extract_cookie_value(cookie, "bce-user-info").filter(|s| !s.is_empty())
}

/// 合并响应里的 Set-Cookie：替换首次出现并丢弃重复项，过期/删除则移除，新名字追加到末尾。
pub fn merge_set_cookies(cookie_header: &str, set_cookies: &[String], now_ms: i64) -> String {
    let mut pairs: Vec<(String, String)> = split_cookie_header(cookie_header)
        .into_iter()
        .filter_map(|part| {
            let (name, _) = part.split_once('=')?;
            let name = name.trim();
            if name.is_empty() {
                None
            } else {
                Some((name.to_string(), part))
            }
        })
        .collect();

    for line in set_cookies {
        let head = line.split(';').next().unwrap_or("").trim();
        let Some((name, value)) = head.split_once('=') else {
            continue;
        };
        let name = name.trim().to_string();
        if name.is_empty() {
            continue;
        }
        let value = value.trim();

        let mut max_age: Option<i64> = None;
        let mut expires_ms: Option<i64> = None;
        for attr in line.split(';').skip(1) {
            let attr = attr.trim();
            if let Some((key, val)) = attr.split_once('=') {
                let key = key.trim();
                let val = val.trim();
                if key.eq_ignore_ascii_case("max-age") {
                    if let Ok(sec) = val.parse::<i64>() {
                        max_age = Some(sec);
                    }
                } else if key.eq_ignore_ascii_case("expires") {
                    expires_ms = parse_http_date_ms(val);
                }
            }
        }
        let expired = match max_age {
            Some(sec) => sec <= 0,
            None => expires_ms.map(|ms| ms <= now_ms).unwrap_or(false),
        };

        if expired {
            pairs.retain(|(n, _)| n != &name);
            continue;
        }

        let new_pair = format!("{name}={value}");
        if let Some(pos) = pairs.iter().position(|(n, _)| n == &name) {
            pairs[pos] = (name.clone(), new_pair);
            // 丢弃同名重复项，只保留第一次出现的位置。
            let mut idx = 0usize;
            pairs.retain(|(n, _)| {
                let keep = idx == pos || n != &name;
                idx += 1;
                keep
            });
        } else {
            pairs.push((name, new_pair));
        }
    }

    pairs
        .iter()
        .map(|(_, pair)| pair.as_str())
        .collect::<Vec<_>>()
        .join("; ")
}

fn parse_http_date_ms(raw: &str) -> Option<i64> {
    if let Ok(dt) = DateTime::parse_from_rfc2822(raw.trim()) {
        return Some(dt.timestamp_millis());
    }
    NaiveDateTime::parse_from_str(raw.trim(), "%a, %d %b %Y %H:%M:%S GMT")
        .ok()
        .map(|dt| dt.and_utc().timestamp_millis())
}

/// 为账号派生稳定的虚拟设备 ID：`HMAC-SHA256(seed, "qianfan")`。
pub fn derive_device_id(seed: &str) -> String {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(seed.as_bytes())
        .expect("HMAC-SHA256 支持任意长度密钥");
    mac.update(b"qianfan");
    let bytes = mac.finalize().into_bytes();
    format!("1|windows.{}", hex::encode(bytes))
}

// ---------------------------------------------------------------------------
// 请求头
// ---------------------------------------------------------------------------

fn host_referer(host: &str) -> String {
    if host == "https://console.bce.baidu.com" {
        format!("{host}/")
    } else {
        format!("{host}/app")
    }
}

fn web_headers(host: &str, cookie: &str) -> Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    headers.insert(
        COOKIE,
        HeaderValue::from_str(cookie).map_err(|_| anyhow!("DuMate Cookie 含非法字符"))?,
    );
    headers.insert(
        ACCEPT,
        HeaderValue::from_static("application/json, text/plain, */*"),
    );
    headers.insert(ACCEPT_LANGUAGE, HeaderValue::from_static("zh-CN,zh;q=0.9"));
    headers.insert(
        HeaderName::from_static("x-dumate-client-type"),
        HeaderValue::from_static("web"),
    );
    headers.insert(
        REFERER,
        HeaderValue::from_str(&host_referer(host))
            .map_err(|_| anyhow!("DuMate Referer 非法"))?,
    );
    headers.insert(
        ORIGIN,
        HeaderValue::from_str(host).map_err(|_| anyhow!("DuMate Origin 非法"))?,
    );
    headers.insert(USER_AGENT, HeaderValue::from_static(CHROME_DESKTOP_UA));
    Ok(headers)
}

/// 桌面端完整请求头（桌面端必需头 + Cookie/Accept/Origin/Referer），用于 `loginBonusInfo` 与 `loginBonus`。
fn desktop_request_headers(
    host: &str,
    cookie: &str,
    account_id: &str,
    cred: &Value,
) -> Result<HeaderMap> {
    let mut headers = desktop_checkin_headers(cookie, account_id, cred);
    headers.insert(
        COOKIE,
        HeaderValue::from_str(cookie).map_err(|_| anyhow!("DuMate Cookie 含非法字符"))?,
    );
    headers.insert(
        ACCEPT,
        HeaderValue::from_static("application/json, text/plain, */*"),
    );
    headers.insert(ACCEPT_LANGUAGE, HeaderValue::from_static("zh-CN,zh;q=0.9"));
    headers.insert(
        ORIGIN,
        HeaderValue::from_str(host).map_err(|_| anyhow!("DuMate Origin 非法"))?,
    );
    headers.insert(
        REFERER,
        HeaderValue::from_str(&host_referer(host))
            .map_err(|_| anyhow!("DuMate Referer 非法"))?,
    );
    Ok(headers)
}

fn resolve_dumate_version(cred: &Value) -> String {
    cred.get("dumate_version")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_DUMATE_VERSION)
        .to_string()
}

fn resolve_device_id(account_id: &str, cred: &Value) -> String {
    cred.get("device_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| is_valid_device_id(s))
        .map(str::to_string)
        .unwrap_or_else(|| derive_device_id(&format!("dumate-{account_id}")))
}

fn desktop_user_agent(version: &str) -> String {
    format!(
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) qianfan-desktop-app/{version} Chrome/150.0.7871.114 Electron/43.1.1 Safari/537.36"
    )
}

/// 构造 `POST /api/dumate/points/loginBonus` 请求体（携带桌面端 `riskContext`）。
///
/// 官方 DuMate 1.0.104 桌面端在签写接口固定提交 `riskContext`（`app` / `js_env` / `ver` / `ua` / `c` / `baiduid`）；
/// 缺少该结构时后端会返回 `410105`「您当前版本无法参加此活动，请更新成最新版本」。
pub fn build_login_bonus_body(cookie: &str, account_id: &str, cred: &Value) -> Value {
    let version = resolve_dumate_version(cred);
    let ua = desktop_user_agent(&version);
    let device_id = resolve_device_id(account_id, cred);
    let mut rc = serde_json::Map::new();
    rc.insert("app".to_string(), json!("universe"));
    rc.insert("js_env".to_string(), json!("h5"));
    rc.insert("jt".to_string(), json!(""));
    rc.insert("z".to_string(), json!(""));
    rc.insert("oz".to_string(), json!(""));
    rc.insert("ver".to_string(), json!(version));
    rc.insert("ua".to_string(), json!(ua));
    if let Some(hash) = extract_device_hash(&device_id) {
        rc.insert("c".to_string(), json!(hash));
    }
    if let Some(baiduid) =
        extract_cookie_value(cookie, "BAIDUID").filter(|s| !s.is_empty() && s.len() <= 256)
    {
        rc.insert("baiduid".to_string(), json!(baiduid));
    }
    json!({ "riskContext": Value::Object(rc) })
}

/// 仅用于 `POST /api/dumate/points/loginBonus` 的桌面端必需请求头（含可选 `X-Dumate-Channel`）。
pub fn desktop_checkin_headers(cookie: &str, account_id: &str, cred: &Value) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        HeaderName::from_static("x-dumate-client-type"),
        HeaderValue::from_static("desktop"),
    );

    let version = resolve_dumate_version(cred);
    if let Ok(val) = HeaderValue::from_str(&version) {
        headers.insert(HeaderName::from_static("dumate-version"), val);
    }

    let ua = desktop_user_agent(&version);
    if let Ok(val) = HeaderValue::from_str(&ua) {
        headers.insert(USER_AGENT, val);
    }

    headers.insert(
        HeaderName::from_static("x-requested-with"),
        HeaderValue::from_static("XMLHttpRequest"),
    );

    if let Some(token) = extract_csrf_token(cookie) {
        if let Ok(val) = HeaderValue::from_str(&token) {
            headers.insert(HeaderName::from_static("csrftoken"), val);
        }
    }

    let device_id = resolve_device_id(account_id, cred);
    if let Ok(val) = HeaderValue::from_str(&device_id) {
        headers.insert(HeaderName::from_static("x-dumate-device-id"), val);
    }

    if let Some(channel) = cred
        .get("channel")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Ok(val) = HeaderValue::from_str(channel) {
            headers.insert(HeaderName::from_static("x-dumate-channel"), val);
        }
    }
    headers
}

/// 从设备 ID 中提取 64 位十六进制指纹，兼容 `1|windows.<hex>` / `1|darwin.<hex>` / `1|linux.<hex>`。
pub fn extract_device_hash(value: &str) -> Option<&str> {
    let (prefix, rest) = value.split_once('|')?;
    if prefix.is_empty() || !prefix.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (platform, hash) = rest.split_once('.')?;
    if !matches!(platform, "windows" | "darwin" | "linux") {
        return None;
    }
    if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(hash)
    } else {
        None
    }
}

fn is_valid_device_id(value: &str) -> bool {
    extract_device_hash(value).is_some()
}

// ---------------------------------------------------------------------------
// 业务响应解析（纯函数，便于单测）
// ---------------------------------------------------------------------------

/// 解析 `loginBonusInfo`：返回 `(签到状态, 累计 totalPoints)`。
pub fn parse_login_bonus_info(body: &Value) -> Result<(CheckinStatus, i64)> {
    check_business_auth(body)?;
    if let Some(code) = body.get("code").and_then(value_to_i64) {
        if code != 0 {
            let msg = response_error_message(body);
            if msg.is_empty() {
                return Err(anyhow!("查询 DuMate 签到状态失败（code={code}）"));
            }
            return Err(anyhow!("查询 DuMate 签到状态失败（code={code}）：{msg}"));
        }
    }
    let result = body
        .get("result")
        .filter(|v| v.is_object())
        .ok_or_else(|| anyhow!("DuMate 签到状态响应缺少 result"))?;

    let has_issued = result
        .get("hasIssued")
        .and_then(Value::as_bool)
        .or_else(|| result.get("has_issued").and_then(Value::as_bool))
        .unwrap_or(false);

    let total_times = result
        .get("totalTimes")
        .and_then(value_to_i64)
        .or_else(|| result.get("total_times").and_then(value_to_i64))
        .unwrap_or(0);

    let sign_in_days = result
        .get("signInDays")
        .or_else(|| result.get("sign_in_days"))
        .and_then(Value::as_array)
        .map(|arr| arr.len() as i64);

    let total_points_f = result
        .get("totalPoints")
        .or_else(|| result.get("total_points"))
        .and_then(value_to_f64)
        .unwrap_or(0.0)
        .max(0.0);
    let total_points = total_points_f.round() as i64;

    let streak_days = sign_in_days.unwrap_or(total_times).max(0) as i32;
    let state = if has_issued {
        ClaimState::Claimed
    } else {
        ClaimState::Claimable
    };
    let points = if has_issued && total_times == 1 && total_points > 0 {
        total_points
    } else {
        0
    };

    let message = if has_issued {
        let toast = result
            .get("issuedToast")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        toast.unwrap_or("今日已签到").to_string()
    } else {
        let entrance = result
            .get("entranceText")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        entrance.unwrap_or("今日可签到").to_string()
    };

    Ok((
        CheckinStatus {
            state,
            points,
            streak_days,
            message,
            day_index: None,
            bonus_points: 0,
            days: Vec::new(),
        },
        total_points,
    ))
}

struct PackageInfo {
    granted: f64,
    consumed: f64,
    remaining: f64,
    granted_at_ms: i64,
    expire_at_ms: i64,
    package_name: String,
    plan_type: String,
    source: String,
    product: String,
}

/// 解析 `quota_overview`：统计所有未过期的活跃积分包（含千帆体系内跨产品共享积分，如 comate 赠送包，与客户端可用积分对齐）。
pub fn parse_quota_overview(body: &Value, now_ms: i64) -> Result<Quota> {
    if body.is_null() || !body.is_object() {
        return Err(anyhow!("DuMate 积分响应为空"));
    }
    check_business_auth(body)?;
    let code = body
        .get("code")
        .and_then(value_to_i64)
        .ok_or_else(|| anyhow!("DuMate 积分响应缺少 code"))?;
    if code != 0 {
        let msg = response_error_message(body);
        if msg.is_empty() {
            return Err(anyhow!("查询 DuMate 积分失败（code={code}）"));
        }
        return Err(anyhow!("查询 DuMate 积分失败（code={code}）：{msg}"));
    }
    let result = body
        .get("result")
        .filter(|v| v.is_object())
        .ok_or_else(|| anyhow!("DuMate 积分响应缺少 result"))?;

    let subscription = result.get("subscription").and_then(Value::as_array);
    let incremental = result.get("incremental").and_then(Value::as_array);
    if subscription.is_none() && incremental.is_none() {
        return Err(anyhow!(
            "DuMate 积分响应缺少 subscription / incremental 积分包列表"
        ));
    }

    let mut items: Vec<CreditItem> = Vec::new();
    // 固定 4 个分组桶：plan_base / daily_grant / checkin_bonus / event_bonus。
    let mut bucket_total = [0.0_f64; 4];
    let mut bucket_used = [0.0_f64; 4];
    let mut bucket_remaining = [0.0_f64; 4];
    let mut bucket_count = [0_i64; 4];
    let mut bucket_earliest = [0_i64; 4];
    let mut total_granted = 0.0_f64;
    let mut total_consumed = 0.0_f64;

    for (is_subscription, list) in [(true, subscription), (false, incremental)] {
        let Some(packages) = list else { continue };
        for pkg in packages {
            let Some(info) = inspect_package(pkg, now_ms) else {
                continue;
            };
            let (bucket_idx, credit_type): (usize, String) = if is_subscription {
                let label = if info.plan_type.eq_ignore_ascii_case("plan_experience") {
                    "体验套餐"
                } else {
                    "套餐积分"
                };
                (0usize, label.to_string())
            } else {
                let source_lower = info.source.to_ascii_lowercase();
                let (idx, base_label) = match source_lower.as_str() {
                    "daily_login_grant" => (1usize, "每日登录赠送"),
                    "login_bonus" => (2usize, "每日签到奖励"),
                    _ => (3usize, "活动赠送"),
                };
                let label = if !info.product.is_empty()
                    && !info.product.eq_ignore_ascii_case("dumate")
                {
                    let prod = if info.product.eq_ignore_ascii_case("comate") {
                        "Comate 通用".to_string()
                    } else {
                        info.product.clone()
                    };
                    format!("{base_label}（{prod}）")
                } else {
                    base_label.to_string()
                };
                (idx, label)
            };

            total_granted += info.granted;
            total_consumed += info.consumed;
            bucket_total[bucket_idx] += info.granted;
            bucket_used[bucket_idx] += info.consumed;
            bucket_remaining[bucket_idx] += info.remaining;
            bucket_count[bucket_idx] += 1;
            if info.expire_at_ms > now_ms
                && (bucket_earliest[bucket_idx] == 0
                    || info.expire_at_ms < bucket_earliest[bucket_idx])
            {
                bucket_earliest[bucket_idx] = info.expire_at_ms;
            }

            items.push(CreditItem {
                credit_type,
                granted: info.granted,
                consumed: info.consumed,
                remaining: info.remaining,
                granted_at_ms: info.granted_at_ms,
                expire_at_ms: info.expire_at_ms,
                package_name: info.package_name,
                refresh_at_ms: 0,
            });
        }
    }

    let bucket_meta: [(&str, &str); 4] = [
        ("plan_base", "套餐积分"),
        ("daily_grant", "每日赠送"),
        ("checkin_bonus", "签到奖励"),
        ("event_bonus", "活动赠送"),
    ];
    let mut credit_groups = Vec::new();
    for i in 0..4 {
        if bucket_count[i] <= 0 {
            continue;
        }
        let (kind, name) = bucket_meta[i];
        credit_groups.push(CreditGroup {
            kind: kind.to_string(),
            name: name.to_string(),
            total: bucket_total[i],
            used: bucket_used[i],
            remaining: bucket_remaining[i],
            count: bucket_count[i],
            time_ms: bucket_earliest[i],
            uses_expiry: true,
        });
    }

    let total_remaining = (total_granted - total_consumed).max(0.0);
    Ok(Quota {
        total_granted,
        total_consumed,
        total_remaining,
        items,
        message: String::new(),
        expiring_amount: 0.0,
        refresh_at_ms: 0,
        credit_groups,
    })
}

fn inspect_package(pkg: &Value, now_ms: i64) -> Option<PackageInfo> {
    let product = pkg
        .get("product")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let status = pkg
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if !status.is_empty() && !status.eq_ignore_ascii_case("active") {
        return None;
    }

    let points_expire_ms = pkg
        .get("pointsExpireDate")
        .map(timestamp_to_ms)
        .unwrap_or(0);
    let expire_ms = if points_expire_ms > 0 {
        points_expire_ms
    } else {
        pkg.get("expireDate").map(timestamp_to_ms).unwrap_or(0)
    };
    if expire_ms > 0 && expire_ms <= now_ms {
        return None;
    }
    let granted_at_ms = pkg.get("startDate").map(timestamp_to_ms).unwrap_or(0);

    let consumed = pick_f64(
        pkg,
        &[
            "usedPoints",
            "usedPoint",
            "used_points",
            "used_point",
            "used",
            "usedAmount",
            "used_amount",
            "usedQuota",
            "consumedPoints",
            "consumed",
            "consumePoints",
            "consume",
            "consumedAmount",
            "totalConsumed",
            "total_consumed",
        ],
    )
    .unwrap_or(0.0)
    .max(0.0);
    let granted = match pick_f64(
        pkg,
        &[
            "totalPoints",
            "totalPoint",
            "total_points",
            "total_point",
            "total",
            "totalQuota",
            "totalCredit",
            "totalCredits",
            "grantedPoints",
            "grantPoints",
            "granted",
            "grant",
            "points",
            "point",
            "pointsAmount",
            "pointAmount",
            "quota",
            "amount",
            "totalAmount",
            "total_amount",
            "grantedAmount",
            "granted_amount",
            "totalGranted",
            "total_granted",
        ],
    ) {
        Some(value) => value,
        None => {
            let remaining = pick_f64(
                pkg,
                &[
                    "remainingPoints",
                    "remainingPoint",
                    "remaining_points",
                    "remaining_point",
                    "remainPoints",
                    "remainPoint",
                    "remain_points",
                    "remain_point",
                    "remaining",
                    "remain",
                    "availablePoints",
                    "available",
                    "leftPoints",
                    "leftAmount",
                    "surplusPoints",
                    "balance",
                ],
            )
            .unwrap_or(0.0);
            remaining + consumed
        }
    }
    .max(0.0);
    let remaining = (granted - consumed).max(0.0);

    let package_name = first_non_empty([
        value_text(pkg, "packageName"),
        value_text(pkg, "planName"),
        value_text(pkg, "name"),
        value_text(pkg, "package_name"),
        value_text(pkg, "title"),
    ]);
    let plan_type = first_non_empty([
        value_text(pkg, "planType"),
        value_text(pkg, "plan_type"),
        value_text(pkg, "packageType"),
        value_text(pkg, "package_type"),
        value_text(pkg, "planCode"),
        value_text(pkg, "plan"),
        value_text(pkg, "subType"),
        value_text(pkg, "type"),
    ]);
    let source = first_non_empty([
        value_text(pkg, "source"),
        value_text(pkg, "sourceType"),
        value_text(pkg, "grantSource"),
        value_text(pkg, "grantType"),
        value_text(pkg, "bizSource"),
        value_text(pkg, "bizType"),
    ]);

    Some(PackageInfo {
        granted,
        consumed,
        remaining,
        granted_at_ms,
        expire_at_ms: expire_ms,
        package_name,
        plan_type,
        source,
        product,
    })
}

fn pick_f64(value: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter()
        .find_map(|key| value.get(*key).and_then(value_to_f64))
}

fn timestamp_to_ms(value: &Value) -> i64 {
    let raw = value_to_i64(value)
        .or_else(|| value_to_f64(value).map(|n| n as i64))
        .unwrap_or(0);
    if raw <= 0 {
        0
    } else if raw < 10_000_000_000 {
        raw.saturating_mul(1000)
    } else {
        raw
    }
}

// ---------------------------------------------------------------------------
// 通用小工具
// ---------------------------------------------------------------------------

fn cred_cookie(cred: &Value) -> Result<String> {
    cred.get("cookie")
        .and_then(Value::as_str)
        .map(normalize_cookie_header)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("缺少 DuMate Cookie，请重新从本机导入"))
}

fn auth_expired() -> anyhow::Error {
    anyhow!("DuMate 登录态已失效，请在桌面端重新登录后点「从本机导入」")
}

fn check_business_auth(payload: &Value) -> Result<()> {
    if let Some(code) = payload.get("code").and_then(value_to_i64) {
        if code == 10001 || code == 10006 {
            return Err(auth_expired());
        }
    }
    if payload.get("success").and_then(Value::as_bool) == Some(false) {
        let msg = response_error_message(payload);
        if msg.contains("登录凭证已过期") || msg.contains("重新登录") {
            return Err(auth_expired());
        }
    }
    Ok(())
}

fn is_bare_forbidden(text: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    let is_forbidden = value
        .get("error")
        .and_then(Value::as_str)
        .map(|s| s.eq_ignore_ascii_case("forbidden"))
        .unwrap_or(false);
    let no_business_fields = value.get("code").is_none()
        && value.get("message").is_none()
        && value.get("msg").is_none();
    is_forbidden && no_business_fields
}

fn looks_like_html(text: &str) -> bool {
    let lower = text.trim_start().to_ascii_lowercase();
    lower.contains("<!doctype") || lower.contains("<html")
}

fn parse_json_body(text: &str) -> Result<Value> {
    serde_json::from_str::<Value>(text).map_err(|e| anyhow!("DuMate 响应不是合法 JSON：{e}"))
}

fn collect_set_cookies(resp: &reqwest::Response) -> Vec<String> {
    resp.headers()
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok().map(str::to_string))
        .collect()
}

fn response_error_message(body: &Value) -> String {
    ["message", "msg", "error", "errMsg", "errmsg"]
        .iter()
        .find_map(|key| match body.get(*key) {
            Some(Value::String(s)) => {
                let t = s.trim();
                (!t.is_empty()).then(|| t.to_string())
            }
            Some(Value::Object(map)) => map
                .get("global")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            _ => None,
        })
        .unwrap_or_default()
}

fn value_text(value: &Value, key: &str) -> String {
    match value.get(key) {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn value_to_f64(value: &Value) -> Option<f64> {
    let parsed = match value {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    };
    parsed.filter(|n| n.is_finite())
}

fn value_to_i64(value: &Value) -> Option<i64> {
    match value {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s
            .trim()
            .parse::<i64>()
            .ok()
            .or_else(|| s.trim().parse::<f64>().ok().map(|f| f as i64)),
        _ => None,
    }
}

fn first_non_empty<const N: usize>(items: [String; N]) -> String {
    items
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decrypt_cookie_blob_roundtrip_and_rejects_bad_blobs() {
        let key = [7u8; 32];
        let iv = [3u8; 12];
        let plain = serde_json::to_vec(&json!([
            {"name": "bce-login-accountid", "value": "acc-1", "domain": "dumate.baidu.com"},
            {"name": "bce-user-info", "value": "csrf-token", "domain": "dumate.baidu.com"}
        ]))
        .unwrap();
        let cipher = Aes256Gcm::new_from_slice(&key).unwrap();
        let cipher_and_tag = cipher.encrypt(Nonce::from_slice(&iv), plain.as_slice()).unwrap();
        assert!(cipher_and_tag.len() > 16);
        let split = cipher_and_tag.len() - 16;
        let ciphertext = &cipher_and_tag[..split];
        let tag = &cipher_and_tag[split..];

        // 密文布局：[12B iv][16B auth_tag][ciphertext]
        let mut raw = Vec::new();
        raw.extend_from_slice(&iv);
        raw.extend_from_slice(tag);
        raw.extend_from_slice(ciphertext);
        let encoded = B64_STANDARD.encode(&raw);

        let cookies = decrypt_cookie_blob(&encoded, &key).unwrap();
        assert_eq!(cookies.len(), 2);
        assert_eq!(cookies[0]["name"], "bce-login-accountid");

        // 过短的密文应拒绝
        let short = B64_STANDARD.encode([1u8; 10]);
        assert!(decrypt_cookie_blob(&short, &key).is_err());

        // 篡改密文应拒绝
        let mut tampered = raw.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0xff;
        let tampered_b64 = B64_STANDARD.encode(&tampered);
        assert!(decrypt_cookie_blob(&tampered_b64, &key).is_err());

        // 非 32 字节密钥应拒绝
        assert!(decrypt_cookie_blob(&encoded, &key[..16]).is_err());
    }

    #[test]
    fn cookies_to_header_filters_stats_domains_expired_and_quotes_values() {
        let cookies = vec![
            json!({"name": "bce-login-accountid", "value": "123", "domain": "dumate.baidu.com"}),
            json!({"name": "hm", "value": "x", "domain": ".hm.baidu.com"}),
            json!({"name": "yoo", "value": "y", "domain": "yoojia.com"}),
            json!({"name": "hao", "value": "z", "domain": ".hao123.com"}),
            json!({"name": "expired", "value": "old", "domain": "dumate.baidu.com", "expirationDate": 100.0}),
            json!({"name": "future", "value": "new", "domain": "dumate.baidu.com", "expirationDate": 300.0}),
            json!({"name": "signed", "value": "a;b", "domain": "dumate.baidu.com"}),
            json!({"name": "no_value", "domain": "dumate.baidu.com"}),
            json!({"name": "", "value": "empty-name", "domain": "dumate.baidu.com"}),
        ];
        let header = cookies_to_header(&cookies, 200.0);
        assert_eq!(header, "bce-login-accountid=123; future=new; signed=\"a;b\"");
    }

    #[test]
    fn extract_csrf_token_and_merge_set_cookies() {
        let cookie = "a=1; bce-user-info=tok%3D123; a=2";
        assert_eq!(extract_csrf_token(cookie).as_deref(), Some("tok%3D123"));
        assert_eq!(
            extract_cookie_value(cookie, "a").as_deref(),
            Some("1")
        );

        let merged = merge_set_cookies(
            "a=1; b=2; a=3",
            &[
                "a=new; Path=/".to_string(),
                "b=; Max-Age=0".to_string(),
                "c=3; Max-Age=3600".to_string(),
            ],
            0,
        );
        assert_eq!(merged, "a=new; c=3");

        // Expires 已过期同样删除
        let merged_expired = merge_set_cookies(
            "a=1; keep=ok",
            &["a=gone; Expires=Wed, 21 Oct 2015 07:28:00 GMT".to_string()],
            1_760_000_000_000,
        );
        assert_eq!(merged_expired, "keep=ok");
    }

    #[test]
    fn derive_device_id_is_deterministic_and_formatted() {
        let id = derive_device_id("dumate-acc-1");
        assert!(id.starts_with("1|windows."));
        let prefix_len = "1|windows.".len();
        assert_eq!(id.len(), prefix_len + 64);
        assert!(id[prefix_len..].bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(id, derive_device_id("dumate-acc-1"));
        assert_ne!(id, derive_device_id("dumate-acc-2"));
    }

    #[test]
    fn parse_quota_overview_includes_shared_product_and_excludes_inactive_and_expired() {
        let now_ms = 1_760_000_000_000i64;
        let future_sec = 1_800_000_000i64;
        let payload = json!({
            "code": 0,
            "success": true,
            "result": {
                "subscription": [
                    {
                        "product": "dumate",
                        "status": "active",
                        "planType": "plan_experience",
                        "planName": "体验套餐",
                        "totalPoints": "5000.00",
                        "usedPoints": "50.00",
                        "remainPoints": "4950.00",
                        "startDate": 1_750_000_000_i64,
                        "expireDate": future_sec
                    },
                    {
                        "product": "dumate",
                        "status": "inactive",
                        "planType": "plan_pro",
                        "planName": "已失效套餐",
                        "totalPoints": "5000.00",
                        "usedPoints": "0.00",
                        "expireDate": future_sec
                    }
                ],
                "incremental": [
                    {
                        "product": "dumate",
                        "status": "active",
                        "source": "daily_login_grant",
                        "totalPoints": 100,
                        "usedPoints": 0,
                        "pointsExpireDate": future_sec,
                        "startDate": 1_750_000_000_i64
                    },
                    {
                        "product": "dumate",
                        "status": "active",
                        "source": "login_bonus",
                        "totalPoints": "300.00",
                        "usedPoints": "0.00",
                        "expireDate": future_sec
                    },
                    {
                        "product": "comate",
                        "status": "active",
                        "source": "event_bonus",
                        "totalPoints": "5000.00",
                        "usedPoints": "0.00",
                        "expireDate": future_sec
                    },
                    {
                        "product": "dumate",
                        "status": "active",
                        "source": "campaign_gift",
                        "totalPoints": "210.00",
                        "usedPoints": "0.00",
                        "expireDate": future_sec
                    },
                    {
                        "product": "dumate",
                        "status": "active",
                        "source": "login_bonus",
                        "totalPoints": "999.00",
                        "usedPoints": "0.00",
                        "expireDate": 1_700_000_000_i64
                    }
                ]
            }
        });

        let quota = parse_quota_overview(&payload, now_ms).unwrap();
        assert_eq!(quota.total_granted, 10610.0);
        assert_eq!(quota.total_consumed, 50.0);
        assert_eq!(quota.total_remaining, 10560.0);
        assert_eq!(quota.items.len(), 5);
        assert!(quota
            .items
            .iter()
            .any(|item| item.credit_type == "活动赠送（Comate 通用）" && item.remaining == 5000.0));
        assert_eq!(quota.credit_groups.len(), 4);

        let plan = quota
            .credit_groups
            .iter()
            .find(|g| g.kind == "plan_base")
            .unwrap();
        assert_eq!(plan.name, "套餐积分");
        assert_eq!(plan.total, 5000.0);
        assert_eq!(plan.used, 50.0);
        assert_eq!(plan.remaining, 4950.0);
        assert_eq!(plan.count, 1);
        assert!(plan.uses_expiry);
        assert_eq!(plan.time_ms, future_sec * 1000);

        assert!(quota.credit_groups.iter().any(|g| g.kind == "daily_grant" && g.total == 100.0));
        assert!(quota.credit_groups.iter().any(|g| g.kind == "checkin_bonus" && g.total == 300.0));
        assert!(quota.credit_groups.iter().any(|g| g.kind == "event_bonus" && g.total == 5210.0));

        let plan_item = quota
            .items
            .iter()
            .find(|i| i.credit_type == "体验套餐")
            .unwrap();
        assert_eq!(plan_item.granted, 5000.0);
        assert_eq!(plan_item.consumed, 50.0);
        assert_eq!(plan_item.remaining, 4950.0);
    }

    #[test]
    fn parse_quota_overview_rejects_missing_result() {
        assert!(parse_quota_overview(&json!({}), 0).is_err());
        assert!(parse_quota_overview(&json!({"code": 0}), 0).is_err());
        assert!(parse_quota_overview(&json!({"code": 0, "result": null}), 0).is_err());
        assert!(parse_quota_overview(&json!({"code": 0, "result": {}}), 0).is_err());
        assert!(parse_quota_overview(
            &json!({"code": 1, "result": {"subscription": []}}),
            0
        )
        .is_err());
    }

    #[test]
    fn parse_login_bonus_info_handles_issued_and_unissued() {
        let issued = json!({
            "code": 0,
            "success": true,
            "result": {
                "totalTimes": 1,
                "totalPoints": 500,
                "hasIssued": true,
                "entranceText": "每日签到双端领 500 积分",
                "issuedToast": "今日已领取 200 积分，前往 PC 端可再领取 300 积分",
                "signInDays": ["2026-12-23"]
            }
        });
        let (status, total) = parse_login_bonus_info(&issued).unwrap();
        assert_eq!(status.state, ClaimState::Claimed);
        assert_eq!(status.points, 500);
        assert_eq!(status.streak_days, 1);
        assert_eq!(status.message, "今日已领取 200 积分，前往 PC 端可再领取 300 积分");
        assert_eq!(total, 500);

        let unissued = json!({
            "code": 0,
            "success": true,
            "result": {
                "totalTimes": 1,
                "totalPoints": 0,
                "hasIssued": false,
                "entranceText": "每日签到双端领 500 积分",
                "issuedToast": "",
                "signInDays": []
            }
        });
        let (status, total) = parse_login_bonus_info(&unissued).unwrap();
        assert_eq!(status.state, ClaimState::Claimable);
        assert_eq!(status.points, 0);
        assert_eq!(status.streak_days, 0);
        assert_eq!(status.message, "每日签到双端领 500 积分");
        assert_eq!(total, 0);

        // 已签且非首次时不能硬编码 500
        let multi = json!({
            "code": 0,
            "result": {
                "totalTimes": 2,
                "totalPoints": 800,
                "hasIssued": true,
                "signInDays": ["2026-12-22", "2026-12-23"]
            }
        });
        let (status, total) = parse_login_bonus_info(&multi).unwrap();
        assert_eq!(status.state, ClaimState::Claimed);
        assert_eq!(status.points, 0);
        assert_eq!(status.streak_days, 2);
        assert_eq!(status.message, "今日已签到");
        assert_eq!(total, 800);
    }

    #[test]
    fn desktop_checkin_headers_contains_all_six_headers() {
        let cred = json!({
            "device_id": format!("1|windows.{}", "a".repeat(64)),
            "dumate_version": "1.0.104"
        });
        let headers = desktop_checkin_headers("bce-user-info=csrf123; foo=bar", "acc-1", &cred);
        let get = |name: &str| headers.get(name).map(|v| v.to_str().unwrap().to_string());

        assert_eq!(get("x-dumate-client-type").as_deref(), Some("desktop"));
        assert_eq!(get("dumate-version").as_deref(), Some("1.0.104"));
        let ua = get("user-agent").unwrap();
        assert!(ua.contains("qianfan-desktop-app/1.0.104"));
        assert!(ua.contains("Electron/43.1.1"));
        assert_eq!(get("x-requested-with").as_deref(), Some("XMLHttpRequest"));
        assert_eq!(get("csrftoken").as_deref(), Some("csrf123"));
        let expected_device_id = format!("1|windows.{}", "a".repeat(64));
        assert_eq!(
            get("x-dumate-device-id").as_deref(),
            Some(expected_device_id.as_str())
        );

        // 设备 ID 非法时按账号重新派生
        let cred_bad = json!({"device_id": "bad", "dumate_version": ""});
        let headers_bad = desktop_checkin_headers("foo=bar", "acc-2", &cred_bad);
        assert_eq!(
            headers_bad
                .get("dumate-version")
                .unwrap()
                .to_str()
                .unwrap(),
            DEFAULT_DUMATE_VERSION
        );
        assert_eq!(
            headers_bad
                .get("x-dumate-device-id")
                .unwrap()
                .to_str()
                .unwrap(),
            derive_device_id("dumate-acc-2")
        );
    }

    #[test]
    fn cookie_quoting_and_normalization_avoid_double_quotes() {
        // Electron 原始值自带双引号时，不应二次包成 '"..."'
        let cookies = vec![
            json!({"name": "bce-user-info", "value": "\"abc:123\"", "domain": ".bce.baidu.com"}),
            json!({"name": "BAIDUID", "value": "XYZ:FG=1", "domain": ".baidu.com"}),
            json!({"name": "plain", "value": "\"simple\"", "domain": ".baidu.com"}),
        ];
        let header = cookies_to_header(&cookies, 0.0);
        assert_eq!(
            header,
            "bce-user-info=\"abc:123\"; BAIDUID=\"XYZ:FG=1\"; plain=simple"
        );
        assert_eq!(extract_csrf_token(&header).as_deref(), Some("abc:123"));

        // 修复老版本已保存凭据中的嵌套引号
        let legacy = "bce-user-info='\"abc:123\"'; BAIDUID=\"XYZ:FG=1\"";
        let normalized = normalize_cookie_header(legacy);
        assert_eq!(
            normalized,
            "bce-user-info=\"abc:123\"; BAIDUID=\"XYZ:FG=1\""
        );
        assert_eq!(extract_csrf_token(legacy).as_deref(), Some("abc:123"));
    }

    #[test]
    fn build_login_bonus_body_includes_risk_context_for_windows_and_macos() {
        let hex_hash = "b".repeat(64);
        let cred = json!({
            "device_id": format!("1|darwin.{hex_hash}"),
            "dumate_version": "1.0.104",
            "channel": "1064533l"
        });
        let cookie = "bce-user-info=\"csrf123\"; BAIDUID=\"BID123:FG=1\"";

        let body = build_login_bonus_body(cookie, "acc-mac", &cred);
        let rc = body.get("riskContext").expect("缺少 riskContext");
        assert_eq!(rc["app"], "universe");
        assert_eq!(rc["js_env"], "h5");
        assert_eq!(rc["jt"], "");
        assert_eq!(rc["z"], "");
        assert_eq!(rc["oz"], "");
        assert_eq!(rc["ver"], "1.0.104");
        assert!(rc["ua"].as_str().unwrap().contains("qianfan-desktop-app/1.0.104"));
        assert_eq!(rc["c"], hex_hash);
        assert_eq!(rc["baiduid"], "BID123:FG=1");

        let headers = desktop_checkin_headers(cookie, "acc-mac", &cred);
        assert_eq!(
            headers.get("x-dumate-channel").unwrap().to_str().unwrap(),
            "1064533l"
        );
        assert_eq!(
            headers.get("x-dumate-device-id").unwrap().to_str().unwrap(),
            format!("1|darwin.{hex_hash}")
        );
    }

    #[test]
    fn check_business_auth_handles_bce_global_expired_message() {
        let expired = json!({
            "success": false,
            "message": { "global": "登录凭证已过期，请重新登录" }
        });
        assert!(check_business_auth(&expired).is_err());
        assert_eq!(
            response_error_message(&expired),
            "登录凭证已过期，请重新登录"
        );
    }

    #[tokio::test]
    #[ignore = "依赖本机 DuMate 桌面端登录态与真实网络，只读探测"]
    async fn live_probe_dumate_local() {
        let provider = DumateProvider::new();
        let found = provider.discover().await.expect("discover 失败");
        println!("DISCOVER count={}", found.len());
        for (account, cred) in &found {
            println!(
                "  account id={} label={} origin={}",
                account.id, account.label, account.origin
            );
            match provider.status(account, cred).await {
                Ok(status) => println!("  STATUS={status:?}"),
                Err(e) => println!("  STATUS err={e}"),
            }
            match provider.quota(account, cred).await {
                Ok(quota) => println!(
                    "  QUOTA granted={} consumed={} remaining={} groups={}",
                    quota.total_granted,
                    quota.total_consumed,
                    quota.total_remaining,
                    quota.credit_groups.len()
                ),
                Err(e) => println!("  QUOTA err={e}"),
            }
            match provider.profile(account, cred).await {
                Ok(profile) => println!("  PROFILE name={:?}", profile.and_then(|p| p.name)),
                Err(e) => println!("  PROFILE err={e}"),
            }
        }
    }
}
