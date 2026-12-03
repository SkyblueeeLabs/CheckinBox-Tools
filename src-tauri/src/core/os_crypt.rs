//! Electron safeStorage（Chromium OSCrypt）的加解密。
//!
//! Qoder CN 客户端（Electron）把登录态存在
//! `%APPDATA%\com.qodercn.app.stable\auth.v1.dat`，格式已在本机实测：
//!
//! ```text
//! 文件布局：  "v10" || nonce(12B) || ciphertext || tag(16B)
//! 密钥来源：  <userData>\Local State → os_crypt.encrypted_key
//!             = base64( "DPAPI" || DPAPI(CryptProtectData) 的 32 字节 AES-256-GCM 密钥 )
//! ```
//!
//! 也就是说：**同一 Windows 用户**可以用 DPAPI 解出 AES 密钥，进而解密 /
//! 重新加密客户端的登录态 —— 这就是 Qoder「客户端换号」的实现基础
//! （MiniMax / 妙手是明文 JSON，直接读写；Qoder 走这里）。
//!
//! AES-GCM 用 RustCrypto 的 `aes-gcm` crate，DPAPI 复用 `core/dpapi.rs`。
//!
//! **macOS**：Electron 的 safeStorage 走钥匙串（服务名 `<app> Safe Storage`），
//! blob 是 `v10` || iv(16B) || AES-128-CBC/PKCS7。密钥派生放在
//! `core/platform/safe_storage.rs`，这里的 `Key` 按平台区分长度与算法。

#[cfg(not(target_os = "macos"))]
use aes_gcm::aead::{Aead, KeyInit, Payload};
#[cfg(not(target_os = "macos"))]
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{anyhow, Result};
#[cfg(not(target_os = "macos"))]
use base64::engine::general_purpose::STANDARD as BASE64;
#[cfg(not(target_os = "macos"))]
use base64::Engine;
#[cfg(not(target_os = "macos"))]
use serde_json::Value;

#[cfg(not(target_os = "macos"))]
use super::dpapi;

/// OSCrypt 的版本前缀（Windows 上新版 Chromium 的密钥型方案用 `v10`）。
const PREFIX: &[u8] = b"v10";
/// GCM nonce 长度。
#[cfg(not(target_os = "macos"))]
const NONCE_LEN: usize = 12;
/// AES 密钥长度：Windows `v10` 是 AES-256-GCM（32B）；
/// macOS 沿用 Chromium 的 `v10` 但算法是 AES-128-CBC（16B）。
#[cfg(target_os = "macos")]
pub const KEY_LEN: usize = 16;
#[cfg(not(target_os = "macos"))]
pub const KEY_LEN: usize = 32;

/// 平台的 safeStorage 密钥（不同平台长度/算法不同，调用方只负责传下去）。
#[derive(Clone)]
pub struct Key(pub [u8; KEY_LEN]);

/// 从 Electron 应用的 userData 目录读出 AES 密钥。
///
/// * Windows：`<userData>\Local State` 的 `os_crypt.encrypted_key`（DPAPI 保护）；
/// * macOS：钥匙串里 `<userData 目录名> Safe Storage` 的密码串，经
///   `PBKDF2-HMAC-SHA1(..., "saltysalt", 1003)` 派生（首次会弹一次授权框）。
///
/// `local_state` 是 `<userData>\Local State`（JSON）。
pub fn read_key(local_state: &std::path::Path) -> Result<Key> {
    #[cfg(target_os = "macos")]
    {
        let app = local_state
            .parent()
            .and_then(|dir| dir.file_name())
            .and_then(|name| name.to_str())
            .ok_or_else(|| anyhow!("Local State 路径没有所属应用目录"))?;
        let service = super::platform::safe_storage::service_for_app_dir(app);
        let password = super::platform::safe_storage::keychain_password(&service, None).ok_or_else(
            || {
                anyhow!(
                    "读取钥匙串「{service}」失败（可能未授权或客户端没登录过）：请在系统弹窗中允许访问后重试"
                )
            },
        )?;
        return Ok(Key(super::platform::safe_storage::mac_aes_key(&password)));
    }
    #[cfg(not(target_os = "macos"))]
    {
        let raw = std::fs::read_to_string(local_state)
            .map_err(|e| anyhow!("读 Local State 失败（{e}）：客户端可能从未运行过"))?;
        let parsed: Value =
            serde_json::from_str(&raw).map_err(|e| anyhow!("Local State 解析失败：{e}"))?;

        let encoded = parsed["os_crypt"]["encrypted_key"]
            .as_str()
            .ok_or_else(|| anyhow!("Local State 里没有 os_crypt.encrypted_key"))?;
        let blob = BASE64
            .decode(encoded)
            .map_err(|e| anyhow!("encrypted_key 不是合法 base64：{e}"))?;

        // 前 5 字节是 ASCII "DPAPI" 标记，其后是 CryptProtectData 的输出
        const DPAPI_MARK: &[u8] = b"DPAPI";
        if blob.len() < DPAPI_MARK.len() || &blob[..DPAPI_MARK.len()] != DPAPI_MARK {
            return Err(anyhow!("encrypted_key 没有 DPAPI 前缀，格式不认识"));
        }
        let plain = dpapi::unprotect(&blob[DPAPI_MARK.len()..])?;
        let key: [u8; KEY_LEN] = plain
            .as_slice()
            .try_into()
            .map_err(|_| anyhow!("密钥长度不是 {KEY_LEN} 字节（上游可能已改格式）"))?;
        Ok(Key(key))
    }
}

/// 解密一个 OSCrypt blob。
///
/// * Windows：`v10` || nonce(12B) || ciphertext || tag，AES-256-GCM；
/// * macOS：`v10` || iv(16B) || ciphertext，AES-128-CBC/PKCS7（Electron 实现）。
pub fn decrypt(key: &Key, data: &[u8]) -> Result<Vec<u8>> {
    if data.len() < PREFIX.len() || &data[..PREFIX.len()] != PREFIX {
        return Err(anyhow!("不是 v10 格式的 OSCrypt 数据"));
    }
    let body = &data[PREFIX.len()..];

    #[cfg(target_os = "macos")]
    {
        use cbc::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
        // Chromium/Electron 在 mac 上用**固定 IV**（16 个空格），IV 不写进 blob。
        // 2026-12-03 实测：把前 16 字节当 IV 会解出「少了第一个块」的乱码。
        const IV: [u8; 16] = [b' '; 16];
        if body.len() < 16 || body.len() % 16 != 0 {
            return Err(anyhow!("OSCrypt 数据长度不对"));
        }
        let mut buf = body.to_vec();
        let plain = cbc::Decryptor::<aes::Aes128>::new_from_slices(&key.0, &IV)
            .map_err(|_| anyhow!("OSCrypt 密钥长度不对"))?
            .decrypt_padded_mut::<Pkcs7>(&mut buf)
            .map_err(|_| anyhow!("AES-CBC 解密失败（密钥不匹配或数据已损坏）"))?;
        return Ok(plain.to_vec());
    }
    #[cfg(not(target_os = "macos"))]
    {
        if body.len() < NONCE_LEN + 16 {
            return Err(anyhow!("OSCrypt 数据长度不对"));
        }
        let nonce = Nonce::from_slice(&body[..NONCE_LEN]);
        let cipher_text = &body[NONCE_LEN..];
        let cipher = Aes256Gcm::new(key.0.as_slice().into());
        cipher
            .decrypt(nonce, Payload::from(cipher_text))
            .map_err(|_| anyhow!("AES-GCM 解密失败（密钥不匹配或数据已损坏）"))
    }
}

/// 加密成 OSCrypt blob（与 [`decrypt`] 对应，客户端能直接读回）。
pub fn encrypt(key: &Key, plain: &[u8]) -> Result<Vec<u8>> {
    #[cfg(target_os = "macos")]
    {
        use cbc::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};
        // 与解密一致：固定 IV（16 个空格），不写进 blob —— 客户端就是这么写的
        const IV: [u8; 16] = [b' '; 16];
        let mut buf = vec![0u8; plain.len() + 16];
        buf[..plain.len()].copy_from_slice(plain);
        let msg_len = plain.len();
        let encrypted = cbc::Encryptor::<aes::Aes128>::new_from_slices(&key.0, &IV)
            .map_err(|_| anyhow!("OSCrypt 密钥长度不对"))?
            .encrypt_padded_mut::<Pkcs7>(&mut buf, msg_len)
            .map_err(|_| anyhow!("AES-CBC 加密失败"))?;
        let mut out = Vec::with_capacity(PREFIX.len() + encrypted.len());
        out.extend_from_slice(PREFIX);
        out.extend_from_slice(encrypted);
        return Ok(out);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let mut nonce_bytes = [0u8; NONCE_LEN];
        getrandom::getrandom(&mut nonce_bytes).map_err(|e| anyhow!("取随机数失败：{e}"))?;

        let cipher = Aes256Gcm::new(key.0.as_slice().into());
        let sealed = cipher
            .encrypt(Nonce::from_slice(&nonce_bytes), Payload::from(plain))
            .map_err(|_| anyhow!("AES-GCM 加密失败"))?;

        let mut out = Vec::with_capacity(PREFIX.len() + NONCE_LEN + sealed.len());
        out.extend_from_slice(PREFIX);
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&sealed);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    #[test]
    fn 加密后能解回原文() {
        let key = Key([42u8; KEY_LEN]);
        let plain = br#"{"token":"dt-demo","user":{"id":"u1"}}"#;
        let blob = encrypt(&key, plain).unwrap();
        assert_eq!(&blob[..3], b"v10");
        // Windows：v10 + nonce(12) + 密文 + tag(16)；macOS：v10 + CBC 密文（PKCS7 补齐，固定 IV）
        let expected = if cfg!(target_os = "macos") {
            3 + (plain.len() / 16 + 1) * 16
        } else {
            3 + 12 + plain.len() + 16
        };
        assert_eq!(blob.len(), expected);
        let back = decrypt(&key, &blob).unwrap();
        assert_eq!(back, plain);
    }

    #[test]
    fn 加密结果的可重复性符合平台方案() {
        let key = Key([7u8; KEY_LEN]);
        let a = encrypt(&key, b"same").unwrap();
        let b = encrypt(&key, b"same").unwrap();
        // Windows：随机 nonce → 每次不同；macOS：固定 IV + CBC → 与客户端一致，结果相同
        if cfg!(target_os = "macos") {
            assert_eq!(a, b);
        } else {
            assert_ne!(a, b, "nonce 不同，密文应当不同");
        }
    }

    #[test]
    fn 非v10数据报错不panic() {
        let key = Key([1u8; KEY_LEN]);
        assert!(decrypt(&key, b"garbage").is_err());
        assert!(decrypt(&key, &[]).is_err());
    }

    #[test]
    fn 密钥错误时解密失败() {
        let key = Key([1u8; KEY_LEN]);
        let blob = encrypt(&key, b"secret").unwrap();
        let wrong = Key([2u8; KEY_LEN]);
        assert!(decrypt(&wrong, &blob).is_err());
    }

    /// 诊断用：解一次华为码道（CodeArts）的 secretStorage，只打印字段名，不打值。
    #[test]
    #[ignore = "依赖本机 CodeArts 登录态"]
    fn 诊断码道登录态字段() {
        let Some(root) = crate::core::platform::appdata::roaming() else {
            return;
        };
        let dir = root.join("codearts");
        let key = read_key(&dir.join("Local State")).expect("读本机密钥失败");
        let Ok(entries) = std::fs::read_dir(dir.join("secretStorage")) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(text) = std::fs::read_to_string(entry.path()) else {
                continue;
            };
            let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(text.trim()) else {
                continue;
            };
            let Ok(plain) = decrypt(&key, &bytes) else {
                eprintln!("{} 解密失败", entry.file_name().to_string_lossy());
                continue;
            };
            // 写回链路验证：用同一把密钥重新加密再解密，必须还原成同一份明文
            let reencrypted = encrypt(&key, &plain).expect("重新加密失败");
            let back = decrypt(&key, &reencrypted).expect("回读失败");
            eprintln!("  往返一致={}", back == plain);
            let value: serde_json::Value =
                serde_json::from_slice(&plain).unwrap_or(serde_json::Value::Null);
            // 形状诊断：只看前 24 个字节（键名/前缀），不打值
            let head = String::from_utf8_lossy(&plain[..plain.len().min(24)]).to_string();
            eprintln!("  head={head:?}");
            let mut names: Vec<String> = value
                .as_object()
                .map(|o| o.keys().cloned().collect())
                .unwrap_or_default();
            names.sort();
            eprintln!(
                "{} type={} keys={names:?}",
                entry.file_name().to_string_lossy(),
                if value.is_object() { "object" } else { "other" }
            );
        }
    }
}
