//! 应用配置。
//!
//! 调度模型参考 Cockpit Tools：不是「每天固定一个点全打一遍」，而是给一个
//! 时间窗（如 06:00–08:00），再给每个账号在窗内随机分配一个分钟偏移，
//! 错峰请求，避免同一时刻打同一个上游接口。
//!
//! 关键点：**调度配置按 agent 各自独立**（每个 agent 自己管自己的开关和时间窗），
//! 不再有一个全局时间窗。这样不同平台的活动刷新时间（例如 Qoder 每天 10:00）
//! 可以配不同的窗口。

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use super::paths::{atomic_write, config_file};
use super::provider::ClaimMode;

/// 单个 agent 的调度配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentScheduleConfig {
    /// 是否开启该 agent 的自动签到
    pub enabled: bool,
    /// 时间窗起（当天第几分钟，0-1439）
    pub start_minute: u32,
    /// 时间窗止（当天第几分钟，0-1439）
    pub end_minute: u32,
    /// 该 agent 的数据自动同步间隔（分钟）。
    ///
    /// 借鉴 Cockpit Tools 的 `*_auto_refresh_minutes`（默认 10）：
    /// 后台按此间隔刷新积分 / 签到状态 / 账号资料，
    /// 跨天时不看间隔，强制同步一次。
    #[serde(default = "default_refresh_interval")]
    pub refresh_interval_minutes: u32,
    /// 换号时是否同步客户端本地聊天记录（借鉴 Cockpit 的
    /// `share_sessions_on_switch`）。
    ///
    /// WorkBuddy 按 UID 过滤本地会话，需要切换时合并；Qoder 本地会话默认共享，不用此开关。
    /// 勾选后每次「切换客户端账号」把会话记录带给目标账号；
    /// 不勾选则完全不碰聊天数据（与旧版行为一致）。
    /// MiniMax 的会话本机共享、不按账号隔离，此开关对它不存在。
    #[serde(default = "default_true")]
    pub chat_sync_enabled: bool,
    /// 换号时是否同步对应 CLI 登录态（WorkBuddy → CodeBuddy CLI，Trae CN → Trae CLI）。
    ///
    /// 开启后，切换客户端账号与后台续期后会同步更新对应 CLI 的登录凭据。
    #[serde(default)]
    pub cli_sync_enabled: bool,
}

fn default_refresh_interval() -> u32 {
    10
}

impl Default for AgentScheduleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            start_minute: 6 * 60,
            end_minute: 8 * 60,
            refresh_interval_minutes: default_refresh_interval(),
            chat_sync_enabled: true,
            cli_sync_enabled: false,
        }
    }
}

impl AgentScheduleConfig {
    pub fn is_valid(&self) -> bool {
        self.start_minute < self.end_minute && self.end_minute <= 24 * 60
    }

    /// 某平台的默认时间窗。
    ///
    /// **必须按平台各自的「活动刷新时刻」来配**：Qoder 的每日活动 10:00（UTC+8）
    /// 才刷新，窗口放在 10:00 之前的话，到点只会拿到「未开始」，然后被标记成
    /// 「今天已处理」，一整天都不再重试。
    pub fn default_for(provider: &str) -> Self {
        let (start_minute, end_minute) = match provider {
            // Qoder CN：每日活动 10:00（UTC+8）刷新
            "qoder" => (10 * 60, 11 * 60),
            _ => (6 * 60, 8 * 60),
        };
        Self {
            enabled: true,
            start_minute,
            end_minute,
            refresh_interval_minutes: default_refresh_interval(),
            chat_sync_enabled: true,
            cli_sync_enabled: false,
        }
    }
}

/// 调度器配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchedulerConfig {
    /// 总闸：关掉后所有 agent 都不跑（应急用）
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 自动同步总开关：关掉后后台不再周期性拉取积分 / 签到状态 / 账号资料，
    /// 只保留「到点签到」。跨天时的强制同步也一并被关掉。
    #[serde(default = "default_true")]
    pub sync_enabled: bool,
    /// 错过时间窗后，软件启动时是否补跑一次（每天每账号最多一次）。
    #[serde(default = "default_true")]
    pub catch_up_missed_window: bool,
    /// 每个 agent 自己的配置；没有条目的 agent 用默认值
    #[serde(default)]
    pub agents: BTreeMap<String, AgentScheduleConfig>,
}

fn default_true() -> bool {
    true
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            sync_enabled: true,
            catch_up_missed_window: true,
            agents: BTreeMap::new(),
        }
    }
}

impl SchedulerConfig {
    /// 取某 agent 的配置（缺省用该平台的默认时间窗）。
    pub fn agent(&self, id: &str) -> AgentScheduleConfig {
        self.agents
            .get(id)
            .cloned()
            .unwrap_or_else(|| AgentScheduleConfig::default_for(id))
    }

    /// 写回某 agent 的配置。
    pub fn set_agent(&mut self, id: &str, cfg: AgentScheduleConfig) {
        self.agents.insert(id.to_string(), cfg);
    }
}

/// 点窗口右上角 × 时的行为。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CloseAction {
    /// 每次关闭都弹确认框，由用户选择最小化还是退出
    #[default]
    Ask,
    /// 最小化到系统托盘，后台继续签到 / 同步
    Tray,
    /// 直接退出应用
    Exit,
    /// 轻量模式：销毁界面窗口释放内存，后台继续签到 / 同步
    Lightweight,
}

/// 轻量模式的界面档位。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LightweightStyle {
    /// 保留一个迷你状态窗（关键信息 + 快捷操作）
    #[default]
    Mini,
    /// 完全静默：不保留任何窗口，只留托盘和后台进程
    Silent,
}

/// 上次显示的界面形态：托盘点击 / 再次打开程序时按它恢复。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WindowMode {
    #[default]
    Main,
    Mini,
}

/// 单个平台的显示开关（侧栏导航 / 首页卡片 / 启动页蛋）。
/// 隐藏只影响显示：自动签到与后台同步照常运行。
/// 缺省条目三处全显示 —— 所有平台默认都能看到，想收起来由用户在
/// 「管理平台显示」里手动关（见 `AgentVisibility::default_for`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentVisibility {
    #[serde(default = "default_true")]
    pub sidebar: bool,
    #[serde(default = "default_true")]
    pub home: bool,
    /// 该平台的蛋是否上启动页封面（隐藏只影响显示）
    #[serde(default = "default_true")]
    pub launch: bool,
}

impl Default for AgentVisibility {
    fn default() -> Self {
        Self {
            sidebar: true,
            home: true,
            launch: true,
        }
    }
}

impl AgentVisibility {
    /// 某平台在用户没配置过时的默认显示。
    ///
    /// 2026-11-29 起**所有平台默认三处全显示**（侧栏 / 首页 / 启动页蛋）：
    /// 新装软件应该能一眼看到自己装了哪些客户端。以前 Qoder / 妙手 / ZCode
    /// 默认只上首页，容易让人以为「平台没被识别到」。想收起来在
    /// 「管理平台显示」里关，隐藏只影响展示，不影响签到与同步。
    pub fn default_for(_provider: &str) -> Self {
        Self::default()
    }
}

/// 自动更新设置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateConfig {
    /// 启动后自动检查更新（默认开）
    #[serde(default = "default_true")]
    pub auto_check: bool,
    /// 自动检查间隔（小时，默认 6）
    #[serde(default = "default_update_interval_hours")]
    pub check_interval_hours: u64,
    /// 更新源：`auto`（Gitee 优先，GitHub 兜底）/ `gitee` / `github`
    #[serde(default = "default_update_source")]
    pub source: String,
    /// 用户选择跳过的版本
    #[serde(default)]
    pub skipped_version: String,
    /// 上次检查时间（Unix 秒）
    #[serde(default)]
    pub last_check_at: i64,
    /// 上次运行的版本，用于重启后的版本跳跃提示
    #[serde(default)]
    pub last_run_version: String,
    /// 下载/安装前保存的更新说明，重启后展示
    #[serde(default)]
    pub pending_notes_version: String,
    #[serde(default)]
    pub pending_notes: String,
}

fn default_update_interval_hours() -> u64 {
    6
}

fn default_update_source() -> String {
    "auto".to_string()
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            auto_check: true,
            check_interval_hours: default_update_interval_hours(),
            source: default_update_source(),
            skipped_version: String::new(),
            last_check_at: 0,
            last_run_version: String::new(),
            pending_notes_version: String::new(),
            pending_notes: String::new(),
        }
    }
}

/// 前端只更新传入的字段，其余保持不变。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UpdateConfigPatch {
    pub auto_check: Option<bool>,
    pub check_interval_hours: Option<u64>,
    pub source: Option<String>,
    pub skipped_version: Option<String>,
    pub last_check_at: Option<i64>,
    pub last_run_version: Option<String>,
    pub pending_notes_version: Option<String>,
    pub pending_notes: Option<String>,
}

impl UpdateConfig {
    pub fn apply_patch(&mut self, patch: &UpdateConfigPatch) {
        if let Some(value) = patch.auto_check {
            self.auto_check = value;
        }
        if let Some(value) = patch.check_interval_hours {
            self.check_interval_hours = value.max(1);
        }
        if let Some(value) = &patch.source {
            let normalized = value.trim().to_ascii_lowercase();
            if matches!(normalized.as_str(), "auto" | "gitee" | "github") {
                self.source = normalized;
            }
        }
        if let Some(value) = &patch.skipped_version {
            self.skipped_version = value.clone();
        }
        if let Some(value) = patch.last_check_at {
            self.last_check_at = value;
        }
        if let Some(value) = &patch.last_run_version {
            self.last_run_version = value.clone();
        }
        if let Some(value) = &patch.pending_notes_version {
            self.pending_notes_version = value.clone();
        }
        if let Some(value) = &patch.pending_notes {
            self.pending_notes = value.clone();
        }
    }
}

/// WorkBuddy 专属自动化配置（自动派猫等；默认关闭，按需开启）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkbuddyAutomationConfig {
    /// 是否开启 WorkBuddy 自动派猫（成长中心 Buddy 旅行自动派发与到站领奖）
    #[serde(default)]
    pub travel_enabled: bool,
}

/// 客户端运行中触发自动切号时的处理方式。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AutoSwitchRunningMode {
    /// 切前倒计时（默认 20 秒），允许用户点「取消本次」或「立即切换」
    #[default]
    Countdown,
    /// 无人值守：直接关闭并重启客户端完成切换
    Immediate,
}

/// 客户端未运行触发自动切号时的处理方式。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AutoSwitchOfflineMode {
    /// 客户端未运行时跳过，等运行时再判断
    Skip,
    /// 静默写入登录态（与会话），不自动拉起客户端（默认；Trae 自动降级为 Skip）
    #[default]
    SilentWrite,
    /// 写入登录态并自动启动客户端
    SwitchAndLaunch,
}

/// 候选账号选择顺序。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AutoSwitchOrder {
    /// 剩余总积分最多优先（默认）
    #[default]
    RemainingDesc,
    /// 有临近到期积分且余额高于阈值者优先，再按剩余最多
    ExpiringFirst,
}

/// 参与自动切号的账号范围。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AutoSwitchAccountScope {
    #[default]
    All,
    Selected,
}

fn default_auto_switch_threshold() -> u32 {
    100
}

fn default_auto_switch_countdown_secs() -> u32 {
    20
}

/// 单个平台的「余额低于阈值自动切号」配置（默认关闭）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoSwitchConfig {
    #[serde(default)]
    pub enabled: bool,
    /// 剩余总积分低于此值时触发自动切号
    #[serde(default = "default_auto_switch_threshold")]
    pub threshold: u32,
    #[serde(default)]
    pub running_mode: AutoSwitchRunningMode,
    /// 倒计时秒数（仅 Countdown 模式生效，范围 5–120）
    #[serde(default = "default_auto_switch_countdown_secs")]
    pub countdown_secs: u32,
    #[serde(default)]
    pub offline_mode: AutoSwitchOfflineMode,
    #[serde(default)]
    pub order: AutoSwitchOrder,
    #[serde(default)]
    pub account_scope: AutoSwitchAccountScope,
    #[serde(default)]
    pub selected_account_ids: Vec<String>,
    /// 用户是否已确认风险告知（首次开启弹窗确认后置 true）
    #[serde(default)]
    pub risk_acknowledged: bool,
}

impl Default for AutoSwitchConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            threshold: default_auto_switch_threshold(),
            running_mode: AutoSwitchRunningMode::Countdown,
            countdown_secs: default_auto_switch_countdown_secs(),
            offline_mode: AutoSwitchOfflineMode::SilentWrite,
            order: AutoSwitchOrder::RemainingDesc,
            account_scope: AutoSwitchAccountScope::All,
            selected_account_ids: Vec::new(),
            risk_acknowledged: false,
        }
    }
}

impl AutoSwitchConfig {
    pub fn default_for(provider: &str) -> Self {
        let mut cfg = Self::default();
        if provider == "trae" {
            // Trae Win 迁移会话需要运行中进程扫内存密钥，未运行时默认跳过
            cfg.offline_mode = AutoSwitchOfflineMode::Skip;
        }
        cfg
    }

    pub fn normalized(mut self, provider: &str) -> Self {
        self.countdown_secs = self.countdown_secs.clamp(5, 120);
        if provider == "trae" && self.offline_mode == AutoSwitchOfflineMode::SilentWrite {
            self.offline_mode = AutoSwitchOfflineMode::Skip;
        }
        self.selected_account_ids.retain(|id| !id.trim().is_empty());
        self.selected_account_ids.sort();
        self.selected_account_ids.dedup();
        self
    }
}

fn default_backup_keep_days() -> u32 {
    30
}

/// 换号聊天记录历史备份的自动保留策略（默认开启，只保留最近 30 天，超期自动删除）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupRetentionConfig {
    /// 是否自动删除超期备份（默认开启）
    #[serde(default = "default_true")]
    pub auto_prune_enabled: bool,
    /// 自动保留天数（默认 30 天，范围 1–3650）
    #[serde(default = "default_backup_keep_days")]
    pub keep_days: u32,
}

impl Default for BackupRetentionConfig {
    fn default() -> Self {
        Self {
            auto_prune_enabled: true,
            keep_days: default_backup_keep_days(),
        }
    }
}

impl BackupRetentionConfig {
    pub fn normalized(mut self) -> Self {
        self.keep_days = self.keep_days.clamp(1, 3650);
        self
    }
}

/// 应用配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    #[serde(default)]
    pub scheduler: SchedulerConfig,
    /// WorkBuddy 专属自动化（自动派猫等）。
    #[serde(default)]
    pub workbuddy_automation: WorkbuddyAutomationConfig,
    /// 各平台独立的「余额低自动切号」配置（默认全部关闭）。
    #[serde(default)]
    pub auto_switch: BTreeMap<String, AutoSwitchConfig>,
    /// 自动更新设置。
    #[serde(default)]
    pub update: UpdateConfig,
    /// 历史备份自动保留策略（默认开启，保留最近 30 天）。
    #[serde(default)]
    pub backup_retention: BackupRetentionConfig,
    /// 每个 agent 当前激活（默认使用）的账号 id。
    /// 「多账号切换」就是改这个值。
    #[serde(default)]
    pub active_accounts: BTreeMap<String, String>,
    /// 各平台手动选定的客户端 exe。没有配置时自动定位。
    #[serde(default)]
    pub client_paths: BTreeMap<String, String>,
    /// 积分预警阈值（剩余低于该值就在界面上标红）。
    /// 借鉴 Cockpit Tools 的 `*_quota_alert_threshold`。
    #[serde(default)]
    pub alert_thresholds: BTreeMap<String, u32>,
    /// 每个 agent 的额度提醒开关（缺省开启）。
    /// 关闭后该平台不再标红，也不生成低额度 / 即将到期提醒。
    #[serde(default)]
    pub alert_enabled: BTreeMap<String, bool>,
    /// 侧栏 agent 的显示顺序（拖拽调序后落盘）。
    /// 没列出的平台排在最后（按注册顺序）。
    /// 默认值按「自动签到 → 需手动领取 → 仅查看额度」排好，见 `default_agent_order`。
    #[serde(default)]
    pub agent_order: Vec<String>,
    /// 关闭主窗口时的行为（默认每次询问）。
    #[serde(default)]
    pub close_action: CloseAction,
    /// 是否开启轻量模式：开启后关闭主窗口优先进入轻量模式（销毁界面释放内存）。
    #[serde(default)]
    pub lightweight_enabled: bool,
    /// 轻量模式档位（迷你状态窗 / 完全静默）。
    #[serde(default)]
    pub lightweight_style: LightweightStyle,
    /// 上次显示的界面形态（主窗口 / 迷你状态窗），用于托盘点击与重启恢复。
    #[serde(default)]
    pub last_window_mode: WindowMode,
    /// 是否生成自动提醒（签到失败、低额度、到期、可领取）。
    #[serde(default = "default_true")]
    pub notifications_enabled: bool,
    /// 界面自动刷新间隔（秒）：窗口打开时前台轮询 overview 的节奏。
    /// 0 = 关闭前台轮询，只靠手动刷新和后台同步完成事件更新界面。
    /// 借鉴 Cockpit Tools 的自动刷新设置（上游按分钟配，前台轮询用秒级更跟手）。
    #[serde(default = "default_ui_refresh_seconds")]
    pub ui_refresh_seconds: u32,
    /// 每个平台的显示开关（侧栏 / 首页 / 启动页）；没列出的平台按平台默认值。
    #[serde(default)]
    pub agent_visibility: BTreeMap<String, AgentVisibility>,
    /// 用户手动指定的「每日福利分区」覆盖（侧栏三区 / 首页两区）。
    /// 没列出的平台按平台自身能力（`Provider::claim_mode`）走。
    #[serde(default)]
    pub claim_modes: BTreeMap<String, ClaimMode>,
    /// 「换号同步聊天记录」默认改为开启后的一次性迁移标记。
    ///
    /// 老配置里存的是 `false`（旧默认），但分不清是默认值还是用户主动关的。
    /// v0.2.7 起统一打开一次并置位，之后用户再关就尊重用户的选择。
    #[serde(default)]
    pub chat_sync_default_on_migrated: bool,
    /// 已经写入过应用内提醒的版本号（每个版本只发一次更新说明）。
    #[serde(default)]
    pub release_notes_version: Option<String>,
}

fn default_ui_refresh_seconds() -> u32 {
    45
}

/// 默认平台顺序：按三区分组排好，免得新装软件里三个区互相穿插。
///
/// 自动签到区里 **Qoder CN 排在最后**：体验版（免费）用户 2026-11-19 起没有每日
/// 签到了，但新注册用户和付费用户仍每天可领，所以它仍在自动签到档，只是放末尾。
fn default_agent_order() -> Vec<String> {
    [
        "workbuddy",
        "minimax",
        "trae",
        "codearts",
        "doubao",
        "qoder",
        "zcode",
        "miaoshou",
    ]
    .iter()
    .map(|id| id.to_string())
    .collect()
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            scheduler: SchedulerConfig::default(),
            workbuddy_automation: WorkbuddyAutomationConfig::default(),
            auto_switch: BTreeMap::new(),
            update: UpdateConfig::default(),
            backup_retention: BackupRetentionConfig::default(),
            // 全新安装：默认值已经是「换号同步聊天记录=开」，无需再迁移一次
            chat_sync_default_on_migrated: true,
            active_accounts: BTreeMap::new(),
            client_paths: BTreeMap::new(),
            alert_thresholds: BTreeMap::new(),
            alert_enabled: BTreeMap::new(),
            agent_order: default_agent_order(),
            close_action: CloseAction::default(),
            lightweight_enabled: false,
            lightweight_style: LightweightStyle::default(),
            last_window_mode: WindowMode::default(),
            notifications_enabled: true,
            ui_refresh_seconds: default_ui_refresh_seconds(),
            agent_visibility: BTreeMap::new(),
            claim_modes: BTreeMap::new(),
            release_notes_version: None,
        }
    }
}

impl AppConfig {
    pub fn load() -> Result<Self> {
        let path = config_file();
        if !path.exists() {
            // 首次运行：把默认配置写盘，方便用户直接打开文件调整
            let defaults = Self::default();
            let _ = defaults.save();
            return Ok(defaults);
        }
        let raw = std::fs::read_to_string(&path)?;
        if raw.trim().is_empty() {
            return Ok(Self::default());
        }
        let mut config: Self = serde_json::from_str(&raw).unwrap_or_default();
        // 兼容旧版：早期把轻量模式直接塞在 close_action 里；迁移为独立开关。
        if config.close_action == CloseAction::Lightweight {
            config.close_action = CloseAction::Ask;
            config.lightweight_enabled = true;
            let _ = config.save();
        }
        if config.apply_chat_sync_default_on() {
            let _ = config.save();
        }
        Ok(config)
    }

    /// 一次性把「换号同步聊天记录」打开（v0.2.7 默认值变更）。
    /// 返回是否发生了修改，调用方据此决定要不要落盘。
    pub fn apply_chat_sync_default_on(&mut self) -> bool {
        if self.chat_sync_default_on_migrated {
            return false;
        }
        self.chat_sync_default_on_migrated = true;
        for schedule in self.scheduler.agents.values_mut() {
            schedule.chat_sync_enabled = true;
        }
        true
    }

    pub fn save(&self) -> Result<()> {
        let path = config_file();
        let text = serde_json::to_string_pretty(self)?;
        atomic_write(&path, text.as_bytes())
    }

    /// 取某 agent 当前激活的账号 id。
    pub fn active_of(&self, provider: &str) -> Option<String> {
        self.active_accounts.get(provider).cloned()
    }

    /// 取某平台的自动切号配置（未配置时按平台默认值返回）。
    pub fn auto_switch_of(&self, provider: &str) -> AutoSwitchConfig {
        self.auto_switch
            .get(provider)
            .cloned()
            .unwrap_or_else(|| AutoSwitchConfig::default_for(provider))
            .normalized(provider)
    }

    /// 写回某平台的自动切号配置。
    pub fn set_auto_switch(&mut self, provider: &str, cfg: AutoSwitchConfig) {
        self.auto_switch
            .insert(provider.to_string(), cfg.normalized(provider));
    }

    pub fn set_active(&mut self, provider: &str, account_id: &str) {
        self.active_accounts
            .insert(provider.to_string(), account_id.to_string());
    }

    /// 某 agent 的积分预警阈值（默认 200）。
    pub fn alert_threshold_of(&self, provider: &str) -> u32 {
        self.alert_thresholds.get(provider).copied().unwrap_or(200)
    }

    pub fn set_alert_threshold(&mut self, provider: &str, value: u32) {
        self.alert_thresholds.insert(provider.to_string(), value);
    }

    /// 某 agent 的额度提醒开关（默认开启）。
    pub fn alert_enabled_of(&self, provider: &str) -> bool {
        self.alert_enabled.get(provider).copied().unwrap_or(true)
    }

    pub fn set_alert_enabled(&mut self, provider: &str, enabled: bool) {
        self.alert_enabled.insert(provider.to_string(), enabled);
    }

    /// 某 agent 的数据自动同步间隔（分钟）。
    pub fn refresh_interval_of(&self, provider: &str) -> u32 {
        self.scheduler
            .agent(provider)
            .refresh_interval_minutes
            .max(1)
    }

    /// 某平台的显示开关（缺省条目按平台取默认显示）。
    pub fn visibility_of(&self, provider: &str) -> AgentVisibility {
        self.agent_visibility
            .get(provider)
            .copied()
            .unwrap_or_else(|| AgentVisibility::default_for(provider))
    }

    /// 某平台的「每日福利分区」：用户手动指定过就用它，否则用平台自身能力。
    pub fn claim_mode_of(&self, provider: &str, capability: ClaimMode) -> ClaimMode {
        self.claim_modes.get(provider).copied().unwrap_or(capability)
    }

    /// 按用户自定义顺序排序平台 id（未配置的按原顺序排在后面）。
    pub fn sort_provider_ids(&self, ids: Vec<String>) -> Vec<String> {
        let rank_of = |id: &str| self.agent_order.iter().position(|x| x == id);
        let mut sorted = ids;
        sorted.sort_by_key(|id| match rank_of(id) {
            Some(i) => (i as u32, 0u32),
            None => (u32::MAX, 0),
        });
        sorted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 按配置顺序排序_未配置的排在后面() {
        let mut cfg = AppConfig::default();
        cfg.agent_order = vec!["qoder".into(), "minimax".into()];
        let sorted = cfg.sort_provider_ids(vec![
            "miaoshou".into(),
            "minimax".into(),
            "qoder".into(),
            "workbuddy".into(),
        ]);
        assert_eq!(sorted, vec!["qoder", "minimax", "miaoshou", "workbuddy"]);
    }

    #[test]
    fn 没有配置时保持原顺序() {
        let cfg = AppConfig::default();
        let ids = vec!["a".to_string(), "b".to_string()];
        assert_eq!(cfg.sort_provider_ids(ids.clone()), ids);
    }

    #[test]
    fn 配置里有多余项不影响排序() {
        let mut cfg = AppConfig::default();
        cfg.agent_order = vec!["gone".into(), "b".into(), "a".into()];
        let sorted = cfg.sort_provider_ids(vec!["a".into(), "b".into()]);
        assert_eq!(sorted, vec!["b", "a"]);
    }

    #[test]
    #[test]
    fn 换号同步聊天记录默认开启() {
        assert!(AgentScheduleConfig::default().chat_sync_enabled);
        assert!(AgentScheduleConfig::default_for("trae").chat_sync_enabled);
        // 旧配置里没有这个字段时也按开启算
        let raw = r#"{"enabled":true,"startMinute":360,"endMinute":480}"#;
        let parsed: AgentScheduleConfig = serde_json::from_str(raw).unwrap();
        assert!(parsed.chat_sync_enabled);
        // CLI 登录态同步默认关闭（仅在用户显式开启后生效）
        assert!(!parsed.cli_sync_enabled);
        assert!(!AgentScheduleConfig::default().cli_sync_enabled);
    }

    #[test]
    fn 额度提醒默认开启且按agent独立开关() {
        let mut config = AppConfig::default();
        assert!(config.alert_enabled_of("workbuddy"));
        assert!(config.alert_enabled_of("minimax"));

        config.set_alert_enabled("workbuddy", false);
        assert!(!config.alert_enabled_of("workbuddy"));
        assert!(config.alert_enabled_of("minimax"), "只影响被关闭的平台");

        let raw = serde_json::to_string(&config).unwrap();
        let back: AppConfig = serde_json::from_str(&raw).unwrap();
        assert!(!back.alert_enabled_of("workbuddy"));
        assert!(back.alert_enabled_of("minimax"));
        // 旧配置没有这个字段时按开启处理
        let old: AppConfig = serde_json::from_str("{}").unwrap();
        assert!(old.alert_enabled_of("workbuddy"));
    }

    #[test]
    fn 旧配置一次性打开换号同步且只做一次() {
        let mut config = AppConfig::default();
        config.scheduler.agents.insert(
            "trae".into(),
            AgentScheduleConfig { chat_sync_enabled: false, ..AgentScheduleConfig::default() },
        );
        config.chat_sync_default_on_migrated = false;

        assert!(config.apply_chat_sync_default_on(), "首次应当迁移");
        assert!(config.scheduler.agents["trae"].chat_sync_enabled, "旧配置应被打开");
        assert!(config.chat_sync_default_on_migrated);

        // 用户之后主动关掉，第二次加载不再强制打开
        config.scheduler.agents.get_mut("trae").unwrap().chat_sync_enabled = false;
        assert!(!config.apply_chat_sync_default_on(), "已迁移过就不再动");
        assert!(!config.scheduler.agents["trae"].chat_sync_enabled, "要尊重用户的选择");
    }

    fn 默认顺序按三区排且自动签到里Qoder在末尾() {
        let cfg = AppConfig::default();
        let order = cfg.sort_provider_ids(
            [
                "workbuddy", "minimax", "trae", "doubao", "qoder", "miaoshou", "zcode",
                "codearts",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
        );
        assert_eq!(
            order,
            vec![
                "workbuddy", "minimax", "trae", "codearts", "doubao", "qoder", "zcode",
                "miaoshou"
            ]
        );
        let pos = |id: &str| order.iter().position(|x| x == id).unwrap();
        // 自动签到区里 Qoder 排最后（免费用户没每日签到，付费 / 新用户有），
        // 但仍排在「需手动领取」之前。
        assert!(pos("qoder") > pos("codearts"));
        assert!(pos("qoder") > pos("doubao"));
        assert!(pos("qoder") < pos("zcode"));
    }

    #[test]
    fn 关闭行为默认每次询问() {
        assert_eq!(AppConfig::default().close_action, CloseAction::Ask);
    }

    #[test]
    fn 旧配置缺少关闭行为字段时默认询问() {
        let cfg: AppConfig = serde_json::from_str(
            r#"{"scheduler":{"enabled":true,"syncEnabled":true,"agents":{}},"activeAccounts":{},"alertThresholds":{},"agentOrder":[]}"#,
        )
        .unwrap();
        assert_eq!(cfg.close_action, CloseAction::Ask);
        assert!(cfg.notifications_enabled, "旧配置没写通知开关时应默认开启");
    }

    #[test]
    fn 通知默认开启并按camelCase落盘() {
        assert!(AppConfig::default().notifications_enabled);
        let mut cfg = AppConfig::default();
        cfg.notifications_enabled = false;
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(json.contains("\"notificationsEnabled\":false"));
        let back: AppConfig = serde_json::from_str(&json).unwrap();
        assert!(!back.notifications_enabled);
    }

    #[test]
    fn 关闭行为按camelCase落盘并可回读() {
        let mut cfg = AppConfig::default();
        cfg.close_action = CloseAction::Tray;
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(json.contains("\"closeAction\":\"tray\""));
        let back: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back.close_action, CloseAction::Tray);
    }

    #[test]
    fn 界面刷新间隔默认45秒且旧配置兼容() {
        assert_eq!(AppConfig::default().ui_refresh_seconds, 45);
        let cfg: AppConfig = serde_json::from_str(
            r#"{"scheduler":{"enabled":true,"syncEnabled":true,"agents":{}},"activeAccounts":{},"alertThresholds":{},"agentOrder":[]}"#,
        )
        .unwrap();
        assert_eq!(cfg.ui_refresh_seconds, 45);
    }

    #[test]
    fn 界面刷新间隔按camelCase落盘并可回读() {
        let mut cfg = AppConfig::default();
        cfg.ui_refresh_seconds = 0;
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(json.contains("\"uiRefreshSeconds\":0"));
        let back: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back.ui_refresh_seconds, 0);
    }

    #[test]
    fn 显示开关按平台取默认且旧配置兼容() {
        let cfg = AppConfig::default();
        // 2026-11-29 起：所有平台默认三处全显示（首页 / 侧栏 / 启动页蛋）
        for id in [
            "workbuddy",
            "minimax",
            "trae",
            "codearts",
            "doubao",
            "zcode",
            "qoder",
            "miaoshou",
        ] {
            assert_eq!(
                cfg.visibility_of(id),
                AgentVisibility { sidebar: true, home: true, launch: true },
                "{id} 默认应当三处都显示"
            );
        }
        let old: AppConfig = serde_json::from_str(
            r#"{"scheduler":{"enabled":true,"syncEnabled":true,"agents":{}}}"#,
        )
        .unwrap();
        assert!(old.visibility_of("qoder").sidebar);
        assert!(old.visibility_of("qoder").home);
        assert!(old.visibility_of("qoder").launch);
        // 只写一个字段时其余保持结构默认显示（整条配置由用户显式写入）
        let partial: AgentVisibility = serde_json::from_str(r#"{"sidebar":false}"#).unwrap();
        assert!(!partial.sidebar);
        assert!(partial.home);
        assert!(partial.launch);
    }

    #[test]
    fn 自动签到的平台默认开启且时间窗合法() {
        // 「自动签到」档位的平台：默认就该是开启的，且时间窗必须落在活动刷新之后
        for id in ["workbuddy", "minimax", "trae", "codearts"] {
            let sched = AgentScheduleConfig::default_for(id);
            assert!(sched.enabled, "{id} 默认应开启自动签到");
            assert!(sched.is_valid(), "{id} 默认时间窗不合法");
        }
        // 其余平台也保留「开启」默认值，只是档位不同（手动 / 仅查看额度）
        for id in ["qoder", "doubao", "zcode", "miaoshou"] {
            assert!(AgentScheduleConfig::default_for(id).enabled);
        }
        // 总闸与自动同步默认开
        let cfg = SchedulerConfig::default();
        assert!(cfg.enabled && cfg.sync_enabled);
        assert!(cfg.agent("codearts").enabled, "没有配置条目时取平台默认（开启）");
    }

    #[test]
    fn 显式配置覆盖平台默认() {
        let mut cfg = AppConfig::default();
        cfg.agent_visibility.insert(
            "qoder".into(),
            AgentVisibility { sidebar: true, home: true, launch: true },
        );
        assert!(cfg.visibility_of("qoder").sidebar);
        assert!(cfg.visibility_of("qoder").launch);
    }

    #[test]
    fn 显示开关按camelCase落盘并可回读() {
        let mut cfg = AppConfig::default();
        cfg.agent_visibility.insert(
            "zcode".into(),
            AgentVisibility { sidebar: false, home: true, launch: false },
        );
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(json.contains("\"agentVisibility\":{\"zcode\":{\"sidebar\":false,\"home\":true,\"launch\":false}}"));
        let back: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(
            back.visibility_of("zcode"),
            AgentVisibility { sidebar: false, home: true, launch: false }
        );
        assert!(back.visibility_of("workbuddy").sidebar);
    }

    #[test]
    fn 派猫配置默认关闭并按camelCase落盘兼容旧配置() {
        let defaults = AppConfig::default();
        assert!(!defaults.workbuddy_automation.travel_enabled);

        let old: AppConfig = serde_json::from_str("{}").unwrap();
        assert!(!old.workbuddy_automation.travel_enabled);

        let mut enabled = AppConfig::default();
        enabled.workbuddy_automation.travel_enabled = true;
        let json = serde_json::to_string(&enabled).unwrap();
        assert!(json.contains("\"workbuddyAutomation\":{\"travelEnabled\":true}"));
        let back: AppConfig = serde_json::from_str(&json).unwrap();
        assert!(back.workbuddy_automation.travel_enabled);
    }

    #[test]
    fn 自动切号配置按平台默认值与归一化并兼容旧配置() {
        let old: AppConfig = serde_json::from_str("{}").unwrap();
        assert!(!old.auto_switch_of("workbuddy").enabled);
        assert_eq!(old.auto_switch_of("workbuddy").threshold, 100);
        assert_eq!(old.auto_switch_of("codearts").threshold, 100);
        assert_eq!(
            old.auto_switch_of("trae").offline_mode,
            AutoSwitchOfflineMode::Skip
        );

        let mut cfg = AppConfig::default();
        cfg.set_auto_switch(
            "trae",
            AutoSwitchConfig {
                enabled: true,
                threshold: 15,
                countdown_secs: 999,
                offline_mode: AutoSwitchOfflineMode::SilentWrite,
                selected_account_ids: vec!["b".into(), "a".into(), "a".into(), " ".into()],
                risk_acknowledged: true,
                ..Default::default()
            },
        );
        let trae = cfg.auto_switch_of("trae");
        assert_eq!(trae.countdown_secs, 120);
        assert_eq!(trae.offline_mode, AutoSwitchOfflineMode::Skip);
        assert_eq!(trae.selected_account_ids, vec!["a", "b"]);
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(json.contains("\"autoSwitch\""));
        let back: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back.auto_switch_of("trae"), trae);
    }

    #[test]
    fn 历史备份保留策略默认开启30天并兼容旧配置() {
        let old: AppConfig = serde_json::from_str("{}").unwrap();
        assert!(old.backup_retention.auto_prune_enabled);
        assert_eq!(old.backup_retention.keep_days, 30);

        let mut cfg = AppConfig::default();
        cfg.backup_retention = BackupRetentionConfig {
            auto_prune_enabled: false,
            keep_days: 0,
        }
        .normalized();
        assert!(!cfg.backup_retention.auto_prune_enabled);
        assert_eq!(cfg.backup_retention.keep_days, 1);

        let json = serde_json::to_string(&cfg).unwrap();
        assert!(json.contains("\"backupRetention\""));
        let back: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back.backup_retention, cfg.backup_retention);
    }
}
