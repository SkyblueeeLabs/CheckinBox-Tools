//! 账号备注对照表。
//!
//! 备注独立存盘（`remarks.json`），不写进账号池 `accounts.json`：
//!   - 恢复账号池备份、重新导入、换号覆盖都不会冲掉备注；
//!   - 文件缺失或损坏只当空表处理，不影响账号主流程；
//!   - 账号删除 / Trae 身份迁移时由调用方同步清理或改名，避免残留。
//!
//! ```text
//! %APPDATA%\CheckinBox\remarks.json
//! { "entries": { "workbuddy:5a90692d-...": "工作号" } }
//! ```

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::paths::{atomic_write, data_dir};

/// 备注对照表。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RemarkStore {
    /// key = `provider:id`，value = 用户备注
    #[serde(default)]
    pub entries: BTreeMap<String, String>,
    /// 落盘路径；`None` 表示内存模式（`save()` 不写盘，测试用）。
    #[serde(skip)]
    path: Option<PathBuf>,
}

fn remark_file() -> PathBuf {
    data_dir().join("remarks.json")
}

fn key(provider: &str, id: &str) -> String {
    format!("{provider}:{id}")
}

impl RemarkStore {
    /// 从磁盘加载；文件不存在或损坏都返回空表（备注是纯增强，绝不影响主流程）。
    pub fn load() -> Self {
        Self::load_from(&remark_file())
    }

    fn load_from(path: &Path) -> Self {
        let mut store = std::fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .unwrap_or_default();
        store.path = Some(path.to_path_buf());
        store
    }

    /// 原子写盘。
    pub fn save(&self) -> Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let text = serde_json::to_string_pretty(self)?;
        atomic_write(path, text.as_bytes())
    }

    /// 读一个账号的备注。
    pub fn get(&self, provider: &str, id: &str) -> Option<String> {
        self.entries
            .get(&key(provider, id))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    /// 设置 / 清除备注（空串 = 删除该条）。
    pub fn set(&mut self, provider: &str, id: &str, remark: &str) -> Result<()> {
        let k = key(provider, id);
        let trimmed = remark.trim();
        if trimmed.is_empty() {
            self.entries.remove(&k);
        } else {
            self.entries.insert(k, trimmed.to_string());
        }
        self.save()
    }

    /// 删除账号时清理备注。
    pub fn remove(&mut self, provider: &str, id: &str) -> Result<()> {
        if self.entries.remove(&key(provider, id)).is_some() {
            self.save()?;
        }
        Ok(())
    }

    /// 账号身份键变化（Trae 历史迁移）时把备注挪到新键；目标已有备注时不覆盖。
    pub fn rename(&mut self, provider: &str, old_id: &str, new_id: &str) -> Result<()> {
        if old_id == new_id {
            return Ok(());
        }
        let old_key = key(provider, old_id);
        let new_key = key(provider, new_id);
        let Some(remark) = self.entries.remove(&old_key) else {
            return Ok(());
        };
        if !self.entries.contains_key(&new_key) {
            self.entries.insert(new_key, remark);
        }
        self.save()
    }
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
            "checkinbox-remark-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("remarks.json")
    }

    #[test]
    fn 备注可保存读取清除并落盘() {
        let path = temp_file("roundtrip");
        let mut store = RemarkStore::load_from(&path);
        assert!(store.get("workbuddy", "u1").is_none());

        store.set("workbuddy", "u1", "  工作号  ").unwrap();
        assert_eq!(store.get("workbuddy", "u1").as_deref(), Some("工作号"));
        assert!(store.get("minimax", "u1").is_none(), "provider 必须区分");

        let reloaded = RemarkStore::load_from(&path);
        assert_eq!(reloaded.get("workbuddy", "u1").as_deref(), Some("工作号"));

        store.set("workbuddy", "u1", "   ").unwrap();
        assert!(store.get("workbuddy", "u1").is_none());
        assert!(RemarkStore::load_from(&path).entries.is_empty());
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn 损坏文件当作空表且不影响后续保存() {
        let path = temp_file("corrupt");
        std::fs::write(&path, b"{ not json").unwrap();
        let mut store = RemarkStore::load_from(&path);
        assert!(store.entries.is_empty());
        store.set("minimax", "u1", "主号").unwrap();
        assert_eq!(
            RemarkStore::load_from(&path).get("minimax", "u1").as_deref(),
            Some("主号")
        );
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn 改名与删除同步维护对照表() {
        let path = temp_file("rename");
        let mut store = RemarkStore::load_from(&path);
        store.set("trae", "old", "主号").unwrap();
        store.rename("trae", "old", "new").unwrap();
        assert!(store.get("trae", "old").is_none());
        assert_eq!(store.get("trae", "new").as_deref(), Some("主号"));

        // 目标已有备注时保留目标备注
        store.set("trae", "old2", "旧备注").unwrap();
        store.set("trae", "new2", "已有备注").unwrap();
        store.rename("trae", "old2", "new2").unwrap();
        assert_eq!(store.get("trae", "new2").as_deref(), Some("已有备注"));

        store.remove("trae", "new").unwrap();
        assert!(store.get("trae", "new").is_none());
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }
}
