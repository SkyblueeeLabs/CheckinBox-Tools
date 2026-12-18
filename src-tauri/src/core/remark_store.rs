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
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::paths::{atomic_write, data_dir};

/// 备注与账号昵称谁做主显示。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RemarkPrimary {
    Label,
    Remark,
}

impl Default for RemarkPrimary {
    fn default() -> Self {
        Self::Label
    }
}

/// 给前端展示的备注（文本 + 主显示选择）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemarkEntry {
    pub text: String,
    #[serde(default)]
    pub primary: RemarkPrimary,
}

/// 备注对照表。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemarkStore {
    /// key = `provider:id`，value = 用户备注
    #[serde(default)]
    pub entries: BTreeMap<String, String>,
    /// 主显示为备注的账号 key 集合（缺省 = 账号昵称主显示）
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub remark_primary: BTreeSet<String>,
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
    pub fn get(&self, provider: &str, id: &str) -> Option<RemarkEntry> {
        let k = key(provider, id);
        let text = self.entries.get(&k)?.trim().to_string();
        if text.is_empty() {
            return None;
        }
        let primary = if self.remark_primary.contains(&k) {
            RemarkPrimary::Remark
        } else {
            RemarkPrimary::Label
        };
        Some(RemarkEntry { text, primary })
    }

    /// 设置 / 清除备注（空串 = 删除该条并重置主显示）。
    pub fn set(
        &mut self,
        provider: &str,
        id: &str,
        remark: &str,
        primary: RemarkPrimary,
    ) -> Result<()> {
        let k = key(provider, id);
        let trimmed = remark.trim();
        if trimmed.is_empty() {
            self.entries.remove(&k);
            self.remark_primary.remove(&k);
        } else {
            self.entries.insert(k.clone(), trimmed.to_string());
            if primary == RemarkPrimary::Remark {
                self.remark_primary.insert(k);
            } else {
                self.remark_primary.remove(&k);
            }
        }
        self.save()
    }

    /// 删除账号时清理备注。
    pub fn remove(&mut self, provider: &str, id: &str) -> Result<()> {
        let k = key(provider, id);
        let removed_entry = self.entries.remove(&k).is_some();
        let removed_primary = self.remark_primary.remove(&k);
        if removed_entry || removed_primary {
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
        let old_primary = self.remark_primary.remove(&old_key);
        let Some(remark) = self.entries.remove(&old_key) else {
            if old_primary {
                self.save()?;
            }
            return Ok(());
        };
        if !self.entries.contains_key(&new_key) {
            self.entries.insert(new_key.clone(), remark);
            if old_primary {
                self.remark_primary.insert(new_key);
            }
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

        store
            .set("workbuddy", "u1", "  工作号  ", RemarkPrimary::Remark)
            .unwrap();
        let got = store.get("workbuddy", "u1").unwrap();
        assert_eq!(got.text, "工作号");
        assert_eq!(got.primary, RemarkPrimary::Remark);
        assert!(store.get("minimax", "u1").is_none(), "provider 必须区分");

        let reloaded = RemarkStore::load_from(&path);
        let got = reloaded.get("workbuddy", "u1").unwrap();
        assert_eq!(got.text, "工作号");
        assert_eq!(got.primary, RemarkPrimary::Remark);

        // 改回账号昵称主显示
        store
            .set("workbuddy", "u1", "工作号", RemarkPrimary::Label)
            .unwrap();
        assert_eq!(
            RemarkStore::load_from(&path).get("workbuddy", "u1").unwrap().primary,
            RemarkPrimary::Label
        );

        // 清空备注同时重置主显示
        store
            .set("workbuddy", "u1", "   ", RemarkPrimary::Remark)
            .unwrap();
        assert!(store.get("workbuddy", "u1").is_none());
        let cleared = RemarkStore::load_from(&path);
        assert!(cleared.entries.is_empty());
        assert!(cleared.remark_primary.is_empty());
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn 旧格式文件没有主显示字段时默认账号昵称主显示() {
        let path = temp_file("legacy");
        std::fs::write(&path, r#"{"entries":{"minimax:u1":"主号"}}"#).unwrap();
        let store = RemarkStore::load_from(&path);
        let got = store.get("minimax", "u1").unwrap();
        assert_eq!(got.text, "主号");
        assert_eq!(got.primary, RemarkPrimary::Label);
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn 损坏文件当作空表且不影响后续保存() {
        let path = temp_file("corrupt");
        std::fs::write(&path, b"{ not json").unwrap();
        let mut store = RemarkStore::load_from(&path);
        assert!(store.entries.is_empty());
        store
            .set("minimax", "u1", "主号", RemarkPrimary::Label)
            .unwrap();
        assert_eq!(
            RemarkStore::load_from(&path).get("minimax", "u1").unwrap().text,
            "主号"
        );
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn 改名与删除同步维护对照表() {
        let path = temp_file("rename");
        let mut store = RemarkStore::load_from(&path);
        store
            .set("trae", "old", "主号", RemarkPrimary::Remark)
            .unwrap();
        store.rename("trae", "old", "new").unwrap();
        assert!(store.get("trae", "old").is_none());
        let got = store.get("trae", "new").unwrap();
        assert_eq!(got.text, "主号");
        assert_eq!(got.primary, RemarkPrimary::Remark);

        // 目标已有备注时保留目标备注及其主显示偏好
        store
            .set("trae", "old2", "旧备注", RemarkPrimary::Remark)
            .unwrap();
        store
            .set("trae", "new2", "已有备注", RemarkPrimary::Label)
            .unwrap();
        store.rename("trae", "old2", "new2").unwrap();
        let got = store.get("trae", "new2").unwrap();
        assert_eq!(got.text, "已有备注");
        assert_eq!(got.primary, RemarkPrimary::Label);

        store.remove("trae", "new").unwrap();
        assert!(store.get("trae", "new").is_none());
        assert!(!store.remark_primary.contains(&key("trae", "new")));
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }
}
