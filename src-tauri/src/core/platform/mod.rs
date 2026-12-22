//! 平台差异层。
//!
//! **规则（见 `AGENTS.md`）**：业务代码里不出现 `#[cfg(windows)]` / `#[cfg(target_os)]`，
//! 平台分支只允许出现在本目录与 provider 内部明确标注的平台子模块里。
//!
//! 目前收进来的能力：
//!   * [`crypto`] —— 凭据加密（Windows DPAPI / macOS Keychain + AES-256-GCM）
//!   * [`appdata`] —— 用户应用数据目录（`%APPDATA%` / `~/Library/Application Support`）
//!   * [`timezone`] —— 系统时区 → IANA 名
//!   * [`safe_storage`] —— Electron safeStorage 的钥匙串密钥（macOS）
//!   * [`codebuddy_cli`] —— CodeBuddy CLI 登录态同步（Windows / macOS）
//!   * [`trae_cli`] —— Trae CLI 登录态同步（Windows / macOS，直写 `~/.trae/cli/auth.json`）
//!
//! 还没收进来（M2 待办，见 `docs/PLATFORM-MATRIX.md`）：
//!   * 客户端 exe 定位（现在散在 `core/launcher.rs`）
//!   * 客户端进程检测（同上）
//!   * Trae 会话库密钥扫描（Windows 专用，mac 上永久不支持）

pub mod appdata;
pub mod codebuddy_cli;
pub mod crypto;
pub mod safe_storage;
pub mod timezone;
pub mod trae_cli;
pub mod window;

use serde::Serialize;

/// 一次 CLI 登录态同步的结果（切号弹窗 / 日志用）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CliSyncReport {
    /// synced / skipped / failed
    pub action: String,
    /// 可直接展示的人话说明
    pub detail: String,
}

impl CliSyncReport {
    pub fn synced(detail: impl Into<String>) -> Self {
        Self {
            action: "synced".to_string(),
            detail: detail.into(),
        }
    }

    pub fn skipped(detail: impl Into<String>) -> Self {
        Self {
            action: "skipped".to_string(),
            detail: detail.into(),
        }
    }

    pub fn failed(detail: impl Into<String>) -> Self {
        Self {
            action: "failed".to_string(),
            detail: detail.into(),
        }
    }
}
