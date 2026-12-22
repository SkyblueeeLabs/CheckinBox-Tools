//! CodeBuddy CLI（`codebuddy` 命令）登录态同步 —— 支持 Windows 与 macOS。
//!
//! 实现思路参考 workbuddy-shift（MIT，https://github.com/magicapple123/workbuddy-shift）：
//! 不直接改写 CLI 自己的 `Tencent-Cloud.coding-copilot.info` 登录文件，而是在
//! `~/.codebuddy/settings.json` 的 `env.CODEBUDDY_AUTH_TOKEN` 写入当前 WorkBuddy
//! 账号的 access token，并同步国内站环境（`CODEBUDDY_INTERNET_ENVIRONMENT=internal`）。
//! CLI 会优先使用该 token 作为 Bearer 凭据（`CODEBUDDY_AUTH_TOKEN` 优先级高于 Keychain
//! 登录态）；本工具在 WorkBuddy 续期后会把新 token 同步过去，避免 CLI 继续拿旧 token。
//!
//! macOS 与 Windows 的 `~/.codebuddy` 目录结构、settings.json 与 local_storage 缓存命名
//! 完全一致（CLI 2.191.3 实测可用），因此两端共用同一套实现。

use crate::core::paths::atomic_write;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const SETTINGS_DIR: &str = ".codebuddy";
const SETTINGS_FILE: &str = "settings.json";
const SESSIONS_DIR: &str = "sessions";
const AUTH_TOKEN_KEY: &str = "CODEBUDDY_AUTH_TOKEN";
const INTERNET_ENV_KEY: &str = "CODEBUDDY_INTERNET_ENVIRONMENT";
const BASE_URL_KEY: &str = "CODEBUDDY_BASE_URL";
const CN_INTERNET_ENV: &str = "internal";
const CN_ENDPOINT: &str = "https://copilot.tencent.com";
/// CLI local_storage 里 CodeBuddy-Environment-Cache / Endpoint-Cache / Product-Cache
/// 对应的固定文件名（由 CLI 的 md5(key) 规则生成，与 workbuddy-shift 对齐）。
const ENV_CACHE_FILE: &str = "entry_3bab4ce61838088127d444e4cc042d6d.info";
const ENDPOINT_CACHE_FILE: &str = "entry_933d5543e80177622c17a73869c0fad7.info";
const PRODUCT_CACHE_FILE: &str = "entry_604f48c944053e01d9546675443286c1.info";
/// CLI 会话心跳判定：与 CLI 自己的 WORKER_HEARTBEAT_TIMEOUT_MS 一致。
const LIVE_SESSION_STALE_MS: i64 = 120_000;

pub use super::CliSyncReport;

/// 当前平台是否支持同步 CodeBuddy CLI 登录态（Windows 与 macOS 均写 `~/.codebuddy/settings.json`）。
pub fn supported() -> bool {
    cfg!(any(target_os = "windows", target_os = "macos"))
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn config_dir() -> Option<PathBuf> {
    dirs::home_dir().map(|home| home.join(SETTINGS_DIR))
}

fn settings_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join(SETTINGS_FILE))
}

fn clean_bearer_token(token: &str) -> &str {
    let token = token.trim();
    let token = token.strip_prefix("Bearer ").unwrap_or(token);
    token.trim()
}

fn settings_env_token(value: &Value) -> Option<&str> {
    value
        .get("env")
        .and_then(Value::as_object)
        .and_then(|env| env.get(AUTH_TOKEN_KEY))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|token| !token.is_empty())
}

fn process_env_token_present() -> bool {
    std::env::var_os(AUTH_TOKEN_KEY)
        .is_some_and(|value| !value.to_string_lossy().trim().is_empty())
}

fn is_session_registry_file(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".json") else {
        return false;
    };
    (!stem.is_empty() && stem.chars().all(|c| c.is_ascii_digit()))
        || stem.strip_prefix("manual-").is_some_and(|rest| !rest.is_empty())
}

fn heartbeat_is_live(value: &Value, now_ms: i64) -> bool {
    value
        .get("lastHeartbeat")
        .and_then(Value::as_i64)
        .is_some_and(|heartbeat| now_ms - heartbeat <= LIVE_SESSION_STALE_MS)
}

fn has_live_session_in(dir: &Path, now_ms: i64) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(is_session_registry_file)
        {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if heartbeat_is_live(&value, now_ms) {
            return true;
        }
    }
    false
}

/// 本机是否有正在运行的 CodeBuddy CLI 会话（`~/.codebuddy/sessions/*.json` 心跳新鲜）。
pub fn has_live_session(now_ms: i64) -> bool {
    config_dir()
        .map(|dir| has_live_session_in(&dir.join(SESSIONS_DIR), now_ms))
        .unwrap_or(false)
}

fn read_optional_file(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(format!("读取 CodeBuddy CLI 配置失败：{err}")),
    }
}

fn parse_settings(raw: Option<&str>) -> Result<Value, String> {
    let Some(text) = raw.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(json!({}));
    };
    let value: Value =
        serde_json::from_str(text).map_err(|_| "CodeBuddy CLI 的 settings.json 不是有效 JSON".to_string())?;
    if !value.is_object() {
        return Err("CodeBuddy CLI 的 settings.json 顶层不是对象".to_string());
    }
    Ok(value)
}

fn env_object_mut(value: &mut Value) -> Result<&mut serde_json::Map<String, Value>, String> {
    let object = value
        .as_object_mut()
        .ok_or_else(|| "CodeBuddy CLI 的 settings.json 顶层不是对象".to_string())?;
    let env = object.entry("env").or_insert_with(|| json!({}));
    env.as_object_mut()
        .ok_or_else(|| "CodeBuddy CLI 的 settings.json 里 env 字段不是对象".to_string())
}

fn restore_file(path: &Path, previous: Option<&str>) {
    if let Some(previous) = previous {
        let _ = atomic_write(path, previous.as_bytes());
    } else {
        let _ = std::fs::remove_file(path);
    }
}

fn write_settings(path: &Path, value: &Value) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value)
        .map_err(|err| format!("生成 CodeBuddy CLI 配置失败：{err}"))?;
    atomic_write(path, text.as_bytes()).map_err(|err| format!("写入 CodeBuddy CLI 配置失败：{err}"))
}

fn write_json_string_cache(path: &Path, value: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("创建 CodeBuddy CLI 缓存目录失败：{err}"))?;
    }
    let content = serde_json::to_string(&json!(value))
        .map_err(|err| format!("生成 CodeBuddy CLI 缓存失败：{err}"))?;
    atomic_write(path, content.as_bytes())
        .map_err(|err| format!("写入 CodeBuddy CLI 缓存失败：{err}"))
}

/// 把 CLI 的环境缓存同步为国内站，并丢弃可能按旧环境生成的产品缓存。
fn sync_runtime_cache(config_dir: &Path) -> Result<(), String> {
    let storage = config_dir.join("local_storage");
    write_json_string_cache(&storage.join(ENV_CACHE_FILE), CN_INTERNET_ENV)?;
    write_json_string_cache(&storage.join(ENDPOINT_CACHE_FILE), CN_ENDPOINT)?;
    let _ = std::fs::remove_file(storage.join(PRODUCT_CACHE_FILE));
    Ok(())
}

/// 检查 CLI 是否具备开启同步的条件（开启开关但客户端当前没有登录账号时用）。
pub fn check_ready_for_enable() -> Result<(), String> {
    if !supported() {
        return Err("CodeBuddy CLI 登录态同步当前仅支持 Windows 与 macOS".to_string());
    }
    if process_env_token_present() {
        return Err(
            "检测到环境变量 CODEBUDDY_AUTH_TOKEN，它会覆盖 CodeBuddy CLI 配置；请先移除该环境变量再开启同步"
                .to_string(),
        );
    }
    let Some(dir) = config_dir() else {
        return Err("无法定位用户目录".to_string());
    };
    if !dir.is_dir() {
        return Err("未检测到 CodeBuddy CLI（~/.codebuddy 目录不存在）".to_string());
    }
    Ok(())
}

/// 把当前 WorkBuddy 账号的 access token 写入 CodeBuddy CLI 配置。
///
/// `honor_live` 为 true 时，如果检测到 CLI 正在运行则返回 skipped 报告（不写配置），
/// 避免活着的 CLI 会话仍持旧 token 却让人以为已经切过去。
pub fn sync_account_token(token: &str, honor_live: bool) -> Result<CliSyncReport, String> {
    if !supported() {
        return Err("CodeBuddy CLI 登录态同步当前仅支持 Windows 与 macOS".to_string());
    }
    if process_env_token_present() {
        return Err(
            "检测到环境变量 CODEBUDDY_AUTH_TOKEN，它会覆盖 CodeBuddy CLI 配置；请先移除该环境变量"
                .to_string(),
        );
    }
    let token = clean_bearer_token(token);
    if token.is_empty() {
        return Err("当前账号没有可用的 access_token".to_string());
    }
    let settings = settings_path().ok_or_else(|| "无法定位用户目录".to_string())?;
    sync_account_token_at(&settings, token, honor_live, now_ms())
}

fn sync_account_token_at(
    settings: &Path,
    token: &str,
    honor_live: bool,
    now_ms: i64,
) -> Result<CliSyncReport, String> {
    let Some(config_dir) = settings.parent() else {
        return Err("CodeBuddy CLI 配置路径不合法".to_string());
    };
    if !config_dir.is_dir() {
        return Ok(CliSyncReport::skipped(
            "未检测到 CodeBuddy CLI（~/.codebuddy 目录不存在），本次未同步 CLI 登录态",
        ));
    }
    if honor_live && has_live_session_in(&config_dir.join(SESSIONS_DIR), now_ms) {
        return Ok(CliSyncReport::skipped(
            "检测到 CodeBuddy CLI 正在运行，本次未同步 CLI 登录态；请重启 CLI 后重试",
        ));
    }

    let previous = read_optional_file(settings)?;
    let mut value = parse_settings(previous.as_deref())?;
    {
        let env = env_object_mut(&mut value)?;
        env.insert(AUTH_TOKEN_KEY.to_string(), json!(token));
        env.insert(INTERNET_ENV_KEY.to_string(), json!(CN_INTERNET_ENV));
        env.remove(BASE_URL_KEY);
    }
    if let Err(err) = write_settings(settings, &value) {
        restore_file(settings, previous.as_deref());
        return Err(err);
    }

    // 回读校验：避免写盘被并发/杀软截断后界面却显示已同步。
    match read_optional_file(settings)
        .and_then(|raw| parse_settings(raw.as_deref()))
    {
        Ok(persisted)
            if settings_env_token(&persisted).map(clean_bearer_token) == Some(token) =>
        {
            if let Err(err) = sync_runtime_cache(config_dir) {
                restore_file(settings, previous.as_deref());
                return Err(err);
            }
        }
        _ => {
            restore_file(settings, previous.as_deref());
            return Err("写入 CodeBuddy CLI 配置后校验失败，已恢复原文件".to_string());
        }
    }

    Ok(CliSyncReport::synced(
        "CodeBuddy CLI 登录态已同步为当前账号（国内站）；已打开的 CLI 需重启后生效",
    ))
}

/// 续期后同步：只有 CLI 当前使用的 token 仍是旧 token（池内旧 token 或刚采纳的
/// 客户端旧 token）时才覆盖，避免覆盖用户在 CLI 里手动切换的其它账号。
pub fn sync_refreshed_token(old_tokens: &[&str], new_token: &str) -> Result<bool, String> {
    if !supported() {
        return Ok(false);
    }
    let new_token = clean_bearer_token(new_token);
    if new_token.is_empty()
        || old_tokens
            .iter()
            .all(|token| clean_bearer_token(token).is_empty() || clean_bearer_token(token) == new_token)
    {
        return Ok(false);
    }
    if process_env_token_present() {
        return Ok(false);
    }
    let Some(settings) = settings_path() else {
        return Ok(false);
    };
    sync_refreshed_token_at(&settings, old_tokens, new_token, now_ms())
}

fn sync_refreshed_token_at(
    settings: &Path,
    old_tokens: &[&str],
    new_token: &str,
    now_ms: i64,
) -> Result<bool, String> {
    let new_token = clean_bearer_token(new_token);
    if new_token.is_empty() {
        return Ok(false);
    }
    let Some(previous) = read_optional_file(settings)? else {
        return Ok(false);
    };
    let value = parse_settings(Some(&previous))?;
    let current = settings_env_token(&value)
        .map(clean_bearer_token)
        .unwrap_or("");
    let matches_old = !current.is_empty()
        && old_tokens
            .iter()
            .map(|token| clean_bearer_token(token))
            .any(|token| !token.is_empty() && token == current && token != new_token);
    if !matches_old {
        return Ok(false);
    }
    let report = sync_account_token_at(settings, new_token, false, now_ms)?;
    Ok(report.action == "synced")
}

/// 关闭同步开关时清理 token：仅当 `settings.json` 里的 token 属于账号池里的
/// WorkBuddy 账号（即由本工具写入）才移除，不碰用户自己配置的其它 token。
pub fn remove_synced_token(pool_tokens: &[String]) -> Result<bool, String> {
    if !supported() {
        return Ok(false);
    }
    let Some(settings) = settings_path() else {
        return Ok(false);
    };
    remove_synced_token_at(&settings, pool_tokens)
}

fn remove_synced_token_at(settings: &Path, pool_tokens: &[String]) -> Result<bool, String> {
    let Some(previous) = read_optional_file(settings)? else {
        return Ok(false);
    };
    let mut value = parse_settings(Some(&previous))?;
    let current = settings_env_token(&value)
        .map(clean_bearer_token)
        .unwrap_or("")
        .to_string();
    if current.is_empty()
        || !pool_tokens
            .iter()
            .any(|token| clean_bearer_token(token) == current)
    {
        return Ok(false);
    }
    {
        let env = env_object_mut(&mut value)?;
        env.remove(AUTH_TOKEN_KEY);
    }
    if let Err(err) = write_settings(settings, &value) {
        restore_file(settings, Some(&previous));
        return Err(err);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempdir().unwrap();
        let config_dir = dir.path().join(".codebuddy");
        std::fs::create_dir_all(&config_dir).unwrap();
        let settings = config_dir.join(SETTINGS_FILE);
        (dir, config_dir, settings)
    }

    #[test]
    fn 写入token保留其它配置并同步国内站缓存() {
        let (_dir, config_dir, settings) = setup();
        std::fs::write(
            &settings,
            r#"{"model":"x","env":{"KEEP":"1","CODEBUDDY_BASE_URL":"https://ai.example"},"trustedDirectories":["C:/X"]}"#,
        )
        .unwrap();
        let product_cache = config_dir
            .join("local_storage")
            .join(PRODUCT_CACHE_FILE);
        std::fs::create_dir_all(product_cache.parent().unwrap()).unwrap();
        std::fs::write(&product_cache, "old").unwrap();

        let report = sync_account_token_at(&settings, "tok-1", true, 1_000_000).unwrap();
        assert_eq!(report.action, "synced");

        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
        assert_eq!(saved["env"][AUTH_TOKEN_KEY], "tok-1");
        assert_eq!(saved["env"][INTERNET_ENV_KEY], CN_INTERNET_ENV);
        assert_eq!(saved["env"]["KEEP"], "1");
        assert!(saved["env"].get(BASE_URL_KEY).is_none());
        assert_eq!(saved["model"], "x");
        assert_eq!(saved["trustedDirectories"][0], "C:/X");
        assert!(!product_cache.exists());

        let storage = config_dir.join("local_storage");
        let env_cache: Value = serde_json::from_str(
            &std::fs::read_to_string(storage.join(ENV_CACHE_FILE)).unwrap(),
        )
        .unwrap();
        assert_eq!(env_cache, CN_INTERNET_ENV);
        let endpoint_cache: Value = serde_json::from_str(
            &std::fs::read_to_string(storage.join(ENDPOINT_CACHE_FILE)).unwrap(),
        )
        .unwrap();
        assert_eq!(endpoint_cache, CN_ENDPOINT);
    }

    #[test]
    fn 检测到CLI运行中时跳过同步且不改文件() {
        let (_dir, config_dir, settings) = setup();
        let sessions = config_dir.join(SESSIONS_DIR);
        std::fs::create_dir_all(&sessions).unwrap();
        // now=1_000_000，心跳在 100_000ms 前 ≤ 120s，算活着
        std::fs::write(sessions.join("123.json"), r#"{"lastHeartbeat":900000}"#).unwrap();
        let report = sync_account_token_at(&settings, "tok-1", true, 1_000_000).unwrap();
        assert_eq!(report.action, "skipped");
        assert!(!settings.exists());

        // 心跳过期 → 正常同步
        std::fs::write(sessions.join("123.json"), r#"{"lastHeartbeat":500000}"#).unwrap();
        let report = sync_account_token_at(&settings, "tok-1", true, 1_000_000).unwrap();
        assert_eq!(report.action, "synced");
        assert!(settings.exists());
    }

    #[test]
    fn 配置目录不存在时跳过同步() {
        let dir = tempdir().unwrap();
        let settings = dir.path().join("missing").join("settings.json");
        let report = sync_account_token_at(&settings, "tok-1", true, 1000).unwrap();
        assert_eq!(report.action, "skipped");
        assert!(!settings.exists());
    }

    #[test]
    fn 关闭同步只清理账号池写入的token() {
        let (_dir, config_dir, settings) = setup();
        let pool = vec!["pool-token".to_string()];
        std::fs::write(
            &settings,
            r#"{"env":{"CODEBUDDY_AUTH_TOKEN":"manual-token","KEEP":"1"}}"#,
        )
        .unwrap();
        assert!(!remove_synced_token_at(&settings, &pool).unwrap());
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
        assert_eq!(saved["env"][AUTH_TOKEN_KEY], "manual-token");

        sync_account_token_at(&settings, "pool-token", true, 1000).unwrap();
        assert!(remove_synced_token_at(&settings, &pool).unwrap());
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
        assert!(saved["env"].get(AUTH_TOKEN_KEY).is_none());
        assert_eq!(saved["env"]["KEEP"], "1");
        assert!(config_dir.exists());
    }

    #[test]
    fn 刷新同步只在旧token仍生效时覆盖() {
        let (_dir, _config_dir, settings) = setup();
        sync_account_token_at(&settings, "old-token", true, 1000).unwrap();
        assert!(sync_refreshed_token_at(&settings, &["old-token"], "new-token", 1000).unwrap());
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
        assert_eq!(saved["env"][AUTH_TOKEN_KEY], "new-token");

        // 当前 token 已不是这个账号（例如用户手动切到别的账号）→ 不覆盖
        assert!(!sync_refreshed_token_at(&settings, &["other-token"], "next-token", 1000).unwrap());
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
        assert_eq!(saved["env"][AUTH_TOKEN_KEY], "new-token");
    }

    #[test]
    fn 会话心跳判定兼容类型与时间偏移() {
        let dir = tempdir().unwrap();
        assert!(!has_live_session_in(dir.path(), 1_000_000));
        std::fs::write(dir.path().join("bad.json"), "not json").unwrap();
        std::fs::write(dir.path().join("1.json"), r#"{"lastHeartbeat":"x"}"#).unwrap();
        assert!(!has_live_session_in(dir.path(), 1_000_000));

        // 未来时间（时钟回拨）按活着处理；manual-* 也算注册表
        std::fs::write(
            dir.path().join("manual-test.json"),
            r#"{"lastHeartbeat":2000000}"#,
        )
        .unwrap();
        assert!(has_live_session_in(dir.path(), 1_000_000));

        std::fs::remove_file(dir.path().join("manual-test.json")).unwrap();
        std::fs::write(dir.path().join("3.json"), r#"{"lastHeartbeat":880000}"#).unwrap();
        assert!(has_live_session_in(dir.path(), 1_000_000));
        std::fs::write(dir.path().join("3.json"), r#"{"lastHeartbeat":879999}"#).unwrap();
        assert!(!has_live_session_in(dir.path(), 1_000_000));

        std::fs::write(dir.path().join("other.json"), r#"{"lastHeartbeat":1000000}"#).unwrap();
        assert!(!has_live_session_in(dir.path(), 1_000_000));
    }

    #[test]
    #[ignore = "依赖本机 WorkBuddy 客户端登录态与 CodeBuddy CLI（~/.codebuddy），手动跑：cargo test --lib -- --ignored 本机WorkBuddy账号实机同步到CodeBuddyCLI --nocapture"]
    fn 本机WorkBuddy账号实机同步到CodeBuddyCLI() {
        assert!(supported(), "当前平台应支持 CodeBuddy CLI 登录态同步");
        let (_account, cred) =
            crate::core::client_switch::workbuddy_client_login().expect("本机 WorkBuddy 客户端未登录");
        let token = cred["access_token"].as_str().expect("缺少 access_token");
        let settings = settings_path().expect("无法定位 ~/.codebuddy/settings.json");
        let previous = std::fs::read_to_string(&settings).ok();

        let report = sync_account_token(token, false).expect("同步 CodeBuddy CLI 登录态失败");
        assert_eq!(report.action, "synced", "report={report:?}");

        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
        assert_eq!(settings_env_token(&saved), Some(token.trim()));
        assert_eq!(
            saved["env"][INTERNET_ENV_KEY].as_str(),
            Some(CN_INTERNET_ENV)
        );

        // 恢复测试前的 settings.json，避免手动测试改掉本机 CLI 登录态
        match previous {
            Some(text) => std::fs::write(&settings, text).unwrap(),
            None => {
                let _ = std::fs::remove_file(&settings);
            }
        }
    }
}
