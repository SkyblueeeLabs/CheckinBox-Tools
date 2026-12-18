//! 账号备注对照表（定制版功能）。
//!
//! 备注**独立存盘**，不写进账号池（`accounts.json`）：
//!
//! ```text
//! %APPDATA%\CheckinBox\memos.json
//! { "workbuddy:5a90692d-...": "工作号", "minimax:24mDdBM...": "小号" }
//! ```
//!
//! 这样备注与账号池的导入/导出/换号捕获完全解耦：
//!   - 账号池被恢复备份、重新导入、换号覆盖，都不会冲掉备注；
//!   - 备注只按 `provider:id` 对照，账号还在就对得上；
//!   - 不再改动核心 `Account` 结构（`memo` 字段已移除）。

use anyhow::Result;
use std::collections::BTreeMap;
use std::path::PathBuf;

use super::paths::{atomic_write, data_dir};

/// 备注对照表。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct MemoStore {
    /// key = `provider:id`，value = 用户备注
    #[serde(default)]
    pub entries: BTreeMap<String, String>,
}

fn memo_file() -> PathBuf {
    data_dir().join("memos.json")
}

fn key(provider: &str, id: &str) -> String {
    format!("{provider}:{id}")
}

impl MemoStore {
    /// 从磁盘加载；文件不存在 / 损坏都返回空表（备注是纯增强，绝不影响主流程）。
    pub fn load() -> Self {
        let path = memo_file();
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        serde_json::from_str::<MemoStore>(&raw).unwrap_or_default()
    }

    /// 保存（原子写）。
    pub fn save(&self) -> Result<()> {
        let text = serde_json::to_string_pretty(self)?;
        atomic_write(&memo_file(), text.as_bytes())
    }

    /// 读一个账号的备注。
    pub fn get(&self, provider: &str, id: &str) -> Option<String> {
        self.entries.get(&key(provider, id)).cloned()
    }

    /// 设置 / 清除备注（空串 = 清除该条）。
    pub fn set(&mut self, provider: &str, id: &str, memo: &str) -> Result<()> {
        let k = key(provider, id);
        let trimmed = memo.trim();
        if trimmed.is_empty() {
            self.entries.remove(&k);
        } else {
            self.entries.insert(k, trimmed.to_string());
        }
        self.save()
    }

    /// 顺手清理已不存在账号的备注（可选，避免长期残留）。
    /// `alive` 是仍存在于账号池的 `provider:id` 集合。
    pub fn retain(&mut self, alive: &std::collections::BTreeSet<String>) -> Result<()> {
        self.entries.retain(|k, _| alive.contains(k));
        self.save()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 备注存取与清除() {
        let mut m = MemoStore::default();
        assert!(m.get("workbuddy", "u1").is_none());
        m.entries.insert(key("workbuddy", "u1"), "工作号".into());
        assert_eq!(m.get("workbuddy", "u1").as_deref(), Some("工作号"));
        assert!(m.get("minimax", "u1").is_none(), "provider 必须区分");
        m.entries.remove(&key("workbuddy", "u1"));
        assert!(m.get("workbuddy", "u1").is_none());
    }

    #[test]
    fn 损坏文件当作空表() {
        // 只验证反序列化容错，不碰真实文件
        let parsed = serde_json::from_str::<MemoStore>("not json").unwrap_or_default();
        assert!(parsed.entries.is_empty());
    }
}
