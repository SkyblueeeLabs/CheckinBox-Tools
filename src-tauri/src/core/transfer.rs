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
            Value::Object(pick(&["uid", "access_token", "refresh_token", "expires_at_ms"])),
            true,
            false,
            None,
        ),
        "minimax" => (
            // `auth_file` 是本机绝对路径，故意不导
            Value::Object(pick(&[
                "uid", "user_id", "access_token", "refresh_token", "expires_at_ms", "login_epoch",
            ])),
            true,
            false,
            None,
        ),
        "qoder" => (
            Value::Object(pick(&["uid", "user_id", "access_token", "refresh_token", "expires_at_ms"])),
            true,
            false,
            None,
        ),
        "codearts" => (
            Value::Object(pick(&[
                "uid",
                "user_id",
                "user_name",
                "refresh_token",
                "dpop_private_jwk",
                "dpop_public_jwk",
            ])),
            true,
            false,
            None,
        ),
        "zcode" => (
            // ZCode 的登录态叫 `zcodejwttoken`，导入池里存成 `jwt`
            Value::Object(pick(&["jwt", "token", "uid", "user_id", "email", "expires_at_ms"])),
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
            Value::Object(pick(&["access_token", "refresh_token", "token", "uid", "user_id", "phone"])),
            true,
            false,
            Some("妙手凭据换机可用性未实测".to_string()),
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
    let has_token = ["access_token", "refresh_token", "token", "jwt", "sessionid"]
        .iter()
        .any(|key| credential[*key].as_str().map(|v| !v.is_empty()).unwrap_or(false));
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
    let parsed = match parse_bundle(text, passphrase) {
        Ok(parsed) => parsed,
        Err(err) => match platform.filter(|p| !p.is_empty()) {
            Some(provider) => parse_raw_array(text, provider)?,
            None => return Err(err),
        },
    };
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
        let has_token = ["access_token", "refresh_token", "token", "jwt", "sessionid"]
            .iter()
            .any(|key| cred[*key].as_str().map(|v| !v.is_empty()).unwrap_or(false));
        if !has_token {
            report.failed.push(format!("{}：文件里没有可用的令牌", entry.label));
            continue;
        }
        let id = if entry.id.trim().is_empty() {
            let uid = cred["uid"]
                .as_str()
                .or_else(|| cred["user_id"].as_str())
                .unwrap_or("")
                .trim();
            if entry.provider == "workbuddy" && !uid.is_empty() {
                uid.to_string()
            } else if !uid.is_empty() {
                hash_id(uid)
            } else {
                hash_id(&format!(
                    "{}:{}:{}",
                    entry.provider,
                    entry.label,
                    cred["access_token"].as_str().unwrap_or("")
                ))
            }
        } else {
            entry.id.clone()
        };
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

/// cockpit-tools 的迁移包结构（5 个平台可互通：workbuddy / minimaxcode / qoder / zcode / trae_cn）。
///
/// 返回 (包, 被跳过的说明)。Trae 的设备令牌我们**不导出**（换机用不了），
/// 所以它在 cockpit 包里会缺席 —— 这件事要如实告诉用户，不能悄悄丢。
pub fn build_cockpit(accounts: &[TransferAccount]) -> (Value, Vec<String>) {
    let mut platforms = Map::new();
    let mut count = 0usize;
    let mut warnings = Vec::new();
    for entry in accounts {
        let Some(platform) = cockpit_platform_id(&entry.provider) else {
            continue;
        };
        let Some(row) = cockpit_row(entry) else {
            warnings.push(format!(
                "{}（{}）没有可迁移的令牌，未写入 cockpit 包",
                entry.label, entry.provider
            ));
            continue;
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

fn cockpit_platform_id(provider: &str) -> Option<&'static str> {
    match provider {
        "workbuddy" => Some("workbuddy"),
        "minimax" => Some("minimaxcode"),
        "qoder" => Some("qoder"),
        "zcode" => Some("zcode"),
        "trae" => Some("trae_cn"),
        _ => None,
    }
}

fn provider_from_cockpit(platform: &str) -> Option<&'static str> {
    match platform {
        "workbuddy" | "codebuddy_cn" | "codebuddy" => Some("workbuddy"),
        "minimaxcode" => Some("minimax"),
        "qoder" => Some("qoder"),
        "zcode" => Some("zcode"),
        "trae" | "trae_cn" | "trae_solo" | "trae_solo_cn" => Some("trae"),
        _ => None,
    }
}

/// 我们的一条账号 → cockpit 单平台数组里的一行（字段名对齐它的 struct）。
fn cockpit_row(entry: &TransferAccount) -> Option<Value> {
    let cred = &entry.credential;
    let access = cred["access_token"]
        .as_str()
        .or_else(|| cred["token"].as_str())
        .or_else(|| cred["jwt"].as_str())
        .or_else(|| cred["sessionid"].as_str())?;
    if access.is_empty() {
        return None;
    }
    let mut row = json!({
        "id": entry.label,
        "email": cred["email"].as_str().unwrap_or(""),
        "access_token": access,
    });
    if let Some(rt) = cred["refresh_token"].as_str().filter(|s| !s.is_empty()) {
        row["refresh_token"] = json!(rt);
    }
    if let Some(uid) = cred["uid"].as_str().or_else(|| cred["user_id"].as_str()) {
        row["uid"] = json!(uid);
        row["user_id"] = json!(uid);
    }
    if let Some(nick) = Some(entry.label.as_str()).filter(|s| !s.is_empty()) {
        row["nickname"] = json!(nick);
    }
    if let Some(ms) = cred["expires_at_ms"].as_i64().filter(|v| *v > 0) {
        row["expires_at"] = json!(ms / 1000);
    }
    Some(row)
}

/// 账号池 id 规则（与各 provider 的 `account_from_cred` 同源：`sha256(uid)[..16]`）。
pub fn hash_id(uid: &str) -> String {
    use sha2::{Digest, Sha256};
    let hex = format!("{:x}", Sha256::digest(uid.as_bytes()));
    hex[..hex.len().min(16)].to_string()
}

/// cockpit 单平台数组里的一行 → 我们的一条账号。
fn transfer_from_cockpit(provider: &str, row: &Value, index: usize) -> TransferAccount {
    let text = |keys: &[&str]| -> String {
        keys.iter()
            .find_map(|key| row.get(*key).and_then(Value::as_str))
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let uid = text(&["uid", "user_id", "userId", "id"]);
    let label = {
        let nickname = text(&["nickname", "name", "screen_name"]);
        if nickname.is_empty() {
            if uid.is_empty() {
                format!("{} 账号 {}", provider, index + 1)
            } else {
                format!("{}…", uid.chars().take(8).collect::<String>())
            }
        } else {
            nickname
        }
    };
    let mut credential = Map::new();
    for key in ["access_token", "refresh_token", "token", "uid", "user_id", "email"] {
        if let Some(value) = row.get(key).filter(|v| v.is_string() && v.as_str() != Some("")) {
            credential.insert(key.to_string(), value.clone());
        }
    }
    if let Some(sec) = row.get("expires_at").and_then(Value::as_i64).filter(|v| *v > 0) {
        credential.insert("expires_at_ms".into(), json!(sec * 1000));
    }
    let portable = provider != "trae";
    let id = if provider == "workbuddy" && !uid.is_empty() {
        uid.clone()
    } else if !uid.is_empty() {
        crate::core::transfer::hash_id(&uid)
    } else {
        crate::core::transfer::hash_id(&format!("{provider}:{index}:{}", text(&["access_token"])))
    };
    TransferAccount {
        id,
        provider: provider.to_string(),
        label,
        origin: "cockpit-tools 导入".to_string(),
        created_at: chrono::Utc::now().timestamp(),
        portable,
        requires_reauth: !portable,
        credential: Value::Object(credential),
        note: (!portable).then(|| "Trae 令牌按设备绑定，换机器需重新授权".to_string()),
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
    if root.is_array() {
        // cockpit 单平台导出的裸数组：平台需要调用方指定
        return Ok(ParsedBundle {
            format: "raw".into(),
            encrypted: false,
            exported_at: None,
            accounts: Vec::new(),
            warnings: vec![format!(
                "这是一个包含 {} 条的裸数组（单平台导出），导入时需要指定平台",
                root.as_array().map(Vec::len).unwrap_or(0)
            )],
        });
    }
    bail!("认不出这个文件的格式（既不是 CheckinBox 也不是 cockpit-tools 的账号包）")
}

fn parse_native(root: &Value, passphrase: Option<&str>) -> Result<ParsedBundle> {
    let version = root["version"].as_u64().unwrap_or(0);
    if version > u64::from(FORMAT_VERSION) {
        bail!("这个文件来自更新的版本（v{version}），请先升级 CheckinBox 再导入");
    }
    let exported_at = root["exportedAt"].as_str().map(str::to_string);
    let encrypted = root["encrypted"].as_bool().unwrap_or(false);
    let value = if encrypted {
        let Some(pass) = passphrase.filter(|p| !p.is_empty()) else {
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
            let Some(provider) = provider_from_cockpit(platform) else {
                let count = payload["account_count"].as_u64().unwrap_or(0);
                if count > 0 {
                    warnings.push(format!("跳过不支持的平台：{platform}（{count} 条）"));
                }
                continue;
            };
            let rows = payload["exported_data"].as_array().cloned().unwrap_or_default();
            for (index, row) in rows.iter().enumerate() {
                accounts.push(transfer_from_cockpit(provider, row, index));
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

/// 顶层裸数组按指定平台解析（cockpit 单平台导出）。
pub fn parse_raw_array(text: &str, provider: &str) -> Result<ParsedBundle> {
    let rows: Vec<Value> = serde_json::from_str(text).map_err(|e| anyhow!("不是合法的 JSON 数组：{e}"))?;
    Ok(ParsedBundle {
        format: "raw".into(),
        encrypted: false,
        exported_at: None,
        accounts: rows
            .iter()
            .enumerate()
            .map(|(index, row)| transfer_from_cockpit(provider, row, index))
            .collect(),
        warnings: Vec::new(),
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
        assert!(warnings.iter().any(|w| w.contains("trae")));
        let text = serde_json::to_string(&bundle).unwrap();
        let parsed = parse_bundle(&text, None).unwrap();
        assert_eq!(parsed.format, "cockpit");
        let providers: Vec<&str> = parsed.accounts.iter().map(|a| a.provider.as_str()).collect();
        assert_eq!(providers, vec!["workbuddy"]);
        assert_eq!(parsed.accounts[0].credential["refresh_token"], "rt-1");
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
