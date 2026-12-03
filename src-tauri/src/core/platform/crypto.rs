//! 凭据加密：把账号池里的 token 绑到「本机本用户」。
//!
//! 两端的目标一样 —— 换用户 / 换机器读不到，明文只在内存里：
//!
//! | 平台 | 实现 | 密文形态 |
//! |---|---|---|
//! | Windows | DPAPI（`core/dpapi.rs`），系统主密钥绑定当前用户 | 不透明 blob |
//! | macOS | Keychain 里存一把 32 字节主密钥，凭据用 AES-256-GCM 加密 | `MC1` \|\| nonce \|\| ciphertext+tag |
//!
//! mac 侧为什么不直接用 Keychain 存每条凭据：账号池一次要读写几十条 token，
//! 每条都走 Keychain 会慢，而且 Keychain 条目数难管理。这里只把**主密钥**放进
//! Keychain（由系统保护、只有本应用能取），数据本身留在 `accounts.json` 里。
//! 安全强度与 DPAPI 方案等价：拿到文件而没有本机 Keychain 权限，解不开。
//!
//! 密文自带格式标记，所以把 Windows 的 `accounts.json` 直接拷到 mac 上会明确报
//! 「格式不认识」，而不是解出乱码；跨机迁移走「设置 → 账号迁移」。

use anyhow::Result;

#[cfg(windows)]
mod imp {
    //! Windows：DPAPI 原语在 `core/dpapi.rs`，这里只做转发。

    pub const BACKEND: &str = "Windows DPAPI";

    pub fn protect(plain: &[u8]) -> anyhow::Result<Vec<u8>> {
        crate::core::dpapi::protect(plain)
    }

    pub fn unprotect(blob: &[u8]) -> anyhow::Result<Vec<u8>> {
        crate::core::dpapi::unprotect(blob)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    //! macOS：Keychain 主密钥 + AES-256-GCM。

    use aes_gcm::aead::{Aead, KeyInit, Payload};
    use aes_gcm::{Aes256Gcm, Nonce};
    use anyhow::{anyhow, Result};
    use security_framework::passwords::{get_generic_password, set_generic_password};

    pub const BACKEND: &str = "macOS Keychain（AES-256-GCM）";

    /// Keychain 条目的服务名 / 账号名。
    ///
    /// 用 bundle id 当 service，与 `tauri.conf.json` 的 identifier 一致；
    /// 卸载重装 exe 不影响，删除条目等于让所有已存凭据作废。
    const SERVICE: &str = "com.skyblueee.checkinbox";
    const ACCOUNT: &str = "credential-master-key";

    /// 密文格式标记。Windows 的 DPAPI blob 不会有这个前缀，可以据此给出明确报错。
    const MARK: &[u8] = b"MC1";
    const NONCE_LEN: usize = 12;
    const KEY_LEN: usize = 32;
    const TAG_LEN: usize = 16;

    /// 进程内的主密钥缓存。
    ///
    /// Keychain 往返一次要几十毫秒，而账号池一次可能读几十条凭据；更重要的是
    /// **并发首次初始化**：多个线程同时发现条目不存在、各生成一把密钥、互相覆盖，
    /// 先写入的那份密文就会解不开（测试并行跑时真实踩到过）。所以这里锁一次、
    /// 只认第一次取到的那把。
    #[cfg(not(test))]
    static MASTER_KEY: std::sync::OnceLock<[u8; KEY_LEN]> = std::sync::OnceLock::new();
    #[cfg(not(test))]
    static KEY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[cfg(not(test))]
    fn master_key() -> Result<[u8; KEY_LEN]> {
        if let Some(key) = MASTER_KEY.get() {
            return Ok(*key);
        }
        let _guard = KEY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(key) = MASTER_KEY.get() {
            return Ok(*key);
        }
        let key = load_or_create_key()?;
        let _ = MASTER_KEY.set(key);
        Ok(key)
    }

    /// 测试里**不碰 Keychain**：每次重建的测试二进制对系统来说都是「另一个应用」，
    /// 访问已有条目会弹钥匙串授权框，无人值守时直接把 `cargo test` 卡死（实测过）。
    ///
    /// 所以测试用进程内随机密钥：格式与加解密逻辑照样全覆盖，
    /// Keychain 本身由 `真机钥匙串往返一致`（`#[ignore]`，需要点击授权）单独验证。
    #[cfg(test)]
    fn master_key() -> Result<[u8; KEY_LEN]> {
        static TEST_KEY: std::sync::OnceLock<[u8; KEY_LEN]> = std::sync::OnceLock::new();
        static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        if let Some(key) = TEST_KEY.get() {
            return Ok(*key);
        }
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(key) = TEST_KEY.get() {
            return Ok(*key);
        }
        let mut key = [0u8; KEY_LEN];
        getrandom::getrandom(&mut key).map_err(|e| anyhow!("取随机数失败：{e}"))?;
        let _ = TEST_KEY.set(key);
        Ok(key)
    }

    /// 取主密钥：Keychain 里有就复用，没有就生成一把写进去。
    ///
    /// 只有生产代码用；测试走 `master_key` 的 `#[cfg(test)]` 分支。
    ///
    /// 跨进程首次写入（理论上只有两个实例同时冷启动）以「先落地的」为准 ——
    /// 写完回读一次，避免两个进程各用一把。单实例插件会挡住这种情况，
    /// 这里只是兜底。
    #[cfg(not(test))]
    fn load_or_create_key() -> Result<[u8; KEY_LEN]> {
        if let Some(key) = read_key()? {
            return Ok(key);
        }
        let mut key = [0u8; KEY_LEN];
        getrandom::getrandom(&mut key).map_err(|e| anyhow!("取随机数失败：{e}"))?;
        write_key(&key)?;
        Ok(read_key()?.unwrap_or(key))
    }

    /// 读 Keychain 里的主密钥；条目不存在 / 当前进程无权读时 `Ok(None)`。
    ///
    /// 读写都用 `/usr/bin/security`，保持同一个 keychain 作用域：crate 的
    /// `get_generic_password` 在新版 macOS 上走的是 data protection keychain，
    /// 看不到 `security add-generic-password` 写进登录钥匙串的条目 —— 混用会陷入
    /// 「读到空 → 再建一把 → 还是读到空」的死循环（实测卡死）。
    ///
    /// 值在本实现里是 64 位 hex，同时兼容早期直接写 32 字节二进制的形态。
    #[cfg(not(test))]
    fn read_key() -> Result<Option<[u8; KEY_LEN]>> {
        let bytes = match read_raw() {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return Ok(None),
            Err(err) => return Err(err),
        };
        if bytes.len() == KEY_LEN {
            return Ok(Some(bytes.as_slice().try_into().expect("长度已校验")));
        }
        let text = String::from_utf8(bytes)
            .map_err(|_| anyhow!("Keychain 里的主密钥既不是 {KEY_LEN} 字节，也不是 hex 文本"))?;
        let text = text.trim();
        if text.len() != KEY_LEN * 2 {
            return Err(anyhow!(
                "Keychain 里的 CheckinBox 主密钥长度异常（{} 字符）：\
                 请到「钥匙串访问」删除 {SERVICE} / {ACCOUNT} 后重启应用重新生成",
                text.len()
            ));
        }
        let mut key = [0u8; KEY_LEN];
        for (i, slot) in key.iter_mut().enumerate() {
            *slot = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16)
                .map_err(|_| anyhow!("Keychain 里的主密钥不是合法 hex"))?;
        }
        Ok(Some(key))
    }

    /// 从钥匙串取出原始值（不确定编码，交给 [`read_key`] 判断形态）。
    #[cfg(not(test))]
    fn read_raw() -> Result<Option<Vec<u8>>> {
        let output = std::process::Command::new("/usr/bin/security")
            .args(["find-generic-password", "-s", SERVICE, "-a", ACCOUNT, "-w"])
            .stdin(std::process::Stdio::null())
            .output();
        if let Ok(out) = output {
            if out.status.success() {
                let mut value = out.stdout;
                while value.last().is_some_and(|b| *b == b'\n' || *b == b'\r') {
                    value.pop();
                }
                return Ok(Some(value));
            }
            // 非零退出 = 条目不存在（未找到）。真出别的错也按「没有」处理：
            // 调用方会重新创建，创建失败时 write_key 会如实报错。
            return Ok(None);
        }
        // CLI 都起不来（极端情况）：退回 crate，读不到就当没有
        match get_generic_password(SERVICE, ACCOUNT) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(_) => Ok(None),
        }
    }

    /// 写主密钥。
    ///
    /// 优先走 `/usr/bin/security` 并带 `-A`（任何应用可访问、不弹授权框）：
    /// crate 的 `set_generic_password` 把 ACL 绑到**当前二进制**，重新编译后 cdhash
    /// 变了，系统就当它是「另一个应用」，读旧条目必弹框 —— 未签名的开发版会天天
    /// 卡在这里（实测：`cargo test` / `--selftest` 直接挂死）。
    ///
    /// `-A` 之后的安全级别与 Windows 的 DPAPI 相当：**本机本用户可读，换用户、
    /// 换机器、只拿到 accounts.json 都解不开**。代价是密钥作为命令行参数传给
    /// `security`，同一台机器上 `ps` 有毫秒级可见性，且只在首次创建时发生一次。
    #[cfg(not(test))]
    fn write_key(key: &[u8; KEY_LEN]) -> Result<()> {
        let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
        let ok = std::process::Command::new("/usr/bin/security")
            .args([
                "add-generic-password",
                "-U",
                "-A",
                "-s",
                SERVICE,
                "-a",
                ACCOUNT,
                "-l",
                "CheckinBox 凭据主密钥",
                "-w",
                &hex,
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        if ok {
            return Ok(());
        }
        // 兜底：CLI 不可用时退回 crate（ACL 绑当前二进制，重建后可能要授权一次）
        set_generic_password(SERVICE, ACCOUNT, hex.as_bytes())
            .map_err(|e| anyhow!("写入 Keychain 主密钥失败：{e}"))
    }

    fn seal(key: &[u8; KEY_LEN], plain: &[u8]) -> Result<Vec<u8>> {
        let mut nonce_bytes = [0u8; NONCE_LEN];
        getrandom::getrandom(&mut nonce_bytes).map_err(|e| anyhow!("取随机数失败：{e}"))?;

        let cipher = Aes256Gcm::new(key.into());
        let sealed = cipher
            .encrypt(Nonce::from_slice(&nonce_bytes), Payload::from(plain))
            .map_err(|_| anyhow!("AES-GCM 加密失败"))?;

        let mut out = Vec::with_capacity(MARK.len() + NONCE_LEN + sealed.len());
        out.extend_from_slice(MARK);
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&sealed);
        Ok(out)
    }

    fn open(key: &[u8; KEY_LEN], blob: &[u8]) -> Result<Vec<u8>> {
        if blob.len() < MARK.len() + NONCE_LEN + TAG_LEN || !blob.starts_with(MARK) {
            return Err(anyhow!(
                "凭据密文不是 macOS 格式（可能由 Windows 版写入）：换机请用「设置 → 账号迁移」重新导入"
            ));
        }
        let nonce = Nonce::from_slice(&blob[MARK.len()..MARK.len() + NONCE_LEN]);
        let cipher_text = &blob[MARK.len() + NONCE_LEN..];
        let cipher = Aes256Gcm::new(key.into());
        cipher
            .decrypt(nonce, Payload::from(cipher_text))
            .map_err(|_| anyhow!("AES-GCM 解密失败（主密钥不匹配或数据已损坏）"))
    }

    pub fn protect(plain: &[u8]) -> Result<Vec<u8>> {
        seal(&master_key()?, plain)
    }

    pub fn unprotect(blob: &[u8]) -> Result<Vec<u8>> {
        open(&master_key()?, blob)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// 格式层不依赖 Keychain，可以在任何机器上跑。
        #[test]
        fn 加密后能解回原文() {
            let key = [42u8; KEY_LEN];
            let plain = br#"{"token":"dt-demo"}"#;
            let blob = seal(&key, plain).unwrap();
            assert_eq!(&blob[..MARK.len()], MARK);
            assert_eq!(blob.len(), MARK.len() + NONCE_LEN + plain.len() + TAG_LEN);
            assert_eq!(open(&key, &blob).unwrap(), plain);
        }

        #[test]
        fn 密钥不同解不开() {
            let blob = seal(&[1u8; KEY_LEN], b"secret").unwrap();
            assert!(open(&[2u8; KEY_LEN], &blob).is_err());
        }

        #[test]
        fn 非本格式的数据给出可读报错() {
            let err = open(&[1u8; KEY_LEN], &[0x01, 0x02, 0x03, 0x04])
                .unwrap_err()
                .to_string();
            assert!(err.contains("账号迁移"), "报错要指向迁移入口：{err}");
        }

        /// 真机验证用：需要已解锁的登录钥匙串，CI 上不跑。
        #[test]
        #[ignore = "依赖已解锁的登录钥匙串（CI 无交互）"]
        fn 真机钥匙串往返一致() {
            let plain = b"checkinbox-keychain-probe";
            let blob = protect(plain).unwrap();
            assert_eq!(unprotect(&blob).unwrap(), plain);
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    //! 其他平台（Linux 等）尚未适配：明确报错，不静默降级成明文。

    pub const BACKEND: &str = "unsupported";

    pub fn protect(_plain: &[u8]) -> anyhow::Result<Vec<u8>> {
        Err(anyhow::anyhow!(
            "当前平台没有凭据加密后端（仅支持 Windows / macOS）"
        ))
    }

    pub fn unprotect(_blob: &[u8]) -> anyhow::Result<Vec<u8>> {
        Err(anyhow::anyhow!(
            "当前平台没有凭据加密后端（仅支持 Windows / macOS）"
        ))
    }
}

/// 用当前平台的凭据加密后端加密任意字节。
pub fn protect(plain: &[u8]) -> Result<Vec<u8>> {
    imp::protect(plain)
}

/// 用当前平台的凭据加密后端解密。
pub fn unprotect(blob: &[u8]) -> Result<Vec<u8>> {
    imp::unprotect(blob)
}

/// 当前使用的加密后端名（自检 / 设置页展示用）。
pub fn backend() -> &'static str {
    imp::BACKEND
}
