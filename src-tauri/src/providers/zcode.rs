//! ZCode（Z.ai / 智谱）适配器。
//!
//! 产品标识：`zcode`，数据目录 `~/.zcode`，客户端 `ZCode.exe`。
//!
//! 协议（已实测）：
//!   * 登录态：`~/.zcode/v2/credentials.json` 里的 `zcodejwttoken`。
//!     3.18 起通常通过 Windows 凭据管理器读取 AES 密钥，旧版使用 `enc:v1`；
//!   * 设备标识：`~/.zcode/v2/onboarding-record.json`（**明文**），含
//!     `deviceMid` 和 `decisions[].userId`；
//!   * 余额：`GET https://zcode.z.ai/api/v1/zcode-plan/billing/balance`
//!     （只读，返回 `data.plans[]` 套餐 + `data.balances[]` 额度桶）。
//!
//! **鉴权方式**：请求头带 `authorization: Bearer <jwt>` + `x-device-mid` +
//! `x-zcode-app-version` 等（照抄官方客户端，见 dsh-zcode-free 的逆向）。
//!
//! **重要**：ZCode 的每日额度（3 亿 GLM-5.3-Flash Token）**只能在官方客户端
//! 领取** —— 领取接口要过阿里云验证码，第三方无法自动完成。所以本适配器
//! **只做「余额展示 + 领取提示」**，`supports_claim()` 返回 `false`，
//! 调度器和「一键全部签到」都不会调用 `claim()`。

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64URL;
use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::cell::OnceCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::core::provider::{
    Account, AccountProfile, CheckinStatus, ClaimMode, ClaimOutcome, ClaimState, CreditGroup,
    CreditItem, Provider, Quota, CREDIT_KIND_PLAN_BASE,
};

const BASE: &str = "https://zcode.z.ai";
const BALANCE_PATH: &str = "/api/v1/zcode-plan/billing/balance";
/// 官方客户端版本号。上游可能按它做兼容判断，客户端大版本升级后需要同步。
const APP_VERSION: &str = "4.0.0";
/// `credentials.json` 里 JWT 所在的键（ZCode 自己的命名）。
const JWT_KEY: &str = "zcodejwttoken";
const ACTIVE_PROVIDER_KEY: &str = "oauth:active_provider";
const CREDENTIALS_REL: &str = ".zcode/v2/credentials.json";
const ONBOARDING_REL: &str = ".zcode/v2/onboarding-record.json";
const ENC_PREFIX: &str = "enc:v1:";
const SYSTEM_PREFIX: &str = "enc:v2:";
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;
/// `marketing/touch` 的 `seq` 是客户端的递增查询序号，服务端不校验连续性，进程内自增即可。
static MARKETING_SEQ: AtomicU64 = AtomicU64::new(1);

// ---------------------------------------------------------------------------
// 本机登录态读取 + 解密
// ---------------------------------------------------------------------------

fn credentials_path() -> Option<std::path::PathBuf> {
    dirs::home_dir().map(|h| h.join(CREDENTIALS_REL))
}

fn onboarding_path() -> Option<std::path::PathBuf> {
    dirs::home_dir().map(|h| h.join(ONBOARDING_REL))
}

/// 候选 seed，按优先级排列。
///
/// ZCode 桌面端用 `zcode-credential-fallback:<platform>:<homedir>:<username>`
/// 当 AES 密钥的 seed（见 dsh-zcode-free 的逆向）。两个坑：
///   * `os.platform()` 在 Windows 上是 `win32`，而 Rust 的
///     `std::env::consts::OS` 是 `windows`，需要映射；
///   * `os.homedir()` 与 `dirs::home_dir()` 理论上都是 `C:\Users\<name>`，
///     但保险起见再补一个正斜杠变体。
fn candidate_seeds() -> Vec<String> {
    let mut seeds = Vec::new();
    if let Ok(s) = std::env::var("ZCODE_CREDENTIAL_SECRET") {
        if !s.trim().is_empty() {
            seeds.push(s);
        }
    }
    let username = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "unknown".to_string());
    let home = dirs::home_dir()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "unknown".to_string());
    let platform = match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        other => other,
    };
    seeds.push(format!(
        "zcode-credential-fallback:{platform}:{home}:{username}"
    ));
    let home_fwd = home.replace('\\', "/");
    if home_fwd != home {
        seeds.push(format!(
            "zcode-credential-fallback:{platform}:{home_fwd}:{username}"
        ));
    }
    seeds
}

fn decrypt_payload(key: &[u8], payload: &str) -> Option<String> {
    let mut parts = payload.split('.');
    let iv = B64URL.decode(parts.next()?).ok()?;
    let tag = B64URL.decode(parts.next()?).ok()?;
    let mut ct = B64URL.decode(parts.next()?).ok()?;
    if parts.next().is_some() || iv.len() != NONCE_LEN || tag.len() != TAG_LEN {
        return None;
    }
    let cipher = Aes256Gcm::new_from_slice(key).ok()?;
    ct.extend_from_slice(&tag);
    let plain = cipher
        .decrypt(Nonce::from_slice(&iv), Payload::from(ct.as_slice()))
        .ok()?;
    String::from_utf8(plain).ok()
}

fn decrypt_with_seed(seed: &str, encoded: &str) -> Option<String> {
    decrypt_payload(
        &Sha256::digest(seed.as_bytes()),
        encoded.strip_prefix(ENC_PREFIX)?,
    )
}

fn decrypt_system_payload(key: &[u8; 32], envelope: &str) -> Option<String> {
    let (fingerprint, payload) = envelope.split_once(':')?;
    if fingerprint != &format!("{:x}", Sha256::digest(key))[..24] {
        return None;
    }
    decrypt_payload(key, payload)
}

#[cfg(windows)]
fn read_system_key(path: &Path) -> Option<[u8; 32]> {
    use windows_sys::Win32::Security::Credentials::{CredFree, CredReadW, CRED_TYPE_GENERIC};

    // ZCode 用 path.resolve 后的路径派生账号名，keyring 在 Windows 上使用「账号.服务」。
    let path = path.to_str()?.replace('/', "\\");
    let account = Sha256::digest(path.as_bytes());
    let target: Vec<u16> = format!("{account:x}.ZCode Credential Encryption")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut credential = std::ptr::null_mut();
    // CredReadW 成功时返回由 CredFree 释放的结构。keyring 用 UTF-16LE 写入 43 字符的 base64url 密钥。
    unsafe {
        if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) == 0 {
            return None;
        }
        let entry = &*credential;
        let key = if entry.CredentialBlobSize == 86 && !entry.CredentialBlob.is_null() {
            let blob = std::slice::from_raw_parts(entry.CredentialBlob, 86);
            let encoded: Vec<u16> = blob
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect();
            String::from_utf16(&encoded)
                .ok()
                .and_then(|encoded| B64URL.decode(encoded).ok())
                .and_then(|key| key.try_into().ok())
        } else {
            None
        };
        CredFree(credential.cast());
        key
    }
}

/// macOS：密钥在登录钥匙串里，服务名 `ZCode Credential Encryption`，
/// 账号是 `credentials.json` **绝对路径**的 sha256（实测与客户端写入一致）。
/// 首次读取会弹一次系统授权框。
#[cfg(target_os = "macos")]
fn read_system_key(path: &Path) -> Option<[u8; 32]> {
    let account = format!("{:x}", Sha256::digest(path.to_str()?.as_bytes()));
    let encoded = crate::core::platform::safe_storage::keychain_password(
        "ZCode Credential Encryption",
        Some(&account),
    )?;
    B64URL.decode(encoded.trim()).ok()?.try_into().ok()
}

#[cfg(not(any(windows, target_os = "macos")))]
fn read_system_key(_path: &Path) -> Option<[u8; 32]> {
    None
}

fn read_managed_secret(path: &Path) -> Option<String> {
    let explicit_secret = std::env::var("ZCODE_CREDENTIAL_SECRET")
        .ok()
        .filter(|s| !s.is_empty());
    let explicit_file = std::env::var_os("ZCODE_CREDENTIAL_SECRET_FILE").filter(|p| !p.is_empty());
    if explicit_secret.is_some() {
        return if explicit_file.is_none() {
            explicit_secret
        } else {
            None
        };
    }
    let secret_path = explicit_file
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| path.with_file_name("credential-secret"));
    let metadata = std::fs::metadata(&secret_path).ok()?;
    if !metadata.is_file() || !(32..=4096).contains(&metadata.len()) {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if explicit_file.is_none() && metadata.permissions().mode() & 0o077 != 0 {
            return None;
        }
    }
    let value = std::fs::read_to_string(secret_path).ok()?;
    (32..=4096).contains(&value.len()).then_some(value)
}

struct LocalCredentials {
    path: PathBuf,
    fields: serde_json::Map<String, Value>,
    system_key: OnceCell<Option<[u8; 32]>>,
    managed_key: OnceCell<Option<[u8; 32]>>,
}

impl LocalCredentials {
    fn read() -> Result<Option<Self>> {
        let Some(path) = credentials_path() else {
            return Ok(None);
        };
        let raw = match std::fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(anyhow!("无法读取本机 ZCode 登录凭据文件")),
        };
        let fields =
            serde_json::from_str(&raw).map_err(|_| anyhow!("本机 ZCode 登录凭据文件格式异常"))?;
        Ok(Some(Self {
            path,
            fields,
            system_key: OnceCell::new(),
            managed_key: OnceCell::new(),
        }))
    }

    fn decrypt(&self, encoded: &str) -> Option<String> {
        if let Some(body) = encoded.strip_prefix(SYSTEM_PREFIX) {
            let (source, envelope) = body.split_once(':')?;
            let key = match source {
                "os" => self.system_key.get_or_init(|| read_system_key(&self.path)),
                "env" => self.managed_key.get_or_init(|| {
                    read_managed_secret(&self.path)
                        .map(|secret| Sha256::digest(secret.as_bytes()).into())
                }),
                _ => return None,
            };
            return decrypt_system_payload(key.as_ref()?, envelope);
        }
        candidate_seeds()
            .iter()
            .find_map(|seed| decrypt_with_seed(seed, encoded))
    }

    fn jwt(&self) -> Result<Option<String>> {
        let candidates = self.fields.iter().filter_map(|(key, value)| {
            let lower = key.to_ascii_lowercase();
            (key != JWT_KEY && lower.contains("zcode") && lower.contains("jwt"))
                .then_some(value)
                .and_then(Value::as_str)
        });
        let mut found = false;
        for token in self
            .fields
            .get(JWT_KEY)
            .and_then(Value::as_str)
            .into_iter()
            .chain(candidates)
        {
            found = true;
            if let Some(jwt) = self.decrypt(token) {
                if jwt.split('.').count() == 3 && jwt.split('.').all(|part| !part.is_empty()) {
                    return Ok(Some(jwt));
                }
            }
        }
        if found {
            return Err(anyhow!(
                "无法解密本机 ZCode 登录凭据：{}",
                system_key_hint()
            ));
        }
        Ok(None)
    }
}

/// 解不开系统密钥时的提示（两个平台的原因不一样，别把 Windows 的说法搬到 mac）。
fn system_key_hint() -> &'static str {
    #[cfg(windows)]
    {
        "请使用同一个 Windows 用户打开 ZCode，确认已登录后再导入"
    }
    #[cfg(target_os = "macos")]
    {
        "请在系统弹窗中允许访问「ZCode Credential Encryption」钥匙串条目，或在 ZCode 里重新登录一次"
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        "当前平台暂不支持读取系统凭据，请在 ZCode 里登录后重试"
    }
}

/// 每次查询实时读取，客户端会自行续期。
fn read_jwt() -> Result<String> {
    let jwt = match LocalCredentials::read()? {
        Some(credentials) => credentials.jwt()?,
        None => None,
    };
    jwt.ok_or_else(|| anyhow!("未找到 ZCode 登录态：请先在本机登录 ZCode 客户端"))
}

fn read_onboarding() -> Option<Value> {
    let path = onboarding_path()?;
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

/// 往 HeaderMap 里塞一个头；名字/值不合法就跳过（不 panic）。
fn set_header(map: &mut reqwest::header::HeaderMap, name: &str, value: &str) {
    if let (Ok(n), Ok(v)) = (
        reqwest::header::HeaderName::from_bytes(name.as_bytes()),
        reqwest::header::HeaderValue::from_str(value),
    ) {
        map.insert(n, v);
    }
}

fn read_device_mid() -> Option<String> {
    let json = read_onboarding()?;
    json["deviceMid"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

/// `billing/preview` 只认四段版本号：传 `4.0.0` 会返回 `{"code":0}` 且**没有 data**，
/// 看起来像「没有可领套餐」，其实是被服务端当成无效版本直接忽略了。
/// 第四段今天不影响结果（`4.0.0.0` 与 `4.0.0.10870` 一致），补 0 即可。
fn preview_app_version() -> String {
    format!("{APP_VERSION}.0")
}

/// 照抄官方客户端的请求头（`buildZCodeSourceHeadersFromContext`）。
///
/// 设备号、时区都在里面：服务端会拿它们做活动资格判断，缺了可能直接返回空数据。
fn client_headers(jwt: &str) -> reqwest::header::HeaderMap {
    let mut headers = reqwest::header::HeaderMap::new();
    let tz = crate::core::tz::iana_timezone();
    let device_mid = read_device_mid().unwrap_or_default();
    set_header(&mut headers, "content-type", "application/json");
    set_header(&mut headers, "accept", "application/json");
    set_header(&mut headers, "anthropic-version", "2023-06-01");
    set_header(&mut headers, "user-agent", &format!("ZCode/{APP_VERSION}"));
    set_header(&mut headers, "x-title", &format!("Z Code@{APP_VERSION}"));
    set_header(&mut headers, "x-zcode-app-version", APP_VERSION);
    set_header(&mut headers, "x-release-channel", "stable");
    set_header(&mut headers, "x-client-language", "zh-CN");
    set_header(&mut headers, "x-client-timezone", &tz);
    set_header(&mut headers, "x-device-mid", &device_mid);
    set_header(&mut headers, "x-platform", "win32");
    set_header(&mut headers, "x-os-category", "windows");
    set_header(&mut headers, "http-referer", "https://zcode.z.ai/");
    set_header(&mut headers, "authorization", &format!("Bearer {jwt}"));
    headers
}

/// 从 jwt payload 里取账号 id（只认 token 自己，不兜底本机文件）。
pub fn jwt_user_id(jwt: &str) -> Option<String> {
    let payload = jwt.split('.').nth(1)?;
    let bytes = B64URL.decode(payload).ok()?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    for k in ["user_id", "sub", "userId", "uid"] {
        if let Some(s) = v[k].as_str() {
            if !s.is_empty() {
                return Some(s.to_string());
            }
        }
    }
    None
}

/// 账号 id：先解 JWT payload（切号后 `onboarding-record.json` 可能还留着上一个
/// 账号的 userId，先信它会认错人），再兜底看 onboarding。
fn read_user_id(jwt: &str) -> Option<String> {
    if let Some(id) = jwt_user_id(jwt) {
        return Some(id);
    }
    let json = read_onboarding()?;
    json["decisions"][0]["userId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

struct ZcodeOAuthBundle {
    provider: String,
    access_token: String,
    refresh_token: Option<String>,
    email: Option<String>,
    display_name: Option<String>,
}

fn normalize_raw_oauth_provider(raw: &str) -> Option<String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "zai" => Some("zai".to_string()),
        "zai_cn" => Some("zai_cn".to_string()),
        "bigmodel" => Some("bigmodel".to_string()),
        _ => None,
    }
}

/// 映射成 Cockpit Tools `ZcodeAccount.provider` 接受的口径（目前仅认 `zai` / `bigmodel`）。
fn cockpit_oauth_provider(raw: &str) -> &'static str {
    if raw.eq_ignore_ascii_case("bigmodel") {
        "bigmodel"
    } else {
        "zai"
    }
}

fn user_info_display_name(info: &Value) -> Option<String> {
    for key in [
        "displayName",
        "nickname",
        "nickName",
        "name",
        "username",
        "userName",
        "customerName",
        "login",
        "email",
    ] {
        if let Some(n) = info[key].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            return Some(n.to_string());
        }
    }
    None
}

impl LocalCredentials {
    fn decrypt_field(&self, key: &str) -> Option<String> {
        let raw = self.fields.get(key).and_then(Value::as_str)?;
        let plain = self.decrypt(raw)?;
        let trimmed = plain.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    }

    /// 读取 ZCode 客户端的 OAuth 凭据（供 Cockpit Tools 双向迁移使用；缺失不影响 CheckinBox 余额查询）。
    ///
    /// 实测 ZCode 4.x CN 版 `oauth:active_provider` 为 `zai_cn`，对应键名 `oauth:zai_cn:access_token`；
    /// 同时兼容 `zai` 与 `bigmodel`。
    fn oauth_bundle(&self) -> Option<ZcodeOAuthBundle> {
        let raw_provider = self
            .decrypt_field(ACTIVE_PROVIDER_KEY)
            .and_then(|v| normalize_raw_oauth_provider(&v))
            .filter(|p| {
                self.fields
                    .contains_key(&format!("oauth:{p}:access_token"))
            })
            .or_else(|| {
                ["zai_cn", "bigmodel", "zai"]
                    .into_iter()
                    .find_map(|candidate| {
                        self.fields
                            .contains_key(&format!("oauth:{candidate}:access_token"))
                            .then(|| candidate.to_string())
                    })
            })?;
        let access_token = self.decrypt_field(&format!("oauth:{raw_provider}:access_token"))?;
        let refresh_token = self.decrypt_field(&format!("oauth:{raw_provider}:refresh_token"));
        let user_info = self
            .decrypt_field(&format!("oauth:{raw_provider}:user_info"))
            .and_then(|plain| serde_json::from_str::<Value>(&plain).ok());
        let email = user_info.as_ref().and_then(|info| {
            info["email"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        });
        let display_name = user_info.as_ref().and_then(user_info_display_name);
        Some(ZcodeOAuthBundle {
            provider: cockpit_oauth_provider(&raw_provider).to_string(),
            access_token,
            refresh_token,
            email,
            display_name,
        })
    }
}

/// 账号昵称：优先读取当前活跃 OAuth provider 的用户资料，再兜底扫描其他 `user_info`。
fn read_user_name(credentials: &LocalCredentials) -> Option<String> {
    if let Some(name) = credentials
        .oauth_bundle()
        .and_then(|bundle| bundle.display_name)
    {
        return Some(name);
    }
    for (k, v) in &credentials.fields {
        if !k.contains("user_info") {
            continue;
        }
        let Some(s) = v.as_str() else { continue };
        let Some(plain) = credentials.decrypt(s) else {
            continue;
        };
        let Ok(info) = serde_json::from_str::<Value>(&plain) else {
            continue;
        };
        if let Some(name) = user_info_display_name(&info) {
            return Some(name);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 展示用格式化
// ---------------------------------------------------------------------------

/// Token 数缩写：300000000 → `3.00亿`，12345 → `1.2万`。
fn fmt_units(n: f64) -> String {
    if n >= 100_000_000.0 {
        format!("{:.2}亿", n / 100_000_000.0)
    } else if n >= 10_000.0 {
        format!("{:.1}万", n / 10_000.0)
    } else {
        format!("{:.0}", n)
    }
}

fn fmt_ts(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

/// 秒 / 毫秒时间戳统一成毫秒。
fn to_ms(ts: i64) -> i64 {
    if ts > 1_000_000_000_000 {
        ts
    } else {
        ts * 1000
    }
}

// ---------------------------------------------------------------------------
// 响应解析（纯函数，便于测试）
// ---------------------------------------------------------------------------

/// 当前生效的套餐：`status == active` 且还没过期。
fn active_plan<'a>(data: &'a Value, now: i64) -> Option<&'a Value> {
    data["plans"].as_array()?.iter().find(|p| {
        p["status"].as_str() == Some("active") && p["ends_at"].as_i64().unwrap_or(0) > now
    })
}

fn plan_name(p: &Value) -> String {
    p["name"].as_str().unwrap_or("ZCode 套餐").to_string()
}

/// 套餐模型名。一个套餐可能挂多个模型（Start Plan 是 GLM-5.4 + GLM-5.3-Flash），
/// 用 ` + ` 连起来，别只报第一个。
fn plan_model(p: &Value) -> String {
    let mut names: Vec<String> = Vec::new();
    for e in p["entitlements"].as_array().into_iter().flatten() {
        if let Some(name) = e["show_name"].as_str() {
            if !name.is_empty() && !names.iter().any(|n| n == name) {
                names.push(name.to_string());
            }
        }
    }
    if names.is_empty() {
        "GLM-5.3-Flash".to_string()
    } else {
        names.join(" + ")
    }
}

/// 取套餐首个 entitlement 的发放额度与生效时刻。
fn plan_grant(p: &Value) -> (i64, i64) {
    let e = &p["entitlements"][0];
    (
        e["grant_units"].as_i64().unwrap_or(0),
        e["effective_at"].as_i64().unwrap_or(0),
    )
}

/// 今日领取状态：有生效套餐 = 已领取，否则待领取。
fn parse_status(data: &Value, now: i64) -> CheckinStatus {
    if let Some(p) = active_plan(data, now) {
        CheckinStatus {
            state: ClaimState::Claimed,
            points: 0,
            streak_days: 0,
            message: format!("已领取 {} · {}", plan_name(p), plan_model(p)),
            day_index: None,
            bonus_points: 0,
            days: Vec::new(),
        }
    } else {
        // 没有生效套餐 ≠ 今天可领：preview 才是「现在能不能领」的唯一依据。
        // 这里如实给「暂无可领」，否则 ZCode 会一直挂着「待领取」徽标。
        CheckinStatus {
            state: ClaimState::NotAvailable,
            points: 0,
            streak_days: 0,
            message: "当前无生效中的套餐 · 每日额度需在 ZCode 客户端领取".to_string(),
            day_index: None,
            bonus_points: 0,
            days: Vec::new(),
        }
    }
}

/// 「现在能领」的套餐（来自 `billing/preview`）。
///
/// preview = 可领取，balance = 已生效 —— 两个接口分工不同，
/// 判断「今天要不要提醒」必须用 preview。
fn parse_claimable(data: &Value) -> Option<CheckinStatus> {
    let p = data["plans"].as_array()?.first()?;
    let (grant, _) = plan_grant(p);
    Some(CheckinStatus {
        state: ClaimState::Claimable,
        points: 0,
        streak_days: 0,
        message: format!(
            "可领取 {} · {} {}，点「打开 ZCode 领取」",
            plan_name(p),
            plan_model(p),
            fmt_units(grant as f64)
        ),
        day_index: None,
        bonus_points: 0,
        days: Vec::new(),
    })
}

/// 营销位里的可领取套餐（WEEKEND BUILD 这类限时活动走 `marketing/touch`，
/// **不进 billing/preview**，这是之前探测不到周末福利的原因）。
///
/// 返回 `(plan_id, 状态)`；只认带 `claim_zcode_plan` 按钮的 banner / popup。
fn parse_marketing_claimable(data: &Value) -> Option<(String, CheckinStatus)> {
    for delivery in data["deliveries"].as_array()?.iter() {
        for slot in ["banner", "popup"] {
            let plan = &delivery[slot]["background"]["args"]["zcode_plan"];
            if plan.is_null() {
                continue;
            }
            let plan_id = plan["plan_id"].as_str().unwrap_or("").trim().to_string();
            if plan_id.is_empty() {
                continue;
            }
            let name = plan["name"].as_str().unwrap_or("ZCode 活动套餐");
            let ent = &plan["entitlements"][0];
            let model = ent["show_name"].as_str().unwrap_or("GLM");
            let grant = ent["grant_units"].as_i64().unwrap_or(0);
            return Some((
                plan_id,
                CheckinStatus {
                    state: ClaimState::Claimable,
                    points: 0,
                    streak_days: 0,
                    message: format!(
                        "可领取 {} · {} {}，点「打开 ZCode 领取」",
                        name,
                        model,
                        fmt_units(grant as f64)
                    ),
                    day_index: None,
                    bonus_points: 0,
                    days: Vec::new(),
                },
            ));
        }
    }
    None
}

/// 已生效套餐的 plan_id 集合（用来交叉验证营销位是不是「已经领过但没上报动作」）。
fn active_plan_ids(data: &Value, now: i64) -> Vec<String> {
    data["plans"]
        .as_array()
        .map(|plans| {
            plans
                .iter()
                .filter(|p| {
                    p["status"].as_str() == Some("active")
                        && p["ends_at"].as_i64().unwrap_or(0) > now
                })
                .filter_map(|p| p["plan_id"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// 余额：优先用 `balances[]` 的实时桶；没有桶但有生效套餐时展示发放额度。
fn parse_quota(data: &Value, now: i64) -> Quota {
    let buckets = data["balances"].as_array().cloned().unwrap_or_default();

    if let Some(p) = active_plan(data, now) {
        let (grant, effective) = plan_grant(p);
        if buckets.is_empty() {
            // 已领取但还没产生桶（没到生效时刻，或还没消耗）
            let raw_name = plan_name(p);
            let display_name = if raw_name.trim().is_empty() {
                "已领取额度".to_string()
            } else {
                raw_name.clone()
            };
            let expire_at_ms = to_ms(p["ends_at"].as_i64().unwrap_or(0));
            let credit_groups = if grant > 0 {
                vec![CreditGroup {
                    kind: CREDIT_KIND_PLAN_BASE.to_string(),
                    name: display_name.clone(),
                    total: grant as f64,
                    used: 0.0,
                    remaining: grant as f64,
                    count: 1,
                    time_ms: expire_at_ms,
                    uses_expiry: expire_at_ms > 0,
                }]
            } else {
                Vec::new()
            };
            return Quota {
                total_granted: grant as f64,
                total_consumed: 0.0,
                total_remaining: grant as f64,
                items: vec![CreditItem {
                    credit_type: CREDIT_KIND_PLAN_BASE.to_string(),
                    granted: grant as f64,
                    consumed: 0.0,
                    remaining: grant as f64,
                    granted_at_ms: 0,
                    expire_at_ms,
                    package_name: display_name,
                    refresh_at_ms: 0,
                }],
                message: format!("已领取 {}，{} 生效", raw_name, fmt_ts(to_ms(effective))),
                expiring_amount: 0.0,
                refresh_at_ms: 0,
                credit_groups,
            };
        }
    }

    if buckets.is_empty() {
        return Quota::empty("暂无生效中的 ZCode 套餐，可打开客户端领取每日额度");
    }

    let mut items = Vec::new();
    let mut credit_groups = Vec::new();
    let mut granted_sum = 0.0;
    let mut used_sum = 0.0;
    let mut remaining_sum = 0.0;
    let mut labels: Vec<String> = Vec::new();
    for (idx, b) in buckets.iter().enumerate() {
        let granted = b["total_units"].as_f64().unwrap_or(0.0);
        let used = b["used_units"].as_f64().unwrap_or(0.0);
        let remaining = b["remaining_units"]
            .as_f64()
            .or_else(|| b["available_units"].as_f64())
            .unwrap_or(0.0);
        let raw_name = b["show_name"].as_str().unwrap_or("").trim();
        let display_name = if raw_name.is_empty() {
            format!("模型额度 {}", idx + 1)
        } else {
            raw_name.to_string()
        };
        if !raw_name.is_empty() && !labels.contains(&display_name) {
            labels.push(display_name.clone());
        }
        let kind = format!("model_{idx}");
        let expire_at_ms = to_ms(
            b["period_end"]
                .as_i64()
                .or_else(|| b["expires_at"].as_i64())
                .unwrap_or(0),
        );
        items.push(CreditItem {
            credit_type: kind.clone(),
            granted,
            consumed: used,
            remaining,
            granted_at_ms: to_ms(b["period_start"].as_i64().unwrap_or(0)),
            expire_at_ms,
            package_name: display_name.clone(),
            refresh_at_ms: 0,
        });
        if granted > 0.0 || used > 0.0 || remaining > 0.0 {
            credit_groups.push(CreditGroup {
                kind,
                name: display_name,
                total: granted,
                used,
                remaining,
                count: 1,
                time_ms: expire_at_ms,
                uses_expiry: expire_at_ms > 0,
            });
        }
        granted_sum += granted;
        used_sum += used;
        remaining_sum += remaining;
    }

    Quota {
        total_granted: granted_sum,
        total_consumed: used_sum,
        total_remaining: remaining_sum,
        items,
        message: format!(
            "{} 剩余 {} / 共 {}",
            if labels.is_empty() {
                "ZCode 额度".to_string()
            } else {
                labels.join(" + ")
            },
            fmt_units(remaining_sum),
            fmt_units(granted_sum)
        ),
        expiring_amount: 0.0,
        refresh_at_ms: 0,
        credit_groups,
    }
}

// ---------------------------------------------------------------------------
// Provider
// ---------------------------------------------------------------------------

pub struct ZcodeProvider {
    http: reqwest::Client,
}

impl ZcodeProvider {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .user_agent(format!("ZCode/{APP_VERSION}"))
            .build()
            .unwrap_or_default();
        Self { http }
    }

    /// 拉一次余额。只读接口，不需要验证码。
    async fn fetch_balance(&self, jwt: &str) -> Result<Value> {
        let headers = client_headers(jwt);

        let resp = self
            .http
            .get(format!("{BASE}{BALANCE_PATH}"))
            .headers(headers)
            .send()
            .await?;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);

        if !status.is_success() {
            let code = body["code"].as_i64().unwrap_or(0);
            if status.as_u16() == 401 || code == 4001 {
                return Err(anyhow!("ZCode 登录态已过期，请打开 ZCode 客户端重新登录"));
            }
            return Err(anyhow!(
                "ZCode 余额接口返回 HTTP {}：{}",
                status.as_u16(),
                body["msg"].as_str().unwrap_or("")
            ));
        }
        if body["code"].as_i64().unwrap_or(-1) != 0 {
            return Err(anyhow!(
                "ZCode 余额接口返回 {}：{}",
                body["code"],
                body["msg"].as_str().unwrap_or("")
            ));
        }
        Ok(body)
    }

    /// 拉一次「可领取」预览。
    ///
    /// 和 `fetch_balance` 的分工：**balance = 已生效的套餐**，
    /// **preview = 现在能领的套餐**（官方 `getManualClaimPlanPreviews`）。
    async fn fetch_preview(&self, jwt: &str) -> Result<Value> {
        let headers = client_headers(jwt);

        let url = format!(
            "{BASE}/api/v1/zcode-plan/billing/preview?app_version={}&platform=win32",
            preview_app_version()
        );
        let resp = self.http.get(url).headers(headers).send().await?;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            let code = body["code"].as_i64().unwrap_or(0);
            if status.as_u16() == 401 || code == 4001 {
                return Err(anyhow!("ZCode 登录态已过期，请打开 ZCode 客户端重新登录"));
            }
            return Err(anyhow!(
                "ZCode 预览接口返回 HTTP {}：{}",
                status.as_u16(),
                body["msg"].as_str().unwrap_or("")
            ));
        }
        if body["code"].as_i64().unwrap_or(-1) != 0 {
            return Err(anyhow!(
                "ZCode 预览接口返回 {}：{}",
                body["code"],
                body["msg"].as_str().unwrap_or("")
            ));
        }
        Ok(body)
    }

    /// 拉一次营销位（客户端首页活动横幅用的接口）。
    ///
    /// 限时活动（如 WEEKEND BUILD 周末福利）**只在这里下发**，
    /// `billing/preview` 看不到 —— 之前「客户端有横幅、工具探测不到」就是这个原因。
    async fn fetch_marketing(&self, jwt: &str) -> Result<Value> {
        let headers = client_headers(jwt);
        let seq = MARKETING_SEQ.fetch_add(1, Ordering::Relaxed);
        let resp = self
            .http
            .get(format!("{BASE}/api/v1/marketing/touch?seq={seq}"))
            .headers(headers)
            .send()
            .await?;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        if !status.is_success() || body["code"].as_i64().unwrap_or(-1) != 0 {
            return Err(anyhow!(
                "ZCode 营销位接口返回 HTTP {}：{}",
                status.as_u16(),
                body["msg"].as_str().unwrap_or("")
            ));
        }
        Ok(body)
    }
}

/// 本机客户端当前登录的账号（只读，给「客户端当前登录」展示用）。
pub fn local_login() -> Result<Option<(String, String)>> {
    let Some(credentials) = LocalCredentials::read()? else {
        return Ok(None);
    };
    let Some(jwt) = credentials.jwt()? else {
        return Ok(None);
    };
    let id = read_user_id(&jwt).unwrap_or_else(|| "zcode".to_string());
    let name = read_user_name(&credentials).unwrap_or_else(|| "ZCode 账号".to_string());
    Ok(Some((id, name)))
}

/// 账号池里的 jwt 优先：多账号并行查额度靠它，跟客户端当前登录的是谁无关。
/// 池里没存 jwt（旧版本导入的账号）才退回本机登录态。
fn account_jwt(cred: &Value) -> Result<String> {
    if let Some(jwt) = cred["jwt"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Ok(jwt.to_string());
    }
    read_jwt()
}

#[async_trait]
impl Provider for ZcodeProvider {
    fn id(&self) -> &'static str {
        "zcode"
    }

    fn display_name(&self) -> &'static str {
        "ZCode"
    }

    fn accent(&self) -> &'static str {
        "#6E5BFF"
    }

    fn docs_url(&self) -> &'static str {
        "https://zcode.z.ai"
    }

    /// ZCode 的每日额度只能走官方客户端的阿里云验证码领取，本工具不代领。
    fn claim_mode(&self) -> ClaimMode {
        ClaimMode::Manual
    }

    async fn discover(&self) -> Result<Vec<(Account, Value)>> {
        let Some(credentials) = LocalCredentials::read()? else {
            return Ok(Vec::new());
        };
        let Some(jwt) = credentials.jwt()? else {
            return Ok(Vec::new());
        };
        let oauth = credentials.oauth_bundle();
        let user_id = read_user_id(&jwt).unwrap_or_else(|| "zcode".to_string());
        let name = oauth
            .as_ref()
            .and_then(|b| b.display_name.clone())
            .or_else(|| read_user_name(&credentials))
            .unwrap_or_else(|| "ZCode 账号".to_string());
        let account = Account {
            id: user_id.clone(),
            provider: "zcode".to_string(),
            label: name,
            created_at: chrono::Utc::now().timestamp(),
            last_used: None,
            origin: "本机 ZCode 登录态".to_string(),
        };
        let mut cred = json!({ "jwt": jwt, "user_id": user_id });
        if let Some(oauth) = oauth {
            cred["oauth_provider"] = json!(oauth.provider);
            cred["access_token"] = json!(oauth.access_token);
            if let Some(rt) = oauth.refresh_token {
                cred["refresh_token"] = json!(rt);
            }
            if let Some(email) = oauth.email {
                cred["email"] = json!(email);
            }
        }
        Ok(vec![(account, cred)])
    }

    async fn status(&self, _account: &Account, cred: &Value) -> Result<CheckinStatus> {
        let jwt = account_jwt(cred)?;
        let now = chrono::Utc::now().timestamp();
        // 限时活动（WEEKEND BUILD 等）只在营销位下发，billing/preview 是空的。
        // 营销位可能因为没人上报动作而继续下发，所以用 balance 交叉验证是否已经领过。
        if let Ok(body) = self.fetch_marketing(&jwt).await {
            if let Some((plan_id, s)) = parse_marketing_claimable(&body["data"]) {
                let claimed = self
                    .fetch_balance(&jwt)
                    .await
                    .ok()
                    .map(|b| active_plan_ids(&b["data"], now).contains(&plan_id))
                    .unwrap_or(false);
                if !claimed {
                    return Ok(s);
                }
            }
        }
        // 先看「现在能不能领」（preview）。官方客户端只查 balance，所以
        // 光看 balance 分不出「还没开放领取」和「已经领过了」。
        // preview 查询失败不致命：继续走 balance。
        if let Ok(body) = self.fetch_preview(&jwt).await {
            if let Some(s) = parse_claimable(&body["data"]) {
                return Ok(s);
            }
        }
        // 没有可领取的：再分「已领取（有生效套餐）」和「现在没得领」
        let body = self.fetch_balance(&jwt).await?;
        Ok(parse_status(&body["data"], now))
    }

    async fn claim(&self, _account: &Account, _cred: &Value) -> Result<ClaimOutcome> {
        // 不会被调用（supports_claim() == false），这里只是如实说明。
        Ok(ClaimOutcome::failed(
            "ZCode 需在官方客户端领取，本工具不提供自动领取",
        ))
    }

    async fn quota(&self, _account: &Account, cred: &Value) -> Result<Quota> {
        let jwt = account_jwt(cred)?;
        let body = self.fetch_balance(&jwt).await?;
        let now = chrono::Utc::now().timestamp();
        Ok(parse_quota(&body["data"], now))
    }

    async fn profile(&self, _account: &Account, cred: &Value) -> Result<Option<AccountProfile>> {
        // 本机昵称只属于**当前客户端登录**的那个账号；池里的旧账号去读会把
        // 当前账号的昵称写到它头上。
        let local_jwt = match read_jwt() {
            Ok(jwt) => jwt,
            Err(_) => return Ok(None),
        };
        let stored = cred["jwt"].as_str().unwrap_or("");
        if !stored.is_empty() && stored != local_jwt {
            return Ok(None);
        }
        let name = LocalCredentials::read()?.as_ref().and_then(read_user_name);
        Ok(name.map(|name| AccountProfile {
            name: Some(name),
            ..Default::default()
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 本机日志里的真实 payload（zcode-v3-start-plan-1027），时间戳调成未来。
    fn sample_data() -> Value {
        serde_json::json!({
          "plans": [{
            "user_plan_id": "upl_demo",
            "plan_id": "zcode-v3-start-plan-1027",
            "name": "ZCODE GLOBAL BUILD",
            "status": "active",
            "starts_at": 1793100812,
            "ends_at": 4102444800i64,
            "entitlements": [{
              "show_name": "GLM-5.3-Flash",
              "grant_units": 300000000,
              "effective_at": 1793113200
            }]
          }],
          "balances": [{
            "show_name": "GLM-5.3-Flash",
            "total_units": 300000000,
            "used_units": 1109567,
            "remaining_units": 298890433,
            "period_start": 1793100812,
            "period_end": 4102444800i64,
            "expires_at": 4102444800i64
          }]
        })
    }

    #[test]
    fn 生效套餐判为已领取() {
        let s = parse_status(&sample_data(), 1793100900);
        assert_eq!(s.state, ClaimState::Claimed);
        assert!(s.message.contains("ZCODE GLOBAL BUILD"));
        assert!(s.message.contains("GLM-5.3-Flash"));
    }

    #[test]
    fn 套餐过期且无可领时判为暂无可领() {
        let s = parse_status(&sample_data(), 4102444900i64);
        assert_eq!(s.state, ClaimState::NotAvailable);
        assert!(s.message.contains("无生效中的套餐"));
    }

    #[test]
    fn 多模型套餐同时列出两个模型() {
        let data = serde_json::json!({
          "plans": [{
            "name": "ZCode Start Plan",
            "status": "active",
            "ends_at": 1796140799i64,
            "entitlements": [
              {"show_name": "GLM-5.4", "grant_units": 3000000, "effective_at": 0},
              {"show_name": "GLM-5.3-Flash", "grant_units": 5000000, "effective_at": 0}
            ]
          }],
          "balances": [
            {"show_name": "GLM-5.4", "total_units": 3000000, "used_units": 0,
             "remaining_units": 3000000, "period_start": 1795708800, "period_end": 1795795199},
            {"show_name": "GLM-5.3-Flash", "total_units": 5000000, "used_units": 0,
             "remaining_units": 5000000, "period_start": 1795708800, "period_end": 1795795199}
          ]
        });
        let s = parse_status(&data, 1795793579);
        assert_eq!(s.state, ClaimState::Claimed);
        assert!(s.message.contains("ZCode Start Plan"));
        assert!(s.message.contains("GLM-5.4 + GLM-5.3-Flash"));

        let q = parse_quota(&data, 1795793579);
        assert_eq!(q.total_granted, 8_000_000.0);
        assert_eq!(q.total_remaining, 8_000_000.0);
        assert_eq!(q.items.len(), 2);
        assert_eq!(q.items[0].package_name, "GLM-5.4");
        assert_eq!(q.items[1].package_name, "GLM-5.3-Flash");
        assert!(q.message.contains("GLM-5.4 + GLM-5.3-Flash"));
        assert!(q.message.contains("800.0万"));
    }

    #[test]
    fn 余额映射到quota() {
        let q = parse_quota(&sample_data(), 1793100900);
        assert_eq!(q.total_granted, 300_000_000.0);
        assert_eq!(q.total_consumed, 1_109_567.0);
        assert_eq!(q.total_remaining, 298_890_433.0);
        assert_eq!(q.items.len(), 1);
        assert_eq!(q.items[0].expire_at_ms, 4_102_444_800_000);
        assert!(q.message.contains("2.99亿"));
    }

    #[test]
    fn 无套餐时余额为空并给出说明() {
        let q = parse_quota(&serde_json::json!({"plans": [], "balances": []}), 0);
        assert_eq!(q.total_remaining, 0.0);
        assert!(q.message.contains("暂无生效中"));
    }

    #[test]
    fn 可领取预览解析为待领取() {
        let data = serde_json::json!({
          "plans": [{
            "plan_id": "zcode-v3-start-plan-1104",
            "name": "ZCODE GLOBAL BUILD",
            "entitlements": [{
              "show_name": "GLM-5.3-Flash",
              "grant_units": 300000000,
              "effective_at": 4102444800i64
            }]
          }]
        });
        let s = parse_claimable(&data).expect("应解析出可领取");
        assert_eq!(s.state, ClaimState::Claimable);
        assert!(s.message.contains("可领取"));
        assert!(s.message.contains("3.00亿"));
    }

    #[test]
    fn 无可领取预览返回none() {
        assert!(parse_claimable(&serde_json::json!({"plans": []})).is_none());
        assert!(parse_claimable(&serde_json::json!({})).is_none());
    }

    #[test]
    fn 已领取未生效时展示发放额度() {
        let data = serde_json::json!({
          "plans": [{
            "name": "ZCODE GLOBAL BUILD",
            "status": "active",
            "ends_at": 4102444800i64,
            "entitlements": [{
              "show_name": "GLM-5.3-Flash",
              "grant_units": 300000000,
              "effective_at": 4102444800i64
            }]
          }],
          "balances": []
        });
        let q = parse_quota(&data, 1793100900);
        assert_eq!(q.total_remaining, 300_000_000.0);
        assert!(q.message.contains("生效"));
    }

    #[test]
    fn 解密往返() {
        let seed = "test-seed";
        let key = Sha256::digest(seed.as_bytes());
        let plain = "hello zcode";
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::getrandom(&mut nonce).unwrap();
        let cipher = Aes256Gcm::new_from_slice(&key).unwrap();
        let sealed = cipher
            .encrypt(Nonce::from_slice(&nonce), Payload::from(plain.as_bytes()))
            .unwrap();
        let (ct, tag) = sealed.split_at(sealed.len() - 16);
        let encoded = format!(
            "{ENC_PREFIX}{}.{}.{}",
            B64URL.encode(nonce),
            B64URL.encode(tag),
            B64URL.encode(ct)
        );
        assert_eq!(decrypt_with_seed(seed, &encoded).as_deref(), Some(plain));
        // 错 seed 解不开
        assert!(decrypt_with_seed("wrong-seed", &encoded).is_none());
    }

    #[test]
    fn 非enc前缀直接返回none() {
        assert!(decrypt_with_seed("s", "not-encrypted").is_none());
    }

    #[test]
    fn 新版系统凭据读取并校验密钥指纹和密文() {
        // 固定样例使用独立的 Node.js AES-256-GCM 生成，密钥为 32 个 0x01。
        let token = "enc:v2:os:72cd6e8422c407fb6d098690:AgICAgICAgICAgIC.ttiQg1lwrAQLH-t-Yc8AAg.ZrSqZy4yp9O0";
        let mut credentials = LocalCredentials {
            path: PathBuf::new(),
            fields: serde_json::Map::new(),
            system_key: OnceCell::from(Some([1; 32])),
            managed_key: OnceCell::new(),
        };
        credentials.fields.insert(JWT_KEY.into(), json!(token));
        assert_eq!(credentials.jwt().unwrap().as_deref(), Some("abc.def.g"));
        for invalid in [
            token.replacen("72cd6e", "82cd6e", 1),
            token.replacen("ttiQg1", "utiQg1", 1),
        ] {
            credentials.fields.insert(JWT_KEY.into(), json!(invalid));
            assert!(credentials.jwt().is_err());
        }
    }

    #[test]
    fn oauth_bundle能解出provider与令牌和邮箱() {
        let key = [7u8; 32];
        let fp = format!("{:x}", Sha256::digest(&key))[..24].to_string();
        let encrypt = |plain: &str| -> String {
            let mut nonce = [0u8; NONCE_LEN];
            getrandom::getrandom(&mut nonce).unwrap();
            let cipher = Aes256Gcm::new_from_slice(&key).unwrap();
            let sealed = cipher
                .encrypt(Nonce::from_slice(&nonce), Payload::from(plain.as_bytes()))
                .unwrap();
            let (ct, tag) = sealed.split_at(sealed.len() - 16);
            format!(
                "{SYSTEM_PREFIX}os:{fp}:{}.{}.{}",
                B64URL.encode(nonce),
                B64URL.encode(tag),
                B64URL.encode(ct)
            )
        };
        let mut fields = serde_json::Map::new();
        fields.insert(ACTIVE_PROVIDER_KEY.into(), json!(encrypt("bigmodel")));
        fields.insert("oauth:bigmodel:access_token".into(), json!(encrypt("at-bm")));
        fields.insert("oauth:bigmodel:refresh_token".into(), json!(encrypt("rt-bm")));
        fields.insert(
            "oauth:bigmodel:user_info".into(),
            json!(encrypt(r#"{"displayName":"Tester","email":"t@example.com"}"#)),
        );
        let credentials = LocalCredentials {
            path: PathBuf::new(),
            fields,
            system_key: OnceCell::from(Some(key)),
            managed_key: OnceCell::new(),
        };
        let bundle = credentials.oauth_bundle().expect("应解出 OAuth 凭据");
        assert_eq!(bundle.provider, "bigmodel");
        assert_eq!(bundle.access_token, "at-bm");
        assert_eq!(bundle.refresh_token.as_deref(), Some("rt-bm"));
        assert_eq!(bundle.email.as_deref(), Some("t@example.com"));
        assert_eq!(bundle.display_name.as_deref(), Some("Tester"));

        // ZCode 4.x CN 实测使用 zai_cn 键名，需映射到 Cockpit 认可的 zai
        let mut cn_fields = serde_json::Map::new();
        cn_fields.insert(ACTIVE_PROVIDER_KEY.into(), json!(encrypt("zai_cn")));
        cn_fields.insert("oauth:zai_cn:access_token".into(), json!(encrypt("at-cn")));
        cn_fields.insert(
            "oauth:zai_cn:user_info".into(),
            json!(encrypt(r#"{"displayName":"CNUser","email":"cn@example.com"}"#)),
        );
        let cn_credentials = LocalCredentials {
            path: PathBuf::new(),
            fields: cn_fields,
            system_key: OnceCell::from(Some(key)),
            managed_key: OnceCell::new(),
        };
        let cn_bundle = cn_credentials.oauth_bundle().expect("应解出 zai_cn OAuth 凭据");
        assert_eq!(cn_bundle.provider, "zai");
        assert_eq!(cn_bundle.access_token, "at-cn");
        assert_eq!(cn_bundle.email.as_deref(), Some("cn@example.com"));
        assert_eq!(cn_bundle.display_name.as_deref(), Some("CNUser"));
    }

    #[test]
    fn 种子fallback形态正确() {
        let seeds = candidate_seeds();
        assert!(!seeds.is_empty());
        let fallback = seeds
            .iter()
            .find(|s| s.starts_with("zcode-credential-fallback:"))
            .expect("应有 fallback seed");
        let rest = fallback.trim_start_matches("zcode-credential-fallback:");
        // 剩下是 <platform>:<home>:<username>。Windows 的 home 自带盘符冒号
        // （C:\Users\...），所以只校验「非空 + 至少两段」，不数死冒号个数。
        assert!(!rest.is_empty());
        assert!(
            rest.matches(':').count() >= 2,
            "应为 platform/home/username 三段：{fallback}"
        );
    }

    #[test]
    fn 数字缩写() {
        assert_eq!(fmt_units(300_000_000.0), "3.00亿");
        assert_eq!(fmt_units(298_890_433.0), "2.99亿");
        assert_eq!(fmt_units(12_345.0), "1.2万");
        assert_eq!(fmt_units(999.0), "999");
    }

    /// 真实营销位返回（截自客户端 WEEKEND BUILD 横幅）。
    fn marketing_sample() -> Value {
        serde_json::json!({
          "deliveries": [{
            "campaign_id": "2101141259813175296",
            "resource_position": "banner",
            "priority": 50,
            "banner": {
              "buttons": [
                {"action": {"type": "close", "args": null}},
                {"action": {"type": "claim_zcode_plan", "args": {"plan_id": "zcode-v3-start-plan-1127"}}}
              ],
              "background": {
                "args": {"zcode_plan": {
                  "plan_id": "zcode-v3-start-plan-1127",
                  "name": "ZCODE WEEKEND BUILD",
                  "starts_at": 1795777200i64,
                  "ends_at": 1796000400i64,
                  "entitlements": [{
                    "show_name": "GLM-5.3-Flash",
                    "grant_units": 300000000,
                    "period": "one_time"
                  }]
                }}
              }
            }
          }]
        })
    }

    #[test]
    fn 营销位能解析出周末活动() {
        let (plan_id, s) = parse_marketing_claimable(&marketing_sample()).expect("应解析出活动");
        assert_eq!(plan_id, "zcode-v3-start-plan-1127");
        assert_eq!(s.state, ClaimState::Claimable);
        assert!(s.message.contains("ZCODE WEEKEND BUILD"));
        assert!(s.message.contains("3.00亿"));
    }

    #[test]
    fn 营销位没有活动时返回none() {
        assert!(parse_marketing_claimable(&serde_json::json!({"deliveries": []})).is_none());
        assert!(parse_marketing_claimable(&serde_json::json!({})).is_none());
        assert!(parse_marketing_claimable(&serde_json::json!({
          "deliveries": [{"banner": {"buttons": []}}]
        }))
        .is_none());
    }

    #[test]
    fn 已生效套餐的planid用于交叉验证() {
        let data = serde_json::json!({
          "plans": [
            {"plan_id": "zcode-v3-start-plan-1127", "status": "active", "ends_at": 4102444800i64},
            {"plan_id": "expired-plan", "status": "expired", "ends_at": 4102444800i64},
            {"plan_id": "past-plan", "status": "active", "ends_at": 1i64}
          ]
        });
        assert_eq!(
            active_plan_ids(&data, 1796000000),
            vec!["zcode-v3-start-plan-1127".to_string()]
        );
    }

    #[test]
    fn 余额解析_模型分桶与待生效套餐均输出统一分组() {
        let now = 1_796_000_000i64;
        let data = json!({
            "balances": [
                {
                    "show_name": "GLM-5.3-Flash",
                    "total_units": 300_000_000.0,
                    "used_units": 1_109_567.0,
                    "remaining_units": 298_890_433.0,
                    "period_start": now - 3600,
                    "period_end": now + 82800
                },
                {
                    "show_name": "GLM-4.7-Pro",
                    "total_units": 50_000_000.0,
                    "used_units": 10_000_000.0,
                    "remaining_units": 40_000_000.0,
                    "period_start": now - 3600,
                    "period_end": now + 172800
                }
            ]
        });
        let q = parse_quota(&data, now);
        assert_eq!(q.credit_groups.len(), 2);
        assert_eq!(q.credit_groups[0].kind, "model_0");
        assert_eq!(q.credit_groups[0].name, "GLM-5.3-Flash");
        assert_eq!(q.credit_groups[0].remaining, 298_890_433.0);
        assert_eq!(q.credit_groups[0].time_ms, (now + 82800) * 1000);
        assert!(q.credit_groups[0].uses_expiry);
        assert_eq!(q.credit_groups[1].kind, "model_1");
        assert_eq!(q.credit_groups[1].name, "GLM-4.7-Pro");

        // 已领取但未产生桶：回退生成 1 个 plan_base 分组
        let pending_plan = json!({
            "balances": [],
            "plans": [{
                "plan_id": "daily-free",
                "name": "每日免费额度",
                "status": "active",
                "ends_at": now + 86400,
                "entitlements": [{ "grant_units": 300_000_000i64, "effective_at": now + 600 }]
            }]
        });
        let q2 = parse_quota(&pending_plan, now);
        assert_eq!(q2.credit_groups.len(), 1);
        assert_eq!(q2.credit_groups[0].kind, CREDIT_KIND_PLAN_BASE);
        assert_eq!(q2.credit_groups[0].name, "每日免费额度");
        assert_eq!(q2.credit_groups[0].remaining, 300_000_000.0);
        assert_eq!(q2.credit_groups[0].time_ms, (now + 86400) * 1000);
        assert!(q2.credit_groups[0].uses_expiry);
    }

    /// 诊断用：验证导入入口能读取本机登录态，输出仅含断言结果。
    #[tokio::test]
    #[ignore = "依赖本机 ZCode 登录态，手动跑：cargo test -- --ignored 真实凭据能解出"]
    async fn 真实凭据能解出() {
        let accounts = ZcodeProvider::new()
            .discover()
            .await
            .expect("读取 ZCode 登录态失败");
        assert_eq!(accounts.len(), 1, "本机应存在一个 ZCode 登录账号");
    }

    /// 诊断用：打一次真实的余额接口，确认 headers / 解析都对。
    ///
    /// 默认不跑。手动验证：
    /// `cargo test -- --ignored 真实余额接口能取到 --nocapture`
    #[tokio::test]
    #[ignore = "依赖本机网络 + ZCode 登录态"]
    async fn 真实余额接口能取到() {
        let jwt = read_jwt().expect("读取本机 ZCode 登录态失败");
        let body = match ZcodeProvider::new().fetch_balance(&jwt).await {
            Ok(v) => v,
            Err(e) => panic!("余额接口失败：{e}"),
        };
        let data = &body["data"];
        eprintln!(
            "plans {} 个 / balances {} 个",
            data["plans"].as_array().map(|a| a.len()).unwrap_or(0),
            data["balances"].as_array().map(|a| a.len()).unwrap_or(0)
        );
        let now = chrono::Utc::now().timestamp();
        let status = parse_status(data, now);
        let quota = parse_quota(data, now);
        eprintln!("status: {:?} · {}", status.state, status.message);
        eprintln!(
            "quota: 剩余 {} / 已用 {} / 共 {} · {}",
            quota.total_remaining, quota.total_consumed, quota.total_granted, quota.message
        );
    }

    /// 诊断用：打一次「可领取」预览，看现在有没有能领的套餐、生效时刻是几点。
    ///
    /// `cargo test -- --ignored 真实预览接口能取到 --nocapture`
    #[tokio::test]
    #[ignore = "依赖本机网络 + ZCode 登录态"]
    async fn 真实预览接口能取到() {
        let jwt = read_jwt().expect("读取本机 ZCode 登录态失败");
        let body = match ZcodeProvider::new().fetch_preview(&jwt).await {
            Ok(v) => v,
            Err(e) => panic!("预览接口失败：{e}"),
        };
        let data = &body["data"];
        let plans = data["plans"].as_array().cloned().unwrap_or_default();
        eprintln!("可领取套餐 {} 个", plans.len());
        for p in &plans {
            let grant = p["entitlements"][0]["grant_units"].as_i64().unwrap_or(0);
            let eff = p["entitlements"][0]["effective_at"].as_i64().unwrap_or(0);
            eprintln!(
                "  {} · {} · {} Token · {}",
                p["plan_id"].as_str().unwrap_or("?"),
                p["name"].as_str().unwrap_or("?"),
                grant,
                fmt_ts(to_ms(eff))
            );
        }
    }
}
