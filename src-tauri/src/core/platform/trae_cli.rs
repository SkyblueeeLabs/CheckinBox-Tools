//! Trae CLI（`traecli` / `traex`）登录态同步 —— 支持 Windows 与 macOS。
//!
//! 方案：直接把当前账号池凭据写入 Trae CLI 的标准文件登录态 `~/.trae/cli/auth.json`
//! （遵循 `TRAE_HOME` / `TRAECLI_HOME` 环境变量），按常规个人账号登录格式
//! （`credential_kind = "cloud_ide_jwt"`、`login_method = "trae_personal_browser"`、
//! 附带 ECDSA P-256 `personal_device` 设备密钥以便 CLI 自身也能刷新 token），
//! **不写 `app_source`、不调用 `login --from-app`**。
//!
//! 为什么不用 `traecli login --from-app`：
//!   1. `--from-app` 会写入 `cli/app-credential-sources.json` 并强制开启凭据目录
//!      `deny_read` 保护，官方设计上会直接禁用 Windows 下的 Shell 执行、MCP 与扩展工具；
//!   2. Trae CLI 0.225.0 在 Windows 上加载 `AGENTS.md` 时要求沙箱强制执行 `deny_read`
//!      split carveout，而 Windows 沙箱后端（无论 unelevated 还是 elevated）均不支持，
//!      导致 `traecli` 刚进 TUI 就闪退。
//!
//! 直写 `~/.trae/cli/auth.json` 完全绕开上述限制：
//!   * 保留完整 Shell / MCP 能力，与本机 ChatGPT（Codex）沙箱互不冲突；
//!   * 毫秒级原子写盘，无需拉起 `traex` 子进程、无需维护影子 App 目录；
//!   * 若机器此前跑过 `--from-app`，同步时自动把 `traecli.toml` 的
//!     `cli_auth_credentials_store` 切回 `"file"`、清理残留的
//!     `app-credential-sources.json` 与旧版影子目录。

use super::CliSyncReport;
use crate::core::paths::atomic_write;
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use chrono::{DateTime, SecondsFormat, Utc};
use p256::ecdsa::SigningKey;
use p256::pkcs8::{DecodePrivateKey, EncodePrivateKey};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const DEFAULT_API_HOST: &str = "https://api.trae.cn";
const LEGACY_SHADOW_DIR: &str = "trae_cli_appdata";
const AUTH_FILE: &str = "auth.json";
const CONFIG_FILE: &str = "traecli.toml";
const APP_SOURCES_FILE: &str = "app-credential-sources.json";

/// 当前平台是否支持同步 Trae CLI 登录态（Windows 与 macOS 均使用 `~/.trae/cli/auth.json`）。
pub fn supported() -> bool {
    cfg!(any(target_os = "windows", target_os = "macos"))
}

fn operation_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn non_empty_env(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn trae_home() -> Option<PathBuf> {
    non_empty_env("TRAE_HOME").or_else(|| dirs::home_dir().map(|home| home.join(".trae")))
}

fn traecli_home() -> Option<PathBuf> {
    non_empty_env("TRAECLI_HOME").or_else(|| trae_home().map(|home| home.join("cli")))
}

fn legacy_shadow_dir() -> PathBuf {
    crate::core::paths::data_dir().join(LEGACY_SHADOW_DIR)
}

/// 定位本机 Trae CLI 可执行文件（用于前置检查是否已安装）。
pub fn find_traecli() -> Option<PathBuf> {
    if !supported() {
        return None;
    }
    let mut dirs: Vec<PathBuf> = Vec::new();
    #[cfg(target_os = "windows")]
    if let Some(local) = non_empty_env("LOCALAPPDATA") {
        dirs.push(local.join("Programs").join("TraeCLI").join("bin"));
        dirs.push(local.join("TraeCLI").join("current"));
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = dirs::home_dir() {
            dirs.push(home.join(".local").join("bin"));
            dirs.push(home.join(".trae").join("bin"));
        }
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
    }
    if let Some(install) = non_empty_env("TRAECLI_INSTALL_DIR") {
        dirs.push(install);
    }
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }

    #[cfg(target_os = "windows")]
    const NAMES: &[&str] = &["traex.exe", "traecli.exe", "traecli.cmd"];
    #[cfg(not(target_os = "windows"))]
    const NAMES: &[&str] = &["traecli", "traex"];

    for dir in dirs {
        for name in NAMES {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn is_installed() -> bool {
    if !supported() {
        return false;
    }
    if find_traecli().is_some() {
        return true;
    }
    traecli_home().is_some_and(|dir| dir.is_dir())
}

/// 开启开关但客户端当前没有登录账号时的前置检查。
pub fn check_ready_for_enable() -> Result<(), String> {
    if !supported() {
        return Err("Trae CLI 登录态同步当前仅支持 Windows 与 macOS".to_string());
    }
    if !is_installed() {
        return Err("未检测到 Trae CLI（未找到 traecli 命令或 ~/.trae/cli 目录），请先安装后再开启同步".to_string());
    }
    Ok(())
}

fn cred_str<'a>(cred: &'a Value, key: &str) -> Option<&'a str> {
    cred.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn rfc3339_from_ms(ms: i64) -> Option<String> {
    if ms <= 0 {
        return None;
    }
    DateTime::<Utc>::from_timestamp_millis(ms)
        .map(|dt| dt.to_rfc3339_opts(SecondsFormat::Secs, true))
}

fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// 把账号池里的 ECDSA P-256 设备身份转成 Trae CLI `personal_device` 结构。
///
/// 实测 Trae CLI 0.225.0（`login/src/trae_personal_api.rs`）要求：
///   * `private_key_pkcs8`：PKCS#8 DER 的标准 Base64；
///   * `public_key_uncompressed`：65 字节未压缩 X9.62 公钥（`0x04 || X || Y`）的标准 Base64；
///   * `platform_code`：`"SOLO_PC"`（SOLO 线）或 `"IDE_PC"`（IDE 线）。
fn build_personal_device(cred: &Value) -> Option<Value> {
    let device_id = cred_str(cred, "login_device_id")
        .or_else(|| cred_str(cred, "checkin_device_id"))
        .or_else(|| cred_str(cred, "device_id"))?;
    let machine_id = cred_str(cred, "machine_id")?;
    let private_pem = cred_str(cred, "device_private_key_pem")?;

    let signing_key = SigningKey::from_pkcs8_pem(private_pem).ok()?;
    let pkcs8_der = signing_key.to_pkcs8_der().ok()?;
    let public_uncompressed = signing_key.verifying_key().to_encoded_point(false);
    let public_bytes = public_uncompressed.as_bytes();
    if public_bytes.len() != 65 || public_bytes[0] != 0x04 {
        return None;
    }

    let platform_code = if cred_str(cred, "product_line") == Some("solo") {
        "SOLO_PC"
    } else {
        "IDE_PC"
    };

    Some(json!({
        "device_id": device_id,
        "machine_id": machine_id,
        "platform_code": platform_code,
        "private_key_pkcs8": B64.encode(pkcs8_der.as_bytes()),
        "public_key_uncompressed": B64.encode(public_bytes),
    }))
}

fn build_trae_auth_entry(cred: &Value) -> Result<Value, String> {
    let access_token = cred_str(cred, "access_token")
        .ok_or_else(|| "当前 Trae 账号缺少可用的 access_token".to_string())?;
    let user_id = cred_str(cred, "user_id")
        .or_else(|| cred_str(cred, "ide_user_id"))
        .ok_or_else(|| "当前 Trae 账号缺少 user_id".to_string())?;
    let region = cred_str(cred, "region").unwrap_or("CN");

    let mut trae = serde_json::Map::new();
    trae.insert("access_token".to_string(), json!(access_token));
    if let Some(refresh_token) = cred_str(cred, "refresh_token") {
        trae.insert("refresh_token".to_string(), json!(refresh_token));
    }
    if let Some(ms) = cred.get("expires_at_ms").and_then(Value::as_i64) {
        if let Some(iso) = rfc3339_from_ms(ms) {
            trae.insert("expires_at".to_string(), json!(iso));
        }
    }
    trae.insert("user_id".to_string(), json!(user_id));
    if let Some(email) = cred_str(cred, "email") {
        trae.insert("user_email".to_string(), json!(email));
    }
    trae.insert("region".to_string(), json!(region));
    trae.insert("version".to_string(), json!(2));
    trae.insert("credential_kind".to_string(), json!("cloud_ide_jwt"));
    trae.insert("login_method".to_string(), json!("trae_personal_browser"));

    if let Some(host) = cred_str(cred, "host") {
        let trimmed = host.trim_end_matches('/');
        if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case(DEFAULT_API_HOST) {
            trae.insert(
                "endpoints".to_string(),
                json!({ "account_api_host": trimmed }),
            );
        }
    }

    if let Some(device) = build_personal_device(cred) {
        trae.insert("personal_device".to_string(), device);
    }

    Ok(Value::Object(trae))
}

fn read_optional_file(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(format!("读取 Trae CLI 文件失败（{}）：{err}", path.display())),
    }
}

fn parse_auth_doc(raw: Option<&str>) -> Result<Value, String> {
    let Some(text) = raw.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(json!({}));
    };
    let value: Value =
        serde_json::from_str(text).map_err(|_| "Trae CLI 的 auth.json 不是有效 JSON".to_string())?;
    if !value.is_object() {
        return Err("Trae CLI 的 auth.json 顶层不是对象".to_string());
    }
    Ok(value)
}

fn merge_auth_doc(existing: Option<&str>, trae_entry: Value, last_refresh: &str) -> Result<Value, String> {
    let mut doc = parse_auth_doc(existing)?;
    let obj = doc
        .as_object_mut()
        .ok_or_else(|| "Trae CLI 的 auth.json 顶层不是对象".to_string())?;
    obj.insert("auth_mode".to_string(), json!("trae"));
    obj.insert("trae".to_string(), trae_entry);
    obj.insert("last_refresh".to_string(), json!(last_refresh));
    Ok(doc)
}

fn restore_file(path: &Path, previous: Option<&str>) {
    if let Some(previous) = previous {
        let _ = atomic_write(path, previous.as_bytes());
    } else {
        let _ = std::fs::remove_file(path);
    }
}

/// 若 `traecli.toml` 顶层显式配置了非 `"file"` 的 `cli_auth_credentials_store`
/// （例如此前跑过 `login --from-app` 被写成了 `"keyring"`），则原地改回 `"file"`，
/// 让 Trae CLI 直接读取 `cli/auth.json`，保留其它配置与注释不变。
fn ensure_file_credentials_store(toml_path: &Path) -> Result<bool, String> {
    let Some(raw) = read_optional_file(toml_path)? else {
        return Ok(false);
    };
    let line_ending = if raw.contains("\r\n") { "\r\n" } else { "\n" };
    let trailing_newline = raw.ends_with('\n');
    let mut in_table = false;
    let mut changed = false;
    let mut out_lines: Vec<String> = Vec::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty() && !trimmed.starts_with('#') && trimmed.starts_with('[') {
            in_table = true;
        }
        if !in_table {
            if let Some(rest) = trimmed.strip_prefix("cli_auth_credentials_store") {
                let rest = rest.trim_start();
                if let Some(after_eq) = rest.strip_prefix('=') {
                    let value_part = after_eq
                        .split('#')
                        .next()
                        .unwrap_or("")
                        .trim();
                    if value_part == "\"file\"" || value_part == "'file'" {
                        out_lines.push(line.to_string());
                        continue;
                    }
                    let comment = after_eq
                        .find('#')
                        .map(|idx| format!(" {}", &after_eq[idx..].trim_end()))
                        .unwrap_or_default();
                    let indent_len = line.len() - line.trim_start().len();
                    let indent = &line[..indent_len];
                    out_lines.push(format!(
                        "{indent}cli_auth_credentials_store = \"file\"{comment}"
                    ));
                    changed = true;
                    continue;
                }
            }
        }
        out_lines.push(line.to_string());
    }

    if !changed {
        return Ok(false);
    }
    let mut updated = out_lines.join(line_ending);
    if trailing_newline {
        updated.push_str(line_ending);
    }
    atomic_write(toml_path, updated.as_bytes())
        .map_err(|err| format!("更新 Trae CLI 凭据存储配置失败：{err}"))?;
    Ok(true)
}

fn normalized_path(raw: &str) -> String {
    raw.trim()
        .trim_start_matches("\\\\?\\")
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

fn remove_legacy_shadow_artifacts(cli_home: &Path, shadow: &Path) {
    // 清理旧版 `--from-app` 留下的凭据来源保护文件（留着会触发 Windows 沙箱报错并禁用 Shell/MCP）。
    let sources = cli_home.join(APP_SOURCES_FILE);
    let _ = std::fs::remove_file(&sources);
    if shadow.exists() {
        let _ = std::fs::remove_dir_all(shadow);
    }
}

fn remove_shadow_entry_from_sources(sources: &Path, shadow: &Path) {
    let Ok(raw) = std::fs::read_to_string(sources) else {
        return;
    };
    let Ok(mut value) = serde_json::from_str::<Value>(&raw) else {
        return;
    };
    let target = normalized_path(&shadow.to_string_lossy());
    let Some(directories) = value.get_mut("directories").and_then(Value::as_array_mut) else {
        return;
    };
    let before = directories.len();
    directories.retain(|entry| {
        entry
            .as_str()
            .map(|raw| normalized_path(raw) != target)
            .unwrap_or(true)
    });
    if directories.len() == before {
        return;
    }
    if directories.is_empty() {
        let _ = std::fs::remove_file(sources);
    } else if let Ok(text) = serde_json::to_string(&value) {
        let _ = atomic_write(sources, text.as_bytes());
    }
}

fn sync_account_at(
    trae_home: &Path,
    cli_home: &Path,
    legacy_shadow: &Path,
    cred: &Value,
) -> Result<CliSyncReport, String> {
    let trae_entry = build_trae_auth_entry(cred)?;
    let expected_token = trae_entry["access_token"]
        .as_str()
        .unwrap_or("")
        .to_string();

    if !cli_home.is_dir() {
        std::fs::create_dir_all(cli_home)
            .map_err(|err| format!("创建 Trae CLI 配置目录失败：{err}"))?;
    }

    let auth_path = cli_home.join(AUTH_FILE);
    let previous = read_optional_file(&auth_path)?;
    let merged = merge_auth_doc(previous.as_deref(), trae_entry, &now_rfc3339())?;
    let serialized = serde_json::to_string_pretty(&merged)
        .map_err(|err| format!("生成 Trae CLI 认证配置失败：{err}"))?;

    if let Err(err) = atomic_write(&auth_path, serialized.as_bytes()) {
        restore_file(&auth_path, previous.as_deref());
        return Err(format!("写入 Trae CLI 认证文件失败：{err}"));
    }

    // 回读校验：确保落盘完整且 token 与目标账号一致。
    let verified = read_optional_file(&auth_path)
        .and_then(|raw| parse_auth_doc(raw.as_deref()))
        .ok()
        .is_some_and(|doc| {
            doc["auth_mode"].as_str() == Some("trae")
                && doc["trae"]["access_token"].as_str() == Some(expected_token.as_str())
        });
    if !verified {
        restore_file(&auth_path, previous.as_deref());
        return Err("写入 Trae CLI 认证文件后校验失败，已恢复原文件".to_string());
    }

    // 若此前用过 `--from-app`，`traecli.toml` 里会被写成 `keyring`，切回 `"file"` 才能读取 auth.json。
    let toml_path = trae_home.join(CONFIG_FILE);
    if let Err(err) = ensure_file_credentials_store(&toml_path) {
        restore_file(&auth_path, previous.as_deref());
        return Err(err);
    }

    remove_legacy_shadow_artifacts(cli_home, legacy_shadow);

    Ok(CliSyncReport::synced(
        "Trae CLI 登录态已同步为当前账号；已打开的 CLI 会话重开后生效",
    ))
}

/// 把当前 Trae 账号同步给 Trae CLI（直写 `~/.trae/cli/auth.json`）。
pub fn sync_account(cred: &Value) -> Result<CliSyncReport, String> {
    if !supported() {
        return Err("Trae CLI 登录态同步当前仅支持 Windows 与 macOS".to_string());
    }
    let _guard = operation_lock()
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    if !is_installed() {
        return Ok(CliSyncReport::skipped(
            "未检测到 Trae CLI，本次未同步 CLI 登录态",
        ));
    }
    let home = trae_home().ok_or_else(|| "无法定位用户目录（TRAE_HOME）".to_string())?;
    let cli = traecli_home().ok_or_else(|| "无法定位 Trae CLI 数据目录".to_string())?;
    sync_account_at(&home, &cli, &legacy_shadow_dir(), cred)
}

fn auth_matches_account(doc: &Value, old_creds: &[&Value], new_cred: &Value) -> bool {
    if doc["auth_mode"].as_str() != Some("trae") {
        return false;
    }
    let current_uid = doc["trae"]["user_id"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let target_uids = [cred_str(new_cred, "user_id"), cred_str(new_cred, "ide_user_id")];
    if let Some(uid) = current_uid {
        if target_uids.iter().flatten().any(|target| *target == uid) {
            return true;
        }
    }
    let current_token = doc["trae"]["access_token"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if let Some(token) = current_token {
        if old_creds
            .iter()
            .filter_map(|cred| cred_str(cred, "access_token"))
            .any(|old| old == token)
        {
            return true;
        }
    }
    false
}

fn sync_refreshed_account_at(
    trae_home: &Path,
    cli_home: &Path,
    legacy_shadow: &Path,
    old_creds: &[&Value],
    new_cred: &Value,
) -> Result<bool, String> {
    let Some(new_token) = cred_str(new_cred, "access_token") else {
        return Ok(false);
    };
    let auth_path = cli_home.join(AUTH_FILE);
    let Some(raw) = read_optional_file(&auth_path)? else {
        return Ok(false);
    };
    let doc = parse_auth_doc(Some(&raw))?;
    if !auth_matches_account(&doc, old_creds, new_cred) {
        return Ok(false);
    }
    if doc["trae"]["access_token"].as_str() == Some(new_token) {
        return Ok(false);
    }
    let report = sync_account_at(trae_home, cli_home, legacy_shadow, new_cred)?;
    Ok(report.action == "synced")
}

/// 续期后同步：只有 `auth.json` 当前仍是同一个账号（或持旧 token）时才更新，
/// 避免覆盖用户在 Trae CLI 里手动切换的其它账号。
pub fn sync_refreshed_account(old_creds: &[&Value], new_cred: &Value) -> Result<bool, String> {
    if !supported() || !is_installed() {
        return Ok(false);
    }
    let _guard = operation_lock()
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    let Some(home) = trae_home() else {
        return Ok(false);
    };
    let Some(cli) = traecli_home() else {
        return Ok(false);
    };
    sync_refreshed_account_at(&home, &cli, &legacy_shadow_dir(), old_creds, new_cred)
}

/// 关闭同步开关时的收尾：保留用户当前 `auth.json` 正常登录态，仅清理旧版影子目录残留。
pub fn cleanup_after_disable() -> Result<bool, String> {
    if !supported() {
        return Ok(false);
    }
    let _guard = operation_lock()
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    let shadow = legacy_shadow_dir();
    if let Some(cli) = traecli_home() {
        remove_shadow_entry_from_sources(&cli.join(APP_SOURCES_FILE), &shadow);
    }
    if shadow.exists() {
        return Ok(std::fs::remove_dir_all(&shadow).is_ok());
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::pkcs8::LineEnding;
    use tempfile::tempdir;

    fn test_p256_pem() -> (String, SigningKey) {
        let key = SigningKey::from_slice(&[7u8; 32]).unwrap();
        let pem = key.to_pkcs8_pem(LineEnding::LF).unwrap().to_string();
        (pem, key)
    }

    fn sample_cred(token: &str, uid: &str) -> Value {
        let (pem, _) = test_p256_pem();
        json!({
            "access_token": token,
            "refresh_token": "rt-123",
            "expires_at_ms": 1_800_000_000_000_i64,
            "user_id": uid,
            "email": "user@example.com",
            "region": "CN",
            "host": "https://api.trae.cn",
            "product_line": "ide",
            "login_device_id": "1234567890123456",
            "machine_id": "abcd".repeat(16),
            "device_private_key_pem": pem,
        })
    }

    #[test]
    fn 写入auth_json并正确编码P256设备密钥与保留其它凭据() {
        let dir = tempdir().unwrap();
        let home = dir.path().join(".trae");
        let cli = home.join("cli");
        let shadow = dir.path().join("shadow");
        std::fs::create_dir_all(&cli).unwrap();
        std::fs::create_dir_all(&shadow).unwrap();

        // 已有 OpenAI 凭据与旧版 --from-app 残留
        std::fs::write(
            cli.join(AUTH_FILE),
            r#"{"OPENAI_API_KEY":"sk-keep","auth_mode":"openai"}"#,
        )
        .unwrap();
        std::fs::write(
            cli.join(APP_SOURCES_FILE),
            r#"{"directories":["C:\\old\\shadow"]}"#,
        )
        .unwrap();
        std::fs::write(
            home.join(CONFIG_FILE),
            "cli_auth_credentials_store = \"keyring\"\r\n\r\n[features]\r\nsecret_auth_storage = true\r\n",
        )
        .unwrap();

        let cred = sample_cred("jwt-new", "u-100");
        let report = sync_account_at(&home, &cli, &shadow, &cred).unwrap();
        assert_eq!(report.action, "synced");

        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(cli.join(AUTH_FILE)).unwrap()).unwrap();
        assert_eq!(saved["OPENAI_API_KEY"], "sk-keep");
        assert_eq!(saved["auth_mode"], "trae");
        assert_eq!(saved["trae"]["access_token"], "jwt-new");
        assert_eq!(saved["trae"]["refresh_token"], "rt-123");
        assert_eq!(saved["trae"]["user_id"], "u-100");
        assert_eq!(saved["trae"]["user_email"], "user@example.com");
        assert_eq!(saved["trae"]["region"], "CN");
        assert_eq!(saved["trae"]["version"], 2);
        assert_eq!(saved["trae"]["credential_kind"], "cloud_ide_jwt");
        assert_eq!(saved["trae"]["login_method"], "trae_personal_browser");
        assert!(saved["trae"].get("app_source").is_none());
        assert!(saved["trae"].get("endpoints").is_none());

        // 验证 personal_device 密钥编码能完整还原出同一把 P-256 密钥
        let pd = &saved["trae"]["personal_device"];
        assert_eq!(pd["device_id"], "1234567890123456");
        assert_eq!(pd["platform_code"], "IDE_PC");
        let der = B64.decode(pd["private_key_pkcs8"].as_str().unwrap()).unwrap();
        let pub_bytes = B64
            .decode(pd["public_key_uncompressed"].as_str().unwrap())
            .unwrap();
        assert_eq!(pub_bytes.len(), 65);
        assert_eq!(pub_bytes[0], 0x04);
        let parsed = SigningKey::from_pkcs8_der(&der).unwrap();
        let (_, expected_key) = test_p256_pem();
        assert_eq!(parsed.to_bytes(), expected_key.to_bytes());
        assert_eq!(
            parsed.verifying_key().to_encoded_point(false).as_bytes(),
            pub_bytes.as_slice()
        );

        // 验证 traecli.toml 被切回 file 且保留其它配置，旧残留被清理
        let toml = std::fs::read_to_string(home.join(CONFIG_FILE)).unwrap();
        assert!(toml.contains("cli_auth_credentials_store = \"file\""));
        assert!(toml.contains("secret_auth_storage = true"));
        assert!(!cli.join(APP_SOURCES_FILE).exists());
        assert!(!shadow.exists());
    }

    #[test]
    fn 缺少设备密钥时优雅省略personal_device仍可同步() {
        let dir = tempdir().unwrap();
        let home = dir.path().join(".trae");
        let cli = home.join("cli");
        let shadow = dir.path().join("shadow");
        let cred = json!({
            "access_token": "jwt-only",
            "user_id": "u-200",
        });
        let report = sync_account_at(&home, &cli, &shadow, &cred).unwrap();
        assert_eq!(report.action, "synced");
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(cli.join(AUTH_FILE)).unwrap()).unwrap();
        assert_eq!(saved["trae"]["access_token"], "jwt-only");
        assert!(saved["trae"].get("personal_device").is_none());
    }

    #[test]
    fn traecli_toml未配置或已是file时不改文件且不误改子表同名键() {
        let dir = tempdir().unwrap();
        let toml = dir.path().join(CONFIG_FILE);

        // 文件不存在：不创建
        assert!(!ensure_file_credentials_store(&toml).unwrap());
        assert!(!toml.exists());

        // 无该顶层键，但子表有同名键：不改写
        let content = "[custom]\ncli_auth_credentials_store = \"keyring\"\n";
        std::fs::write(&toml, content).unwrap();
        assert!(!ensure_file_credentials_store(&toml).unwrap());
        assert_eq!(std::fs::read_to_string(&toml).unwrap(), content);

        // 顶层已是 file：不改写
        let file_content = "cli_auth_credentials_store = \"file\" # keep\n";
        std::fs::write(&toml, file_content).unwrap();
        assert!(!ensure_file_credentials_store(&toml).unwrap());
        assert_eq!(std::fs::read_to_string(&toml).unwrap(), file_content);

        // 顶层是 auto 且带注释：改为 file 并保留注释
        std::fs::write(&toml, "cli_auth_credentials_store = \"auto\" # note\n[tui]\ntheme = \"dark\"\n").unwrap();
        assert!(ensure_file_credentials_store(&toml).unwrap());
        assert_eq!(
            std::fs::read_to_string(&toml).unwrap(),
            "cli_auth_credentials_store = \"file\" # note\n[tui]\ntheme = \"dark\"\n"
        );
    }

    #[test]
    fn 续期同步只更新同一账号不覆盖用户手动切换的其它账号() {
        let dir = tempdir().unwrap();
        let home = dir.path().join(".trae");
        let cli = home.join("cli");
        let shadow = dir.path().join("shadow");

        let old_cred = sample_cred("jwt-old", "u-100");
        sync_account_at(&home, &cli, &shadow, &old_cred).unwrap();

        // 同账号续期 → 更新
        let new_cred = sample_cred("jwt-fresh", "u-100");
        assert!(
            sync_refreshed_account_at(&home, &cli, &shadow, &[&old_cred], &new_cred).unwrap()
        );
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(cli.join(AUTH_FILE)).unwrap()).unwrap();
        assert_eq!(saved["trae"]["access_token"], "jwt-fresh");

        // 相同 token 再次触发 → 跳过
        assert!(
            !sync_refreshed_account_at(&home, &cli, &shadow, &[&old_cred], &new_cred).unwrap()
        );

        // 别的账号续期 → 不覆盖
        let other_old = sample_cred("jwt-other-old", "u-999");
        let other_new = sample_cred("jwt-other-new", "u-999");
        assert!(
            !sync_refreshed_account_at(&home, &cli, &shadow, &[&other_old], &other_new).unwrap()
        );
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(cli.join(AUTH_FILE)).unwrap()).unwrap();
        assert_eq!(saved["trae"]["access_token"], "jwt-fresh");
        assert_eq!(saved["trae"]["user_id"], "u-100");
    }

    #[test]
    fn 清理旧影子来源条目只移除影子路径() {
        let dir = tempdir().unwrap();
        let sources = dir.path().join(APP_SOURCES_FILE);
        let shadow = dir.path().join("CheckinBox").join(LEGACY_SHADOW_DIR);
        let raw = json!({
            "directories": [
                format!(r"\\?\{}", shadow.display()),
            ]
        });
        std::fs::write(&sources, serde_json::to_string(&raw).unwrap()).unwrap();
        remove_shadow_entry_from_sources(&sources, &shadow);
        // 列表清空后直接删掉文件
        assert!(!sources.exists());
    }

    #[test]
    #[ignore = "依赖本机 Trae CN 客户端登录态与 Trae CLI，手动跑：cargo test --lib -- --ignored 本机Trae账号实机同步到TraeCLI --nocapture"]
    fn 本机Trae账号实机同步到TraeCLI() {
        let (_account, cred) =
            crate::providers::trae::read_local_account().expect("本机 Trae CN 客户端未登录");
        let report = sync_account(&cred).expect("同步 Trae CLI 登录态失败");
        assert_eq!(report.action, "synced", "report={report:?}");

        let cli = find_traecli().expect("未找到本机 traecli 可执行文件");
        let status_out = std::process::Command::new(&cli)
            .args(["login", "status"])
            .output()
            .expect("运行 traecli login status 失败");
        assert!(
            status_out.status.success(),
            "login status 失败：stdout={} stderr={}",
            String::from_utf8_lossy(&status_out.stdout),
            String::from_utf8_lossy(&status_out.stderr),
        );

        let prompt_out = std::process::Command::new(&cli)
            .args(["debug", "prompt-input"])
            .output()
            .expect("运行 traecli debug prompt-input 失败");
        let stdout = String::from_utf8_lossy(&prompt_out.stdout);
        let stderr = String::from_utf8_lossy(&prompt_out.stderr);
        assert!(
            prompt_out.status.success(),
            "debug prompt-input 失败：stderr={stderr}"
        );
        assert!(
            stdout.contains("AGENTS.md"),
            "未检测到正常加载 AGENTS.md"
        );
        assert!(
            !stderr.contains("App credential files are protected"),
            "不应出现 --from-app 凭据保护受限警告：{stderr}"
        );
    }
}
