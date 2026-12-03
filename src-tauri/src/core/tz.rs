//! 时区解析（对外入口）。
//!
//! 各平台怎么取时区在 `core/platform/timezone.rs`；这里只负责缓存与兜底：
//! 识别不出来时退回 `Asia/Shanghai`（中国用户绝大多数场景合适，服务端也接受 UTC）。
//!
//! 注意：mac 上不再固定 +8 —— 从 `/etc/localtime` 读真实时区。

use std::sync::OnceLock;

use super::platform;

/// 兜底时区。系统时区识别失败时才用。
const FALLBACK: &str = "Asia/Shanghai";

/// 取当前系统的 IANA 时区名（进程内缓存）。
pub fn iana_timezone() -> String {
    static CACHE: OnceLock<String> = OnceLock::new();
    CACHE
        .get_or_init(|| platform::timezone::hint().unwrap_or_else(|| FALLBACK.to_string()))
        .clone()
}
