//! CheckinBox —— 核心领域模型。
//!
//! 分层：
//!   * `provider`  —— 平台适配器抽象（每个 AI 编程工具一个实现）
//!   * `store`     —— 账号池持久化（凭据用 Windows DPAPI 加密）
//!   * `config`    —— 应用配置（调度时间窗等）
//!   * `logging`   —— 签到流水
//!   * `scheduler` —— 时间窗 + 每账号随机分钟偏移的自动调度

pub mod auto_switch;
pub mod chat_sync;
pub mod client_backup;
pub mod client_switch;
pub mod config;
pub mod dpapi;
pub mod launcher;
pub mod logging;
pub mod models;
pub mod os_crypt;
pub mod paths;
pub mod platform;
pub mod provider;
pub mod quota_history;
pub mod remark_store;
pub mod scheduler;
pub mod store;
pub mod trae_db;
pub mod trae_key;
pub mod trae_session;
pub mod transfer;
pub mod tz;
pub mod updater;
pub mod wb_session;
pub mod wb_travel;
