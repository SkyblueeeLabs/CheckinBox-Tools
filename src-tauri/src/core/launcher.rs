//! 定位 / 启动各 agent 的客户端，以及「客户端是否在运行」的检测。
//!
//! 「多账号切换」在这里落地为两件事：
//!   1. 账号池里标记哪个账号是该 agent 的**当前账号**（`config.activeAccounts`）；
//!   2. 一键**打开客户端**，直接进到该账号的会话里继续干活。
//!
//! 说明：本机各客户端（MiniMax Code / Qoder CN）默认是**单账号**的，切换账号
//! 需要客户端自己重新登录。这里做的是「把客户端拉起来并带上账号上下文」，
//! 而不是像 Cockpit 的 workbuddy 那样给每个账号一份独立数据目录 ——
//! 那需要每个账号一个隔离的 userData，属于更大的架构改动。
//!
//! exe 定位策略（按优先级）：手动配置、运行中的客户端路径、App Paths 注册表、
//! 标准安装根两级目录扫描、旧版路径。
//!   * **标准安装根**：Program Files / Program Files (x86) /
//!      ProgramData / LocalAppData / 各盘符 `:\Programs`，按目录名关键词匹配；
//!      Qoder 的版本化布局（`<安装根>\.qoder-versions\<版本>\`）单独处理；

use anyhow::{anyhow, Result};
use std::path::{Path, PathBuf};

/// 各平台客户端的静态描述。
struct ClientSpec {
    /// 候选 exe 文件名（第一个是主程序，其余是启动器这类次要候选）
    exe_names: &'static [&'static str],
    /// macOS 的应用名（`/Applications/<app_name>.app`）；Windows 上不用
    app_name: &'static str,
    /// 安装目录名关键词（小写包含匹配）
    dir_keywords: &'static [&'static str],
    /// 旧版本写死的路径（最后的兜底）；macOS 不用，走 .app 扫描
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    legacy_paths: &'static [&'static str],
}

fn spec_of(provider: &str) -> Option<ClientSpec> {
    match provider {
        "minimax" => Some(ClientSpec {
            exe_names: &["MiniMax Code.exe"],
            app_name: "MiniMax Code",
            dir_keywords: &["minimax"],
            legacy_paths: &[
                r"D:\Programs\MiniMax Code\MiniMax Code.exe",
                r"C:\Program Files\MiniMax Code\MiniMax Code.exe",
            ],
        }),
        "qoder" => Some(ClientSpec {
            // Launcher 是次要候选：真正的客户端在 .qoder-versions\<版本>\ 下
            exe_names: &["Qoder CN.exe", "Qoder CN Launcher.exe"],
            app_name: "Qoder CN",
            dir_keywords: &["qoder"],
            legacy_paths: &[r"C:\Program Files\Qoder CN\Qoder CN.exe"],
        }),
        "miaoshou" => Some(ClientSpec {
            exe_names: &["妙手.exe"],
            app_name: "妙手",
            dir_keywords: &["妙手", "catpaw", "meituan"],
            legacy_paths: &[
                r"D:\meituan\妙手\妙手.exe",
                r"C:\Program Files\妙手\妙手.exe",
            ],
        }),
        "trae" => Some(ClientSpec {
            exe_names: &["Trae CN.exe"],
            app_name: "Trae CN",
            dir_keywords: &["trae cn", "trae"],
            legacy_paths: &[r"D:\Programs\Trae CN\Trae CN.exe"],
        }),
        "workbuddy" => Some(ClientSpec {
            // 腾讯 WorkBuddy（原 CodeBuddy CN 桌面端）。只认 WorkBuddy：
            // 本工具的登录态写在 `%APPDATA%\WorkBuddy`，旧 CodeBuddy 用的是
            // `%APPDATA%\CodeBuddy`，打开它不会读到切换后的账号。
            // 5.12+ 把安装根换成了启动器，真正的 Electron 进程叫 WorkBuddy-app.exe
            // （在 `versions/<版本>/` 下）—— 进程检测/关闭必须同时认这两个名字。
            exe_names: &["WorkBuddy.exe", "WorkBuddy-app.exe"],
            app_name: "WorkBuddy",
            dir_keywords: &["workbuddy"],
            legacy_paths: &[],
        }),
        "zcode" => Some(ClientSpec {
            // 智谱 ZCode（Z.ai），安装目录名 `ZCode`
            exe_names: &["ZCode.exe"],
            app_name: "ZCode",
            dir_keywords: &["zcode"],
            legacy_paths: &[r"D:\Program Files\ZCode\ZCode.exe"],
        }),
        "doubao" => Some(ClientSpec {
            // 字节豆包桌面端（安装目录常为 <盘符>:\Program Files\Doubao\app\Doubao.exe）
            // mac 的应用包是 `Doubao.app`（不是中文名），app_name 必须与包名一致，
            // 否则 `.app` 校验不过、进程匹配和 AppleScript 退出都会失效。
            exe_names: &["Doubao.exe"],
            app_name: "Doubao",
            dir_keywords: &["doubao"],
            legacy_paths: &[
                r"D:\Program Files\Doubao\app\Doubao.exe",
                r"C:\Program Files\Doubao\app\Doubao.exe",
            ],
        }),
        "codearts" => Some(ClientSpec {
            // 华为码道（客户端名 CodeArts）。进程名必须认出来：它在跑时会自己
            // 续期并回写 login 文件，我们不能插手，否则会把它的 refresh_token 撞掉。
            exe_names: &["CodeArts.exe"],
            app_name: "CodeArts",
            dir_keywords: &["codearts"],
            legacy_paths: &[r"D:\Program Files\CodeArts\CodeArts.exe"],
        }),
        "loomy" => Some(ClientSpec {
            // 讯飞 Loomy 桌面端（如 D:\Program Files\Loomy\Loomy.exe）
            exe_names: &["Loomy.exe"],
            app_name: "Loomy",
            dir_keywords: &["loomy"],
            legacy_paths: &[
                r"D:\Program Files\Loomy\Loomy.exe",
                r"C:\Program Files\Loomy\Loomy.exe",
            ],
        }),
        "lingxi" => Some(ClientSpec {
            // WPS 灵犀桌面端（安装目录常为 lingxi-desktop，主程序带空格 `WPS 灵犀.exe`）
            exe_names: &["WPS 灵犀.exe", "WPS灵犀.exe"],
            app_name: "WPS 灵犀",
            dir_keywords: &["lingxi", "wps 灵犀", "wps灵犀"],
            legacy_paths: &[
                r"D:\Programs\lingxi-desktop\WPS 灵犀.exe",
                r"C:\Program Files\lingxi-desktop\WPS 灵犀.exe",
            ],
        }),
        "xiaohuanxiong" => Some(ClientSpec {
            // 商汤小浣熊桌面端（安装目录常为 @raccoonoffice-desktop，主程序 `商汤小浣熊.exe`）
            exe_names: &["商汤小浣熊.exe"],
            app_name: "商汤小浣熊",
            dir_keywords: &["raccoon", "xiaohuanxiong", "小浣熊"],
            legacy_paths: &[
                r"D:\Program Files\@raccoonoffice-desktop\商汤小浣熊.exe",
                r"C:\Program Files\@raccoonoffice-desktop\商汤小浣熊.exe",
            ],
        }),
        "qwenwork" => Some(ClientSpec {
            // 千问办公桌面端：安装根下是 Launcher.exe，真正 Electron 本体在 `<版本>\QwenWorkCN.exe`；
            // exe_names 只列 QwenWorkCN.exe，避免进程检测把其他软件的 Launcher.exe 误判为千问办公。
            exe_names: &["QwenWorkCN.exe"],
            app_name: "QwenWorkCN",
            dir_keywords: &["qwenwork", "千问办公"],
            legacy_paths: &[],
        }),
        "dumate" => Some(ClientSpec {
            // 百度搭子 DuMate 桌面端（数据目录 qianfan-desktop-app）
            exe_names: &["DuMate.exe"],
            app_name: "DuMate",
            dir_keywords: &["dumate", "qianfan-desktop-app"],
            legacy_paths: &[
                r"D:\Program Files\DuMate\DuMate.exe",
                r"C:\Program Files\DuMate\DuMate.exe",
            ],
        }),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// exe 定位
// ---------------------------------------------------------------------------

/// App Paths 注册表：安装器会在这里注册 exe 的完整路径。
///
/// 用 `winreg` 直接调 W 版 API，中文路径不会有 `reg query` 的控制台编码问题。
#[cfg(windows)]
fn app_paths_lookup(exe_name: &str) -> Option<PathBuf> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    let key = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{exe_name}");
    for hive in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        let Ok(sub) = RegKey::predef(hive).open_subkey(&key) else {
            continue;
        };
        if let Ok(path) = sub.get_value::<String, _>("") {
            let p = PathBuf::from(path.trim_matches('"'));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// 其他平台：没有 App Paths 注册表。
///
/// macOS 走 `/Applications` 的 .app 扫描，不会调用到这里。
#[cfg(not(any(windows, target_os = "macos")))]
fn app_paths_lookup(_exe_name: &str) -> Option<PathBuf> {
    None
}

/// 要扫描的标准安装根。
fn scan_roots() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let mut roots = vec![PathBuf::from("/Applications")];
        if let Some(home) = dirs::home_dir() {
            roots.push(home.join("Applications"));
        }
        return roots;
    }
    #[cfg(not(target_os = "macos"))]
    {
        let mut roots = Vec::new();
        for var in ["ProgramFiles", "ProgramFiles(x86)", "ProgramData"] {
            if let Some(v) = std::env::var_os(var) {
                roots.push(PathBuf::from(v));
            }
        }
        if let Some(local) = dirs::data_local_dir() {
            roots.push(local.clone());
            roots.push(local.join("Programs"));
        }
        if let Some(appdata) = dirs::data_dir() {
            roots.push(appdata);
        }
        // 各盘符下常用的安装目录（覆盖 D:\Programs / D:\Program Files）。
        for letter in b'C'..=b'Z' {
            for name in ["Programs", "Program Files", "Program Files (x86)"] {
                let programs = PathBuf::from(format!("{}:\\{name}", letter as char));
                if programs.is_dir() {
                    roots.push(programs);
                }
            }
        }
        roots.sort();
        roots.dedup();
        roots
    }
}

/// 找出本机所有「名字像这个客户端」的安装目录。
///
/// 两级扫描：根下的目录名匹配关键词就纳入，并继续看它子目录里匹配的
/// （覆盖 `LocalAppData\Qoder CN\Qoder CN Launcher\` 这种嵌套布局）。
/// App Paths 注册表定位到的 exe，其父目录链也一并纳入。
#[cfg(target_os = "macos")]
fn matching_dirs(spec: &ClientSpec) -> Vec<PathBuf> {
    // mac 上客户端就是 `/Applications/<名字>.app` 这一层，不用两级扫描
    let mut out: Vec<PathBuf> = Vec::new();
    for root in scan_roots() {
        let app = root.join(format!("{}.app", spec.app_name));
        if app.is_dir() {
            out.push(app);
        }
    }
    // 应用名和关键词不一致时（如豆包 = 豆包.app）再按关键词兜一次
    for root in scan_roots() {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let is_app = name.ends_with(".app");
            let hit = spec
                .dir_keywords
                .iter()
                .any(|k| name.contains(&k.to_lowercase()));
            if is_app && hit && entry.path().is_dir() {
                out.push(entry.path());
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

#[cfg(not(target_os = "macos"))]
fn matching_dirs(spec: &ClientSpec) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();

    #[cfg(target_os = "macos")]
    {
        // mac 上客户端就是 /Applications/<名字>.app 这一层，不用两级扫描
        let _ = spec.dir_keywords;
        for root in scan_roots() {
            let app = root.join(format!("{}.app", spec.app_name));
            if app.is_dir() {
                out.push(app);
            }
        }
        // 名字和关键词不一致时（豆包 = 豆包.app）再按关键词兜一次
        for root in scan_roots() {
            let Ok(entries) = std::fs::read_dir(&root) else { continue; };
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                let is_app = name.ends_with(".app");
                let hit = spec
                    .dir_keywords
                    .iter()
                    .any(|k| name.contains(&k.to_lowercase()));
                if is_app && hit && entry.path().is_dir() {
                    out.push(entry.path());
                }
            }
        }
        out.sort();
        out.dedup();
        return out;
    }

    #[cfg(not(target_os = "macos"))]
    for exe in spec.exe_names {
        if let Some(p) = app_paths_lookup(exe) {
            let mut cur = p.parent().map(Path::to_path_buf);
            while let Some(dir) = cur {
                out.push(dir.clone());
                cur = dir.parent().map(Path::to_path_buf);
            }
        }
    }

    for root in scan_roots() {
        let mut level = vec![root];
        for _ in 0..2 {
            let mut next = Vec::new();
            for dir in &level {
                let Ok(entries) = std::fs::read_dir(dir) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_lowercase();
                    if !spec.dir_keywords.iter().any(|k| name.contains(k)) {
                        continue;
                    }
                    let path = entry.path();
                    if path.is_dir() {
                        out.push(path.clone());
                        next.push(path);
                    }
                }
            }
            level = next;
            if level.is_empty() {
                break;
            }
        }
    }

    out.sort();
    out.dedup();
    out
}

/// Qoder 的版本化布局：真实客户端在 `<安装根>\.qoder-versions\<版本>\` 下，
/// 取语义化版本最大的那个（Windows 安装器布局，macOS 没有）。
#[cfg(not(target_os = "macos"))]
fn qoder_versioned_exe(root: &Path) -> Option<PathBuf> {
    let versions = root.join(".qoder-versions");
    let Ok(entries) = std::fs::read_dir(&versions) else {
        return None;
    };
    let mut found: Vec<(u64, u64, u64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let mut parts = name.split('.');
        let a = parts
            .next()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        let b = parts
            .next()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        let c = parts
            .next()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        let exe = entry.path().join("Qoder CN.exe");
        if exe.is_file() {
            found.push((a, b, c, exe));
        }
    }
    found
        .into_iter()
        .max()
        .map(|(_, _, _, exe)| exe)
}

/// 千问办公的版本化布局：安装根下是 `Launcher.exe`，真正客户端在 `<安装根>\<版本>\QwenWorkCN.exe`
/// （如 `2.8.0-26121801\QwenWorkCN.exe`），取版本号最大的那份。
#[cfg(not(target_os = "macos"))]
fn qwenwork_versioned_exe(root: &Path) -> Option<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return None;
    };
    let mut found: Vec<((u64, u64, u64, u64), PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let dir_path = entry.path();
        if !dir_path.is_dir() {
            continue;
        }
        let exe = dir_path.join("QwenWorkCN.exe");
        if !exe.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let (semver, build_str) = name.split_once('-').unwrap_or((&name, ""));
        let mut parts = semver.split('.');
        let a = parts.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let b = parts.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let c = parts.next().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let build = build_str.parse::<u64>().unwrap_or(0);
        found.push(((a, b, c, build), exe));
    }
    found.into_iter().max_by_key(|(v, _)| *v).map(|(_, exe)| exe)
}

/// WorkBuddy 5.12+ 的版本化布局：安装根下的 `WorkBuddy.exe` 只是启动器，
/// 真正的 Electron 本体在 `versions/<版本>/WorkBuddy-app.exe`。
///
/// 以 Node 模式取官方密钥时必须直接跑本体 —— 跑启动器只会打印
/// `activation-log ...` 再拉起子进程，stdout 里拿不到密钥。
/// 取版本号最大的那份；不是这种布局（老客户端 / macOS）返回 None。
pub fn workbuddy_app_exe(path: &Path) -> Option<PathBuf> {
    let root = if path.is_dir() { path } else { path.parent()? };
    let entries = std::fs::read_dir(root.join("versions")).ok()?;
    let mut found: Vec<((u64, u64, u64), PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let mut parts = name.split('.');
        let version = (
            parts.next().and_then(|v| v.parse().ok()).unwrap_or(0),
            parts.next().and_then(|v| v.parse().ok()).unwrap_or(0),
            parts.next().and_then(|v| v.parse().ok()).unwrap_or(0),
        );
        let exe = entry.path().join("WorkBuddy-app.exe");
        if exe.is_file() {
            found.push((version, exe));
        }
    }
    found.into_iter().max_by_key(|(version, _)| *version).map(|(_, exe)| exe)
}

/// 已保存的路径始终由对应的平台规则校验。
pub fn validate_client_exe(provider: &str, path: &Path) -> Result<()> {
    let spec = spec_of(provider).ok_or_else(|| anyhow!("该平台没有桌面客户端"))?;
    let file_name = path.file_name().and_then(|name| name.to_str()).unwrap_or("");
    let matches_name = spec
        .exe_names
        .iter()
        .any(|candidate| file_name.eq_ignore_ascii_case(candidate));

    // macOS：客户端是 `<名字>.app`，合法目标是应用包目录本身
    #[cfg(target_os = "macos")]
    {
        let is_app = path.is_absolute()
            && file_name.eq_ignore_ascii_case(&format!("{}.app", spec.app_name))
            && path.is_dir();
        if is_app {
            return Ok(());
        }
        if !matches_name {
            return Err(anyhow!(
                "请选择该平台的客户端：/Applications/{}.app",
                spec.app_name
            ));
        }
        if !path.is_absolute() || !path.is_file() {
            return Err(anyhow!("客户端已移动、删除或无法访问，请重新选择"));
        }
        return Ok(());
    }

    #[cfg(not(target_os = "macos"))]
    {
        let qwenwork_launcher = provider == "qwenwork"
            && file_name.eq_ignore_ascii_case("Launcher.exe")
            && path
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.to_lowercase().contains("qwenwork"));
        if !matches_name && !qwenwork_launcher {
            return Err(anyhow!("请选择该平台的客户端程序：{}", spec.exe_names.join(" 或 ")));
        }
        if !path.is_absolute() || !path.is_file() {
            return Err(anyhow!("客户端程序已移动、删除或无法访问，请重新选择"));
        }
        Ok(())
    }
}

pub fn running_client_exe(provider: &str) -> Option<PathBuf> {
    let spec = spec_of(provider)?;
    winproc::matching_image_paths(spec.exe_names).into_iter()
        .find(|path| validate_client_exe(provider, path).is_ok())
}

#[derive(Debug, Clone, Copy, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ClientPathSource {
    Manual,
    Running,
    Installed,
}

pub fn detect_client_exe(provider: &str) -> Option<(PathBuf, ClientPathSource)> {
    if let Some(path) = running_client_exe(provider) {
        return Some((path, ClientPathSource::Running));
    }
    installed_client_exe(provider)
        .filter(|path| validate_client_exe(provider, path).is_ok())
        .map(|path| (path, ClientPathSource::Installed))
}

pub fn resolve_client_exe(provider: &str, configured: Option<&str>) -> Result<(PathBuf, ClientPathSource)> {
    if let Some(configured) = configured {
        let path = PathBuf::from(configured);
        validate_client_exe(provider, &path)?;
        return Ok((path, ClientPathSource::Manual));
    }
    detect_client_exe(provider).ok_or_else(|| anyhow!("未检测到客户端，请选择它的 .exe 文件"))
}

/// 客户端「可执行文件」路径（macOS 从 `.app` 里取 `Contents/MacOS/<第一个文件>`）。
///
/// 打开应用用 [`client_exe`]（`.app` 走 `open`）；需要**手动 exec** 客户端时用这个
/// （如 WorkBuddy 以 Node 模式调自己的原生 binding 取加密密钥）。
pub fn client_executable(provider: &str) -> Option<PathBuf> {
    let path = client_exe(provider)?;
    Some(executable_in(&path))
}

/// `.app` 应用包 → 包内可执行文件；其他路径原样返回。
pub fn executable_in(path: &Path) -> PathBuf {
    if path.extension().is_none_or(|ext| ext != "app") {
        return path.to_path_buf();
    }
    let macos = path.join("Contents").join("MacOS");
    let Ok(entries) = std::fs::read_dir(&macos) else {
        return path.to_path_buf();
    };
    // 包内通常只有一个可执行文件（Trae / WorkBuddy 的 Electron 就叫 Electron）
    let mut candidates: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|entry| entry.is_file())
        .collect();
    candidates.sort();
    candidates.into_iter().next().unwrap_or_else(|| path.to_path_buf())
}

/// 供客户端凭据和版本读取使用。界面命令使用当前 AppState 里的配置快照。
pub fn client_exe(provider: &str) -> Option<PathBuf> {
    let configured = std::fs::read(super::paths::config_file()).ok()
        .and_then(|bytes| serde_json::from_slice::<super::config::AppConfig>(&bytes).ok())
        .and_then(|mut config| config.client_paths.remove(provider));
    resolve_client_exe(provider, configured.as_deref()).ok().map(|(path, _)| path)
}

#[cfg(target_os = "macos")]
fn installed_client_exe(provider: &str) -> Option<PathBuf> {
    // 候选就是 .app 应用包本身
    let spec = spec_of(provider)?;
    matching_dirs(&spec).into_iter().next()
}

#[cfg(not(target_os = "macos"))]
fn installed_client_exe(provider: &str) -> Option<PathBuf> {
    let Some(spec) = spec_of(provider) else {
        return None;
    };
    let dirs = matching_dirs(&spec);

    // 先只找主 exe（含 Qoder 版本化布局），避免被「启动器」抢先
    if let Some(primary) = spec.exe_names.first() {
        if let Some(path) = app_paths_lookup(primary) {
            return Some(path);
        }
        for dir in &dirs {
            let p = dir.join(primary);
            if p.is_file() {
                return Some(p);
            }
            if provider == "qoder" {
                if let Some(hit) = qoder_versioned_exe(dir) {
                    return Some(hit);
                }
            }
            if provider == "qwenwork" {
                if let Some(hit) = qwenwork_versioned_exe(dir) {
                    return Some(hit);
                }
            }
        }
    }
    // 再找次要候选（Qoder CN Launcher 这类）
    for dir in &dirs {
        for exe in spec.exe_names.iter().skip(1) {
            let p = dir.join(exe);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    // 最后：旧版本写死的路径
    spec.legacy_paths
        .iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
}

/// 本机能找到的全部 Qoder 版本号（`Cosy-Version` 请求头用）。
pub fn qoder_versions() -> Vec<String> {
    let Some(spec) = spec_of("qoder") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for dir in matching_dirs(&spec) {
        let Ok(entries) = std::fs::read_dir(dir.join(".qoder-versions")) else {
            continue;
        };
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                out.push(name.to_string());
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// 客户端本地数据目录（账号的项目/会话都在这里）。
pub fn data_dir(provider: &str) -> Option<PathBuf> {
    let home = dirs::home_dir()?;
    let dir = match provider {
        "minimax" => home.join(".minimax"),
        "qoder" => home.join(".qoder-cn"),
        "miaoshou" => home.join(".meituan-catpaw"),
        "workbuddy" => home.join(".workbuddy"),
        "zcode" => home.join(".zcode"),
        // Trae CN 的 Electron userData 在 %APPDATA%\Trae CN，不在用户主目录下。
        "trae" => PathBuf::from(std::env::var_os("APPDATA")?).join("Trae CN"),
        _ => return None,
    };
    if dir.is_dir() {
        Some(dir)
    } else {
        None
    }
}

/// 启动已经确认路径的客户端。
///
/// ⚠️ 必须**经 explorer 分离启动**：客户端不能作为本进程的直接子进程 ——
/// Electron 客户端启动时先拿单实例锁，拿不到就 `app.quit()` 秒退（退出码 0），
/// 表现是「提示切换成功，但客户端根本没起来」（2026-11-03 实测：从 GUI 宿主
/// 直接 spawn 必现；经 explorer / 控制台启动则正常）。
/// explorer 拉起等价于用户双击：进程上下文干净，父进程也不是我们。
///
/// 启动后还要**确认它真的活了** —— 客户端起不来时不能报成功，否则用户只看到
/// 「已切换并重启」却找不到客户端。
pub fn launch(provider: &str, exe: &Path) -> Result<()> {
    validate_client_exe(provider, exe)?;

    #[cfg(target_os = "macos")]
    {
        // .app 只能通过 LaunchServices 起：`open -a` 会正常激活 Dock 图标与窗口，
        // 直接 exec 包内可执行文件会丢掉激活流程（窗口可能不前置）。
        let status = std::process::Command::new("/usr/bin/open")
            .arg(exe)
            .status()
            .map_err(|e| anyhow!("启动失败：{e}"))?;
        if !status.success() {
            return Err(anyhow!("启动客户端失败（open 退出码 {:?}）", status.code()));
        }
        if wait_until_running(provider, None, std::time::Duration::from_secs(15)) {
            return Ok(());
        }
        return Err(anyhow!("等待客户端启动超时：未检测到客户端进程"));
    }

    #[cfg(not(target_os = "macos"))]
    {
    let exact_path = if (provider == "qoder"
        && exe
            .file_name()
            .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("Qoder CN Launcher.exe")))
        || (provider == "qwenwork"
            && exe
                .file_name()
                .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("Launcher.exe")))
    {
        // Launcher 会把请求交给版本目录里的实际本体 exe。
        None
    } else {
        Some(normalized_exe_path(exe))
    };
    let _ = spawn_hidden("explorer.exe", &[&exe.to_string_lossy()]);

    let timeout = std::time::Duration::from_secs(8);
    if wait_until_running(provider, exact_path.as_deref(), timeout) {
        return Ok(());
    }

    // 没起来：退回直接 spawn，好把退出码如实带出来（explorer 路径拿不到退出码）
    let mut child = std::process::Command::new(exe)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| anyhow!("启动失败：{e}"))?;
    if wait_until_running(provider, exact_path.as_deref(), timeout) {
        return Ok(());
    }
    if let Ok(Some(status)) = child.try_wait() {
        return Err(anyhow!("客户端启动后退出（退出码 {:?}）：请检查客户端是否可以手动打开", status.code()));
    }
    Err(anyhow!("等待客户端启动超时：未检测到所选程序在运行"))
    }
}

fn normalized_exe_path(path: &Path) -> String {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()).to_string_lossy().to_lowercase()
}

/// 等客户端进程出现（Electron 主进程一起来就有进程名，不必等窗口）。
fn wait_until_running(provider: &str, exact_path: Option<&str>, timeout: std::time::Duration) -> bool {
    let Some(spec) = spec_of(provider) else { return false; };
    let deadline = std::time::Instant::now() + timeout;
    while std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(200));
        let started = match exact_path {
            Some(path) => winproc::matching_image_paths(spec.exe_names)
                .iter().any(|running| normalized_exe_path(running) == path),
            None => is_running(provider),
        };
        if started {
            return true;
        }
    }
    false
}

/// 以「不弹控制台窗口」的方式跑一个命令。
#[cfg(windows)]
fn spawn_hidden(program: &str, args: &[&str]) -> std::io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new(program)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
}

#[cfg(not(windows))]
#[allow(dead_code)]
fn spawn_hidden(program: &str, args: &[&str]) -> std::io::Result<std::process::Child> {
    std::process::Command::new(program).args(args).spawn()
}

// ---------------------------------------------------------------------------
// 进程检测（换号前必须确认客户端已完全退出）
// ---------------------------------------------------------------------------

/// 客户端进程的三种状态。
///
/// 关键区别：「**不知道**」≠「**没在跑**」。
/// 凭据刷新这类会**轮换 refresh token** 的动作，一旦不确定客户端状态，
/// 就必须按「可能还在跑」处理 —— 2026-11-11 上游 cockpit-tools 就是在这里
/// 把客户端手里的 RT 轮换掉、导致客户端掉线的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientProcessState {
    /// 确认客户端进程存在
    Running,
    /// 确认没有客户端进程
    Absent,
    /// 枚举失败 / 平台不支持 —— 既不能确认在跑，也不能确认没跑
    Unknown,
}

/// 客户端进程状态（三态）。
///
/// 枚举失败返回 `Unknown` 而不是 `Absent`：调用方要区分
/// 「确认没在跑」（可以安全刷新凭据）与「不知道」（必须保守）。
pub fn client_process_state(provider: &str) -> ClientProcessState {
    process_state_from_names(provider, winproc::process_names_result())
}

/// 一条进程名（Windows 是 exe 名，macOS 是完整路径）是否属于目标客户端。
fn process_name_matches(name: &str, target: &str) -> bool {
    if name.eq_ignore_ascii_case(target) {
        return true;
    }
    // macOS：进程叫 Electron 这类通用名，只能靠 `.app/Contents/MacOS/` 前面的应用名判断
    let token = target.trim_end_matches(".exe").to_lowercase();
    name.contains(".app/contents/macos/") && name.contains(&token)
}

/// 由「进程名枚举结果」推导三态（抽出来便于单测）。
pub fn process_state_from_names(
    provider: &str,
    names: Result<Vec<String>, String>,
) -> ClientProcessState {
    let Some(spec) = spec_of(provider) else {
        return ClientProcessState::Unknown;
    };
    let targets: Vec<String> = spec.exe_names.iter().map(|n| n.to_lowercase()).collect();
    match names {
        Ok(names) => {
            if names
                .iter()
                .any(|name| targets.iter().any(|t| process_name_matches(name, t)))
            {
                ClientProcessState::Running
            } else {
                ClientProcessState::Absent
            }
        }
        // 枚举失败 → 不知道，不是「没在跑」
        Err(_) => ClientProcessState::Unknown,
    }
}

/// 客户端是否正在运行。
///
/// 用 Toolhelp32 快照枚举进程名（W 版 API，中文 exe 名也正确），
/// 与该平台的候选 exe 名做不区分大小写的**全等**比较。
/// Electron 客户端的全部子进程都与其主 exe 同名，比到一个就算在运行。
///
/// ⚠️ 这是**布尔兼容层**：`Unknown`（枚举失败）一律当作 `false`。
/// 涉及刷新 / 改写客户端凭据的地方必须用 `client_process_state`，
/// 否则会在「不知道客户端是否在跑」时误轮换客户端的 refresh token。
pub fn is_running(provider: &str) -> bool {
    client_process_state(provider) == ClientProcessState::Running
}

/// 某个平台客户端的全部进程 id（给需要读进程内存的模块用，如 Trae 会话库密钥扫描）。
///
/// 只有 Windows 的 Trae 密钥扫描会用；mac 上 SIP 禁止读别的进程内存，这条链路不存在。
#[cfg(windows)]
pub(crate) fn client_process_ids(provider: &str) -> Vec<u32> {
    match spec_of(provider) {
        Some(spec) => spec
            .exe_names
            .iter()
            .flat_map(|n| winproc::process_ids_by_image(n))
            .collect(),
        None => Vec::new(),
    }
}

/// 关闭客户端：先请求**优雅关闭**（等价于点窗口的 X），超时再强制结束树。
///
/// 「切换客户端账号」的一条龙（借鉴 Cockpit 的关闭→写入→重启）用它先收掉
/// 正在运行的客户端 —— 客户端退出时会把内存里的登录态写回文件，所以写凭据
/// 之前必须等进程**完全退出**。返回 false 表示实在关不掉（权限不足等）。
pub fn close_client(provider: &str) -> bool {
    let Some(spec) = spec_of(provider) else {
        return false;
    };
    // 「不知道在不在跑」不能当成「已经关掉」：那样会在客户端还活着时写凭据，
    // 被它的退出回写覆盖（2026-12-03 实测：只杀掉子进程、主进程存活，
    // 客户端被留成半死状态，会话消息发不出去）。
    match client_process_state(provider) {
        ClientProcessState::Absent => true,
        ClientProcessState::Unknown => false,
        ClientProcessState::Running => close_running(&spec, provider),
    }
}

/// 关掉正在运行的客户端（调用前已确认它在跑）。
///
/// 1) 先请求优雅关闭；2) 不行就**按 pid** 结束整棵树，并且以「pid 全部消失」
/// 作为唯一成功判据 —— `pkill -f` 的返回值只说明「信号发出去了」，
/// 杀没杀掉必须自己复查。
#[cfg(target_os = "macos")]
fn close_running(spec: &ClientSpec, provider: &str) -> bool {
    // 优雅关闭优先：直接 SIGTERM/SIGKILL 会被 macOS 记成「意外终止」，
    // 用户会看到崩溃报告框。osascript 会一直等应用回话（客户端弹确认框时
    // 实测卡死 90s），所以限时，超时就退回 SIGTERM。
    if !osascript_quit(&spec.app_name, std::time::Duration::from_secs(6)) {
        terminate_app(&spec.app_name, "-TERM");
    }
    if wait_app_gone(&spec.app_name, std::time::Duration::from_secs(4))
        && confirm_stable_exit(provider)
    {
        return true;
    }

    // 强制结束整棵树：Electron 的 helper 从包内起，路径里同样带 `<app>.app/`，
    // 按 pid 逐个杀，多收几轮（子进程可能比主进程晚退）。
    for _ in 0..3 {
        if !terminate_app(&spec.app_name, "-KILL") {
            return false;
        }
        if wait_app_gone(&spec.app_name, std::time::Duration::from_secs(4))
            && confirm_stable_exit(provider)
        {
            return true;
        }
    }
    false
}

#[cfg(not(target_os = "macos"))]
fn close_running(spec: &ClientSpec, provider: &str) -> bool {
    // 1) 优雅关闭：taskkill 发 WM_CLOSE；Electron 应用可能「关到托盘」，等一小段再看。
    for exe in spec.exe_names {
        run_hidden("taskkill", &["/IM", exe, "/T"]);
    }
    if wait_until_stopped(provider, std::time::Duration::from_secs(4))
        && confirm_stable_exit(provider)
    {
        return true;
    }

    // 2) 强制结束进程树（客户端的鉴权日记本身就是按崩溃恢复设计的，能兜住）。
    for _ in 0..3 {
        for exe in spec.exe_names {
            run_hidden("taskkill", &["/IM", exe, "/F", "/T"]);
        }
        if wait_until_stopped(provider, std::time::Duration::from_secs(4))
            && confirm_stable_exit(provider)
        {
            return true;
        }
    }
    false
}

/// mac：请应用自己退出（AppleEvent quit），最多等 `timeout`。
///
/// 返回 true = osascript 正常返回（应用已接受退出请求）；
/// 返回 false = 超时或起不来，调用方应退回强制手段。
#[cfg(target_os = "macos")]
fn osascript_quit(app_name: &str, timeout: std::time::Duration) -> bool {
    let Ok(mut child) = std::process::Command::new("/usr/bin/osascript")
        .args(["-e", &format!("tell application \"{app_name}\" to quit")])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return false;
    };
    let deadline = std::time::Instant::now() + timeout;
    while std::time::Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(200)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    false
}

/// mac：给客户端**每一个进程**发信号（主进程 + Electron helper）。
///
/// 不用 `pkill -f`：它只把信号交出去，返回码不代表杀掉了；而且路径里的 `.`
/// 在正则里是通配符，容易打到不相干的进程。这里先按 `.app` 路径精确枚举 pid，
/// 再逐个 `kill`，成功与否统一由 [`wait_app_gone`] 复查。
///
/// 返回 false = 枚举失败（无法确认），调用方必须按「没关掉」处理。
#[cfg(target_os = "macos")]
fn terminate_app(app_name: &str, signal: &str) -> bool {
    let Ok(pids) = winproc::app_pids(app_name) else {
        return false;
    };
    for pid in pids {
        let _ = std::process::Command::new("/bin/kill")
            .args([signal, &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    true
}

/// mac：等应用**所有**进程消失（按 pid 复查，不依赖进程名匹配）。
#[cfg(target_os = "macos")]
fn wait_app_gone(app_name: &str, timeout: std::time::Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match winproc::app_pids(app_name) {
            Ok(pids) if pids.is_empty() => return true,
            // 枚举失败 = 不知道，宁可报「没关掉」也不能误判成已退出
            Err(_) => return false,
            Ok(_) => {}
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// 进程消失后确认「不再复活、没有晚退的子进程」。
///
/// 2026-10-25 实测踩坑：优雅关闭时客户端退出前会把内存会话写回登录态文件，
/// 子进程/收尾写盘可能比主进程晚一两拍 —— 只看「进程没了」就写凭据，
/// 会被它的收尾写入覆盖，切换白做。静默 1.5 秒复查两轮都干净才算真退出。
fn confirm_stable_exit(provider: &str) -> bool {
    for _ in 0..2 {
        std::thread::sleep(std::time::Duration::from_millis(750));
        if is_running(provider) {
            return false;
        }
    }
    true
}

/// 轮询等待客户端完全退出（Windows：按进程名；mac 用 [`wait_app_gone`] 按 pid）。
#[cfg(not(target_os = "macos"))]
fn wait_until_stopped(provider: &str, timeout: std::time::Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    while std::time::Instant::now() < deadline {
        if !is_running(provider) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    !is_running(provider)
}

/// 静默跑一个命令（不弹控制台窗口）。
#[cfg(windows)]
fn run_hidden(program: &str, args: &[&str]) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = std::process::Command::new(program)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

#[cfg(not(windows))]
#[allow(dead_code)]
fn run_hidden(program: &str, args: &[&str]) {
    let _ = std::process::Command::new(program).args(args).status();
}

#[cfg(windows)]
mod winproc {
    //! Toolhelp32 进程快照和进程映像路径查询。

    use std::ffi::c_void;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    const TH32CS_SNAPPROCESS: u32 = 0x2;
    const INVALID_HANDLE_VALUE: *mut c_void = usize::MAX as *mut c_void;

    #[repr(C)]
    struct ProcessEntry32W {
        dw_size: u32,
        cnt_usage: u32,
        th32_process_id: u32,
        th32_default_heap_id: usize,
        th32_module_id: u32,
        cnt_threads: u32,
        th32_parent_process_id: u32,
        pc_pri_class_base: i32,
        dw_flags: u32,
        sz_exe_file: [u16; 260],
    }

    impl ProcessEntry32W {
        fn zeroed() -> Self {
            Self {
                dw_size: std::mem::size_of::<ProcessEntry32W>() as u32,
                cnt_usage: 0,
                th32_process_id: 0,
                th32_default_heap_id: 0,
                th32_module_id: 0,
                cnt_threads: 0,
                th32_parent_process_id: 0,
                pc_pri_class_base: 0,
                dw_flags: 0,
                sz_exe_file: [0; 260],
            }
        }
    }

    extern "system" {
        fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> *mut c_void;
        fn Process32FirstW(h_snapshot: *mut c_void, lppe: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(h_snapshot: *mut c_void, lppe: *mut ProcessEntry32W) -> i32;
        fn CloseHandle(h_object: *mut c_void) -> i32;
    }

    /// 全部进程名（小写）。
    ///
    /// 枚举失败返回 `Err` —— 调用方需要区分「枚举失败」与「确实没有该进程」：
    /// 前者是**不知道**，后者才是「没在跑」（两者对凭据刷新的含义相反）。
    pub fn process_names_result() -> Result<Vec<String>, String> {
        processes().map(|entries| entries.into_iter().map(|(_, name)| name).collect())
    }

    pub fn matching_image_paths(names: &[&str]) -> Vec<PathBuf> {
        let Ok(entries) = processes() else { return Vec::new(); };
        names.iter().flat_map(|name| {
            entries.iter().filter(|(_, actual)| actual.eq_ignore_ascii_case(name))
                .filter_map(|(pid, _)| image_path(*pid))
        }).collect()
    }

    /// 镜像名（不区分大小写）匹配的全部进程 id。
    pub fn process_ids_by_image(image: &str) -> Vec<u32> {
        let Ok(entries) = processes() else { return Vec::new(); };
        entries
            .iter()
            .filter(|(_, actual)| actual.eq_ignore_ascii_case(image))
            .map(|(pid, _)| *pid)
            .collect()
    }

    fn image_path(pid: u32) -> Option<PathBuf> {
        // 查询时只打开已经按程序名匹配的进程。
        let mut path = vec![0u16; 32768];
        let mut len = path.len() as u32;
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let ok = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len);
            CloseHandle(process);
            (ok != 0).then(|| std::ffi::OsString::from_wide(&path[..len as usize]).into())
        }
    }

    fn processes() -> Result<Vec<(u32, String)>, String> {
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE || snap.is_null() {
                return Err("创建进程快照失败".to_string());
            }
            let mut out = Vec::new();
            let mut entry = ProcessEntry32W::zeroed();
            if Process32FirstW(snap, &mut entry) == 0 {
                CloseHandle(snap);
                return Err("枚举进程失败".to_string());
            }
            loop {
                let len = entry
                    .sz_exe_file
                    .iter()
                    .position(|c| *c == 0)
                    .unwrap_or(entry.sz_exe_file.len());
                let name = String::from_utf16_lossy(&entry.sz_exe_file[..len]).to_lowercase();
                out.push((entry.th32_process_id, name));
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
            CloseHandle(snap);
            Ok(out)
        }
    }
}

#[cfg(target_os = "macos")]
mod winproc {
    use std::path::PathBuf;

    /// 全部进程的「一行一条」描述（`pgrep -fl .` 的输出，小写）。
    ///
    /// 为什么不用 `ps`：进程名在 mac 上不可靠 —— Trae CN 和 WorkBuddy 的应用包里
    /// 可执行文件都叫 `Electron`，只有完整命令行里的 `.app` 路径能区分它们。
    /// `pgrep -fl` 给的正是「pid + 完整命令行」。
    fn process_lines() -> Result<Vec<String>, String> {
        let out = std::process::Command::new("/usr/bin/pgrep")
            .args(["-fl", "."])
            .output()
            .map_err(|e| format!("调用 pgrep 失败：{e}"))?;
        // pgrep 退出码 1 = 没有任何匹配，是正常情况
        if !out.status.success() && out.status.code() != Some(1) {
            return Err(format!("pgrep 返回 {:?}", out.status.code()));
        }
        Ok(String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|line| line.trim().to_lowercase())
            .filter(|line| !line.is_empty())
            .collect())
    }

    /// 从命令行里取出 `.app` 应用包路径：`/applications/x.app/contents/macos/x` → `/Applications/x.app`
    fn app_bundle_of(line: &str) -> Option<PathBuf> {
        const MARK: &str = ".app/contents/macos/";
        let idx = line.find(MARK)?;
        let app = &line[..idx + ".app".len()];
        Some(PathBuf::from(app))
    }

    /// 进程命令行列表（比较规则见 `process_name_matches`）。
    pub fn process_names_result() -> Result<Vec<String>, String> {
        process_lines()
    }

    /// 某个 `.app` 应用包关联的全部进程 pid（主进程 + 包内 helper）。
    ///
    /// helper 的路径形如
    /// `/Applications/X.app/Contents/Frameworks/X Helper.app/Contents/MacOS/X Helper`，
    /// 同样带 `/x.app/contents/macos/`，所以按这个标记筛就够。
    /// 返回 Err = 枚举失败（调用方按「不知道」处理，不能当成「没在跑」）。
    pub fn app_pids(app_name: &str) -> Result<Vec<i32>, String> {
        let needle = format!("/{}.app/contents/macos/", app_name.to_lowercase());
        let mut pids: Vec<i32> = process_lines()?
            .iter()
            .filter(|line| line.contains(&needle))
            .filter_map(|line| super::pid_of_line(line))
            .collect();
        pids.sort_unstable();
        pids.dedup();
        Ok(pids)
    }

    /// 按「命令行里包含应用名」匹配运行中的客户端，返回 `.app` 应用包路径。
    pub fn matching_image_paths(names: &[&str]) -> Vec<PathBuf> {
        let Ok(lines) = process_lines() else {
            return Vec::new();
        };
        let mut out: Vec<PathBuf> = Vec::new();
        for name in names {
            let token = name.to_lowercase().replace(".exe", "");
            for line in &lines {
                if line.contains(".app/contents/macos/") && line.contains(&token) {
                    if let Some(app) = app_bundle_of(line) {
                        out.push(app);
                    }
                }
            }
        }
        out.sort();
        out.dedup();
        out
    }
}

/// `pgrep -fl` 的一行（`<pid> <命令行>`）→ pid。抽出来便于单测。
#[cfg(target_os = "macos")]
fn pid_of_line(line: &str) -> Option<i32> {
    line.split_whitespace().next()?.parse().ok()
}

#[cfg(not(any(windows, target_os = "macos")))]
mod winproc {
    pub fn matching_image_paths(_names: &[&str]) -> Vec<std::path::PathBuf> {
        Vec::new()
    }

    /// 没有进程枚举的平台一律「不知道」，
    /// 不能当成「客户端没在跑」（那会让凭据刷新顶掉客户端的登录）。
    pub fn process_names_result() -> Result<Vec<String>, String> {
        Err("当前平台不支持进程枚举".to_string())
    }
}

// ---------------------------------------------------------------------------
// 统计（只读，给 UI 一个「这个账号有多少东西」的直观感受）
// ---------------------------------------------------------------------------

/// 统计数据目录里的项目/会话数量。
pub fn account_stats(provider: &str) -> Option<(usize, usize)> {
    let home = dirs::home_dir()?;
    match provider {
        // MiniMax 的数据分两处：.minimax（会话/鉴权）与 .minimax-agent-cn（项目/配置）
        "minimax" => {
            let projects = home.join(".minimax-agent-cn").join("projects");
            let sessions = home.join(".minimax").join("v2").join("sessions");
            Some((count_dirs(&projects), count_dirs(&sessions)))
        }
        "qoder" => {
            let projects = home.join(".qoder-cn").join("projects");
            let sessions = home.join(".qoder-cn").join("logs").join("sessions");
            Some((count_dirs(&projects), count_dirs(&sessions)))
        }
        // 妙手的工作区在用户 id 目录下，结构因版本而异，只数一层
        "miaoshou" => {
            let root = home.join(".meituan-catpaw");
            Some((count_dirs(&root), count_files(&root, "auth.json")))
        }
        _ => None,
    }
}

fn count_files(dir: &Path, name: &str) -> usize {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.path().file_name().and_then(|n| n.to_str()) == Some(name))
                .count()
        })
        .unwrap_or(0)
}

fn count_dirs(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .map(|entries| entries.flatten().filter(|e| e.path().is_dir()).count())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 客户端exe能定位或至少不panic() {
        // 本机装了 MiniMax / Qoder / 妙手，定位应该成功；没装的机器只要求不 panic
        for provider in ["minimax", "qoder", "miaoshou", "unknown"] {
            let _ = client_exe(provider);
            let _ = is_running(provider);
        }
    }

    #[test]
    fn 手动路径优先且按平台验证() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("WorkBuddy.exe");
        std::fs::write(&path, []).unwrap();
        let setting = path.to_str().unwrap();
        let (resolved, source) = resolve_client_exe("workbuddy", Some(setting)).unwrap();
        assert_eq!(resolved, path);
        assert!(matches!(source, ClientPathSource::Manual));
        assert!(resolve_client_exe("qoder", Some(setting)).is_err());
        std::fs::remove_file(&path).unwrap();
        assert!(resolve_client_exe("workbuddy", Some(setting)).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn 进程名可枚举() {
        // 至少能列出当前进程（测试进程自身）
        let names = winproc::process_names_result().expect("Toolhelp32 应该能枚举到进程");
        assert!(!names.is_empty(), "Toolhelp32 应该能枚举到进程");
    }

    #[cfg(windows)]
    #[test]
    fn 可读取运行中进程的实际路径() {
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_str().unwrap();
        let paths = winproc::matching_image_paths(&[name]);
        assert!(paths.iter().any(|path| normalized_exe_path(path) == normalized_exe_path(&exe)));
    }

    #[test]
    fn 进程状态三态_枚举失败算未知而不是没在跑() {
        // 枚举失败 → Unknown（不是 Absent）：调用方要区分「不知道」与「没在跑」，
        // 否则会在客户端其实还在跑的时候把它的 refresh token 轮换掉（掉线）。
        assert_eq!(
            process_state_from_names("minimax", Err("boom".to_string())),
            ClientProcessState::Unknown
        );
        // 枚举成功但没有客户端 → Absent
        assert_eq!(
            process_state_from_names("minimax", Ok(vec!["explorer.exe".to_string()])),
            ClientProcessState::Absent
        );
        // 枚举成功且命中 → Running
        assert_eq!(
            process_state_from_names("minimax", Ok(vec!["minimax code.exe".to_string()])),
            ClientProcessState::Running
        );
        // 未知平台 → Unknown
        assert_eq!(
            process_state_from_names("unknown-provider", Ok(Vec::new())),
            ClientProcessState::Unknown
        );
    }

    #[test]
    fn 码道进程能认出来才不会误刷它的token() {
        // 码道在跑时它自己每小时续期；我们要靠这个判断来决定「绝不插手」。
        assert_eq!(
            process_state_from_names("codearts", Ok(vec!["codearts.exe".to_string()])),
            ClientProcessState::Running
        );
        assert_eq!(
            process_state_from_names("codearts", Ok(vec!["explorer.exe".to_string()])),
            ClientProcessState::Absent
        );
    }

    #[test]
    fn workbuddy_只认WorkBuddy不认旧CodeBuddy() {
        // 本工具的登录态写在 `%APPDATA%\WorkBuddy`，旧 CodeBuddy 用
        // `%APPDATA%\CodeBuddy` —— 解析到旧版会出现「切换成功但账号没变」。
        let spec = spec_of("workbuddy").expect("workbuddy 应有 spec");
        assert_eq!(spec.exe_names, &["WorkBuddy.exe", "WorkBuddy-app.exe"]);
        assert_eq!(spec.dir_keywords, &["workbuddy"]);
    }

    #[test]
    fn workbuddy_版本化布局取最新的本体() {
        let dir = tempfile::tempdir().unwrap();
        let launcher = dir.path().join("WorkBuddy.exe");
        std::fs::write(&launcher, []).unwrap();
        for version in ["5.11.0", "5.12.3"] {
            let app = dir
                .path()
                .join("versions")
                .join(version)
                .join("WorkBuddy-app.exe");
            std::fs::create_dir_all(app.parent().unwrap()).unwrap();
            std::fs::write(&app, []).unwrap();
        }
        let resolved = workbuddy_app_exe(&launcher).expect("应解析到本体");
        assert_eq!(
            resolved,
            dir.path()
                .join("versions")
                .join("5.12.3")
                .join("WorkBuddy-app.exe")
        );
        // 传进来的已经是本体：保持原样（不会往上再找一圈）
        assert_eq!(workbuddy_app_exe(&resolved), None);
        // 老布局没有 versions 目录
        let plain = dir.path().join("legacy").join("WorkBuddy.exe");
        assert_eq!(workbuddy_app_exe(&plain), None);
    }

    #[test]
    fn workbuddy_应能定位到安装好的客户端() {
        let Some((exe, _)) = detect_client_exe("workbuddy") else {
            return; // 本机没装客户端：只要求不 panic
        };
        #[cfg(target_os = "macos")]
        assert_eq!(
            exe.file_name().unwrap_or_default().to_string_lossy(),
            "WorkBuddy.app",
            "解析到了 {exe:?}"
        );
        #[cfg(not(target_os = "macos"))]
        assert!(
            matches!(
                exe.file_name().unwrap_or_default().to_string_lossy().as_ref(),
                "WorkBuddy.exe" | "WorkBuddy-app.exe"
            ),
            "解析到了 {exe:?}"
        );
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn qwenwork_版本化目录优先取最高版本本体() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("QwenWorkCN");
        for ver in ["2.7.9-26110101", "2.8.0-26121801"] {
            let exe = root.join(ver).join("QwenWorkCN.exe");
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::write(&exe, []).unwrap();
        }
        let resolved = qwenwork_versioned_exe(&root).expect("应定位到最高版本本体");
        assert_eq!(resolved, root.join("2.8.0-26121801").join("QwenWorkCN.exe"));

        // 手动选择 QwenWorkCN 目录下的 Launcher.exe 也应校验通过，其他目录的 Launcher.exe 应拒绝
        let launcher = root.join("Launcher.exe");
        std::fs::write(&launcher, []).unwrap();
        assert!(validate_client_exe("qwenwork", &launcher).is_ok());

        let other = dir.path().join("OtherApp").join("Launcher.exe");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::write(&other, []).unwrap();
        assert!(validate_client_exe("qwenwork", &other).is_err());
    }

    #[test]
    fn 新增五平台均已配置客户端规则且检测不panic() {
        for provider in ["loomy", "lingxi", "xiaohuanxiong", "qwenwork", "dumate"] {
            assert!(spec_of(provider).is_some(), "{provider} 缺少 launcher 规则");
            let detected = detect_client_exe(provider);
            println!("DETECT {provider} => {detected:?}");
        }
    }

    #[test]
    fn app包路径能取出包内可执行文件() {
        // macOS 的 `.app` 只能 `open`；要手动 exec（读官方密钥）必须换成包内二进制
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Demo.app");
        let macos = app.join("Contents").join("MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        std::fs::write(macos.join("Electron"), b"bin").unwrap();
        assert_eq!(executable_in(&app), macos.join("Electron"));

        // 非 .app 原样返回（Windows 的 exe 路径走这条）
        let plain = dir.path().join("WorkBuddy.exe");
        std::fs::write(&plain, b"").unwrap();
        assert_eq!(executable_in(&plain), plain);

        // 空 .app（结构异常）也原样返回，由调用方如实报错
        let empty = dir.path().join("Empty.app");
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(executable_in(&empty), empty);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn 从pgrep行里取pid() {
        assert_eq!(
            pid_of_line("1234 /applications/workbuddy.app/contents/macos/electron"),
            Some(1234)
        );
        assert_eq!(pid_of_line(""), None);
        assert_eq!(pid_of_line("not-a-pid cmd"), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn app_pids只认应用包路径且不存在时返回空() {
        // 枚举成功但没有这个应用 → 空列表（Err 才代表「不知道」）
        let pids = winproc::app_pids("CheckinBoxNoSuchApp").expect("pgrep 应能枚举进程");
        assert!(pids.is_empty());
    }
}
