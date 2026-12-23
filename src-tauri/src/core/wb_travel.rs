//! WorkBuddy 成长中心 · 自动派猫（Buddy 旅行派发与到站领奖）。
//!
//! 设计原则：
//!   * 只支持国内站账号（`codebuddy.cn` / `workbuddy.cn`），国际站静默跳过；
//!   * 状态机完全以服务端 `GET /activity/growth/buddy/travel/status` 的
//!     `data.state` + `data.daily_limit_reached` 为权威依据，不靠本地猜测；
//!   * 缺 `state` 或未知 `state` 一律按异常返回，绝不当成 `idle`；
//!   * 429 只视为限流可重试，不误判为当日上限；
//!   * 动态退避：旅行中已知 `arrive_at` 时等到 `arrive_at + 60s` 再查，不空轮询；
//!   * 跨日（北京时间 UTC+8）保留在途（`traveling` / `arrived`）记录，
//!     避免昨天派出的猫隔夜到站后漏领奖。

use std::collections::{BTreeMap, HashSet};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::paths::{atomic_write, workbuddy_travel_file};
use super::provider::Account;
use crate::providers::workbuddy::{self, WorkBuddyProvider};

/// 到站后宽限 60 秒再查询，避免客户端/服务端秒级时钟漂移触发 not arrived yet。
pub const ARRIVE_GRACE_MS: i64 = 60_000;
/// 即将到站 / 尚未可领奖时的复查间隔（5 分钟）。
pub const RETRY_ARRIVED_MS: i64 = 5 * 60_000;
/// 接口失败或触发限流（429）时的退避间隔（15 分钟）。
pub const RETRY_ERROR_MS: i64 = 15 * 60_000;
/// 配置关闭 / 无地点等空闲状态的重试间隔（30 分钟）。
pub const RETRY_IDLE_MS: i64 = 30 * 60_000;

/// 单个账号的派猫状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TravelPhase {
    /// 空闲，尚未派发
    Idle,
    /// 旅行中（等待到站）
    Traveling,
    /// 已到站，待领奖
    Arrived,
    /// 今日已完成（已达每日上限或今日已领完）
    Done,
    /// 无激活 Buddy（今日不再轮询）
    NoBuddy,
    /// 国际站账号不支持成长中心派猫
    Unsupported,
    /// 状态查询或操作失败（稍后重试）
    Error,
}

/// 单个 WorkBuddy 账号的派猫缓存与前端展示状态。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TravelAccountState {
    pub account_id: String,
    pub state: TravelPhase,
    #[serde(default)]
    pub location_name: String,
    /// 出发时间（Unix 毫秒，0 = 未知）
    #[serde(default)]
    pub depart_at_ms: i64,
    /// 预计到站时间（Unix 毫秒，0 = 未知）
    #[serde(default)]
    pub arrive_at_ms: i64,
    #[serde(default)]
    pub record_id: i64,
    /// 本次/今日已领或待领积分
    #[serde(default)]
    pub reward_credit: i64,
    #[serde(default)]
    pub claimed_today: bool,
    #[serde(default)]
    pub daily_limit_reached: bool,
    #[serde(default)]
    pub message: String,
    /// 上次同步时间（Unix 毫秒）
    #[serde(default)]
    pub updated_at_ms: i64,
    /// 下次后台自动检查的最早时间（Unix 毫秒，0 = 立即可查）
    #[serde(default)]
    pub next_check_at_ms: i64,
}

impl TravelAccountState {
    pub fn is_in_flight(&self) -> bool {
        matches!(self.state, TravelPhase::Traveling | TravelPhase::Arrived)
    }

    pub fn is_terminal_today(&self) -> bool {
        matches!(
            self.state,
            TravelPhase::Done | TravelPhase::NoBuddy | TravelPhase::Unsupported
        )
    }
}

/// 落盘缓存（`workbuddy_travel.json`）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TravelCache {
    /// 当前缓存归属的北京时间日期（`YYYY-MM-DD`）
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub accounts: BTreeMap<String, TravelAccountState>,
}

impl TravelCache {
    pub fn load() -> Self {
        let path = workbuddy_travel_file();
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        let path = workbuddy_travel_file();
        let text = serde_json::to_string_pretty(self)?;
        atomic_write(&path, text.as_bytes())
    }

    /// 跨日滚动：保留隔夜在途（`Traveling` / `Arrived`）记录，
    /// 清除昨天的已完成 / 无 Buddy / 异常记录，让新一天重新参与派发。
    /// 返回是否发生了状态变更。
    pub fn roll_over(&mut self, today: &str) -> bool {
        if self.date == today {
            return false;
        }
        self.date = today.to_string();
        let mut next = BTreeMap::new();
        for (id, mut entry) in std::mem::take(&mut self.accounts) {
            if entry.is_in_flight() {
                entry.claimed_today = false;
                entry.daily_limit_reached = false;
                next.insert(id, entry);
            }
        }
        self.accounts = next;
        true
    }

    /// 清理已从账号池删除的账号条目。
    pub fn prune(&mut self, valid_ids: &HashSet<String>) -> bool {
        let before = self.accounts.len();
        self.accounts.retain(|id, _| valid_ids.contains(id));
        self.accounts.len() != before
    }
}

/// 一次派猫轮次的汇总结果（返回给前端做 toast 反馈）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TravelRunOutcome {
    /// `"ok"` / `"busy"` / `"noAccounts"`
    pub status: String,
    pub departed: usize,
    pub claimed: usize,
    pub claimed_credits: i64,
    pub traveling: usize,
    pub already_done: usize,
    pub skipped: usize,
    pub errors: usize,
    pub message: String,
    pub accounts: BTreeMap<String, TravelAccountState>,
}

/// 单账号执行后的动作统计（供聚合摘要与日志落盘）。
#[derive(Debug, Clone, Default)]
pub struct AccountTravelStats {
    pub departed: bool,
    pub claimed: bool,
    pub claimed_credits: i64,
    pub departed_location: Option<String>,
}

/// 根据服务端状态决定下一步动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TravelAction {
    WaitTraveling,
    Claim,
    SkipDailyLimit,
    Depart,
    StatusError,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepartErrorKind {
    AlreadyTraveling,
    DailyLimit,
    NoBuddy,
    LocationUnavailable,
    RateLimited,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimErrorKind {
    AlreadyClaimed,
    NotArrivedYet,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TravelLocation {
    pub id: Value,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedTravelStatus {
    pub state: &'static str,
    pub location_name: String,
    pub depart_at_ms: i64,
    pub arrive_at_ms: i64,
    pub record_id: i64,
    pub reward_credit: i64,
    pub daily_limit_reached: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedTravelConfig {
    pub enabled: bool,
    pub locations: Vec<TravelLocation>,
}

/// 只接受官方明确的三态字符串；缺失或未知一律返回 `None`。
pub fn parse_travel_state(raw: Option<&str>) -> Option<&'static str> {
    match raw?.trim().to_ascii_lowercase().as_str() {
        "idle" => Some("idle"),
        "traveling" => Some("traveling"),
        "arrived" => Some("arrived"),
        _ => None,
    }
}

/// 统一时间戳为 Unix 毫秒（兼容秒级 10 位和毫秒级 13 位，<=0 返回 0）。
pub fn normalize_epoch_ms(ts: i64) -> i64 {
    if ts <= 0 {
        0
    } else if ts < 10_000_000_000 {
        ts.saturating_mul(1000)
    } else {
        ts
    }
}

pub fn decide_travel_action(state: &str, daily_limit_reached: bool) -> TravelAction {
    match state {
        "traveling" => TravelAction::WaitTraveling,
        "arrived" => TravelAction::Claim,
        "idle" if daily_limit_reached => TravelAction::SkipDailyLimit,
        "idle" => TravelAction::Depart,
        _ => TravelAction::StatusError,
    }
}

/// 判断一个账号当前是否到了需要后台轮询的时机。
pub fn is_due(entry: Option<&TravelAccountState>, now_ms: i64) -> bool {
    let Some(entry) = entry else {
        return true;
    };
    if entry.is_terminal_today() {
        return false;
    }
    now_ms >= entry.next_check_at_ms
}

/// 旅行中下次检查时间：已知未来 `arrive_at_ms` 时退避到 `arrive_at_ms + 60s`，
/// 否则 5 分钟后复查。
pub fn next_check_for_traveling(arrive_at_ms: i64, now_ms: i64) -> i64 {
    if arrive_at_ms > now_ms {
        arrive_at_ms.saturating_add(ARRIVE_GRACE_MS)
    } else {
        now_ms.saturating_add(RETRY_ARRIVED_MS)
    }
}

fn is_ok_code(http_status: u16, body: &Value) -> bool {
    if !(200..300).contains(&http_status) {
        return false;
    }
    match body.get("code").and_then(Value::as_i64) {
        Some(0) | Some(200) => true,
        _ => false,
    }
}

fn extract_error_message(http_status: u16, body: &Value) -> String {
    let msg = body
        .get("message")
        .or_else(|| body.get("msg"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(m) = msg {
        return truncate_text(m, 140);
    }
    if let Some(code) = body.get("code").and_then(Value::as_i64) {
        return format!("HTTP {http_status} (code={code})");
    }
    format!("HTTP {http_status}")
}

fn truncate_text(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let head: String = trimmed.chars().take(max_chars).collect();
        format!("{head}…")
    }
}

fn value_as_i64(v: &Value) -> i64 {
    v.as_i64()
        .or_else(|| v.as_f64().map(|f| f.round() as i64))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
        .unwrap_or(0)
}

/// 解析 `/activity/growth/buddy/travel/status` 响应。
pub fn parse_status_response(
    http_status: u16,
    body: &Value,
) -> std::result::Result<ParsedTravelStatus, String> {
    if !is_ok_code(http_status, body) {
        return Err(extract_error_message(http_status, body));
    }
    let data = body
        .get("data")
        .filter(|v| v.is_object())
        .ok_or_else(|| "旅行状态响应缺少 data 字段".to_string())?;
    let raw_state = data.get("state").and_then(Value::as_str);
    let Some(state) = parse_travel_state(raw_state) else {
        return Err(match raw_state {
            Some(v) if !v.trim().is_empty() => format!("未知旅行状态：{v}"),
            _ => "旅行状态缺少 state 字段".to_string(),
        });
    };
    let location_name = data
        .get("location")
        .and_then(|l| l.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    Ok(ParsedTravelStatus {
        state,
        location_name,
        depart_at_ms: normalize_epoch_ms(value_as_i64(&data["depart_at"])),
        arrive_at_ms: normalize_epoch_ms(value_as_i64(&data["arrive_at"])),
        record_id: value_as_i64(&data["record_id"]),
        reward_credit: value_as_i64(&data["reward_credit"]),
        daily_limit_reached: data
            .get("daily_limit_reached")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

/// 解析 `/activity/growth/buddy/travel/config` 响应。
pub fn parse_config_response(
    http_status: u16,
    body: &Value,
) -> std::result::Result<ParsedTravelConfig, String> {
    if !is_ok_code(http_status, body) {
        return Err(extract_error_message(http_status, body));
    }
    let data = body
        .get("data")
        .filter(|v| v.is_object())
        .ok_or_else(|| "旅行配置响应缺少 data 字段".to_string())?;
    let enabled_flag = data
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let locations: Vec<TravelLocation> = data
        .get("locations")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|item| {
            let id = item.get("id").cloned()?;
            if id.is_null() {
                return None;
            }
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            Some(TravelLocation { id, name })
        })
        .collect();
    Ok(ParsedTravelConfig {
        enabled: enabled_flag && !locations.is_empty(),
        locations,
    })
}

/// 分类 `/depart` 错误。注意：**裸 HTTP 429 绝不当作每日上限**，只视为限流可重试。
pub fn classify_depart_error(http_status: u16, message: &str) -> DepartErrorKind {
    let lower = message.to_ascii_lowercase();
    if lower.contains("already traveling") || message.contains("正在旅行") {
        DepartErrorKind::AlreadyTraveling
    } else if lower.contains("daily limit")
        || lower.contains("daily_limit")
        || message.contains("每日上限")
        || message.contains("今日已达")
    {
        DepartErrorKind::DailyLimit
    } else if lower.contains("no active buddy")
        || lower.contains("no buddy")
        || message.contains("没有激活")
    {
        DepartErrorKind::NoBuddy
    } else if lower.contains("location not available") || message.contains("地点不可用") {
        DepartErrorKind::LocationUnavailable
    } else if http_status == 429 {
        DepartErrorKind::RateLimited
    } else {
        DepartErrorKind::Other
    }
}

/// 分类 `/claim` 错误。
pub fn classify_claim_error(message: &str) -> ClaimErrorKind {
    let lower = message.to_ascii_lowercase();
    if lower.contains("no unclaimed travel")
        || lower.contains("daily_limit")
        || lower.contains("already claimed")
        || message.contains("已领取")
    {
        ClaimErrorKind::AlreadyClaimed
    } else if lower.contains("not arrived yet") || message.contains("尚未到达") {
        ClaimErrorKind::NotArrivedYet
    } else {
        ClaimErrorKind::Other
    }
}

fn merge_prior_claim(
    state: &mut TravelAccountState,
    prior: Option<&TravelAccountState>,
    fresh_claimed: bool,
    fresh_credits: i64,
) {
    let prev_claimed = prior.map(|p| p.claimed_today).unwrap_or(false);
    let prev_credits = if prev_claimed {
        prior.map(|p| p.reward_credit).unwrap_or(0)
    } else {
        0
    };
    state.claimed_today = prev_claimed || fresh_claimed;
    if fresh_credits > 0 {
        state.reward_credit = prev_credits.saturating_add(fresh_credits);
    } else if state.reward_credit == 0 && prev_credits > 0 {
        state.reward_credit = prev_credits;
    }
}

/// 针对单个 WorkBuddy 账号执行一次完整的派猫状态同步（必要时领奖 / 派发）。
pub async fn sync_account(
    provider: &WorkBuddyProvider,
    account: &Account,
    cred: &Value,
    prior: Option<&TravelAccountState>,
    now_ms: i64,
) -> (TravelAccountState, AccountTravelStats) {
    let mut stats = AccountTravelStats::default();
    if !workbuddy::is_cn_account(cred) {
        return (
            TravelAccountState {
                account_id: account.id.clone(),
                state: TravelPhase::Unsupported,
                location_name: String::new(),
                depart_at_ms: 0,
                arrive_at_ms: 0,
                record_id: 0,
                reward_credit: 0,
                claimed_today: false,
                daily_limit_reached: false,
                message: "国际站账号不支持派猫".to_string(),
                updated_at_ms: now_ms,
                next_check_at_ms: 0,
            },
            stats,
        );
    }

    let status = match provider.travel_status(account, cred).await {
        Ok((http, body)) => match parse_status_response(http.as_u16(), &body) {
            Ok(parsed) => parsed,
            Err(err) => {
                return (
                    make_error_state(&account.id, prior, now_ms, &format!("查询派猫状态失败：{err}")),
                    stats,
                );
            }
        },
        Err(err) => {
            return (
                make_error_state(&account.id, prior, now_ms, &format!("查询派猫状态失败：{err}")),
                stats,
            );
        }
    };

    let mut working_status = status;

    // 1) 若已到站，先领奖；领奖后再回查一次状态——若为隔夜旧行程，
    //    `daily_limit_reached` 仍为 false，可以顺手把今天的猫也派出去。
    if decide_travel_action(working_status.state, working_status.daily_limit_reached)
        == TravelAction::Claim
    {
        match provider
            .travel_claim(account, cred, working_status.record_id)
            .await
        {
            Ok((http, body)) => {
                if is_ok_code(http.as_u16(), &body) {
                    let reward = body
                        .get("data")
                        .map(|d| value_as_i64(&d["reward_credit"]))
                        .filter(|&v| v > 0)
                        .unwrap_or(working_status.reward_credit);
                    stats.claimed = true;
                    stats.claimed_credits = reward;
                } else {
                    let err_msg = extract_error_message(http.as_u16(), &body);
                    match classify_claim_error(&err_msg) {
                        ClaimErrorKind::AlreadyClaimed => {
                            stats.claimed = true;
                        }
                        ClaimErrorKind::NotArrivedYet => {
                            let mut st = TravelAccountState {
                                account_id: account.id.clone(),
                                state: TravelPhase::Arrived,
                                location_name: working_status.location_name,
                                depart_at_ms: working_status.depart_at_ms,
                                arrive_at_ms: working_status.arrive_at_ms,
                                record_id: working_status.record_id,
                                reward_credit: working_status.reward_credit,
                                claimed_today: false,
                                daily_limit_reached: working_status.daily_limit_reached,
                                message: "即将到站，稍后自动领奖".to_string(),
                                updated_at_ms: now_ms,
                                next_check_at_ms: now_ms.saturating_add(RETRY_ARRIVED_MS),
                            };
                            merge_prior_claim(&mut st, prior, false, 0);
                            return (st, stats);
                        }
                        ClaimErrorKind::Other => {
                            return (
                                make_error_state(
                                    &account.id,
                                    prior,
                                    now_ms,
                                    &format!("领取派猫奖励失败：{err_msg}"),
                                ),
                                stats,
                            );
                        }
                    }
                }
            }
            Err(err) => {
                return (
                    make_error_state(&account.id, prior, now_ms, &format!("领取派猫奖励失败：{err}")),
                    stats,
                );
            }
        }

        // 领奖后回查一次最新状态
        if let Ok((http, body)) = provider.travel_status(account, cred).await {
            if let Ok(refreshed) = parse_status_response(http.as_u16(), &body) {
                working_status = refreshed;
            } else {
                let mut done = TravelAccountState {
                    account_id: account.id.clone(),
                    state: TravelPhase::Done,
                    location_name: working_status.location_name,
                    depart_at_ms: working_status.depart_at_ms,
                    arrive_at_ms: working_status.arrive_at_ms,
                    record_id: working_status.record_id,
                    reward_credit: stats.claimed_credits,
                    claimed_today: true,
                    daily_limit_reached: true,
                    message: format_claimed_message(stats.claimed_credits),
                    updated_at_ms: now_ms,
                    next_check_at_ms: 0,
                };
                merge_prior_claim(&mut done, prior, true, stats.claimed_credits);
                return (done, stats);
            }
        } else {
            let mut done = TravelAccountState {
                account_id: account.id.clone(),
                state: TravelPhase::Done,
                location_name: working_status.location_name,
                depart_at_ms: working_status.depart_at_ms,
                arrive_at_ms: working_status.arrive_at_ms,
                record_id: working_status.record_id,
                reward_credit: stats.claimed_credits,
                claimed_today: true,
                daily_limit_reached: true,
                message: format_claimed_message(stats.claimed_credits),
                updated_at_ms: now_ms,
                next_check_at_ms: 0,
            };
            merge_prior_claim(&mut done, prior, true, stats.claimed_credits);
            return (done, stats);
        }
    }

    // 2) 按当前最新状态推进
    match decide_travel_action(working_status.state, working_status.daily_limit_reached) {
        TravelAction::WaitTraveling => {
            let mut st = TravelAccountState {
                account_id: account.id.clone(),
                state: TravelPhase::Traveling,
                location_name: working_status.location_name.clone(),
                depart_at_ms: working_status.depart_at_ms,
                arrive_at_ms: working_status.arrive_at_ms,
                record_id: working_status.record_id,
                reward_credit: working_status.reward_credit,
                claimed_today: false,
                daily_limit_reached: working_status.daily_limit_reached,
                message: if working_status.location_name.is_empty() {
                    "Buddy 旅行中".to_string()
                } else {
                    format!("前往「{}」旅行中", working_status.location_name)
                },
                updated_at_ms: now_ms,
                next_check_at_ms: next_check_for_traveling(working_status.arrive_at_ms, now_ms),
            };
            merge_prior_claim(&mut st, prior, stats.claimed, stats.claimed_credits);
            (st, stats)
        }
        TravelAction::SkipDailyLimit => {
            let mut st = TravelAccountState {
                account_id: account.id.clone(),
                state: TravelPhase::Done,
                location_name: working_status.location_name,
                depart_at_ms: working_status.depart_at_ms,
                arrive_at_ms: working_status.arrive_at_ms,
                record_id: working_status.record_id,
                reward_credit: 0,
                claimed_today: stats.claimed,
                daily_limit_reached: true,
                message: if stats.claimed {
                    format_claimed_message(stats.claimed_credits)
                } else {
                    "今日已完成派猫".to_string()
                },
                updated_at_ms: now_ms,
                next_check_at_ms: 0,
            };
            merge_prior_claim(&mut st, prior, stats.claimed, stats.claimed_credits);
            if st.claimed_today && st.reward_credit > 0 {
                st.message = format_claimed_message(st.reward_credit);
            }
            (st, stats)
        }
        TravelAction::Depart => {
            let (mut st, departed_loc) =
                try_depart_account(provider, account, cred, prior, now_ms, &stats).await;
            if let Some(loc) = departed_loc {
                stats.departed = true;
                stats.departed_location = Some(loc);
            }
            merge_prior_claim(&mut st, prior, stats.claimed, stats.claimed_credits);
            (st, stats)
        }
        TravelAction::Claim => {
            // 领完奖后依然是 arrived（极罕见）：标记到站稍后重试，不死循环
            let mut st = TravelAccountState {
                account_id: account.id.clone(),
                state: TravelPhase::Arrived,
                location_name: working_status.location_name,
                depart_at_ms: working_status.depart_at_ms,
                arrive_at_ms: working_status.arrive_at_ms,
                record_id: working_status.record_id,
                reward_credit: working_status.reward_credit,
                claimed_today: stats.claimed,
                daily_limit_reached: working_status.daily_limit_reached,
                message: "已到站，待领奖".to_string(),
                updated_at_ms: now_ms,
                next_check_at_ms: now_ms.saturating_add(RETRY_ARRIVED_MS),
            };
            merge_prior_claim(&mut st, prior, stats.claimed, stats.claimed_credits);
            (st, stats)
        }
        TravelAction::StatusError => (
            make_error_state(
                &account.id,
                prior,
                now_ms,
                &format!("未知旅行状态：{}", working_status.state),
            ),
            stats,
        ),
    }
}

async fn try_depart_account(
    provider: &WorkBuddyProvider,
    account: &Account,
    cred: &Value,
    prior: Option<&TravelAccountState>,
    now_ms: i64,
    stats: &AccountTravelStats,
) -> (TravelAccountState, Option<String>) {
    let cfg = match provider.travel_config(account, cred).await {
        Ok((http, body)) => match parse_config_response(http.as_u16(), &body) {
            Ok(parsed) => parsed,
            Err(err) => {
                return (
                    make_error_state(
                        &account.id,
                        prior,
                        now_ms,
                        &format!("获取旅行地点失败：{err}"),
                    ),
                    None,
                );
            }
        },
        Err(err) => {
            return (
                make_error_state(
                    &account.id,
                    prior,
                    now_ms,
                    &format!("获取旅行地点失败：{err}"),
                ),
                None,
            );
        }
    };

    if !cfg.enabled || cfg.locations.is_empty() {
        return (
            TravelAccountState {
                account_id: account.id.clone(),
                state: TravelPhase::Idle,
                location_name: String::new(),
                depart_at_ms: 0,
                arrive_at_ms: 0,
                record_id: 0,
                reward_credit: 0,
                claimed_today: stats.claimed,
                daily_limit_reached: false,
                message: "当前暂无可用旅行地点".to_string(),
                updated_at_ms: now_ms,
                next_check_at_ms: now_ms.saturating_add(RETRY_IDLE_MS),
            },
            None,
        );
    }

    for loc in &cfg.locations {
        match provider.travel_depart(account, cred, &loc.id).await {
            Ok((http, body)) => {
                if is_ok_code(http.as_u16(), &body) {
                    // 派发成功后拉一次 status 拿到精确的 arrive_at / record_id
                    let refreshed = provider
                        .travel_status(account, cred)
                        .await
                        .ok()
                        .and_then(|(s, b)| parse_status_response(s.as_u16(), &b).ok());
                    let loc_name = refreshed
                        .as_ref()
                        .map(|r| r.location_name.clone())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| loc.name.clone());
                    let arrive_at_ms = refreshed.as_ref().map(|r| r.arrive_at_ms).unwrap_or(0);
                    let depart_at_ms = refreshed.as_ref().map(|r| r.depart_at_ms).unwrap_or(now_ms);
                    let record_id = refreshed.as_ref().map(|r| r.record_id).unwrap_or(0);
                    let state = TravelAccountState {
                        account_id: account.id.clone(),
                        state: TravelPhase::Traveling,
                        location_name: loc_name.clone(),
                        depart_at_ms,
                        arrive_at_ms,
                        record_id,
                        reward_credit: 0,
                        claimed_today: stats.claimed,
                        daily_limit_reached: false,
                        message: if loc_name.is_empty() {
                            "已派出旅行".to_string()
                        } else {
                            format!("已派出前往「{loc_name}」")
                        },
                        updated_at_ms: now_ms,
                        next_check_at_ms: next_check_for_traveling(arrive_at_ms, now_ms),
                    };
                    return (state, Some(loc_name));
                }

                let err_msg = extract_error_message(http.as_u16(), &body);
                match classify_depart_error(http.as_u16(), &err_msg) {
                    DepartErrorKind::LocationUnavailable => {
                        // 尝试下一个地点
                        continue;
                    }
                    DepartErrorKind::AlreadyTraveling => {
                        let refreshed = provider
                            .travel_status(account, cred)
                            .await
                            .ok()
                            .and_then(|(s, b)| parse_status_response(s.as_u16(), &b).ok());
                        let loc_name = refreshed
                            .as_ref()
                            .map(|r| r.location_name.clone())
                            .unwrap_or_default();
                        let arrive_at_ms = refreshed.as_ref().map(|r| r.arrive_at_ms).unwrap_or(0);
                        let depart_at_ms = refreshed.as_ref().map(|r| r.depart_at_ms).unwrap_or(0);
                        let record_id = refreshed.as_ref().map(|r| r.record_id).unwrap_or(0);
                        return (
                            TravelAccountState {
                                account_id: account.id.clone(),
                                state: TravelPhase::Traveling,
                                location_name: loc_name.clone(),
                                depart_at_ms,
                                arrive_at_ms,
                                record_id,
                                reward_credit: 0,
                                claimed_today: stats.claimed,
                                daily_limit_reached: false,
                                message: if loc_name.is_empty() {
                                    "Buddy 旅行中".to_string()
                                } else {
                                    format!("前往「{loc_name}」旅行中")
                                },
                                updated_at_ms: now_ms,
                                next_check_at_ms: next_check_for_traveling(arrive_at_ms, now_ms),
                            },
                            None,
                        );
                    }
                    DepartErrorKind::DailyLimit => {
                        return (
                            TravelAccountState {
                                account_id: account.id.clone(),
                                state: TravelPhase::Done,
                                location_name: String::new(),
                                depart_at_ms: 0,
                                arrive_at_ms: 0,
                                record_id: 0,
                                reward_credit: 0,
                                claimed_today: stats.claimed,
                                daily_limit_reached: true,
                                message: "今日已达派猫上限".to_string(),
                                updated_at_ms: now_ms,
                                next_check_at_ms: 0,
                            },
                            None,
                        );
                    }
                    DepartErrorKind::NoBuddy => {
                        return (
                            TravelAccountState {
                                account_id: account.id.clone(),
                                state: TravelPhase::NoBuddy,
                                location_name: String::new(),
                                depart_at_ms: 0,
                                arrive_at_ms: 0,
                                record_id: 0,
                                reward_credit: 0,
                                claimed_today: false,
                                daily_limit_reached: false,
                                message: "当前账号暂无 Buddy，需先在客户端启用成长中心".to_string(),
                                updated_at_ms: now_ms,
                                next_check_at_ms: 0,
                            },
                            None,
                        );
                    }
                    DepartErrorKind::RateLimited => {
                        return (
                            make_error_state(
                                &account.id,
                                prior,
                                now_ms,
                                "派猫请求过于频繁（429），稍后自动重试",
                            ),
                            None,
                        );
                    }
                    DepartErrorKind::Other => {
                        return (
                            make_error_state(
                                &account.id,
                                prior,
                                now_ms,
                                &format!("派出失败：{err_msg}"),
                            ),
                            None,
                        );
                    }
                }
            }
            Err(err) => {
                return (
                    make_error_state(&account.id, prior, now_ms, &format!("派出失败：{err}")),
                    None,
                );
            }
        }
    }

    (
        TravelAccountState {
            account_id: account.id.clone(),
            state: TravelPhase::Idle,
            location_name: String::new(),
            depart_at_ms: 0,
            arrive_at_ms: 0,
            record_id: 0,
            reward_credit: 0,
            claimed_today: stats.claimed,
            daily_limit_reached: false,
            message: "所有候选旅行地点当前均不可用，稍后重试".to_string(),
            updated_at_ms: now_ms,
            next_check_at_ms: now_ms.saturating_add(RETRY_IDLE_MS),
        },
        None,
    )
}

fn make_error_state(
    account_id: &str,
    prior: Option<&TravelAccountState>,
    now_ms: i64,
    message: &str,
) -> TravelAccountState {
    let mut st = TravelAccountState {
        account_id: account_id.to_string(),
        state: TravelPhase::Error,
        location_name: prior.map(|p| p.location_name.clone()).unwrap_or_default(),
        depart_at_ms: prior.map(|p| p.depart_at_ms).unwrap_or(0),
        arrive_at_ms: prior.map(|p| p.arrive_at_ms).unwrap_or(0),
        record_id: prior.map(|p| p.record_id).unwrap_or(0),
        reward_credit: prior.map(|p| p.reward_credit).unwrap_or(0),
        claimed_today: prior.map(|p| p.claimed_today).unwrap_or(false),
        daily_limit_reached: prior.map(|p| p.daily_limit_reached).unwrap_or(false),
        message: message.to_string(),
        updated_at_ms: now_ms,
        next_check_at_ms: now_ms.saturating_add(RETRY_ERROR_MS),
    };
    if st.message.is_empty() {
        st.message = "派猫状态同步失败".to_string();
    }
    st
}

fn format_claimed_message(credits: i64) -> String {
    if credits > 0 {
        format!("已领派猫奖励 +{credits} 积分")
    } else {
        "已领取派猫奖励".to_string()
    }
}

/// 生成给前端 toast 使用的简洁汇总文案。
pub fn summarize_outcome(
    departed: usize,
    claimed: usize,
    claimed_credits: i64,
    traveling: usize,
    already_done: usize,
    skipped: usize,
    errors: usize,
) -> String {
    let mut parts = Vec::new();
    if claimed > 0 {
        if claimed_credits > 0 {
            parts.push(format!("领奖 {claimed} 个（+{claimed_credits} 积分）"));
        } else {
            parts.push(format!("领奖 {claimed} 个"));
        }
    }
    if departed > 0 {
        parts.push(format!("已派出 {departed} 只"));
    }
    if traveling > 0 && departed == 0 {
        parts.push(format!("{traveling} 只旅行中"));
    }
    if already_done > 0 && claimed == 0 && departed == 0 {
        parts.push(format!("{already_done} 个今日已完成"));
    }
    if skipped > 0 && parts.is_empty() {
        parts.push(format!("跳过 {skipped} 个"));
    }
    if errors > 0 {
        parts.push(format!("{errors} 个失败"));
    }
    if parts.is_empty() {
        "派猫状态已同步".to_string()
    } else {
        format!("派猫：{}", parts.join(" · "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn 状态解析只认官方三态_缺失与未知返回none() {
        assert_eq!(parse_travel_state(Some("idle")), Some("idle"));
        assert_eq!(parse_travel_state(Some(" TRAVELING ")), Some("traveling"));
        assert_eq!(parse_travel_state(Some("Arrived")), Some("arrived"));
        assert_eq!(parse_travel_state(Some("")), None);
        assert_eq!(parse_travel_state(Some("paused")), None);
        assert_eq!(parse_travel_state(None), None);
    }

    #[test]
    fn 状态机决策严格按三态与每日上限分流() {
        assert_eq!(decide_travel_action("traveling", false), TravelAction::WaitTraveling);
        assert_eq!(decide_travel_action("traveling", true), TravelAction::WaitTraveling);
        assert_eq!(decide_travel_action("arrived", false), TravelAction::Claim);
        assert_eq!(decide_travel_action("arrived", true), TravelAction::Claim);
        assert_eq!(decide_travel_action("idle", true), TravelAction::SkipDailyLimit);
        assert_eq!(decide_travel_action("idle", false), TravelAction::Depart);
        assert_eq!(decide_travel_action("mystery", false), TravelAction::StatusError);
    }

    #[test]
    fn 状态响应解析兼容真实线上载荷并把秒转毫秒() {
        let body = json!({
            "code": 0,
            "data": {
                "arrive_at": 1793092494,
                "buddy_id": 22709497,
                "daily_limit_reached": false,
                "depart_at": 1793088894,
                "location": { "id": 1, "name": "咖啡馆" },
                "record_id": 32293755,
                "reward_credit": 6,
                "state": "arrived"
            },
            "msg": "OK"
        });
        let parsed = parse_status_response(200, &body).expect("应能解析真实载荷");
        assert_eq!(parsed.state, "arrived");
        assert_eq!(parsed.location_name, "咖啡馆");
        assert_eq!(parsed.depart_at_ms, 1_793_088_894_000);
        assert_eq!(parsed.arrive_at_ms, 1_793_092_494_000);
        assert_eq!(parsed.record_id, 32_293_755);
        assert_eq!(parsed.reward_credit, 6);
        assert!(!parsed.daily_limit_reached);
    }

    #[test]
    fn 状态响应缺state时报错不当作idle() {
        let body = json!({ "code": 0, "data": { "daily_limit_reached": false } });
        let err = parse_status_response(200, &body).unwrap_err();
        assert!(err.contains("state"), "错误信息应点明缺少 state：{err}");
    }

    #[test]
    fn 配置响应无enabled字段时默认启用且提取地点列表() {
        let body = json!({
            "code": 0,
            "data": {
                "locations": [
                    { "id": 11, "name": "职场的朋友演播厅" },
                    { "id": 1, "name": "咖啡馆" }
                ]
            }
        });
        let cfg = parse_config_response(200, &body).expect("应能解析配置");
        assert!(cfg.enabled);
        assert_eq!(cfg.locations.len(), 2);
        assert_eq!(cfg.locations[0].id, json!(11));
        assert_eq!(cfg.locations[0].name, "职场的朋友演播厅");
    }

    #[test]
    fn 派发错误分类不把裸429当每日上限() {
        assert_eq!(
            classify_depart_error(429, "too many requests"),
            DepartErrorKind::RateLimited
        );
        assert_eq!(
            classify_depart_error(200, "daily limit reached"),
            DepartErrorKind::DailyLimit
        );
        assert_eq!(
            classify_depart_error(200, "buddy is already traveling"),
            DepartErrorKind::AlreadyTraveling
        );
        assert_eq!(
            classify_depart_error(200, "no active buddy found"),
            DepartErrorKind::NoBuddy
        );
        assert_eq!(
            classify_depart_error(200, "location not available right now"),
            DepartErrorKind::LocationUnavailable
        );
    }

    #[test]
    fn 跨日滚动保留在途旅行与待领奖_清理昨日终态() {
        let mut cache = TravelCache {
            date: "2026-12-22".to_string(),
            accounts: BTreeMap::from([
                (
                    "a-traveling".to_string(),
                    TravelAccountState {
                        account_id: "a-traveling".to_string(),
                        state: TravelPhase::Traveling,
                        location_name: "咖啡馆".to_string(),
                        depart_at_ms: 1000,
                        arrive_at_ms: 5000,
                        record_id: 99,
                        reward_credit: 0,
                        claimed_today: true,
                        daily_limit_reached: true,
                        message: "旅行中".to_string(),
                        updated_at_ms: 1000,
                        next_check_at_ms: 65_000,
                    },
                ),
                (
                    "b-arrived".to_string(),
                    TravelAccountState {
                        account_id: "b-arrived".to_string(),
                        state: TravelPhase::Arrived,
                        location_name: "古镇客栈".to_string(),
                        depart_at_ms: 1000,
                        arrive_at_ms: 4000,
                        record_id: 100,
                        reward_credit: 8,
                        claimed_today: false,
                        daily_limit_reached: false,
                        message: "已到站".to_string(),
                        updated_at_ms: 4000,
                        next_check_at_ms: 5000,
                    },
                ),
                (
                    "c-done".to_string(),
                    TravelAccountState {
                        account_id: "c-done".to_string(),
                        state: TravelPhase::Done,
                        location_name: String::new(),
                        depart_at_ms: 0,
                        arrive_at_ms: 0,
                        record_id: 0,
                        reward_credit: 6,
                        claimed_today: true,
                        daily_limit_reached: true,
                        message: "今日已完成".to_string(),
                        updated_at_ms: 2000,
                        next_check_at_ms: 0,
                    },
                ),
                (
                    "d-nobuddy".to_string(),
                    TravelAccountState {
                        account_id: "d-nobuddy".to_string(),
                        state: TravelPhase::NoBuddy,
                        location_name: String::new(),
                        depart_at_ms: 0,
                        arrive_at_ms: 0,
                        record_id: 0,
                        reward_credit: 0,
                        claimed_today: false,
                        daily_limit_reached: false,
                        message: "无 Buddy".to_string(),
                        updated_at_ms: 2000,
                        next_check_at_ms: 0,
                    },
                ),
            ]),
        };

        assert!(cache.roll_over("2026-12-23"));
        assert_eq!(cache.date, "2026-12-23");
        assert!(cache.accounts.contains_key("a-traveling"));
        assert!(cache.accounts.contains_key("b-arrived"));
        assert!(!cache.accounts.contains_key("c-done"));
        assert!(!cache.accounts.contains_key("d-nobuddy"));
        let traveling = &cache.accounts["a-traveling"];
        assert!(!traveling.claimed_today);
        assert!(!traveling.daily_limit_reached);
        assert_eq!(traveling.arrive_at_ms, 5000);
    }

    #[test]
    fn 动态退避在旅行未到站前不重复轮询_到站加60秒后到期() {
        let now = 1_000_000;
        let arrive = 2_000_000;
        let next = next_check_for_traveling(arrive, now);
        assert_eq!(next, arrive + ARRIVE_GRACE_MS);

        let entry = TravelAccountState {
            account_id: "acc1".to_string(),
            state: TravelPhase::Traveling,
            location_name: "咖啡馆".to_string(),
            depart_at_ms: now,
            arrive_at_ms: arrive,
            record_id: 1,
            reward_credit: 0,
            claimed_today: false,
            daily_limit_reached: false,
            message: String::new(),
            updated_at_ms: now,
            next_check_at_ms: next,
        };
        assert!(!is_due(Some(&entry), arrive));
        assert!(!is_due(Some(&entry), arrive + ARRIVE_GRACE_MS - 1));
        assert!(is_due(Some(&entry), arrive + ARRIVE_GRACE_MS));
    }

    #[test]
    fn 终态当日不再轮询() {
        for phase in [TravelPhase::Done, TravelPhase::NoBuddy, TravelPhase::Unsupported] {
            let entry = TravelAccountState {
                account_id: "acc".to_string(),
                state: phase,
                location_name: String::new(),
                depart_at_ms: 0,
                arrive_at_ms: 0,
                record_id: 0,
                reward_credit: 0,
                claimed_today: false,
                daily_limit_reached: true,
                message: String::new(),
                updated_at_ms: 1000,
                next_check_at_ms: 0,
            };
            assert!(!is_due(Some(&entry), i64::MAX));
        }
    }

    #[test]
    fn 汇总文案优先展示领奖与派发() {
        assert_eq!(
            summarize_outcome(1, 1, 6, 1, 0, 0, 0),
            "派猫：领奖 1 个（+6 积分） · 已派出 1 只"
        );
        assert_eq!(summarize_outcome(0, 0, 0, 2, 0, 0, 0), "派猫：2 只旅行中");
        assert_eq!(summarize_outcome(0, 0, 0, 0, 2, 0, 0), "派猫：2 个今日已完成");
    }

    #[test]
    fn 国内外域名判断支持workbuddy与codebuddy并排除国际站() {
        assert!(workbuddy::is_cn_account(&json!({})));
        assert!(workbuddy::is_cn_account(&json!({ "domain": "" })));
        assert!(workbuddy::is_cn_account(&json!({ "domain": "www.codebuddy.cn" })));
        assert!(workbuddy::is_cn_account(&json!({ "domain": "www.workbuddy.cn" })));
        assert!(!workbuddy::is_cn_account(&json!({ "domain": "www.codebuddy.ai" })));
        assert!(!workbuddy::is_cn_account(&json!({ "domain": "codebuddy.ai" })));
    }
}
