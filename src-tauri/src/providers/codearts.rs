//! 华为码道（CodeArts）适配器。
//!
//! 产品标识：`codearts`，客户端 `CodeArts.exe`，数据目录 `%APPDATA%\codearts`。
//!
//! 登录态（实测）：
//!   * `%APPDATA%\codearts\secretStorage\<sha256(key)>.enc`
//!     = base64(`v10` || AES-256-GCM nonce/ciphertext/tag)，密钥由
//!     `Local State` 的 `os_crypt.encrypted_key`（DPAPI 保护）提供；
//!   * 解密后是 `{ loginContext, session }`，session 里带
//!     `userId / userName / accessKey / secretKey / securityToken / refreshToken / expiresAt`。
//!
//! 福利接口（策略中心 `snap-access.cn-north-4.myhuaweicloud.com`）：
//!   * `GET  /v1/ops/delivery?channel=DESKTOP` —— 活动列表（每日签到是 `type=USER_LOGIN`）
//!   * `POST /v1/ops/claim`   `{campaignId, idempotentKey, channel:"DESKTOP"}`
//!   * `POST /v1/ops/confirm` `{userBenefitId}`
//!
//! 鉴权：华为 `SDK-HMAC-SHA256`（AK/SK 签名 + `X-Security-Token`），
//! 与客户端 `BenefitService` 完全一致，没有验证码，所以可以自动领取。
//!
//! 续期（不需要一直开着客户端）：STS 临时凭证 2 小时过期，客户端运行时每小时
//! 自己续期一次并回写 `secretStorage`；客户端没在跑时由我们按同一套 OAuth2
//! （`refresh_token` grant + PKCE `code_verifier` + DPoP ES256 证明）续期，
//! 拿到新凭据后**回写同一个 `secretStorage` 文件**，客户端下次启动读到的就是新
//! token，不会把登录态撞掉。护栏与 Trae / MiniMax 一致：客户端在跑或状态不明时
//! 绝不自行刷新。

use anyhow::{anyhow, bail, Result};
use async_trait::async_trait;
use base64::engine::general_purpose::{STANDARD as BASE64, URL_SAFE_NO_PAD};
use base64::Engine;
use chrono::{SecondsFormat, Utc};
use hmac::{Hmac, Mac};
use p256::ecdsa::{signature::Signer, Signature, SigningKey};
use p256::elliptic_curve::sec1::ToEncodedPoint;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use crate::core::launcher::{client_process_state, ClientProcessState};
use crate::core::os_crypt;
use crate::core::provider::{
    Account, CheckinStatus, ClaimMode, ClaimOutcome, ClaimState, CreditItem, Provider, Quota,
};
use crate::providers::qoder::AuthSession;

const POLICY_BASE: &str = "https://snap-access.cn-north-4.myhuaweicloud.com";
const BENEFIT_BASE: &str = "https://opengw.developer.huaweicloud.com";
/// 续期用的 STS 域名与 OAuth 客户端标识（来自客户端 `resources/product.json`）。
const STS_HOST: &str = "https://sts.cn-north-4.myhuaweicloud.com";
const CLIENT_ID: &str = "codearts";
/// 浏览器授权必须和桌面客户端用同一个 OAuth 身份（`resources/product.json` 的
/// `auth.clientId`）。客户端刷新 token 时硬编码这个 client_id，两边不一致会让
/// 写回客户端的凭据 2 小时后续期失败。
const BROWSER_CLIENT_ID: &str = "codearts";
/// 登录页要求的插件标识（与桌面客户端 `product.json` 一致）。
const PLUGIN_NAME: &str = "snap_AIIDE";
/// 客户端未安装 / 读不到 product.json 时的兜底版本。
const DEFAULT_PLUGIN_VERSION: &str = "5.1.0";
const PORTAL_BASE: &str = "https://codearts.huaweicloud.com/portal";
const REDIRECT_PATH: &str = "/oauth/callback";
/// 距过期不足 5 分钟就续期。
const REFRESH_AHEAD_MS: i64 = 5 * 60_000;
/// 浏览器授权凭据提前 30 分钟续期：token 只有 2 小时，5 分钟窗口太容易错过。
pub const BROWSER_REFRESH_AHEAD_MS: i64 = 30 * 60_000;
/// 每日签到的活动类型（客户端 `USER_LOGIN`）。
const DAILY_CAMPAIGN_TYPE: &str = "USER_LOGIN";
/// 已领取/已到账/已用尽都算「今天领过了」。
const CLAIMED_STATES: [&str; 3] = ["CLAIMED", "CONFIRMED", "CONSUMED"];

type HmacSha256 = Hmac<Sha256>;

/// 续期单飞锁：同一时刻只允许一个续期在跑（refresh_token 会轮换，
/// 并发刷新会把彼此的新 token 撞废）。
static REFRESH_LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();

fn refresh_lock() -> &'static tokio::sync::Mutex<()> {
    REFRESH_LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

// ---------------------------------------------------------------------------
// 本机登录态
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Session {
    user_id: String,
    user_name: String,
    domain_id: String,
    access_key: String,
    secret_key: String,
    security_token: String,
    expires_at: i64,
    /// 续期三件套：refresh_token + PKCE code_verifier + DPoP 密钥对（JWK）
    refresh_token: String,
    code_verifier: String,
    dpop_private_jwk: Value,
    dpop_public_jwk: Value,
    /// 续期时必须原样复用的 OAuth client_id：客户端登录态是 `codearts`，
    /// 网页授权是 `codearts-agent`，两者不能混。
    client_id: String,
}

/// 磁盘上那份加密会话：续期成功后要按原样写回。
struct StoredSession {
    path: PathBuf,
    key: os_crypt::Key,
    /// 解密后的完整 JSON（`{ session, loginContext }`），只改 `session` 里的字段
    raw: Value,
    session: Session,
}

/// 一次网页授权的上下文：私钥只放内存，不随 `pending_auth` 落盘。
#[derive(Clone)]
struct BrowserOAuthContext {
    verifier: String,
    dpop_private_jwk: Value,
    dpop_public_jwk: Value,
    port: u16,
    created_at: i64,
}

/// 客户端数据目录：Windows `%APPDATA%\codearts`，macOS `~/Library/Application Support/codearts`。
fn codearts_root() -> Option<PathBuf> {
    crate::core::platform::appdata::roaming().map(|dir| dir.join("codearts"))
}

/// 读桌面客户端自己的 OAuth 配置（`resources/product.json`）。
///
/// 浏览器授权、code 换取 token、续期都必须用客户端同一个 `client_id`，
/// 否则 refresh_token 与客户端后续的刷新请求对不上。
fn desktop_auth_config() -> (String, String) {
    let fallback = (
        BROWSER_CLIENT_ID.to_string(),
        DEFAULT_PLUGIN_VERSION.to_string(),
    );
    let Ok((exe, _)) = crate::core::launcher::resolve_client_exe("codearts", None) else {
        return fallback;
    };
    let Some(dir) = exe.parent() else {
        return fallback;
    };
    let Ok(text) = std::fs::read_to_string(dir.join("resources").join("product.json")) else {
        return fallback;
    };
    let Ok(json) = serde_json::from_str::<Value>(&text) else {
        return fallback;
    };
    let client_id = json["auth"]["clientId"]
        .as_str()
        .filter(|value| !value.is_empty())
        .unwrap_or(BROWSER_CLIENT_ID)
        .to_string();
    let version = json["auth"]["pluginVersion"]
        .as_str()
        .filter(|value| !value.is_empty())
        .unwrap_or(DEFAULT_PLUGIN_VERSION)
        .to_string();
    (client_id, version)
}

/// JWK 可能是内嵌对象，也可能是 JSON 字符串（客户端存的是字符串）。
fn jwk_value(value: &Value) -> Value {
    match value.as_str() {
        Some(text) => serde_json::from_str(text).unwrap_or(Value::Null),
        None => value.clone(),
    }
}

/// 从 `secretStorage` 里解出会话（客户端可能有多份，取第一份能解的）。
fn read_stored_session() -> Result<StoredSession> {
    let root = codearts_root().ok_or_else(|| anyhow!("找不到用户应用数据目录，无法定位码道登录态"))?;
    let key = os_crypt::read_key(&root.join("Local State"))
        .map_err(|e| anyhow!("读取码道本机密钥失败：{e}"))?;
    let dir = root.join("secretStorage");
    let entries = std::fs::read_dir(&dir)
        .map_err(|_| anyhow!("未找到码道登录态，请先登录 CodeArts 客户端"))?;
    for entry in entries.flatten() {
        let Ok(text) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        let Ok(bytes) = BASE64.decode(text.trim()) else {
            continue;
        };
        let Ok(plain) = os_crypt::decrypt(&key, &bytes) else {
            continue;
        };
        let Ok(raw) = serde_json::from_slice::<Value>(&plain) else {
            continue;
        };
        let Some(session) = session_from_json(&raw) else {
            continue;
        };
        return Ok(StoredSession {
            path: entry.path(),
            key,
            raw,
            session,
        });
    }
    Err(anyhow!("未找到码道登录态，请先登录 CodeArts 客户端"))
}

/// 从解密后的 JSON 里取会话（`session` 段 + `loginContext` 里的续期材料）。
fn session_from_json(raw: &Value) -> Option<Session> {
    let s = &raw["session"];
    let (user_id, ak, sk, token) = (
        s["userId"].as_str()?,
        s["accessKey"].as_str()?,
        s["secretKey"].as_str()?,
        s["securityToken"].as_str()?,
    );
    let login = &raw["loginContext"];
    Some(Session {
        user_id: user_id.to_string(),
        user_name: s["userName"].as_str().unwrap_or("码道账号").to_string(),
        domain_id: s["domainId"].as_str().unwrap_or("").to_string(),
        access_key: ak.to_string(),
        secret_key: sk.to_string(),
        security_token: token.to_string(),
        expires_at: s["expiresAt"].as_i64().unwrap_or(0),
        refresh_token: s["refreshToken"].as_str().unwrap_or("").to_string(),
        code_verifier: login["pkcePair"]["codeVerifier"]
            .as_str()
            .unwrap_or("")
            .to_string(),
        dpop_private_jwk: jwk_value(&login["dpopKeyPair"]["privateKey"]),
        dpop_public_jwk: jwk_value(&login["dpopKeyPair"]["publicKey"]),
        client_id: login["clientId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(CLIENT_ID)
            .to_string(),
    })
}

fn read_session() -> Result<Session> {
    Ok(read_stored_session()?.session)
}

/// 本机当前登录的账号（只读，供「客户端当前登录」展示）。
pub fn local_login() -> Result<Option<(String, String)>> {
    let session = read_session()?;
    Ok(Some((session.user_id, session.user_name)))
}

/// 切号前取客户端当前登录态：文件路径、OSCrypt 密钥、原始 JSON（作结构模板）。
pub(crate) fn client_session_snapshot() -> Result<(PathBuf, os_crypt::Key, Value)> {
    let stored = read_stored_session()?;
    Ok((stored.path, stored.key, stored.raw))
}

/// 把客户端当前登录态读成完整凭据（供「切号前捕获」同步回账号池）。
///
/// 客户端和账号池在切号后会共用同一个 refresh_token；客户端先刷新会轮换它，
/// 池里的旧 token 就失效。所以切走前必须把客户端最新提交的整份会话捕获回池，
/// 而不是像旧逻辑那样只留 user_id/user_name。
pub(crate) fn client_login_credential() -> Result<Option<(Account, Value)>> {
    let stored = match read_stored_session() {
        Ok(stored) => stored,
        Err(_) => return Ok(None),
    };
    let s = &stored.session;
    if s.user_id.is_empty() {
        return Ok(None);
    }
    let label = if s.user_name.is_empty() {
        format!("码道账号 {}", &s.user_id[..s.user_id.len().min(8)])
    } else {
        s.user_name.clone()
    };
    let account = Account {
        id: s.user_id.clone(),
        provider: "codearts".to_string(),
        label,
        created_at: Utc::now().timestamp(),
        last_used: None,
        origin: "本机码道登录态".to_string(),
    };
    let cred = json!({
        "source": "client",
        "user_id": s.user_id,
        "user_name": s.user_name,
        "domain_id": s.domain_id,
        "access_key": s.access_key,
        "secret_key": s.secret_key,
        "security_token": s.security_token,
        "expires_at_ms": s.expires_at,
        "refresh_token": s.refresh_token,
        "client_id": s.client_id,
        "code_verifier": s.code_verifier,
        "dpop_private_jwk": s.dpop_private_jwk,
        "dpop_public_jwk": s.dpop_public_jwk,
        "updated_at_ms": Utc::now().timestamp_millis(),
    });
    Ok(Some((account, cred)))
}

/// 网页授权凭据是否足够写进桌面客户端。
///
/// 旧版凭据是 `codearts-agent` 授权的，客户端刷新时用 `codearts`，写进去会续期失败，
/// 所以要求重新授权。`code_verifier` 也必须保留：客户端的刷新请求会带上它。
pub(crate) fn validate_switch_credential(cred: &Value) -> Result<()> {
    let (client_id, _) = desktop_auth_config();
    let cred_client_id = cred["client_id"].as_str().unwrap_or("");
    if cred_client_id != client_id {
        bail!(
            "该账号是用旧版授权方式添加的（client_id={cred_client_id}），请重新点「添加账号」授权后再切换"
        );
    }
    for field in [
        "user_id",
        "access_key",
        "secret_key",
        "security_token",
        "refresh_token",
        "code_verifier",
    ] {
        if cred[field].as_str().map(str::is_empty).unwrap_or(true) {
            bail!("码道凭据缺少 {field}，请重新通过浏览器授权该账号");
        }
    }
    if cred["dpop_private_jwk"].is_null() || cred["dpop_public_jwk"].is_null() {
        bail!("码道凭据缺少 DPoP 密钥，请重新通过浏览器授权该账号");
    }
    if cred["expires_at_ms"].as_i64().unwrap_or(0) <= 0 {
        bail!("码道凭据缺少过期时间，请重新通过浏览器授权该账号");
    }
    Ok(())
}

/// 把网页授权凭据组装成客户端 `secretStorage` 里的 `{ session, loginContext }`。
pub(crate) fn switch_login_payload(cred: &Value, template: &Value) -> Result<Value> {
    validate_switch_credential(cred)?;
    let verifier = cred["code_verifier"].as_str().unwrap_or("");
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let station_type = template["session"]["stationType"]
        .as_str()
        .filter(|value| !value.is_empty())
        .unwrap_or("HC");
    let (client_id, _) = desktop_auth_config();
    let expires_at = cred["expires_at_ms"].as_i64().unwrap_or(0);
    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let private_key = serde_json::to_string(&cred["dpop_private_jwk"])?;
    let public_key = serde_json::to_string(&cred["dpop_public_jwk"])?;
    let user_name = cred["user_name"].as_str().unwrap_or("");
    Ok(json!({
        "session": {
            "id": uuid::Uuid::new_v4().to_string(),
            "userId": cred["user_id"],
            "userName": user_name,
            "domainId": cred["domain_id"],
            "accessKey": cred["access_key"],
            "secretKey": cred["secret_key"],
            "securityToken": cred["security_token"],
            "refreshToken": cred["refresh_token"],
            "expiresAt": expires_at,
            "clientId": client_id,
            "stationType": station_type,
            "createdAt": now,
            "updatedAt": now,
        },
        "loginContext": {
            "pkcePair": {
                "codeVerifier": verifier,
                "codeChallenge": challenge,
            },
            "dpopKeyPair": {
                "privateKey": private_key,
                "publicKey": public_key,
            }
        }
    }))
}

/// 把目标登录态按客户端原格式加密写回 `secretStorage`。
pub(crate) fn write_client_login(
    path: &std::path::Path,
    key: &os_crypt::Key,
    raw: &Value,
) -> Result<()> {
    let plain = serde_json::to_vec(raw)?;
    let blob = os_crypt::encrypt(key, &plain)?;
    crate::core::paths::atomic_write(path, BASE64.encode(blob).as_bytes())
}

/// 账号池里的网页授权凭据 → 会话。返回 `None` = 这是「本机导入」的薄凭据，
/// 需要回退去读客户端 `secretStorage`。
fn session_from_cred(cred: &Value) -> Option<Session> {
    let access_key = cred["access_key"].as_str().filter(|s| !s.is_empty())?;
    let secret_key = cred["secret_key"].as_str().filter(|s| !s.is_empty())?;
    let security_token = cred["security_token"]
        .as_str()
        .filter(|s| !s.is_empty())?;
    Some(Session {
        user_id: cred["user_id"].as_str().unwrap_or("").to_string(),
        user_name: cred["user_name"].as_str().unwrap_or("").to_string(),
        domain_id: cred["domain_id"].as_str().unwrap_or("").to_string(),
        access_key: access_key.to_string(),
        secret_key: secret_key.to_string(),
        security_token: security_token.to_string(),
        expires_at: cred["expires_at_ms"].as_i64().unwrap_or(0),
        refresh_token: cred["refresh_token"].as_str().unwrap_or("").to_string(),
        code_verifier: String::new(),
        dpop_private_jwk: cred["dpop_private_jwk"].clone(),
        dpop_public_jwk: cred["dpop_public_jwk"].clone(),
        client_id: cred["client_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(BROWSER_CLIENT_ID)
            .to_string(),
    })
}

/// 取会话：账号池里有网页授权凭据就用它，没有才回退客户端登录态。
///
/// **客户端当前登录的账号例外**：切号后客户端和池共用同一个 refresh_token，
/// 两边谁先刷新都会轮换它。这个号交给客户端自己续期，工具只读客户端会话，
/// 避免把客户端的 token 挤掉。
async fn ensure_session(account: &Account, cred: &Value) -> Result<Session> {
    if let Ok(Some((user_id, _))) = local_login() {
        if user_id == account.id {
            return ensure_client_session(account).await;
        }
    }
    if let Some(session) = session_from_cred(cred) {
        // 浏览器授权凭据完全独立于客户端，不需要等客户端退出，也不会和它抢
        // refresh_token。临过期由 commands::ensure_fresh_cred 统一刷新后落盘。
        if session.expires_at > 0 && session.expires_at <= Utc::now().timestamp_millis() {
            bail!("码道登录态已过期，请刷新账号后重试（或重新发起浏览器授权）");
        }
        return Ok(session);
    }
    ensure_client_session(account).await
}

/// 取客户端登录态；临过期时按需自行续期（客户端没在跑才刷）。
async fn ensure_client_session(account: &Account) -> Result<Session> {
    let stored = read_stored_session()?;
    if stored.session.user_id != account.id {
        return Err(anyhow!(
            "码道客户端当前登录的是 {}，不是这个账号；请切回该账号后再试",
            stored.session.user_name
        ));
    }
    let now = Utc::now().timestamp_millis();
    let expired = stored.session.expires_at > 0 && stored.session.expires_at <= now;
    let due = stored.session.expires_at > 0 && stored.session.expires_at <= now + REFRESH_AHEAD_MS;
    if !due {
        return Ok(stored.session);
    }

    // 客户端在跑（或枚举失败=不知道）时不动它的 refresh_token：它自己每小时
    // 续期并回写文件，我们下一轮读到的就是新凭据。
    if client_process_state("codearts") != ClientProcessState::Absent {
        return if expired {
            Err(anyhow!(
                "码道登录态已过期，正在等 CodeArts 自己续期：稍等一会再刷新，或重启客户端后重试"
            ))
        } else {
            Ok(stored.session)
        };
    }

    let _guard = refresh_lock().lock().await;
    // 拿到锁后重读：可能别的任务刚续期过
    let latest = read_stored_session()?;
    if latest.session.expires_at > now + REFRESH_AHEAD_MS {
        return Ok(latest.session);
    }
    match refresh_session(&latest).await {
        Ok(fresh) => Ok(fresh),
        Err(err) => {
            if expired {
                Err(err)
            } else {
                Ok(latest.session)
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 续期（OAuth2 refresh_token + PKCE + DPoP）
// ---------------------------------------------------------------------------

/// 生成 DPoP 证明：`{alg:ES256, typ:dpop+jwt, jwk:公钥}` + `{htm,htu,iat,jti}`。
fn dpop_proof(private_jwk: &Value, public_jwk: &Value, method: &str, url: &str) -> Result<String> {
    let d = private_jwk["d"]
        .as_str()
        .ok_or_else(|| anyhow!("码道登录态里没有 DPoP 私钥"))?;
    let secret = URL_SAFE_NO_PAD
        .decode(d)
        .map_err(|_| anyhow!("码道 DPoP 私钥不是合法 base64url"))?;
    let signing = SigningKey::from_slice(&secret)
        .map_err(|_| anyhow!("码道 DPoP 私钥格式不认识（需要 P-256）"))?;

    let header = json!({ "alg": "ES256", "typ": "dpop+jwt", "jwk": public_jwk });
    let mut nonce = [0u8; 16];
    getrandom::getrandom(&mut nonce).map_err(|e| anyhow!("取随机数失败：{e}"))?;
    let payload = json!({
        "htm": method.to_uppercase(),
        "htu": url,
        "iat": Utc::now().timestamp(),
        "jti": hex_lower(&nonce),
    });
    let signing_input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header)?),
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&payload)?)
    );
    let signature: Signature = signing.sign(signing_input.as_bytes());
    // JWS 的 ES256 用 r||s 定长 64 字节（不是 DER）
    Ok(format!(
        "{signing_input}.{}",
        URL_SAFE_NO_PAD.encode(signature.to_bytes())
    ))
}

/// 续期响应 → 新会话字段。客户端 `doRefreshOnce` 的映射：
/// `credentials.access_key_id / secret_access_key / security_token / expiration` + `refresh_token`。
fn parse_token_response(resp: &Value) -> Result<(String, String, String, String, i64)> {
    parse_token_fields(resp, None)
}

/// 同 `parse_token_response`，但允许响应里没带新的 refresh_token（沿用旧值）。
fn parse_token_fields(
    resp: &Value,
    fallback_refresh: Option<&str>,
) -> Result<(String, String, String, String, i64)> {
    let cred = &resp["credentials"];
    let access_key = cred["access_key_id"]
        .as_str()
        .ok_or_else(|| anyhow!("码道续期响应里没有 credentials.access_key_id"))?;
    let secret_key = cred["secret_access_key"]
        .as_str()
        .ok_or_else(|| anyhow!("码道续期响应里没有 credentials.secret_access_key"))?;
    let security_token = cred["security_token"]
        .as_str()
        .ok_or_else(|| anyhow!("码道续期响应里没有 credentials.security_token"))?;
    let refresh_token = resp["refresh_token"]
        .as_str()
        .or(fallback_refresh)
        .ok_or_else(|| anyhow!("码道续期响应里没有 refresh_token"))?;
    let expiration = cred["expiration"]
        .as_str()
        .ok_or_else(|| anyhow!("码道续期响应里没有 credentials.expiration"))?;
    let expires_at = chrono::DateTime::parse_from_rfc3339(expiration)
        .map(|t| t.timestamp_millis())
        .map_err(|_| anyhow!("码道续期响应的 expiration 不是 RFC3339：{expiration}"))?;
    Ok((
        access_key.to_string(),
        secret_key.to_string(),
        security_token.to_string(),
        refresh_token.to_string(),
        expires_at,
    ))
}

/// 提交一次 token 请求（诊断时也用它跑不同参数）。
async fn post_token_request(
    session: &Session,
    refresh_token: &str,
    dpop: Option<&str>,
) -> Result<(u16, Value)> {
    let url = format!("{STS_HOST}/v1/oauth2/tokens");
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .user_agent("CodeArts")
        .build()
        .unwrap_or_default();
    // 客户端用 URLSearchParams 拼串后原样提交（字段顺序也一致），这里照抄：
    // 用 `.form()` 会由 reqwest 再补一个 Content-Type，出现重复头。
    let form = format!(
        "client_id={}&code_verifier={}&grant_type=refresh_token&refresh_token={}",
        pct(&session.client_id),
        pct(&session.code_verifier),
        pct(refresh_token)
    );
    let mut req = http
        .post(&url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(form);
    if let Some(proof) = dpop {
        req = req.header("DPoP", proof);
    }
    let resp = req.send().await?;
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    Ok((status.as_u16(), body))
}

/// 用 refresh_token 换新凭据，并把新 session 写回客户端的 `secretStorage`。
async fn refresh_session(stored: &StoredSession) -> Result<Session> {
    if stored.session.refresh_token.is_empty() {
        return Err(anyhow!(
            "码道登录态已过期且没有 refresh_token：打开 CodeArts 客户端重新登录一次"
        ));
    }
    let url = format!("{STS_HOST}/v1/oauth2/tokens");
    let dpop = dpop_proof(
        &stored.session.dpop_private_jwk,
        &stored.session.dpop_public_jwk,
        "POST",
        &url,
    )?;

    let (status, body) =
        post_token_request(&stored.session, &stored.session.refresh_token, Some(&dpop)).await?;
    if !(200..300).contains(&status) {
        let detail = body["error_description"]
            .as_str()
            .or_else(|| body["error"]["message"].as_str())
            .or_else(|| body["error"].as_str())
            .or_else(|| body["error_msg"].as_str())
            .or_else(|| body["message"].as_str())
            .map(str::to_string)
            .unwrap_or_else(|| body.to_string());
        return Err(anyhow!("码道续期失败（HTTP {status}）：{detail}"));
    }
    let (access_key, secret_key, security_token, refresh_token, expires_at) =
        parse_token_response(&body)?;

    // 回写：只改 session 段，loginContext（PKCE + DPoP 密钥）原样保留
    let mut raw = stored.raw.clone();
    raw["session"]["accessKey"] = json!(access_key);
    raw["session"]["secretKey"] = json!(secret_key);
    raw["session"]["securityToken"] = json!(security_token);
    raw["session"]["refreshToken"] = json!(refresh_token);
    raw["session"]["expiresAt"] = json!(expires_at);
    raw["session"]["updatedAt"] = json!(Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true));

    let plain = serde_json::to_vec(&raw)?;
    let blob = os_crypt::encrypt(&stored.key, &plain)?;
    crate::core::paths::atomic_write(&stored.path, BASE64.encode(blob).as_bytes())?;

    let mut session = stored.session.clone();
    session.access_key = raw["session"]["accessKey"].as_str().unwrap_or_default().to_string();
    session.secret_key = raw["session"]["secretKey"].as_str().unwrap_or_default().to_string();
    session.security_token = raw["session"]["securityToken"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    session.refresh_token = raw["session"]["refreshToken"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    session.expires_at = expires_at;
    Ok(session)
}

// ---------------------------------------------------------------------------
// 网页授权（OAuth2 + PKCE + DPoP，本地 127.0.0.1 回调）
// ---------------------------------------------------------------------------

/// 网页授权凭据续期：refresh_token 与我们自己生成的 DPoP 私钥绑定，
/// 和客户端那份登录态互不影响，所以不需要等客户端退出。
async fn refresh_cred(cred: &Value) -> Result<Value> {
    let refresh_token = cred["refresh_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("码道凭据里没有 refresh_token，请重新登录"))?;
    let client_id = cred["client_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(BROWSER_CLIENT_ID);
    let private = &cred["dpop_private_jwk"];
    let public = &cred["dpop_public_jwk"];
    if private.is_null() || public.is_null() {
        bail!("码道凭据里缺少 DPoP 密钥，请重新发起浏览器授权");
    }
    let url = format!("{STS_HOST}/v1/oauth2/tokens");
    let dpop = dpop_proof(private, public, "POST", &url)?;
    // 桌面客户端的刷新请求带 code_verifier；新授权凭据会存下来，旧凭据没有也能刷
    let verifier = cred["code_verifier"].as_str().unwrap_or("");
    let form = if verifier.is_empty() {
        format!(
            "client_id={}&grant_type=refresh_token&refresh_token={}",
            pct(client_id),
            pct(refresh_token)
        )
    } else {
        format!(
            "client_id={}&code_verifier={}&grant_type=refresh_token&refresh_token={}",
            pct(client_id),
            pct(verifier),
            pct(refresh_token)
        )
    };
    let (_, plugin_version) = desktop_auth_config();
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .user_agent("CodeArts")
        .build()
        .unwrap_or_default();
    let resp = http
        .post(&url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("DPoP", dpop)
        .header("plugin-name", PLUGIN_NAME)
        .header("plugin-version", plugin_version)
        .body(form)
        .send()
        .await?;
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        bail!(
            "码道续期失败（HTTP {}）：{}",
            status.as_u16(),
            token_error_detail(&body)
        );
    }
    let (access_key, secret_key, security_token, next_refresh, expires_at) =
        parse_token_fields(&body, Some(refresh_token))?;
    let mut fresh = cred.clone();
    fresh["access_key"] = json!(access_key);
    fresh["secret_key"] = json!(secret_key);
    fresh["security_token"] = json!(security_token);
    fresh["refresh_token"] = json!(next_refresh);
    fresh["expires_at_ms"] = json!(expires_at);
    fresh["updated_at_ms"] = json!(Utc::now().timestamp_millis());
    Ok(fresh)
}

fn token_error_detail(body: &Value) -> String {
    body["error_description"]
        .as_str()
        .or_else(|| body["error"]["message"].as_str())
        .or_else(|| body["error"].as_str())
        .or_else(|| body["error_msg"].as_str())
        .or_else(|| body["message"].as_str())
        .map(str::to_string)
        .unwrap_or_else(|| body.to_string())
}

/// PKCE：verifier = 64 字节随机数的 base64url，challenge = SHA-256(verifier)。
fn pkce_pair() -> Result<(String, String)> {
    let mut bytes = [0u8; 64];
    getrandom::getrandom(&mut bytes).map_err(|e| anyhow!("取随机数失败：{e}"))?;
    let verifier = URL_SAFE_NO_PAD.encode(bytes);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    Ok((verifier, challenge))
}

/// 生成一次性 DPoP P-256 密钥对，直接导出成 JWK（登录后原样用于续期）。
fn new_dpop_keypair() -> Result<(Value, Value)> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).map_err(|e| anyhow!("取随机数失败：{e}"))?;
    let secret = p256::SecretKey::from_slice(&bytes)
        .map_err(|_| anyhow!("生成码道 DPoP 密钥失败（随机数不是合法 P-256 标量）"))?;
    let point = secret.public_key().to_encoded_point(false);
    let x = point
        .x()
        .ok_or_else(|| anyhow!("生成码道 DPoP 公钥失败"))?;
    let y = point
        .y()
        .ok_or_else(|| anyhow!("生成码道 DPoP 公钥失败"))?;
    let x = URL_SAFE_NO_PAD.encode(x);
    let y = URL_SAFE_NO_PAD.encode(y);
    let d = URL_SAFE_NO_PAD.encode(secret.to_bytes().as_slice());
    Ok((
        json!({ "kty": "EC", "crv": "P-256", "x": x, "y": y, "d": d }),
        json!({ "kty": "EC", "crv": "P-256", "x": x, "y": y }),
    ))
}

fn build_authorize_url(port: u16, challenge: &str, ticket_id: &str) -> Result<String> {
    let (client_id, plugin_version) = desktop_auth_config();
    let mut url = reqwest::Url::parse(&format!("{PORTAL_BASE}/authorize"))?;
    url.query_pairs_mut()
        .append_pair("theme", "2")
        .append_pair("locale", "zh-cn")
        .append_pair("uri_scheme", &client_id)
        .append_pair("client_id", &client_id)
        .append_pair("port", &port.to_string())
        .append_pair("code_challenge", challenge)
        .append_pair("code_challenge_method", "SHA-256")
        .append_pair("ticket_id", ticket_id)
        .append_pair("plugin-name", PLUGIN_NAME)
        .append_pair("plugin-version", &plugin_version);
    Ok(url.to_string())
}

fn pct_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(byte) => {
                        out.push(byte);
                        index += 3;
                    }
                    None => {
                        out.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn query_param(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        (key == name).then(|| pct_decode(value))
    })
}

const CALLBACK_HTML: &str = r#"<!doctype html>
<html lang="zh-CN"><head><meta charset="utf-8"><title>CodeArts 登录</title>
<style>html,body{height:100%}body{margin:0;display:flex;align-items:center;justify-content:center;background:#fff;color:#1f2329;font:15px/1.6 system-ui,-apple-system,"Segoe UI","PingFang SC","Microsoft YaHei",sans-serif}p{margin:0;padding:24px;text-align:center}</style>
</head><body><p>CodeArts 登录成功，本页可关闭，请回到 CheckinBox。</p>
<script>setTimeout(function(){try{window.close()}catch(e){}},300)</script>
</body></html>"#;

async fn respond_http(
    stream: &mut tokio::net::TcpStream,
    status: &str,
    content_type: &str,
    body: &str,
) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.as_bytes().len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
}

/// 本地回调服务：只收 `/oauth/callback?code=...`，5 分钟没结果就自己退出。
async fn run_oauth_callback(listener: TcpListener, slot: Arc<Mutex<Option<String>>>) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(300);
    loop {
        let accept = tokio::time::timeout_at(deadline, listener.accept()).await;
        let Ok(Ok((mut stream, _))) = accept else {
            return;
        };
        let mut buf = [0u8; 8192];
        let Ok(read) = stream.read(&mut buf).await else {
            continue;
        };
        if read == 0 {
            continue;
        }
        let request = String::from_utf8_lossy(&buf[..read]).to_string();
        let mut lines = request.lines();
        let Some(request_line) = lines.next() else {
            continue;
        };
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or("");
        let target = parts.next().unwrap_or("");
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        if path != REDIRECT_PATH {
            respond_http(&mut stream, "404 Not Found", "text/plain; charset=utf-8", "Not Found")
                .await;
            continue;
        }
        let mut code = query_param(query, "code");
        let redirect = query_param(query, "redirect");
        if code.is_none() && method == "POST" {
            if let Some((_, body)) = request.split_once("\r\n\r\n") {
                code = query_param(body, "code");
            }
        }
        if code.is_none() {
            if let Some(redirect) = redirect {
                let response = format!(
                    "HTTP/1.1 307 Temporary Redirect\r\nLocation: {redirect}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(response.as_bytes()).await;
                continue;
            }
        }
        respond_http(&mut stream, "200 OK", "text/html; charset=utf-8", CALLBACK_HTML).await;
        if let Some(code) = code {
            *slot.lock().unwrap() = Some(code);
            return;
        }
    }
}

/// 用授权 code 换 token（OAuth2 authorization_code + PKCE + DPoP）。
async fn exchange_authorization_code(
    http: &reqwest::Client,
    context: &BrowserOAuthContext,
    code: &str,
) -> Result<Value> {
    let url = format!("{STS_HOST}/v1/oauth2/tokens");
    let dpop = dpop_proof(
        &context.dpop_private_jwk,
        &context.dpop_public_jwk,
        "POST",
        &url,
    )?;
    let redirect_uri = format!("http://127.0.0.1:{}{REDIRECT_PATH}", context.port);
    let (client_id, plugin_version) = desktop_auth_config();
    let form = format!(
        "client_id={}&code={}&code_verifier={}&grant_type=authorization_code&redirect_uri={}",
        pct(&client_id),
        pct(code),
        pct(&context.verifier),
        pct(&redirect_uri)
    );
    let resp = http
        .post(&url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("DPoP", dpop)
        .header("plugin-name", PLUGIN_NAME)
        .header("plugin-version", plugin_version)
        .body(form)
        .send()
        .await?;
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        bail!(
            "码道授权码换取 token 失败（HTTP {}）：{}",
            status.as_u16(),
            token_error_detail(&body)
        );
    }
    Ok(body)
}

/// 查当前凭据对应的稳定身份（登录响应里的 user_id 是空串）。
async fn fetch_identity(http: &reqwest::Client, session: &Session) -> Result<(String, String, String)> {
    let url = format!("{POLICY_BASE}/snap-manager/v1/current/user");
    let headers = CodeartsProvider::base_headers(session);
    let extra: Vec<(&str, &str)> = headers
        .iter()
        .map(|(key, value)| (*key, value.as_str()))
        .collect();
    let signed = signed_headers("GET", &url, &extra, b"", session);
    let resp = http.get(&url).headers(signed).send().await?;
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        bail!("码道身份接口返回 HTTP {}", status.as_u16());
    }
    let data = if body["user_id"].is_string() {
        &body
    } else {
        &body["data"]
    };
    let user_id = data["user_id"]
        .as_str()
        .or_else(|| data["userId"].as_str())
        .unwrap_or("");
    if user_id.is_empty() {
        bail!("码道身份接口没有返回 user_id");
    }
    Ok((
        user_id.to_string(),
        data["user_name"]
            .as_str()
            .or_else(|| data["userName"].as_str())
            .unwrap_or("")
            .to_string(),
        data["domain_id"]
            .as_str()
            .or_else(|| data["domainId"].as_str())
            .unwrap_or("")
            .to_string(),
    ))
}

// ---------------------------------------------------------------------------
// 华为 SDK-HMAC-SHA256 签名
// ---------------------------------------------------------------------------

fn hex_lower(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn sha256_hex(data: &[u8]) -> String {
    hex_lower(&Sha256::digest(data))
}

fn hmac_hex(key: &str, text: &str) -> String {
    let mut mac = HmacSha256::new_from_slice(key.as_bytes()).unwrap_or_else(|_| unreachable!());
    mac.update(text.as_bytes());
    hex_lower(&mac.finalize().into_bytes())
}

/// RFC3986 百分号编码（只保留 `A-Za-z0-9-._~`）。
fn pct(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(*b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// 拆 URL 的 path / query，返回 (canonical_uri, canonical_query)。
fn canonical_url(url: &str) -> (String, String) {
    let (scheme_rest, query) = match url.split_once('?') {
        Some((head, tail)) => (head, tail),
        None => (url, ""),
    };
    // 去掉 scheme://host 只留路径
    let path = match scheme_rest.find("://") {
        Some(idx) => match scheme_rest[idx + 3..].find('/') {
            Some(pos) => &scheme_rest[idx + 3 + pos..],
            None => "/",
        },
        None => scheme_rest,
    };
    let mut uri = path
        .split('/')
        .map(pct)
        .collect::<Vec<_>>()
        .join("/");
    if !uri.ends_with('/') {
        uri.push('/');
    }
    let mut pairs: Vec<String> = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((k, v)) => format!("{}={}", pct(k), pct(v)),
            None => pct(pair),
        })
        .collect();
    pairs.sort();
    (uri, pairs.join("&"))
}

/// 生成签名后的完整请求头（含 `Authorization`）。
fn signed_headers(
    method: &str,
    url: &str,
    extra: &[(&str, &str)],
    body: &[u8],
    session: &Session,
) -> HeaderMap {
    let host = {
        let rest = url.split("://").nth(1).unwrap_or(url);
        rest.split('/').next().unwrap_or(rest).to_string()
    };
    let time = Utc::now()
        .to_rfc3339_opts(SecondsFormat::Secs, true)
        .replace(['-', ':'], "");

    let mut headers: Vec<(String, String)> = extra
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    headers.push(("host".into(), host));
    headers.push(("x-sdk-date".into(), time.clone()));
    headers.sort_by(|a, b| a.0.cmp(&b.0));

    let canonical_headers = format!(
        "{}\n",
        headers
            .iter()
            .map(|(k, v)| format!("{k}:{v}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let signed_list = headers
        .iter()
        .map(|(k, _)| k.clone())
        .collect::<Vec<_>>()
        .join(";");

    let (uri, query) = canonical_url(url);
    let canonical_request = [
        method.to_uppercase(),
        uri,
        query,
        canonical_headers,
        signed_list.clone(),
        sha256_hex(body),
    ]
    .join("\n");
    let string_to_sign = format!(
        "SDK-HMAC-SHA256\n{time}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );
    let signature = hmac_hex(&session.secret_key, &string_to_sign);
    let authorization = format!(
        "SDK-HMAC-SHA256 Access={}, SignedHeaders={signed_list}, Signature={signature}",
        session.access_key
    );

    let mut map = HeaderMap::new();
    for (k, v) in &headers {
        if k == "host" {
            continue;
        }
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            map.insert(name, value);
        }
    }
    if let Ok(value) = HeaderValue::from_str(&authorization) {
        map.insert(HeaderName::from_static("authorization"), value);
    }
    map
}

// ---------------------------------------------------------------------------
// 响应解析（纯函数，便于测试）
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
enum DailyState {
    /// 今天可以领，附带可领积分
    Claimable { campaign_id: i64, amount: f64 },
    /// 今天已经领过
    Claimed { amount: f64 },
    /// 活动列表里没有每日签到
    Absent,
}

/// 从 `delivery.data` 里找每日签到活动。
fn daily_state(data: &Value) -> DailyState {
    let Some(items) = data["items"].as_array() else {
        return DailyState::Absent;
    };
    let Some(item) = items
        .iter()
        .find(|item| item["type"].as_str() == Some(DAILY_CAMPAIGN_TYPE))
    else {
        return DailyState::Absent;
    };
    let status = item["status"].as_str().unwrap_or("");
    let amount = item["benefitAmount"].as_f64().unwrap_or(0.0);
    if CLAIMED_STATES.contains(&status) {
        return DailyState::Claimed { amount };
    }
    if item["claimable"].as_bool().unwrap_or(false) || status == "ELIGIBLE" {
        return DailyState::Claimable {
            campaign_id: item["campaignId"].as_i64().unwrap_or(0),
            amount,
        };
    }
    DailyState::Absent
}

/// 领取成功后返回 `userBenefitId`（confirm 要用）。
fn claim_result_id(data: &Value) -> Option<String> {
    for key in ["id", "userBenefitId"] {
        if let Some(id) = data[key].as_str() {
            if !id.is_empty() {
                return Some(id.to_string());
            }
        }
    }
    None
}

fn package_quota(total: f64, used: f64, remaining: f64, expiring: f64) -> Quota {
    let message = if expiring > 0.0 {
        format!("积分剩余 {remaining:.0} / 共 {total:.0}（{expiring:.0} 即将到期，请及时使用）")
    } else {
        format!("积分剩余 {remaining:.0} / 共 {total:.0}")
    };
    Quota {
        total_granted: total,
        total_consumed: used,
        total_remaining: remaining,
        items: vec![CreditItem {
            credit_type: "plan".to_string(),
            granted: total,
            consumed: used,
            remaining,
            granted_at_ms: 0,
            expire_at_ms: 0,
            package_name: String::new(),
            refresh_at_ms: 0,
        }],
        message,
        expiring_amount: expiring.max(0.0),
        refresh_at_ms: 0,
        credit_groups: Vec::new(),
    }
}

/// 从 `snap-manager/v1/statistics/plugin` 的 metrics 里取积分套餐额度。
///
/// 真实返回（本机日志）：
/// `{"name":"usageTotalPackageCredit","package_credit_amount":350,
///   "package_credit_used":0,"package_credit_remain":350,
///   "package_credit_expiring_amount":50,"package_credit_available":350}`
fn parse_package_credits(data: &Value) -> Option<(f64, f64, f64, f64)> {
    let metric = data["metrics"]
        .as_array()?
        .iter()
        .find(|m| m["name"].as_str() == Some("usageTotalPackageCredit"))?;
    let total = metric["package_credit_amount"]
        .as_f64()
        .or_else(|| metric["total_credit_pool"].as_f64())?;
    let used = metric["package_credit_used"]
        .as_f64()
        .or_else(|| metric["used_credit_pool"].as_f64())
        .unwrap_or(0.0);
    let remaining = metric["package_credit_available"]
        .as_f64()
        .or_else(|| metric["package_credit_remain"].as_f64())
        .unwrap_or_else(|| (total - used).max(0.0));
    let expiring = metric["package_credit_expiring_amount"]
        .as_f64()
        .unwrap_or(0.0);
    Some((total, used, remaining, expiring))
}

/// 余额接口成功时返回 `(总量, 已用)`；账号没有套餐组时返回 None。
fn parse_balance(data: &Value) -> Option<(f64, f64)> {
    if data["error_code"].as_str() != Some("0000") {
        return None;
    }
    let result = &data["result"];
    let total = result["total_quota"]
        .as_f64()
        .or_else(|| result["totalQuota"].as_f64())
        .or_else(|| result["monthly_token_limit"].as_f64())?;
    let used = result["used_amount"]
        .as_f64()
        .or_else(|| result["usedAmount"].as_f64())
        .or_else(|| result["monthly_tokens_used"].as_f64())
        .unwrap_or(0.0);
    Some((total, used))
}

// ---------------------------------------------------------------------------
// Provider
// ---------------------------------------------------------------------------

pub struct CodeartsProvider {
    http: reqwest::Client,
    /// 网页授权的私钥只放内存，不随 `pending_auth` 落盘。
    oauth_sessions: Mutex<HashMap<String, BrowserOAuthContext>>,
    oauth_callback: Arc<Mutex<Option<String>>>,
}

impl CodeartsProvider {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .user_agent("CodeArts")
            .build()
            .unwrap_or_default();
        Self {
            http,
            oauth_sessions: Mutex::new(HashMap::new()),
            oauth_callback: Arc::new(Mutex::new(None)),
        }
    }

    /// 发起网页授权：本地监听 127.0.0.1 的回调，返回授权页地址。
    pub async fn begin_authorization(&self) -> Result<AuthSession> {
        let (verifier, challenge) = pkce_pair()?;
        let (dpop_private_jwk, dpop_public_jwk) = new_dpop_keypair()?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let mut ticket = [0u8; 32];
        getrandom::getrandom(&mut ticket).map_err(|e| anyhow!("取随机数失败：{e}"))?;
        let ticket_id = hex_lower(&ticket);
        let auth_url = build_authorize_url(port, &challenge, &ticket_id)?;

        let callback_slot = self.oauth_callback.clone();
        tokio::spawn(run_oauth_callback(listener, callback_slot));

        let session_id = uuid::Uuid::new_v4().to_string();
        let now = Utc::now().timestamp();
        {
            let mut sessions = self.oauth_sessions.lock().unwrap();
            sessions.retain(|_, ctx| now - ctx.created_at < 300);
            sessions.insert(
                session_id.clone(),
                BrowserOAuthContext {
                    verifier: verifier.clone(),
                    dpop_private_jwk,
                    dpop_public_jwk,
                    port,
                    created_at: now,
                },
            );
        }

        Ok(AuthSession {
            id: session_id,
            provider: "codearts".to_string(),
            auth_url,
            verifier,
            nonce: ticket_id,
            machine_id: String::new(),
            created_at: now,
            extra: json!({ "expires_in": 300 }),
        })
    }

    /// 轮询本地回调；拿到 code 就换 token 并探测稳定身份。`None` = 用户还没完成授权。
    pub async fn poll_authorization(
        &self,
        session: &AuthSession,
    ) -> Result<Option<(Account, Value)>> {
        let context = self
            .oauth_sessions
            .lock()
            .unwrap()
            .get(&session.id)
            .cloned();
        let Some(context) = context else {
            bail!("码道授权会话已过期，请重新发起");
        };
        let Some(code) = self.oauth_callback.lock().unwrap().clone() else {
            return Ok(None);
        };

        let result = self.finish_authorization(&context, &code).await;
        self.oauth_callback.lock().unwrap().take();
        self.oauth_sessions.lock().unwrap().remove(&session.id);
        let (mut account, cred) = result?;
        account.origin = "浏览器授权".to_string();
        Ok(Some((account, cred)))
    }

    async fn finish_authorization(
        &self,
        context: &BrowserOAuthContext,
        code: &str,
    ) -> Result<(Account, Value)> {
        let body = exchange_authorization_code(&self.http, context, code).await?;
        let (access_key, secret_key, security_token, refresh_token, expires_at) =
            parse_token_fields(&body, None)?;
        let (client_id, _) = desktop_auth_config();

        // 先用新凭据查一次稳定身份；拿不到就退回 DPoP 公钥哈希当账号键，
        // 至少能正常签到，只是同一账号重新登录会生成新条目。
        let probe = Session {
            user_id: body["user_id"].as_str().unwrap_or("").to_string(),
            user_name: body["user_name"].as_str().unwrap_or("").to_string(),
            domain_id: body["domain_id"].as_str().unwrap_or("").to_string(),
            access_key: access_key.clone(),
            secret_key: secret_key.clone(),
            security_token: security_token.clone(),
            expires_at,
            refresh_token: refresh_token.clone(),
            code_verifier: context.verifier.clone(),
            dpop_private_jwk: context.dpop_private_jwk.clone(),
            dpop_public_jwk: context.dpop_public_jwk.clone(),
            client_id: client_id.clone(),
        };
        let identity = fetch_identity(&self.http, &probe).await.ok();
        let (user_id, user_name, domain_id) = match identity {
            Some((id, name, domain)) => (id, name, domain),
            None => {
                let fallback = format!(
                    "k{}",
                    hex_lower(
                        &Sha256::digest(
                            format!(
                                "{}.{}",
                                context.dpop_public_jwk["x"].as_str().unwrap_or(""),
                                context.dpop_public_jwk["y"].as_str().unwrap_or("")
                            )
                            .as_bytes()
                        )[..8]
                    )
                );
                let user_id = if probe.user_id.is_empty() {
                    fallback
                } else {
                    probe.user_id.clone()
                };
                (user_id, probe.user_name.clone(), String::new())
            }
        };
        let label = if user_name.is_empty() {
            format!("码道账号 {}", &user_id[..user_id.len().min(8)])
        } else {
            user_name.clone()
        };
        let account = Account {
            id: user_id.clone(),
            provider: "codearts".to_string(),
            label,
            created_at: Utc::now().timestamp(),
            last_used: None,
            origin: "浏览器授权".to_string(),
        };
        let cred = json!({
            "source": "browser",
            "user_id": user_id,
            "user_name": user_name,
            "domain_id": domain_id,
            "access_key": access_key,
            "secret_key": secret_key,
            "security_token": security_token,
            "expires_at_ms": expires_at,
            "refresh_token": refresh_token,
            "client_id": client_id,
            "code_verifier": context.verifier,
            "dpop_private_jwk": context.dpop_private_jwk,
            "dpop_public_jwk": context.dpop_public_jwk,
            "updated_at_ms": Utc::now().timestamp_millis(),
        });
        Ok((account, cred))
    }

    fn base_headers(session: &Session) -> Vec<(&'static str, String)> {
        vec![
            ("X-Security-Token", session.security_token.clone()),
            ("Agent-Type", "PromptCenter".into()),
            ("Content-Type", "application/json".into()),
            ("X-Language", "zh-cn".into()),
        ]
    }

    async fn fetch_delivery(&self, session: &Session) -> Result<Value> {
        let url = format!("{POLICY_BASE}/v1/ops/delivery?channel=DESKTOP");
        let headers = Self::base_headers(session);
        let extra: Vec<(&str, &str)> = headers
            .iter()
            .map(|(k, v)| (*k, v.as_str()))
            .collect();
        let signed = signed_headers("GET", &url, &extra, b"", session);
        let resp = self.http.get(&url).headers(signed).send().await?;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        if !status.is_success() || body["code"].as_i64().unwrap_or(-1) != 0 {
            return Err(anyhow!(
                "码道福利接口返回 HTTP {}：{}",
                status.as_u16(),
                body["message"].as_str().unwrap_or("")
            ));
        }
        Ok(body)
    }

    async fn post_json(&self, path: &str, body: Value, session: &Session) -> Result<Value> {
        let url = format!("{POLICY_BASE}{path}");
        let raw = serde_json::to_vec(&body)?;
        let headers = Self::base_headers(session);
        let extra: Vec<(&str, &str)> = headers
            .iter()
            .map(|(k, v)| (*k, v.as_str()))
            .collect();
        let signed = signed_headers("POST", &url, &extra, &raw, session);
        let resp = self
            .http
            .post(&url)
            .headers(signed)
            .body(raw)
            .send()
            .await?;
        let status = resp.status();
        let parsed: Value = resp.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            return Err(anyhow!(
                "码道接口返回 HTTP {}：{}",
                status.as_u16(),
                parsed["message"].as_str().unwrap_or("")
            ));
        }
        if parsed["code"].as_i64().unwrap_or(-1) != 0 {
            return Err(anyhow!(
                "码道接口返回 {}：{}",
                parsed["code"],
                parsed["message"].as_str().unwrap_or("")
            ));
        }
        Ok(parsed)
    }

    /// 积分套餐额度（客户端「积分」卡用的接口，`snap-manager/v1/statistics/plugin`）。
    async fn fetch_package_credits(&self, session: &Session) -> Result<(f64, f64, f64, f64)> {
        let url = format!("{POLICY_BASE}/snap-manager/v1/statistics/plugin");
        let extra = [
            ("X-Security-Token", session.security_token.as_str()),
            ("Content-Type", "application/json"),
        ];
        let signed = signed_headers("GET", &url, &extra, b"", session);
        let resp = self.http.get(&url).headers(signed).send().await?;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            return Err(anyhow!("码道积分接口返回 HTTP {}", status.as_u16()));
        }
        parse_package_credits(&body).ok_or_else(|| anyhow!("码道积分套餐接口没有返回额度"))
    }

    async fn fetch_balance(&self, session: &Session) -> Result<(f64, f64)> {
        let url = format!("{BENEFIT_BASE}/api/v1/user/tokens/balance");
        let headers = Self::base_headers(session);
        let extra: Vec<(&str, &str)> = headers
            .iter()
            .map(|(k, v)| (*k, v.as_str()))
            .collect();
        let signed = signed_headers("GET", &url, &extra, b"", session);
        let resp = self.http.get(&url).headers(signed).send().await?;
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        parse_balance(&body).ok_or_else(|| {
            anyhow!(
                "码道余额接口不可用：{}",
                body["error_msg"].as_str().unwrap_or("账号可能还没有积分套餐组")
            )
        })
    }
}

#[async_trait]
impl Provider for CodeartsProvider {
    fn id(&self) -> &'static str {
        "codearts"
    }

    fn display_name(&self) -> &'static str {
        "CodeArts（华为码道）"
    }

    fn accent(&self) -> &'static str {
        "#C7000B"
    }

    fn docs_url(&self) -> &'static str {
        "https://codearts.huaweicloud.com/"
    }

    fn claim_mode(&self) -> ClaimMode {
        ClaimMode::Auto
    }

    async fn discover(&self) -> Result<Vec<(Account, Value)>> {
        let session = read_session()?;
        let account = Account {
            id: session.user_id.clone(),
            provider: "codearts".to_string(),
            label: session.user_name.clone(),
            created_at: Utc::now().timestamp(),
            last_used: None,
            origin: "本机码道登录态".to_string(),
        };
        Ok(vec![(
            account,
            json!({ "user_id": session.user_id, "user_name": session.user_name }),
        )])
    }

    async fn status(&self, account: &Account, cred: &Value) -> Result<CheckinStatus> {
        let session = ensure_session(account, cred).await?;
        let body = self.fetch_delivery(&session).await?;
        let mut status = CheckinStatus::default();
        match daily_state(&body["data"]) {
            DailyState::Claimable { amount, .. } => {
                status.state = ClaimState::Claimable;
                status.points = amount as i64;
                status.message = format!(
                    "可领取 每日签到 {} 积分（当日有效，逾期作废），点「签到」自动领取",
                    amount
                );
            }
            DailyState::Claimed { amount } => {
                status.state = ClaimState::Claimed;
                status.points = amount as i64;
                status.message = format!("今日已签到（{amount} 积分当日有效，逾期作废）");
            }
            DailyState::Absent => {
                status.state = ClaimState::NotAvailable;
                status.message = "活动列表里没有每日签到，可能活动已结束".to_string();
            }
        }
        Ok(status)
    }

    async fn claim(&self, account: &Account, cred: &Value) -> Result<ClaimOutcome> {
        let session = ensure_session(account, cred).await?;
        let delivery = self.fetch_delivery(&session).await?;
        let DailyState::Claimable {
            campaign_id,
            amount,
        } = daily_state(&delivery["data"])
        else {
            return Ok(ClaimOutcome::failed("今天没有可领取的码道签到"));
        };

        let idempotent = format!("claim_{campaign_id}_{}", Utc::now().timestamp_millis());
        let claimed = self
            .post_json(
                "/v1/ops/claim",
                json!({ "campaignId": campaign_id, "idempotentKey": idempotent, "channel": "DESKTOP" }),
                &session,
            )
            .await?;

        // 领取成功后客户端还会调 confirm 把权益「确认到账」；失败不影响积分已到账。
        if let Some(user_benefit_id) = claim_result_id(&claimed["data"]) {
            let _ = self
                .post_json(
                    "/v1/ops/confirm",
                    json!({ "userBenefitId": user_benefit_id }),
                    &session,
                )
                .await;
        }

        Ok(ClaimOutcome::claimed(
            amount as i64,
            format!("华为码道签到成功，+{amount} 积分（当日有效，逾期作废）"),
        ))
    }

    async fn quota(&self, account: &Account, cred: &Value) -> Result<Quota> {
        let session = ensure_session(account, cred).await?;
        // 首选积分套餐接口（客户端的「积分」卡就是它）
        if let Ok((total, used, remaining, expiring)) = self.fetch_package_credits(&session).await {
            return Ok(package_quota(total, used, remaining, expiring));
        }
        match self.fetch_balance(&session).await {
            Ok((total, used)) => {
                let remaining = (total - used).max(0.0);
                Ok(Quota {
                    total_granted: total,
                    total_consumed: used,
                    total_remaining: remaining,
                    items: vec![CreditItem {
                        credit_type: "plan".to_string(),
                        granted: total,
                        consumed: used,
                        remaining,
                        granted_at_ms: 0,
                        expire_at_ms: 0,
                        package_name: String::new(),
                        refresh_at_ms: 0,
                    }],
                    message: format!("积分剩余 {remaining:.0} / 共 {total:.0}"),
                    expiring_amount: 0.0,
                    refresh_at_ms: 0,
                    credit_groups: Vec::new(),
                })
            }
            Err(_) => Ok(Quota::empty(
                "码道积分余额暂不可用（账号可能还没有积分套餐组）；每日签到仍会自动领取",
            )),
        }
    }

    /// 账号池里的网页授权凭据续期（不动客户端登录态）。
    async fn refresh(&self, _account: &Account, cred: &Value) -> Result<Option<Value>> {
        if cred["refresh_token"]
            .as_str()
            .map(str::is_empty)
            .unwrap_or(true)
        {
            // 本机导入的薄凭据没有 refresh_token，续期由客户端自己负责
            return Ok(None);
        }
        Ok(Some(refresh_cred(cred).await?))
    }
}

/// 实时拉取华为码道内置可用模型详情（与客户端 `ModelService.fetchAgentModels` 同链路）：
/// 1. `GET /v1/agent-center/agents/useragents?offset=0&limit=100&is_primary_agent=true` 找到 CodeAgent；
/// 2. `GET /v1/agent-center/agents/detail?agent_id=...` 返回 `gpts.models`。
pub async fn fetch_models_payload(account: &Account, cred: &Value) -> Result<Value> {
    const FALLBACK_CODEAGENT_ID: &str = "a8bcb36232554267a5142361cc25a393";
    let session = ensure_session(account, cred).await?;
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .user_agent("CodeArts")
        .build()?;

    let extra: [(&str, &str); 4] = [
        ("X-Security-Token", session.security_token.as_str()),
        ("Agent-Type", "AgentCenter"),
        ("Content-Type", "application/json"),
        ("X-Language", "zh-cn"),
    ];

    let agents_url =
        format!("{POLICY_BASE}/v1/agent-center/agents/useragents?offset=0&limit=100&is_primary_agent=true");
    let mut real_agent_id = FALLBACK_CODEAGENT_ID.to_string();
    let agent_headers = signed_headers("GET", &agents_url, &extra, b"", &session);
    if let Ok(resp) = http.get(&agents_url).headers(agent_headers).send().await {
        if resp.status().is_success() {
            if let Ok(body) = resp.json::<Value>().await {
                if let Some(found) = body
                    .get("agents")
                    .and_then(Value::as_array)
                    .and_then(|arr| {
                        arr.iter().find(|item| {
                            item.get("agent_name").and_then(Value::as_str) == Some("CodeAgent")
                                && item.pointer("/alias/alias_zh_cn").and_then(Value::as_str)
                                    == Some("智能体")
                                && item
                                    .get("show_in_ide")
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false)
                        })
                    })
                    .and_then(|item| item.get("agent_id").and_then(Value::as_str))
                    .filter(|id| !id.is_empty())
                {
                    real_agent_id = found.to_string();
                }
            }
        }
    }

    let detail_url = format!("{POLICY_BASE}/v1/agent-center/agents/detail?agent_id={real_agent_id}");
    let detail_headers = signed_headers("GET", &detail_url, &extra, b"", &session);
    let resp = http.get(&detail_url).headers(detail_headers).send().await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(anyhow!("华为码道模型目录 HTTP {}", status.as_u16()));
    }
    let body: Value = resp.json().await?;
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn delivery_sample() -> Value {
        json!({
          "code": 0,
          "data": {
            "channel": "DESKTOP",
            "items": [
              {
                "campaignId": 62,
                "title": "新用户注册送 300 积分",
                "type": "NEW_USER_REGISTER",
                "benefitAmount": 300,
                "claimable": false,
                "status": "CLAIMED"
              },
              {
                "campaignId": 34,
                "title": "每日签到领50积分",
                "type": "USER_LOGIN",
                "benefitAmount": 50,
                "benefitUnit": "CREDIT",
                "claimable": true,
                "status": "ELIGIBLE",
                "pendingCount": 1,
                "pendingTotalAmount": 50.0
              }
            ]
          }
        })
    }

    #[test]
    fn 每日签到可领取能识别() {
        assert_eq!(
            daily_state(&delivery_sample()["data"]),
            DailyState::Claimable {
                campaign_id: 34,
                amount: 50.0
            }
        );
    }

    #[test]
    fn 已领取状态识别为已签到() {
        let mut data = delivery_sample()["data"].clone();
        data["items"][1]["claimable"] = json!(false);
        data["items"][1]["status"] = json!("CLAIMED");
        assert_eq!(
            daily_state(&data),
            DailyState::Claimed { amount: 50.0 }
        );
    }

    #[test]
    fn 没有签到活动时返回absent() {
        let data = json!({ "items": [] });
        assert_eq!(daily_state(&data), DailyState::Absent);
        assert_eq!(daily_state(&json!({})), DailyState::Absent);
    }

    #[test]
    fn 领取结果能取到id() {
        assert_eq!(
            claim_result_id(&json!({ "id": "ub-1" })).as_deref(),
            Some("ub-1")
        );
        assert_eq!(
            claim_result_id(&json!({ "userBenefitId": "ub-2" })).as_deref(),
            Some("ub-2")
        );
        assert!(claim_result_id(&json!({})).is_none());
    }

    #[test]
    fn 余额错误码不当作成功() {
        assert!(parse_balance(&json!({"error_code":"4000","result":null})).is_none());
        let ok = json!({"error_code":"0000","result":{"total_quota":1000,"used_amount":200}});
        assert_eq!(parse_balance(&ok), Some((1000.0, 200.0)));
    }

    #[test]
    fn 积分套餐额度能解析() {
        let data = json!({"metrics": [
            {"name": "usageDataChatMessages", "value": -1},
            {"name": "usageTotalPackageCredit", "package_credit_amount": 350.0,
             "package_credit_used": 0.0, "package_credit_remain": 350.0,
             "package_credit_expiring_amount": 50.0, "package_credit_available": 350.0}
        ]});
        assert_eq!(
            parse_package_credits(&data),
            Some((350.0, 0.0, 350.0, 50.0))
        );
        assert!(parse_package_credits(&json!({"metrics": []})).is_none());
    }

    #[test]
    fn 临期积分进入额度展示与提醒字段() {
        let q = package_quota(350.0, 0.0, 350.0, 50.0);
        assert_eq!(q.expiring_amount, 50.0);
        assert_eq!(q.total_remaining, 350.0);
        assert!(q.message.contains("50 即将到期"));
        assert!(q.message.contains("请及时使用"));
        assert_eq!(q.items[0].expire_at_ms, 0);

        let q = package_quota(350.0, 300.0, 50.0, 0.0);
        assert_eq!(q.expiring_amount, 0.0);
        assert!(!q.message.contains("即将到期"));
    }

    #[test]
    fn 旧额度数据缺少临期字段时默认为零() {
        let q: Quota = serde_json::from_value(json!({
            "totalGranted": 350,
            "totalConsumed": 0,
            "totalRemaining": 350,
            "items": [],
            "message": ""
        }))
        .unwrap();
        assert_eq!(q.expiring_amount, 0.0);
    }

    /// 诊断用：真实查一次状态与积分。
    #[tokio::test]
    #[ignore = "依赖本机 CodeArts 登录态"]
    async fn 真实额度能取到() {
        let provider = CodeartsProvider::new();
        let accounts = provider.discover().await.expect("读取码道登录态失败");
        let (account, cred) = &accounts[0];
        let status = provider.status(account, cred).await.expect("查询状态失败");
        eprintln!("status = {:?} · {}", status.state, status.message);
        let quota = provider.quota(account, cred).await.expect("查询额度失败");
        eprintln!(
            "quota = 共 {} / 剩余 {} · {}",
            quota.total_granted, quota.total_remaining, quota.message
        );
    }

    #[test]
    fn 签名规范串符合华为规则() {
        let session = Session {
            user_id: "u".into(),
            user_name: "n".into(),
            domain_id: String::new(),
            access_key: "AK".into(),
            secret_key: "SK".into(),
            security_token: "TOKEN".into(),
            expires_at: 0,
            refresh_token: String::new(),
            code_verifier: String::new(),
            dpop_private_jwk: Value::Null,
            dpop_public_jwk: Value::Null,
            client_id: CLIENT_ID.into(),
        };
        let (uri, query) = canonical_url("https://host.example.com/v1/ops/delivery?channel=DESKTOP");
        assert_eq!(uri, "/v1/ops/delivery/");
        assert_eq!(query, "channel=DESKTOP");

        let headers = signed_headers(
            "GET",
            "https://host.example.com/v1/ops/delivery?channel=DESKTOP",
            &[("X-Security-Token", "TOKEN"), ("Agent-Type", "PromptCenter")],
            b"",
            &session,
        );
        let auth = headers["authorization"].to_str().unwrap();
        assert!(auth.starts_with("SDK-HMAC-SHA256 Access=AK, SignedHeaders="));
        assert!(auth.contains("x-security-token"));
        assert!(auth.contains("x-sdk-date"));
        assert!(headers.contains_key("x-security-token"));
    }

    /// 诊断用：真实跑一遍「查状态 → 领取 → 再查状态」。
    #[tokio::test]
    #[ignore = "依赖本机 CodeArts 登录态，会真实领取当天签到积分"]
    async fn 真实签到能跑通() {
        let provider = CodeartsProvider::new();
        let accounts = provider.discover().await.expect("读取码道登录态失败");
        assert_eq!(accounts.len(), 1, "本机应存在一个码道登录账号");
        let (account, cred) = &accounts[0];
        let before = provider.status(account, cred).await.expect("查询状态失败");
        eprintln!("before = {:?} · {}", before.state, before.message);
        if before.state == ClaimState::Claimable {
            let outcome = provider.claim(account, cred).await.expect("领取失败");
            eprintln!("claim = {:?} · {}", outcome.state, outcome.message);
            let after = provider.status(account, cred).await.expect("复查状态失败");
            eprintln!("after = {:?} · {}", after.state, after.message);
        }
    }

    /// 诊断用：真实续期一次（会轮换 refresh_token 并回写 login 文件）。
    /// ⚠️ 必须先关掉 CodeArts，否则会把它内存里的 refresh_token 撞废。
    #[tokio::test]
    #[ignore = "依赖本机 CodeArts 登录态，会轮换 refresh_token；测之前先关掉客户端"]
    async fn 真实续期能跑通() {
        assert_eq!(
            client_process_state("codearts"),
            ClientProcessState::Absent,
            "CodeArts 还在跑：先关掉客户端，否则会撞掉它的 refresh_token"
        );
        let stored = read_stored_session().expect("读取码道登录态失败");
        eprintln!("before: expires_at={}", stored.session.expires_at);
        let fresh = refresh_session(&stored).await.expect("续期失败");
        eprintln!(
            "after : expires_at={} refresh_token_len={}",
            fresh.expires_at,
            fresh.refresh_token.len()
        );
        assert!(
            fresh.expires_at > stored.session.expires_at,
            "续期后到期时间应当变大"
        );

        // 新凭据要能真的查通（顺带证明回写的文件是对的）
        let provider = CodeartsProvider::new();
        let accounts = provider.discover().await.expect("读取码道登录态失败");
        let (account, cred) = &accounts[0];
        let quota = provider
            .quota(account, cred)
            .await
            .expect("用续期后的凭据查询额度失败");
        eprintln!("quota = 共 {} / 剩余 {}", quota.total_granted, quota.total_remaining);
    }

    /// 造一对 P-256 密钥，按客户端的方式转成 JWK（私钥带 `d`）。
    fn sample_dpop_jwks() -> (Value, Value) {
        let signing = SigningKey::from_slice(&[7u8; 32]).unwrap();
        let sec1 = signing.verifying_key().to_sec1_bytes();
        let public = json!({
            "kty": "EC",
            "crv": "P-256",
            "x": URL_SAFE_NO_PAD.encode(&sec1[1..33]),
            "y": URL_SAFE_NO_PAD.encode(&sec1[33..65]),
        });
        let mut private = public.clone();
        private["d"] = json!(URL_SAFE_NO_PAD.encode(signing.to_bytes()));
        (private, public)
    }

    #[test]
    fn dpop证明的结构与签名符合jws规范() {
        use p256::ecdsa::signature::Verifier;

        let (private_jwk, public_jwk) = sample_dpop_jwks();
        let url = "https://sts.cn-north-4.myhuaweicloud.com/v1/oauth2/tokens";
        let proof = dpop_proof(&private_jwk, &public_jwk, "POST", url).unwrap();

        let parts: Vec<&str> = proof.split('.').collect();
        assert_eq!(parts.len(), 3, "DPoP 证明必须是三段式 JWS");
        let header: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
        assert_eq!(header["alg"], "ES256");
        assert_eq!(header["typ"], "dpop+jwt");
        assert_eq!(header["jwk"]["crv"], "P-256");
        assert!(header["jwk"].get("d").is_none(), "证明里不能带私钥");

        let payload: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(payload["htm"], "POST");
        assert_eq!(payload["htu"], url);
        assert!(payload["iat"].as_i64().unwrap() > 0);
        assert_eq!(payload["jti"].as_str().unwrap().len(), 32);

        // 签名必须是 r||s 定长 64 字节，且能被公钥验过
        let raw = URL_SAFE_NO_PAD.decode(parts[2]).unwrap();
        assert_eq!(raw.len(), 64);
        let signature = Signature::from_slice(&raw).unwrap();
        let input = format!("{}.{}", parts[0], parts[1]);
        SigningKey::from_slice(&[7u8; 32])
            .unwrap()
            .verifying_key()
            .verify(input.as_bytes(), &signature)
            .expect("DPoP 证明签名应能验过");
    }

    #[test]
    fn 登录态能取到续期材料() {
        let raw = json!({
            "session": {
                "userId": "u1",
                "userName": "n1",
                "accessKey": "AK",
                "secretKey": "SK",
                "securityToken": "T",
                "expiresAt": 123i64,
                "refreshToken": "RT"
            },
            "loginContext": {
                "pkcePair": { "codeVerifier": "CV" },
                // 客户端存的是「JSON 字符串」，不是对象
                "dpopKeyPair": {
                    "privateKey": "{\"kty\":\"EC\",\"d\":\"priv\"}",
                    "publicKey": { "kty": "EC", "x": "px", "y": "py" }
                }
            }
        });
        let session = session_from_json(&raw).unwrap();
        assert_eq!(session.user_id, "u1");
        assert_eq!(session.refresh_token, "RT");
        assert_eq!(session.code_verifier, "CV");
        assert_eq!(session.dpop_private_jwk["d"], "priv");
        assert_eq!(session.dpop_public_jwk["x"], "px");
        assert!(session_from_json(&json!({ "loginContext": {} })).is_none());
    }

    #[test]
    fn 续期响应能解析成新的签名凭据() {
        let resp = json!({
            "access_token": "at",
            "refresh_token": "rt-new",
            "credentials": {
                "access_key_id": "AKNEW",
                "secret_access_key": "SKNEW",
                "security_token": "TOKENNEW",
                "expiration": "2026-11-28T14:30:00.000Z"
            }
        });
        let (ak, sk, token, rt, expires_at) = parse_token_response(&resp).unwrap();
        assert_eq!(ak, "AKNEW");
        assert_eq!(sk, "SKNEW");
        assert_eq!(token, "TOKENNEW");
        assert_eq!(rt, "rt-new");
        assert_eq!(expires_at, 1795876200000);

        // 少字段一律报错，不能拿半截凭据去签名
        assert!(parse_token_response(&json!({ "refresh_token": "x" })).is_err());
        assert!(parse_token_response(&json!({
            "refresh_token": "x",
            "credentials": { "access_key_id": "a", "secret_access_key": "b", "security_token": "c", "expiration": "not-a-time" }
        }))
        .is_err());
    }

    #[test]
    fn 网页授权凭据能还原成会话() {
        let cred = json!({
            "source": "browser",
            "user_id": "u9",
            "user_name": "码道用户",
            "access_key": "AK",
            "secret_key": "SK",
            "security_token": "TOKEN",
            "expires_at_ms": 123i64,
            "refresh_token": "RT",
            "client_id": BROWSER_CLIENT_ID,
            "dpop_private_jwk": { "kty": "EC", "d": "priv" },
            "dpop_public_jwk": { "kty": "EC", "x": "px", "y": "py" }
        });
        let session = session_from_cred(&cred).expect("应能还原会话");
        assert_eq!(session.user_id, "u9");
        assert_eq!(session.refresh_token, "RT");
        assert_eq!(session.client_id, BROWSER_CLIENT_ID);
        assert_eq!(session.dpop_private_jwk["d"], "priv");

        // 本机导入的薄凭据没有 AK/SK，必须回退客户端登录态
        assert!(session_from_cred(&json!({"user_id": "u9", "user_name": "n"})).is_none());
    }

    #[test]
    fn 授权地址带齐华为登录参数() {
        let url = build_authorize_url(34567, "CHALLENGE", "TICKET").unwrap();
        assert!(url.starts_with("https://codearts.huaweicloud.com/portal/authorize?"));
        assert!(url.contains("client_id=codearts"));
        assert!(url.contains("uri_scheme=codearts"));
        assert!(url.contains("port=34567"));
        assert!(url.contains("code_challenge=CHALLENGE"));
        assert!(url.contains("code_challenge_method=SHA-256"));
        assert!(url.contains("ticket_id=TICKET"));
        assert!(url.contains("plugin-name=snap_AIIDE"));
    }

    #[test]
    fn pkce挑战是verifier的sha256() {
        let (verifier, challenge) = pkce_pair().unwrap();
        assert_eq!(
            challenge,
            URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
        );
        // 64 字节 → base64url 86 字符
        assert_eq!(verifier.len(), 86);
    }

    #[test]
    fn 回调参数能解析并解码() {
        assert_eq!(
            query_param("code=abc%2B1&state=x", "code").as_deref(),
            Some("abc+1")
        );
        assert_eq!(query_param("code=abc&x=1", "code").as_deref(), Some("abc"));
        assert!(query_param("state=x", "code").is_none());
    }

    #[test]
    fn 续期响应缺refresh_token时沿用旧值() {
        let resp = json!({
            "credentials": {
                "access_key_id": "AK",
                "secret_access_key": "SK",
                "security_token": "TOKEN",
                "expiration": "2026-11-28T14:30:00.000Z"
            }
        });
        let (_, _, _, refresh, _) = parse_token_fields(&resp, Some("old-rt")).unwrap();
        assert_eq!(refresh, "old-rt");
    }

    fn switch_cred(client_id: &str) -> Value {
        let (private, public) = sample_dpop_jwks();
        json!({
            "source": "browser",
            "user_id": "u1",
            "user_name": "码道用户",
            "domain_id": "d1",
            "access_key": "AK",
            "secret_key": "SK",
            "security_token": "TOKEN",
            "expires_at_ms": 1796026699394i64,
            "refresh_token": "RT",
            "client_id": client_id,
            "code_verifier": "VERIFIER",
            "dpop_private_jwk": private,
            "dpop_public_jwk": public,
        })
    }

    #[test]
    fn 切号登录态包含完整会话与pkce材料() {
        let cred = switch_cred(BROWSER_CLIENT_ID);
        let template = json!({ "session": { "stationType": "HC" } });
        let payload = switch_login_payload(&cred, &template).unwrap();

        assert_eq!(payload["session"]["userId"], "u1");
        assert_eq!(payload["session"]["userName"], "码道用户");
        assert_eq!(payload["session"]["clientId"], BROWSER_CLIENT_ID);
        assert_eq!(payload["session"]["stationType"], "HC");
        assert_eq!(payload["session"]["expiresAt"], 1796026699394i64);
        assert_eq!(payload["loginContext"]["pkcePair"]["codeVerifier"], "VERIFIER");
        assert_eq!(
            payload["loginContext"]["pkcePair"]["codeChallenge"],
            URL_SAFE_NO_PAD.encode(Sha256::digest(b"VERIFIER"))
        );
        // 客户端把两个 JWK 都存成 JSON 字符串
        assert!(payload["loginContext"]["dpopKeyPair"]["privateKey"].is_string());
        assert!(payload["loginContext"]["dpopKeyPair"]["publicKey"].is_string());
        let private: Value = serde_json::from_str(
            payload["loginContext"]["dpopKeyPair"]["privateKey"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert!(private["d"].is_string());
    }

    #[test]
    fn 旧版agent授权凭据不允许切号() {
        let err = validate_switch_credential(&switch_cred("codearts-agent")).unwrap_err();
        assert!(err.to_string().contains("重新点「添加账号」"));

        let mut missing = switch_cred(BROWSER_CLIENT_ID);
        missing["code_verifier"] = json!("");
        assert!(validate_switch_credential(&missing).is_err());
    }
}
