//! 更新检查：按用户选择的更新源拉取清单。
//!
//! `tauri-plugin-updater` 只认 `tauri.conf.json` 里编译进去的 endpoints，
//! 前端 `check()` 也不支持运行时传源。这里用 `UpdaterBuilder::endpoints()`
//! 自己发一次检查请求，把拿到的 `Update` 放进资源表并返回同款 metadata；
//! 前端用插件导出的 `Update` 类接上后，下载 / 安装 / 签名校验 / 进度事件
//! 全部继续走插件原生逻辑，不需要重写。

use std::time::Duration;

use tauri::{Manager, ResourceId, Webview};
use tauri_plugin_updater::UpdaterExt;
use url::Url;

/// 国内镜像清单：放在 Gitee 仓库的 `update` 分支，URL 固定不随版本变化。
pub const GITEE_MANIFEST_URL: &str =
    "https://gitee.com/skyblueee_1024/CheckinBox-Tools/raw/update/latest-cn.json";
/// GitHub 官方清单。注意 Gitee 没有 `/releases/latest/download` 这类别名（实测 404）。
pub const GITHUB_MANIFEST_URL: &str =
    "https://github.com/SkyblueeeLabs/CheckinBox-Tools/releases/latest/download/latest.json";

/// 单个更新源的请求超时。
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateSource {
    /// 国内镜像优先，GitHub 兜底（默认）。
    Auto,
    /// 只用国内镜像，失败直接报错，方便排查。
    Gitee,
    /// 只用 GitHub，失败直接报错，方便排查。
    Github,
}

impl UpdateSource {
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "gitee" => Self::Gitee,
            "github" => Self::Github,
            _ => Self::Auto,
        }
    }

    /// 按优先级返回要请求的清单地址。
    pub fn endpoints(self) -> Vec<&'static str> {
        match self {
            Self::Auto => vec![GITEE_MANIFEST_URL, GITHUB_MANIFEST_URL],
            Self::Gitee => vec![GITEE_MANIFEST_URL],
            Self::Github => vec![GITHUB_MANIFEST_URL],
        }
    }
}

/// 只拉清单、不做安装判定（macOS 用）。
///
/// `check()` 走的是 `tauri-plugin-updater`，它要求清单里有**当前平台**的产物；
/// mac 的 `latest.json` 里只有 Windows 条目，所以必然报错。但「有没有新版本」
/// 这件事只需要清单里的 `version` 字段 —— 把 JSON 原样交给前端比就行。
///
/// 用途是「检查 + 提示手动下载」：mac 版通过 dmg 分发，应用内替换需要 Developer ID
/// 签名与公证，暂时不做。
pub async fn latest_manifest(source: UpdateSource) -> Result<serde_json::Value, String> {
    let client = reqwest::Client::builder()
        .timeout(CHECK_TIMEOUT)
        .build()
        .map_err(|err| format!("初始化更新检查失败：{err}"))?;

    let mut last = String::from("没有可用的更新源");
    for url in source.endpoints() {
        match client.get(url).send().await {
            Ok(resp) if resp.status().is_success() => match resp.json::<serde_json::Value>().await {
                Ok(value) => return Ok(value),
                Err(err) => last = format!("{url} 返回的不是 JSON：{err}"),
            },
            Ok(resp) => last = format!("{url} 返回 HTTP {}", resp.status()),
            Err(err) => last = format!("{url} 请求失败：{err}"),
        }
    }
    Err(last)
}

/// 与插件 `plugin:updater|check` 相同的返回结构，前端可直接 new Update(metadata)。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateMetadata {
    pub current_version: String,
    pub version: String,
    pub date: Option<String>,
    pub body: Option<String>,
    pub raw_json: serde_json::Value,
    pub rid: ResourceId,
}

/// 当前平台是否根本不适用应用内更新。
///
/// macOS 版走 dmg 分发，而 `latest.json` 是 Windows 的 release 流程生成的
/// （只带 exe / nsis 产物）。照常检查会拿到「有新版、但没有 darwin 包」，
/// 用户点了也装不上。前端已经把入口关掉，这里再兜一层，避免别的调用方绕过 UI。
#[cfg(target_os = "macos")]
fn platform_unsupported() -> Option<String> {
    Some("macOS 版暂不支持应用内更新：请到 Releases 下载新版 dmg 手动安装".to_string())
}

#[cfg(not(target_os = "macos"))]
fn platform_unsupported() -> Option<String> {
    None
}

/// 按指定更新源检查是否有新版本。
pub async fn check(
    webview: Webview,
    source: UpdateSource,
) -> Result<Option<UpdateMetadata>, String> {
    if let Some(message) = platform_unsupported() {
        return Err(message);
    }

    let endpoints = source
        .endpoints()
        .into_iter()
        .map(|url| Url::parse(url).map_err(|err| format!("更新源地址无效：{err}")))
        .collect::<Result<Vec<_>, _>>()?;

    let updater = webview
        .updater_builder()
        .endpoints(endpoints)
        .map_err(|err| format!("更新源配置无效：{err}"))?
        .timeout(CHECK_TIMEOUT)
        .build()
        .map_err(|err| format!("初始化更新检查失败：{err}"))?;

    let update = updater
        .check()
        .await
        .map_err(|err| err.to_string())?;
    let Some(update) = update else {
        return Ok(None);
    };

    let date = update
        .date
        .as_ref()
        .and_then(|value| value.format(&time::format_description::well_known::Rfc3339).ok());

    let metadata = UpdateMetadata {
        current_version: update.current_version.clone(),
        version: update.version.clone(),
        date,
        body: update.body.clone(),
        raw_json: update.raw_json.clone(),
        // rid 必须最后求值：add 会把 update 移进资源表
        rid: webview.resources_table().add(update),
    };
    Ok(Some(metadata))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_falls_back_to_auto() {
        assert_eq!(UpdateSource::parse("auto"), UpdateSource::Auto);
        assert_eq!(UpdateSource::parse(" GITEE "), UpdateSource::Gitee);
        assert_eq!(UpdateSource::parse("github"), UpdateSource::Github);
        assert_eq!(UpdateSource::parse(""), UpdateSource::Auto);
        assert_eq!(UpdateSource::parse("unknown"), UpdateSource::Auto);
    }

    #[test]
    fn auto_prefers_gitee_then_github() {
        assert_eq!(
            UpdateSource::Auto.endpoints(),
            vec![GITEE_MANIFEST_URL, GITHUB_MANIFEST_URL]
        );
        assert_eq!(UpdateSource::Gitee.endpoints(), vec![GITEE_MANIFEST_URL]);
        assert_eq!(UpdateSource::Github.endpoints(), vec![GITHUB_MANIFEST_URL]);
    }
}
