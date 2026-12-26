//! WorkBuddy（腾讯 CodeBuddy CN）每日签到适配器。
//!
//! 凭据存储（两代，按客户端版本选）：
//!   * 5.6+：共享 auth 文件 `%LOCALAPPDATA%\CodeBuddyExtension\Data\Public\auth\
//!     workbuddy-desktop.info`，敏感字段带官方 AES-256-GCM 信封（`$wbEncrypted`），
//!     读写见 `core/wb_session.rs`（对齐 Cockpit Tools 的做法）；
//!   * 5.6 之前：`%APPDATA%\WorkBuddy\User\globalStorage\state.vscdb`
//!     （SQLite 的 ItemTable），键 `secret://{"extensionId":"tencent-cloud.coding-copilot",
//!     "key":"planning-genie.new.accessTokencn"}`，值是 `{type:"Buffer",data:[…]}`，
//!     字节是 **Electron safeStorage**（`v10` + AES-256-GCM，密钥在 `Local State`
//!     里由 DPAPI 保护）—— 与 Qoder 的 auth.v1.dat 同一套加密，复用 `core/os_crypt.rs`。
//!     解密后的 JSON：`{account:{uid,nickname,uin,…}, token, refreshToken, expiresAt, …}`。
//!
//! 协议（接口参考 jlcodes99/cockpit-tools 的 codebuddy_cn 实现，CC BY-NC-SA，
//! 仅作协议参考独立实现；本机实测调通）：
//! ```text
//! 签到状态  POST www.codebuddy.cn/v2/billing/meter/checkin-activity-status
//! 每日签到  POST www.codebuddy.cn/v2/billing/meter/daily-checkin
//! 积分      POST www.codebuddy.cn/v2/billing/meter/get-user-resource
//! 积分汇总  POST www.codebuddy.cn/billing/meter/get-user-resource-summary
//! 包明细    POST /billing/meter/get-user-resource-{paid,free}-packages
//! 消耗明细  POST /billing/meter/get-user-request-usage（需 X-Client-Platform: workbuddy）
//! 刷新      POST www.workbuddy.cn/v2/plugin/auth/token/refresh（X-Refresh-Token / X-Auth-Refresh-Source: plugin / X-Domain）
//! 浏览器授权 POST www.workbuddy.cn/v2/plugin/auth/state?platform=workbuddy → authUrl → 轮询 token → 查询账号
//! ```

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use anyhow::{anyhow, Result};
use async_trait::async_trait;
use base64::Engine;
use serde_json::{json, Value};

use crate::core::os_crypt;
use crate::core::provider::{
    Account, CheckinStatus, ClaimOutcome, ClaimState, CreditGroup, CreditItem, Provider, Quota,
};

/// 默认基址（CN 版）。实际调用时跟随账号的 domain 字段（国际版是 codebuddy.ai）
const BASE_DEFAULT: &str = "https://www.codebuddy.cn";
/// WorkBuddy 5.13+ / 5.14 桌面端认证与续期网关（对齐 Cockpit v1.6.6+ #3902）。
const AUTH_HOST: &str = "www.workbuddy.cn";
const AUTH_BASE: &str = "https://www.workbuddy.cn";
/// 浏览器 UA（网关会校验，非浏览器 UA 直接 401）
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";

/// 请求基址：跟随账号 domain（如 www.codebuddy.ai），没有就用 CN 默认。
pub(crate) fn base_of(cred: &Value) -> String {
    match cred["domain"].as_str().filter(|d| !d.is_empty()) {
        Some(d) => format!("https://{d}"),
        None => BASE_DEFAULT.to_string(),
    }
}
const STATUS_PATH: &str = "/v2/billing/meter/checkin-activity-status";
const STATUS_PATH_FALLBACK: &str = "/v2/billing/meter/checkin-status";
const CLAIM_PATH: &str = "/v2/billing/meter/daily-checkin";
const RESOURCE_PATH: &str = "/v2/billing/meter/get-user-resource";
const REFRESH_PATH: &str = "/v2/plugin/auth/token/refresh";
// 5.9.3 客户端的新端点：基址去掉了 /v2（本机探针实测 200）
const SUMMARY_PATH: &str = "/billing/meter/get-user-resource-summary";
const PAID_PACKAGES_PATH: &str = "/billing/meter/get-user-resource-paid-packages";
const FREE_PACKAGES_PATH: &str = "/billing/meter/get-user-resource-free-packages";
const USAGE_PATH: &str = "/billing/meter/get-user-request-usage";
// 成长中心 · Buddy 派猫旅行接口（仅 CN 站 codebuddy.cn，无 /v2 前缀）
const TRAVEL_CONFIG_PATH: &str = "/activity/growth/buddy/travel/config";
const TRAVEL_STATUS_PATH: &str = "/activity/growth/buddy/travel/status";
const TRAVEL_DEPART_PATH: &str = "/activity/growth/buddy/travel/depart";
const TRAVEL_CLAIM_PATH: &str = "/activity/growth/buddy/travel/claim";
const TRAVEL_EXTRA_HEADERS: [(&str, &str); 3] = [
    ("x-client-platform", "web"),
    ("Origin", "https://www.codebuddy.cn"),
    ("Referer", "https://www.codebuddy.cn/profile/growth-center"),
];

/// 判断凭据是否属于国内 CN 站（`codebuddy.cn` / `workbuddy.cn` / 空域名）。
///
/// Buddy 旅行属于国内成长中心功能，国际站（`codebuddy.ai`）无对应入口，必须跳过。
pub fn is_cn_account(cred: &Value) -> bool {
    let raw = cred["domain"].as_str().map(str::trim).unwrap_or("");
    if raw.is_empty() {
        return true;
    }
    let host = raw
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    host == "codebuddy.cn"
        || host.ends_with(".codebuddy.cn")
        || host == "workbuddy.cn"
        || host.ends_with(".workbuddy.cn")
}

/// 实时模型目录里的一条模型（与客户端对话选择器同源）。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FreeModel {
    pub id: String,
    pub name: String,
    /// 计费倍率原文（如 "x0.00" / "x0.15"）
    pub credits: String,
    pub free: bool,
}

/// 计费倍率是否为 0（"x0"/"x0.00"/"0"/"0.00"/"免费"/"free" 都算免费）。
pub fn is_free_multiplier(credits: &str) -> bool {
    let t = credits.trim();
    if t.is_empty() {
        return false;
    }
    if t.contains("免费") || t.eq_ignore_ascii_case("free") {
        return true;
    }
    let num = t.trim_start_matches(['x', 'X', '×']);
    num.parse::<f64>().map(|v| v == 0.0).unwrap_or(false)
}

#[cfg(test)]
mod free_model_tests {
    use super::is_free_multiplier;

    #[test]
    fn 零倍率与免费字样算免费() {
        for s in ["x0", "x0.00", "0", "0.00", "X0", "×0", "免费", "free", "Free"] {
            assert!(is_free_multiplier(s), "{s} 应判为免费");
        }
    }

    #[test]
    fn 非零倍率与空串不算免费() {
        for s in ["x0.15", "x1", "1", "0.5", "", "  ", "x0.001"] {
            assert!(!is_free_multiplier(s), "{s} 不应判为免费");
        }
    }
}

/// 拉取 WorkBuddy `/console/enterprises/{scope}/models` 原始数据块（含 `models` / `agents` / `productFeaturesConfig`）。
pub async fn fetch_models_payload(cred: &Value) -> Result<Value> {
    let scope = cred["enterpriseId"]
        .as_str()
        .or_else(|| cred["enterprise_id"].as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("personal");
    let client = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(std::time::Duration::from_secs(15))
        .build()?;
    let resp = client
        .get(format!(
            "{}/console/enterprises/{}/models",
            base_of(cred),
            scope
        ))
        .headers(WorkBuddyProvider::auth_headers(cred))
        .send()
        .await?;
    if !resp.status().is_success() {
        return Err(anyhow!("模型目录 HTTP {}", resp.status().as_u16()));
    }
    let body: Value = resp.json().await?;
    Ok(body.get("data").filter(|d| d.is_object()).unwrap_or(&body).clone())
}

/// 拉取实时模型目录，供福利提示核对「当前哪些模型免费」。
///
/// 协议对齐 cockpit-tools 的 ModelsService.getTeamsModels：
/// GET {base}/console/enterprises/{personal|enterpriseId}/models，
/// 响应 body（或 body.data）含 models: [{id, name, credits, descriptionZh, …}]。
/// credits 为计费倍率，0 倍率 / 描述带「限免/免费」/ 名字带 Free 视为免费。
pub async fn fetch_free_models(cred: &Value) -> Result<Vec<FreeModel>> {
    let payload = fetch_models_payload(cred).await?;
    let models = payload
        .get("models")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("模型目录响应缺少 models 数组"))?;
    let mut out = Vec::new();
    for m in models {
        let id = m["id"].as_str().unwrap_or("").to_string();
        if id.is_empty() {
            continue;
        }
        let name = m["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(&id)
            .to_string();
        let credits = m["credits"].as_str().unwrap_or("").to_string();
        let desc = m["descriptionZh"]
            .as_str()
            .or_else(|| m["description"].as_str())
            .unwrap_or("");
        let free = is_free_multiplier(&credits)
            || desc.contains("限免")
            || desc.contains("免费")
            || name.contains("Free");
        out.push(FreeModel {
            id,
            name,
            credits,
            free,
        });
    }
    Ok(out)
}

pub struct WorkBuddyProvider {
    http: reqwest::Client,
}

impl WorkBuddyProvider {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .user_agent(USER_AGENT)
            .build()
            .unwrap_or_default();
        Self { http }
    }

    pub(crate) fn auth_headers(cred: &Value) -> reqwest::header::HeaderMap {
        let mut headers = reqwest::header::HeaderMap::new();
        if let Some(token) = cred["access_token"].as_str() {
            if let Ok(v) = format!("Bearer {token}").parse() {
                headers.insert(reqwest::header::AUTHORIZATION, v);
            }
        }
        headers.insert("accept", "application/json".parse().unwrap());
        // 网关要求带用户身份；少了 X-User-Id / X-Domain 会 401（实测）
        if let Some(uid) = non_empty(&cred["uid"]) {
            if let Ok(v) = uid.parse() {
                headers.insert("X-User-Id", v);
            }
        }
        if let Some(d) = cred["domain"].as_str().filter(|x| !x.is_empty()) {
            if let Ok(v) = d.parse() {
                headers.insert("X-Domain", v);
            }
        }
        headers
    }

    #[cfg(test)]
    async fn post_json(
        &self,
        path: &str,
        cred: &Value,
        body: Value,
    ) -> Result<(reqwest::StatusCode, Value)> {
        self.post_json_with_headers(path, cred, body, &[]).await
    }

    async fn post_json_with_headers(
        &self,
        path: &str,
        cred: &Value,
        body: Value,
        extra: &[(&str, &str)],
    ) -> Result<(reqwest::StatusCode, Value)> {
        let mut req = self
            .http
            .post(format!("{}{path}", base_of(cred)))
            .headers(Self::auth_headers(cred))
            .header("content-type", "application/json");
        for (k, v) in extra {
            req = req.header(*k, *v);
        }
        let resp = req.json(&body).send().await?;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        Ok((status, body))
    }

    /// 带鉴权抢救的请求：401 时单飞续期一次并重放一次（不会无限重试）。
    async fn post_json_auth(
        &self,
        path: &str,
        account: &Account,
        cred: &Value,
        body: Value,
    ) -> Result<(reqwest::StatusCode, Value)> {
        self.post_json_auth_with_headers(path, account, cred, body, &[])
            .await
    }

    async fn get_json_with_headers(
        &self,
        path: &str,
        cred: &Value,
        extra: &[(&str, &str)],
    ) -> Result<(reqwest::StatusCode, Value)> {
        let mut req = self
            .http
            .get(format!("{}{path}", base_of(cred)))
            .headers(Self::auth_headers(cred));
        for (k, v) in extra {
            req = req.header(*k, *v);
        }
        let resp = req.send().await?;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        Ok((status, body))
    }

    async fn get_json_auth_with_headers(
        &self,
        path: &str,
        account: &Account,
        cred: &Value,
        extra: &[(&str, &str)],
    ) -> Result<(reqwest::StatusCode, Value)> {
        let (status, resp) = self.get_json_with_headers(path, cred, extra).await?;
        if status.as_u16() != 401 {
            return Ok((status, resp));
        }
        let Some(fresh) = force_refresh_after_401(account, cred).await else {
            return Ok((status, resp));
        };
        self.get_json_with_headers(path, &fresh, extra).await
    }

    async fn post_json_auth_with_headers(
        &self,
        path: &str,
        account: &Account,
        cred: &Value,
        body: Value,
        extra: &[(&str, &str)],
    ) -> Result<(reqwest::StatusCode, Value)> {
        let (status, resp) = self
            .post_json_with_headers(path, cred, body.clone(), extra)
            .await?;
        if status.as_u16() != 401 {
            return Ok((status, resp));
        }
        let Some(fresh) = force_refresh_after_401(account, cred).await else {
            return Ok((status, resp));
        };
        self.post_json_with_headers(path, &fresh, body, extra).await
    }

    /// 成长中心 · 获取派猫旅行配置（地点列表等）。
    pub async fn travel_config(
        &self,
        account: &Account,
        cred: &Value,
    ) -> Result<(reqwest::StatusCode, Value)> {
        self.get_json_auth_with_headers(TRAVEL_CONFIG_PATH, account, cred, &TRAVEL_EXTRA_HEADERS)
            .await
    }

    /// 成长中心 · 获取当前派猫旅行状态。
    pub async fn travel_status(
        &self,
        account: &Account,
        cred: &Value,
    ) -> Result<(reqwest::StatusCode, Value)> {
        self.get_json_auth_with_headers(TRAVEL_STATUS_PATH, account, cred, &TRAVEL_EXTRA_HEADERS)
            .await
    }

    /// 成长中心 · 派出 Buddy 旅行。
    pub async fn travel_depart(
        &self,
        account: &Account,
        cred: &Value,
        location_id: &Value,
    ) -> Result<(reqwest::StatusCode, Value)> {
        self.post_json_auth_with_headers(
            TRAVEL_DEPART_PATH,
            account,
            cred,
            json!({ "location_id": location_id }),
            &TRAVEL_EXTRA_HEADERS,
        )
        .await
    }

    /// 成长中心 · 领取到站旅行奖励。
    pub async fn travel_claim(
        &self,
        account: &Account,
        cred: &Value,
        record_id: i64,
    ) -> Result<(reqwest::StatusCode, Value)> {
        let body = if record_id > 0 {
            json!({ "record_id": record_id })
        } else {
            json!({})
        };
        self.post_json_auth_with_headers(
            TRAVEL_CLAIM_PATH,
            account,
            cred,
            body,
            &TRAVEL_EXTRA_HEADERS,
        )
        .await
    }
}

// ---------------------------------------------------------------------------
// 本机凭据读取（state.vscdb + safeStorage）
// ---------------------------------------------------------------------------

/// WorkBuddy 客户端的 Electron userData 目录。
///
/// 实测 WorkBuddy.exe（`D:\Programs\WorkBuddy`）的数据写在 `%APPDATA%\WorkBuddy`，
/// 旧版 CodeBuddy.exe 才用 `%APPDATA%\CodeBuddy`。本工具只接管 WorkBuddy。
pub fn user_data_dir() -> Option<std::path::PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    let dir = std::path::PathBuf::from(appdata).join("WorkBuddy");
    dir.is_dir().then_some(dir)
}

/// state.vscdb 里 safeStorage 密文的键名（换号写回时也要用）。
pub fn secret_key() -> String {
    secret_keys()[0].to_string()
}

/// 需要写入的 secret 键名。
///
/// WorkBuddy 客户端只认 `accessTokencn`（`%APPDATA%\WorkBuddy` 的库里只有这一个键）；
/// 旧版 CodeBuddy 用的 `accessToken` 是另一个客户端的事，不写。
pub fn secret_keys() -> [&'static str; 1] {
    [
        r#"secret://{"extensionId":"tencent-cloud.coding-copilot","key":"planning-genie.new.accessTokencn"}"#,
    ]
}

/// 读出并解密客户端当前登录的凭据 JSON（只读，不写任何文件）。
/// 换号（`core/client_switch.rs::switch_workbuddy`）也用它拿模板和判身份。
pub fn read_local_secret() -> Option<Value> {
    let dir = user_data_dir()?;
    let key = os_crypt::read_key(&dir.join("Local State")).ok()?;
    let conn =
        rusqlite::Connection::open(dir.join("User").join("globalStorage").join("state.vscdb"))
            .ok()?;
    // 注意：这列在库里存的是 TEXT（JSON 字符串），不是 BLOB
    let row: String = conn
        .query_row(
            "SELECT value FROM ItemTable WHERE key = ?1",
            [secret_key()],
            |r| r.get(0),
        )
        .ok()?;
    // 值形如 {"type":"Buffer","data":[118,49,48,…]}
    let wrapper: Value = serde_json::from_str(&row).ok()?;
    let bytes: Vec<u8> = wrapper["data"]
        .as_array()?
        .iter()
        .filter_map(|b| b.as_u64().map(|v| v as u8))
        .collect();
    let plain = os_crypt::decrypt(&key, &bytes).ok()?;
    serde_json::from_slice(&plain).ok()
}

/// 从 Cockpit Tools 的加密账号库导入多账号（用户明确要求的功能）。
///
/// `~/.cockpit_tools/workbuddy_accounts/<id>.json` 是 AES-256-GCM 加密的
/// 账号明细（`algorithm: "AES-256-GCM"`, `key_id: "local-secure-account-storage-v1"`），
/// 密钥是 `~/.cockpit_tools/secure-account-storage.key`（base64 的 32 字节），
/// nonce 在字段里，无 AAD —— 已实测解密。token 的 domain 有 workbuddy.cn 和
/// codebuddy.cn 两种，调用时跟随。
fn read_cockpit_accounts() -> Vec<Value> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let dir = home.join(".cockpit_tools").join("workbuddy_accounts");
    let key_file = home
        .join(".cockpit_tools")
        .join("secure-account-storage.key");
    if !dir.is_dir() || !key_file.is_file() {
        return Vec::new();
    }
    let Ok(key_text) = std::fs::read_to_string(&key_file) else {
        return Vec::new();
    };
    let Ok(key) = base64::engine::general_purpose::STANDARD.decode(key_text.trim()) else {
        return Vec::new();
    };
    let Ok(key_arr) = <[u8; 32]>::try_from(key.as_slice()) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(envelope) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        // 只认 Cockpit 的 AES-256-GCM 信封
        if envelope["algorithm"].as_str() != Some("AES-256-GCM")
            || envelope["ciphertext"].as_str().is_none()
            || envelope["nonce"].as_str().is_none()
        {
            continue;
        }
        let (Ok(nonce), Ok(cipher_text)) = (
            base64::engine::general_purpose::STANDARD
                .decode(envelope["nonce"].as_str().unwrap_or("")),
            base64::engine::general_purpose::STANDARD
                .decode(envelope["ciphertext"].as_str().unwrap_or("")),
        ) else {
            continue;
        };
        let Some(plain) = cockpit_cipher::decrypt(&key_arr, &nonce, &cipher_text) else {
            continue;
        };
        if let Ok(account) = serde_json::from_slice::<Value>(&plain) {
            out.push(account);
        }
    }
    out
}

/// 上面的解密辅助（避免和 os_crypt 名字冲突的小封装）。
mod cockpit_cipher {
    use aes_gcm::aead::{Aead, KeyInit, Payload};
    use aes_gcm::{Aes256Gcm, Nonce};

    pub fn decrypt(key: &[u8; 32], nonce: &[u8], cipher: &[u8]) -> Option<Vec<u8>> {
        Aes256Gcm::new(key.into())
            .decrypt(Nonce::from_slice(nonce), Payload::from(cipher))
            .ok()
    }
}

// ---------------------------------------------------------------------------
// OAuth 浏览器授权导入
// ---------------------------------------------------------------------------

fn non_empty(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn uid_value(value: &Value) -> Option<String> {
    non_empty(value)
        .map(str::to_string)
        .or_else(|| value.as_u64().map(|uid| uid.to_string()))
}

fn token_claims(access: &str) -> Option<Value> {
    let mut parts = access.trim().split('.');
    let (header, payload, signature) = (parts.next()?, parts.next()?, parts.next()?);
    if header.is_empty() || signature.is_empty() || parts.next().is_some() {
        return None;
    }
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    serde_json::from_slice(&decoded).ok()
}

/// access token 的 `exp`（毫秒时间戳）；不是 JWT 或没有 exp 时返回 None。
pub fn token_exp_ms(access: &str) -> Option<i64> {
    let claims = token_claims(access)?;
    let exp = parse_epoch_ms(&claims["exp"]);
    (exp > 0).then_some(exp)
}

/// 旧版可能只留了 access token。JWT 的 sub 仅用于恢复本地账号标识，
/// 调用服务时仍由 WorkBuddy 校验原始 token。
pub(crate) fn credential_uid(cred: &Value) -> Option<String> {
    uid_value(&cred["uid"])
        .or_else(|| uid_value(&cred["account_profile"]["uid"]))
        .or_else(|| uid_value(&token_claims(cred["access_token"].as_str()?)?["sub"]))
}

fn payloads(body: &Value) -> [&Value; 3] {
    [&body["data"]["data"], &body["data"], body]
}

fn response_ok(body: &Value) -> bool {
    body.get("code").map_or(true, |code| {
        matches!(code.as_i64(), Some(0 | 200)) || matches!(code.as_str(), Some("0" | "200"))
    })
}

fn browser_token_credential(body: &Value, now_ms: i64) -> Option<Value> {
    if !response_ok(body) {
        return None;
    }
    let pick = |keys: &[&str]| {
        payloads(body)
            .into_iter()
            .find_map(|data| keys.iter().find_map(|key| non_empty(&data[*key])))
    };
    let access = pick(&["accessToken", "access_token", "token"])?;
    let expires_at = payloads(body)
        .into_iter()
        .flat_map(|data| [&data["expiresAt"], &data["expires_at"]])
        .map(parse_epoch_ms)
        .find(|expiry| *expiry > 0)
        .or_else(|| {
            payloads(body)
                .into_iter()
                .flat_map(|data| [&data["expiresIn"], &data["expires_in"]])
                .filter_map(integer_value)
                .find(|seconds| *seconds > 0)
                .map(|seconds| now_ms.saturating_add(seconds.saturating_mul(1000)))
        })
        .unwrap_or(0);
    Some(json!({
        "access_token": access,
        "refresh_token": pick(&["refreshToken", "refresh_token"]).unwrap_or_default(),
        "expires_at": expires_at,
        "uid": payloads(body)
            .into_iter()
            .find_map(|data| uid_value(&data["uid"]))
            .unwrap_or_default(),
        "domain": pick(&["domain"]).unwrap_or_default(),
        "last_refresh_at": now_ms,
        "refresh_expires_at": payloads(body)
            .into_iter()
            .find_map(|data| {
                response_expiry_ms(
                    data,
                    ["refreshExpiresAt", "refresh_expires_at"],
                    ["refreshExpiresIn", "refresh_expires_in"],
                    now_ms,
                )
            })
            .unwrap_or(0),
    }))
}

fn account_profile(body: &Value) -> Option<&Value> {
    if !response_ok(body) {
        return None;
    }
    payloads(body)
        .into_iter()
        .flat_map(|data| [&data["account"], data])
        .find(|profile| uid_value(&profile["uid"]).is_some())
}

fn with_identity(mut cred: Value, profile: Option<&Value>) -> Option<(String, Value)> {
    let uid = if let Some(profile) = profile {
        cred["account_profile"] = profile.clone();
        uid_value(&profile["uid"])?
    } else {
        credential_uid(&cred)?
    };
    cred["uid"] = json!(uid);
    if cred["expires_at"].as_i64().unwrap_or(0) <= 0 {
        if let Some(claims) = cred["access_token"].as_str().and_then(token_claims) {
            cred["expires_at"] = json!(parse_epoch_ms(&claims["exp"]))
        }
    }
    Some((uid, cred))
}

impl WorkBuddyProvider {
    fn begin_authorization_request(&self) -> reqwest::RequestBuilder {
        self.http
            .post(format!("{AUTH_BASE}/v2/plugin/auth/state?platform=workbuddy"))
            .header("accept", "application/json")
            .header("X-Domain", AUTH_HOST)
            .header("X-No-Tenant-Id", "true")
            .header("X-No-Authorization", "true")
            .header("X-No-User-Id", "true")
            .header("X-No-Enterprise-Id", "true")
            .header("X-No-Department-Info", "true")
            .json(&json!({}))
    }

    fn poll_token_request(&self, base: &str, state: &str) -> reqwest::RequestBuilder {
        self.http
            .get(format!("{base}/v2/plugin/auth/token"))
            .query(&[("state", state)])
            .header("accept", "application/json")
            .header("X-No-Tenant-Id", "true")
            .header("X-No-Authorization", "true")
            .header("X-No-User-Id", "true")
            .header("X-No-Enterprise-Id", "true")
            .header("X-No-Department-Info", "true")
    }

    /// 发起授权：拿到 state 和浏览器授权地址。
    pub async fn begin_authorization(&self) -> Result<(String, String)> {
        let resp: Value = self
            .begin_authorization_request()
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let state = resp["data"]["state"]
            .as_str()
            .or_else(|| resp["state"].as_str())
            .ok_or_else(|| anyhow!("授权 state 接口没返回 state（上游可能已变更）"))?;
        let url = resp["data"]["authUrl"]
            .as_str()
            .or_else(|| resp["data"]["auth_url"].as_str())
            .or_else(|| resp["data"]["url"].as_str())
            .or_else(|| resp["authUrl"].as_str())
            .ok_or_else(|| anyhow!("授权 state 接口没返回授权地址"))?;
        Ok((state.to_string(), url.to_string()))
    }

    /// 轮询授权结果；旧版发起的待办会话仍在签发它的网关轮询。
    pub async fn poll_authorization(&self, state: &str, legacy: bool) -> Result<Option<(Account, Value)>> {
        let base = if legacy { BASE_DEFAULT } else { AUTH_BASE };
        let resp = self
            .poll_token_request(base, state)
            .send()
            .await
            .map_err(reqwest::Error::without_url)?;
        if resp.status() == 202 || resp.status() == 404 {
            return Ok(None);
        }
        let body: Value = resp
            .error_for_status()
            .map_err(reqwest::Error::without_url)?
            .json()
            .await
            .map_err(reqwest::Error::without_url)?;
        let now = chrono::Utc::now();
        let Some(cred) = browser_token_credential(&body, now.timestamp_millis()) else {
            return Ok(None);
        };
        let profile = self.fetch_account_profile(&cred, AUTH_BASE, None).await;
        let profile = match profile {
            Some(profile) => Some(profile),
            None => self.fetch_account_profile(&cred, base, Some(state)).await,
        };
        let (uid, cred) = with_identity(cred, profile.as_ref()).ok_or_else(|| {
            anyhow!("WorkBuddy 授权后未返回账号身份，请重新添加账号")
        })?;
        let label = non_empty(&cred["account_profile"]["nickname"])
            .map(str::to_string)
            .unwrap_or_else(|| format!("WorkBuddy {}", uid.chars().take(8).collect::<String>()));
        let account = Account {
            id: uid,
            provider: "workbuddy".to_string(),
            label,
            created_at: now.timestamp(),
            last_used: None,
            origin: "浏览器授权登录".to_string(),
        };
        Ok(Some((account, cred)))
    }

    async fn fetch_account_profile(
        &self,
        cred: &Value,
        base: &str,
        state: Option<&str>,
    ) -> Option<Value> {
        let body = self
            .account_profile_request(cred, base, state)?
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .json::<Value>()
            .await
            .ok()?;
        account_profile(&body).cloned()
    }

    fn account_profile_request(
        &self,
        cred: &Value,
        base: &str,
        state: Option<&str>,
    ) -> Option<reqwest::RequestBuilder> {
        let access = non_empty(&cred["access_token"])?;
        let mut request = self
            .http
            .get(match state {
                Some(_) => format!("{base}/v2/plugin/login/account"),
                None => format!("{base}/v2/plugin/account"),
            })
            .bearer_auth(access)
            .header("accept", "application/json")
            .header("X-Requested-With", "XMLHttpRequest")
            .header("X-No-User-Id", "true")
            .header("X-No-Enterprise-Id", "true")
            .header("X-No-Department-Info", "true");
        if let Some(state) = state {
            request = request.query(&[("state", state)]);
        } else {
            request = request.header("X-No-Tenant-Id", "true");
        }
        let domain = non_empty(&cred["domain"])
            .unwrap_or_else(|| base.trim_start_matches("https://"));
        Some(request.header("X-Domain", domain))
    }

    pub(crate) async fn recover_switch_identity(&self, cred: &Value) -> Option<Value> {
        let profile = self.fetch_account_profile(cred, AUTH_BASE, None).await;
        with_identity(cred.clone(), profile.as_ref()).map(|(_, cred)| cred)
    }

    /// 构造 WorkBuddy 刷新请求：走桌面端认证网关 `www.workbuddy.cn`，来源头 `plugin`，
    /// 账号 domain 放在 `X-Domain` 头里（缺省回退 `www.workbuddy.cn`，对齐 Cockpit #3902）。
    fn refresh_request(&self, cred: &Value) -> Result<reqwest::RequestBuilder> {
        let rt = cred["refresh_token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("凭据里没有 refresh token"))?;
        let domain = non_empty(&cred["domain"]).unwrap_or(AUTH_HOST);
        let req = self
            .http
            .post(format!("{AUTH_BASE}{REFRESH_PATH}"))
            .header(
                reqwest::header::AUTHORIZATION,
                format!("Bearer {}", cred["access_token"].as_str().unwrap_or("")),
            )
            .header("X-Refresh-Token", rt)
            .header("X-Auth-Refresh-Source", "plugin")
            .header("X-Domain", domain)
            .header("accept", "application/json")
            .json(&json!({}));
        Ok(req)
    }
}

// ---------------------------------------------------------------------------
// 凭据续期引擎（对齐 Cockpit Tools v1.6.9 的 WorkBuddy renewal 思路）
// ---------------------------------------------------------------------------

type CredPersistHook = fn(&str, &str, &Value);
type CredFetchHook = fn(&str, &str) -> Option<Value>;

static CRED_HOOKS: OnceLock<(CredPersistHook, CredFetchHook)> = OnceLock::new();

/// 注册账号池读写钩子（由 commands 启动时挂上，provider 层不反向依赖 commands）。
pub fn set_cred_hooks(persist: CredPersistHook, fetch: CredFetchHook) {
    let _ = CRED_HOOKS.set((persist, fetch));
}

fn pool_fetch(account: &Account) -> Option<Value> {
    let (_, fetch) = CRED_HOOKS.get()?;
    fetch(&account.provider, &account.id)
}

fn pool_persist(account: &Account, cred: &Value) {
    if let Some((persist, _)) = CRED_HOOKS.get() {
        persist(&account.provider, &account.id, cred);
    }
}

/// 提前多久开始续期（30 分钟）。
const REFRESH_AHEAD_MS: i64 = 30 * 60 * 1000;
/// 同一账号两次续期尝试的最小间隔（防止并发/短时间重复轮换 RT）。
const RENEW_ATTEMPT_COOLDOWN_MS: u128 = 30_000;
/// 续期失败后的退避时间。
const RENEW_FAILURE_BACKOFF_MS: u128 = 15 * 60 * 1000;
/// 秒/毫秒时间戳的判定阈值（1000 亿以下视为秒）。
const MS_THRESHOLD: i64 = 100_000_000_000;

static RENEWAL_LOCKS: OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();

/// 每个账号一把续期锁：切号、后台同步、401 抢救共用，保证同一时刻只刷一次。
pub async fn account_lock(account: &Account) -> Arc<tokio::sync::Mutex<()>> {
    let locks = RENEWAL_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let key = format!("{}:{}", account.provider, account.id);
    let mut map = locks.lock().unwrap_or_else(|e| e.into_inner());
    map.entry(key)
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

#[derive(Default)]
struct RenewalAttempt {
    last_attempt: Option<Instant>,
    last_failure: Option<Instant>,
}

static RENEWAL_ATTEMPTS: OnceLock<Mutex<HashMap<String, RenewalAttempt>>> = OnceLock::new();

fn attempts() -> &'static Mutex<HashMap<String, RenewalAttempt>> {
    RENEWAL_ATTEMPTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn begin_renew_attempt(account: &Account) -> bool {
    let now = Instant::now();
    let mut map = attempts().lock().unwrap_or_else(|e| e.into_inner());
    let entry = map.entry(account.id.clone()).or_default();
    if entry
        .last_failure
        .is_some_and(|at| now.saturating_duration_since(at).as_millis() < RENEW_FAILURE_BACKOFF_MS)
    {
        return false;
    }
    if entry
        .last_attempt
        .is_some_and(|at| now.saturating_duration_since(at).as_millis() < RENEW_ATTEMPT_COOLDOWN_MS)
    {
        return false;
    }
    entry.last_attempt = Some(now);
    true
}

fn mark_renew_success(account: &Account) {
    let mut map = attempts().lock().unwrap_or_else(|e| e.into_inner());
    let entry = map.entry(account.id.clone()).or_default();
    entry.last_failure = None;
}

fn mark_renew_failure(account: &Account) {
    let mut map = attempts().lock().unwrap_or_else(|e| e.into_inner());
    let entry = map.entry(account.id.clone()).or_default();
    entry.last_failure = Some(Instant::now());
}

/// 秒/毫秒统一成毫秒。
pub fn normalize_ms(value: i64) -> i64 {
    if (1..MS_THRESHOLD).contains(&value) {
        value.saturating_mul(1000)
    } else {
        value
    }
}

/// 凭据到期时间（毫秒）：优先 `expires_at`（兼容旧秒级），否则从 access token 的 JWT exp 推。
pub fn cred_expiry_ms(cred: &Value) -> i64 {
    let stored = cred["expires_at"]
        .as_i64()
        .map(normalize_ms)
        .unwrap_or(0);
    if stored > 0 {
        return stored;
    }
    cred["access_token"]
        .as_str()
        .and_then(token_exp_ms)
        .unwrap_or(0)
}

fn cred_last_refresh_ms(cred: &Value) -> Option<i64> {
    cred["last_refresh_at"]
        .as_i64()
        .map(normalize_ms)
        .filter(|v| *v > 0)
}

fn cred_enterprise<'a>(cred: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| {
        cred.get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    })
}

fn enterprise_of(cred: &Value) -> Option<&str> {
    cred_enterprise(cred, &["enterprise_id", "enterpriseId"]).or_else(|| {
        cred.get("account_profile")
            .and_then(|profile| cred_enterprise(profile, &["enterpriseId", "enterprise_id"]))
    })
}

/// 同 uid、同企业才算同一个账号（避免把同一 uid 的企业/个人租户凭据串了）。
fn same_buddy_owner(account: &Account, cred: &Value, local: &Value) -> bool {
    let target_uid = cred["uid"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| account.id.trim());
    let local_uid = local["uid"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    if target_uid.is_empty()
        || local_uid.is_empty()
        || !target_uid.eq_ignore_ascii_case(local_uid)
    {
        return false;
    }
    enterprise_of(cred) == enterprise_of(local)
}

fn local_same_login(account: &Account, cred: &Value) -> Option<Value> {
    let (_local_account, local_cred) = crate::core::client_switch::workbuddy_client_login()?;
    same_buddy_owner(account, cred, &local_cred).then_some(local_cred)
}

/// 客户端里的凭据是否比池里的新：优先比较 lastRefreshTime，否则比较到期时间。
///
/// 当桌面端用更新的会话替换了旧登录时，新会话的过期时间可能略短于旧记录，
/// 只要尚未过期（`new_exp > now_ms`）仍应采纳（对齐 Cockpit v1.6.6+）。
fn local_cred_newer_at(local: &Value, current: &Value, now_ms: i64) -> bool {
    let local_access = local["access_token"].as_str().unwrap_or("");
    let local_refresh = local["refresh_token"].as_str().unwrap_or("");
    if local_access.trim().is_empty() || local_refresh.trim().is_empty() {
        return false;
    }
    if local_access == current["access_token"].as_str().unwrap_or("")
        && local_refresh == current["refresh_token"].as_str().unwrap_or("")
    {
        return false;
    }
    let old_exp = cred_expiry_ms(current);
    let new_exp = cred_expiry_ms(local);
    if new_exp <= 0 {
        return false;
    }
    match (cred_last_refresh_ms(current), cred_last_refresh_ms(local)) {
        (Some(a), Some(b)) => b > a && (new_exp >= old_exp || new_exp > now_ms),
        _ => new_exp > old_exp,
    }
}

fn local_cred_newer(local: &Value, current: &Value) -> bool {
    local_cred_newer_at(local, current, chrono::Utc::now().timestamp_millis())
}

/// 桌面端是否持有与池内同一份（或更新的）会话，从而应由桌面端负责续期。
///
/// 若池内凭据是更新的独立授权（`last_refresh_at` 更新，且 access/refresh token 均不同），
/// 运行中的旧桌面端无法替这份独立会话续期，不能再压制工具续期（对齐 Cockpit v1.6.9 #4001）。
fn desktop_owns_session(current: &Value, local: &Value, client_running: bool) -> bool {
    if !client_running {
        return false;
    }
    let local_refresh = local["refresh_token"].as_str().unwrap_or("").trim();
    if local_refresh.is_empty() {
        return false;
    }
    let stored_is_newer = match (cred_last_refresh_ms(current), cred_last_refresh_ms(local)) {
        (Some(stored), Some(desktop)) => stored > desktop,
        _ => false,
    };
    let current_access = current["access_token"].as_str().unwrap_or("").trim();
    let local_access = local["access_token"].as_str().unwrap_or("").trim();
    let current_refresh = current["refresh_token"].as_str().unwrap_or("").trim();
    let separate = !current_refresh.is_empty()
        && current_access != local_access
        && current_refresh != local_refresh;
    !(stored_is_newer && separate)
}

fn adopt_local(current: &Value, local: &Value) -> Value {
    let mut merged = current.clone();
    for key in [
        "access_token",
        "refresh_token",
        "expires_at",
        "refresh_expires_at",
        "last_refresh_at",
        "domain",
        "account_profile",
    ] {
        let value = &local[key];
        let usable = match value {
            Value::Null => false,
            Value::String(text) => !text.trim().is_empty(),
            _ => true,
        };
        if usable {
            merged[key] = value.clone();
        }
    }
    if merged["expires_at"].as_i64().unwrap_or(0) <= 0 {
        let exp = cred_expiry_ms(local);
        if exp > 0 {
            merged["expires_at"] = json!(exp);
        }
    }
    merged
}

fn needs_refresh(cred: &Value, now_ms: i64) -> bool {
    let expires = cred_expiry_ms(cred);
    expires > 0 && expires <= now_ms + REFRESH_AHEAD_MS
}

fn sync_refreshed_to_client(account: &Account, cred: &Value) {
    let uid = cred["uid"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&account.id);
    if let Err(err) = crate::core::wb_session::write_refreshed_token(cred, uid) {
        eprintln!("[WorkBuddy] 刷新后的凭据回写客户端失败（{}）：{err}", account.id);
    }
}

/// 续期/采纳新凭据后，同步更新 CodeBuddy CLI 的 token（开关开启且 CLI 当前仍
/// 使用旧 token 时才覆盖；失败只记日志，不影响 WorkBuddy 续期本身）。
fn sync_refreshed_to_cli(old_creds: &[&Value], new_cred: &Value) {
    let enabled = crate::core::config::AppConfig::load()
        .map(|config| config.scheduler.agent("workbuddy").cli_sync_enabled)
        .unwrap_or(false);
    if !enabled {
        return;
    }
    let new_token = new_cred["access_token"].as_str().unwrap_or("");
    if new_token.trim().is_empty() {
        return;
    }
    let old_tokens: Vec<&str> = old_creds
        .iter()
        .filter_map(|cred| cred["access_token"].as_str())
        .filter(|token| !token.trim().is_empty() && *token != new_token)
        .collect();
    if old_tokens.is_empty() {
        return;
    }
    if let Err(err) =
        crate::core::platform::codebuddy_cli::sync_refreshed_token(&old_tokens, new_token)
    {
        eprintln!("[WorkBuddy] 续期后同步 CodeBuddy CLI 登录态失败：{err}");
    }
}

async fn refresh_with_provider(account: &Account, current: &Value) -> Result<Value, String> {
    let provider = WorkBuddyProvider::new();
    provider
        .refresh(account, current)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "WorkBuddy 刷新未返回新凭据".to_string())
}

/// 后台/签到前的凭据保鲜：临期才处理，先核对本机客户端的最新凭据，
/// 客户端仍在运行并持有同一账号时交给客户端续期，客户端未运行时自己续期并回写。
pub async fn ensure_fresh(account: &Account, cred: &Value) -> Value {
    let lock = account_lock(account).await;
    let _guard = lock.lock().await;

    let latest = pool_fetch(account).unwrap_or_else(|| cred.clone());
    if latest != *cred {
        return latest;
    }
    let now_ms = chrono::Utc::now().timestamp_millis();
    if !needs_refresh(&latest, now_ms) {
        return latest;
    }

    let local = local_same_login(account, &latest);
    let client_running = crate::core::launcher::client_process_state("workbuddy")
        != crate::core::launcher::ClientProcessState::Absent;
    if let Some(local_cred) = &local {
        if local_cred_newer(local_cred, &latest) {
            let merged = adopt_local(&latest, local_cred);
            pool_persist(account, &merged);
            sync_refreshed_to_cli(&[&latest, local_cred], &merged);
            return merged;
        }
        if desktop_owns_session(&latest, local_cred, client_running) {
            // 客户端在跑（或进程状态未知）且持有同一会话：RT 正被客户端持有，别抢着轮换
            return latest;
        }
    }

    if !begin_renew_attempt(account) {
        return latest;
    }
    match refresh_with_provider(account, &latest).await {
        Ok(fresh) => {
            if local.is_some() && !client_running {
                sync_refreshed_to_client(account, &fresh);
            }
            mark_renew_success(account);
            pool_persist(account, &fresh);
            sync_refreshed_to_cli(
                &[&latest].into_iter().chain(local.as_ref()).collect::<Vec<_>>(),
                &fresh,
            );
            fresh
        }
        Err(err) => {
            eprintln!("[WorkBuddy] 后台续期失败（{}）：{err}", account.id);
            if let Some(local_cred) = local_same_login(account, &latest) {
                if local_cred_newer(&local_cred, &latest) {
                    let merged = adopt_local(&latest, &local_cred);
                    pool_persist(account, &merged);
                    sync_refreshed_to_cli(&[&latest, &local_cred], &merged);
                    return merged;
                }
            }
            mark_renew_failure(account);
            latest
        }
    }
}

/// 接口返回 401 时的抢救：先看池里是否已有别的任务刷出的新凭据，再核对客户端，
/// 都没有才强制续期一次并落盘；同一账号同一时刻只允许一个刷新在跑。
pub async fn force_refresh_after_401(account: &Account, cred: &Value) -> Option<Value> {
    let lock = account_lock(account).await;
    let _guard = lock.lock().await;

    let latest = pool_fetch(account).unwrap_or_else(|| cred.clone());
    let rejected = cred["access_token"].as_str().unwrap_or("");
    let latest_token = latest["access_token"].as_str().unwrap_or("");
    if !latest_token.is_empty() && latest_token != rejected {
        return Some(latest);
    }

    let local = local_same_login(account, &latest);
    let client_running = crate::core::launcher::client_process_state("workbuddy")
        != crate::core::launcher::ClientProcessState::Absent;
    if let Some(local_cred) = &local {
        if local_cred_newer(local_cred, &latest) {
            let merged = adopt_local(&latest, local_cred);
            pool_persist(account, &merged);
            sync_refreshed_to_cli(&[&latest, local_cred], &merged);
            return Some(merged);
        }
        if desktop_owns_session(&latest, local_cred, client_running) {
            return None;
        }
    }

    if !begin_renew_attempt(account) {
        return None;
    }
    match refresh_with_provider(account, &latest).await {
        Ok(fresh) => {
            if local.is_some() && !client_running {
                sync_refreshed_to_client(account, &fresh);
            }
            mark_renew_success(account);
            pool_persist(account, &fresh);
            sync_refreshed_to_cli(
                &[&latest].into_iter().chain(local.as_ref()).collect::<Vec<_>>(),
                &fresh,
            );
            Some(fresh)
        }
        Err(err) => {
            eprintln!("[WorkBuddy] 401 抢救续期失败（{}）：{err}", account.id);
            if let Some(local_cred) = local_same_login(account, &latest) {
                if local_cred_newer(&local_cred, &latest) {
                    let merged = adopt_local(&latest, &local_cred);
                    pool_persist(account, &merged);
                    sync_refreshed_to_cli(&[&latest, &local_cred], &merged);
                    return Some(merged);
                }
            }
            mark_renew_failure(account);
            None
        }
    }
}

// ---------------------------------------------------------------------------
// Provider 实现
// ---------------------------------------------------------------------------

#[async_trait]
impl Provider for WorkBuddyProvider {
    fn id(&self) -> &'static str {
        "workbuddy"
    }

    fn display_name(&self) -> &'static str {
        "WorkBuddy"
    }

    fn accent(&self) -> &'static str {
        // 腾讯蓝
        "#0052d9"
    }

    fn docs_url(&self) -> &'static str {
        "https://www.codebuddy.cn"
    }

    async fn discover(&self) -> Result<Vec<(Account, Value)>> {
        // 优先读 Cockpit Tools 的加密账号库（可能有多账号）；
        // 没有再退回本机 WorkBuddy 客户端的当前登录态（单账号）。
        let cockpit = read_cockpit_accounts();
        if !cockpit.is_empty() {
            let now = chrono::Utc::now().timestamp();
            let mut out = Vec::new();
            for a in cockpit {
                let uid = a["uid"].as_str().unwrap_or("");
                if uid.is_empty() {
                    continue;
                }
                let label = a["nickname"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .or_else(|| a["email"].as_str().map(String::from))
                    .unwrap_or_else(|| format!("WorkBuddy {}", &uid[..uid.len().min(8)]));
                let account = Account {
                    id: uid.to_string(),
                    provider: "workbuddy".to_string(),
                    label,
                    created_at: now,
                    last_used: None,
                    origin: "Cockpit Tools 账号库".to_string(),
                };
                let cred = json!({
                    "access_token": a["access_token"].as_str().unwrap_or(""),
                    "refresh_token": a["refresh_token"].as_str().unwrap_or(""),
                    "expires_at": a["expires_at"].as_i64().unwrap_or(0),
                    "uid": uid,
                    "domain": a["domain"].as_str().unwrap_or(""),
                });
                out.push((account, cred));
            }
            if !out.is_empty() {
                return Ok(out);
            }
        }

        // 本机客户端登录态（单账号）：新版解密共享 auth 文件、老版解密
        // state.vscdb（`workbuddy_client_login` 内部按客户端版本选择）
        if let Some((account, cred)) = crate::core::client_switch::workbuddy_client_login() {
            return Ok(vec![(account, cred)]);
        }
        Ok(Vec::new())
    }

    async fn status(&self, account: &Account, cred: &Value) -> Result<CheckinStatus> {
        // 主接口失败（路径变更 / 请求失败）时退回旧路径
        let tried = self
            .post_json_auth(STATUS_PATH, account, cred, json!({}))
            .await;
        let (code, body) = match tried {
            Ok(r) if r.0.is_success() => r,
            Ok(r) if r.0.as_u16() == 401 => {
                return Err(anyhow!("签到状态接口返回 HTTP 401"));
            }
            _ => self
                .post_json_auth(STATUS_PATH_FALLBACK, account, cred, json!({}))
                .await
                .map_err(|e| anyhow!("签到状态接口请求失败：{e}"))?,
        };
        if !code.is_success() {
            return Err(anyhow!("签到状态接口返回 HTTP {}", code.as_u16()));
        }

        let data = body.get("data").cloned().unwrap_or_else(|| body.clone());
        let checked = data["todayCheckedIn"]
            .as_bool()
            .or_else(|| data["today_checked_in"].as_bool())
            .or_else(|| data["todayChecked"].as_bool())
            .unwrap_or(false);
        let active = data["active"].as_bool().unwrap_or(true);
        let streak = data["streakDays"]
            .as_i64()
            .or_else(|| data["streak_days"].as_i64())
            .unwrap_or(0);
        let daily = data["dailyCredit"]
            .as_i64()
            .or_else(|| data["daily_credit"].as_i64())
            .unwrap_or(0);
        let bonus = data["todayCredit"]
            .as_i64()
            .or_else(|| data["today_credit"].as_i64())
            .map(|c| (c - daily).max(0))
            .unwrap_or(0);

        if !active {
            return Ok(CheckinStatus {
                state: ClaimState::NotAvailable,
                message: "签到活动未开启".to_string(),
                ..Default::default()
            });
        }
        Ok(if checked {
            CheckinStatus {
                state: ClaimState::Claimed,
                points: daily + bonus,
                streak_days: streak as i32,
                message: "今日已签到".to_string(),
                ..Default::default()
            }
        } else {
            CheckinStatus {
                state: ClaimState::Claimable,
                points: daily + bonus,
                streak_days: streak as i32,
                message: format!("可签到 +{} 积分", daily + bonus),
                ..Default::default()
            }
        })
    }

    async fn claim(&self, account: &Account, cred: &Value) -> Result<ClaimOutcome> {
        let (code, body) = self
            .post_json_auth(CLAIM_PATH, account, cred, json!({}))
            .await?;
        if !code.is_success() {
            let msg = body["message"]
                .as_str()
                .or_else(|| body["msg"].as_str())
                .unwrap_or("");
            return Err(anyhow!("签到失败 HTTP {} {msg}", code.as_u16()));
        }
        let data = body.get("data").cloned().unwrap_or_else(|| body.clone());
        let success = data["success"].as_bool().unwrap_or(true);
        let credit = data["credit"]
            .as_i64()
            .or_else(|| data["reward"].as_i64())
            .or_else(|| data["credit"].as_f64().map(|f| f as i64))
            .unwrap_or(0);
        if success {
            Ok(ClaimOutcome::claimed(
                credit,
                format!("签到成功 +{credit} 积分"),
            ))
        } else {
            Ok(ClaimOutcome::already(
                credit,
                data["message"].as_str().unwrap_or("今日已签到"),
            ))
        }
    }

    async fn quota(&self, account: &Account, cred: &Value) -> Result<Quota> {
        let now = chrono::Local::now();
        let now_ms = now.timestamp_millis();
        let range_begin = now.format("%Y-%m-%d %H:%M:%S").to_string();
        let range_end = (now + chrono::Duration::days(365 * 101))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        let (items_res, summary_res) = tokio::join!(
            self.post_json_auth(
                RESOURCE_PATH,
                account,
                cred,
                json!({
                    "PageNumber": 1,
                    "PageSize": 200,
                    "ProductCode": "p_tcaca",
                    "Status": [0, 3],
                    "PackageEndTimeRangeBegin": range_begin,
                    "PackageEndTimeRangeEnd": range_end,
                }),
            ),
            self.post_json_auth(SUMMARY_PATH, account, cred, json!({})),
        );
        let (code, body) = items_res?;
        if !code.is_success() {
            return Err(anyhow!("积分接口返回 HTTP {}", code.as_u16()));
        }

        // 响应结构有几种可能的嵌套路径，按 Cockpit 的经验逐个找 accounts 数组
        let candidates: Vec<Value> = [
            "data/resources",
            "data/data/Response/Data/Accounts",
            "data/Response/Data/Accounts",
            "data",
        ]
        .iter()
        .filter_map(|path| {
            let mut cur = &body;
            for seg in path.split('/') {
                cur = cur.get(seg)?;
            }
            cur.as_array().cloned()
        })
        .next()
        .unwrap_or_default();

        let mut items = Vec::new();
        let mut granted = 0.0;
        let mut used = 0.0;
        let mut remaining = 0.0;
        for acc in &candidates {
            let g = num(&acc["CycleCapacitySizePrecise"]).max(num(&acc["CycleCapacitySize"]));
            let u = num(&acc["CycleCapacityUsedPrecise"]).max(num(&acc["CycleCapacityUsed"]));
            let r = num(&acc["CycleCapacityRemainPrecise"]).max(num(&acc["CycleCapacityRemain"]));
            granted += g;
            used += u;
            remaining += r;
            items.push(CreditItem {
                credit_type: code_kind(acc["PackageCode"].as_str().unwrap_or("")).to_string(),
                granted: g,
                consumed: u,
                remaining: r,
                granted_at_ms: 0,
                expire_at_ms: package_expire_ms(acc),
                package_name: acc["PackageName"].as_str().unwrap_or("").to_string(),
                refresh_at_ms: package_refresh_ms(acc),
            });
        }

        // 总量与分组以服务端 summary 为准（口径与官网一致，本机探针核对过
        // TotalCredits == 旧接口逐项求和）；summary 挂了退回旧的逐项求和。
        let summary = summary_res
            .ok()
            .filter(|(code, _)| code.is_success())
            .and_then(|(_, body)| parse_summary(&body));
        match summary {
            Some((sg, su, sr, mut groups)) => {
                for group in &mut groups {
                    let (time_ms, uses_expiry) = group_time(&items, &group.kind, now_ms);
                    group.time_ms = time_ms;
                    group.uses_expiry = uses_expiry;
                }
                let message = format!("剩余 {} / 共 {} credits", fmt_amount(sr), fmt_amount(sg));
                Ok(Quota {
                    total_granted: sg,
                    total_consumed: su,
                    total_remaining: sr,
                    items,
                    message,
                    expiring_amount: 0.0,
                    refresh_at_ms: 0,
                    credit_groups: groups,
                })
            }
            None => {
                if items.is_empty() {
                    return Ok(Quota::empty(
                        "积分接口返回了数据，但没找到资源列表（上游可能已变更）",
                    ));
                }
                let message = format!(
                    "剩余 {} / 共 {} credits",
                    fmt_amount(remaining),
                    fmt_amount(granted)
                );
                Ok(Quota {
                    total_granted: granted,
                    total_consumed: used,
                    total_remaining: remaining,
                    items,
                    message,
                    expiring_amount: 0.0,
                    refresh_at_ms: 0,
                    credit_groups: Vec::new(),
                })
            }
        }
    }

    /// token 过期时用 X-Refresh-Token 换新（实测 token 有效期很长，极少触发）。
    async fn refresh(&self, _account: &Account, cred: &Value) -> Result<Option<Value>> {
        let resp = self.refresh_request(cred)?.send().await?;
        if !resp.status().is_success() {
            return Err(anyhow!("token 刷新失败 HTTP {}", resp.status().as_u16()));
        }
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        if !response_ok(&body) {
            let msg = body["message"]
                .as_str()
                .or_else(|| body["msg"].as_str())
                .unwrap_or("");
            let code = body.get("code").map(Value::to_string).unwrap_or_default();
            return Err(anyhow!("token 刷新失败（code={code} {msg}）"));
        }
        let data = body.get("data").cloned().unwrap_or_else(|| body.clone());
        let access = data["accessToken"]
            .as_str()
            .or_else(|| data["access_token"].as_str())
            .unwrap_or("");
        if access.is_empty() {
            return Err(anyhow!("刷新响应里没有 accessToken（上游可能已变更）"));
        }
        let mut fresh = cred.clone();
        fresh["access_token"] = json!(access);
        // 到期时间跟着新 token 走：优先用响应里的 expiresAt/expiresIn，
        // 没有再看 JWT 的 exp；不更新的话凭据会一直停在旧的有效期上，
        // 后续换号/签到会误判「已过期」而反复刷新、把 RT 轮换废。
        let now_ms = chrono::Utc::now().timestamp_millis();
        let expires = response_expiry_ms(
            &data,
            ["expiresAt", "expires_at"],
            ["expiresIn", "expires_in"],
            now_ms,
        )
        .or_else(|| token_exp_ms(access));
        if let Some(exp) = expires {
            fresh["expires_at"] = json!(exp);
        }
        if let Some(refresh_exp) = response_expiry_ms(
            &data,
            ["refreshExpiresAt", "refresh_expires_at"],
            ["refreshExpiresIn", "refresh_expires_in"],
            now_ms,
        ) {
            fresh["refresh_expires_at"] = json!(refresh_exp);
        }
        if let Some(domain) = data["domain"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            fresh["domain"] = json!(domain);
        }
        if let Some(new_rt) = data["refreshToken"]
            .as_str()
            .or_else(|| data["refresh_token"].as_str())
            .filter(|s| !s.is_empty())
        {
            fresh["refresh_token"] = json!(new_rt);
        }
        fresh["last_refresh_at"] = json!(now_ms);
        Ok(Some(fresh))
    }
}

// ---------------------------------------------------------------------------
// 积分分组与明细（5.9.3 新端点，协议参考 cockpit-tools，独立实现）
// ---------------------------------------------------------------------------

/// 官方分组 → 包代码清单（与 summary 的 CreditGroups.Kind 对齐）。
const PLAN_BASE_CODES: &[&str] = &[
    "TCACA_code_002_AkiJS3ZHF5",
    "TCACA_code_005_maRGyrHhw1",
    "TCACA_code_003_FAnt7lcmRT",
    "TCACA_code_023_4xbGhMrE6q",
    "TCACA_code_026_BaESVICNoi",
    "TCACA_code_027_0FCGVA6vSa",
    "TCACA_code_043_6oIkxT7Z0S",
    "TCACA_code_008_cfWoLwvjU4",
    "TCACA_code_035_ArVxJcGDsm",
    "TCACA_code_039_KRcQj7wUat",
    "TCACA_code_040_mi9rCYg46x",
];
const PLAN_BONUS_CODES: &[&str] = &["TCACA_code_028_NtpWi0jzXs", "TCACA_code_037_WxOD3MpI2o"];
const BENEFIT_CODES: &[&str] = &[
    "TCACA_code_007_nzdH5h4Nl0",
    "TCACA_code_029_6wCGEWquYy",
    "TCACA_code_030_BjSt89qTvr",
];
const ADDON_CODES: &[&str] = &[
    "TCACA_code_009_0XmEQc2xOf",
    "TCACA_code_038_OhvqZtiPKr",
    "TCACA_code_036_lupO5WgNdG",
];
/// 明细接口按付费/免费分两条路由，各只认自己清单里的包代码。
const PAID_ROUTE_CODES: &[&str] = &[
    "TCACA_code_002_AkiJS3ZHF5",
    "TCACA_code_005_maRGyrHhw1",
    "TCACA_code_003_FAnt7lcmRT",
    "TCACA_code_023_4xbGhMrE6q",
    "TCACA_code_026_BaESVICNoi",
    "TCACA_code_027_0FCGVA6vSa",
    "TCACA_code_043_6oIkxT7Z0S",
    "TCACA_code_009_0XmEQc2xOf",
    "TCACA_code_038_OhvqZtiPKr",
    "TCACA_code_036_lupO5WgNdG",
];
const FREE_ROUTE_CODES: &[&str] = &[
    "TCACA_code_001_PqouKr6QWV",
    "TCACA_code_008_cfWoLwvjU4",
    "TCACA_code_035_ArVxJcGDsm",
    "TCACA_code_006_DbXS0lrypC",
    "TCACA_code_039_KRcQj7wUat",
    "TCACA_code_040_mi9rCYg46x",
    "TCACA_code_007_nzdH5h4Nl0",
    "TCACA_code_028_NtpWi0jzXs",
    "TCACA_code_037_WxOD3MpI2o",
    "TCACA_code_029_6wCGEWquYy",
    "TCACA_code_030_BjSt89qTvr",
];

/// 积分明细弹窗里的一个资源包。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreditPackage {
    pub id: String,
    /// 发放原因（AccountAttributes.grantReason），没有则用平台包名
    pub name: String,
    pub total: f64,
    pub used: f64,
    pub remaining: f64,
    pub expire_at_ms: i64,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreditPackagePage {
    pub items: Vec<CreditPackage>,
    pub total: i64,
    pub has_more: bool,
}

/// 消耗明细的一行（近 30 天）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreditUsageRow {
    pub request_id: String,
    /// 服务端给的本地时间字符串（YYYY-MM-DD HH:mm:ss），直接展示
    pub time: String,
    pub input: String,
    pub input_trunc: String,
    pub credit: f64,
    pub model: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreditUsagePage {
    pub items: Vec<CreditUsageRow>,
    pub total: i64,
}

fn opt_num(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_i64().map(|i| i as f64))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

fn num(v: &Value) -> f64 {
    opt_num(v).unwrap_or(0.0)
}

/// 消息里的金额：整数不带小数，非整数最多两位（避免 3805.50000093 这种长尾）。
fn fmt_amount(v: f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// 包代码 → 官方分组 kind；不在映射里的（001 免费日包 / 006 赠送等）归 "other"。
fn code_kind(code: &str) -> &'static str {
    if PLAN_BASE_CODES.contains(&code) {
        "plan_base"
    } else if PLAN_BONUS_CODES.contains(&code) {
        "plan_bonus"
    } else if BENEFIT_CODES.contains(&code) {
        "benefit"
    } else if ADDON_CODES.contains(&code) {
        "addon"
    } else {
        "other"
    }
}

/// 分组 → 组内全部包代码（明细弹窗按这个清单查询）。
fn group_codes(kind: &str) -> &'static [&'static str] {
    match kind {
        "plan_base" => PLAN_BASE_CODES,
        "plan_bonus" => PLAN_BONUS_CODES,
        "benefit" => BENEFIT_CODES,
        "addon" => ADDON_CODES,
        _ => &[],
    }
}

/// 解析 summary：返回 (总发放, 总已用, 总剩余, 非空分组)。
/// 结构异常返回 None（调用方退回旧的逐项求和口径）。
fn parse_summary(body: &Value) -> Option<(f64, f64, f64, Vec<CreditGroup>)> {
    if !matches!(body["code"].as_i64(), Some(0) | Some(200)) {
        return None;
    }
    let data = &body["data"];
    let remaining = opt_num(&data["TotalCredits"])?;
    let raw = data["CreditGroups"].as_array()?;
    let mut groups = Vec::new();
    let mut granted = 0.0;
    let mut used = 0.0;
    for g in raw {
        let kind = g["Kind"].as_str()?.to_string();
        let total = num(&g["CycleTotalCapacity"]);
        let g_used = num(&g["CycleUsedCapacity"]);
        let g_remaining = num(&g["CycleRemainCapacity"]);
        let count = g["TotalCount"].as_i64().unwrap_or(0);
        granted += total;
        used += g_used;
        // 服务端四种分组都会返回，没包的组不展示（低噪音）
        if count == 0 && total == 0.0 && g_used == 0.0 && g_remaining == 0.0 {
            continue;
        }
        groups.push(CreditGroup {
            kind,
            name: g["Name"].as_str().unwrap_or("").to_string(),
            total,
            used: g_used,
            remaining: g_remaining,
            count,
            time_ms: 0,
            uses_expiry: false,
        });
    }
    // 固定展示顺序：套餐基础 / 套餐赠送 / 平台奖励 / 购买
    groups.sort_by_key(|g| match g.kind.as_str() {
        "plan_base" => 0,
        "plan_bonus" => 1,
        "benefit" => 2,
        "addon" => 3,
        _ => 4,
    });
    Some((granted, used, remaining, groups))
}

/// 分组的时间线索：benefit/addon 看「最近到期」（只算还有剩余的批次），
/// plan_base/plan_bonus 看「下次刷新」。没有可展示的为 0。
fn group_time(items: &[CreditItem], kind: &str, now_ms: i64) -> (i64, bool) {
    let uses_expiry = matches!(kind, "benefit" | "addon");
    let time = items
        .iter()
        .filter(|i| i.credit_type == kind)
        .filter_map(|i| {
            if uses_expiry {
                (i.remaining > 0.0 && i.expire_at_ms > now_ms).then_some(i.expire_at_ms)
            } else {
                (i.refresh_at_ms > now_ms).then_some(i.refresh_at_ms)
            }
        })
        .min()
        .unwrap_or(0);
    (time, uses_expiry)
}

/// 明细弹窗的请求体：有效期内 / 已过期两种口径（与 5.9.3 客户端一致）。
fn detail_body(page: u32, expired: bool) -> Value {
    let now = chrono::Local::now().naive_local();
    let mut body = json!({
        "PageNumber": page.max(1),
        "PageSize": 200,
        "IsDisplayTotalInfo": true,
        "Status": if expired { [2, 3] } else { [0, 3] },
    });
    if expired {
        // 101 年历史窗口 + 按结束时间倒序
        let begin = now
            .checked_sub_months(chrono::Months::new(101 * 12))
            .unwrap_or(now);
        body["PackageEndTimeRangeBegin"] = json!(begin.format("%Y-%m-%d %H:%M:%S").to_string());
        body["PackageEndTimeRangeEnd"] = json!(now.format("%Y-%m-%d %H:%M:%S").to_string());
        body["OrderBy"] = json!("endTime");
        body["SortBy"] = json!("desc");
    } else {
        body["OnlyValidPeriod"] = json!(true);
    }
    body
}

/// 解析明细行：总量型包（CapacitySize>0）看 Capacity*，周期型包看 CycleCapacity*。
fn parse_credit_package(acc: &Value, expired: bool) -> CreditPackage {
    let capacity = num(&acc["CapacitySizePrecise"]);
    let (total, used_value, remain_value) = if capacity > 0.0 {
        (
            capacity,
            &acc["CapacityUsedPrecise"],
            &acc["CapacityRemainPrecise"],
        )
    } else {
        (
            num(&acc["CycleCapacitySizePrecise"]).max(0.0),
            &acc["CycleCapacityUsedPrecise"],
            &acc["CycleCapacityRemainPrecise"],
        )
    };
    let used = if expired {
        opt_num(&acc["ActualCycleCapacityUsed"])
    } else {
        None
    }
    .or_else(|| opt_num(used_value))
    .unwrap_or_else(|| total - opt_num(remain_value).unwrap_or(0.0))
    .max(0.0);
    let name = acc["AccountAttributes"]
        .as_array()
        .and_then(|attrs| {
            attrs
                .iter()
                .find(|a| a["Key"].as_str() == Some("grantReason"))
        })
        .and_then(|a| a["Value"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| acc["PackageName"].as_str().filter(|s| !s.is_empty()))
        .unwrap_or("")
        .to_string();
    let id = acc["ResourceId"]
        .as_str()
        .map(String::from)
        .or_else(|| acc["ResourceId"].as_u64().map(|n| n.to_string()))
        .or_else(|| acc["ResourceId"].as_i64().map(|n| n.to_string()))
        .unwrap_or_default();
    CreditPackage {
        id,
        name,
        total,
        used,
        remaining: (total - used).max(0.0),
        expire_at_ms: detail_expire_ms(acc),
    }
}

impl WorkBuddyProvider {
    /// 某官方分组下的资源包明细。kind: plan_base / plan_bonus / benefit / addon。
    /// 一个分组可能横跨付费/免费两条路由（如 plan_base），两边都查再合并。
    pub async fn credit_packages(
        &self,
        account: &Account,
        cred: &Value,
        kind: &str,
        expired: bool,
        page: u32,
    ) -> Result<CreditPackagePage> {
        let codes = group_codes(kind);
        if codes.is_empty() {
            return Err(anyhow!("未知积分分组：{kind}"));
        }
        let paid: Vec<&str> = codes
            .iter()
            .copied()
            .filter(|c| PAID_ROUTE_CODES.contains(c))
            .collect();
        let free: Vec<&str> = codes
            .iter()
            .copied()
            .filter(|c| FREE_ROUTE_CODES.contains(c))
            .collect();
        let body = detail_body(page, expired);
        let (paid_res, free_res) = tokio::join!(
            self.detail_group(PAID_PACKAGES_PATH, account, cred, body.clone(), &paid, expired),
            self.detail_group(FREE_PACKAGES_PATH, account, cred, body, &free, expired),
        );
        let (mut items, paid_total, paid_more) = paid_res?;
        let (free_items, free_total, free_more) = free_res?;
        items.extend(free_items);
        // 两条路由可能返回同一个 ResourceId，按 id 去重（保留先出现的付费路由行）
        let mut seen = std::collections::HashSet::new();
        items.retain(|item| item.id.is_empty() || seen.insert(item.id.clone()));
        Ok(CreditPackagePage {
            items,
            total: paid_total + free_total,
            has_more: paid_more || free_more,
        })
    }

    async fn detail_group(
        &self,
        path: &str,
        account: &Account,
        cred: &Value,
        mut body: Value,
        codes: &[&str],
        expired: bool,
    ) -> Result<(Vec<CreditPackage>, i64, bool)> {
        if codes.is_empty() {
            return Ok((Vec::new(), 0, false));
        }
        body["PackageCodes"] = json!(codes);
        let (code, resp) = self.post_json_auth(path, account, cred, body.clone()).await?;
        if !code.is_success() {
            return Err(anyhow!("积分明细接口返回 HTTP {}", code.as_u16()));
        }
        if !matches!(resp["code"].as_i64(), Some(0) | Some(200)) {
            let msg = resp["msg"]
                .as_str()
                .or_else(|| resp["message"].as_str())
                .unwrap_or("");
            return Err(anyhow!("积分明细接口返回错误：{msg}"));
        }
        let data = &resp["data"];
        let accounts = data["Accounts"].as_array().cloned().unwrap_or_default();
        let total = data["TotalCount"]
            .as_i64()
            .or_else(|| data["TotalCount"].as_str().and_then(|s| s.parse().ok()))
            .unwrap_or(0);
        let page = body["PageNumber"].as_u64().unwrap_or(1);
        let has_more = if total > 0 {
            page * 200 < total as u64
        } else {
            accounts.len() >= 200
        };
        let items = accounts
            .iter()
            .map(|acc| parse_credit_package(acc, expired))
            .collect();
        Ok((items, total, has_more))
    }

    /// 近 30 天消耗明细（最近 5 条，与官网「用量」页同口径）。
    pub async fn credit_usage(&self, account: &Account, cred: &Value) -> Result<CreditUsagePage> {
        let today = chrono::Local::now().date_naive();
        let start = today - chrono::Days::new(30);
        let (code, resp) = self
            .post_json_auth_with_headers(
                USAGE_PATH,
                account,
                cred,
                json!({
                    "startTime": format!("{} 00:00:00", start.format("%Y-%m-%d")),
                    "endTime": format!("{} 23:59:59", today.format("%Y-%m-%d")),
                    "pageNum": 1,
                    "pageSize": 5,
                }),
                &[("X-Client-Platform", "workbuddy")],
            )
            .await?;
        if !code.is_success() {
            return Err(anyhow!("消耗明细接口返回 HTTP {}", code.as_u16()));
        }
        if !matches!(resp["code"].as_i64(), Some(0) | Some(200)) {
            let msg = resp["msg"]
                .as_str()
                .or_else(|| resp["message"].as_str())
                .unwrap_or("");
            return Err(anyhow!("消耗明细接口返回错误：{msg}"));
        }
        let rows = resp["data"]["data"]
            .as_array()
            .ok_or_else(|| anyhow!("消耗明细响应里没找到记录列表（上游可能已变更）"))?;
        let total = resp["data"]["total"].as_i64().unwrap_or(0);
        let items = rows
            .iter()
            .take(5)
            .map(|r| CreditUsageRow {
                request_id: r["requestId"].as_str().unwrap_or("").to_string(),
                time: r["requestTime"].as_str().unwrap_or("").to_string(),
                input: r["input"].as_str().unwrap_or("").to_string(),
                input_trunc: r["inputTrunc"].as_str().unwrap_or("").to_string(),
                credit: num(&r["credit"]),
                model: r["model"].as_str().unwrap_or("").to_string(),
            })
            .collect();
        Ok(CreditUsagePage { items, total })
    }
}

/// 资源批次的到期时间：优先 PackageEndTime（套餐结束），退回 CycleEndTime。
///
/// 实测 `CycleEndTime` 在纯积分包上经常是 0，真正的套餐结束时间在
/// `PackageEndTime`（请求里也按这个字段做时间范围筛选）。数字兼容秒/毫秒。
fn package_expire_ms(acc: &Value) -> i64 {
    const KEYS: [&str; 7] = [
        "PackageEndTime",
        "CycleEndTime",
        "packageEndTime",
        "cycleEndTime",
        "ExpireTime",
        "ValidEndTime",
        "EndTime",
    ];
    for key in KEYS {
        let ms = parse_epoch_ms(&acc[key]);
        if ms > 0 {
            return ms;
        }
    }
    0
}

/// 批次下次刷新：CycleResetTime 优先，缺了按周期结束 +1s 推（套餐结束即刷新）。
fn package_refresh_ms(acc: &Value) -> i64 {
    let reset = parse_epoch_ms(&acc["CycleResetTime"]);
    if reset > 0 {
        return reset;
    }
    let end = package_expire_ms(acc);
    if end > 0 {
        end + 1000
    } else {
        0
    }
}

/// 明细行的到期时间：实际扣减截止 > 过期时间 > 周期结束。
/// 已用完的批次 ExpiredTime 早于 CycleEndTime，要展示真实失效时刻。
fn detail_expire_ms(acc: &Value) -> i64 {
    for key in ["DeductionEndTime", "ExpiredTime", "CycleEndTime"] {
        let ms = parse_epoch_ms(&acc[key]);
        if ms > 0 {
            return ms;
        }
    }
    0
}

/// 秒/毫秒/日期字符串统一转毫秒；无法解析为 0。
fn parse_epoch_ms(value: &Value) -> i64 {
    if let Some(n) = integer_value(value) {
        if n > 0 {
            return if n < 1_000_000_000_000 { n * 1000 } else { n };
        }
    }
    if let Some(s) = value.as_str() {
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
            return dt.timestamp_millis();
        }
        if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S") {
            return dt
                .and_local_timezone(chrono::Local)
                .single()
                .map(|d| d.timestamp_millis())
                .unwrap_or(0);
        }
    }
    0
}

fn integer_value(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_str()?.trim().parse().ok())
}

/// 从刷新响应里取到期时间（毫秒）：绝对字段兼容秒/毫秒/日期串，相对字段按秒数算。
fn response_expiry_ms(
    data: &Value,
    absolute: [&str; 2],
    relative: [&str; 2],
    now_ms: i64,
) -> Option<i64> {
    absolute
        .iter()
        .find_map(|key| data.get(*key).map(parse_epoch_ms))
        .filter(|ms| *ms > 0)
        .or_else(|| {
            relative
                .iter()
                .filter_map(|key| data.get(*key).and_then(integer_value))
                .find(|secs| *secs > 0)
                .map(|secs| now_ms.saturating_add(secs.saturating_mul(1000)))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 浏览器授权用已签发的凭据查询当前账号() {
        let token = json!({
            "code": 0,
            "data": {"accessToken": "test-access", "refreshToken": "test-refresh",
                "expiresIn": 3600, "domain": "www.workbuddy.cn"}
        });
        let cred = browser_token_credential(&token, 1_800_000_000_000).unwrap();
        let provider = WorkBuddyProvider::new();
        let start_req = provider.begin_authorization_request().build().unwrap();
        assert_eq!(
            start_req.url().as_str(),
            "https://www.workbuddy.cn/v2/plugin/auth/state?platform=workbuddy"
        );
        assert_eq!(start_req.headers()["x-domain"], "www.workbuddy.cn");
        assert_eq!(start_req.headers()["x-no-tenant-id"], "true");

        let poll_req = provider
            .poll_token_request(AUTH_BASE, "state-1")
            .build()
            .unwrap();
        assert_eq!(
            poll_req.url().as_str(),
            "https://www.workbuddy.cn/v2/plugin/auth/token?state=state-1"
        );
        assert_eq!(poll_req.headers()["x-no-tenant-id"], "true");

        let request = provider
            .account_profile_request(&cred, AUTH_BASE, None)
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(request.url().host_str(), Some("www.workbuddy.cn"));
        assert_eq!(request.url().path(), "/v2/plugin/account");
        assert_eq!(request.headers()["authorization"], "Bearer test-access");
        assert_eq!(request.headers()["x-domain"], "www.workbuddy.cn");
        assert_eq!(request.headers()["x-no-tenant-id"], "true");
        let legacy = provider
            .account_profile_request(&cred, BASE_DEFAULT, Some("session+state"))
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(legacy.url().path(), "/v2/plugin/login/account");
        assert_eq!(legacy.url().query_pairs().next().unwrap().1, "session+state");

        let body = json!({
            "code": 0,
            "data": {"uid": 12345, "nickname": "测试账号", "uin": "target-uin"}
        });
        let (uid, cred) = with_identity(cred, account_profile(&body)).unwrap();
        assert_eq!(uid, "12345");
        assert_eq!(cred["expires_at"], 1_800_003_600_000i64);
        let session = crate::core::wb_session::build_session(&cred, "测试账号", None).unwrap();
        assert_eq!(session["account"]["uid"], "12345");
        assert_eq!(session["account"]["uin"], "target-uin");
        assert_eq!(session["auth"]["refreshToken"], "test-refresh");
    }

    #[test]
    fn 浏览器授权旧凭据可从同一访问令牌恢复身份() {
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(br#"{"sub":"test-uid","exp":1800000000}"#);
        let cred = json!({
            "access_token": format!("header.{payload}.signature"), "uid": "", "expires_at": 0
        });
        let (uid, repaired) = with_identity(cred.clone(), None).unwrap();
        assert_eq!(uid, "test-uid");
        assert_eq!(repaired["uid"], "test-uid");
        assert_eq!(repaired["expires_at"], 1_800_000_000_000i64);
        assert_eq!(repaired["access_token"], cred["access_token"]);
    }

    #[test]
    fn 浏览器授权拒绝没有真实身份的凭据() {
        let body = json!({"code": 12151, "data": {"uid": "other-uid"}});
        assert!(account_profile(&body).is_none());
        assert!(account_profile(&json!({"code": 0, "data": {"uid": " "}})).is_none());
        for access_token in ["opaque-token", "header.invalid.signature"] {
            assert!(with_identity(json!({"access_token": access_token, "uid": ""}), None).is_none());
        }
    }

    #[test]
    fn 刷新请求走官方网关并带plugin来源头() {
        let provider = WorkBuddyProvider::new();
        let cred = json!({
            "access_token": "old-access",
            "refresh_token": "refresh-1",
            "domain": "www.codebuddy.cn"
        });
        let request = provider.refresh_request(&cred).unwrap().build().unwrap();
        assert_eq!(
            request.url().as_str(),
            "https://www.workbuddy.cn/v2/plugin/auth/token/refresh"
        );
        assert_eq!(request.method(), reqwest::Method::POST);
        assert_eq!(
            request.headers()[reqwest::header::AUTHORIZATION],
            "Bearer old-access"
        );
        assert_eq!(request.headers()["x-refresh-token"], "refresh-1");
        assert_eq!(request.headers()["x-auth-refresh-source"], "plugin");
        assert_eq!(request.headers()["x-domain"], "www.codebuddy.cn");

        let no_domain = json!({
            "access_token": "old-access",
            "refresh_token": "refresh-1",
            "domain": ""
        });
        let request = provider
            .refresh_request(&no_domain)
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(request.headers()["x-domain"], "www.workbuddy.cn");
        assert_eq!(
            request.url().as_str(),
            "https://www.workbuddy.cn/v2/plugin/auth/token/refresh"
        );
    }

    #[test]
    fn 刷新响应到期时间兼容秒毫秒与相对秒数() {
        let now = 1_800_000_000_000i64;
        let access_abs = ["expiresAt", "expires_at"];
        let access_rel = ["expiresIn", "expires_in"];
        assert_eq!(
            response_expiry_ms(
                &json!({"expiresAt": 1_800_003_600i64}),
                access_abs,
                access_rel,
                now
            ),
            Some(1_800_003_600_000)
        );
        assert_eq!(
            response_expiry_ms(
                &json!({"expires_at": 1_800_003_600_000i64}),
                access_abs,
                access_rel,
                now
            ),
            Some(1_800_003_600_000)
        );
        assert_eq!(
            response_expiry_ms(&json!({"expiresIn": 3600}), access_abs, access_rel, now),
            Some(now + 3_600_000)
        );
        let refresh_abs = ["refreshExpiresAt", "refresh_expires_at"];
        let refresh_rel = ["refreshExpiresIn", "refresh_expires_in"];
        assert_eq!(
            response_expiry_ms(
                &json!({"refreshExpiresIn": 604800}),
                refresh_abs,
                refresh_rel,
                now
            ),
            Some(now + 604_800_000)
        );
        assert_eq!(
            response_expiry_ms(&json!({}), refresh_abs, refresh_rel, now),
            None
        );
        assert_eq!(
            response_expiry_ms(
                &json!({"expiresAt": 0, "refreshExpiresAt": 0}),
                refresh_abs,
                refresh_rel,
                now
            ),
            None
        );
    }

    #[test]
    fn 续期到期时间兼容秒毫秒与JWT() {
        let now = 1_800_000_000_000i64;
        assert_eq!(
            cred_expiry_ms(&json!({"expires_at": 1_800_003_600i64})),
            1_800_003_600_000
        );
        assert_eq!(
            cred_expiry_ms(&json!({"expires_at": 1_800_003_600_000i64})),
            1_800_003_600_000
        );
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(br#"{"sub":"u1","exp":"1800000000"}"#);
        let cred = json!({"access_token": format!("h.{payload}.s"), "expires_at": 0});
        assert_eq!(cred_expiry_ms(&cred), 1_800_000_000_000);
        assert!(needs_refresh(&json!({"expires_at": now + 29 * 60_000}), now));
        assert!(!needs_refresh(
            &json!({"expires_at": now + 31 * 60_000}),
            now
        ));
        assert!(!needs_refresh(&json!({"expires_at": 0}), now));
    }

    #[test]
    fn 客户端凭据更新判定与采纳保留池内字段() {
        let now = 1_800_000_000_000i64;
        let day = 86_400_000i64;
        let current = json!({
            "uid": "u1",
            "enterprise_id": "ent-1",
            "access_token": "old-access",
            "refresh_token": "old-refresh",
            "expires_at": now + day,
            "domain": "www.codebuddy.cn"
        });
        let local = json!({
            "uid": "u1",
            "access_token": "new-access",
            "refresh_token": "new-refresh",
            "expires_at": now + 2 * day,
            "last_refresh_at": now,
            "domain": "www.workbuddy.cn",
            "account_profile": {"uid": "u1", "nickname": "测试"}
        });
        assert!(local_cred_newer(&local, &current));
        let merged = adopt_local(&current, &local);
        assert_eq!(merged["access_token"], "new-access");
        assert_eq!(merged["refresh_token"], "new-refresh");
        assert_eq!(merged["expires_at"], now + 2 * day);
        assert_eq!(merged["domain"], "www.workbuddy.cn");
        assert_eq!(merged["enterprise_id"], "ent-1", "不能吃掉池里的企业字段");

        // 没有 refresh_token 的本地凭据不能采纳
        let mut incomplete = local.clone();
        incomplete["refresh_token"] = json!("");
        assert!(!local_cred_newer(&incomplete, &current));

        // 双方都有 lastRefreshTime 时：更旧的时间不采纳（哪怕到期时间更长）
        let current_with_time = json!({
            "access_token": "old-access", "refresh_token": "old-refresh",
            "expires_at": now + day, "last_refresh_at": now
        });
        let older = json!({
            "uid": "u1", "access_token": "new-access", "refresh_token": "new-refresh",
            "expires_at": now + 3 * day, "last_refresh_at": now - 60_000
        });
        assert!(!local_cred_newer(&older, &current_with_time));

        // 同 uid 但企业不同不视为同一账号
        let account = Account {
            id: "U1".into(),
            provider: "workbuddy".into(),
            label: "测试".into(),
            created_at: 0,
            last_used: None,
            origin: String::new(),
        };
        let cred = json!({"uid": "u1", "enterprise_id": "ent-1"});
        assert!(same_buddy_owner(
            &account,
            &cred,
            &json!({"uid": "U1", "enterprise_id": "ent-1"})
        ));
        assert!(!same_buddy_owner(
            &account,
            &cred,
            &json!({"uid": "u1", "enterpriseId": "ent-2"})
        ));
        assert!(!same_buddy_owner(
            &account,
            &cred,
            &json!({"uid": "u2", "enterprise_id": "ent-1"})
        ));

        // 桌面端替换了更新会话（lastRefreshTime 更新），即使新有效期略短但未过期也应采纳
        let shorter_but_fresh = json!({
            "uid": "u1",
            "access_token": "replaced-access",
            "refresh_token": "replaced-refresh",
            "expires_at": now + 600_000,
            "last_refresh_at": now + 60_000
        });
        assert!(local_cred_newer_at(
            &shorter_but_fresh,
            &current_with_time,
            now
        ));
        let already_expired = json!({
            "uid": "u1",
            "access_token": "replaced-access",
            "refresh_token": "replaced-refresh",
            "expires_at": now - 10,
            "last_refresh_at": now + 60_000
        });
        assert!(!local_cred_newer_at(
            &already_expired,
            &current_with_time,
            now
        ));

        // 桌面端持较旧独立凭据时，不应压制池内更新的独立授权续期（Cockpit #4001）
        let stored_newer = json!({
            "access_token": "reauth-access",
            "refresh_token": "reauth-refresh",
            "last_refresh_at": now
        });
        let desktop_older = json!({
            "access_token": "old-desktop-access",
            "refresh_token": "old-desktop-refresh",
            "last_refresh_at": now - day
        });
        assert!(!desktop_owns_session(&stored_newer, &desktop_older, true));
        // 若共享同一 refresh_token 或无法判断先后顺序，仍交由运行中的桌面端续期
        let desktop_shared = json!({
            "access_token": "old-desktop-access",
            "refresh_token": "reauth-refresh",
            "last_refresh_at": now - day
        });
        assert!(desktop_owns_session(&stored_newer, &desktop_shared, true));
        let desktop_no_ts = json!({
            "access_token": "old-desktop-access",
            "refresh_token": "old-desktop-refresh"
        });
        assert!(desktop_owns_session(&stored_newer, &desktop_no_ts, true));
        assert!(!desktop_owns_session(&stored_newer, &desktop_shared, false));
    }

    #[test]
    fn 资源到期优先取PackageEndTime并兼容秒与字符串() {
        let acc = json!({"PackageEndTime": 1793401339i64, "CycleEndTime": 0});
        assert_eq!(package_expire_ms(&acc), 1793401339000);

        let acc = json!({"CycleEndTime": 1793401339000i64});
        assert_eq!(package_expire_ms(&acc), 1793401339000);

        let acc = json!({"PackageEndTime": "2026-11-17 23:59:59"});
        assert!(package_expire_ms(&acc) > 0);

        let acc = json!({});
        assert_eq!(package_expire_ms(&acc), 0);
    }

    #[test]
    fn 包代码分组映射与路由清单一致() {
        assert_eq!(code_kind("TCACA_code_008_cfWoLwvjU4"), "plan_base");
        assert_eq!(code_kind("TCACA_code_028_NtpWi0jzXs"), "plan_bonus");
        assert_eq!(code_kind("TCACA_code_007_nzdH5h4Nl0"), "benefit");
        assert_eq!(code_kind("TCACA_code_030_BjSt89qTvr"), "benefit");
        assert_eq!(code_kind("TCACA_code_009_0XmEQc2xOf"), "addon");
        assert_eq!(code_kind("TCACA_code_001_PqouKr6QWV"), "other");
        assert_eq!(code_kind("TCACA_code_006_DbXS0lrypC"), "other");
        assert_eq!(code_kind("unknown"), "other");
        assert!(group_codes("nope").is_empty());

        // 每个分组代码都必须落在且只落在一条明细路由里，否则弹窗会漏包
        for kind in ["plan_base", "plan_bonus", "benefit", "addon"] {
            for code in group_codes(kind) {
                let paid = PAID_ROUTE_CODES.contains(code);
                let free = FREE_ROUTE_CODES.contains(code);
                assert!(paid ^ free, "{kind} 的 {code} 路由归属异常");
            }
        }
    }

    /// 探针实测响应（晚晚账号）：TotalCredits 与旧接口逐项求和一致。
    fn summary_fixture() -> Value {
        json!({
            "code": 0,
            "data": {
                "CreditGroups": [
                    {"Kind": "plan_base", "Name": "套餐基础积分", "CycleTotalCapacity": "500", "CycleUsedCapacity": "0", "CycleRemainCapacity": "500", "TotalCount": 1},
                    {"Kind": "plan_bonus", "Name": "套餐赠送积分", "CycleTotalCapacity": "0", "CycleUsedCapacity": "0", "CycleRemainCapacity": "0", "TotalCount": 0},
                    {"Kind": "addon", "Name": "购买积分", "CycleTotalCapacity": "0", "CycleUsedCapacity": "0", "CycleRemainCapacity": "0", "TotalCount": 0},
                    {"Kind": "benefit", "Name": "平台奖励积分", "CycleTotalCapacity": "4443", "CycleUsedCapacity": "1137.49999907", "CycleRemainCapacity": "3305.50000093", "TotalCount": 47}
                ],
                "TotalCredits": "3805.50000093"
            }
        })
    }

    #[test]
    fn summary解析_总量分组与空组过滤() {
        let (granted, used, remaining, groups) =
            parse_summary(&summary_fixture()).expect("解析失败");
        assert!((granted - 4943.0).abs() < 1e-6);
        assert!((used - 1137.49999907).abs() < 1e-6);
        assert!((remaining - 3805.50000093).abs() < 1e-6);
        // 空组（plan_bonus/addon）不展示；顺序固定 plan_base 在前
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].kind, "plan_base");
        assert_eq!(groups[0].name, "套餐基础积分");
        assert_eq!(groups[0].count, 1);
        assert_eq!(groups[1].kind, "benefit");
        assert_eq!(groups[1].count, 47);
        assert!((groups[1].remaining - 3305.50000093).abs() < 1e-6);
    }

    #[test]
    fn summary异常时返回None走旧口径() {
        assert!(parse_summary(&json!({"code": 401, "data": {}})).is_none());
        assert!(parse_summary(&json!({"code": 0, "data": {"CreditGroups": []}})).is_none());
        assert!(parse_summary(&json!({"code": 0, "data": {"TotalCredits": "10"}})).is_none());
        // 空账号：四个组全 0、TotalCredits=0 是合法的
        let body = json!({"code": 0, "data": {"CreditGroups": [
            {"Kind": "plan_base", "Name": "套餐基础积分", "CycleTotalCapacity": "0", "CycleUsedCapacity": "0", "CycleRemainCapacity": "0", "TotalCount": 0}
        ], "TotalCredits": "0"}});
        let (g, u, r, groups) = parse_summary(&body).expect("空账号也应解析成功");
        assert_eq!((g, u, r), (0.0, 0.0, 0.0));
        assert!(groups.is_empty());
    }

    #[test]
    fn 批次刷新时间_重置优先_周期结束加一秒兜底() {
        let acc =
            json!({"CycleResetTime": 1795654809000i64, "CycleEndTime": "2026-11-26 09:00:09"});
        assert_eq!(package_refresh_ms(&acc), 1795654809000);

        // 探针实测：CycleResetTime=null，CycleEndTime 与 DeductionEndTime 同一时刻
        // 注意：CycleEndTime 字符串按「本地时区」解析（生产语义），期望值不能用固定
        // 毫秒数硬编码，否则在 UTC 时区的 CI 上必挂（差 8 小时）。
        let end_ms = chrono::NaiveDateTime::parse_from_str("2026-11-26 09:00:09", "%Y-%m-%d %H:%M:%S")
            .unwrap()
            .and_local_timezone(chrono::Local)
            .single()
            .map(|d| d.timestamp_millis())
            .unwrap_or(0);
        let acc = json!({"CycleResetTime": null, "CycleEndTime": "2026-11-26 09:00:09", "DeductionEndTime": 1795654809000i64});
        assert_eq!(package_refresh_ms(&acc), end_ms + 1000);

        assert_eq!(package_refresh_ms(&json!({})), 0);
    }

    fn item(kind: &str, remaining: f64, expire_at_ms: i64, refresh_at_ms: i64) -> CreditItem {
        CreditItem {
            credit_type: kind.to_string(),
            granted: 100.0,
            consumed: 100.0 - remaining,
            remaining,
            granted_at_ms: 0,
            expire_at_ms,
            package_name: String::new(),
            refresh_at_ms,
        }
    }

    #[test]
    fn 分组时间_奖励看最近到期_套餐看下次刷新() {
        let now = 1_000_000_000_000i64;
        let items = vec![
            item("benefit", 50.0, now + 2 * 86_400_000, 0),
            item("benefit", 30.0, now + 86_400_000, 0),
            item("benefit", 0.0, now + 3_600_000, 0), // 已用完的不参与到期
            item("benefit", 10.0, now - 86_400_000, 0), // 已过期的不参与
            item("plan_base", 0.0, 0, now + 5 * 86_400_000), // 用完的套餐仍会刷新
            item("plan_base", 100.0, 0, now + 3 * 86_400_000),
            item("plan_base", 100.0, 0, now - 86_400_000), // 过去的刷新不展示
        ];
        let (time, uses_expiry) = group_time(&items, "benefit", now);
        assert!(uses_expiry);
        assert_eq!(time, now + 86_400_000);
        let (time, uses_expiry) = group_time(&items, "plan_base", now);
        assert!(!uses_expiry);
        assert_eq!(time, now + 3 * 86_400_000);
        assert_eq!(group_time(&items, "addon", now), (0, true));
    }

    #[test]
    fn 明细请求体_有效与过期两种口径() {
        let valid = detail_body(1, false);
        assert_eq!(valid["Status"], json!([0, 3]));
        assert_eq!(valid["OnlyValidPeriod"], json!(true));
        assert_eq!(valid["PageSize"], json!(200));
        assert!(valid.get("OrderBy").is_none());
        assert!(valid.get("PackageEndTimeRangeBegin").is_none());

        let expired = detail_body(2, true);
        assert_eq!(expired["PageNumber"], json!(2));
        assert_eq!(expired["Status"], json!([2, 3]));
        assert_eq!(expired["OrderBy"], json!("endTime"));
        assert_eq!(expired["SortBy"], json!("desc"));
        assert!(expired.get("OnlyValidPeriod").is_none());
        let begin = expired["PackageEndTimeRangeBegin"].as_str().unwrap();
        let end = expired["PackageEndTimeRangeEnd"].as_str().unwrap();
        assert!(begin < end);
        let begin_year: i32 = begin[..4].parse().unwrap();
        let end_year: i32 = end[..4].parse().unwrap();
        assert_eq!(end_year - begin_year, 101, "101 年历史窗口");
    }

    #[test]
    fn 明细行解析_周期型总量型与过期口径() {
        // 周期型（探针里的每日签到包）：CapacitySize=100 但 CapacityType=1，
        // 上游口径是 CapacitySizePrecise>0 就用 Capacity*
        let acc = json!({
            "ResourceId": "codebuddy-abc",
            "PackageName": "CodeBuddy个人版国内运营裂变包",
            "AccountAttributes": [{"Key": "grantReason", "Value": "Buddy 加油站签到"}],
            "CapacitySizePrecise": "100", "CapacityUsedPrecise": "100", "CapacityRemainPrecise": "0",
            "CycleCapacitySizePrecise": "100", "CycleCapacityUsedPrecise": "100", "CycleCapacityRemainPrecise": "0",
            "CycleEndTime": "2026-11-10 22:39:10", "ExpiredTime": "2026-10-28 14:16:13",
            "DeductionEndTime": 1794321550000i64
        });
        let row = parse_credit_package(&acc, false);
        assert_eq!(row.id, "codebuddy-abc");
        assert_eq!(row.name, "Buddy 加油站签到");
        assert_eq!(row.total, 100.0);
        assert_eq!(row.used, 100.0);
        assert_eq!(row.remaining, 0.0);
        // 明细到期取实际扣减截止（不是周期结束）
        assert_eq!(row.expire_at_ms, 1794321550000);

        // 过期行优先 ActualCycleCapacityUsed
        let mut expired_acc = acc.clone();
        expired_acc["ActualCycleCapacityUsed"] = json!("62.5");
        let row = parse_credit_package(&expired_acc, true);
        assert_eq!(row.used, 62.5);
        assert_eq!(row.remaining, 37.5);

        // 没有 grantReason 退回包名；没有已用字段按 总量-剩余 推
        let acc = json!({
            "PackageName": "体验包",
            "CycleCapacitySizePrecise": "500", "CycleCapacityRemainPrecise": "120.5"
        });
        let row = parse_credit_package(&acc, false);
        assert_eq!(row.name, "体验包");
        assert_eq!(row.total, 500.0);
        assert_eq!(row.used, 379.5);
        assert_eq!(row.remaining, 120.5);
        assert_eq!(row.id, "");
    }

    #[test]
    fn 明细到期_扣减截止优先_过期时间兜底() {
        let acc = json!({"DeductionEndTime": 1794321550000i64, "ExpiredTime": "2026-10-28 14:16:13", "CycleEndTime": "2026-11-10 22:39:10"});
        assert_eq!(detail_expire_ms(&acc), 1794321550000);
        let acc =
            json!({"ExpiredTime": "2026-10-28 14:16:13", "CycleEndTime": "2026-11-10 22:39:10"});
        let expected =
            chrono::NaiveDateTime::parse_from_str("2026-10-28 14:16:13", "%Y-%m-%d %H:%M:%S")
                .unwrap()
                .and_local_timezone(chrono::Local)
                .single()
                .unwrap()
                .timestamp_millis();
        assert_eq!(detail_expire_ms(&acc), expected);
        assert_eq!(detail_expire_ms(&json!({})), 0);
    }

    #[test]
    fn 金额格式化_去尾零() {
        assert_eq!(fmt_amount(4943.0), "4943");
        assert_eq!(fmt_amount(3805.50000093), "3805.5");
        assert_eq!(fmt_amount(0.86), "0.86");
        assert_eq!(fmt_amount(0.0), "0");
    }

    /// 诊断用：列出 Cockpit 账号库里的 uid（只读）。
    /// 手动验证：`cargo test -- --ignored Cockpit账号库里的uid --nocapture`
    #[test]
    #[ignore = "依赖本机 Cockpit Tools 账号库，手动跑"]
    fn Cockpit账号库里的uid() {
        for a in read_cockpit_accounts() {
            eprintln!(
                "uid={} nickname={} domain={}",
                a["uid"].as_str().unwrap_or(""),
                a["nickname"].as_str().unwrap_or(""),
                a["domain"].as_str().unwrap_or("")
            );
        }
    }

    /// 迁移探针（只读）：对比旧 get-user-resource 与新 summary/明细/消耗端点。
    /// 手动跑：`cargo test --lib -- --ignored 积分端点口径探针 --nocapture`
    #[tokio::test]
    #[ignore = "依赖本机账号池与真实网络，手动跑"]
    async fn 积分端点口径探针() {
        let store = crate::core::store::AccountStore::load().expect("账号池加载失败");
        let accounts = store.list_of("workbuddy");
        assert!(!accounts.is_empty(), "账号池里没有 workbuddy 账号");
        let p = WorkBuddyProvider::new();
        let now = chrono::Local::now();
        for a in &accounts {
            let cred = store.credential("workbuddy", &a.id).expect("凭据解密失败");
            eprintln!("== {} ({})", a.label, a.id);

            let (code, old) = p
                .post_json(RESOURCE_PATH, &cred, json!({
                    "PageNumber": 1, "PageSize": 100, "ProductCode": "p_tcaca", "Status": [0, 3],
                    "PackageEndTimeRangeBegin": now.format("%Y-%m-%d %H:%M:%S").to_string(),
                    "PackageEndTimeRangeEnd": (now + chrono::Duration::days(365 * 101)).format("%Y-%m-%d %H:%M:%S").to_string(),
                }))
                .await
                .expect("旧资源接口请求失败");
            eprintln!("[old] http={code}");
            let candidates: Vec<Value> = [
                "data/resources",
                "data/data/Response/Data/Accounts",
                "data/Response/Data/Accounts",
                "data",
            ]
            .iter()
            .filter_map(|path| {
                let mut cur = &old;
                for seg in path.split('/') {
                    cur = cur.get(seg)?;
                }
                cur.as_array().cloned()
            })
            .next()
            .unwrap_or_default();
            let num = |v: &Value| -> f64 {
                v.as_f64()
                    .or_else(|| v.as_i64().map(|i| i as f64))
                    .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                    .unwrap_or(0.0)
            };
            let old_remain: f64 = candidates
                .iter()
                .map(|x| num(&x["CycleCapacityRemainPrecise"]).max(num(&x["CycleCapacityRemain"])))
                .sum();
            eprintln!("[old] items={} remain_sum={old_remain}", candidates.len());
            for acc in &candidates {
                eprintln!(
                    "[pkg] code={} name={:?} status={} capType={} total={} remain={} pkgEnd={} cycleEnd={} reset={} deductEnd={} expired={}",
                    acc["PackageCode"].as_str().unwrap_or(""),
                    acc["PackageName"].as_str(),
                    acc["Status"], acc["CapacityType"],
                    num(&acc["CycleCapacitySizePrecise"]).max(num(&acc["CycleCapacitySize"])),
                    num(&acc["CycleCapacityRemainPrecise"]).max(num(&acc["CycleCapacityRemain"])),
                    acc["PackageEndTime"], acc["CycleEndTime"], acc["CycleResetTime"],
                    acc["DeductionEndTime"], acc["ExpiredTime"],
                );
            }

            let (code, summary) = p
                .post_json("/billing/meter/get-user-resource-summary", &cred, json!({}))
                .await
                .expect("summary 请求失败");
            eprintln!(
                "[summary] http={code} body={}",
                serde_json::to_string(&summary).unwrap_or_default()
            );

            let valid_body = json!({
                "PageNumber": 1, "PageSize": 200, "IsDisplayTotalInfo": true,
                "Status": [0, 3], "OnlyValidPeriod": true,
            });
            for (route, codes) in [
                (
                    "get-user-resource-paid-packages",
                    json!([
                        "TCACA_code_002_AkiJS3ZHF5",
                        "TCACA_code_005_maRGyrHhw1",
                        "TCACA_code_003_FAnt7lcmRT",
                        "TCACA_code_023_4xbGhMrE6q",
                        "TCACA_code_026_BaESVICNoi",
                        "TCACA_code_027_0FCGVA6vSa",
                        "TCACA_code_043_6oIkxT7Z0S",
                        "TCACA_code_009_0XmEQc2xOf",
                        "TCACA_code_038_OhvqZtiPKr",
                        "TCACA_code_036_lupO5WgNdG"
                    ]),
                ),
                (
                    "get-user-resource-free-packages",
                    json!([
                        "TCACA_code_001_PqouKr6QWV",
                        "TCACA_code_008_cfWoLwvjU4",
                        "TCACA_code_035_ArVxJcGDsm",
                        "TCACA_code_006_DbXS0lrypC",
                        "TCACA_code_039_KRcQj7wUat",
                        "TCACA_code_040_mi9rCYg46x",
                        "TCACA_code_007_nzdH5h4Nl0",
                        "TCACA_code_028_NtpWi0jzXs",
                        "TCACA_code_037_WxOD3MpI2o",
                        "TCACA_code_029_6wCGEWquYy",
                        "TCACA_code_030_BjSt89qTvr"
                    ]),
                ),
            ] {
                let mut body = valid_body.clone();
                body["PackageCodes"] = codes;
                let (code, detail) = p
                    .post_json(&format!("/billing/meter/{route}"), &cred, body)
                    .await
                    .expect("明细请求失败");
                let n = detail["data"]["Accounts"]
                    .as_array()
                    .map(|v| v.len())
                    .unwrap_or(0);
                eprintln!(
                    "[detail] {route} http={code} accounts={n} total={}",
                    detail["data"]["TotalCount"]
                );
                if route.ends_with("free-packages") {
                    if let Some(items) = detail["data"]["Accounts"].as_array() {
                        for acc in items.iter().take(3) {
                            eprintln!(
                                "[detail-pkg] {}",
                                serde_json::to_string(acc).unwrap_or_default()
                            );
                        }
                    }
                }
            }

            let start = (now - chrono::Duration::days(30))
                .format("%Y-%m-%d 00:00:00")
                .to_string();
            let end = now.format("%Y-%m-%d 23:59:59").to_string();
            let resp = p
                .http
                .post(format!(
                    "{}/billing/meter/get-user-request-usage",
                    base_of(&cred)
                ))
                .headers(WorkBuddyProvider::auth_headers(&cred))
                .header("content-type", "application/json")
                .header("X-Client-Platform", "workbuddy")
                .json(&json!({"startTime": start, "endTime": end, "pageNum": 1, "pageSize": 5}))
                .send()
                .await
                .expect("消耗接口请求失败");
            let code = resp.status();
            let usage: Value = resp.json().await.unwrap_or(Value::Null);
            eprintln!(
                "[usage] http={code} body={}",
                serde_json::to_string(&usage).unwrap_or_default()
            );
        }
    }

    #[tokio::test]
    #[ignore]
    async fn live_probe_workbuddy_travel() {
        let store = crate::core::store::AccountStore::load().expect("读取账号池失败");
        let accounts = store.list_of("workbuddy");
        assert!(!accounts.is_empty(), "本地账号池没有 WorkBuddy 账号");
        let p = WorkBuddyProvider::new();
        for acc in accounts {
            let cred = store.credential("workbuddy", &acc.id).expect("读凭据失败");
            let cn = is_cn_account(&cred);
            eprintln!(
                "[travel-probe] account={} label={} domain={:?} cn={}",
                acc.id, acc.label, cred["domain"], cn
            );
            if !cn {
                continue;
            }
            let cred = ensure_fresh(&acc, &cred).await;
            let (c_code, cfg) = p.travel_config(&acc, &cred).await.expect("config 请求失败");
            eprintln!(
                "[travel-config] http={c_code} body={}",
                serde_json::to_string(&cfg).unwrap_or_default()
            );
            let (s_code, st) = p.travel_status(&acc, &cred).await.expect("status 请求失败");
            eprintln!(
                "[travel-status] http={s_code} body={}",
                serde_json::to_string(&st).unwrap_or_default()
            );
        }
    }
}
