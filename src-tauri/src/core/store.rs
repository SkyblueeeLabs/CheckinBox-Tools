//! 账号池持久化。
//!
//! 凭据（access token / refresh token 等）经平台加密后端（`platform::crypto`，
//! Windows DPAPI / macOS Keychain）加密后 base64 存盘，明文只存在于内存。账号索引信息（昵称、来源、时间）明文存，方便 UI 直接读。

use anyhow::{anyhow, Result};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::platform::crypto;
use super::paths::{accounts_file, atomic_write};
use super::provider::Account;

/// 单条账号记录。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredAccount {
    pub account: Account,
    /// 平台加密后的密文（base64）
    pub credential: String,
}

/// 账号池文件结构。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountStore {
    #[serde(default)]
    pub accounts: BTreeMap<String, StoredAccount>,
    /// `true` = **未绑定磁盘**：`save()` 不落盘。
    ///
    /// 只有 `load()` / `load_from()` 出来的实例才是落盘的；`default()`（测试、解析失败兜底）
    /// 一律分离 —— 否则单测里 `upsert()` 会写到**真实** `accounts.json`，把用户账号池覆盖掉
    ///（2026-12-02 真实事故：一条单测把 14 个账号冲成 1 条）。
    #[serde(skip)]
    detached: bool,
    /// Trae 身份迁移产生的旧 id → 新 id 映射（不落盘，供备注对照表跟随改名）
    #[serde(skip)]
    pub(crate) migrated_ids: Vec<(String, String)>,
}

impl Default for AccountStore {
    fn default() -> Self {
        Self {
            accounts: BTreeMap::new(),
            detached: true,
            migrated_ids: Vec::new(),
        }
    }
}

impl AccountStore {
    /// 账号键：`provider:id`
    pub fn key(provider: &str, id: &str) -> String {
        format!("{provider}:{id}")
    }

    /// 从磁盘加载；文件不存在时返回空账号池。
    pub fn load() -> Result<Self> {
        let mut store = Self::load_from(&accounts_file())?;
        // Trae 身份迁移换了账号 id：备注对照表跟着改键，避免备注变成孤儿
        if !store.migrated_ids.is_empty() {
            let mut remarks = crate::core::remark_store::RemarkStore::load();
            for (old_id, new_id) in std::mem::take(&mut store.migrated_ids) {
                let _ = remarks.rename("trae", &old_id, &new_id);
            }
        }
        Ok(store)
    }

    /// 解析失败时先把原文件改名为 `accounts.json.corrupt-<时间戳>` 再报错：
    /// 调用方会以空池继续运行，后续任意一次保存都会重写 accounts.json ——
    /// 不备份就等于把用户账号静默删掉。
    fn load_from(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default().attached());
        }
        let raw = std::fs::read_to_string(path)?;
        if raw.trim().is_empty() {
            return Ok(Self::default().attached());
        }
        match serde_json::from_str::<AccountStore>(&raw) {
            Ok(mut store) => {
                store.detached = false;
                // 历史数据修复：Trae 账号身份键统一到 IDE uid（见 `migrate_trae_identity`）。
                // 迁移会重写整池，先在旁边留一份带时间戳的快照，出问题能直接对回去。
                if store.migrate_trae_identity() {
                    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
                    let snap = PathBuf::from(format!("{}.pre-migrate-{stamp}", path.display()));
                    let _ = std::fs::copy(path, snap);
                    let _ = store.save_to(path);
                }
                Ok(store)
            }
            Err(err) => {
                let backup = backup_corrupt(path);
                Err(anyhow!(
                    "账号池文件解析失败：{err}{}",
                    match backup {
                        Some(b) => format!("；原文件已备份到 {}", b.display()),
                        None => "；备份原文件失败，请先手动复制 accounts.json".to_string(),
                    }
                ))
            }
        }
    }

    /// 原子写盘。
    pub fn save(&self) -> Result<()> {
        if self.detached {
            return Ok(());
        }
        self.save_to(&accounts_file())
    }

    /// 标记为「已绑定磁盘」（只有 `load_from` 该调用）。
    fn attached(mut self) -> Self {
        self.detached = false;
        self
    }

    fn save_to(&self, path: &Path) -> Result<()> {
        // 覆盖前留一版上一代内容（`accounts.json.bak`）：误写、迁移出错时可直接还原。
        // 账号池只有十几 KB，这个代价可以忽略。
        if path.is_file() && std::fs::metadata(path).map(|m| m.len() > 0).unwrap_or(false) {
            let bak = PathBuf::from(format!("{}.bak", path.display()));
            let _ = std::fs::copy(path, bak);
        }
        let text = serde_json::to_string_pretty(self)?;
        atomic_write(path, text.as_bytes())
    }

    /// 列出全部账号（按 provider、创建时间排序）。
    pub fn list(&self) -> Vec<Account> {
        let mut list: Vec<Account> = self.accounts.values().map(|s| s.account.clone()).collect();
        list.sort_by(|a, b| {
            a.provider
                .cmp(&b.provider)
                .then(a.created_at.cmp(&b.created_at))
        });
        list
    }

    /// 列出某平台的账号。
    pub fn list_of(&self, provider: &str) -> Vec<Account> {
        self.list()
            .into_iter()
            .filter(|a| a.provider == provider)
            .collect()
    }

    /// 取某账号的凭据明文。
    pub fn credential(&self, provider: &str, id: &str) -> Result<Value> {
        let key = Self::key(provider, id);
        let entry = self
            .accounts
            .get(&key)
            .ok_or_else(|| anyhow!("账号不存在：{key}"))?;
        let cipher = BASE64
            .decode(entry.credential.as_bytes())
            .map_err(|e| anyhow!("凭据密文格式错误：{e}"))?;
        let plain = crypto::unprotect(&cipher)?;
        serde_json::from_slice(&plain).map_err(|e| anyhow!("凭据解析失败：{e}"))
    }

    /// 写入（或覆盖）一个账号。
    ///
    /// Trae 特殊处理：同一账号（同业务 uid / 同 IDE uid）**必须覆盖原条目**，不能再插一条。
    /// 授权时若本地库拿不到 `uid_fusion_mapping`，`ide_user_id` 会为空、算出的 id 与历史条目不同，
    /// 直接插入就会变成「同一账号两条」。这里按凭据身份先找现有条目，找到就沿用它的 id。
    pub fn upsert(&mut self, account: Account, cred: &Value) -> Result<()> {
        let mut account = account;
        if account.provider == "trae" {
            if let Some(existing_id) = self.find_trae_same_identity(&account.id, cred) {
                account.id = existing_id;
            }
        }
        let key = Self::key(&account.provider, &account.id);
        let incoming_oauth = cred_is_oauth(cred);

        // 「本机导入」只是客户端当前登录态的快照（往往没有 refresh token），
        // 拿它覆盖已有的浏览器授权凭据会**丢掉可续期材料**，账号从此不能换号。
        // 反向覆盖是允许的：授权来的凭据更完整。
        if !incoming_oauth {
            if let Some(existing) = self.accounts.get(&key) {
                if stored_is_oauth(&existing.credential) {
                    // 只更新展示信息（昵称 / 来源），凭据保持原样
                    let mut updated = existing.clone();
                    updated.account = account;
                    self.accounts.insert(key, updated);
                    return self.save();
                }
            }
        }

        let plain = serde_json::to_vec(cred)?;
        let cipher = crypto::protect(&plain)?;
        self.accounts.insert(
            key,
            StoredAccount {
                account,
                credential: BASE64.encode(cipher),
            },
        );
        self.save()
    }

    /// 在池里找与 `cred` 属于同一 Trae 账号的现有条目（按 IDE uid 或业务 uid 比对）。
    fn find_trae_same_identity(&self, self_id: &str, cred: &Value) -> Option<String> {
        let uid = crate::providers::trae::credential_uid(cred);
        let business = cred["user_id"].as_str().unwrap_or("").trim();
        if uid.is_empty() && business.is_empty() {
            return None;
        }
        for entry in self.accounts.values() {
            if entry.account.provider != "trae" || entry.account.id == self_id {
                continue;
            }
            let Ok(other) = self.credential("trae", &entry.account.id) else { continue };
            let same_uid = !uid.is_empty() && crate::providers::trae::credential_uid(&other) == uid;
            let same_business = !business.is_empty()
                && other["user_id"].as_str().map(str::trim) == Some(business);
            if same_uid || same_business {
                return Some(entry.account.id.clone());
            }
        }
        None
    }

    #[allow(dead_code)] // 多账号 UI 的「改备注」会用到
    /// 仅更新账号元信息（不碰凭据）。
    pub fn touch(&mut self, account: Account) -> Result<()> {
        let key = Self::key(&account.provider, &account.id);
        if let Some(entry) = self.accounts.get_mut(&key) {
            entry.account = account;
            self.save()?;
        }
        Ok(())
    }

    /// 删除账号。
    pub fn remove(&mut self, provider: &str, id: &str) -> Result<bool> {
        let key = Self::key(provider, id);
        let removed = self.accounts.remove(&key).is_some();
        if removed {
            self.save()?;
        }
        Ok(removed)
    }

    pub fn contains(&self, provider: &str, id: &str) -> bool {
        self.accounts.contains_key(&Self::key(provider, id))
    }

    /// 一次性迁移：把 Trae 账号的身份键从「业务 uid」改成「IDE uid」。
    ///
    /// Trae 做过 uid 融合：OAuth 返回业务 uid、客户端登录态与 `project.user_id` 用旧 IDE uid。
    /// 早期授权把业务 uid 当身份，于是同一个账号在池里出现两条（导入一条 + 授权一条），
    /// 且「客户端当前登录账号」与池内 id 对不上（提示不在账号池）。
    /// 这里按 `ide_user_id` 重算 id：目标不存在就改名，已存在就合并（**优先保留可切号的 oauth 凭据**）。
    pub(crate) fn migrate_trae_identity(&mut self) -> bool {
        let keys: Vec<String> = self
            .accounts
            .keys()
            .filter(|k| k.starts_with("trae:"))
            .cloned()
            .collect();
        let mut changed = false;
        for key in keys {
            let Some(mut entry) = self.accounts.get(&key).cloned() else { continue };
            let Ok(mut cred) = self.credential("trae", &entry.account.id) else { continue };
            // 早期授权没存 `ide_user_id`：用本地库的 `uid_fusion_mapping` 补上（顺带写回凭据，
            // 之后切号就不用再查了）。查不到就维持原状，下次启动再试。
            if cred["ide_user_id"].as_str().map(str::trim).map_or(true, str::is_empty) {
                if let Some(business) = cred["user_id"].as_str().filter(|s| !s.is_empty()) {
                    if let Some(ide) = crate::core::trae_session::lookup_ide_uid(business) {
                        cred["ide_user_id"] = serde_json::json!(ide);
                        if let Ok(plain) = serde_json::to_vec(&cred) {
                            if let Ok(cipher) = crypto::protect(&plain) {
                                entry.credential = BASE64.encode(cipher);
                                changed = true;
                            }
                        }
                    }
                }
            }
            let uid = crate::providers::trae::credential_uid(&cred);
            if uid.is_empty() {
                if changed {
                    self.accounts.insert(key, entry);
                }
                continue;
            }
            let want = crate::providers::trae::pool_id_for_uid(uid);
            if want == entry.account.id {
                if changed {
                    self.accounts.insert(key, entry);
                }
                continue;
            }
            let target_key = Self::key("trae", &want);
            self.migrated_ids.push((entry.account.id.clone(), want.clone()));
            match self.accounts.get(&target_key) {
                Some(existing) => {
                    let new_is_oauth = cred_is_oauth(&cred);
                    let old_is_oauth = stored_is_oauth(&existing.credential);
                    let keep_new = if new_is_oauth == old_is_oauth {
                        entry.account.created_at > existing.account.created_at
                    } else {
                        new_is_oauth
                    };
                    if keep_new {
                        let mut account = entry.account.clone();
                        account.id = want.clone();
                        self.accounts.insert(
                            target_key,
                            StoredAccount { account, credential: entry.credential.clone() },
                        );
                    }
                    self.accounts.remove(&key);
                    changed = true;
                }
                None => {
                    let mut stored = entry.clone();
                    stored.account.id = want.clone();
                    self.accounts.remove(&key);
                    self.accounts.insert(target_key, stored);
                    changed = true;
                }
            }
        }
        changed
    }
}

/// 凭据密文是否来自浏览器授权（可切号）。
fn stored_is_oauth(credential_b64: &str) -> bool {
    let Ok(cipher) = BASE64.decode(credential_b64.as_bytes()) else { return false };
    let Ok(plain) = crypto::unprotect(&cipher) else { return false };
    let Ok(value) = serde_json::from_slice::<Value>(&plain) else { return false };
    cred_is_oauth(&value)
}

fn cred_is_oauth(cred: &Value) -> bool {
    cred["cred_source"].as_str() == Some("oauth")
}

/// 把解析失败的账号池文件改名留档，成功时返回备份路径。
fn backup_corrupt(path: &Path) -> Option<PathBuf> {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let base = path.display();
    let mut target = PathBuf::from(format!("{base}.corrupt-{stamp}"));
    let mut seq = 1;
    while target.exists() {
        target = PathBuf::from(format!("{base}.corrupt-{stamp}-{seq}"));
        seq += 1;
    }
    std::fs::rename(path, &target).ok().map(|_| target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_file(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "checkinbox-store-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("accounts.json")
    }

    #[test]
    fn 损坏的账号池会先备份再报错() {
        let path = temp_file("corrupt");
        std::fs::write(&path, b"{ this is not json").unwrap();

        let err = AccountStore::load_from(&path).unwrap_err().to_string();

        assert!(err.contains("解析失败"), "错误文案应说明解析失败：{err}");
        assert!(!path.exists(), "原文件应被移走，避免后续保存覆盖");
        let dir = path.parent().unwrap();
        let backups: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("accounts.json.corrupt-")
            })
            .collect();
        assert_eq!(backups.len(), 1, "应留一份损坏文件备份");
        assert_eq!(
            std::fs::read(backups[0].path()).unwrap(),
            b"{ this is not json"
        );
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn 正常账号池能原样读回() {
        let path = temp_file("roundtrip");
        let mut store = AccountStore::default();
        store.accounts.insert(
            AccountStore::key("minimax", "u1"),
            StoredAccount {
                account: Account {
                    id: "u1".into(),
                    provider: "minimax".into(),
                    label: "测试账号".into(),
                    created_at: 1,
                    last_used: None,
                    origin: "测试".into(),
                },
                credential: "AAAA".into(),
            },
        );
        std::fs::write(&path, serde_json::to_string_pretty(&store).unwrap()).unwrap();

        let loaded = AccountStore::load_from(&path).unwrap();

        assert_eq!(loaded.accounts.len(), 1);
        assert_eq!(loaded.accounts["minimax:u1"].account.label, "测试账号");
        assert!(path.exists(), "正常读取不应移动文件");
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn Trae账号按IDE_uid合并并优先保留oauth凭据() {
        let path = temp_file("trae-migrate");
        let business = "168680521850617";
        let ide = "498558650815546";
        let biz_id = crate::providers::trae::pool_id_for_uid(business);
        let ide_id = crate::providers::trae::pool_id_for_uid(ide);
        assert_ne!(biz_id, ide_id);

        let mk = |id: &str, uid: &str, ide_uid: &str, source: &str, created: i64| StoredAccount {
            account: Account {
                id: id.into(),
                provider: "trae".into(),
                label: format!("{source}-{uid}"),
                created_at: created,
                last_used: None,
                origin: "测试".into(),
            },
            credential: BASE64.encode(
                crypto::protect(
                    &serde_json::to_vec(&serde_json::json!({
                        "user_id": uid, "ide_user_id": ide_uid, "cred_source": source,
                    }))
                    .unwrap(),
                )
                .unwrap(),
            ),
        };
        let mut store = AccountStore::default();
        // 导入条目（IDE uid 当身份，较早）+ 授权条目（业务 uid 当身份，较晚）
        store.accounts.insert(
            AccountStore::key("trae", &ide_id),
            mk(&ide_id, ide, "", "client_import", 100),
        );
        store.accounts.insert(
            AccountStore::key("trae", &biz_id),
            mk(&biz_id, business, ide, "oauth", 200),
        );
        std::fs::write(&path, serde_json::to_string_pretty(&store).unwrap()).unwrap();

        let loaded = AccountStore::load_from(&path).unwrap();

        assert_eq!(loaded.accounts.len(), 1, "同一账号只应保留一条");
        let entry = &loaded.accounts[&AccountStore::key("trae", &ide_id)];
        assert_eq!(entry.account.id, ide_id);
        let cred = loaded.credential("trae", &ide_id).unwrap();
        assert_eq!(cred["cred_source"], "oauth", "应保留可切号的授权凭据");
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn 分离账号池的写入不落盘() {
        // 回归：单测里 upsert() 绝不能写到真实 accounts.json
        let real = accounts_file();
        let before = std::fs::read(&real).ok();
        let mut store = AccountStore::default();
        store
            .upsert(
                Account {
                    id: "u-test".into(),
                    provider: "trae".into(),
                    label: "测试".into(),
                    created_at: 1,
                    last_used: None,
                    origin: "测试".into(),
                },
                &serde_json::json!({"user_id": "u-test"}),
            )
            .unwrap();
        assert_eq!(store.accounts.len(), 1, "内存里应写入");
        assert_eq!(std::fs::read(&real).ok(), before, "真实账号池不允许被测试改写");
    }

    #[test]
    fn Trae重新授权覆盖原条目而不是新增() {
        let path = temp_file("trae-reauth");
        let business = "168680521850617";
        let ide = "498558650815546";
        let biz_id = crate::providers::trae::pool_id_for_uid(business);
        let ide_id = crate::providers::trae::pool_id_for_uid(ide);

        let mut store = AccountStore::default();
        let account = |id: &str, label: &str| Account {
            id: id.into(),
            provider: "trae".into(),
            label: label.into(),
            created_at: 1,
            last_used: None,
            origin: "浏览器授权".into(),
        };
        // 第一次授权（当时拿不到 ide_user_id）→ 身份按业务 uid
        store
            .upsert(account(&biz_id, "旧授权"), &serde_json::json!({"user_id": business, "cred_source": "oauth"}))
            .unwrap();
        // 重新授权（这次带上了 ide_user_id）→ 必须覆盖上面那条，而不是新增
        store
            .upsert(
                account(&ide_id, "新授权"),
                &serde_json::json!({"user_id": business, "ide_user_id": ide, "cred_source": "oauth"}),
            )
            .unwrap();

        assert_eq!(store.accounts.len(), 1, "同一账号重新授权不应出现两条");
        let entry = &store.accounts[&AccountStore::key("trae", &biz_id)];
        assert_eq!(entry.account.label, "新授权");
        let cred = store.credential("trae", &biz_id).unwrap();
        assert_eq!(cred["ide_user_id"], ide);
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }
}
