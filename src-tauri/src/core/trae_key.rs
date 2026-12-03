//! Trae CN 会话库（SQLCipher 4）的密钥获取。
//!
//! 移植自 [bean0283/twin-switch](https://github.com/bean0283/twin-switch)
//! `crates/wb-switch-core/src/modules/trae_memory_scan.rs`（MIT），思路源自
//! wechat-decrypt / trae-session-export。
//! Copyright (c) 2026 TwinSwitch (bean0283) — Permission is hereby granted, free of charge, ...
//! 完整许可文本见上游仓库 LICENSE。
//!
//! 密钥是 32 字节随机数、按安装生成，**只存在于打开过库的进程内存里**
//! （bundle / 配置 / keychain / 库文件里都没有）。做法：
//!   1. 找到客户端进程（`Trae CN.exe`，Electron 多进程全部候选）；
//!   2. `VirtualQueryEx` 枚举 committed 可读内存区，`ReadProcessMemory` 读回；
//!   3. 在字节流里找 64 位 hex 候选 —— 真实形态是 `x'<64hex 密钥><32hex 库盐>'`，
//!      先按「后 32 字符 == 库盐」预筛，只对命中窗口做 PBKDF2 + HMAC 校验；
//!   4. 命中后用 DPAPI 存盘，后续优先复用、每次用首页 HMAC 验证。
//!
//! ⚠️ 客户端重启后密钥可能变化：存盘密钥失效且客户端不在运行时无法恢复，
//! 调用方要退化成「本次不迁移会话」，绝不能阻断切号本身。

use anyhow::{anyhow, Context, Result};
use std::path::{Path, PathBuf};

use super::trae_db::{read_page1, verify_page1_hmac};
#[cfg(any(windows, test))]
use super::trae_db::SALT_SZ;

/// 本机会话库路径：Windows `%APPDATA%\Trae CN\...`，macOS `~/Library/Application Support/Trae CN\...`。
pub fn database_path() -> Option<PathBuf> {
    let appdata = crate::core::platform::appdata::roaming()?;
    let p = appdata
        .join("Trae CN")
        .join("ModularData")
        .join("ai-agent")
        .join("database.db");
    p.is_file().then_some(p)
}

fn key_file() -> PathBuf {
    crate::core::paths::data_dir().join("trae_session_key.bin")
}

/// 读取已存盘的密钥（平台加密：Windows DPAPI / macOS Keychain）。
pub fn load_saved_key() -> Option<String> {
    let cipher = std::fs::read(key_file()).ok()?;
    let plain = crate::core::platform::crypto::unprotect(&cipher).ok()?;
    let s = String::from_utf8(plain).ok()?;
    s.trim().len().eq(&64).then(|| s.trim().to_string())
}

/// 存盘密钥（平台加密，只有本机本用户可解）。
pub fn save_key(key_hex: &str) -> Result<()> {
    let cipher = crate::core::platform::crypto::protect(key_hex.trim().as_bytes())?;
    crate::core::paths::atomic_write(&key_file(), &cipher)
        .context("写入 Trae 会话库密钥文件失败")
}

#[cfg(any(windows, test))]
fn is_hex_char(b: u8) -> bool {
    b.is_ascii_hexdigit()
}

#[cfg(any(windows, test))]
fn hex_encode(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// 在内存块里找密钥候选并验证。`brute = true` 时退化为每个 64 位 hex 窗口都校验。
#[cfg(any(windows, test))]
fn scan_region(data: &[u8], salt_hex: &[u8], page1: &[u8], brute: bool) -> Option<String> {
    let n = data.len();
    if n < 64 {
        return None;
    }
    let mut i = 0usize;
    while i + 64 <= n {
        if !data[i..i + 64].iter().all(|b| is_hex_char(*b)) {
            i += 1;
            continue;
        }
        let salt_end = i + 64 + salt_hex.len();
        let salt_adjacent = salt_end <= n && data[i + 64..salt_end].eq_ignore_ascii_case(salt_hex);
        if salt_adjacent || brute {
            let win = &data[i..i + 64];
            if let Ok(text) = std::str::from_utf8(win) {
                if let Ok(key) = super::trae_db::hex_to_bytes(text) {
                    if verify_page1_hmac(&key, page1) {
                        return Some(text.to_ascii_lowercase());
                    }
                }
            }
        }
        i += 1;
    }
    None
}

/// 找 SQLCipher 的 hex 密钥字面量 `x'<64hex>'`（客户端以 `"x'<key>'"` 形式传 PRAGMA key，
/// 本机实测密钥后**不**紧跟库盐，盐预筛命中不了，但这个形态非常稳定）。
#[cfg(any(windows, test))]
fn scan_region_xliteral(data: &[u8], page1: &[u8]) -> Option<String> {
    let n = data.len();
    if n < 67 {
        return None;
    }
    let mut i = 0usize;
    while i + 67 <= n {
        if data[i].eq_ignore_ascii_case(&b'x') && data[i + 1] == b'\'' {
            let win = &data[i + 2..i + 66];
            if data[i + 66] == b'\'' && win.iter().all(|b| is_hex_char(*b)) {
                if let Ok(text) = std::str::from_utf8(win) {
                    if let Ok(key) = super::trae_db::hex_to_bytes(text) {
                        if verify_page1_hmac(&key, page1) {
                            return Some(text.to_ascii_lowercase());
                        }
                    }
                }
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    None
}

/// 从运行中的客户端进程内存里扫出并用首页 HMAC 验证过的密钥（64 位 hex）。
/// 未扫到返回 `Err`（带原因），调用方据此退化。
pub fn scan_running_client(db: &Path) -> Result<String> {
    scan_running_client_with(db, &|_| {})
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Strategy {
    /// `x'<key>'` 字面量：本机版本的真实形态，最快。
    XLiteral,
    /// 密钥后紧跟库盐（旧版形态）。
    SaltAdjacent,
    /// 每个 64 位 hex 窗口都校验（兜底，最慢）。
    Brute,
}

#[cfg(any(windows, test))]
impl Strategy {
    fn label(self) -> &'static str {
        match self {
            Strategy::XLiteral => "x'…' 字面量",
            Strategy::SaltAdjacent => "盐预筛",
            Strategy::Brute => "全量校验",
        }
    }
}

/// 同 [`scan_running_client`]，带阶段日志（用于真机排查扫描耗时）。
/// macOS：SIP 禁止读取其他进程的内存，密钥扫描**永久不支持**。
/// 走到这里的含义：本地没有存过密钥、且客户端没在 Windows 上扫过 ——
/// 本次换号只能"只换号、不动会话"。
#[cfg(not(windows))]
pub fn scan_running_client_with(_db: &Path, log: &dyn Fn(&str)) -> Result<String> {
    log("macOS 不支持从客户端进程扫描会话库密钥（SIP 限制），本次只换号、不动会话");
    Err(anyhow!("macOS 版暂不支持 Trae 会话迁移（SIP 限制）"))
}

#[cfg(windows)]
pub fn scan_running_client_with(db: &Path, log: &dyn Fn(&str)) -> Result<String> {
    let page1 = read_page1(db).map_err(|e| anyhow!("读取 {} 首页失败：{e}", db.display()))?;
    let salt_hex = hex_encode(&page1[..SALT_SZ]).into_bytes();
    let pids = super::launcher::client_process_ids("trae");
    if pids.is_empty() {
        return Err(anyhow!("Trae CN 未在运行，无法从进程内存扫描会话库密钥"));
    }
    let started = std::time::Instant::now();
    // 扫描计划：先私有堆再其余区域（IMAGE / MAPPED 段占进程内存大半，先扫纯属浪费）；
    // 每种区域先找 x'…' 字面量，再盐预筛，最后才全量校验。命中即停。
    let plan = [
        (true, Strategy::XLiteral),
        (true, Strategy::SaltAdjacent),
        (false, Strategy::XLiteral),
        (false, Strategy::SaltAdjacent),
        (true, Strategy::Brute),
        (false, Strategy::Brute),
    ];
    for (private_only, strategy) in plan {
        let mut scanned_mb = 0u64;
        for pid in &pids {
            let Some(h) = win::open(*pid) else { continue };
            for (base, size, is_private) in win::enum_regions(h) {
                if private_only && !is_private {
                    continue;
                }
                if let Some(data) = win::read_mem(h, base, size) {
                    scanned_mb += data.len() as u64 / 1024 / 1024;
                    let hit = match strategy {
                        Strategy::XLiteral => scan_region_xliteral(&data, &page1),
                        Strategy::SaltAdjacent => scan_region(&data, &salt_hex, &page1, false),
                        Strategy::Brute => scan_region(&data, &salt_hex, &page1, true),
                    };
                    if let Some(key) = hit {
                        win::close(h);
                        log(&format!(
                            "命中：pid {pid}（{} 区，{}），累计 {} MB，{} ms",
                            if is_private { "私有堆" } else { "其余" },
                            strategy.label(),
                            scanned_mb,
                            started.elapsed().as_millis()
                        ));
                        return Ok(key);
                    }
                }
            }
            win::close(h);
        }
        log(&format!(
            "阶段完成未命中：{} 区 · {}（{} 个进程，{} MB，{} ms）",
            if private_only { "私有堆" } else { "其余" },
            strategy.label(),
            pids.len(),
            scanned_mb,
            started.elapsed().as_millis()
        ));
    }
    Err(anyhow!(
        "未在 {} 个 Trae CN 进程的内存里找到有效密钥（客户端可能刚启动、会话库尚未打开，或结构已变化）",
        pids.len()
    ))
}

/// 解析当前可用的密钥：存盘密钥能用就用；否则客户端在运行就扫一次并存盘。
/// `for_switch = true` 时若两者都拿不到只返回 `None`，由调用方决定是否跳过迁移。
pub fn resolve_key(db: &Path) -> Result<String> {
    let page1 = read_page1(db).map_err(anyhow::Error::msg)?;
    if let Some(saved) = load_saved_key() {
        if let Ok(key) = super::trae_db::hex_to_bytes(&saved) {
            if verify_page1_hmac(&key, &page1) {
                return Ok(saved);
            }
        }
    }
    let scanned = scan_running_client(db)?;
    save_key(&scanned)?;
    Ok(scanned)
}

/// 切号**关客户端之前**调用：尽量把密钥准备好（存盘可用 或 现在扫一次）。
/// 返回 `None` 表示这次切号无法迁移会话；**不阻断切号**。
pub fn prepare_before_close() -> Option<String> {
    let db = database_path()?;
    resolve_key(&db).ok()
}

// ---------------------------------------------------------------------------
// Windows 进程内存读取（直接声明 Win32 API，与 launcher.rs 的 Toolhelp 用法同风格）
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod win {
    use std::ffi::c_void;

    const MEM_COMMIT: u32 = 0x1000;
    const MEM_PRIVATE: u32 = 0x20000;
    const PROCESS_QUERY_INFORMATION: u32 = 0x0400;
    const PROCESS_VM_READ: u32 = 0x0010;
    const MAX_REGION: usize = 500 * 1024 * 1024;
    const MAX_ADDR: u64 = 0x7FFF_FFFF_FFFF;

    #[repr(C)]
    struct MemoryBasicInformation {
        base_address: *mut c_void,
        allocation_base: *mut c_void,
        allocation_protect: u32,
        partition_id: u16,
        region_size: usize,
        state: u32,
        protect: u32,
        kind: u32,
    }

    extern "system" {
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn VirtualQueryEx(
            process: *mut c_void,
            address: *const c_void,
            buffer: *mut MemoryBasicInformation,
            length: usize,
        ) -> usize;
        fn ReadProcessMemory(
            process: *mut c_void,
            base_address: *const c_void,
            buffer: *mut c_void,
            size: usize,
            bytes_read: *mut usize,
        ) -> i32;
    }

    pub fn open(pid: u32) -> Option<*mut c_void> {
        let h = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid) };
        (!h.is_null()).then_some(h)
    }

    pub fn close(h: *mut c_void) {
        unsafe { CloseHandle(h) };
    }

    /// committed + 可读内存区 `(基址, 大小, 是否私有堆)`；单区 ≤ 500 MB。
    pub fn enum_regions(h: *mut c_void) -> Vec<(u64, usize, bool)> {
        let mut regions = Vec::new();
        let mut addr: u64 = 0;
        loop {
            if addr >= MAX_ADDR {
                break;
            }
            let mut mbi = MemoryBasicInformation {
                base_address: std::ptr::null_mut(),
                allocation_base: std::ptr::null_mut(),
                allocation_protect: 0,
                partition_id: 0,
                region_size: 0,
                state: 0,
                protect: 0,
                kind: 0,
            };
            let ret = unsafe {
                VirtualQueryEx(
                    h,
                    addr as *const c_void,
                    &mut mbi,
                    std::mem::size_of::<MemoryBasicInformation>(),
                )
            };
            if ret == 0 {
                break;
            }
            if mbi.state == MEM_COMMIT
                && matches!(mbi.protect, 0x02 | 0x04 | 0x08 | 0x10 | 0x20 | 0x40 | 0x80)
                && mbi.region_size > 0
                && mbi.region_size < MAX_REGION
            {
                regions.push((mbi.base_address as u64, mbi.region_size, mbi.kind == MEM_PRIVATE));
            }
            let next = (mbi.base_address as u64).wrapping_add(mbi.region_size as u64);
            if next <= addr {
                break;
            }
            addr = next;
        }
        regions
    }

    pub fn read_mem(h: *mut c_void, addr: u64, size: usize) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; size];
        let mut read: usize = 0;
        let ok = unsafe {
            ReadProcessMemory(
                h,
                addr as *const c_void,
                buf.as_mut_ptr() as *mut c_void,
                size,
                &mut read,
            )
        };
        if ok != 0 {
            buf.truncate(read);
            Some(buf)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::trae_db::PAGE_SZ;

    #[test]
    fn 库路径指向ModularData() {
        // 用 Path 拼期望值：Windows 是反斜杠、macOS 是斜杠，别把分隔符写死
        let Some(p) = database_path() else { return };
        let expected = PathBuf::from("ModularData").join("ai-agent").join("database.db");
        assert!(p.ends_with(&expected), "实际路径：{}", p.display());
    }

    #[test]
    fn 密钥存盘往返() {
        let dir = tempfile::tempdir().unwrap();
        let key = "ab".repeat(32);
        let cipher = crate::core::platform::crypto::protect(key.as_bytes()).unwrap();
        std::fs::write(dir.path().join("k.bin"), &cipher).unwrap();
        let back = crate::core::platform::crypto::unprotect(&std::fs::read(dir.path().join("k.bin")).unwrap()).unwrap();
        assert_eq!(String::from_utf8(back).unwrap(), key);
    }

    #[test]
    fn 盐预筛只对相邻窗口做校验() {
        use super::super::trae_db::{derive_mac_key, encrypt_page};
        let key = [3u8; 32];
        let salt = [5u8; SALT_SZ];
        let mut page1 = [0u8; PAGE_SZ];
        page1[..16].copy_from_slice(b"SQLite format 3\x00");
        page1[20] = super::super::trae_db::RESERVE_SZ as u8;
        let enc = encrypt_page(&key, &derive_mac_key(&key, &salt), &salt, 1, &page1).unwrap();
        let salt_hex = hex_encode(&salt).into_bytes();
        let key_hex = key.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let mut mem = vec![b'x'; 300];
        let combined = format!("x'{key_hex}{}", String::from_utf8(salt_hex.clone()).unwrap());
        mem[100..100 + combined.len()].copy_from_slice(combined.as_bytes());
        assert_eq!(scan_region(&mem, &salt_hex, &enc, false).as_deref(), Some(key_hex.as_str()));
        // 密钥后不紧跟盐：预筛不命中，brute 才命中
        let lone = key_hex.as_bytes().to_vec();
        assert!(scan_region(&lone, &salt_hex, &enc, false).is_none());
        assert_eq!(scan_region(&lone, &salt_hex, &enc, true).as_deref(), Some(key_hex.as_str()));
    }

    #[test]
    fn x字面量形态直接命中且盐预筛不命中() {
        use super::super::trae_db::{derive_mac_key, encrypt_page};
        let key = [9u8; 32];
        let salt = [1u8; SALT_SZ];
        let mut page1 = [0u8; PAGE_SZ];
        page1[..16].copy_from_slice(b"SQLite format 3\x00");
        page1[20] = super::super::trae_db::RESERVE_SZ as u8;
        let enc = encrypt_page(&key, &derive_mac_key(&key, &salt), &salt, 1, &page1).unwrap();
        let key_hex = key.iter().map(|b| format!("{b:02x}")).collect::<String>();
        // 客户端内存里的真实形态：JS 字符串 "x'<key>'"，后面不跟库盐
        let mut mem = b"...\\database.db\0\"".to_vec();
        mem.extend_from_slice(format!("x'{key_hex}'").as_bytes());
        mem.extend_from_slice(b"\"d\0\0");
        let salt_hex = hex_encode(&salt).into_bytes();
        assert!(scan_region(&mem, &salt_hex, &enc, false).is_none(), "盐预筛命中不了");
        assert_eq!(scan_region_xliteral(&mem, &enc).as_deref(), Some(key_hex.as_str()));
        // 大写 X 与大写 hex 也认；长度不对 / 非hex 不命中
        let upper = format!("X'{}'", key_hex.to_uppercase());
        assert_eq!(scan_region_xliteral(upper.as_bytes(), &enc).as_deref(), Some(key_hex.as_str()));
        assert!(scan_region_xliteral(format!("x'{}'", &key_hex[..62]).as_bytes(), &enc).is_none());
    }

    /// 真机只读：只测密钥扫描耗时与命中阶段。
    #[test]
    #[ignore]
    fn 本机Trae密钥扫描耗时() {
        let db = database_path().expect("本机没有 Trae 会话库");
        let t0 = std::time::Instant::now();
        let key = scan_running_client_with(&db, &|m| eprintln!("[scan] {m}")).expect("扫不到密钥");
        eprintln!("[scan] 总耗时 {} ms，长度 {}", t0.elapsed().as_millis(), key.len());
    }

    /// 真机只读验证（步骤 1）：扫密钥 → 解密副本 → 确认两个 uid 的 project / chat_session。
    /// 需要本机 Trae CN 正在运行；只在临时目录里操作，不碰实时库。
    /// 运行：`cargo test --lib -- --ignored 本机Trae会话库能扫密钥并解密 --nocapture`
    #[test]
    #[ignore]
    fn 本机Trae会话库能扫密钥并解密() {
        use super::super::trae_db::{decrypt_database, merge_wal_into_plain, patch_reserved_field};
        let db = database_path().expect("本机没有 Trae 会话库");
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("database.db");
        std::fs::copy(&db, &copy).unwrap();
        let wal_src = db.with_file_name("database.db-wal");
        if wal_src.is_file() {
            std::fs::copy(&wal_src, dir.path().join("database.db-wal")).unwrap();
        }

        let t0 = std::time::Instant::now();
        let key_hex = resolve_key(&copy).expect("拿不到会话库密钥");
        eprintln!("[1] 密钥：{} ms（长度 {}）", t0.elapsed().as_millis(), key_hex.len());
        let key = super::super::trae_db::hex_to_bytes(&key_hex).unwrap();

        let plain = dir.path().join("plain.db");
        let t1 = std::time::Instant::now();
        let pages = decrypt_database(&copy, &key, &plain).unwrap();
        patch_reserved_field(&plain).unwrap();
        eprintln!("[2] 解密：{pages} 页，{} ms", t1.elapsed().as_millis());

        let merged = merge_wal_into_plain(&plain, &dir.path().join("database.db-wal"), &key).unwrap();
        patch_reserved_field(&plain).unwrap();
        eprintln!("[3] 合并 WAL：{merged} 帧");

        let conn = rusqlite::Connection::open(&plain).unwrap();
        let integrity: String = conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap();
        eprintln!("[4] integrity_check = {integrity}");
        let mut stmt = conn
            .prepare(
                "SELECT ifnull(p.user_id,'<null>'), count(*) FROM chat_session s \
                 JOIN project p ON p.project_id = s.project_id \
                 WHERE s.deleted_at = 0 GROUP BY p.user_id ORDER BY 2 DESC",
            )
            .unwrap();
        let rows: Vec<(String, i64)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let total_sessions: i64 = rows.iter().map(|r| r.1).sum();
        for (uid, n) in &rows {
            eprintln!("[5] uid {uid}: {n} 条会话");
        }
        let projects: i64 = conn.query_row("SELECT count(*) FROM project", [], |r| r.get(0)).unwrap();
        eprintln!("[6] project 共 {projects} 行");
        assert!(integrity.starts_with("ok"), "解密副本完整性检查失败：{integrity}");
        assert!(total_sessions > 0, "解密副本里没有会话");
    }
}
