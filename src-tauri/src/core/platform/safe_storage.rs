//! Electron safeStorage 的**钥匙串密钥来源**（仅 macOS 有这一步）。
//!
//! Windows 的 safeStorage 密钥在 `<userData>\Local State` 的
//! `os_crypt.encrypted_key` 里（DPAPI 保护，见 `core/os_crypt.rs`）；
//! macOS 上同一把密钥存在**登录钥匙串**里，服务名是 `<app> Safe Storage`，
//! 账号就是应用名（如 `codearts`）。Electron 拿到密码串后按
//! `PBKDF2-HMAC-SHA1(password, "saltysalt", 1003, 16)` 派生 AES-128-CBC 密钥。
//!
//! ⚠️ 首次调用会弹系统授权框（"security 想要访问钥匙串中的密钥"），
//! 用户拒绝就返回 None —— 调用方必须如实报错，不能当成"没登录"。

/// 读钥匙串里的通用密码（`security find-generic-password -w`）。
///
/// `service` 是钥匙串服务名；`account` 给了就按账号精确匹配（ZCode 用它区分
/// 不同安装路径）。读不到 / 被拒绝返回 None。
#[cfg(target_os = "macos")]
pub fn keychain_password(service: &str, account: Option<&str>) -> Option<String> {
    let mut command = std::process::Command::new("/usr/bin/security");
    command.args(["find-generic-password", "-w", "-s", service]);
    if let Some(account) = account {
        command.args(["-a", account]);
    }
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let text = text.trim_end_matches(['\n', '\r']);
    (!text.is_empty()).then(|| text.to_string())
}

#[cfg(not(target_os = "macos"))]
pub fn keychain_password(_service: &str, _account: Option<&str>) -> Option<String> {
    None
}

/// Electron userData 目录名 → 钥匙串服务名。
///
/// 大多数应用就是 `<目录名> Safe Storage`（码道 `codearts`、妙手…）；
/// 但 Qoder 的 productName 是 `Qoder CN App`，目录名却是包名
/// `com.qodercn.app.stable`，必须单独映射（实测钥匙串条目就是 `Qoder CN App Safe Storage`）。
pub fn service_for_app_dir(dir_name: &str) -> String {
    match dir_name {
        "com.qodercn.app.stable" => "Qoder CN App Safe Storage".to_string(),
        ".loomy" | "loomy" => "Loomy Safe Storage".to_string(),
        other => format!("{other} Safe Storage"),
    }
}

/// Electron safeStorage 的 AES 密钥（macOS）：PBKDF2-HMAC-SHA1(password, "saltysalt", 1003)。
#[cfg(target_os = "macos")]
pub fn mac_aes_key(password: &str) -> [u8; 16] {
    let mut key = [0u8; 16];
    pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password.as_bytes(), b"saltysalt", 1003, &mut key);
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 非mac平台没有钥匙串密码() {
        // Windows 走 Local State + DPAPI，不该有这条路径
        #[cfg(not(target_os = "macos"))]
        assert!(keychain_password("codearts Safe Storage", None).is_none());
    }

    #[test]
    fn 默认服务名是目录名加Safe_Storage() {
        assert_eq!(service_for_app_dir("codearts"), "codearts Safe Storage");
        // Qoder 的目录是包名，但钥匙串用的是 productName
        assert_eq!(
            service_for_app_dir("com.qodercn.app.stable"),
            "Qoder CN App Safe Storage"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn 派生结果是稳定的16字节() {
        let a = mac_aes_key("test-password");
        let b = mac_aes_key("test-password");
        assert_eq!(a, b);
        assert_eq!(a.len(), 16);
        assert_ne!(a, mac_aes_key("other-password"));
    }
}
