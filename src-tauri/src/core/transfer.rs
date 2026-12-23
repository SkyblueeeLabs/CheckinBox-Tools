//! 账号导入 / 导出（换电脑迁移）。
//!
//! 设计见 `docs/account-transfer.md`。三条要点：
//!
//! 1. **不能直接拷 `accounts.json`**：凭据是 DPAPI 加密的，换机器解不开。导出必须重新包一层。
//! 2. **默认口令加密**：PBKDF2-HMAC-SHA256（21 万轮）+ AES-256-GCM，AAD 绑定 `schema|version|exportedAt`，
//!    改包直接解不开；明文导出要显式确认。
//! 3. **只导白名单字段 + 标明端口性**：机器路径（MiniMax `auth_file`）不导；Trae 的设备令牌导过去也用不了
//!    （服务端按设备绑定，实测 `Token device not match`），所以只导身份、标记 `requiresReauth`。

use anyhow::{anyhow, bail, Result};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

pub const NATIVE_SCHEMA: &str = "checkinbox.account-transfer";
pub const COCKPIT_SCHEMA: &str = "cockpit-tools.account-transfer";
pub const COCKPIT_DATA_SCHEMA: &str = "cockpit-tools.data-transfer";
pub const FORMAT_VERSION: u32 = 1;
const KDF_ITERATIONS: u32 = 210_000;

/// 一条待传输的账号（先脱敏成这个中性结构，再加密/落盘）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct TransferAccount {
    /// 账号池里的 id（导出时带上，导入时直接复用；cockpit 包没有这个字段，导入端自行推导）
    #[serde(default)]
    pub id: String,
    pub provider: String,
    pub label: String,
    pub origin: String,
    pub created_at: i64,
    /// 换机器后还能不能直接用（Trae = false）。
    pub portable: bool,
    /// 需要在新机器上重新授权（不导入凭据，只保留身份）。
    pub requires_reauth: bool,
    /// 已按平台白名单过滤的凭据字段。
    pub credential: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// 解析结果：来源格式 + 账号列表。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedBundle {
    /// `native` / `cockpit` / `raw`
    pub format: String,
    pub encrypted: bool,
    pub exported_at: Option<String>,
    pub accounts: Vec<TransferAccount>,
    /// 解析时被跳过的条目说明（平台不认识、字段缺失等），给用户看。
    pub warnings: Vec<String>,
}

/// 把 Unix 时间戳统一归一成毫秒（<= 0 视为未知；< 1e11 视为秒并乘 1000）。
pub fn normalize_epoch_ms(value: i64) -> i64 {
    if value <= 0 {
        0
    } else if value < 100_000_000_000 {
        value.saturating_mul(1000)
    } else {
        value
    }
}

/// 从凭据对象中读取过期时间（统一返回毫秒，0 表示未知）。
pub fn credential_expires_at_ms(cred: &Value) -> i64 {
    let raw = cred["expires_at_ms"]
        .as_i64()
        .filter(|v| *v > 0)
        .or_else(|| cred["expires_at"].as_i64().filter(|v| *v > 0))
        .unwrap_or(0);
    normalize_epoch_ms(raw)
}

/// 凭据里是否至少含有一个可用于访问/续期的令牌。
pub fn credential_has_token(cred: &Value) -> bool {
    [
        "access_token",
        "refresh_token",
        "token",
        "jwt",
        "sessionid",
        "session",
        "wps_sid",
        "access_key",
    ]
    .iter()
    .any(|key| cred[*key].as_str().map(|v| !v.is_empty()).unwrap_or(false))
}

/// 推导账号池 id（导出包里带 id 时直接复用；否则按各 provider 既有规则推导）。
pub fn derive_account_id(entry: &TransferAccount) -> String {
    if !entry.id.trim().is_empty() {
        return entry.id.clone();
    }
    let uid = entry.credential["uid"]
        .as_str()
        .or_else(|| entry.credential["user_id"].as_str())
        .or_else(|| entry.credential["ide_user_id"].as_str())
        .unwrap_or("")
        .trim();
    if !uid.is_empty() {
        return match entry.provider.as_str() {
            // 与 providers/qoder.rs::account_id、providers/trae.rs::account_from_cred 保持一致
            "qoder" | "trae" => hash_id(uid),
            // 其余平台账号池均直接使用原始 uid / user_id 作为 id
            _ => uid.to_string(),
        };
    }
    let token_hint = entry.credential["access_token"]
        .as_str()
        .or_else(|| entry.credential["jwt"].as_str())
        .or_else(|| entry.credential["refresh_token"].as_str())
        .or_else(|| entry.credential["sessionid"].as_str())
        .unwrap_or("");
    hash_id(&format!("{}:{}:{}", entry.provider, entry.label, token_hint))
}

/// 单个平台的导出白名单：只带走能跨机器使用的字段。
fn export_credential(provider: &str, cred: &Value) -> (Value, bool, bool, Option<String>) {
    // 返回 (credential, portable, requires_reauth, note)
    let pick = |keys: &[&str]| -> Map<String, Value> {
        let mut map = Map::new();
        for key in keys {
            match cred.get(*key) {
                Some(Value::Null) | None => {}
                Some(value) => {
                    map.insert((*key).to_string(), value.clone());
                }
            }
        }
        map
    };
    match provider {
        "workbuddy" => (
            Value::Object(pick(&[
                "uid",
                "access_token",
                "refresh_token",
                "expires_at",
                "expires_at_ms",
                "domain",
                "enterprise_id",
                "enterpriseId",
                "email",
                "account_profile",
            ])),
            true,
            false,
            None,
        ),
        "minimax" => (
            // `auth_file` 是本机绝对路径，故意不导
            Value::Object(pick(&[
                "uid",
                "user_id",
                "real_user_id",
                "email",
                "access_token",
                "refresh_token",
                "expires_at_ms",
                "login_epoch",
            ])),
            true,
            false,
            None,
        ),
        "qoder" => (
            Value::Object(pick(&[
                "uid",
                "user_id",
                "email",
                "access_token",
                "refresh_token",
                "refresh_token_id",
                "expires_at",
                "expires_at_ms",
                "refresh_expires_at",
                "region",
            ])),
            true,
            false,
            None,
        ),
        "codearts" => (
            Value::Object(pick(&[
                "uid",
                "user_id",
                "user_name",
                "domain_id",
                "source",
                "access_key",
                "secret_key",
                "security_token",
                "expires_at_ms",
                "refresh_token",
                "client_id",
                "code_verifier",
                "dpop_private_jwk",
                "dpop_public_jwk",
            ])),
            true,
            false,
            None,
        ),
        "zcode" => (
            // ZCode 的登录态叫 `zcodejwttoken`（导入池存成 `jwt`），方案 B 同步保留 OAuth 字段用于 Cockpit 互通
            Value::Object(pick(&[
                "jwt",
                "token",
                "oauth_provider",
                "access_token",
                "refresh_token",
                "uid",
                "user_id",
                "email",
                "expires_at_ms",
            ])),
            true,
            false,
            None,
        ),
        "doubao" => (
            // 豆包是网页登录态：`sessionid` + cookie 一起才可用
            Value::Object(pick(&["sessionid", "cookie", "uid", "user_id", "email"])),
            true,
            false,
            Some("豆包凭据换机可用性未实测".to_string()),
        ),
        "miaoshou" => (
            Value::Object(pick(&[
                "access_token",
                "refresh_token",
                "token",
                "uid",
                "user_id",
                "name",
                "phone",
            ])),
            true,
            false,
            Some("妙手凭据换机可用性未实测".to_string()),
        ),
        "loomy" => (
            Value::Object(pick(&[
                "session",
                "token",
                "uid",
                "user_id",
                "phone",
                "base_url",
                "expires_at_ms",
            ])),
            true,
            false,
            Some("讯飞 Loomy 凭据换机可用性未实测".to_string()),
        ),
        "lingxi" => (
            Value::Object(pick(&["wps_sid", "kso_sid", "uid", "cookie", "nickname"])),
            true,
            false,
            Some("WPS 灵犀凭据换机可用性未实测".to_string()),
        ),
        "xiaohuanxiong" => (
            Value::Object(pick(&[
                "token",
                "refresh_token",
                "cookie",
                "uid",
                "org_code",
                "expires_at_ms",
            ])),
            true,
            false,
            Some("商汤小浣熊凭据换机可用性未实测".to_string()),
        ),
        "qwenwork" => (
            // 不导出 refresh_token，避免多机轮换导致原桌面客户端掉线
            Value::Object(pick(&["token", "uid", "user_id", "api_origin", "expires_at_ms"])),
            true,
            false,
            Some("千问办公 token 有效期约 7 天，过期后需在桌面端自动续期再重新导入".to_string()),
        ),
        "dumate" => (
            Value::Object(pick(&[
                "cookie",
                "bce_account_id",
                "device_id",
                "dumate_version",
                "display_name",
            ])),
            true,
            false,
            Some("百度搭子 DuMate 使用桌面端 Cookie 登录态，换机后若失效请在客户端重新登录导入".to_string()),
        ),
        "trae" => (
            // 设备绑定：只导身份，不导 token / 设备密钥
            Value::Object(pick(&["ide_user_id", "cred_source"])),
            false,
            true,
            Some("Trae 令牌按设备绑定，换机器需重新授权；这里只保留账号身份".to_string()),
        ),
        _ => (json!({}), false, true, Some("未知平台，未导出凭据".to_string())),
    }
}

/// 把账号池条目转成可传输结构。
pub fn account_to_transfer(account: &crate::core::provider::Account, cred: &Value) -> TransferAccount {
    let (credential, mut portable, mut requires_reauth, note) =
        export_credential(&account.provider, cred);
    // 通用兜底：凭据里一个能用的令牌都没有（典型是「本机导入」的薄凭据，如 CodeArts
    // 只有 user_id/user_name），换机器也换不过去，如实标记成需重新授权。
    let has_token = credential_has_token(&credential);
    let mut note = note;
    if !has_token && !requires_reauth {
        portable = false;
        requires_reauth = true;
        note = Some("该账号在本机是薄凭据（导入的登录态），不含可迁移的令牌，换机后需重新授权".to_string());
    }
    TransferAccount {
        id: account.id.clone(),
        provider: account.provider.clone(),
        label: account.label.clone(),
        origin: account.origin.clone(),
        created_at: account.created_at,
        portable,
        requires_reauth,
        credential,
        note,
    }
}

/// 导入时把凭据还原成账号池结构：丢掉机器相关字段，补上平台必需的空值。
pub fn transfer_to_credential(entry: &TransferAccount) -> Value {
    let mut cred = entry.credential.clone();
    if !cred.is_object() {
        cred = json!({});
    }
    if let Some(object) = cred.as_object_mut() {
        object.insert("cred_source".into(), json!("import"));
        object.remove("auth_file");
        object.remove("login_device_id");
        object.remove("device_private_key_pem");
        object.remove("device_public_key_pem");
    }
    cred
}

/// 一次导入的报告。
#[derive(Debug, Clone, Default)]
pub struct ImportReport {
    pub imported: usize,
    pub skipped: usize,
    pub requires_reauth: Vec<String>,
    pub failed: Vec<String>,
    pub snapshot: Option<String>,
    pub warnings: Vec<String>,
}

/// 把迁移文件的内容导入账号池（命令层与测试共用这一份实现）。
///
/// - 导入前在账号池旁边留 `accounts.json.pre-import-<时间戳>` 快照；
/// - 默认跳过已存在账号，`overwrite=true` 才用文件里的凭据覆盖；
/// - `requires_reauth` 的条目（Trae 设备绑定 / 薄凭据）只报告、不写库；
/// - `platform` 仅用于顶层裸数组（cockpit 单平台导出）。
pub fn import_into(
    store: &mut crate::core::store::AccountStore,
    accounts_path: &std::path::Path,
    text: &str,
    passphrase: Option<&str>,
    overwrite: bool,
    platform: Option<&str>,
) -> Result<ImportReport> {
    let parsed = parse_bundle_with_platform(text, passphrase, platform)?;
    let snapshot = if accounts_path.is_file() {
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let target = accounts_path.with_file_name(format!("accounts.json.pre-import-{stamp}"));
        std::fs::copy(accounts_path, &target)
            .ok()
            .map(|_| target.to_string_lossy().into_owned())
    } else {
        None
    };
    let mut report = ImportReport { snapshot, warnings: parsed.warnings, ..Default::default() };
    for entry in &parsed.accounts {
        if entry.requires_reauth {
            report.requires_reauth.push(format!(
                "{}（{}）{}",
                entry.label,
                entry.provider,
                entry.note.clone().unwrap_or_default()
            ));
            continue;
        }
        let cred = transfer_to_credential(entry);
        if !credential_has_token(&cred) {
            report.failed.push(format!("{}：文件里没有可用的令牌", entry.label));
            continue;
        }
        let id = derive_account_id(entry);
        if store.contains(&entry.provider, &id) && !overwrite {
            report.skipped += 1;
            continue;
        }
        let account = crate::core::provider::Account {
            id,
            provider: entry.provider.clone(),
            label: if entry.label.trim().is_empty() {
                entry.provider.clone()
            } else {
                entry.label.clone()
            },
            created_at: if entry.created_at > 0 {
                entry.created_at
            } else {
                chrono::Utc::now().timestamp()
            },
            last_used: None,
            origin: if entry.origin.trim().is_empty() {
                "导入".to_string()
            } else {
                entry.origin.clone()
            },
        };
        match store.upsert(account, &cred) {
            Ok(()) => report.imported += 1,
            Err(err) => report.failed.push(format!("{}：{err}", entry.label)),
        }
    }
    Ok(report)
}

// ---------------------------------------------------------------------------
// 加密 / 解密
// ---------------------------------------------------------------------------

fn derive_key(passphrase: &str, salt: &[u8]) -> [u8; 32] {
    let mut key = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<sha2::Sha256>(passphrase.as_bytes(), salt, KDF_ITERATIONS, &mut key);
    key
}

fn aad(exported_at: &str) -> String {
    format!("{NATIVE_SCHEMA}|{FORMAT_VERSION}|{exported_at}")
}

fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut buf = [0u8; N];
    getrandom::getrandom(&mut buf).map_err(|e| anyhow!("随机数生成失败：{e}"))?;
    Ok(buf)
}

/// 原生格式：加密（`passphrase` 有值）或明文（`None`，调用方必须已让用户二次确认）。
pub fn build_native(
    accounts: &[TransferAccount],
    passphrase: Option<&str>,
    app_version: &str,
) -> Result<Value> {
    let exported_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let payload = json!({ "accounts": accounts });
    let mut bundle = json!({
        "schema": NATIVE_SCHEMA,
        "version": FORMAT_VERSION,
        "exportedAt": exported_at,
        "source": {
            "app": "CheckinBox",
            "appVersion": app_version,
            "os": std::env::consts::OS,
        },
    });
    match passphrase.filter(|p| !p.is_empty()) {
        Some(pass) => {
            use aes_gcm::aead::{Aead, KeyInit, Payload};
            use aes_gcm::{Aes256Gcm, Nonce};
            let salt = random_bytes::<16>()?;
            let nonce = random_bytes::<12>()?;
            let key = derive_key(pass, &salt);
            let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| anyhow!("初始化加密器失败：{e}"))?;
            let plain = serde_json::to_vec(&payload)?;
            let ciphertext = cipher
                .encrypt(
                    Nonce::from_slice(&nonce),
                    Payload {
                        msg: &plain,
                        aad: aad(&exported_at).as_bytes(),
                    },
                )
                .map_err(|_| anyhow!("加密失败"))?;
            bundle["encrypted"] = json!(true);
            bundle["kdf"] = json!({
                "alg": "pbkdf2-sha256",
                "iterations": KDF_ITERATIONS,
                "salt": B64.encode(salt),
            });
            bundle["cipher"] = json!({ "alg": "aes-256-gcm", "nonce": B64.encode(nonce) });
            bundle["payload"] = json!(B64.encode(ciphertext));
        }
        None => {
            bundle["encrypted"] = json!(false);
            bundle["accounts"] = payload["accounts"].clone();
        }
    }
    Ok(bundle)
}

/// cockpit-tools 的迁移包结构（可互通平台：`workbuddy` / `minimaxcode` / `qoder_cn` / `zcode`）。
///
/// 返回 `(包, 提示/跳过说明)`：
/// - `trae` 令牌按设备绑定，换机无法复用，不写入并明确提示；
/// - `codearts` / `doubao` / `miaoshou` 不在 Cockpit Tools 支持范围内，不写入并明确提示；
/// - `zcode` 若仅有余额 JWT 而缺少 OAuth 令牌（`oauth_provider` + `access_token`），不写入坏条目并提示重新导入本机登录态。
pub fn build_cockpit(accounts: &[TransferAccount]) -> (Value, Vec<String>) {
    let mut platforms = Map::new();
    let mut count = 0usize;
    let mut warnings = Vec::new();
    for entry in accounts {
        let Some(platform) = cockpit_platform_id(&entry.provider) else {
            warnings.push(unsupported_cockpit_reason(entry));
            continue;
        };
        let row = match cockpit_row(entry) {
            Ok(row) => row,
            Err(reason) => {
                warnings.push(reason);
                continue;
            }
        };
        count += 1;
        let slot = platforms
            .entry(platform.to_string())
            .or_insert_with(|| json!({ "account_count": 0, "exported_data": [] }));
        if let Some(list) = slot["exported_data"].as_array_mut() {
            list.push(row);
            slot["account_count"] = json!(list.len());
        }
    }
    let bundle = json!({
        "schema": COCKPIT_SCHEMA,
        "version": FORMAT_VERSION,
        "exported_at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "summary": { "platform_count": platforms.len(), "account_count": count },
        "platforms": Value::Object(platforms),
    });
    (bundle, warnings)
}

fn provider_display_label(provider: &str) -> &str {
    match provider {
        "workbuddy" => "WorkBuddy",
        "minimax" => "MiniMax Code",
        "qoder" => "Qoder CN",
        "zcode" => "ZCode",
        "trae" => "Trae CN",
        "codearts" => "CodeArts（码道）",
        "doubao" => "豆包",
        "miaoshou" => "妙手",
        other => other,
    }
}

fn unsupported_cockpit_reason(entry: &TransferAccount) -> String {
    let name = provider_display_label(&entry.provider);
    if entry.provider == "trae" {
        format!(
            "{}（{name}）令牌按设备绑定，换机无法复用，未写入 cockpit 包",
            entry.label
        )
    } else {
        format!(
            "{}（{name}）不在 Cockpit Tools 支持范围内，未写入 cockpit 包",
            entry.label
        )
    }
}

fn cockpit_platform_id(provider: &str) -> Option<&'static str> {
    match provider {
        "workbuddy" => Some("workbuddy"),
        "minimax" => Some("minimaxcode"),
        "qoder" => Some("qoder_cn"),
        "zcode" => Some("zcode"),
        // Trae 设备绑定、CodeArts/豆包/妙手 Cockpit 无对应平台
        _ => None,
    }
}

fn provider_from_cockpit(platform: &str) -> Option<&'static str> {
    match platform {
        "workbuddy" | "codebuddy_cn" | "codebuddy" => Some("workbuddy"),
        "minimaxcode" | "minimax_code" => Some("minimax"),
        "qoder_cn" | "qoder" => Some("qoder"),
        "zcode" => Some("zcode"),
        "trae" | "trae_cn" | "trae_solo" | "trae_solo_cn" => Some("trae"),
        _ => None,
    }
}

fn non_empty_str<'a>(val: &'a Value) -> Option<&'a str> {
    val.as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn first_non_empty<'a>(obj: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| non_empty_str(&obj[*key]))
}

fn parse_ts_ms(val: &Value) -> Option<i64> {
    if let Some(n) = val.as_i64() {
        let ms = normalize_epoch_ms(n);
        return (ms > 0).then_some(ms);
    }
    if let Some(s) = non_empty_str(val) {
        if let Ok(n) = s.parse::<i64>() {
            let ms = normalize_epoch_ms(n);
            return (ms > 0).then_some(ms);
        }
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
            let ms = dt.timestamp_millis();
            return (ms > 0).then_some(ms);
        }
    }
    None
}

/// 我们的一条账号 → cockpit 单平台数组里的一行（严格对齐上游 `jlcodes99/cockpit-tools` 各平台导入契约）。
fn cockpit_row(entry: &TransferAccount) -> std::result::Result<Value, String> {
    let cred = &entry.credential;
    let name = provider_display_label(&entry.provider);
    let now = chrono::Utc::now().timestamp();
    match entry.provider.as_str() {
        "workbuddy" => {
            let Some(access) = first_non_empty(cred, &["access_token", "token"]) else {
                return Err(format!("{}（{name}）缺少 access_token，未写入 cockpit 包", entry.label));
            };
            let uid = first_non_empty(cred, &["uid", "user_id"])
                .or_else(|| {
                    let id = entry.id.trim();
                    (!id.is_empty()).then_some(id)
                });
            // 故意省略 created_at / last_used / id，让 Cockpit 走 payload_from_import_value
            // 自动生成规范的 `workbuddy_<md5(uid)>` 主键与默认状态字段。
            let mut row = json!({
                "email": first_non_empty(cred, &["email"]).unwrap_or(""),
                "access_token": access,
            });
            if let Some(rt) = first_non_empty(cred, &["refresh_token"]) {
                row["refresh_token"] = json!(rt);
            }
            if let Some(uid) = uid {
                row["uid"] = json!(uid);
            }
            if !entry.label.trim().is_empty() {
                row["nickname"] = json!(entry.label.trim());
            }
            if let Some(domain) = first_non_empty(cred, &["domain"]) {
                row["domain"] = json!(domain);
            }
            if let Some(ent) = first_non_empty(cred, &["enterprise_id", "enterpriseId"]) {
                row["enterprise_id"] = json!(ent);
            }
            let expires_ms = credential_expires_at_ms(cred);
            if expires_ms > 0 {
                // Cockpit WorkbuddyAccount::expires_at 为毫秒
                row["expires_at"] = json!(expires_ms);
            }
            Ok(row)
        }
        "minimax" => {
            let Some(access) = first_non_empty(cred, &["access_token", "token"]) else {
                return Err(format!("{}（{name}）缺少 access_token，未写入 cockpit 包", entry.label));
            };
            // 注意：MiniMax `/v1/api/user/info` 里 `userID` 与 `realUserID` 不是同一个值！
            // CheckinBox 存的是 `userID`（account.id），而 Cockpit 刷新时会优先取 `realUserID`
            // 并与 `account.uid` 比对，不一致会直接报错「MiniMax 返回的账号身份与当前账号不一致」。
            // 因此：
            // 1) 按完整 `MinimaxCodeAccount` 结构导出，用 `minimax_code_<hash(seed)>` 保证多号唯一不碰撞；
            // 2) 仅当明确持有 `real_user_id` 时才写 `uid`，否则留空让 Cockpit 首次刷新自动回填真实 `realUserID`。
            let seed = first_non_empty(cred, &["real_user_id", "uid", "user_id"])
                .or_else(|| {
                    let id = entry.id.trim();
                    (!id.is_empty()).then_some(id)
                })
                .unwrap_or(access);
            let account_id = format!("minimax_code_{}", hash_id(seed));
            let created_at = if entry.created_at > 0 { entry.created_at } else { now };
            let email = first_non_empty(cred, &["email"])
                .or_else(|| {
                    let label = entry.label.trim();
                    (!label.is_empty()).then_some(label)
                })
                .unwrap_or("");
            let mut row = json!({
                "id": account_id,
                "email": email,
                "access_token": access,
                "token_type": "Bearer",
                "region": "cn",
                "status": "normal",
                "created_at": created_at,
                "last_used": now,
            });
            if let Some(real_uid) = first_non_empty(cred, &["real_user_id"]) {
                row["uid"] = json!(real_uid);
            }
            if let Some(rt) = first_non_empty(cred, &["refresh_token"]) {
                row["refresh_token"] = json!(rt);
            }
            if !entry.label.trim().is_empty() {
                row["nickname"] = json!(entry.label.trim());
            }
            let expires_ms = credential_expires_at_ms(cred);
            if expires_ms > 0 {
                // Cockpit MinimaxCodeAccount::expires_at 为毫秒（写客户端时直接填 expiresAtMs）
                row["expires_at"] = json!(expires_ms);
            }
            Ok(row)
        }
        "qoder" => {
            let Some(access) = first_non_empty(cred, &["access_token", "token"]) else {
                return Err(format!("{}（{name}）缺少 access_token，未写入 cockpit 包", entry.label));
            };
            let Some(uid) = first_non_empty(cred, &["user_id", "uid"]) else {
                return Err(format!("{}（{name}）缺少 user_id，无法导入 Cockpit Qoder CN，已跳过", entry.label));
            };
            let email = first_non_empty(cred, &["email"]).unwrap_or("");
            let mut info = Map::new();
            info.insert("id".into(), json!(uid));
            info.insert("token".into(), json!(access));
            info.insert("login_source".into(), json!("qoder_cn"));
            if !entry.label.trim().is_empty() {
                info.insert("name".into(), json!(entry.label.trim()));
            }
            if !email.is_empty() {
                info.insert("email".into(), json!(email));
            }
            if let Some(rt) = first_non_empty(cred, &["refresh_token"]) {
                info.insert("refreshToken".into(), json!(rt));
            }
            let expires_ms = credential_expires_at_ms(cred);
            if expires_ms > 0 {
                info.insert("expireTime".into(), json!(expires_ms.to_string()));
            }
            if let Some(rt_exp) = parse_ts_ms(&cred["refresh_expires_at"]) {
                info.insert("refreshTokenExpireTime".into(), json!(rt_exp.to_string()));
            }
            let mut row = json!({
                "email": email,
                "user_id": uid,
                "auth_user_info_raw": Value::Object(info),
            });
            if !entry.label.trim().is_empty() {
                row["display_name"] = json!(entry.label.trim());
            }
            Ok(row)
        }
        "zcode" => {
            let jwt = first_non_empty(cred, &["jwt", "token"]);
            let access = first_non_empty(cred, &["access_token"]);
            let oauth_provider = first_non_empty(cred, &["oauth_provider"]).and_then(|p| {
                match p.to_ascii_lowercase().as_str() {
                    "zai" | "zai_cn" => Some("zai"),
                    "bigmodel" => Some("bigmodel"),
                    _ => None,
                }
            });
            let (Some(jwt), Some(access), Some(oauth_provider)) = (jwt, access, oauth_provider) else {
                return Err(format!(
                    "{}（{name}）缺少 Cockpit 所需的 OAuth 令牌（oauth_provider / access_token），未写入 cockpit 包；请在本机重新「导入本机登录态」后再导出",
                    entry.label
                ));
            };
            let uid = first_non_empty(cred, &["user_id", "uid"]).or_else(|| {
                let id = entry.id.trim();
                (!id.is_empty()).then_some(id)
            });
            let created_at = if entry.created_at > 0 { entry.created_at } else { now };
            // Cockpit zcode_account::parse_import_accounts 直接按 ZcodeAccount 反序列化，
            // 必填字段：id、provider(zai|bigmodel)、email、access_token、zcode_jwt_token、created_at、last_used。
            let mut row = json!({
                "id": "",
                "auth_mode": "oauth",
                "provider": oauth_provider,
                "email": first_non_empty(cred, &["email"]).unwrap_or(""),
                "access_token": access,
                "zcode_jwt_token": jwt,
                "created_at": created_at,
                "last_used": now,
            });
            if let Some(uid) = uid {
                row["user_id"] = json!(uid);
            }
            if !entry.label.trim().is_empty() {
                row["display_name"] = json!(entry.label.trim());
            }
            if let Some(rt) = first_non_empty(cred, &["refresh_token"]) {
                row["refresh_token"] = json!(rt);
            }
            let expires_ms = credential_expires_at_ms(cred);
            if expires_ms > 0 {
                row["expires_at"] = json!(expires_ms);
            }
            Ok(row)
        }
        _ => Err(unsupported_cockpit_reason(entry)),
    }
}

/// 账号池 id 规则（与 `qoder`/`trae` 等 hash 类 provider 同源：`sha256(uid)[..16]`）。
pub fn hash_id(uid: &str) -> String {
    use sha2::{Digest, Sha256};
    let hex = format!("{:x}", Sha256::digest(uid.as_bytes()));
    hex[..hex.len().min(16)].to_string()
}

/// cockpit 单平台数组里的一行 → 我们的一条账号。
fn transfer_from_cockpit(
    provider: &str,
    source_platform: &str,
    row: &Value,
    index: usize,
) -> TransferAccount {
    let mut credential = Map::new();
    let mut portable = provider != "trae";
    let mut note: Option<String> = (!portable)
        .then(|| "Trae 令牌按设备绑定，换机器需重新授权".to_string());

    let (uid, label) = match provider {
        "qoder" => {
            let info = row
                .get("auth_user_info_raw")
                .or_else(|| row.get("userInfo"))
                .filter(|v| v.is_object());
            let access = info
                .and_then(|v| {
                    first_non_empty(v, &["token", "securityOauthToken", "accessToken", "access_token"])
                })
                .or_else(|| first_non_empty(row, &["access_token", "accessToken", "token"]));
            let refresh = info
                .and_then(|v| first_non_empty(v, &["refreshToken", "refresh_token"]))
                .or_else(|| first_non_empty(row, &["refresh_token", "refreshToken"]));
            let uid = first_non_empty(row, &["user_id", "uid"])
                .or_else(|| info.and_then(|v| first_non_empty(v, &["id", "user_id", "userId", "uid"])))
                .unwrap_or("")
                .to_string();
            let email = first_non_empty(row, &["email"])
                .filter(|e| *e != "unknown@qoder.local")
                .or_else(|| info.and_then(|v| first_non_empty(v, &["email", "mail"])));
            let label = first_non_empty(row, &["display_name", "nickname", "name"])
                .or_else(|| {
                    info.and_then(|v| first_non_empty(v, &["name", "nickname", "displayName", "username"]))
                })
                .or(email)
                .unwrap_or("")
                .to_string();
            if let Some(at) = access {
                credential.insert("access_token".into(), json!(at));
            }
            if let Some(rt) = refresh {
                credential.insert("refresh_token".into(), json!(rt));
            }
            if !uid.is_empty() {
                credential.insert("user_id".into(), json!(uid));
            }
            if let Some(email) = email {
                credential.insert("email".into(), json!(email));
            }
            if let Some(exp) = info
                .and_then(|v| parse_ts_ms(&v["expireTime"]))
                .or_else(|| parse_ts_ms(&row["expires_at"]))
                .or_else(|| parse_ts_ms(&row["expiresAt"]))
            {
                credential.insert("expires_at".into(), json!(exp));
            }
            if let Some(rt_exp) = info
                .and_then(|v| parse_ts_ms(&v["refreshTokenExpireTime"]))
                .or_else(|| parse_ts_ms(&row["refresh_expires_at"]))
                .or_else(|| parse_ts_ms(&row["refreshTokenExpiresAt"]))
            {
                credential.insert("refresh_expires_at".into(), json!(rt_exp));
            }
            credential.insert("region".into(), json!("cn"));
            let login_source = info.and_then(|v| first_non_empty(v, &["login_source"]));
            if source_platform == "qoder"
                && !matches!(login_source, Some("qoder_cn") | Some("qodercn"))
            {
                note = Some("来自 Cockpit qoder（国际版），CheckinBox 仅支持 Qoder CN，导入后可能不可用".into());
            }
            (uid, label)
        }
        "zcode" => {
            let auth_mode = first_non_empty(row, &["auth_mode"]).unwrap_or("oauth");
            let uid = first_non_empty(row, &["user_id", "userId", "uid"])
                .unwrap_or("")
                .to_string();
            let email = first_non_empty(row, &["email"]).filter(|e| *e != "unknown@zcode.local");
            let label = first_non_empty(row, &["display_name", "nickname", "name"])
                .or(email)
                .unwrap_or("")
                .to_string();
            if let Some(jwt) = first_non_empty(row, &["zcode_jwt_token", "jwt", "zcodejwttoken"]) {
                credential.insert("jwt".into(), json!(jwt));
            }
            if let Some(at) = first_non_empty(row, &["access_token", "accessToken"]) {
                credential.insert("access_token".into(), json!(at));
            }
            if let Some(rt) = first_non_empty(row, &["refresh_token", "refreshToken"]) {
                credential.insert("refresh_token".into(), json!(rt));
            }
            if let Some(p) = first_non_empty(row, &["provider", "oauth_provider"]) {
                credential.insert("oauth_provider".into(), json!(p));
            }
            if !uid.is_empty() {
                credential.insert("user_id".into(), json!(uid));
            }
            if let Some(email) = email {
                credential.insert("email".into(), json!(email));
            }
            if let Some(exp) = parse_ts_ms(&row["expires_at"]).or_else(|| parse_ts_ms(&row["expiresAt"])) {
                credential.insert("expires_at_ms".into(), json!(exp));
            }
            if auth_mode.eq_ignore_ascii_case("api_key") || !credential.contains_key("jwt") {
                portable = false;
                note = Some("该 ZCode 账号不含 zcode_jwt_token（如 API Key 模式），无法在 CheckinBox 中查询余额".into());
            }
            (uid, label)
        }
        "workbuddy" => {
            let uid = first_non_empty(row, &["uid", "user_id", "userId"])
                .unwrap_or("")
                .to_string();
            let email = first_non_empty(row, &["email"]);
            let label = first_non_empty(row, &["nickname", "name", "display_name"])
                .or(email)
                .unwrap_or("")
                .to_string();
            if let Some(at) = first_non_empty(row, &["access_token", "accessToken", "token"]) {
                credential.insert("access_token".into(), json!(at));
            }
            if let Some(rt) = first_non_empty(row, &["refresh_token", "refreshToken"]) {
                credential.insert("refresh_token".into(), json!(rt));
            }
            if !uid.is_empty() {
                credential.insert("uid".into(), json!(uid));
            }
            if let Some(email) = email {
                credential.insert("email".into(), json!(email));
            }
            if let Some(domain) = first_non_empty(row, &["domain"]) {
                credential.insert("domain".into(), json!(domain));
            }
            if let Some(ent) = first_non_empty(row, &["enterprise_id", "enterpriseId"]) {
                credential.insert("enterprise_id".into(), json!(ent));
            }
            if let Some(exp) = parse_ts_ms(&row["expires_at"]).or_else(|| parse_ts_ms(&row["expiresAt"])) {
                // providers/workbuddy.rs 读 `expires_at`（毫秒）
                credential.insert("expires_at".into(), json!(exp));
            }
            (uid, label)
        }
        "minimax" => {
            let real_uid = first_non_empty(row, &["uid", "user_id", "userId"]);
            let uid = real_uid
                .or_else(|| first_non_empty(row, &["id"]))
                .unwrap_or("")
                .to_string();
            let email = first_non_empty(row, &["email"]);
            let label = first_non_empty(row, &["nickname", "name", "display_name"])
                .or(email)
                .unwrap_or("")
                .to_string();
            if let Some(at) = first_non_empty(row, &["access_token", "accessToken", "token"]) {
                credential.insert("access_token".into(), json!(at));
            }
            if let Some(rt) = first_non_empty(row, &["refresh_token", "refreshToken"]) {
                credential.insert("refresh_token".into(), json!(rt));
            }
            if let Some(real_uid) = real_uid {
                credential.insert("real_user_id".into(), json!(real_uid));
            }
            if !uid.is_empty() {
                credential.insert("uid".into(), json!(uid));
                credential.insert("user_id".into(), json!(uid));
            }
            if let Some(email) = email {
                credential.insert("email".into(), json!(email));
            }
            if let Some(exp) = parse_ts_ms(&row["expires_at"])
                .or_else(|| parse_ts_ms(&row["expiresAt"]))
                .or_else(|| parse_ts_ms(&row["expiresAtMs"]))
            {
                credential.insert("expires_at_ms".into(), json!(exp));
            }
            (uid, label)
        }
        _ => {
            // trae 或裸数组指定其他平台
            let uid = first_non_empty(row, &["uid", "user_id", "userId", "ide_user_id", "id"])
                .unwrap_or("")
                .to_string();
            let label = first_non_empty(row, &["nickname", "display_name", "name", "screen_name", "email"])
                .unwrap_or("")
                .to_string();
            for key in ["access_token", "refresh_token", "token", "uid", "user_id", "email"] {
                if let Some(v) = first_non_empty(row, &[key]) {
                    credential.insert(key.to_string(), json!(v));
                }
            }
            if provider == "trae" && !uid.is_empty() {
                credential.insert("ide_user_id".into(), json!(uid));
            }
            if let Some(exp) = parse_ts_ms(&row["expires_at"]).or_else(|| parse_ts_ms(&row["expiresAt"])) {
                credential.insert("expires_at_ms".into(), json!(exp));
            }
            (uid, label)
        }
    };

    let final_label = if !label.is_empty() {
        label
    } else if !uid.is_empty() {
        format!("{}…", uid.chars().take(8).collect::<String>())
    } else {
        format!("{} 账号 {}", provider_display_label(provider), index + 1)
    };

    let mut entry = TransferAccount {
        id: String::new(),
        provider: provider.to_string(),
        label: final_label,
        origin: "cockpit-tools 导入".to_string(),
        created_at: chrono::Utc::now().timestamp(),
        portable,
        requires_reauth: !portable,
        credential: Value::Object(credential),
        note,
    };
    entry.id = derive_account_id(&entry);
    entry
}

/// 解析任意支持的格式（支持显式指定 `platform` 用于 cockpit 单平台裸数组/单对象导出）。
pub fn parse_bundle_with_platform(
    text: &str,
    passphrase: Option<&str>,
    platform: Option<&str>,
) -> Result<ParsedBundle> {
    let explicit_platform = platform.map(str::trim).filter(|p| !p.is_empty());
    match parse_bundle(text, passphrase) {
        Ok(parsed) => {
            if parsed.format == "raw" {
                if let Some(provider) = explicit_platform {
                    return parse_raw_array(text, provider);
                }
            }
            Ok(parsed)
        }
        Err(err) => {
            if let Some(provider) = explicit_platform {
                if let Ok(root) = serde_json::from_str::<Value>(text) {
                    if root.is_object() && root.get("schema").is_none() {
                        return parse_raw_array(text, provider);
                    }
                }
            }
            Err(err)
        }
    }
}

/// 解析任意支持的格式。`passphrase` 只在原生加密包里用得上。
pub fn parse_bundle(text: &str, passphrase: Option<&str>) -> Result<ParsedBundle> {
    let root: Value = serde_json::from_str(text).map_err(|e| anyhow!("不是合法的 JSON：{e}"))?;
    let schema = root["schema"].as_str().unwrap_or("");
    if schema == NATIVE_SCHEMA {
        return parse_native(&root, passphrase);
    }
    if schema == COCKPIT_SCHEMA {
        return Ok(parse_cockpit(&root));
    }
    if schema == COCKPIT_DATA_SCHEMA {
        return parse_cockpit_data_transfer(&root);
    }
    if root.is_array() {
        // cockpit 单平台导出的裸数组：平台需要调用方指定
        return Ok(ParsedBundle {
            format: "raw".into(),
            encrypted: false,
            exported_at: None,
            accounts: Vec::new(),
            warnings: vec![format!(
                "这是一个包含 {} 条的裸数组（单平台导出），请在「平台」下拉中指定对应平台后再解析",
                root.as_array().map(Vec::len).unwrap_or(0)
            )],
        });
    }
    bail!("认不出这个文件的格式（既不是 CheckinBox 也不是 cockpit-tools 的账号包）")
}

/// 解析 cockpit-tools 新版默认备份格式 `cockpit-tools.data-transfer`（账号包嵌在 `accounts` 字段内）。
fn parse_cockpit_data_transfer(root: &Value) -> Result<ParsedBundle> {
    let Some(accounts_bundle) = root.get("accounts").filter(|v| v.is_object()) else {
        bail!("这个 cockpit-tools 备份文件只包含配置、没有账号段（accounts）");
    };
    let mut parsed = parse_cockpit(accounts_bundle);
    if parsed.exported_at.is_none() {
        parsed.exported_at = root["exported_at"].as_str().map(str::to_string);
    }
    Ok(parsed)
}

fn parse_native(root: &Value, passphrase: Option<&str>) -> Result<ParsedBundle> {
    let version = root["version"].as_u64().unwrap_or(0);
    if version > u64::from(FORMAT_VERSION) {
        bail!("这个文件来自更新的版本（v{version}），请先升级 CheckinBox 再导入");
    }
    let exported_at = root["exportedAt"].as_str().map(str::to_string);
    let encrypted = root["encrypted"].as_bool().unwrap_or(false);
    let value = if encrypted {
        let Some(pass) = passphrase.map(str::trim).filter(|p| !p.is_empty()) else {
            bail!("这个文件已加密，需要输入导出时设置的密码");
        };
        use aes_gcm::aead::{Aead, KeyInit, Payload};
        use aes_gcm::{Aes256Gcm, Nonce};
        let salt = B64
            .decode(root["kdf"]["salt"].as_str().unwrap_or(""))
            .map_err(|_| anyhow!("文件里的 salt 已损坏"))?;
        let nonce = B64
            .decode(root["cipher"]["nonce"].as_str().unwrap_or(""))
            .map_err(|_| anyhow!("文件里的 nonce 已损坏"))?;
        let payload = B64
            .decode(root["payload"].as_str().unwrap_or(""))
            .map_err(|_| anyhow!("文件里的密文已损坏"))?;
        if salt.len() != 16 || nonce.len() != 12 || payload.is_empty() {
            bail!("文件结构不完整（salt / nonce / 密文长度不对）");
        }
        let key = derive_key(pass, &salt);
        let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| anyhow!("初始化解密器失败：{e}"))?;
        let stamp = exported_at.clone().unwrap_or_default();
        let plain = cipher
            .decrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &payload,
                    aad: aad(&stamp).as_bytes(),
                },
            )
            .map_err(|_| anyhow!("解密失败：密码不对，或文件被改过"))?;
        serde_json::from_slice::<Value>(&plain).map_err(|e| anyhow!("解出的内容不是合法 JSON：{e}"))?
    } else {
        json!({ "accounts": root["accounts"].clone() })
    };
    let accounts: Vec<TransferAccount> = serde_json::from_value(value["accounts"].clone())
        .map_err(|e| anyhow!("账号列表格式不对：{e}"))?;
    let warnings = accounts
        .iter()
        .filter(|entry| entry.requires_reauth)
        .filter_map(|entry| entry.note.clone().map(|note| format!("{}：{note}", entry.label)))
        .collect();
    Ok(ParsedBundle {
        format: "native".into(),
        encrypted,
        exported_at,
        accounts,
        warnings,
    })
}

fn parse_cockpit(root: &Value) -> ParsedBundle {
    let mut accounts = Vec::new();
    let mut warnings = Vec::new();
    let exported_at = root["exported_at"].as_str().map(str::to_string);
    if let Some(platforms) = root["platforms"].as_object() {
        for (platform, payload) in platforms {
            let rows: Vec<Value> = if let Some(arr) = payload.as_array() {
                arr.clone()
            } else if let Some(arr) = payload
                .get("exported_data")
                .or_else(|| payload.get("data"))
                .or_else(|| payload.get("accounts"))
                .and_then(Value::as_array)
            {
                arr.clone()
            } else if let Some(obj) = payload.get("exported_data").filter(|v| v.is_object()) {
                vec![obj.clone()]
            } else {
                Vec::new()
            };
            let Some(provider) = provider_from_cockpit(platform) else {
                let count = payload["account_count"]
                    .as_u64()
                    .unwrap_or(rows.len() as u64);
                if count > 0 {
                    warnings.push(format!("跳过不支持的平台：{platform}（{count} 条）"));
                }
                continue;
            };
            for (index, row) in rows.iter().enumerate() {
                let entry = transfer_from_cockpit(provider, platform, row, index);
                if let Some(note) = &entry.note {
                    if !entry.requires_reauth {
                        warnings.push(format!("{}：{note}", entry.label));
                    }
                }
                accounts.push(entry);
            }
        }
    }
    ParsedBundle {
        format: "cockpit".into(),
        encrypted: false,
        exported_at,
        accounts,
        warnings,
    }
}

/// 顶层裸数组 / 单平台导出对象按指定平台解析（cockpit 单平台导出）。
pub fn parse_raw_array(text: &str, provider: &str) -> Result<ParsedBundle> {
    let root: Value = serde_json::from_str(text).map_err(|e| anyhow!("不是合法的 JSON：{e}"))?;
    let rows: Vec<Value> = match root {
        Value::Array(items) => items,
        Value::Object(mut map) => {
            if let Some(Value::Array(items)) = map.remove("accounts").or_else(|| map.remove("items")) {
                items
            } else {
                vec![Value::Object(map)]
            }
        }
        _ => bail!("单平台导出文件必须是 JSON 数组或对象"),
    };
    let source_platform = cockpit_platform_id(provider).unwrap_or(provider);
    let mut warnings = Vec::new();
    let accounts: Vec<TransferAccount> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let entry = transfer_from_cockpit(provider, source_platform, row, index);
            if let Some(note) = &entry.note {
                if !entry.requires_reauth {
                    warnings.push(format!("{}：{note}", entry.label));
                }
            }
            entry
        })
        .collect();
    Ok(ParsedBundle {
        format: "raw".into(),
        encrypted: false,
        exported_at: None,
        accounts,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<TransferAccount> {
        vec![
            TransferAccount {
                id: "ea3f2957".into(),
                provider: "workbuddy".into(),
                label: "Skyblueee.".into(),
                origin: "浏览器授权".into(),
                created_at: 1,
                portable: true,
                requires_reauth: false,
                credential: json!({
                    "uid": "ea3f2957",
                    "access_token": "at-1",
                    "refresh_token": "rt-1",
                    "expires_at_ms": 1_800_000_000_000i64,
                }),
                note: None,
            },
            TransferAccount {
                id: "b6e99169d96426b9".into(),
                provider: "trae".into(),
                label: "Skyblueee".into(),
                origin: "浏览器授权".into(),
                created_at: 2,
                portable: false,
                requires_reauth: true,
                credential: json!({ "ide_user_id": "1241824878408939" }),
                note: Some("设备绑定".into()),
            },
        ]
    }

    #[test]
    fn 口令加密往返且篡改后解不开() {
        let bundle = build_native(&sample(), Some("pass-123"), "0.2.6").unwrap();
        assert_eq!(bundle["encrypted"], true);
        let text = serde_json::to_string(&bundle).unwrap();
        let parsed = parse_bundle(&text, Some("pass-123")).unwrap();
        assert_eq!(parsed.format, "native");
        assert_eq!(parsed.accounts.len(), 2);
        assert_eq!(parsed.accounts[0].credential["refresh_token"], "rt-1");
        assert!(parsed.accounts[1].requires_reauth);
        assert_eq!(parsed.warnings.len(), 1);

        // 密码错
        assert!(parse_bundle(&text, Some("wrong")).is_err());
        // 缺密码
        assert!(parse_bundle(&text, None).is_err());
        // 改一个字节
        let mut tampered = bundle.clone();
        let payload = tampered["payload"].as_str().unwrap().to_string();
        let mut bytes = B64.decode(payload).unwrap();
        bytes[0] ^= 0x01;
        tampered["payload"] = json!(B64.encode(bytes));
        assert!(parse_bundle(&serde_json::to_string(&tampered).unwrap(), Some("pass-123")).is_err());
    }

    #[test]
    fn 明文导出可读且不加密() {
        let bundle = build_native(&sample(), None, "0.2.6").unwrap();
        assert_eq!(bundle["encrypted"], false);
        let parsed = parse_bundle(&serde_json::to_string(&bundle).unwrap(), None).unwrap();
        assert_eq!(parsed.accounts.len(), 2);
        assert!(!parsed.encrypted);
    }

    #[test]
    fn 更高版本的文件拒绝导入() {
        let mut bundle = build_native(&sample(), None, "0.2.6").unwrap();
        bundle["version"] = json!(FORMAT_VERSION + 1);
        let err = parse_bundle(&serde_json::to_string(&bundle).unwrap(), None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("更新的版本"));
    }

    #[test]
    fn cockpit包能被识别并映射到我们的平台() {
        let (bundle, warnings) = build_cockpit(&sample());
        assert_eq!(bundle["schema"], COCKPIT_SCHEMA);
        // Trae 没有令牌（设备绑定），不会进 cockpit 包，但必须给出说明
        assert!(warnings.iter().any(|w| w.contains("Trae")));
        let wb_row = &bundle["platforms"]["workbuddy"]["exported_data"][0];
        assert_eq!(wb_row["expires_at"], 1_800_000_000_000i64, "WorkBuddy expires_at 必须保持毫秒");
        assert!(wb_row.get("created_at").is_none(), "应交由 Cockpit payload_from_import_value 生成规范 id");
        let text = serde_json::to_string(&bundle).unwrap();
        let parsed = parse_bundle(&text, None).unwrap();
        assert_eq!(parsed.format, "cockpit");
        let providers: Vec<&str> = parsed.accounts.iter().map(|a| a.provider.as_str()).collect();
        assert_eq!(providers, vec!["workbuddy"]);
        assert_eq!(parsed.accounts[0].id, "ea3f2957");
        assert_eq!(parsed.accounts[0].credential["refresh_token"], "rt-1");
        assert_eq!(parsed.accounts[0].credential["expires_at"], 1_800_000_000_000i64);
    }

    #[test]
    fn cockpit双向契约_全平台校验() {
        let entries = vec![
            TransferAccount {
                id: "wb-uid-1".into(),
                provider: "workbuddy".into(),
                label: "WB用户".into(),
                origin: "浏览器授权".into(),
                created_at: 100,
                portable: true,
                requires_reauth: false,
                credential: json!({
                    "uid": "wb-uid-1",
                    "access_token": "wb-at",
                    "refresh_token": "wb-rt",
                    "expires_at": 1_800_000_000_000i64,
                    "domain": "www.workbuddy.cn",
                    "enterprise_id": "ent-1",
                    "email": "wb@example.com",
                }),
                note: None,
            },
            // MiniMax 真实池里 userID 仅在 account.id，不在 cred["uid"]
            TransferAccount {
                id: "mm-uid-1".into(),
                provider: "minimax".into(),
                label: "MM账号1".into(),
                origin: "浏览器授权".into(),
                created_at: 101,
                portable: true,
                requires_reauth: false,
                credential: json!({
                    "access_token": "mm-at-1",
                    "refresh_token": "mm-rt-1",
                    "expires_at_ms": 1_800_000_001_000i64,
                }),
                note: None,
            },
            TransferAccount {
                id: "mm-uid-2".into(),
                provider: "minimax".into(),
                label: "MM账号2".into(),
                origin: "浏览器授权".into(),
                created_at: 102,
                portable: true,
                requires_reauth: false,
                credential: json!({
                    "access_token": "mm-at-2",
                    "refresh_token": "mm-rt-2",
                    "expires_at_ms": 1_800_000_002_000i64,
                }),
                note: None,
            },
            TransferAccount {
                id: hash_id("qoder-uid-1"),
                provider: "qoder".into(),
                label: "Qoder用户".into(),
                origin: "设备授权登录".into(),
                created_at: 103,
                portable: true,
                requires_reauth: false,
                credential: json!({
                    "user_id": "qoder-uid-1",
                    "access_token": "dt-1",
                    "refresh_token": "drt-1",
                    "expires_at": 1_800_000_003_000i64,
                    "refresh_expires_at": 1_810_000_000_000i64,
                    "region": "cn",
                }),
                note: None,
            },
            TransferAccount {
                id: "zcode-uid-full".into(),
                provider: "zcode".into(),
                label: "ZCode完整".into(),
                origin: "本机 ZCode 登录态".into(),
                created_at: 104,
                portable: true,
                requires_reauth: false,
                credential: json!({
                    "user_id": "zcode-uid-full",
                    "jwt": "zc.jwt.token",
                    "oauth_provider": "bigmodel",
                    "access_token": "zc-oauth-at",
                    "refresh_token": "zc-oauth-rt",
                    "email": "zc@example.com",
                }),
                note: None,
            },
            // 旧版 ZCode 仅含 jwt，缺少 OAuth 令牌：必须跳过并提示，不得写出坏条目
            TransferAccount {
                id: "zcode-uid-old".into(),
                provider: "zcode".into(),
                label: "ZCode旧号".into(),
                origin: "本机 ZCode 登录态".into(),
                created_at: 105,
                portable: true,
                requires_reauth: false,
                credential: json!({ "user_id": "zcode-uid-old", "jwt": "old.jwt.token" }),
                note: None,
            },
            // Cockpit 无对应平台
            TransferAccount {
                id: "ca-1".into(),
                provider: "codearts".into(),
                label: "码道号".into(),
                origin: "浏览器授权".into(),
                created_at: 106,
                portable: true,
                requires_reauth: false,
                credential: json!({ "user_id": "ca-1", "refresh_token": "ca-rt" }),
                note: None,
            },
        ];

        let (bundle, warnings) = build_cockpit(&entries);
        assert_eq!(bundle["summary"]["platform_count"], 4);
        assert_eq!(bundle["summary"]["account_count"], 5);
        assert!(bundle["platforms"].get("qoder").is_none(), "Qoder CN 必须写到 qoder_cn，不能写到国际版 qoder");

        // 1) WorkBuddy
        let wb = &bundle["platforms"]["workbuddy"]["exported_data"][0];
        assert_eq!(wb["uid"], "wb-uid-1");
        assert_eq!(wb["domain"], "www.workbuddy.cn");
        assert_eq!(wb["enterprise_id"], "ent-1");
        assert_eq!(wb["expires_at"], 1_800_000_000_000i64);

        // 2) MiniMax 多号不碰撞 + 不写错误的 userID 到 uid（避免与 Cockpit realUserID 冲突）+ 毫秒时间戳
        let mm = bundle["platforms"]["minimaxcode"]["exported_data"].as_array().unwrap();
        assert_eq!(mm.len(), 2);
        assert_eq!(mm[0]["id"], format!("minimax_code_{}", hash_id("mm-uid-1")));
        assert_eq!(mm[1]["id"], format!("minimax_code_{}", hash_id("mm-uid-2")));
        assert_ne!(mm[0]["id"], mm[1]["id"]);
        assert!(mm[0].get("uid").is_none(), "未持有 real_user_id 时不应写 uid，避免 Cockpit 刷新报身份不一致");
        assert_eq!(mm[0]["region"], "cn");
        assert!(mm[0]["created_at"].as_i64().unwrap() > 0);
        assert!(mm[0]["last_used"].as_i64().unwrap() > 0);
        assert_eq!(mm[0]["expires_at"], 1_800_000_001_000i64);

        // 3) Qoder CN：对齐 Cockpit qoder_cn_account::import_json
        let qc = &bundle["platforms"]["qoder_cn"]["exported_data"][0];
        let info = &qc["auth_user_info_raw"];
        assert_eq!(info["id"], "qoder-uid-1");
        assert_eq!(info["token"], "dt-1");
        assert_eq!(info["refreshToken"], "drt-1");
        assert_eq!(info["expireTime"], "1800000003000");
        assert_eq!(info["refreshTokenExpireTime"], "1810000000000");
        assert_eq!(info["login_source"], "qoder_cn");

        // 4) ZCode：对齐 Cockpit struct ZcodeAccount
        let zc_arr = bundle["platforms"]["zcode"]["exported_data"].as_array().unwrap();
        assert_eq!(zc_arr.len(), 1, "缺 OAuth 令牌的旧 ZCode 不应写入");
        let zc = &zc_arr[0];
        assert_eq!(zc["provider"], "bigmodel");
        assert_eq!(zc["auth_mode"], "oauth");
        assert_eq!(zc["access_token"], "zc-oauth-at");
        assert_eq!(zc["zcode_jwt_token"], "zc.jwt.token");
        assert_eq!(zc["created_at"], 104);
        assert!(zc["last_used"].as_i64().unwrap() > 0);

        // 5) 警告清晰说明跳过原因
        assert!(warnings.iter().any(|w| w.contains("ZCode旧号") && w.contains("OAuth")));
        assert!(warnings.iter().any(|w| w.contains("码道号") && w.contains("不在 Cockpit Tools 支持范围内")));

        // 6) 反向导入往返：所有 5 条均能还原为 CheckinBox 可用凭据和正确 id
        let parsed = parse_bundle(&serde_json::to_string(&bundle).unwrap(), None).unwrap();
        assert_eq!(parsed.accounts.len(), 5);
        let back_wb = parsed.accounts.iter().find(|a| a.provider == "workbuddy").unwrap();
        assert_eq!(back_wb.id, "wb-uid-1");
        assert_eq!(back_wb.credential["domain"], "www.workbuddy.cn");
        assert_eq!(back_wb.credential["enterprise_id"], "ent-1");
        assert_eq!(back_wb.credential["expires_at"], 1_800_000_000_000i64);

        let back_mm1 = parsed
            .accounts
            .iter()
            .find(|a| a.provider == "minimax" && a.credential["access_token"] == "mm-at-1")
            .unwrap();
        assert_eq!(back_mm1.id, format!("minimax_code_{}", hash_id("mm-uid-1")));
        assert_eq!(back_mm1.credential["expires_at_ms"], 1_800_000_001_000i64);

        let back_qc = parsed.accounts.iter().find(|a| a.provider == "qoder").unwrap();
        assert_eq!(back_qc.id, hash_id("qoder-uid-1"));
        assert_eq!(back_qc.credential["access_token"], "dt-1");
        assert_eq!(back_qc.credential["refresh_token"], "drt-1");
        assert_eq!(back_qc.credential["expires_at"], 1_800_000_003_000i64);
        assert_eq!(back_qc.credential["refresh_expires_at"], 1_810_000_000_000i64);

        let back_zc = parsed.accounts.iter().find(|a| a.provider == "zcode").unwrap();
        assert_eq!(back_zc.id, "zcode-uid-full");
        assert_eq!(back_zc.credential["jwt"], "zc.jwt.token");
        assert_eq!(back_zc.credential["oauth_provider"], "bigmodel");
        assert_eq!(back_zc.credential["access_token"], "zc-oauth-at");
    }

    #[test]
    fn cockpit新版data_transfer与单平台裸数组都能导入() {
        let data_transfer = json!({
            "schema": COCKPIT_DATA_SCHEMA,
            "version": 1,
            "exported_at": "2026-12-05T10:00:00Z",
            "sections": { "accounts": true, "config": true },
            "accounts": {
                "schema": COCKPIT_SCHEMA,
                "version": 1,
                "exported_at": "2026-12-05T10:00:00Z",
                "platforms": {
                    "qoder_cn": {
                        "account_count": 1,
                        "exported_data": [{
                            "id": "qoder_scoped_abc",
                            "email": "q@example.com",
                            "user_id": "uid-q1",
                            "display_name": "QUser",
                            "auth_user_info_raw": {
                                "id": "uid-q1",
                                "token": "dt-abc",
                                "refreshToken": "drt-abc",
                                "expireTime": "1800000000000",
                                "login_source": "qoder_cn"
                            }
                        }]
                    },
                    "zcode": {
                        "account_count": 1,
                        "exported_data": [{
                            "id": "zcode_apikey_1",
                            "auth_mode": "api_key",
                            "provider": "zai",
                            "email": "api@zcode.local",
                            "api_key": "sk-xxx",
                            "access_token": "",
                            "zcode_jwt_token": "",
                            "created_at": 1,
                            "last_used": 1
                        }]
                    }
                }
            }
        });
        let parsed = parse_bundle(&serde_json::to_string(&data_transfer).unwrap(), None).unwrap();
        assert_eq!(parsed.format, "cockpit");
        assert_eq!(parsed.accounts.len(), 2);
        let q = parsed.accounts.iter().find(|a| a.provider == "qoder").unwrap();
        assert_eq!(q.credential["access_token"], "dt-abc");
        let z = parsed.accounts.iter().find(|a| a.provider == "zcode").unwrap();
        assert!(z.requires_reauth, "API Key 模式的 ZCode 缺 JWT 必须标为需重新授权");

        // 单平台裸数组（曾经因 parse_bundle 返回 Ok 导致 parse_raw_array 成死代码）
        let raw_arr = serde_json::to_string(&json!([{
            "uid": "wb-raw-1",
            "nickname": "RawWB",
            "access_token": "at-raw",
            "domain": "www.codebuddy.ai",
            "expires_at": 1_800_000_000_000i64
        }])).unwrap();
        let no_platform = parse_bundle_with_platform(&raw_arr, None, None).unwrap();
        assert_eq!(no_platform.format, "raw");
        assert!(no_platform.accounts.is_empty());
        let with_platform = parse_bundle_with_platform(&raw_arr, None, Some("workbuddy")).unwrap();
        assert_eq!(with_platform.accounts.len(), 1);
        assert_eq!(with_platform.accounts[0].id, "wb-raw-1");
        assert_eq!(with_platform.accounts[0].credential["domain"], "www.codebuddy.ai");
    }

    #[test]
    fn codearts与workbuddy原生导出保留完整续期和切号字段() {
        let ca_cred = json!({
            "source": "browser",
            "user_id": "u-ca",
            "user_name": "码道",
            "domain_id": "dom-1",
            "access_key": "ak-1",
            "secret_key": "sk-1",
            "security_token": "st-1",
            "expires_at_ms": 1_800_000_000_000i64,
            "refresh_token": "rt-1",
            "client_id": "codearts",
            "code_verifier": "ver-1",
            "dpop_private_jwk": {"kty": "EC"},
            "dpop_public_jwk": {"kty": "EC"}
        });
        let (exported, portable, reauth, _) = export_credential("codearts", &ca_cred);
        assert!(portable && !reauth);
        for key in [
            "user_id", "user_name", "domain_id", "source", "access_key", "secret_key",
            "security_token", "expires_at_ms", "refresh_token", "client_id", "code_verifier",
            "dpop_private_jwk", "dpop_public_jwk",
        ] {
            assert!(!exported[key].is_null(), "CodeArts 导出缺失关键字段 {key}");
        }
        assert_eq!(credential_expires_at_ms(&exported), 1_800_000_000_000i64);

        let wb_cred = json!({
            "uid": "wb-1",
            "access_token": "at",
            "refresh_token": "rt",
            "expires_at": 1_800_000_000_000i64,
            "domain": "www.workbuddy.cn",
            "enterprise_id": "ent-9",
        });
        let (wb_out, _, _, _) = export_credential("workbuddy", &wb_cred);
        assert_eq!(wb_out["domain"], "www.workbuddy.cn");
        assert_eq!(wb_out["enterprise_id"], "ent-9");
        assert_eq!(wb_out["expires_at"], 1_800_000_000_000i64);
        assert_eq!(credential_expires_at_ms(&wb_out), 1_800_000_000_000i64);
    }

    #[test]
    fn cockpit导入时trae被标记为需重新授权() {
        let bundle = json!({
            "schema": COCKPIT_SCHEMA,
            "version": 1,
            "exported_at": "2026-12-02T00:00:00Z",
            "summary": { "platform_count": 1, "account_count": 1 },
            "platforms": {
                "trae_cn": { "account_count": 1, "exported_data": [
                    { "id": "x", "email": "", "access_token": "at", "refresh_token": "rt", "user_id": "168680521850617" }
                ]},
                "cursor": { "account_count": 2, "exported_data": [] }
            }
        });
        let parsed = parse_bundle(&serde_json::to_string(&bundle).unwrap(), None).unwrap();
        assert_eq!(parsed.accounts.len(), 1);
        let trae = &parsed.accounts[0];
        assert_eq!(trae.provider, "trae");
        assert!(!trae.portable && trae.requires_reauth);
        assert!(parsed.warnings.iter().any(|w| w.contains("cursor")), "不支持的平台要提示");
    }

    #[test]
    fn 白名单会丢掉机器路径与设备密钥() {
        let cred = json!({
            "access_token": "at",
            "refresh_token": "rt",
            "auth_file": "C:/Users/x/.minimax/auth/prod/auth.json",
            "login_device_id": "4052129379832891",
            "device_private_key_pem": "-----BEGIN PRIVATE KEY-----",
        });
        let (minimax, portable, reauth, _) = export_credential("minimax", &cred);
        assert!(portable && !reauth);
        assert!(minimax.get("auth_file").is_none());
        let (trae, portable, reauth, _) = export_credential("trae", &cred);
        assert!(!portable && reauth);
        assert!(trae.get("access_token").is_none(), "Trae 不该导出 token");
        assert!(trae.get("device_private_key_pem").is_none());
    }

    /// 真机 **端到端演练**（会临时删掉一个账号，结束时从备份还原）：
    /// 导出 → 加密 → 从账号池删掉该账号 → 用导入实现还原 → 比对凭据 → 还原整池。
    #[test]
    #[ignore]
    fn 演练_删掉账号后能从导出文件还原() {
        let path = crate::core::paths::accounts_file();
        let backup = path.with_file_name(format!(
            "accounts.json.drill-backup-{}",
            chrono::Local::now().format("%Y%m%d-%H%M%S")
        ));
        std::fs::copy(&path, &backup).expect("备份账号池失败");
        eprintln!("[drill] 备份 -> {}", backup.display());

        // 1) 选一个"非 Trae + 有令牌"的账号做样本
        let store = crate::core::store::AccountStore::load().expect("读取账号池失败");
        let before_count = store.list().len();
        let target = store
            .list()
            .into_iter()
            .filter(|account| account.provider != "trae")
            .find_map(|account| {
                let cred = store.credential(&account.provider, &account.id).ok()?;
                let entry = account_to_transfer(&account, &cred);
                (!entry.requires_reauth).then_some((account, cred, entry))
            })
            .expect("没有可用于演练的账号");
        let (account, original_cred, entry) = target;
        eprintln!("[drill] 样本 = {} / {}", account.provider, account.label);

        // 2) 导出成加密包（写到临时文件，不进 accounts.json 目录）
        let bundle = build_native(&[entry.clone()], Some("drill-pass"), "0.2.6").unwrap();
        let bundle_text = serde_json::to_string(&bundle).unwrap();

        // 3) 模拟"新机器上没有这个账号"：从池里删掉它
        {
            let mut store = crate::core::store::AccountStore::load().unwrap();
            store.remove(&account.provider, &account.id).unwrap();
        }
        let after_delete = crate::core::store::AccountStore::load().unwrap();
        assert!(!after_delete.contains(&account.provider, &account.id));
        eprintln!("[drill] 已删除，池内 {} 条", after_delete.list().len());

        // 4) 用生产实现导入
        let mut store = crate::core::store::AccountStore::load().unwrap();
        let report = import_into(&mut store, &path, &bundle_text, Some("drill-pass"), false, None)
            .expect("导入失败");
        eprintln!(
            "[drill] 导入结果 新增={} 跳过={} 需授权={} 失败={:?}",
            report.imported, report.skipped, report.requires_reauth.len(), report.failed
        );
        assert_eq!(report.imported, 1, "应当还原 1 个账号");
        assert!(report.snapshot.as_deref().is_some_and(|p| std::path::Path::new(p).is_file()));

        // 5) 校验：账号回来了，且令牌逐字段一致
        let restored = crate::core::store::AccountStore::load().unwrap();
        assert!(restored.contains(&account.provider, &account.id), "账号没还原回来");
        let back = restored.credential(&account.provider, &account.id).unwrap();
        for key in ["access_token", "refresh_token", "token", "jwt", "sessionid", "uid", "user_id"] {
            let want = original_cred[key].as_str().unwrap_or("");
            if want.is_empty() {
                continue;
            }
            assert_eq!(back[key].as_str().unwrap_or(""), want, "{key} 不一致");
        }
        assert_eq!(restored.list().len(), before_count, "池内总数应与演练前一致");
        eprintln!("[drill] 校验通过：{} 条，令牌字段一致", restored.list().len());

        // 6) 用备份整池还原，确保演练不留痕
        std::fs::copy(&backup, &path).expect("还原账号池失败");
        let final_store = crate::core::store::AccountStore::load().unwrap();
        assert_eq!(final_store.list().len(), before_count);
        eprintln!("[drill] 已从备份还原，当前 {} 条", final_store.list().len());
    }

    /// 真机只读：导出 → 解析 → 还原凭据，确认关键令牌字段一个不丢，且能落进一个空账号池。
    #[test]
    #[ignore]
    fn 本机导出后能还原到空账号池() {
        let store = crate::core::store::AccountStore::load().expect("读取账号池失败");
        let mut originals = Vec::new();
        for account in store.list() {
            let Ok(cred) = store.credential(&account.provider, &account.id) else { continue };
            originals.push((account, cred));
        }
        let entries: Vec<TransferAccount> = originals
            .iter()
            .map(|(account, cred)| account_to_transfer(account, cred))
            .collect();
        let text = serde_json::to_string(&build_native(&entries, Some("t-pass"), "0.2.6").unwrap())
            .unwrap();
        let parsed = parse_bundle(&text, Some("t-pass")).unwrap();

        let mut restored = crate::core::store::AccountStore::default(); // detached：绝不落盘
        let mut restored_ids = Vec::new();
        for entry in &parsed.accounts {
            if entry.requires_reauth {
                continue;
            }
            let id = if entry.id.is_empty() {
                crate::core::transfer::hash_id(&entry.label)
            } else {
                entry.id.clone()
            };
            let account = crate::core::provider::Account {
                id: id.clone(),
                provider: entry.provider.clone(),
                label: entry.label.clone(),
                created_at: entry.created_at,
                last_used: None,
                origin: entry.origin.clone(),
            };
            restored.upsert(account, &transfer_to_credential(entry)).unwrap();
            restored_ids.push((entry.provider.clone(), id));
        }
        assert_eq!(restored_ids.len(), entries.iter().filter(|e| !e.requires_reauth).count());
        assert_eq!(restored.list().len(), restored_ids.len());

        // 关键令牌字段逐一比对（原凭据 vs 导入后的凭据）
        for (account, cred) in &originals {
            let Some(entry) = entries
                .iter()
                .find(|e| e.provider == account.provider && e.id == account.id)
            else {
                continue;
            };
            if entry.requires_reauth {
                continue;
            }
            let back = restored
                .credential(&account.provider, &account.id)
                .expect("导入后的账号应能读回凭据");
            for key in ["access_token", "refresh_token", "token", "jwt", "sessionid", "uid", "user_id"] {
                let before = cred[key].as_str().unwrap_or("");
                if before.is_empty() {
                    continue;
                }
                assert_eq!(back[key].as_str().unwrap_or(""), before, "{} 的 {key} 丢了", account.label);
            }
            // 机器相关字段必须被清掉
            assert!(back.get("auth_file").is_none(), "{} 不该带 auth_file", account.label);
            assert!(back.get("login_device_id").is_none());
        }
    }

    /// 真机只读：拿真实账号池做一次导出 → 加密 → 解密的往返，确认条数与端口性判定正确。
    #[test]
    #[ignore]
    fn 本机账号池导出往返() {
        let store = crate::core::store::AccountStore::load().expect("读取账号池失败");
        let entries: Vec<TransferAccount> = store
            .list()
            .iter()
            .filter_map(|account| {
                store
                    .credential(&account.provider, &account.id)
                    .ok()
                    .map(|cred| account_to_transfer(account, &cred))
            })
            .collect();
        eprintln!("[export] 池内 {} 个账号，可导出 {} 条", store.list().len(), entries.len());
        let mut dump = String::new();
        for entry in &entries {
            let fields = entry
                .credential
                .as_object()
                .map(|o| o.keys().cloned().collect::<Vec<_>>().join(","))
                .unwrap_or_default();
            dump.push_str(&format!(
                "{} | {} | portable={} reauth={} | {}\n",
                entry.provider, entry.label, entry.portable, entry.requires_reauth, fields
            ));
        }
        let _ = std::fs::write(
            std::env::temp_dir().join("checkinbox-transfer-fields.txt"),
            dump,
        );
        let bundle = build_native(&entries, Some("test-pass-123"), "0.2.6").unwrap();
        let text = serde_json::to_string(&bundle).unwrap();
        let parsed = parse_bundle(&text, Some("test-pass-123")).unwrap();
        assert_eq!(parsed.accounts.len(), entries.len());
        assert!(parsed.encrypted);
        assert!(
            !text.contains("refresh_token"),
            "加密后不应出现明文 refresh_token 字段名+值"
        );
        let (cockpit, warnings) = build_cockpit(&entries);
        eprintln!(
            "[cockpit] 平台={} 账号={} 警告={:?}",
            cockpit["summary"]["platform_count"], cockpit["summary"]["account_count"], warnings
        );
    }

    #[test]
    fn 导入时清掉机器相关字段() {        let entry = TransferAccount {
            id: "m1".into(),
            provider: "minimax".into(),
            credential: json!({"access_token": "a", "auth_file": "C:/x", "login_device_id": "1"}),
            ..Default::default()
        };
        let cred = transfer_to_credential(&entry);
        assert_eq!(cred["access_token"], "a");
        assert!(cred.get("auth_file").is_none());
        assert!(cred.get("login_device_id").is_none());
        assert_eq!(cred["cred_source"], "import");
    }
}
