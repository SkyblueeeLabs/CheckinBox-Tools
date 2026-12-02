//! Trae CN 本地会话库（SQLCipher 4）的页级解 / 加密。
//!
//! 移植自 [bean0283/twin-switch](https://github.com/bean0283/twin-switch)
//! `crates/wb-switch-core/src/modules/trae_decrypt.rs` 与 `trae_import.rs`（MIT）。
//! Copyright (c) 2026 TwinSwitch (bean0283) — Permission is hereby granted, free of charge, ...
//! 完整许可文本见上游仓库 LICENSE。
//!
//! 客户端把会话写在 `%APPDATA%\Trae CN\ModularData\ai-agent\database.db`，
//! 用 SQLCipher 4 加密：AES-256-CBC、HMAC-SHA512、`page_size=4096`、`reserve=80`，
//! **逐页独立加密**（每页自带随机 IV + HMAC，页号参与 HMAC）。因此：
//!   * 不需要链接 SQLCipher，纯 RustCrypto 就能按页解 / 加密；
//!   * 回写时未变动的页可以**沿用原密文**（只重写变动页，见 [`write_db_incremental`]）；
//!   * 首页 salt 必须沿用原值 —— mac key 由 `key + salt` 派生，换 salt 会让
//!     所有未变动页的 HMAC 失效。
//!
//! 密钥本身不在文件里，来源见 [`super::trae_key`]。
//!
//! ⚠️ 客户端是 WAL 模式：刚写下的内容很可能只在 `database.db-wal` 里。
//! 任何「解密主库 → 改 → 回写 → 删 WAL」的路径都必须先 [`merge_wal_into_plain`]，
//! 否则回写后客户端刚写的内容会被永久抹掉。

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};
use aes::Aes256;
use hmac::{Hmac, Mac};
use sha2::Sha512;

pub const PAGE_SZ: usize = 4096;
pub const KEY_SZ: usize = 32;
pub const SALT_SZ: usize = 16;
const IV_SZ: usize = 16;
const HMAC_SZ: usize = 64;
pub const RESERVE_SZ: usize = 80;
/// 每页可用数据长度（4096 - 80）。
pub const USABLE_SZ: usize = PAGE_SZ - RESERVE_SZ;
const SQLITE_HDR: &[u8] = b"SQLite format 3\x00";

const WAL_HDR_SZ: usize = 32;
const WAL_FRAME_HDR_SZ: usize = 24;

// ---------------------------------------------------------------------------
// 页级原语
// ---------------------------------------------------------------------------

pub fn hex_to_bytes(s: &str) -> Result<[u8; KEY_SZ], String> {
    let v = hex::decode(s.trim()).map_err(|e| format!("密钥不是合法十六进制：{e}"))?;
    if v.len() != KEY_SZ {
        return Err(format!("密钥必须是 {} 位十六进制字符串", KEY_SZ * 2));
    }
    let mut out = [0u8; KEY_SZ];
    out.copy_from_slice(&v);
    Ok(out)
}

/// 由加密密钥 + 首页 salt 派生 HMAC 密钥（SQLCipher 4：PBKDF2-HMAC-SHA512 × 2）。
pub fn derive_mac_key(enc_key: &[u8], salt: &[u8]) -> [u8; KEY_SZ] {
    let mac_salt: Vec<u8> = salt.iter().map(|b| b ^ 0x3a).collect();
    let mut mac_key = [0u8; KEY_SZ];
    pbkdf2::pbkdf2_hmac::<Sha512>(enc_key, &mac_salt, 2, &mut mac_key);
    mac_key
}

/// 校验第 1 页的 HMAC-SHA512 —— 密钥正确与否的唯一判据。
pub fn verify_page1_hmac(enc_key: &[u8], page1: &[u8]) -> bool {
    if page1.len() < PAGE_SZ {
        return false;
    }
    let salt = &page1[..SALT_SZ];
    let mac_key = derive_mac_key(enc_key, salt);
    let hmac_data = &page1[SALT_SZ..USABLE_SZ + IV_SZ];
    let stored = &page1[PAGE_SZ - HMAC_SZ..];
    let Ok(mut mac) = <Hmac::<Sha512> as Mac>::new_from_slice(&mac_key) else {
        return false;
    };
    mac.update(hmac_data);
    mac.update(&1u32.to_le_bytes());
    mac.verify_slice(stored).is_ok()
}

fn page_hmac(mac_key: &[u8], pgno: u64, out: &mut [u8; PAGE_SZ]) {
    let mut mac = <Hmac::<Sha512> as Mac>::new_from_slice(mac_key).expect("HMAC 接受任意长度密钥");
    let hmac_start = if pgno == 1 { SALT_SZ } else { 0 };
    mac.update(&out[hmac_start..PAGE_SZ - HMAC_SZ]);
    mac.update(&(pgno as u32).to_le_bytes());
    let digest = mac.finalize().into_bytes();
    out[PAGE_SZ - HMAC_SZ..].copy_from_slice(&digest[..HMAC_SZ]);
}

/// 无填充 AES-256-CBC 解密（SQLCipher 页面恒为块对齐）。
fn aes_cbc_decrypt(key: &[u8; KEY_SZ], iv: &[u8; IV_SZ], data: &[u8]) -> Vec<u8> {
    let cipher = Aes256::new(GenericArray::from_slice(key));
    let mut prev = *iv;
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.chunks_exact(IV_SZ) {
        let mut block = GenericArray::clone_from_slice(chunk);
        cipher.decrypt_block(&mut block);
        for i in 0..IV_SZ {
            out.push(block[i] ^ prev[i]);
        }
        prev.copy_from_slice(chunk);
    }
    out
}

fn aes_cbc_encrypt(key: &[u8; KEY_SZ], iv: &[u8; IV_SZ], data: &[u8]) -> Vec<u8> {
    let cipher = Aes256::new(GenericArray::from_slice(key));
    let mut prev = *iv;
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.chunks_exact(IV_SZ) {
        let mut block = GenericArray::clone_from_slice(chunk);
        for i in 0..IV_SZ {
            block[i] ^= prev[i];
        }
        cipher.encrypt_block(&mut block);
        out.extend_from_slice(&block);
        prev.copy_from_slice(&block);
    }
    out
}

/// 解密单页，返回标准 SQLite 页（页 1 带 `SQLite format 3\0` 头）。
pub fn decrypt_page(enc_key: &[u8; KEY_SZ], page: &[u8], pgno: u64) -> [u8; PAGE_SZ] {
    let mut iv = [0u8; IV_SZ];
    iv.copy_from_slice(&page[USABLE_SZ..USABLE_SZ + IV_SZ]);
    let mut out = [0u8; PAGE_SZ];
    if pgno == 1 {
        out[..SQLITE_HDR.len()].copy_from_slice(SQLITE_HDR);
        let plain = aes_cbc_decrypt(enc_key, &iv, &page[SALT_SZ..USABLE_SZ]);
        out[SQLITE_HDR.len()..SQLITE_HDR.len() + plain.len()].copy_from_slice(&plain);
    } else {
        let plain = aes_cbc_decrypt(enc_key, &iv, &page[..USABLE_SZ]);
        out[..plain.len()].copy_from_slice(&plain);
    }
    out
}

/// 把一页明文加密成 SQLCipher 页（随机 IV）。`salt` 必须沿用原库首页 salt。
pub fn encrypt_page(
    enc_key: &[u8; KEY_SZ],
    mac_key: &[u8],
    salt: &[u8; SALT_SZ],
    pgno: u64,
    plain: &[u8; PAGE_SZ],
) -> Result<[u8; PAGE_SZ], String> {
    if plain[USABLE_SZ..].iter().any(|b| *b != 0) {
        return Err(format!(
            "明文页 {pgno} 的尾部保留区非零（客户端版本不兼容？），中止回写以防数据损坏"
        ));
    }
    let mut out = [0u8; PAGE_SZ];
    let mut iv = [0u8; IV_SZ];
    getrandom::getrandom(&mut iv).map_err(|e| format!("随机 IV 生成失败：{e}"))?;
    let (cipher_start, content) = if pgno == 1 {
        out[..SALT_SZ].copy_from_slice(salt);
        (SALT_SZ, &plain[SALT_SZ..USABLE_SZ])
    } else {
        (0, &plain[..USABLE_SZ])
    };
    let cipher = aes_cbc_encrypt(enc_key, &iv, content);
    if cipher.len() != USABLE_SZ - cipher_start {
        return Err(format!("页面加密长度不符：{}-{}", cipher.len(), cipher_start));
    }
    out[cipher_start..USABLE_SZ].copy_from_slice(&cipher);
    out[USABLE_SZ..USABLE_SZ + IV_SZ].copy_from_slice(&iv);
    page_hmac(mac_key, pgno, &mut out);
    Ok(out)
}

/// 读文件首页。
pub fn read_page1(path: &Path) -> Result<[u8; PAGE_SZ], String> {
    let mut f = std::fs::File::open(path).map_err(|e| format!("打开 {} 失败：{e}", path.display()))?;
    let mut buf = [0u8; PAGE_SZ];
    f.read_exact(&mut buf).map_err(|e| format!("读取首页失败：{e}"))?;
    Ok(buf)
}

/// 明文副本页 1 头部的 reserved-per-page 字段（offset 20）必须是 80，
/// 这样 SQLite 打开副本时认为 usable=4016，写入不会越过页尾保留区。
pub fn patch_reserved_field(path: &Path) -> Result<(), String> {
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|e| format!("打开明文副本失败：{e}"))?;
    let mut head = [0u8; 100];
    f.read_exact(&mut head).map_err(|e| format!("读页头失败：{e}"))?;
    if &head[..16] != SQLITE_HDR {
        return Err("明文副本不是有效 SQLite 文件".into());
    }
    f.seek(SeekFrom::Start(20)).map_err(|e| e.to_string())?;
    f.write_all(&[RESERVE_SZ as u8]).map_err(|e| format!("写 reserved 字段失败：{e}"))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// 整库解密
// ---------------------------------------------------------------------------

fn crypto_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 8)
}

/// 解密整库到明文 SQLite 文件，返回页数。先校验首页 HMAC，密钥不对直接报错。
pub fn decrypt_database(db_path: &Path, enc_key: &[u8; KEY_SZ], out_path: &Path) -> Result<u64, String> {
    let page1 = read_page1(db_path)?;
    if !verify_page1_hmac(enc_key, &page1) {
        return Err("HMAC 校验失败：密钥与数据库不匹配（密钥过期或客户端已重新登录）".into());
    }
    let file_size = std::fs::metadata(db_path).map_err(|e| e.to_string())?.len();
    let total_pages = file_size.div_ceil(PAGE_SZ as u64);
    if total_pages == 0 {
        return Err("数据库为空".into());
    }
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建输出目录失败：{e}"))?;
    }
    {
        let f = std::fs::File::create(out_path).map_err(|e| format!("创建输出文件失败：{e}"))?;
        f.set_len(total_pages * PAGE_SZ as u64).map_err(|e| e.to_string())?;
    }

    let threads = crypto_threads().min(total_pages as usize).max(1);
    let chunk = total_pages.div_ceil(threads as u64).max(1);
    std::thread::scope(|scope| -> Result<(), String> {
        let mut handles = Vec::new();
        for t in 0..threads as u64 {
            let start = t * chunk + 1;
            let end = ((t + 1) * chunk).min(total_pages);
            if start > end {
                continue;
            }
            handles.push(scope.spawn(move || -> Result<(), String> {
                let mut fin = std::fs::File::open(db_path).map_err(|e| e.to_string())?;
                let mut fout = std::fs::OpenOptions::new()
                    .write(true)
                    .open(out_path)
                    .map_err(|e| e.to_string())?;
                const BLK_PAGES: usize = 256;
                let mut inbuf = vec![0u8; BLK_PAGES * PAGE_SZ];
                let mut outbuf = vec![0u8; BLK_PAGES * PAGE_SZ];
                let start_off = (start - 1) * PAGE_SZ as u64;
                fin.seek(SeekFrom::Start(start_off)).map_err(|e| e.to_string())?;
                fout.seek(SeekFrom::Start(start_off)).map_err(|e| e.to_string())?;
                let mut pgno = start;
                while pgno <= end {
                    let n = ((end - pgno + 1) as usize).min(BLK_PAGES);
                    let bytes = n * PAGE_SZ;
                    fin.read_exact(&mut inbuf[..bytes]).map_err(|e| e.to_string())?;
                    for k in 0..n {
                        let dec = decrypt_page(enc_key, &inbuf[k * PAGE_SZ..(k + 1) * PAGE_SZ], pgno + k as u64);
                        outbuf[k * PAGE_SZ..(k + 1) * PAGE_SZ].copy_from_slice(&dec);
                    }
                    fout.write_all(&outbuf[..bytes]).map_err(|e| e.to_string())?;
                    pgno += n as u64;
                }
                Ok(())
            }));
        }
        for h in handles {
            h.join().map_err(|_| "解密线程崩溃".to_string())??;
        }
        Ok(())
    })?;
    Ok(total_pages)
}

// ---------------------------------------------------------------------------
// WAL 合并
// ---------------------------------------------------------------------------

fn wal_be_u32(b: &[u8], off: usize) -> u32 {
    u32::from_be_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

/// SQLite WAL 校验和（s0/s1 斐波那契加权，按 magic 决定 32 位字的字节序）。
fn wal_checksum_run(data: &[u8], magic: u32, mut s0: u32, mut s1: u32) -> (u32, u32) {
    let big = magic == 0x377f0683;
    let word = |b: &[u8]| -> u32 {
        if big {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        }
    };
    let mut i = 0usize;
    while i + 4 <= data.len() {
        s0 = s0.wrapping_add(word(&data[i..])).wrapping_add(s1);
        i += 4;
        if i + 4 > data.len() {
            break;
        }
        s1 = s1.wrapping_add(word(&data[i..])).wrapping_add(s0);
        i += 4;
    }
    (s0, s1)
}

/// 解析 WAL，返回「截至最后一个已提交事务」的帧 `(pgno, commit_size, body_offset)`。
/// 非 WAL / 头部无效 / 无有效提交帧 → 空列表（等价于「无需合并」）。
fn wal_committed_frames(wal: &[u8]) -> Vec<(u32, u32, usize)> {
    if wal.len() < WAL_HDR_SZ {
        return Vec::new();
    }
    let magic = wal_be_u32(wal, 0);
    if magic != 0x377f0682 && magic != 0x377f0683 {
        return Vec::new();
    }
    if wal_be_u32(wal, 8) as usize != PAGE_SZ {
        return Vec::new();
    }
    let (salt1, salt2) = (wal_be_u32(wal, 16), wal_be_u32(wal, 20));
    let (h0, h1) = wal_checksum_run(&wal[..24], magic, 0, 0);
    if h0 != wal_be_u32(wal, 24) || h1 != wal_be_u32(wal, 28) {
        return Vec::new();
    }
    let frame_sz = WAL_FRAME_HDR_SZ + PAGE_SZ;
    let n_frames = (wal.len() - WAL_HDR_SZ) / frame_sz;
    let (mut s0, mut s1) = (h0, h1);
    let mut frames: Vec<(u32, u32, usize)> = Vec::new();
    let mut last_commit: Option<usize> = None;
    for idx in 0..n_frames {
        let off = WAL_HDR_SZ + idx * frame_sz;
        let hdr = &wal[off..off + WAL_FRAME_HDR_SZ];
        let pgno = wal_be_u32(hdr, 0);
        if pgno == 0 {
            break;
        }
        let commit = wal_be_u32(hdr, 4);
        if wal_be_u32(hdr, 8) != salt1 || wal_be_u32(hdr, 12) != salt2 {
            break;
        }
        let (c0, c1) = wal_checksum_run(&hdr[..8], magic, s0, s1);
        let body = &wal[off + WAL_FRAME_HDR_SZ..off + frame_sz];
        let (b0, b1) = wal_checksum_run(body, magic, c0, c1);
        if b0 != wal_be_u32(hdr, 16) || b1 != wal_be_u32(hdr, 20) {
            break;
        }
        s0 = b0;
        s1 = b1;
        frames.push((pgno, commit, off + WAL_FRAME_HDR_SZ));
        if commit > 0 {
            last_commit = Some(frames.len() - 1);
        }
    }
    match last_commit {
        Some(end) => {
            frames.truncate(end + 1);
            frames
        }
        None => Vec::new(),
    }
}

/// 把 WAL 中已提交但未 checkpoint 的帧解密合并进明文副本，返回合并帧数。
/// WAL 缺失 / 无有效提交帧时静默返回 0。
pub fn merge_wal_into_plain(plain: &Path, wal: &Path, enc_key: &[u8; KEY_SZ]) -> Result<usize, String> {
    let Ok(wal_data) = std::fs::read(wal) else {
        return Ok(0);
    };
    let frames = wal_committed_frames(&wal_data);
    if frames.is_empty() {
        return Ok(0);
    }
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(plain)
        .map_err(|e| format!("打开明文副本合并 WAL 失败：{e}"))?;
    let mut file_pages = f.seek(SeekFrom::End(0)).map_err(|e| e.to_string())? / PAGE_SZ as u64;
    let mut merged = 0usize;
    let mut commit_pages: u64 = 0;
    for (pgno, commit, body_off) in &frames {
        let body = &wal_data[*body_off..*body_off + PAGE_SZ];
        let dec = decrypt_page(enc_key, body, *pgno as u64);
        while file_pages < *pgno as u64 {
            f.seek(SeekFrom::Start(file_pages * PAGE_SZ as u64)).map_err(|e| e.to_string())?;
            f.write_all(&[0u8; PAGE_SZ]).map_err(|e| format!("扩展明文副本失败：{e}"))?;
            file_pages += 1;
        }
        f.seek(SeekFrom::Start((*pgno as u64 - 1) * PAGE_SZ as u64)).map_err(|e| e.to_string())?;
        f.write_all(&dec).map_err(|e| format!("合并 WAL 帧页 {pgno} 失败：{e}"))?;
        merged += 1;
        if *commit > 0 {
            commit_pages = *commit as u64;
        }
    }
    while commit_pages > file_pages {
        f.seek(SeekFrom::Start(file_pages * PAGE_SZ as u64)).map_err(|e| e.to_string())?;
        f.write_all(&[0u8; PAGE_SZ]).map_err(|e| format!("扩展明文副本失败：{e}"))?;
        file_pages += 1;
    }
    f.flush().map_err(|e| format!("刷新明文副本失败：{e}"))?;
    Ok(merged)
}

// ---------------------------------------------------------------------------
// 增量加密回写 + 原子替换
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IncrementalStats {
    pub pages: u64,
    pub src_pages: u64,
    /// 真正被重新加密的页数（其余页直接沿用原密文；**含**新增页）。
    pub changed_pages: u64,
    /// 其中因库增长而新增的页数。
    pub appended_pages: u64,
    pub changed_bytes: u64,
}

/// **只重写变动页**：把 `src_enc` 整库密文复制到 `out_path`，逐页比对
/// `new_plain` 与 `old_plain`（原库明文，与 `src_enc` 逐页对应），
/// 仅对变动的页做页加密并覆盖回写；每页写完立即回读解密比对。
pub fn write_db_incremental(
    enc_key: &[u8; KEY_SZ],
    src_enc: &Path,
    old_plain: &Path,
    new_plain: &Path,
    out_path: &Path,
) -> Result<IncrementalStats, String> {
    let page1 = read_page1(src_enc)?;
    if !verify_page1_hmac(enc_key, &page1) {
        return Err("原库首页 HMAC 校验失败（密钥不匹配），已中止".into());
    }
    let mut salt = [0u8; SALT_SZ];
    salt.copy_from_slice(&page1[..SALT_SZ]);
    let mac_key = derive_mac_key(enc_key, &salt);
    let src_size = std::fs::metadata(src_enc).map_err(|e| e.to_string())?.len();
    if src_size % PAGE_SZ as u64 != 0 {
        return Err(format!("原加密库大小 {src_size} 不是页大小整数倍，结构异常"));
    }
    let src_pages = src_size / PAGE_SZ as u64;
    let new_size = std::fs::metadata(new_plain).map_err(|e| format!("读取明文副本大小失败：{e}"))?.len();
    if new_size % PAGE_SZ as u64 != 0 {
        return Err(format!("明文副本大小 {new_size} 不是页大小整数倍，结构异常"));
    }
    let new_pages = new_size / PAGE_SZ as u64;
    if new_pages == 0 {
        return Err("明文副本为空".into());
    }

    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建输出目录失败：{e}"))?;
    }
    std::fs::copy(src_enc, out_path).map_err(|e| format!("复制原加密库失败：{e}"))?;
    {
        let f = std::fs::OpenOptions::new()
            .write(true)
            .open(out_path)
            .map_err(|e| format!("打开输出库失败：{e}"))?;
        f.set_len(new_pages * PAGE_SZ as u64).map_err(|e| format!("调整输出库大小失败：{e}"))?;
    }

    let threads = crypto_threads().min(new_pages as usize).max(1);
    let chunk = new_pages.div_ceil(threads as u64).max(1);
    let changed: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());
    let appended = std::sync::atomic::AtomicU64::new(0);
    std::thread::scope(|scope| -> Result<(), String> {
        let mut handles = Vec::new();
        for t in 0..threads as u64 {
            let start = t * chunk + 1;
            let end = ((t + 1) * chunk).min(new_pages);
            if start > end {
                continue;
            }
            let changed = &changed;
            let appended = &appended;
            handles.push(scope.spawn(move || -> Result<(), String> {
                let mut fnew = std::fs::File::open(new_plain).map_err(|e| e.to_string())?;
                let mut fold = std::fs::File::open(old_plain).map_err(|e| e.to_string())?;
                let mut fout_w = std::fs::OpenOptions::new()
                    .write(true)
                    .open(out_path)
                    .map_err(|e| e.to_string())?;
                let mut fout_r = std::fs::File::open(out_path).map_err(|e| e.to_string())?;
                let mut nb = [0u8; PAGE_SZ];
                let mut ob = [0u8; PAGE_SZ];
                let mut rb = [0u8; PAGE_SZ];
                for pgno in start..=end {
                    let off = (pgno - 1) * PAGE_SZ as u64;
                    fnew.seek(SeekFrom::Start(off)).map_err(|e| e.to_string())?;
                    fnew.read_exact(&mut nb).map_err(|e| e.to_string())?;
                    if pgno <= src_pages {
                        fold.seek(SeekFrom::Start(off)).map_err(|e| e.to_string())?;
                        fold.read_exact(&mut ob).map_err(|e| e.to_string())?;
                        if ob == nb {
                            continue; // 未变动：原密文直接沿用
                        }
                    } else {
                        appended.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                    let enc = encrypt_page(enc_key, &mac_key, &salt, pgno, &nb)?;
                    fout_w.seek(SeekFrom::Start(off)).map_err(|e| e.to_string())?;
                    fout_w.write_all(&enc).map_err(|e| e.to_string())?;
                    fout_r.seek(SeekFrom::Start(off)).map_err(|e| e.to_string())?;
                    fout_r.read_exact(&mut rb).map_err(|e| e.to_string())?;
                    if decrypt_page(enc_key, &rb, pgno) != nb {
                        return Err(format!("页 {pgno} 回读校验不一致，已中止替换"));
                    }
                    changed.lock().unwrap_or_else(|p| p.into_inner()).push(pgno);
                }
                Ok(())
            }));
        }
        for h in handles {
            h.join().map_err(|_| "回写线程崩溃".to_string())??;
        }
        Ok(())
    })
    .inspect_err(|_| {
        let _ = std::fs::remove_file(out_path);
    })?;

    // 收尾自检：首页 HMAC + 大小
    let chk = read_page1(out_path)?;
    if !verify_page1_hmac(enc_key, &chk) {
        let _ = std::fs::remove_file(out_path);
        return Err("增量回写自检失败：首页 HMAC 校验不通过，已中止替换".into());
    }
    let out_size = std::fs::metadata(out_path).map_err(|e| e.to_string())?.len();
    if out_size != new_pages * PAGE_SZ as u64 {
        let _ = std::fs::remove_file(out_path);
        return Err(format!("增量回写结果大小异常（{out_size} ≠ {}）", new_pages * PAGE_SZ as u64));
    }
    let changed_pages = changed.into_inner().unwrap_or_else(|p| p.into_inner()).len() as u64;
    Ok(IncrementalStats {
        pages: new_pages,
        src_pages,
        changed_pages,
        appended_pages: appended.load(std::sync::atomic::Ordering::Relaxed),
        changed_bytes: changed_pages * PAGE_SZ as u64,
    })
}

#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SwapResult {
    pub had_wal: bool,
    pub had_shm: bool,
}

/// 原子替换实时库：`rename(旧库 → .old)` + `rename(新库 → 库位)`，任何一步失败自动回滚。
/// 同目录改名是原子的，所以「防丢失」由替换本身保证；旧库与 WAL/SHM 先移到 `backup_dir`
/// 留存（调用方给的目录；不给则直接清理）。
pub fn swap_in_place(new_db: &Path, live: &Path, backup_dir: Option<&Path>) -> Result<SwapResult, String> {
    if !new_db.is_file() {
        return Err(format!("要替换进去的库不存在：{}", new_db.display()));
    }
    let stem = live.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let live_wal = live.with_file_name(format!("{stem}-wal"));
    let live_shm = live.with_file_name(format!("{stem}-shm"));
    let staging = backup_dir.map(|d| d.to_path_buf()).unwrap_or_else(|| {
        live.parent().unwrap_or(Path::new(".")).join(".checkinbox-swap")
    });
    std::fs::create_dir_all(&staging).map_err(|e| format!("创建替换暂存目录失败：{e}"))?;
    let old_db = staging.join("database.db.old");
    let old_wal = staging.join("database.db-wal.old");
    let old_shm = staging.join("database.db-shm.old");
    for p in [&old_db, &old_wal, &old_shm] {
        let _ = std::fs::remove_file(p);
    }

    std::fs::rename(live, &old_db).map_err(|e| format!("移开旧库失败（库未改动）：{e}"))?;
    let mut moved_wal = false;
    if live_wal.is_file() {
        if let Err(e) = std::fs::rename(&live_wal, &old_wal) {
            let _ = std::fs::rename(&old_db, live);
            return Err(format!("移开旧 WAL 失败（已回滚，库未改动）：{e}"));
        }
        moved_wal = true;
    }
    let mut moved_shm = false;
    if live_shm.is_file() {
        if let Err(e) = std::fs::rename(&live_shm, &old_shm) {
            if moved_wal {
                let _ = std::fs::rename(&old_wal, &live_wal);
            }
            let _ = std::fs::rename(&old_db, live);
            return Err(format!("移开旧 SHM 失败（已回滚，库未改动）：{e}"));
        }
        moved_shm = true;
    }
    let rollback = |moved_wal: bool, moved_shm: bool| {
        if moved_shm {
            let _ = std::fs::rename(&old_shm, &live_shm);
        }
        if moved_wal {
            let _ = std::fs::rename(&old_wal, &live_wal);
        }
        let _ = std::fs::rename(&old_db, live);
    };
    if let Err(e) = std::fs::rename(new_db, live) {
        rollback(moved_wal, moved_shm);
        return Err(format!("替换数据库失败（已回滚，原库完好）：{e}"));
    }
    if backup_dir.is_none() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    Ok(SwapResult { had_wal: moved_wal, had_shm: moved_shm })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page1_plain() -> [u8; PAGE_SZ] {
        let mut p = [0u8; PAGE_SZ];
        p[..16].copy_from_slice(SQLITE_HDR);
        p[20] = RESERVE_SZ as u8;
        (100..USABLE_SZ).step_by(7).for_each(|i| p[i] = (i % 251) as u8);
        p
    }

    fn page_n_plain(n: u8) -> [u8; PAGE_SZ] {
        let mut p = [0u8; PAGE_SZ];
        (0..USABLE_SZ).step_by(5).for_each(|i| p[i] = (i as u8).wrapping_add(n));
        p
    }

    #[test]
    fn 页级加解密往返且首页校验只认正确密钥() {
        let key = hex_to_bytes(&"0a".repeat(KEY_SZ)).unwrap();
        let salt = [7u8; SALT_SZ];
        let mac = derive_mac_key(&key, &salt);
        let p1 = page1_plain();
        let enc1 = encrypt_page(&key, &mac, &salt, 1, &p1).unwrap();
        assert!(verify_page1_hmac(&key, &enc1));
        assert_eq!(decrypt_page(&key, &enc1, 1), p1);
        let wrong = [0u8; KEY_SZ];
        assert!(!verify_page1_hmac(&wrong, &enc1));
        for n in [1u8, 2, 9] {
            let p = page_n_plain(n);
            let e = encrypt_page(&key, &mac, &salt, n as u64 + 1, &p).unwrap();
            assert_eq!(decrypt_page(&key, &e, n as u64 + 1), p);
        }
    }

    #[test]
    fn 保留区非零的明文页拒绝加密() {
        let key = [1u8; KEY_SZ];
        let salt = [0u8; SALT_SZ];
        let mac = derive_mac_key(&key, &salt);
        let mut p = page1_plain();
        p[USABLE_SZ] = 1;
        assert!(encrypt_page(&key, &mac, &salt, 1, &p).is_err());
    }

    #[test]
    fn 解密回写往返与增量统计() {
        let dir = tempfile::tempdir().unwrap();
        let key = hex_to_bytes(&"ab".repeat(KEY_SZ)).unwrap();
        let salt = [9u8; SALT_SZ];
        let mac = derive_mac_key(&key, &salt);
        // 3 页「原库」
        let src = dir.path().join("database.db");
        let plain = [page1_plain(), page_n_plain(1), page_n_plain(2)];
        let mut enc_pages = Vec::new();
        for (i, p) in plain.iter().enumerate() {
            enc_pages.push(encrypt_page(&key, &mac, &salt, i as u64 + 1, p).unwrap());
        }
        let mut buf = Vec::new();
        enc_pages.iter().for_each(|e| buf.extend_from_slice(e));
        std::fs::write(&src, &buf).unwrap();

        let old_plain = dir.path().join("old.db");
        assert_eq!(decrypt_database(&src, &key, &old_plain).unwrap(), 3);
        let mut got = vec![0u8; 3 * PAGE_SZ];
        std::fs::File::open(&old_plain).unwrap().read_exact(&mut got).unwrap();
        for (i, p) in plain.iter().enumerate() {
            assert_eq!(&got[i * PAGE_SZ..(i + 1) * PAGE_SZ], &p[..], "页 {}", i + 1);
        }

        // 改第 2 页、追加第 4 页
        let new_plain = dir.path().join("new.db");
        std::fs::copy(&old_plain, &new_plain).unwrap();
        let mut f = std::fs::OpenOptions::new().write(true).open(&new_plain).unwrap();
        f.seek(SeekFrom::Start(PAGE_SZ as u64)).unwrap();
        f.write_all(&page_n_plain(3)).unwrap();
        f.seek(SeekFrom::End(0)).unwrap();
        f.write_all(&page_n_plain(4)).unwrap();
        drop(f);

        let out = dir.path().join("out.db");
        let stats = write_db_incremental(&key, &src, &old_plain, &new_plain, &out).unwrap();
        assert_eq!(stats.pages, 4);
        // changed 含 appended（新增页也要加密写入）
        assert_eq!(stats.changed_pages, 2);
        assert_eq!(stats.appended_pages, 1);
        // 回读：整库解密应与 new_plain 一致
        let again = dir.path().join("again.db");
        decrypt_database(&out, &key, &again).unwrap();
        assert_eq!(std::fs::read(&again).unwrap(), std::fs::read(&new_plain).unwrap());
    }

    #[test]
    fn 原子替换失败会回滚() {
        let dir = tempfile::tempdir().unwrap();
        let live = dir.path().join("database.db");
        std::fs::write(&live, b"live").unwrap();
        let missing = dir.path().join("nope.db");
        assert!(swap_in_place(&missing, &live, None).is_err());
        assert_eq!(std::fs::read(&live).unwrap(), b"live");
        let new_db = dir.path().join("new.db");
        std::fs::write(&new_db, b"new").unwrap();
        let backup = dir.path().join("backup");
        let r = swap_in_place(&new_db, &live, Some(&backup)).unwrap();
        assert!(!r.had_wal);
        assert_eq!(std::fs::read(&live).unwrap(), b"new");
        assert_eq!(std::fs::read(backup.join("database.db.old")).unwrap(), b"live");
    }

    #[test]
    fn WAL解析跳过未提交帧() {
        // 头 32 字节 + 1 帧（页 2，commit=0）+ 1 帧（页 3，commit=4）
        let mut wal = vec![0u8; WAL_HDR_SZ];
        wal[0..4].copy_from_slice(&0x377f0682u32.to_be_bytes());
        wal[8..12].copy_from_slice(&(PAGE_SZ as u32).to_be_bytes());
        wal[16..20].copy_from_slice(&1u32.to_be_bytes());
        wal[20..24].copy_from_slice(&2u32.to_be_bytes());
        let (h0, h1) = wal_checksum_run(&wal[..24], 0x377f0682, 0, 0);
        wal[24..28].copy_from_slice(&h0.to_be_bytes());
        wal[28..32].copy_from_slice(&h1.to_be_bytes());
        let mut s = (h0, h1);
        for (pgno, commit) in [(2u32, 0u32), (3, 4)] {
            let mut hdr = [0u8; WAL_FRAME_HDR_SZ];
            hdr[0..4].copy_from_slice(&pgno.to_be_bytes());
            hdr[4..8].copy_from_slice(&commit.to_be_bytes());
            hdr[8..12].copy_from_slice(&1u32.to_be_bytes());
            hdr[12..16].copy_from_slice(&2u32.to_be_bytes());
            let body = vec![pgno as u8; PAGE_SZ];
            let (c0, c1) = wal_checksum_run(&hdr[..8], 0x377f0682, s.0, s.1);
            let (b0, b1) = wal_checksum_run(&body, 0x377f0682, c0, c1);
            hdr[16..20].copy_from_slice(&b0.to_be_bytes());
            hdr[20..24].copy_from_slice(&b1.to_be_bytes());
            s = (b0, b1);
            wal.extend_from_slice(&hdr);
            wal.extend_from_slice(&body);
        }
        let frames = wal_committed_frames(&wal);
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[1].1, 4);
        // 去掉最后一帧的 commit ⇒ 全部视为未提交
        let mut truncated = wal.clone();
        let last_hdr = WAL_HDR_SZ + WAL_FRAME_HDR_SZ + PAGE_SZ;
        truncated[last_hdr + 4..last_hdr + 8].copy_from_slice(&0u32.to_be_bytes());
        assert!(wal_committed_frames(&truncated).is_empty());
    }
}
