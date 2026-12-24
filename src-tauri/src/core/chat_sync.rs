//! 换号时同步客户端本地聊天记录（机制调研自上游 Cockpit Tools）。
//!
//! WorkBuddy 5.x 的会话记录由 `~/.workbuddy/workbuddy.db` 中 `sessions.user_id`
//! 过滤。切号前把所有未删除会话重映射到目标 UID；旧版扩展目录仍做文件级合并。
//!
//! 本项目的两个客户端形态不同，分别落地为：
//!
//! * **WorkBuddy 5.x**——切号时备份并更新 `workbuddy.db` 的活动会话 `user_id`，
//!   让客户端查询时能看到原账号会话；旧版 CodeBuddy IDE 扩展目录保留兼容路径。
//! * **Qoder CN**——会话索引和消息在 `main.sqlite`，项目正文在
//!   `~/.qoder-cn/projects`。客户端数据库没有账号字段；会话在本机共享，
//!   切号时不搬动数据库或项目文件。
//!
//! 触发时机与上游一致：**换号写凭据之前**（客户端已完全退出），见
//! `client_switch::switch`。MiniMax Code 的会话存在**本机**（`~/.minimax/v2/sqlite/runtime-state.sqlite`
//! 的 `local_runtime_sessions` + `~/.minimax/sessions`），但表结构里**没有账号字段** ——
//! 各账号共用同一份历史（2026-12-02 实证：14 个会话 / 8307 条消息，无 user/account 列），
//! 所以切号不需要迁移，也不该搬它的库。
//!
//! 安全边界（**每次同步都先备份，宁可不同步也不丢数据**）：
//!   * 动手前把涉及的现有文件**先备份**到
//!     `chat_history\<provider>\_backups\<操作id>\`（每次操作独立目录，
//!     不覆盖旧备份、不自动清理）；
//!   * 旧版 Qoder 账号归档保留作历史恢复，不再参与新切换，避免搬走共享聊天索引；
//!   * WorkBuddy **只读来源账号**，目标账号的会话只增不删；替换任何会话/索引前，
//!     先把原目录/原文件整个移进备份；
//!   * sqlite 必须**主库 + `-wal`/`-shm` 成组**搬，否则数据不一致；
//!   * 归档用 staging + rename（旧归档先改名让位再删），回填失败自动把现场移回，
//!     进程任何时刻被强杀，旧数据或新数据总有一份完整存在；
//!   * uid/账号 id 拼路径前做安全校验（单级路径，拒绝 `..`、分隔符、符号链接）；
//!     目录联接（junction）放行 —— 用户常用它把多个账号的会话目录指到同一物理目录
//!     （见 `is_real_symlink`）；
//!   * 客户端必须在运行检测不通过（`launcher::is_running`）时拒绝执行。

use anyhow::{anyhow, Result};
use rusqlite::Connection;
use serde::Serialize;
use std::io::Read;
use std::path::{Path, PathBuf};

use super::paths::{data_dir, ensure_dir};

/// 一次聊天记录同步的结果（给前端 toast 和日志）。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChatSyncReport {
    /// swapped（Qoder 换库）/ merged（WorkBuddy 合并）/ cleared（目标无归档，清空现场）/ skipped
    pub action: String,
    /// 人话说明，直接可展示
    pub detail: String,
    /// 搬动/合并的文件数
    pub files: usize,
    /// 涉及的字节数
    pub bytes: u64,
    /// WorkBuddy 合并：新带入的会话数
    pub added: usize,
    /// WorkBuddy 合并：以新版本替换的会话数
    pub replaced: usize,
}

/// 这个平台是否需要用户可配置的会话迁移开关。
/// Qoder 的本地会话库本来就是跨账号共享；MiniMax 的会话由服务端同步。
/// Trae CN 的会话库按 `project.user_id` 隔离且加密，迁移在 `core/trae_session.rs`。
pub fn supports(provider: &str) -> bool {
    // Trae 的会话库是 SQLCipher，密钥只存在于客户端进程内存里 —— macOS 的 SIP
    // 禁止读别的进程内存，这条链路在 mac 上永久不可用（换号本身照常）。
    #[cfg(target_os = "macos")]
    {
        // Qoder 的会话库没有账号归属列，本来就是「本机共享」，mac 同样可用；
        // Trae 的会话库是 SQLCipher，密钥只在客户端进程内存里（SIP 禁读），永久不支持。
        return matches!(provider, "workbuddy" | "qoder");
    }
    #[cfg(not(target_os = "macos"))]
    matches!(provider, "workbuddy" | "trae")
}

/// 会话同步在**当前平台**不可用时，给界面一句准确的原因（None = 支持，或本来就不需要）。
pub fn unsupported_reason(provider: &str) -> Option<&'static str> {
    #[cfg(target_os = "macos")]
    if provider == "trae" {
        return Some(
            "macOS 读不到 Trae 会话库的密钥（SIP 禁止读客户端进程内存），换号时不迁移会话；\
             切回原账号仍能看到旧会话",
        );
    }
    let _ = provider;
    None
}

/// 换号入口：把聊天记录从 `from` 账号带到 `to` 账号名下。
///
/// Qoder 使用单机共享会话库，不依赖来源 UID；WorkBuddy 仍需识别来源账号；
/// Trae 的 `from` 是客户端真实 uid（不是账号池里的哈希 id），识别不到就不动数据。
/// 调用方保证客户端已完全退出；这里再做一次进程防御。
pub fn sync_on_switch(provider: &str, from: Option<&str>, to: &str) -> Result<ChatSyncReport> {
    if provider == "trae" {
        return sync_trae_on_switch(from, to);
    }
    if !matches!(provider, "workbuddy" | "qoder") {
        return Ok(skipped("该平台不需要/不支持聊天记录同步"));
    }
    if super::launcher::is_running(provider) {
        return Err(anyhow!("客户端正在运行，不能同步聊天记录"));
    }
    if provider == "qoder" {
        let op = operation_id();
        return share_qoder_chat(
            &qoder_user_data()?,
            &qoder_archive_root(),
            &backup_root("qoder", &op),
        );
    }
    let Some(from) = from.filter(|f| !f.is_empty()) else {
        return Ok(skipped("没识别出客户端当前登录的账号，聊天记录保持原样"));
    };
    // 「目标 == 当前登录」不等于不用同步：数据库里可能还挂着别的账号名下的会话
    // （回滚登录态、换号中途失败都会这样）。要不要迁一律以数据库实际归属为准，
    // 只有「合并列表快照」这一步在同账号时没有意义、才跳过。
    let same_account = from == to;
    validate_path_segment(from)?;
    validate_path_segment(to)?;

    let op = operation_id();
    match provider {
        "qoder" => unreachable!("Qoder shared history returns before account-specific sync"),
        "workbuddy" => {
            let Some(config_root) = workbuddy_config_dir() else {
                return Ok(skipped("无法定位 WorkBuddy 本地数据目录"));
            };
            let backup = backup_root("workbuddy", &op);
            let mut report = remap_workbuddy_database_user_id(
                &config_root.join("workbuddy.db"), to, &backup.join("database"),
            )?;

            // Sidebar snapshot is a cache/seed; the database user_id is the
            // authoritative filter used by WorkBuddy 5.x to list sessions.
            let snapshot = config_root.join(from).join("sidebar-list-snapshot.json");
            if !same_account && snapshot.is_file() {
                match sync_workbuddy_sidebar_snapshot(&config_root, from, to, &backup) {
                    Ok(snapshot_report) => combine_workbuddy_reports(&mut report, snapshot_report),
                    Err(error) => {
                        report.detail = format!("数据库会话已迁移；更新列表快照时遇到问题：{error}");
                    }
                }
            }

            // Preserve compatibility with older WorkBuddy/CodeBuddy versions
            // that keep transcript indexes in per-UID extension directories.
            if let Some(extension_root) = workbuddy_extension_data_dir(from, to) {
                let source = extension_root.join(from);
                if source.is_dir() {
                    match merge_uid_history(&extension_root, from, to, &backup.join("legacy-extension")) {
                        Ok(extension_report) => combine_workbuddy_reports(&mut report, extension_report),
                        Err(error) => {
                            report.detail = format!("{}；旧版扩展会话目录合并失败：{error}", report.detail);
                        }
                    }
                }
            }

            if report.added == 0 && report.replaced == 0 && report.detail.is_empty() {
                Ok(skipped("WorkBuddy 数据库中没有可同步的活动会话"))
            } else {
                if report.detail.is_empty() {
                    report.detail = format!("已将 WorkBuddy 本地活动会话共享给目标账号：{} 条", report.added);
                }
                Ok(report)
            }
        }
        _ => Ok(skipped("未知平台")),
    }
}

fn skipped(reason: &str) -> ChatSyncReport {
    ChatSyncReport {
        action: "skipped".into(),
        detail: reason.to_string(),
        ..Default::default()
    }
}

/// Trae CN 换号：把来源账号名下的本地会话挂到目标账号（`core/trae_session.rs`）。
///
/// 密钥来自 `core/trae_key.rs`：调用方在**关客户端之前**已尽量扫好并存盘，
/// 这里只做「存盘密钥 + 首页 HMAC 验证」；拿不到就跳过，绝不阻断换号。
/// 旧库三件套由原子替换移进 `chat_history\trae\_backups\<操作id>\_old\`。
fn sync_trae_on_switch(from: Option<&str>, to: &str) -> Result<ChatSyncReport> {
    if super::launcher::is_running("trae") {
        return Err(anyhow!("Trae 客户端正在运行，不能迁移会话"));
    }
    let Some(db) = super::trae_session::live_db() else {
        return Ok(skipped("本机没有 Trae 会话库，聊天记录保持原样"));
    };
    let Some(from) = from.filter(|f| !f.trim().is_empty()) else {
        return Ok(skipped("没识别出客户端当前登录的账号，聊天记录保持原样"));
    };
    if from == to {
        return Ok(skipped("目标账号与当前登录账号相同，无需同步"));
    }
    let Some(key) = super::trae_key::resolve_key(&db).ok() else {
        return Ok(skipped(
            "没拿到 Trae 会话库密钥（客户端未运行且从未存过密钥），本次未处理会话；\
             请让 Trae 保持运行再切一次号即可自动扫到",
        ));
    };
    let op = operation_id();
    let report = super::trae_session::sync_on_switch(&db, &key, from, to, &backup_root("trae", &op))?;
    if report.moved_sessions == 0 {
        return Ok(skipped(&report.detail));
    }
    Ok(ChatSyncReport {
        action: "moved".into(),
        detail: report.detail.clone(),
        files: 1,
        bytes: report.write.as_ref().map(|w| w.changed_bytes).unwrap_or(0),
        added: report.moved_sessions,
        replaced: report.created_projects,
    })
}

/// 操作 id：时间戳 + 进程号，备份目录互不覆盖。
fn operation_id() -> String {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    format!("{ts}-{}", std::process::id())
}

/// 账号 id 拼进路径前校验：只允许单级普通路径段。
///
/// 账号 id 来自客户端文件/上游响应，属于**外部输入**；混进 `..` 或分隔符
/// 会把归档写到任意位置，必须先拒掉。
fn validate_path_segment(id: &str) -> Result<()> {
    if id.is_empty() || id != id.trim() {
        return Err(anyhow!("账号 id 为空或含首尾空白"));
    }
    if id.contains('/') || id.contains('\\') || id.contains("..") || id.contains('\0') {
        return Err(anyhow!("账号 id 含不安全的路径字符"));
    }
    match Path::new(id).components().next() {
        Some(std::path::Component::Normal(_)) => Ok(()),
        _ => Err(anyhow!("账号 id 不是安全的单级路径")),
    }
}

/// 路径是不是**真符号链接**。
///
/// Windows 上 `FileType::is_symlink()` 对目录联接（junction，
/// `IO_REPARSE_TAG_MOUNT_POINT`）和真符号链接（`IO_REPARSE_TAG_SYMLINK`）都返回
/// true。而用 junction 把多个账号的会话目录指到同一物理目录、共享本地会话是
/// Windows 上的常规做法（上游 cockpit-tools #3159 就是把它当攻击拦掉，导致切号
/// 直接失败）。这里按 reparse tag 区分：
///
///   * junction → 放行（当普通目录处理，正常读取/递归）；
///   * 真符号链接 → 按链接处理（拒绝写入 / 跳过）；
///   * 其它未知 reparse 点、或读取 tag 失败 → 也按链接处理（fail-closed，宁可不同步）。
#[cfg(windows)]
fn is_real_symlink(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FindClose, FindFirstFileW, GetFileAttributesW, FILE_ATTRIBUTE_REPARSE_POINT,
        WIN32_FIND_DATAW,
    };

    /// 目录联接（junction）。
    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
    // 不存在 / 普通文件目录：不是链接
    if attrs == u32::MAX || attrs & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
        return false;
    }
    let mut data: WIN32_FIND_DATAW = unsafe { std::mem::zeroed() };
    let handle = unsafe { FindFirstFileW(wide.as_ptr(), &mut data) };
    if handle.is_null() || handle as isize == -1 {
        return true; // 探测失败：按链接处理
    }
    unsafe { FindClose(handle) };
    data.dwReserved0 != IO_REPARSE_TAG_MOUNT_POINT
}

#[cfg(not(windows))]
fn is_real_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
}

/// 存在即拒绝的真符号链接检查（上游同款防护：防目录被链到别处被误写）。
/// junction 放行，见 `is_real_symlink`。
fn reject_symlink(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => {
            if is_real_symlink(path) {
                Err(anyhow!("拒绝通过符号链接读写：{}", path.display()))
            } else {
                Ok(())
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow!("读取路径属性失败 {}: {e}", path.display())),
    }
}

/// 递归复制目录（跳过真符号链接，跟随 junction），返回（文件数, 字节数）。
fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(usize, u64)> {
    copy_dir_inner(src, dst, 0)
}

fn copy_dir_inner(src: &Path, dst: &Path, depth: usize) -> Result<(usize, u64)> {
    /// 跟随 junction 后可能成环，给一个足够深的兜底
    const MAX_DEPTH: usize = 32;
    if depth > MAX_DEPTH {
        return Ok((0, 0));
    }
    ensure_dir(dst)?;
    let mut files = 0usize;
    let mut bytes = 0u64;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path)?;
        if is_real_symlink(&path) {
            continue;
        }
        let target = dst.join(entry.file_name());
        if meta.is_dir() {
            let (f, b) = copy_dir_inner(&path, &target, depth + 1)?;
            files += f;
            bytes += b;
        } else if meta.is_file() {
            std::fs::copy(&path, &target)?;
            files += 1;
            bytes += meta.len();
        }
    }
    Ok((files, bytes))
}

/// 删除目录（不存在不算错）。
fn remove_dir_all_quiet(path: &Path) {
    let _ = std::fs::remove_dir_all(path);
}

/// 把现场聊天库文件移进 trash（同盘 rename 优先，失败退回复制+删除）。
#[cfg(test)]
fn move_live_to_trash(_root: &Path, live: &[Vec<PathBuf>], trash: &Path) {
    for group in live {
        for src in group.iter().filter(|p| p.is_file()) {
            let name = src.file_name().unwrap();
            let dst = trash.join(name);
            let moved = std::fs::rename(src, &dst)
                .or_else(|_| std::fs::copy(src, &dst).and_then(|_| std::fs::remove_file(src)));
            if moved.is_err() {
                // 移不走就留着：宁可同步不完整，不能删用户的聊天库
            }
        }
    }
}

/// 回填失败时把 trash 里的文件尽量移回现场。
#[cfg(test)]
fn restore_from_trash(root: &Path, trash: &Path) {
    if let Ok(entries) = std::fs::read_dir(trash) {
        for entry in entries.flatten() {
            let _ = std::fs::rename(entry.path(), root.join(entry.file_name()));
        }
    }
}

/// 从归档 payload 回填聊天库到 userData 根（主文件 + sidecar 成组）。
#[cfg(test)]
fn fill_from_payload(
    root: &Path,
    payload: &Path,
    files: &mut usize,
    bytes: &mut u64,
) -> Result<()> {
    for f in QODER_CHAT_FILES {
        let src = payload.join(f);
        if src.is_file() {
            std::fs::copy(&src, root.join(f))?;
            *files += 1;
            *bytes += std::fs::metadata(&src).map(|m| m.len()).unwrap_or(0);
        }
        for side in [format!("{f}-wal"), format!("{f}-shm")] {
            let side_src = payload.join(&side);
            if side_src.is_file() {
                std::fs::copy(&side_src, root.join(&side))?;
            } else {
                let _ = std::fs::remove_file(root.join(&side));
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Qoder CN：文件级换库
// ---------------------------------------------------------------------------

/// Qoder 的聊天库（相对 userData 根）。会话正文/消息全在 `main.sqlite`，
/// 另两个是聊天相关的配套库；一律**主文件 + `-wal`/`-shm` 成组**处理。
/// 不搬迁移台账（sessionMigration/memoryMigration，设备级状态）与
/// `qoder-data.v1.json`（agent 运行时配置，非聊天，且含 deviceId）。
#[cfg(test)]
const QODER_CHAT_FILES: &[&str] = &[
    "main.sqlite",
    "chat-session-turn-payload-buffer.sqlite",
    "collaboration-message-cache.sqlite",
];

fn qoder_user_data() -> Result<PathBuf> {
    // Windows `%APPDATA%`，macOS `~/Library/Application Support`
    let base = crate::core::platform::appdata::roaming()
        .ok_or_else(|| anyhow!("找不到用户应用数据目录"))?;
    let dir = base.join("com.qodercn.app.stable");
    dir.is_dir()
        .then_some(dir)
        .ok_or_else(|| anyhow!("没有找到 Qoder CN 客户端的数据目录"))
}

/// Qoder stores sessions/messages and their workspace catalog in the device-local
/// main database, with transcript files under `~/.qoder-cn/projects`. The
/// database has no account ownership column, so keeping it in place preserves
/// history across credential switches. Old per-account archives may have been
/// swapped into the live database without their `workspaces` rows; restore those
/// alongside chat rows so Qoder can render its workspace/session sidebar.
fn share_qoder_chat(root: &Path, archive_root: &Path, backup_dir: &Path) -> Result<ChatSyncReport> {
    let db_path = root.join("main.sqlite");
    if !db_path.is_file() {
        return Ok(ChatSyncReport {
            action: "shared".into(),
            detail: "Qoder 的会话记录由本机共享；客户端尚未创建会话数据库".into(),
            ..Default::default()
        });
    }
    reject_symlink(root)?;
    reject_symlink(&db_path)?;
    for suffix in ["-wal", "-shm"] {
        let mut sidecar = db_path.as_os_str().to_os_string();
        sidecar.push(suffix);
        reject_symlink(&PathBuf::from(sidecar))?;
    }

    // Previous versions moved main.sqlite into a per-account archive, which
    // could leave the live database empty. Merge only chat_* rows back into
    // the shared database; app settings, migrations and credentials stay put.
    let mut sources = Vec::new();
    if archive_root.is_dir() {
        reject_symlink(archive_root)?;
        for entry in std::fs::read_dir(archive_root)? {
            let entry = entry?;
            let uid = entry.file_name().to_string_lossy().into_owned();
            if uid == "_backups" || uid.starts_with('.') || validate_path_segment(&uid).is_err() {
                continue;
            }
            let payload = entry.path().join("payload");
            reject_symlink(&payload)?;
            let source = payload.join("main.sqlite");
            if !source.is_file() { continue; }
            reject_symlink(&entry.path())?;
            reject_symlink(&source)?;
            for suffix in ["-wal", "-shm"] {
                let mut sidecar = source.as_os_str().to_os_string();
                sidecar.push(suffix);
                reject_symlink(&PathBuf::from(sidecar))?;
            }
            sources.push(source);
        }
    }

    let mut connection = Connection::open(&db_path)?;
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    let has_sessions: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='chat_sessions')",
        [],
        |row| row.get(0),
    )?;
    if !has_sessions {
        return Ok(ChatSyncReport {
            action: "shared".into(),
            detail: "Qoder 的本地会话库结构尚未初始化；切换时没有移动或清理任何记录".into(),
            ..Default::default()
        });
    }

    let mut live_sessions: usize = connection.query_row(
        "SELECT COUNT(*) FROM chat_sessions", [], |row| row.get(0),
    )?;
    let mut recovered_sessions = 0usize;
    let mut recovered_workspaces = 0usize;
    let mut recovered_rows = 0usize;
    let mut schema_mismatch = false;

    // Attach source DBs first so the operation can be rolled back as one unit.
    for (index, source) in sources.iter().enumerate() {
        let alias = format!("history_{index}");
        let source_path = source.to_string_lossy();
        connection.execute(&format!("ATTACH DATABASE ?1 AS {alias}"), [source_path.as_ref()])?;
    }

    connection.execute_batch("PRAGMA foreign_keys = OFF;")?;
    let mut pending_rows = 0usize;
    for (index, _) in sources.iter().enumerate() {
        let alias = format!("history_{index}");
        let source_tables = qoder_history_tables(&connection, &alias)?;
        for table in source_tables {
            if table.contains("fts") { continue; }
            let source_info = qoder_table_columns(&connection, &alias, &table)?;
            let target_info = qoder_table_columns(&connection, "main", &table)?;
            if source_info.iter().map(|c| &c.0).ne(target_info.iter().map(|c| &c.0)) {
                schema_mismatch = true;
                continue;
            }
            let keys: Vec<_> = target_info.iter().filter(|c| c.1 > 0).map(|c| c.0.clone()).collect();
            if keys.is_empty() { continue; }
            let predicate = keys.iter().map(|key| format!("dst.\"{key}\" IS src.\"{key}\"")).collect::<Vec<_>>().join(" AND ");
            let sql = format!(
                "SELECT COUNT(*) FROM {alias}.\"{table}\" AS src WHERE NOT EXISTS (SELECT 1 FROM main.\"{table}\" AS dst WHERE {predicate})"
            );
            pending_rows += connection.query_row(&sql, [], |row| row.get::<_, i64>(0))? as usize;
        }
    }

    if pending_rows > 0 {
        // Preserve the complete current SQLite set (including WAL state) before
        // applying the account archives to the shared DB.
        ensure_dir(backup_dir)?;
        for suffix in ["", "-wal", "-shm"] {
            let mut name = db_path.as_os_str().to_os_string();
            name.push(suffix);
            let path = PathBuf::from(name);
            if path.is_file() {
                reject_symlink(&path)?;
                std::fs::copy(&path, backup_dir.join(path.file_name().expect("database file name")))?;
            }
        }

        let transaction = connection.transaction()?;
        for (index, _) in sources.iter().enumerate() {
            let alias = format!("history_{index}");
            for table in qoder_history_tables(&transaction, &alias)? {
                if table.contains("fts") { continue; }
                let source_info = qoder_table_columns(&transaction, &alias, &table)?;
                let target_info = qoder_table_columns(&transaction, "main", &table)?;
                if source_info.iter().map(|c| &c.0).ne(target_info.iter().map(|c| &c.0)) {
                    continue;
                }
                let before = transaction.changes();
                transaction.execute(
                    &format!("INSERT OR IGNORE INTO main.\"{table}\" SELECT * FROM {alias}.\"{table}\""),
                    [],
                )?;
                let inserted = (transaction.changes() - before) as usize;
                recovered_rows += inserted;
                if table == "chat_sessions" { recovered_sessions += inserted; }
                if table == "workspaces" { recovered_workspaces += inserted; }
            }
        }
        transaction.commit()?;
        live_sessions = connection.query_row("SELECT COUNT(*) FROM chat_sessions", [], |row| row.get(0))?;
    }
    for index in (0..sources.len()).rev() {
        connection.execute_batch(&format!("DETACH DATABASE history_{index};"))?;
    }

    Ok(ChatSyncReport {
        action: "shared".into(),
        detail: if recovered_rows > 0 {
            format!("已恢复 {recovered_workspaces} 个工作区、{recovered_sessions} 条会话；Qoder 切号继续共用本机历史（当前共 {live_sessions} 条）")
        } else if schema_mismatch {
            format!("Qoder 会话历史保留在本机共享数据库中（当前 {live_sessions} 条）；旧归档版本不同，未自动导入")
        } else {
            format!("Qoder 会话记录在本机共享数据库和项目目录中；切换账号时不搬动历史（当前索引 {live_sessions} 条）")
        },
        ..Default::default()
    })
}

fn qoder_archive_root() -> PathBuf {
    data_dir().join("chat_history").join("qoder")
}

/// 一个聊天库文件的「成组」路径：主文件 + -wal + -shm。
#[cfg(test)]
fn sqlite_group(root: &Path, name: &str) -> Vec<PathBuf> {
    [
        name.to_string(),
        format!("{name}-wal"),
        format!("{name}-shm"),
    ]
    .iter()
    .map(|n| root.join(n))
    .collect()
}

/// Qoder 换号：把当前聊天库归档给 `from`，再回填 `to` 的归档（没有就清空）。
///
/// 布局：`chat_history\qoder\<账号id>\payload\`（与 userData 根同构）。
/// 所有步骤先备份、staging 后 rename，任何一步失败都保留原状并如实报错。
#[cfg(test)]
fn swap_qoder_chat(
    root: &Path,
    arc_root: &Path,
    from: &str,
    to: &str,
    op: &str,
) -> Result<ChatSyncReport> {
    validate_path_segment(from)?;
    validate_path_segment(to)?;
    if !root.is_dir() {
        return Ok(skipped("Qoder 数据目录不存在"));
    }
    for f in QODER_CHAT_FILES {
        reject_symlink(&root.join(f))?;
    }

    // 现场上有哪些库文件（主文件存在才算一组）
    let live: Vec<Vec<PathBuf>> = QODER_CHAT_FILES
        .iter()
        .map(|f| sqlite_group(root, f))
        .filter(|group| group[0].is_file())
        .collect();
    let live_bytes: u64 = live
        .iter()
        .flatten()
        .filter_map(|p| std::fs::metadata(p).ok())
        .map(|m| m.len())
        .sum();

    let backup_dir = arc_root.join("_backups").join(op);
    let trash = arc_root.join(format!(".trash-{op}"));

    // 1) 备份现场（保命：后面任何一步出错，用户可以从这里恢复）
    if !live.is_empty() {
        ensure_dir(&backup_dir)?;
        for group in &live {
            for src in group.iter().filter(|p| p.is_file()) {
                std::fs::copy(src, backup_dir.join(src.file_name().unwrap()))?;
            }
        }
    }

    // 2) 归档当前聊天库给来源账号
    //    先完整写到 staging，再把旧归档改名让位、staging 顶上、最后删旧的 ——
    //    任何时刻进程被强杀，旧归档或新归档总有一份完整存在（不会「先删后改名」留空窗）。
    let mut files = 0usize;
    let mut bytes = 0u64;
    if !live.is_empty() {
        let staging = arc_root.join(from).join(format!(".staging-{op}"));
        remove_dir_all_quiet(&staging);
        ensure_dir(&staging)?;
        for group in &live {
            for src in group.iter().filter(|p| p.is_file()) {
                std::fs::copy(src, staging.join(src.file_name().unwrap()))?;
            }
        }
        let payload = arc_root.join(from).join("payload");
        let old = arc_root.join(from).join(format!(".old-{op}"));
        remove_dir_all_quiet(&old);
        if payload.exists() {
            std::fs::rename(&payload, &old)?;
        }
        std::fs::rename(&staging, &payload)?;
        remove_dir_all_quiet(&old);
        files += live.len();
        bytes += live_bytes;
    }

    // 3) 回填目标账号的归档；没有就清空现场（新账号从空白开始）
    let target_payload = arc_root.join(to).join("payload");
    let has_target = QODER_CHAT_FILES
        .iter()
        .any(|f| target_payload.join(f).is_file());
    if !has_target && live.is_empty() {
        return Ok(skipped(
            "客户端没有本地聊天记录，目标账号也没有归档，无需同步",
        ));
    }

    ensure_dir(arc_root)?;
    ensure_dir(&trash)?;
    let mut action = "cleared";
    if has_target {
        // 现场文件移进 trash（同盘 rename，快且原子），回填失败再移回来
        move_live_to_trash(root, &live, &trash);
        let fill = fill_from_payload(root, &target_payload, &mut files, &mut bytes);
        if let Err(e) = fill {
            restore_from_trash(root, &trash);
            remove_dir_all_quiet(&trash);
            return Err(e);
        }
        action = "swapped";
    } else if !live.is_empty() {
        move_live_to_trash(root, &live, &trash);
    }

    remove_dir_all_quiet(&trash);

    Ok(match action {
        "swapped" => ChatSyncReport {
            action: action.into(),
            detail: format!("已把 {from} 的聊天记录归档，并回填 {to} 的历史会话（原库已备份）"),
            files,
            bytes,
            ..Default::default()
        },
        _ => ChatSyncReport {
            action: "cleared".into(),
            detail: format!(
                "已归档 {from} 的聊天记录；{to} 没有历史归档，客户端将以空白会话启动（原库已备份）"
            ),
            files,
            bytes,
            ..Default::default()
        },
    })
}

// ---------------------------------------------------------------------------
// 备份管理（设置页「历史备份」tab）
// ---------------------------------------------------------------------------

/// 一条换号备份的清单项。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatBackupEntry {
    /// workbuddy / qoder
    pub provider: String,
    /// 操作 id（`<毫秒时间戳>-<进程号>`）
    pub op_id: String,
    /// 备份时间（毫秒时间戳；解析失败为 0）
    pub created_at_ms: i64,
    /// 文件数
    pub files: usize,
    /// 占用字节数
    pub bytes: u64,
    /// 顶层内容（给用户看备份了什么：`main.sqlite` / `history` 等）
    pub items: Vec<String>,
}

/// 备份根目录：`<数据目录>\chat_history`。
///
/// 布局：
/// ```text
/// chat_history\
///   ├── qoder\
///   │   ├── <账号id>\payload\      账号聊天库归档（同步功能使用，不在本列表里）
///   │   └── _backups\<操作id>\     每次换号前的现场备份（可删）
///   └── workbuddy\
///       └── _backups\<操作id>\     被替换的会话/索引备份（可删）
/// ```
pub fn chat_history_root() -> PathBuf {
    data_dir().join("chat_history")
}

/// 列出所有平台的换号备份（按时间倒序）。
///
/// 只列 `_backups\<操作id>\`，**不列**账号归档（`<账号id>\payload`）——
/// 后者是同步功能本身的数据源，删了对应账号的历史就回不来了。
pub fn list_backups() -> Vec<ChatBackupEntry> {
    list_backups_in(&chat_history_root())
}

fn list_backups_in(root: &Path) -> Vec<ChatBackupEntry> {
    let mut out = Vec::new();
    for provider in ["workbuddy", "qoder", "trae"] {
        let dir = root.join(provider).join("_backups");
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            // 跳过 staging/trash 这类临时目录
            if name.starts_with('.') {
                continue;
            }
            let (files, bytes) = dir_stats(&path);
            let mut items: Vec<String> = std::fs::read_dir(&path)
                .map(|it| {
                    it.flatten()
                        .map(|e| e.file_name().to_string_lossy().to_string())
                        .collect()
                })
                .unwrap_or_default();
            items.sort();
            out.push(ChatBackupEntry {
                provider: provider.to_string(),
                created_at_ms: op_timestamp_ms(&name),
                op_id: name,
                files,
                bytes,
                items,
            });
        }
    }
    out.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms));
    out
}

/// 操作 id 里的毫秒时间戳（`<ms>-<pid>`）。解析不出来返回 0（排序靠后）。
fn op_timestamp_ms(op_id: &str) -> i64 {
    op_id
        .split('-')
        .next()
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(0)
}

/// 递归统计目录的（文件数, 字节数）。
fn dir_stats(dir: &Path) -> (usize, u64) {
    let mut files = 0usize;
    let mut bytes = 0u64;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (0, 0);
    };
    for entry in entries.flatten() {
        let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if is_real_symlink(&entry.path()) {
            continue;
        }
        if meta.is_dir() {
            let (f, b) = dir_stats(&entry.path());
            files += f;
            bytes += b;
        } else if meta.is_file() {
            files += 1;
            bytes += meta.len();
        }
    }
    (files, bytes)
}

/// 删除一条备份（只允许删 `_backups` 下的目录）。
pub fn delete_backup(provider: &str, op_id: &str) -> Result<()> {
    delete_backup_in(&chat_history_root(), provider, op_id)
}

fn delete_backup_in(root: &Path, provider: &str, op_id: &str) -> Result<()> {
    if !matches!(provider, "workbuddy" | "qoder" | "trae") {
        return Err(anyhow!("未知平台：{provider}"));
    }
    // 外部输入拼路径前必须校验：只允许单级普通路径段（拒绝 .. / 分隔符）
    validate_path_segment(op_id)?;
    if op_id.starts_with('.') {
        return Err(anyhow!("非法的备份目录名"));
    }
    let target = root.join(provider).join("_backups").join(op_id);
    reject_symlink(&target)?;
    if !target.is_dir() {
        return Err(anyhow!("备份不存在：{provider}/{op_id}"));
    }
    std::fs::remove_dir_all(&target)?;
    Ok(())
}

/// 删除早于 `days` 天的备份，返回删除条数。时间解析不出来的条目**不删**
///（宁可留着让用户手动处理，也不猜）。
pub fn delete_backups_older_than(days: u32) -> Result<usize> {
    delete_backups_older_than_in(
        &chat_history_root(),
        days,
        chrono::Utc::now().timestamp_millis(),
    )
}

fn delete_backups_older_than_in(root: &Path, days: u32, now_ms: i64) -> Result<usize> {
    let keep_days = days.max(1) as i64;
    let cutoff = now_ms - keep_days * 24 * 3600 * 1000;
    let mut removed = 0usize;
    for entry in list_backups_in(root) {
        if entry.created_at_ms > 0 && entry.created_at_ms < cutoff {
            if delete_backup_in(root, &entry.provider, &entry.op_id).is_ok() {
                removed += 1;
            }
        }
    }
    Ok(removed)
}

// ---------------------------------------------------------------------------
// WorkBuddy：按 uid 合并会话数据库与旧版会话列表
// ---------------------------------------------------------------------------

/// 会话正文根目录必须跟随当前客户端的登录态目录。
///
/// 旧版扩展数据树（`CodeBuddyExtension\Data`）里的会话按 uid 分目录；5.13 起
/// 登录态搬到了 `~/.workbuddy/auth`，不能再拿登录态文件往上回溯两级找扩展
/// 数据树（会一路退到用户主目录），所以直接锚定**共享** auth 路径。
///
/// 兜底扫描走 `platform::appdata::local()`：Windows 是 `%LOCALAPPDATA%`、
/// macOS 是 `~/Library/Application Support`，与客户端自己的取法一致。
fn workbuddy_extension_data_dir(from: &str, to: &str) -> Option<PathBuf> {
    if let Some(auth_file) = super::wb_session::shared_auth_file().filter(|path| path.is_file()) {
        // ...\<Extension>\Data\Public\auth\workbuddy-desktop.info
        if let Some(root) = auth_file
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .filter(|path| path.is_dir())
        {
            return Some(root.to_path_buf());
        }
    }

    let base = super::platform::appdata::local()?;
    for name in ["WorkBuddyExtension", "CodeBuddyExtension"] {
        let dir = PathBuf::from(&base).join(name).join("Data");
        if dir.is_dir() && dir.join(from).is_dir() {
            return Some(dir);
        }
    }
    // 兼容没有可用 auth_file 的旧客户端：若源账号目录不存在，也返回现存
    // 数据目录，让上层给出明确的跳过原因，而不是误选另一棵目录。
    for name in ["WorkBuddyExtension", "CodeBuddyExtension"] {
        let dir = PathBuf::from(&base).join(name).join("Data");
        if dir.is_dir() && dir.join(to).exists() {
            return Some(dir);
        }
    }
    None
}

fn backup_root(provider: &str, op: &str) -> PathBuf {
    data_dir()
        .join("chat_history")
        .join(provider)
        .join("_backups")
        .join(op)
}

/// WorkBuddy Desktop stores its local sidebar per account UID, while transcript
/// JSONL files live in the shared `projects` tree. Seeding the target snapshot
/// is what makes those existing conversations visible after account switching.
fn workbuddy_config_dir() -> Option<PathBuf> {
    for key in ["WORKBUDDY_CONFIG_DIR", "CODEBUDDY_CONFIG_DIR"] {
        if let Some(value) = std::env::var_os(key).filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(value));
        }
    }
    dirs::home_dir().map(|home| home.join(".workbuddy"))
}

/// Cockpit's WorkBuddy 5.x path: the conversation list is filtered from the
/// shared `workbuddy.db` by `sessions.user_id`, so copy/seed files alone do not
/// make the conversations visible to the selected account.
pub(crate) fn remap_workbuddy_database_user_id(
    db_path: &Path,
    target_uid: &str,
    backup_dir: &Path,
) -> Result<ChatSyncReport> {
    validate_path_segment(target_uid)?;
    if !db_path.is_file() {
        return Ok(ChatSyncReport::default());
    }
    reject_symlink(db_path)?;

    let connection = Connection::open(db_path)?;
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    let has_sessions: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='sessions')",
        [], |row| row.get(0),
    )?;
    if !has_sessions {
        return Ok(ChatSyncReport::default());
    }
    let mut statement = connection.prepare("PRAGMA table_info(sessions)")?;
    let columns = statement.query_map([], |row| row.get::<_, String>(1))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(statement);
    if !columns.iter().any(|column| column == "user_id") {
        return Ok(ChatSyncReport::default());
    }
    let has_deleted_at = columns.iter().any(|column| column == "deleted_at");
    // 活跃（未删除）判定：deleted_at = -1 是老版本数据的"未删除"哨兵，
    // NULL 也是未删除；正数时间戳才是已删除。只按 IS NULL 过滤会把
    // -1 的活跃会话/分组永远留在旧账号名下（2026-12-03 真机数据实证）。
    let active_filter = if has_deleted_at {
        " AND (deleted_at IS NULL OR deleted_at = -1)".to_string()
    } else {
        String::new()
    };
    // 只搬**本地**会话：`transport = 'cloud'` 的正文在服务端、属于原账号，
    // 改 user_id 只会让目标账号看到一条打不开的幽灵记录（上游同样只迁 local）。
    // 老表没有 transport 列时按 local 处理。
    let transport_filter = if columns.iter().any(|column| column == "transport") {
        " AND (transport IS NULL OR transport = 'local')"
    } else {
        ""
    };
    let count_sql = format!(
        "SELECT COUNT(*) FROM sessions WHERE user_id != ?1{active_filter}{transport_filter}"
    );
    let moved: usize = connection.query_row(&count_sql, [target_uid], |row| row.get(0))?;
    // 分组（spaces）同样带 user_id：只迁会话不迁分组，会话会挂在不属于当前账号的
    // 分组上 —— WorkBuddy 按 user_id 过滤分组，结果就是「当前账号没有任何分组」、
    // 在分组里新建会话失败（2026-12-03 真机复现）。
    let has_spaces: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='spaces')",
        [], |row| row.get(0),
    )?;
    // 写库阶段要复用同一条过滤条件，先在外面算好
    let mut space_filter = String::new();
    let spaces_moved: usize = if has_spaces {
        let space_cols: Vec<String> = connection
            .prepare("PRAGMA table_info(spaces)")?
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        if !space_cols.iter().any(|column| column == "user_id") {
            0
        } else {
            if space_cols.iter().any(|column| column == "deleted_at") {
                space_filter.push_str(" AND (deleted_at IS NULL OR deleted_at = -1)");
            }
            let sql = format!("SELECT COUNT(*) FROM spaces WHERE user_id != ?1{space_filter}");
            connection.query_row(&sql, [target_uid], |row| row.get(0))?
        }
    } else {
        0
    };
    drop(connection);
    if moved == 0 {
        return Ok(ChatSyncReport::default());
    }

    // Back up the complete SQLite file set before changing ownership. WorkBuddy
    // is already closed by the account-switch flow, so the trio is consistent.
    ensure_dir(backup_dir)?;
    for suffix in ["", "-wal", "-shm"] {
        let mut source_name = db_path.as_os_str().to_os_string();
        source_name.push(suffix);
        let source = PathBuf::from(source_name);
        if !source.is_file() { continue; }
        reject_symlink(&source)?;
        let name = source.file_name().ok_or_else(|| anyhow!("WorkBuddy 数据库路径无文件名"))?;
        std::fs::copy(&source, backup_dir.join(name))?;
    }

    let mut connection = Connection::open(db_path)?;
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    let update_sql = format!(
        "UPDATE sessions SET user_id = ?1 WHERE user_id != ?1{active_filter}{transport_filter}"
    );
    let transaction = connection.transaction()?;
    let updated = transaction.execute(&update_sql, [target_uid])?;
    let mut spaces_updated = 0usize;
    if spaces_moved > 0 {
        let space_sql = format!("UPDATE spaces SET user_id = ?1 WHERE user_id != ?1{space_filter}");
        spaces_updated = transaction.execute(&space_sql, [target_uid])?;
    }
    transaction.commit()?;

    Ok(ChatSyncReport {
        action: "merged".into(),
        detail: if spaces_updated > 0 {
            format!("WorkBuddy 数据库已将 {updated} 条未删除会话索引与 {spaces_updated} 个分组归入目标账号")
        } else {
            format!("WorkBuddy 数据库已将 {updated} 条未删除会话索引归入目标账号")
        },
        files: 1,
        bytes: std::fs::metadata(db_path).map(|meta| meta.len()).unwrap_or_default(),
        added: updated,
        ..Default::default()
    })
}

fn combine_workbuddy_reports(target: &mut ChatSyncReport, source: ChatSyncReport) {
    if source.action != "merged" || (source.added == 0 && source.replaced == 0) {
        return;
    }
    target.action = "merged".into();
    if !target.detail.is_empty() { target.detail.push_str("；"); }
    target.detail.push_str(&source.detail);
    target.added += source.added;
    target.replaced += source.replaced;
    target.files += source.files;
    target.bytes += source.bytes;
}

fn sync_workbuddy_sidebar_snapshot(
    root: &Path,
    from: &str,
    to: &str,
    backup_root: &Path,
) -> Result<ChatSyncReport> {
    validate_path_segment(from)?;
    validate_path_segment(to)?;
    reject_symlink(root)?;
    let source_dir = root.join(from);
    let target_dir = root.join(to);
    reject_symlink(&source_dir)?;
    reject_symlink(&target_dir)?;
    let source_path = source_dir.join("sidebar-list-snapshot.json");
    let target_path = target_dir.join("sidebar-list-snapshot.json");
    reject_symlink(&source_path)?;
    reject_symlink(&target_path)?;

    let source: serde_json::Value = serde_json::from_slice(&std::fs::read(&source_path)?)?;
    let source_items = source.get("items").and_then(|v| v.as_array())
        .ok_or_else(|| anyhow!("WorkBuddy 来源会话快照格式无效"))?;
    if source_items.is_empty() {
        return Ok(skipped("WorkBuddy 来源账号的本地会话列表为空"));
    }

    let projects = root.join("projects");
    reject_symlink(&projects)?;
    let mut incoming = Vec::new();
    for item in source_items {
        if item.get("transport").and_then(|v| v.as_str()) != Some("local") {
            continue;
        }
        let Some(id) = item.get("id").and_then(|v| v.as_str()) else { continue };
        if validate_path_segment(id).is_err() || id.ends_with(".jsonl") { continue; }
        let Some(workspace) = item.get("space").and_then(|v| v.get("name")).and_then(|v| v.as_str()) else { continue };
        let workspace_dir = projects.join(compress_workbuddy_workspace(workspace));
        reject_symlink(&workspace_dir)?;
        let transcript = workspace_dir.join(format!("{id}.jsonl"));
        reject_symlink(&transcript)?;
        if transcript.is_file() {
            incoming.push(item.clone());
        }
    }
    if incoming.is_empty() {
        return Ok(skipped("来源快照中没有找到对应的本地聊天正文文件"));
    }

    let mut target_items = if target_path.is_file() {
        let target: serde_json::Value = serde_json::from_slice(&std::fs::read(&target_path)?)?;
        target.get("items").and_then(|v| v.as_array()).cloned()
            .ok_or_else(|| anyhow!("WorkBuddy 目标会话快照格式无效，已保留原文件"))?
    } else { Vec::new() };

    let mut added = 0;
    let mut replaced = 0;
    for item in incoming {
        let id = item.get("id").and_then(|v| v.as_str()).unwrap_or_default();
        if let Some(existing) = target_items.iter_mut().find(|v| v.get("id").and_then(|x| x.as_str()) == Some(id)) {
            if workbuddy_snapshot_is_newer(&item, existing) {
                *existing = item;
                replaced += 1;
            }
        } else {
            target_items.push(item);
            added += 1;
        }
    }
    if added == 0 && replaced == 0 {
        return Ok(ChatSyncReport {
            action: "merged".into(), detail: "目标账号已包含来源账号的本地会话，无需更新".into(),
            ..Default::default()
        });
    }

    ensure_dir(backup_root)?;
    if target_path.is_file() {
        let backup = backup_root.join(to).join("sidebar-list-snapshot.json");
        ensure_dir(backup.parent().expect("backup has parent"))?;
        std::fs::copy(&target_path, &backup)?;
    }
    let saved_at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default().as_millis() as u64;
    let output = serde_json::json!({"version": 3, "savedAt": saved_at, "items": target_items});
    super::paths::atomic_write(&target_path, &serde_json::to_vec_pretty(&output)?)?;

    Ok(ChatSyncReport {
        action: "merged".into(),
        detail: format!("已将来源账号的本地会话加入目标账号：新增 {added} 条、更新 {replaced} 条（目标原有记录已保留）"),
        added,
        replaced,
        files: 1,
        bytes: std::fs::metadata(&target_path).map(|m| m.len()).unwrap_or_default(),
    })
}

fn workbuddy_snapshot_is_newer(source: &serde_json::Value, target: &serde_json::Value) -> bool {
    let stamp = |v: &serde_json::Value| {
        v.get("updatedAt").and_then(|x| x.as_i64()).unwrap_or(0)
            .max(v.get("lastActivityAt").and_then(|x| x.as_i64()).unwrap_or(0))
    };
    stamp(source) > stamp(target)
}

fn qoder_history_tables(connection: &Connection, schema: &str) -> Result<Vec<String>> {
    if schema.is_empty() || !schema.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(anyhow!("Qoder 会话数据库别名不合法"));
    }
    let mut statement = connection.prepare(&format!(
        "SELECT name FROM {schema}.sqlite_master WHERE type='table' AND (name LIKE 'chat_%' OR name = 'workspaces') ORDER BY name"
    ))?;
    let names = statement.query_map([], |row| row.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if names.iter().any(|name| {
        name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    }) {
        return Err(anyhow!("Qoder 会话数据库包含不安全的表名"));
    }
    Ok(names)
}

/// Return ordered column names and primary-key positions. Table and schema names
/// originate from SQLite metadata or our generated aliases, and are validated
/// before being interpolated into PRAGMA statements.
fn qoder_table_columns(connection: &Connection, schema: &str, table: &str) -> Result<Vec<(String, i64)>> {
    let valid_identifier = |value: &str| {
        !value.is_empty() && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    if !valid_identifier(schema) || !valid_identifier(table) {
        return Err(anyhow!("Qoder 会话数据库包含不安全的表名"));
    }
    let mut statement = connection.prepare(&format!("PRAGMA {schema}.table_info(\"{table}\")"))?;
    let columns = statement.query_map([], |row| {
        Ok((row.get::<_, String>(1)?, row.get::<_, i64>(5)?))
    })?.collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(columns)
}

/// Mirrors WorkBuddy's workspace folder naming used by its local history source.
fn compress_workbuddy_workspace(workspace: &str) -> String {
    let normalized = workspace.replace(['/', '\\', ':'], "-");
    let normalized = normalized.trim_matches('-').split('-').filter(|s| !s.is_empty()).collect::<Vec<_>>().join("-");
    if normalized.len() <= 255 { return normalized; }
    let mut prefix = String::new();
    for ch in normalized.chars() {
        if prefix.len() + ch.len_utf8() > 180 { break; }
        prefix.push(ch);
    }
    let hash = normalized.as_bytes().iter().fold(5381u32, |h, b| h.wrapping_mul(33) ^ u32::from(*b));
    let mut n = hash;
    let mut suffix = String::new();
    loop {
        let digit = (n % 36) as u8;
        suffix.push(if digit < 10 { (b'0' + digit) as char } else { (b'a' + digit - 10) as char });
        n /= 36;
        if n == 0 { break; }
    }
    format!("{prefix}-{}", suffix.chars().rev().collect::<String>())
}

/// 把来源账号 uid 的本地会话合并进目标账号 uid 名下（上游同款算法）。
///
/// 目录结构（本机实测）：`Data\<uid>\<产品>\<uid>\history\<工作区hash>\
/// index.json + <会话id>\`，另有 `check-point\<工作区>\<会话id>\` 辅助目录。
/// 合并规则：会话 id 相同比 `lastMessageAt` **新者胜**（替换），目标缺失的
/// 直接复制（added）；目标已有且不旧于来源的保留不动。
fn merge_uid_history(
    root: &Path,
    from: &str,
    to: &str,
    backup_root: &Path,
) -> Result<ChatSyncReport> {
    validate_path_segment(from)?;
    validate_path_segment(to)?;
    let source_outer = root.join(from);
    if !source_outer.is_dir() {
        return Ok(skipped("来源账号没有本地会话目录"));
    }
    reject_symlink(&source_outer)?;
    reject_symlink(&root.join(to))?;

    let mut report = ChatSyncReport {
        action: "merged".into(),
        ..Default::default()
    };
    let mut merged_any = false;

    // 来源账号下的每个「产品」目录（CodeBuddyIDE 等）
    for ide in std::fs::read_dir(&source_outer)? {
        let ide = ide?;
        let ide_meta = std::fs::symlink_metadata(ide.path())?;
        if !ide_meta.is_dir() || is_real_symlink(&ide.path()) {
            continue;
        }
        let ide_name = ide.file_name();
        let source_account = source_outer.join(&ide_name).join(from);
        let source_history = source_account.join("history");
        if !source_history.is_dir() {
            continue;
        }
        let target_account = root.join(to).join(&ide_name).join(to);
        let target_history = target_account.join("history");
        reject_symlink(&target_account)?;

        for ws in std::fs::read_dir(&source_history)? {
            let ws = ws?;
            let ws_meta = std::fs::symlink_metadata(ws.path())?;
            if !ws_meta.is_dir() || is_real_symlink(&ws.path()) {
                continue;
            }
            let ws_name = ws.file_name();
            merge_workspace(
                &ws.path(),
                &target_history.join(&ws_name),
                &source_account,
                &target_account,
                &ws_name.to_string_lossy(),
                backup_root,
                &mut report,
            )?;
            merged_any = true;
        }
    }

    if !merged_any {
        return Ok(skipped("来源账号没有可合并的本地会话"));
    }
    report.detail = format!(
        "已把 {} 的本地会话合并进 {}：新增 {} 条、更新 {} 条（被替换的会话已备份）",
        from, to, report.added, report.replaced
    );
    Ok(report)
}

/// 合并一个工作区的会话（index.json 按会话 id 去重合并 + 会话目录/检查点复制）。
fn merge_workspace(
    source_ws: &Path,
    target_ws: &Path,
    source_account: &Path,
    target_account: &Path,
    ws_name: &str,
    backup_root: &Path,
    report: &mut ChatSyncReport,
) -> Result<()> {
    let source_index_path = source_ws.join("index.json");
    let target_index_path = target_ws.join("index.json");

    // 来源没有 index.json 就没有可合并的元数据，保守跳过（不动未知目录）
    if !source_index_path.is_file() {
        return Ok(());
    }
    let source_index = read_json(&source_index_path)?;
    let target_index = if target_index_path.is_file() {
        read_json(&target_index_path)?
    } else {
        serde_json::Value::Null
    };

    let source_convs = conversations(&source_index);
    if source_convs.is_empty() {
        return Ok(());
    }

    let mut target_convs = conversations(&target_index);
    let had_target = target_index_path.is_file();
    ensure_dir(target_ws)?;

    for conv in &source_convs {
        let Some(id) = conv["id"].as_str() else {
            continue;
        };
        validate_path_segment(id)?;
        let existing = target_convs
            .iter()
            .position(|c| c["id"].as_str() == Some(id));
        match existing {
            None => {
                // 新会话：复制会话目录 + 检查点。
                // 正常情况下目标目录不存在；万一存在（索引缺行等异常），
                // 也走「先备份再覆盖」，绝不无备份删除用户数据。
                let src_dir = source_ws.join(id);
                if src_dir.is_dir() {
                    let rel = format!("history/{ws_name}/{id}");
                    backup_then_copy_dir(&src_dir, &target_ws.join(id), backup_root, Some(&rel))?;
                }
                copy_checkpoint(source_account, target_account, ws_name, id, backup_root)?;
                target_convs.push(conv.clone());
                report.added += 1;
                report.files += 1;
            }
            Some(pos) => {
                // 同 id：来源更新才替换；lastMessageAt 相同也比较正文，避免
                // WorkBuddy 两边时间戳相同但消息文件不同，导致同步被误判为无变化。
                let src_dir = source_ws.join(id);
                let dst_dir = target_ws.join(id);
                let source_has_body = src_dir.is_dir();
                let target_has_body = dst_dir.is_dir();
                let same_timestamp_changed = source_has_body
                    && target_has_body
                    && timestamp_of(conv) > 0
                    && timestamp_of(conv) == timestamp_of(&target_convs[pos])
                    && !directories_equal(&src_dir, &dst_dir)?;
                let target_body_missing = source_has_body && !target_has_body;

                if source_has_body
                    && (conversation_is_newer(conv, &target_convs[pos])
                        || same_timestamp_changed
                        || target_body_missing)
                {
                    let rel = format!("history/{ws_name}/{id}");
                    backup_then_copy_dir(&src_dir, &dst_dir, backup_root, Some(&rel))?;
                    copy_checkpoint(source_account, target_account, ws_name, id, backup_root)?;
                    target_convs[pos] = conv.clone();
                    report.replaced += 1;
                    report.files += 1;
                }
            }
        }
    }

    // 合并后的 index.json：保留目标原有的 current（用户正在看的会话不跳）
    let current = target_index["current"]
        .as_str()
        .map(|s| serde_json::json!(s))
        .unwrap_or_else(|| source_index["current"].clone());
    let merged = serde_json::json!({
        "conversations": target_convs,
        "current": if had_target { current } else { source_index["current"].clone() },
    });
    write_json_backup_then(
        &target_index_path,
        &merged,
        backup_root,
        &format!("history/{ws_name}/index.json"),
    )?;
    Ok(())
}

/// 复制 check-point 辅助目录（存在才复制，缺失的补上）。
fn copy_checkpoint(
    source_account: &Path,
    target_account: &Path,
    ws_name: &str,
    conv_id: &str,
    backup_root: &Path,
) -> Result<()> {
    let src = source_account
        .join("check-point")
        .join(ws_name)
        .join(conv_id);
    let dst = target_account
        .join("check-point")
        .join(ws_name)
        .join(conv_id);
    if src.is_dir() && !dst.exists() {
        backup_then_copy_dir(&src, &dst, backup_root, None)?;
    }
    Ok(())
}

/// 目录复制，带可选备份：`rel` 给出被覆盖项的相对路径，覆盖前先移进备份目录。
fn backup_then_copy_dir(
    src: &Path,
    dst: &Path,
    backup_root: &Path,
    rel: Option<&str>,
) -> Result<()> {
    if dst.exists() {
        if let Some(rel) = rel {
            let bak = backup_root.join(rel);
            ensure_dir(bak.parent().unwrap_or(backup_root))?;
            remove_dir_all_quiet(&bak);
            std::fs::rename(dst, &bak).or_else(|_| copy_dir_recursive(dst, &bak).map(|_| ()))?;
            remove_dir_all_quiet(dst);
        } else {
            remove_dir_all_quiet(dst);
        }
    }
    copy_dir_recursive(src, dst)?;
    Ok(())
}

fn read_json(path: &Path) -> Result<serde_json::Value> {
    let raw = std::fs::read_to_string(path)?;
    Ok(serde_json::from_str(&raw).unwrap_or(serde_json::Value::Null))
}

/// 原子写 index.json，原文件先备份。
fn write_json_backup_then(
    path: &Path,
    value: &serde_json::Value,
    backup_root: &Path,
    rel: &str,
) -> Result<()> {
    if path.is_file() {
        let bak = backup_root.join(rel);
        ensure_dir(bak.parent().unwrap_or(backup_root))?;
        std::fs::copy(path, &bak)?;
    }
    let text = serde_json::to_string_pretty(value)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn conversations(index: &serde_json::Value) -> Vec<serde_json::Value> {
    index["conversations"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// 比较会话正文目录，忽略符号链接（与复制逻辑保持一致），并按相对路径对齐文件。
/// 逐块比较避免把完整聊天历史同时读入内存。
fn directories_equal(left: &Path, right: &Path) -> Result<bool> {
    let left_files = regular_files(left)?;
    let right_files = regular_files(right)?;
    if left_files.len() != right_files.len() {
        return Ok(false);
    }

    for (left_rel, left_path) in left_files {
        let Some((_, right_path)) = right_files
            .iter()
            .find(|(right_rel, _)| *right_rel == left_rel)
        else {
            return Ok(false);
        };
        if !files_equal(&left_path, right_path)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn regular_files(root: &Path) -> Result<Vec<(PathBuf, PathBuf)>> {
    fn visit(root: &Path, dir: &Path, files: &mut Vec<(PathBuf, PathBuf)>) -> Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let meta = std::fs::symlink_metadata(&path)?;
            if is_real_symlink(&path) {
                continue;
            }
            if meta.is_dir() {
                visit(root, &path, files)?;
            } else if meta.is_file() {
                files.push((path.strip_prefix(root)?.to_path_buf(), path));
            }
        }
        Ok(())
    }

    let mut files = Vec::new();
    visit(root, root, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(files)
}

fn files_equal(left: &Path, right: &Path) -> Result<bool> {
    if std::fs::metadata(left)?.len() != std::fs::metadata(right)?.len() {
        return Ok(false);
    }
    let mut left = std::io::BufReader::new(std::fs::File::open(left)?);
    let mut right = std::io::BufReader::new(std::fs::File::open(right)?);
    let mut left_buf = [0_u8; 8192];
    let mut right_buf = [0_u8; 8192];
    loop {
        let left_read = left.read(&mut left_buf)?;
        let right_read = right.read(&mut right_buf)?;
        if left_read != right_read || left_buf[..left_read] != right_buf[..right_read] {
            return Ok(false);
        }
        if left_read == 0 {
            return Ok(true);
        }
    }
}

/// 来源会话是否比目标的新（lastMessageAt，RFC3339；解析失败当 0）。
fn conversation_is_newer(source: &serde_json::Value, target: &serde_json::Value) -> bool {
    timestamp_of(source) > timestamp_of(target)
}

fn timestamp_of(conv: &serde_json::Value) -> i64 {
    for key in ["lastMessageAt", "updatedAt", "createdAt"] {
        match conv.get(key) {
            // RFC3339 字符串（本机实测格式）
            Some(serde_json::Value::String(s)) => {
                if let Ok(t) = chrono::DateTime::parse_from_rfc3339(s) {
                    return t.timestamp_millis();
                }
                if let Ok(n) = s.parse::<i64>() {
                    return n;
                }
            }
            // 兼容直接存数字（秒/毫秒）的版本
            Some(serde_json::Value::Number(n)) => {
                if let Some(ms) = n.as_i64() {
                    // 10 位按秒，13 位按毫秒
                    return if ms > 0 && ms < 1_000_000_000_000 {
                        ms * 1000
                    } else {
                        ms
                    };
                }
            }
            _ => {}
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workbuddy迁移时分组跟随会话一起归入目标账号() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("workbuddy.db");
        let con = Connection::open(&db).unwrap();
        con.execute_batch(
            r#"
            CREATE TABLE sessions (
                id TEXT PRIMARY KEY, user_id TEXT, title TEXT,
                deleted_at INTEGER, space_id TEXT, updated_at INTEGER
            );
            CREATE TABLE spaces (
                id TEXT PRIMARY KEY, user_id TEXT, name TEXT,
                deleted_at INTEGER, updated_at INTEGER
            );
            -- 与真机一致：-1 = 未删除哨兵，NULL 也是未删除，正数时间戳 = 已删除
            INSERT INTO sessions VALUES ('s1', 'uid-a', '会话A', -1,   'sp1', 100);
            INSERT INTO sessions VALUES ('s2', 'uid-a', '会话B', 1,    'sp1', 100);
            INSERT INTO sessions VALUES ('s3', 'uid-b', '会话C', NULL, NULL,  200);
            INSERT INTO sessions VALUES ('s4', 'uid-b', '会话D', -1,   NULL,  300);
            INSERT INTO spaces   VALUES ('sp1', 'uid-a', 'CheckinBox-Tools', -1, 100);
            INSERT INTO spaces   VALUES ('sp2', 'uid-a', '已删分组', 1, 100);
            INSERT INTO spaces   VALUES ('sp3', 'uid-b', '旧账号分组', NULL, 200);
            "#,
        )
        .unwrap();
        let backup = dir.path().join("backup");
        let report = remap_workbuddy_database_user_id(&db, "uid-t", &backup).unwrap();

        // 2 条未删会话 + 2 个未删分组（uid-a 的 sp1、uid-b 的 sp3）都归入 uid-t
        assert_eq!(report.added, 3, "未删会话（含 -1 哨兵）应全部归入目标账号");
        let con = Connection::open(&db).unwrap();
        let spaces: String = con
            .query_row(
                "SELECT group_concat(id || ':' || user_id, ',') FROM spaces
                 WHERE deleted_at = -1 OR deleted_at IS NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(spaces, "sp1:uid-t,sp3:uid-t", "未删分组应跟随迁移到目标账号");
        let deleted_space: String = con
            .query_row("SELECT user_id FROM spaces WHERE id = 'sp2'", [], |row| row.get(0))
            .unwrap();
        assert_eq!(deleted_space, "uid-a", "已删分组保持原归属（与已删会话口径一致）");
        let sessions: String = con
            .query_row(
                "SELECT group_concat(user_id, ',') FROM sessions
                 WHERE deleted_at = -1 OR deleted_at IS NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(sessions, "uid-t,uid-t,uid-t", "三条活跃会话（s1/s3/s4，含 -1 哨兵与 NULL）都应归入目标账号；已删的 s2 保持原归属");
    }

    use super::*;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let id = operation_id();
            let path = std::env::temp_dir().join(format!(
                "checkinbox-chat-sync-{tag}-{}-{id}",
                std::process::id()
            ));
            remove_dir_all_quiet(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            remove_dir_all_quiet(&self.0);
        }
    }

    fn write_file(path: &Path, content: &[u8]) {
        ensure_dir(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    #[test]
    fn junction放行_普通目录与文件不是链接() {
        let dir = TempDir::new("link");
        let plain = dir.0.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        write_file(&plain.join("a.txt"), b"x");

        // 普通目录 / 文件 / 不存在的路径都不算链接
        assert!(!is_real_symlink(&plain));
        assert!(!is_real_symlink(&plain.join("a.txt")));
        assert!(!is_real_symlink(&dir.0.join("missing")));
        assert!(reject_symlink(&plain).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn windows上junction被放行而真符号链接被拒() {
        use std::process::Command;

        let dir = TempDir::new("junction");
        let real = dir.0.join("real");
        std::fs::create_dir_all(&real).unwrap();
        write_file(&real.join("sessions.db"), b"data");

        // mklink /J 创建目录联接：不需要管理员权限
        let junction = dir.0.join("junction");
        let output = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&real)
            .output();
        let created = matches!(&output, Ok(o) if o.status.success());
        if !created {
            eprintln!("跳过：本机无法创建 junction（{:?}）", output);
            return;
        }
        assert!(
            !is_real_symlink(&junction),
            "junction 不应被当成符号链接（否则用户共享会话目录时切号会直接失败）"
        );
        // junction 按目录处理：能读到里面的文件、复制时也会跟随
        assert!(junction.join("sessions.db").is_file());
        let copied = dir.0.join("copied");
        let (files, _) = copy_dir_recursive(&junction, &copied).unwrap();
        assert_eq!(files, 1, "junction 目录里的文件应当被复制出来");
    }

    #[test]
    fn 账号id路径校验() {
        assert!(validate_path_segment("384c6dd0-uid").is_ok());
        assert!(validate_path_segment("").is_err());
        assert!(validate_path_segment("../x").is_err());
        assert!(validate_path_segment("a/b").is_err());
        assert!(validate_path_segment("a\\b").is_err());
        assert!(validate_path_segment("a..b").is_err());
        assert!(validate_path_segment(" a").is_err());
    }

    #[test]
    fn qoder换库_归档并回填() {
        let tmp = TempDir::new("qoder-swap");
        let root = tmp.0.join("com.qodercn.app.stable");
        let arc = tmp.0.join("chat_history").join("qoder");
        ensure_dir(&root).unwrap();
        write_file(&root.join("main.sqlite"), b"chat-A-v1");

        // 第一次：from=A -> B，B 没有归档 => 清空 + 归档 A
        let report = swap_qoder_chat(&root, &arc, "accA", "accB", "op1").unwrap();
        assert_eq!(report.action, "cleared");
        assert!(!root.join("main.sqlite").exists(), "现场应被清空");
        assert!(arc
            .join("accA")
            .join("payload")
            .join("main.sqlite")
            .is_file());
        // 保底备份：动现场之前的原文件必须留在 _backups\<op>\ 里
        let bak = arc.join("_backups").join("op1").join("main.sqlite");
        assert!(bak.is_file(), "同步前必须先备份原聊天库");
        assert_eq!(std::fs::read(&bak).unwrap(), b"chat-A-v1");

        // A 又聊了点东西，切回 B -> A：A 的归档回填
        write_file(&root.join("main.sqlite"), b"chat-B-v1");
        let report = swap_qoder_chat(&root, &arc, "accB", "accA", "op2").unwrap();
        assert_eq!(report.action, "swapped");
        assert_eq!(
            std::fs::read(root.join("main.sqlite")).unwrap(),
            b"chat-A-v1",
            "应回填 A 的归档"
        );
        assert!(arc
            .join("accB")
            .join("payload")
            .join("main.sqlite")
            .is_file());
    }

    #[test]
    fn qoder换库_wal_sidecar成组搬() {
        let tmp = TempDir::new("qoder-wal");
        let root = tmp.0.join("data");
        let arc = tmp.0.join("arc");
        ensure_dir(&root).unwrap();
        write_file(&root.join("main.sqlite"), b"db");
        write_file(&root.join("main.sqlite-wal"), b"wal");
        write_file(&root.join("main.sqlite-shm"), b"shm");

        swap_qoder_chat(&root, &arc, "u1", "u2", "op").unwrap();
        let payload = arc.join("u1").join("payload");
        assert!(payload.join("main.sqlite").is_file());
        assert!(payload.join("main.sqlite-wal").is_file());
        assert!(payload.join("main.sqlite-shm").is_file());
        assert!(!root.join("main.sqlite").exists());
    }

    #[test]
    fn workbuddy合并_新会话带入_旧会话保留() {
        let tmp = TempDir::new("wb-merge");
        let root = tmp.0.join("CodeBuddyExtension").join("Data");
        let backup = tmp.0.join("backup");
        let src = root.join("uidA").join("CodeBuddyIDE").join("uidA");
        let tgt = root.join("uidB").join("CodeBuddyIDE").join("uidB");

        // 来源账号：一个工作区两条会话
        let src_ws = src.join("history").join("ws1");
        write_file(
            &src_ws.join("index.json"),
            br#"{"conversations":[
                {"id":"conv1","createdAt":"2026-10-01T00:00:00Z","lastMessageAt":"2026-10-02T00:00:00Z"},
                {"id":"conv2","createdAt":"2026-10-03T00:00:00Z","lastMessageAt":"2026-10-04T00:00:00Z"}],
                "current":"conv2"}"#,
        );
        write_file(&src_ws.join("conv1").join("messages.json"), b"src-conv1");
        write_file(&src_ws.join("conv2").join("messages.json"), b"src-conv2");
        write_file(
            &src.join("check-point")
                .join("ws1")
                .join("conv2")
                .join("meta.json"),
            b"cp",
        );

        // 目标账号：已有自己的 conv2（更旧）
        let tgt_ws = tgt.join("history").join("ws1");
        write_file(
            &tgt_ws.join("index.json"),
            br#"{"conversations":[
                {"id":"conv2","createdAt":"2026-10-01T00:00:00Z","lastMessageAt":"2026-10-01T00:00:00Z"}],
                "current":"conv2"}"#,
        );
        write_file(
            &tgt_ws.join("conv2").join("messages.json"),
            b"tgt-conv2-old",
        );

        let report = merge_uid_history(&root, "uidA", "uidB", &backup).unwrap();
        assert_eq!(report.action, "merged");
        assert_eq!(report.added, 1, "conv1 应作为新会话带入");
        assert_eq!(report.replaced, 1, "conv2 来源更新应替换");

        // conv1 带入
        assert_eq!(
            std::fs::read(tgt_ws.join("conv1").join("messages.json")).unwrap(),
            b"src-conv1"
        );
        // conv2 被新版本替换
        assert_eq!(
            std::fs::read(tgt_ws.join("conv2").join("messages.json")).unwrap(),
            b"src-conv2"
        );
        // check-point 跟着过来
        assert!(tgt
            .join("check-point")
            .join("ws1")
            .join("conv2")
            .join("meta.json")
            .is_file());
        // 合并后的 index：两条会话，current 保留目标的
        let merged = read_json(&tgt_ws.join("index.json")).unwrap();
        assert_eq!(merged["conversations"].as_array().unwrap().len(), 2);
        assert_eq!(merged["current"], "conv2");
        // 被替换的目标会话有备份
        assert!(backup
            .join("history")
            .join("ws1")
            .join("conv2")
            .join("messages.json")
            .is_file());
    }

    #[test]
    fn workbuddy合并_目标较新则不动() {
        let tmp = TempDir::new("wb-keep");
        let root = tmp.0.join("Data");
        let src = root
            .join("uidA")
            .join("IDE")
            .join("uidA")
            .join("history")
            .join("ws");
        let tgt = root
            .join("uidB")
            .join("IDE")
            .join("uidB")
            .join("history")
            .join("ws");
        write_file(
            &src.join("index.json"),
            br#"{"conversations":[{"id":"c1","lastMessageAt":"2026-10-01T00:00:00Z"}]}"#,
        );
        write_file(&src.join("c1").join("m.json"), b"src");
        write_file(
            &tgt.join("index.json"),
            br#"{"conversations":[{"id":"c1","lastMessageAt":"2026-10-05T00:00:00Z"}]}"#,
        );
        write_file(&tgt.join("c1").join("m.json"), b"tgt");

        let report = merge_uid_history(&root, "uidA", "uidB", &tmp.0.join("bk")).unwrap();
        assert_eq!(report.replaced, 0, "目标更新时不应替换");
        assert_eq!(
            std::fs::read(tgt.join("c1").join("m.json")).unwrap(),
            b"tgt"
        );
    }

    #[test]
    fn workbuddy_来源无目录时跳过() {
        let tmp = TempDir::new("wb-skip");
        let root = tmp.0.join("Data");
        ensure_dir(&root).unwrap();
        let report = merge_uid_history(&root, "ghost", "uidB", &tmp.0.join("bk")).unwrap();
        assert_eq!(report.action, "skipped");
    }

    #[test]
    fn 时间戳解析_字符串与数字() {
        let a = serde_json::json!({"lastMessageAt": "2026-10-02T00:00:00Z"});
        let b = serde_json::json!({"lastMessageAt": "2026-10-01T00:00:00Z"});
        assert!(conversation_is_newer(&a, &b));
        assert!(!conversation_is_newer(&b, &a));
        let big = serde_json::json!({"lastMessageAt": 9999999999999i64});
        assert!(conversation_is_newer(&big, &a));
    }

    #[test]
    fn 备份列表_按时间倒序并统计大小() {
        let tmp = TempDir::new("backup-list");
        let root = tmp.0.join("chat_history");
        write_file(
            &root.join("qoder/_backups/1700000000000-1/main.sqlite"),
            b"12345",
        );
        write_file(
            &root.join("qoder/_backups/1700000000000-1/main.sqlite-wal"),
            b"67",
        );
        write_file(
            &root.join("workbuddy/_backups/1800000000000-2/history/ws/conv/m.json"),
            b"x",
        );
        // 账号归档不在列表里（它是同步功能的数据源，不是可删备份）
        write_file(&root.join("qoder/accA/payload/main.sqlite"), b"archive");
        // staging/trash 这类临时目录也不出现
        write_file(&root.join("qoder/_backups/.staging-1/x"), b"tmp");

        let list = list_backups_in(&root);
        assert_eq!(list.len(), 2, "只列 _backups 下的正式备份");
        assert_eq!(list[0].op_id, "1800000000000-2", "时间大的在前");
        assert_eq!(list[0].provider, "workbuddy");
        assert_eq!(list[0].files, 1);
        assert_eq!(list[0].bytes, 1);
        assert_eq!(list[0].items, vec!["history".to_string()]);
        assert_eq!(list[1].provider, "qoder");
        assert_eq!(list[1].files, 2);
        assert_eq!(list[1].bytes, 7);
        assert_eq!(list[1].created_at_ms, 1_700_000_000_000);
    }

    #[test]
    fn 删除备份_只允许backups下的单级目录() {
        let tmp = TempDir::new("backup-del");
        let root = tmp.0.join("chat_history");
        write_file(
            &root.join("qoder/_backups/1700000000000-1/main.sqlite"),
            b"x",
        );
        write_file(&root.join("qoder/accA/payload/main.sqlite"), b"keep");

        // 外部输入校验：路径穿越 / 分隔符 / 未知平台 / 临时目录一律拒绝
        assert!(delete_backup_in(&root, "qoder", "../accA").is_err());
        assert!(delete_backup_in(&root, "qoder", "a/b").is_err());
        assert!(delete_backup_in(&root, "minimax", "1700000000000-1").is_err());
        assert!(delete_backup_in(&root, "qoder", ".staging-1").is_err());
        assert!(delete_backup_in(&root, "qoder", "不存在").is_err());

        delete_backup_in(&root, "qoder", "1700000000000-1").unwrap();
        assert!(!root.join("qoder/_backups/1700000000000-1").exists());
        // 账号归档不能被删
        assert!(root.join("qoder/accA/payload/main.sqlite").is_file());
    }

    #[test]
    fn 操作id时间戳解析() {
        assert_eq!(op_timestamp_ms("1700000000000-1234"), 1_700_000_000_000);
        assert_eq!(op_timestamp_ms("bogus"), 0);
        assert_eq!(op_timestamp_ms(""), 0);
    }

    #[test]
    fn 自动按天清理备份_只删超期且时间可解析的条目() {
        let tmp = TempDir::new("backup-prune-days");
        let root = tmp.0.join("chat_history");
        let day_ms: i64 = 24 * 3600 * 1000;
        let now_ms: i64 = 1_800_000_000_000;
        let old_op = format!("{}-1", now_ms - 31 * day_ms);
        let fresh_op = format!("{}-2", now_ms - 10 * day_ms);

        write_file(&root.join(format!("workbuddy/_backups/{old_op}/db.sqlite")), b"old");
        write_file(&root.join(format!("workbuddy/_backups/{fresh_op}/db.sqlite")), b"new");
        write_file(&root.join("qoder/_backups/unknown-name/main.sqlite"), b"keep");
        write_file(&root.join("workbuddy/accA/payload/db.sqlite"), b"archive");

        let removed = delete_backups_older_than_in(&root, 30, now_ms).unwrap();
        assert_eq!(removed, 1);
        assert!(!root.join(format!("workbuddy/_backups/{old_op}")).exists());
        assert!(root.join(format!("workbuddy/_backups/{fresh_op}")).is_dir());
        assert!(root.join("qoder/_backups/unknown-name").is_dir());
        assert!(root.join("workbuddy/accA/payload/db.sqlite").is_file());
    }

    /// mac 上 Trae 的会话库密钥只存在于客户端进程内存，SIP 禁读 → 永久不支持。
    /// 切号流程靠这个判断决定「要不要扫密钥」，判错了就会每次切号往流水里记一条
    /// 假的 failed（2026-12-03 修）。
    #[test]
    fn 会话迁移支持判断按平台() {
        #[cfg(target_os = "macos")]
        {
            assert!(!supports("trae"), "macOS 读不到 Trae 会话库密钥，必须判为不支持");
            assert!(supports("workbuddy"));
            assert!(supports("qoder"), "Qoder 的库本机共享，mac 照样可用");
        }
        #[cfg(not(target_os = "macos"))]
        {
            assert!(supports("trae"));
            assert!(supports("workbuddy"));
        }
        // 没有会话库的平台永远不支持
        assert!(!supports("miaoshou"));
        assert!(!supports("doubao"));
    }
}
