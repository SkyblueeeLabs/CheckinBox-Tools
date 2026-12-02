//! Trae CN 切号时的会话归属迁移（在 SQLCipher 明文副本上改 `project.user_id` 归属链）。
//!
//! 归属模型（见 `docs/trae-hardening.md` §10）：会话表不带 uid，
//! `chat_session.project_id → project.user_id`，列表 SQL 只取 `p.user_id = 当前账号` 的会话。
//! 所以「把 A 的会话带给 B」= 把 A 的会话挂到 B 名下的 project 上。
//!
//! 语义与 WorkBuddy 的 `chat_sync::remap_workbuddy_database_user_id` 一致：**跟随当前账号**
//! （切到 B 时 A 的会话挂到 B，切回 A 时再挂回来），会话 id 不变、不复制副本，
//! 因此不会出现「每切一次号多一份重复会话」。
//!
//! 页级解 / 加密与原子替换在 [`super::trae_db`]，密钥在 [`super::trae_key`]。

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};

use super::trae_db::{
    decrypt_database, merge_wal_into_plain, patch_reserved_field, read_page1, swap_in_place,
    verify_page1_hmac, write_db_incremental, IncrementalStats, KEY_SZ,
};

fn s<T>(r: std::result::Result<T, String>) -> Result<T> {
    r.map_err(anyhow::Error::msg)
}

/// 一次迁移的结果（给前端 / 日志如实展示）。
#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TraeSyncReport {
    /// 迁移的会话数。
    pub moved_sessions: usize,
    /// 为目标账号新建的 project 数。
    pub created_projects: usize,
    /// 回写统计。
    pub write: Option<IncrementalStats>,
    /// 合并进来的 WAL 帧数。
    pub merged_wal_frames: usize,
    /// 整库备份目录。
    pub backup_dir: Option<String>,
    pub detail: String,
}

/// 实时库路径（不存在时返回 None）。
pub fn live_db() -> Option<PathBuf> {
    super::trae_key::database_path()
}

/// 把实时库解密成「工作副本」：`orig_plain` 是纯解密（回写比对基准），`plain` 额外合并了 WAL。
/// 调用方保证客户端已完全退出。
pub fn open_work_copy(db: &Path, key: &[u8; KEY_SZ], work: &Path) -> Result<(PathBuf, PathBuf, usize)> {
    std::fs::create_dir_all(work).with_context(|| format!("创建工作目录失败：{}", work.display()))?;
    let orig_plain = work.join("orig.db");
    let plain = work.join("plain.db");
    s(decrypt_database(db, key, &orig_plain))?;
    s(patch_reserved_field(&orig_plain))?;
    std::fs::copy(&orig_plain, &plain).context("复制明文副本失败")?;
    s(patch_reserved_field(&plain))?;
    let wal = db.with_file_name("database.db-wal");
    let merged = if wal.is_file() {
        s(merge_wal_into_plain(&plain, &wal, key))?
    } else {
        0
    };
    if merged > 0 {
        s(patch_reserved_field(&plain))?;
    }
    Ok((orig_plain, plain, merged))
}

/// 从本地库 `uid_fusion_mapping` 里查「业务 uid → IDE uid」。
///
/// Trae 做过一次 uid 融合：客户端 `auth.userId` 仍是**旧 IDE uid**（`project.user_id` 用的也是它），
/// 而 OAuth 授权返回的是**业务 uid**，两者用 `uid_fusion_mapping(old_user_id, new_user_id)` 对应
/// （本机实测：`1241824878408939 → 59804565116907`、`498558650815546 → 168680521850617`）。
/// 写登录态时 `userId` 必须用旧 uid，并把映射一起写进 `uidFusionInfo`，否则客户端会把它当成新用户、
/// 名下会话一条都看不到。
pub fn lookup_ide_uid(business_uid: &str) -> Option<String> {
    if business_uid.trim().is_empty() {
        return None;
    }
    let db = live_db()?;
    let key = super::trae_key::resolve_key(&db).ok()?;
    let key = super::trae_db::hex_to_bytes(&key).ok()?;
    let dir = tempfile::tempdir().ok()?;
    let plain = dir.path().join("fusion.db");
    super::trae_db::decrypt_database(&db, &key, &plain).ok()?;
    let conn = Connection::open(&plain).ok()?;
    conn.query_row(
        "SELECT CAST(old_user_id AS TEXT) FROM uid_fusion_mapping \
         WHERE CAST(new_user_id AS TEXT)=?1 OR CAST(business_uid AS TEXT)=?1 LIMIT 1",
        params![business_uid],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
}

fn table_exists(conn: &Connection, table: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?",
        params![table],
        |r| r.get::<_, i64>(0),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info(\"{table}\")"))?;
    let cols = stmt
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(cols.iter().any(|c| c == column))
}

/// 列出所有带 `project_id` 列的表（迁移时要一起改写归属）。
fn tables_with_column(conn: &Connection, column: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'")?;
    let names = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut out = Vec::new();
    for name in names {
        if has_column(conn, &name, column)? {
            out.push(name);
        }
    }
    Ok(out)
}

fn text(v: &rusqlite::types::Value) -> String {
    match v {
        rusqlite::types::Value::Text(s) => s.clone(),
        rusqlite::types::Value::Integer(i) => i.to_string(),
        _ => String::new(),
    }
}

/// 把查询结果整行读成 `Value` 向量（列类型在运行时才知道，统一按 Value 取）。
fn query_values(conn: &Connection, sql: &str, p: &[&dyn rusqlite::types::ToSql]) -> Result<Vec<Vec<rusqlite::types::Value>>> {
    let mut stmt = conn.prepare(sql)?;
    let n = stmt.column_count();
    let mut out = Vec::new();
    let mut rows = stmt.query(rusqlite::params_from_iter(p.iter().copied()))?;
    while let Some(r) = rows.next()? {
        let mut v = Vec::with_capacity(n);
        for i in 0..n {
            v.push(r.get::<_, rusqlite::types::Value>(i)?);
        }
        out.push(v);
    }
    Ok(out)
}

/// 在明文连接上把 `from_uid` 名下的会话挂到 `to_uid` 名下（同一事务内）。
///
/// 规则：
///   * 对每个源 project：目标账号已有**同 absolute_path** 的 project 就复用，否则复制源行
///     （新 project_id / biz_project_id、`user_id = to`、`work_mode` 置空 —— 普通目录被标成
///     Work 模式会被客户端连会话一起清掉）；
///   * 所有带 `project_id` 列且通过 `session_id` 关联到这些会话的表，一起改到目标 project；
///   * `chat_session.context.last_real_project_id` 同步改写（指向不存在的项目会触发客户端
///     自愈逻辑，导致「删不掉、重启复活」）。
pub fn reassign_sessions(conn: &Connection, from_uid: &str, to_uid: &str) -> Result<(usize, usize)> {
    for uid in [from_uid, to_uid] {
        if uid.trim().is_empty() {
            return Err(anyhow!("账号 uid 为空，无法迁移会话"));
        }
    }
    if from_uid == to_uid {
        return Ok((0, 0));
    }
    if !table_exists(conn, "project") || !table_exists(conn, "chat_session") {
        return Err(anyhow!("会话库缺少 project / chat_session 表（客户端版本不兼容）"));
    }
    let tx = conn.unchecked_transaction()?;
    let src_projects: Vec<(String, Option<String>)> = query_values(
        &tx,
        "SELECT project_id, absolute_path FROM project WHERE user_id=? AND (deleted_at IS NULL OR deleted_at=0)",
        &[&from_uid],
    )?
    .into_iter()
    .map(|v| match &v[1] {
        rusqlite::types::Value::Text(p) => (text(&v[0]), Some(p.clone())),
        _ => (text(&v[0]), None),
    })
    .collect();
    let mut moved = 0usize;
    let mut created = 0usize;
    let now = chrono::Utc::now().timestamp();
    for (src_pid, abs_path) in &src_projects {
        let sessions: i64 = tx.query_row(
            "SELECT count(*) FROM chat_session WHERE project_id=?",
            params![src_pid],
            |r| r.get(0),
        )?;
        if sessions == 0 {
            continue;
        }
        // 目标 project：同路径复用
        let mut dst_pid: Option<String> = match abs_path {
            Some(p) if !p.is_empty() => tx
                .query_row(
                    "SELECT project_id FROM project WHERE user_id=? AND absolute_path=? AND (deleted_at IS NULL OR deleted_at=0) LIMIT 1",
                    params![to_uid, p],
                    |r| r.get(0),
                )
                .optional()?,
            _ => None,
        };
        if dst_pid.is_none() {
            let new_pid = native_hex_id();
            // 复制源 project 行（列交集），改主键 / 归属 / work_mode
            let cols = {
                let mut stmt = tx.prepare("PRAGMA table_info(\"project\")")?;
                let c = stmt
                    .query_map([], |r| r.get::<_, String>(1))?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                c.into_iter().filter(|c| c != "id").collect::<Vec<_>>()
            };
            let col_list = cols.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(", ");
            let rows = query_values(&tx, &format!("SELECT {col_list} FROM project WHERE project_id=?"), &[src_pid])?;
            let row = rows.into_iter().next().ok_or_else(|| anyhow!("源项目 {src_pid} 不存在"))?;
            let new_biz = native_hex_id();
            let mut vals = row;
            for (i, c) in cols.iter().enumerate() {
                match c.as_str() {
                    "project_id" => vals[i] = rusqlite::types::Value::Text(new_pid.clone()),
                    "biz_project_id" => vals[i] = rusqlite::types::Value::Text(new_biz.clone()),
                    "user_id" => vals[i] = rusqlite::types::Value::Text(to_uid.to_string()),
                    "work_mode" => vals[i] = rusqlite::types::Value::Null,
                    "deleted_at" => vals[i] = rusqlite::types::Value::Null,
                    "created_at" | "updated_at" => vals[i] = rusqlite::types::Value::Integer(now),
                    _ => {}
                }
            }
            let col_list = cols.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(", ");
            let placeholders = (0..cols.len()).map(|_| "?").collect::<Vec<_>>().join(", ");
            let args: Vec<&dyn rusqlite::types::ToSql> = vals.iter().map(|v| v as &dyn rusqlite::types::ToSql).collect();
            tx.execute(&format!("INSERT INTO project ({col_list}) VALUES ({placeholders})"), rusqlite::params_from_iter(args))?;
            created += 1;
            dst_pid = Some(new_pid);
        }
        let dst_pid = dst_pid.unwrap_or_else(|| src_pid.clone());
        if &dst_pid == src_pid {
            continue;
        }
        // 所有带 project_id + session_id 的从表：通过会话关联到源 project 的行一起改
        // （chat_session 主表留到最后一步改并计数）
        let pid_tables = tables_with_column(&tx, "project_id")?;
        for table in pid_tables {
            if table == "chat_session" || !has_column(&tx, &table, "session_id")? {
                continue;
            }
            let sql = format!(
                "UPDATE \"{table}\" SET project_id=?1 WHERE project_id=?2 AND session_id IN \
                 (SELECT session_id FROM chat_session WHERE project_id=?2)"
            );
            tx.execute(&sql, params![dst_pid, src_pid])?;
        }
        // context.last_real_project_id
        if has_column(&tx, "chat_session", "context")? {
            let rows: Vec<(String, String)> = query_values(
                &tx,
                "SELECT session_id, context FROM chat_session WHERE project_id=? AND context IS NOT NULL",
                &[src_pid],
            )?
            .into_iter()
            .filter_map(|v| match (v[0].clone(), v[1].clone()) {
                (rusqlite::types::Value::Text(a), rusqlite::types::Value::Text(b)) => Some((a, b)),
                _ => None,
            })
            .collect();
            let mut up = tx.prepare("UPDATE chat_session SET context=? WHERE session_id=?")?;
            for (sid, ctx) in rows {
                if let Some(fixed) = rewrite_last_real_project_id(&ctx, &dst_pid) {
                    up.execute(params![fixed, sid])?;
                }
            }
        }
        // 会话主表最后改（上面子查询依赖它）
        moved += tx.execute(
            "UPDATE chat_session SET project_id=? WHERE project_id=?",
            params![dst_pid, src_pid],
        )?;
    }
    tx.commit()?;
    Ok((moved, created))
}

/// 把 `chat_session.context`（JSON 字符串）里的 `last_real_project_id` 换成 `new_pid`。
pub(crate) fn rewrite_last_real_project_id(context: &str, new_pid: &str) -> Option<String> {
    let mut v: serde_json::Value = serde_json::from_str(context).ok()?;
    let obj = v.as_object_mut()?;
    let cur = obj.get("last_real_project_id")?.as_str()?;
    if cur == new_pid {
        return None;
    }
    obj.insert("last_real_project_id".into(), serde_json::Value::String(new_pid.to_string()));
    serde_json::to_string(&v).ok()
}

/// 与客户端原生一致的 24 位十六进制 id（12 随机字节）。
pub(crate) fn native_hex_id() -> String {
    let mut b = [0u8; 12];
    let _ = getrandom::getrandom(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// 切号时完整流程：解密 → 改归属 → 增量回写 → 原子替换（旧库三件套移入 `backup_root/_old` 留存）。
/// 写库失败时实时库未被改动，所以不需要提前复制整库；备份由原子替换那一步完成。
/// 调用方保证客户端已退出；`backup_root` 由调用方给（复用 chat_sync 的目录结构）。
pub fn sync_on_switch(db: &Path, key_hex: &str, from_uid: &str, to_uid: &str, backup_root: &Path) -> Result<TraeSyncReport> {
    let key = s(super::trae_db::hex_to_bytes(key_hex))?;
    let page1 = s(read_page1(db))?;
    if !verify_page1_hmac(&key, &page1) {
        return Err(anyhow!("会话库密钥与数据库不匹配（密钥过期或客户端已重新登录）"));
    }
    // 1) 工作副本
    let work = backup_root.join("_work");
    let _ = std::fs::remove_dir_all(&work);
    let (orig_plain, plain, merged) = open_work_copy(db, &key, &work)?;
    // 3) 改归属
    let conn = Connection::open(&plain).context("打开明文副本失败")?;
    let (moved, created) = reassign_sessions(&conn, from_uid, to_uid)?;
    // 明文副本继承 WAL 模式：改动可能落在 plain.db-wal 里，回写前必须 checkpoint 回主文件
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").context("checkpoint 明文副本失败")?;
    conn.close().map_err(|(_, e)| anyhow!("关闭明文副本失败：{e}"))?;
    let plain_wal = plain.with_file_name(format!("{}-wal", plain.file_name().unwrap_or_default().to_string_lossy()));
    if plain_wal.is_file() && std::fs::metadata(&plain_wal).map(|m| m.len() > 0).unwrap_or(false) {
        let _ = std::fs::remove_dir_all(&work);
        return Err(anyhow!("明文副本的 WAL 未 checkpoint 回主文件，已中止（实时库未改动）"));
    }
    let mut report = TraeSyncReport {
        merged_wal_frames: merged,
        backup_dir: Some(backup_root.to_string_lossy().into_owned()),
        ..Default::default()
    };
    if moved == 0 {
        let _ = std::fs::remove_dir_all(&work);
        report.detail = format!("账号 …{} 名下没有可迁移的会话", &from_uid[from_uid.len().saturating_sub(6)..]);
        return Ok(report);
    }
    // 2) 增量回写 + 自检
    let new_db = work.join("database.db");
    let stats = s(write_db_incremental(&key, db, &orig_plain, &plain, &new_db))?;
    // 3) 原子替换（旧库三件套移进 backup_root/_old，失败自动回滚）
    let old_dir = backup_root.join("_old");
    s(swap_in_place(&new_db, db, Some(&old_dir)))?;
    let _ = std::fs::remove_dir_all(&work);
    report.moved_sessions = moved;
    report.created_projects = created;
    report.write = Some(stats);
    report.detail = format!("已将 {moved} 条会话挂到账号 …{} 名下（新建 {created} 个项目）", &to_uid[to_uid.len().saturating_sub(6)..]);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 与客户端同构的最小 schema（只含归属链相关的表与列）。
    fn fixture() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plain.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            r#"
            CREATE TABLE project (id INTEGER PRIMARY KEY AUTOINCREMENT, project_id TEXT, source TEXT, user_id TEXT,
                name TEXT, absolute_path TEXT, biz_project_id TEXT, created_at INTEGER, updated_at INTEGER, deleted_at INTEGER,
                work_mode TEXT, project_kind TEXT, remote_project_id TEXT);
            CREATE TABLE chat_session (id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT, project_id TEXT,
                created_at INTEGER, updated_at INTEGER, deleted_at INTEGER, session_type TEXT, session_title TEXT, context TEXT);
            CREATE TABLE session_project (id INTEGER PRIMARY KEY AUTOINCREMENT, project_id TEXT, session_id TEXT);
            CREATE TABLE snapshot (id INTEGER PRIMARY KEY AUTOINCREMENT, project_id TEXT, session_id TEXT, path TEXT);
            CREATE TABLE core_memory (id INTEGER PRIMARY KEY AUTOINCREMENT, project_id TEXT, body TEXT);
            INSERT INTO project (project_id, source, user_id, name, absolute_path, biz_project_id, work_mode, project_kind, deleted_at)
                VALUES ('pa1', 'native-ide', 'A', 'assistant', 'C:/home/.trae-cn/assistant', 'bz-a1', 'work', 'global_assistant', 0),
                       ('pa2', 'native-ide', 'A', 'ws', 'C:/work', 'bz-a2', NULL, 'workspace', 0),
                       ('pb1', 'native-ide', 'B', 'assistant', 'C:/home/.trae-cn/assistant', 'bz-b1', NULL, 'global_assistant', 0);
            INSERT INTO chat_session (session_id, project_id, deleted_at, context) VALUES
                ('s1', 'pa1', 0, '{"last_real_project_id":"pa1","x":1}'),
                ('s2', 'pa2', 0, NULL),
                ('s3', 'pb1', 0, NULL);
            INSERT INTO session_project (project_id, session_id) VALUES ('pa1','s1'), ('pa2','s2'), ('pb1','s3');
            INSERT INTO snapshot (project_id, session_id, path) VALUES ('pa1','s1','p'), ('pa2','s2','q');
            INSERT INTO core_memory (project_id, body) VALUES ('pa1','mem');
            "#,
        )
        .unwrap();
        (dir, path)
    }

    fn count(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn 同路径项目复用且关联表跟随而项目级记忆不动() {
        let (_d, path) = fixture();
        let conn = Connection::open(&path).unwrap();
        let (moved, created) = reassign_sessions(&conn, "A", "B").unwrap();
        assert_eq!((moved, created), (2, 1), "s1 复用 pb1，s2 为 C:/work 新建 B 的项目");
        let p_of = |sid: &str| -> String {
            conn.query_row("SELECT project_id FROM chat_session WHERE session_id=?", params![sid], |r| r.get(0)).unwrap()
        };
        assert_eq!(p_of("s1"), "pb1");
        assert_ne!(p_of("s2"), "pa2");
        let new_pid = p_of("s2");
        let (uid, wm, deleted): (String, Option<String>, Option<i64>) = conn
            .query_row("SELECT user_id, work_mode, deleted_at FROM project WHERE project_id=?", params![new_pid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        assert_eq!(uid, "B");
        assert_eq!(wm, None, "work_mode 不许照抄");
        assert_eq!(deleted, None);
        // 关联表跟随
        assert_eq!(count(&conn, "SELECT count(*) FROM session_project WHERE session_id='s1' AND project_id='pb1'"), 1);
        let sp2: i64 = conn
            .query_row("SELECT count(*) FROM session_project WHERE session_id='s2' AND project_id=?", params![new_pid], |r| r.get(0))
            .unwrap();
        assert_eq!(sp2, 1);
        assert_eq!(count(&conn, "SELECT count(*) FROM snapshot WHERE session_id='s1' AND project_id='pb1'"), 1);
        // context.last_real_project_id 改写
        let ctx: String = conn.query_row("SELECT context FROM chat_session WHERE session_id='s1'", [], |r| r.get(0)).unwrap();
        assert!(ctx.contains("\"last_real_project_id\":\"pb1\"") && ctx.contains("\"x\":1"));
        // 项目级记忆（无 session_id）不动；B 自己的会话不动
        assert_eq!(count(&conn, "SELECT count(*) FROM core_memory WHERE project_id='pa1'"), 1);
        assert_eq!(p_of("s3"), "pb1");
        // 切回去：A 的原项目还在，直接复用
        let (moved_back, created_back) = reassign_sessions(&conn, "B", "A").unwrap();
        assert_eq!((moved_back, created_back), (3, 0), "B 原有 s3 也一并挂到 A：跟随当前账号");
        assert_eq!(p_of("s1"), "pa1");
    }

    #[test]
    fn 同账号或空uid不做事() {
        let (_d, path) = fixture();
        let conn = Connection::open(&path).unwrap();
        assert_eq!(reassign_sessions(&conn, "A", "A").unwrap(), (0, 0));
        assert!(reassign_sessions(&conn, "", "B").is_err());
        assert_eq!(count(&conn, "SELECT count(*) FROM chat_session WHERE project_id='pa1'"), 1);
    }

    /// 真机端到端（步骤 2，只在临时副本上）：复制实时库 + WAL → A→B 迁移 → 重新解密核对
    /// 每个账号的会话数 → 再 B→A 迁回去核对恢复。全程不碰实时库。
    /// 运行：`cargo test --lib -- --ignored 本机Trae会话迁移临时副本端到端 --nocapture`
    #[test]
    #[ignore]
    fn 本机Trae会话迁移临时副本端到端() {
        let live = live_db().expect("本机没有 Trae 会话库");
        let key_hex = super::super::trae_key::resolve_key(&live).expect("拿不到密钥");
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("database.db");
        std::fs::copy(&live, &db).unwrap();
        let live_wal = live.with_file_name("database.db-wal");
        if live_wal.is_file() {
            std::fs::copy(&live_wal, dir.path().join("database.db-wal")).unwrap();
        }
        let a = "1241824878408939";
        let b = "498558650815546";
        let key = super::super::trae_db::hex_to_bytes(&key_hex).unwrap();

        let sessions_of = |uid: &str| -> i64 {
            let plain = dir.path().join("verify.db");
            let _ = std::fs::remove_file(&plain);
            s(decrypt_database(&db, &key, &plain)).unwrap();
            let conn = Connection::open(&plain).unwrap();
            conn.query_row(
                "SELECT count(*) FROM chat_session s JOIN project p ON p.project_id = s.project_id WHERE p.user_id=? AND s.deleted_at=0",
                params![uid],
                |r| r.get(0),
            )
            .unwrap()
        };
        let before = (sessions_of(a), sessions_of(b));
        eprintln!("[before] A={}:{} 条，B={}:{} 条", &a[a.len() - 6..], before.0, &b[b.len() - 6..], before.1);

        let t0 = std::time::Instant::now();
        let r1 = sync_on_switch(&db, &key_hex, a, b, &dir.path().join("backup1")).unwrap();
        eprintln!("[A→B] {} ms，moved={} created={} wal={} write={:?}", t0.elapsed().as_millis(), r1.moved_sessions, r1.created_projects, r1.merged_wal_frames, r1.write);
        assert_eq!(r1.moved_sessions as i64, before.0);
        let after = (sessions_of(a), sessions_of(b));
        eprintln!("[after A→B] A={} 条，B={} 条", after.0, after.1);
        assert_eq!(after.0, 0);
        assert_eq!(after.1, before.0 + before.1);

        let t1 = std::time::Instant::now();
        let r2 = sync_on_switch(&db, &key_hex, b, a, &dir.path().join("backup2")).unwrap();
        eprintln!("[B→A] {} ms，moved={} created={}（B 独有的工作区项目会在 A 名下新建）", t1.elapsed().as_millis(), r2.moved_sessions, r2.created_projects);
        assert_eq!(r2.moved_sessions as i64, before.0 + before.1);
        let restored = (sessions_of(a), sessions_of(b));
        eprintln!("[restored] A={} 条，B={} 条", restored.0, restored.1);
        assert_eq!(restored, (before.0 + before.1, 0));
        // 备份目录里保留了原库三件套
        assert!(dir.path().join("backup1").join("_old").join("database.db.old").is_file());
    }

    /// 真机诊断：账号池里 Trae 账号的凭据来源 / 设备号 / 客户端当前设备号是否一致。
    #[test]
    #[ignore]
    fn 本机Trae账号凭据与客户端设备号() {
        let store = crate::core::store::AccountStore::load().unwrap();
        let storage = std::fs::read_to_string(
            std::env::var("APPDATA").unwrap() + r"\Trae CN\User\globalStorage\storage.json",
        )
        .unwrap();
        let v: serde_json::Value = serde_json::from_str(&storage).unwrap();
        let cur_dev = v
            .as_object()
            .and_then(|o| o.keys().find(|k| k.starts_with("iCubeAuthInfo://icube-dc:")).cloned())
            .unwrap_or_default();
        eprintln!("[client] {cur_dev}");
        for a in store.list_of("trae") {
            let cred = store.credential("trae", &a.id).unwrap_or_default();
            eprintln!("[acct] {}", a.id);
            eprintln!("  label={}", a.label);
            eprintln!("  source={:?}", cred["cred_source"].as_str());
            eprintln!("  uid={:?}", cred["user_id"].as_str());
            eprintln!("  ide={:?}", cred["ide_user_id"].as_str());
            eprintln!("  dev={:?}", cred["login_device_id"].as_str());
            eprintln!("  pem={}", cred["device_private_key_pem"].as_str().is_some());
            eprintln!(
                "  matches_client={}",
                cur_dev.ends_with(cred["login_device_id"].as_str().unwrap_or("<none>"))
            );
        }
    }

    /// 真机诊断：当前登录账号 + 全量会话/项目状态（含 deleted_at / hidden_status / is_archived）。
    #[test]
    #[ignore]
    fn 本机Trae当前账号与会话状态() {
        if let Some((account, cred)) = crate::providers::trae::read_local_account() {
            eprintln!(
                "[login] id={} label={} uid={} token_len={}",
                account.id,
                account.label,
                cred["user_id"].as_str().unwrap_or(""),
                cred["access_token"].as_str().map(str::len).unwrap_or(0)
            );
        } else {
            eprintln!("[login] 读不到本机 Trae 登录态");
        }
        let db = live_db().expect("本机没有 Trae 会话库");
        let key_hex = super::super::trae_key::resolve_key(&db).expect("拿不到密钥");
        let key = s(super::super::trae_db::hex_to_bytes(&key_hex)).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("database.db");
        std::fs::copy(&db, &copy).unwrap();
        let wal = db.with_file_name("database.db-wal");
        if wal.is_file() {
            std::fs::copy(&wal, dir.path().join("database.db-wal")).unwrap();
        }
        let (_, plain, merged) = open_work_copy(&copy, &key, &dir.path().join("work")).unwrap();
        eprintln!("[wal] merged={merged}");
        let conn = Connection::open(&plain).unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT p.user_id, p.project_id, ifnull(p.project_kind,''), ifnull(CAST(p.deleted_at AS TEXT),'NULL'), \
                        ifnull(CAST(p.is_archived AS TEXT),'NULL'), ifnull(p.absolute_path,''), \
                        (SELECT count(*) FROM chat_session s WHERE s.project_id=p.project_id), \
                        (SELECT count(*) FROM chat_session s WHERE s.project_id=p.project_id AND s.deleted_at=0) \
                 FROM project p ORDER BY 1,4",
            )
            .unwrap();
        let rows: Vec<(String, String, String, String, String, String, i64, i64)> = stmt
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for (uid, pid, kind, del, arch, path, all, alive) in &rows {
            let short = if path.len() > 48 { &path[path.len() - 48..] } else { path.as_str() };
            eprintln!("[project] uid=…{} {pid} kind={kind} del={del} archived={arch} all={all} alive={alive} …{short}",
                &uid[uid.len().saturating_sub(6)..]);
        }
        let mut stmt = conn
            .prepare("SELECT p.user_id, s.hidden_status, s.session_type, count(*) FROM chat_session s JOIN project p ON p.project_id=s.project_id WHERE s.deleted_at=0 GROUP BY 1,2,3")
            .unwrap();        let g: Vec<(String, Option<String>, Option<String>, i64)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for (uid, hidden, ty, n) in &g {
            eprintln!("[alive sessions] uid=…{} hidden={:?} type={:?} n={n}", &uid[uid.len().saturating_sub(6)..], hidden, ty);
        }
        if table_exists(&conn, "uid_fusion_mapping") {
            let mut stmt = conn
                .prepare("SELECT ifnull(old_user_id,''), ifnull(new_user_id,''), ifnull(business_uid,''), ifnull(CAST(business_status AS TEXT),'') FROM uid_fusion_mapping")
                .unwrap();
            let rows: Vec<(String, String, String, String)> = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            for (old, new, biz, st) in rows {
                eprintln!("[fusion] old={old} new={new} business={biz} status={st}");
            }
        } else {
            eprintln!("[fusion] 无 uid_fusion_mapping 表");
        }
        for biz in ["59804565116907", "168680521850617"] {
            eprintln!("[lookup] business={biz} -> ide={:?}", lookup_ide_uid(biz));
        }
    }

    /// 真机只读：本机各客户端「当前登录」的账号（决定「从本机导入」能立刻补回哪些）。
    #[test]
    #[ignore]
    fn 本机各平台当前登录账号() {
        if let Some((account, cred)) = crate::providers::trae::read_local_account() {
            eprintln!(
                "[local] trae      {} | {} | uid={}",
                account.id,
                account.label,
                cred["user_id"].as_str().unwrap_or("")
            );
        } else {
            eprintln!("[local] trae      -");
        }
        if let Some((account, _)) = crate::core::client_switch::workbuddy_client_login() {
            eprintln!("[local] workbuddy {} | {}", account.id, account.label);
        } else {
            eprintln!("[local] workbuddy -");
        }
        if let Some((account, _)) = crate::core::client_switch::qoder_client_login() {
            eprintln!("[local] qoder     {} | {}", account.id, account.label);
        } else {
            eprintln!("[local] qoder     -");
        }
        for (name, value) in [
            ("zcode", crate::providers::zcode::local_login()),
            ("codearts", crate::providers::codearts::local_login()),
        ] {
            match value {
                Ok(Some((id, label))) => eprintln!("[local] {name} {id} | {label}"),
                _ => eprintln!("[local] {name} -"),
            }
        }
    }

    /// 真机只读：把实时库解密到临时目录，打印与归属相关的表结构与计数（不打印会话内容）。
    #[test]
    #[ignore]
    fn 本机Trae会话库结构诊断() {
        let db = live_db().expect("本机没有 Trae 会话库");
        let key_hex = super::super::trae_key::resolve_key(&db).expect("拿不到密钥");
        let key = super::super::trae_db::hex_to_bytes(&key_hex).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("database.db");
        std::fs::copy(&db, &copy).unwrap();
        let wal = db.with_file_name("database.db-wal");
        if wal.is_file() {
            std::fs::copy(&wal, dir.path().join("database.db-wal")).unwrap();
        }
        let (_, plain, _) = open_work_copy(&copy, &key, &dir.path().join("work")).unwrap();
        let conn = Connection::open(&plain).unwrap();
        for table in ["project", "chat_session", "session_project", "chat_turn", "agent_run"] {
            let mut stmt = conn.prepare(&format!("PRAGMA table_info(\"{table}\")")).unwrap();
            let cols: Vec<String> = stmt.query_map([], |r| r.get(1)).unwrap().collect::<Result<_, _>>().unwrap();
            eprintln!("[cols] {table}: {}", cols.join(", "));
        }
        let pid_tables = tables_with_column(&conn, "project_id").unwrap();
        eprintln!("[tables with project_id] {:?}", pid_tables);
        let mut stmt = conn
            .prepare("SELECT project_id, user_id, project_kind, work_mode, workspace_type, ifnull(absolute_path,''), ifnull(deleted_at,0) FROM project ORDER BY user_id, absolute_path")
            .unwrap();
        let rows: Vec<(String, String, String, Option<String>, String, String, i64)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for (pid, uid, kind, wm, wt, path, deleted) in &rows {
            let n: i64 = conn.query_row("SELECT count(*) FROM chat_session WHERE project_id=?", params![pid], |r| r.get(0)).unwrap();
            let short = if path.len() > 60 { &path[path.len() - 60..] } else { path.as_str() };
            eprintln!("[project] uid=…{} kind={kind} work_mode={:?} ws={wt} sessions={n} deleted={deleted} path=…{short}", &uid[uid.len().saturating_sub(6)..], wm);
        }
        let mut stmt = conn
            .prepare("SELECT s.session_id, ifnull(s.session_type,''), ifnull(s.work_mode,''), s.deleted_at, ifnull(s.context,'') FROM chat_session s JOIN project p ON p.project_id=s.project_id WHERE p.user_id=? ORDER BY s.updated_at DESC")
            .unwrap();
        let a = "1241824878408939";
        let sessions: Vec<(String, String, String, i64, String)> = stmt
            .query_map(params![a], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for (sid, ty, wm, del, ctx) in &sessions {
            let sp: i64 = conn.query_row("SELECT count(*) FROM session_project WHERE session_id=?", params![sid], |r| r.get(0)).unwrap();
            let turns: i64 = conn.query_row("SELECT count(*) FROM chat_turn WHERE session_id=?", params![sid], |r| r.get(0)).unwrap();
            let keys: Vec<String> = serde_json::from_str::<serde_json::Value>(ctx)
                .ok()
                .and_then(|v| v.as_object().map(|o| o.keys().cloned().collect()))
                .unwrap_or_default();
            eprintln!("[session A] {sid} type={ty} work_mode={wm} deleted={del} session_project={sp} turns={turns} ctx_keys={keys:?}");
        }
    }
}
