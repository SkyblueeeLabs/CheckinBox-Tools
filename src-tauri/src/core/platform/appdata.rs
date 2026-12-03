//! 用户级应用数据目录。
//!
//! 各客户端把登录态放在「用户的应用数据目录」下，但两边根路径不同：
//!
//! | 平台 | roaming（可同步） | local（仅本机） |
//! |---|---|---|
//! | Windows | `%APPDATA%` | `%LOCALAPPDATA%` |
//! | macOS | `~/Library/Application Support` | 同左（Apple 不分这两类） |
//!
//! 调用方只管 `roaming()?.join("<客户端目录名>")`，别自己读环境变量。

use std::path::PathBuf;

/// 可漫游的应用数据根（Windows `%APPDATA%` / macOS `~/Library/Application Support`）。
#[cfg(windows)]
pub fn roaming() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(PathBuf::from)
}

/// 可漫游的应用数据根（Windows `%APPDATA%` / macOS `~/Library/Application Support`）。
#[cfg(target_os = "macos")]
pub fn roaming() -> Option<PathBuf> {
    dirs::data_dir()
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn roaming() -> Option<PathBuf> {
    dirs::data_dir()
}

/// 本机专属的应用数据根（Windows `%LOCALAPPDATA%`）。
///
/// macOS 没有这个区分：Electron 的 `userData` 就落在 `Application Support` 下。
#[cfg(windows)]
pub fn local() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
}

#[cfg(target_os = "macos")]
pub fn local() -> Option<PathBuf> {
    dirs::data_dir()
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn local() -> Option<PathBuf> {
    dirs::data_dir()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 应用数据根存在且是绝对路径() {
        let root = roaming().expect("应能取到应用数据根");
        assert!(root.is_absolute(), "应是绝对路径：{}", root.display());
    }
}
