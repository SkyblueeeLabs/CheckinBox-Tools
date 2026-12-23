//! 自动切号判定与运行时状态。
//!
//! 本模块只做「要不要切、切给谁」的纯判定与每个平台的运行时状态记录，
//! 不直接触碰客户端进程 / 凭据文件。平台差异一律通过
//! `client_switch::is_switchable` 与 `chat_sync::supports` 判断，
//! 本文件内不写任何 `#[cfg(...)]` 平台分支。

use std::cmp::Ordering;
use std::collections::HashMap;

use serde::Serialize;

use super::config::{
    AutoSwitchAccountScope, AutoSwitchConfig, AutoSwitchOfflineMode, AutoSwitchOrder,
    AutoSwitchRunningMode,
};

/// 自动切号成功后的冷却时间：10 分钟内不再次自动切换。
pub const SWITCH_COOLDOWN_MS: i64 = 10 * 60_000;
/// 用户手动切号后的保护时间：30 分钟内不触发自动切号。
pub const MANUAL_GUARD_MS: i64 = 30 * 60_000;
/// 连续失败达到此次数后暂停该平台的自动切号。
pub const MAX_CONSECUTIVE_FAILURES: u32 = 2;

/// 该平台在当前环境下是否开放自动切号。
///
/// 先要求平台本身支持「写凭据切号」，再按会话共享能力细分：
/// - minimax / qoder / codearts：本地会话跨账号共享，不需要迁移；
/// - workbuddy：需要 `chat_sync::supports` 支持会话迁移；
/// - trae：同样依赖 `chat_sync::supports`（Windows 可用，macOS 受 SIP 限制不可用）；
/// - miaoshou 以及其它不可切号平台一律不开放。
pub fn supports(provider: &str) -> bool {
    if !crate::core::client_switch::is_switchable(provider) {
        return false;
    }
    match provider {
        "minimax" | "qoder" | "codearts" => true,
        "workbuddy" => crate::core::chat_sync::supports("workbuddy"),
        "trae" => crate::core::chat_sync::supports("trae"),
        _ => false,
    }
}

/// 平台不开放自动切号时，给界面一句准确的原因（None 表示已开放）。
pub fn unsupported_reason(provider: &str) -> Option<&'static str> {
    if provider == "trae" && !supports("trae") {
        return Some("macOS 受 SIP 限制无法读取 Trae 会话库密钥，换号无法同步会话，不开放自动切号");
    }
    if provider == "miaoshou" {
        return Some("妙手暂不做会话同步，自动切号后无法查看原账号对话，不开放自动切号");
    }
    None
}

/// 暴露给前端的运行时状态视图。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoSwitchRuntimeView {
    /// 当前暂停原因（连续失败等），None 表示未暂停。
    pub paused_reason: Option<String>,
    /// 连续自动切号失败次数。
    pub consecutive_failures: u32,
    /// 最近一次自动切号成功时间（毫秒时间戳）。
    pub last_switch_at_ms: Option<i64>,
}

/// 参与判定的账号快照（当前账号与候选账号共用）。
#[derive(Debug, Clone)]
pub struct CandidateAccount {
    pub account_id: String,
    pub label: String,
    /// 剩余总积分。
    pub remaining: f64,
    /// 最早到期的积分时间（毫秒时间戳），None 表示没有已识别的到期信息。
    pub earliest_expire_ms: Option<i64>,
    /// 最近使用时间（毫秒时间戳，用于并列时优先更久未使用的账号）。
    pub last_used: i64,
    /// 该账号是否可以作为切换目标（同步链路可用）。
    pub switchable_target: bool,
    /// 账号所属域名分区，相同分区内才允许互切。
    pub domain_zone: Option<String>,
    /// 该账号积分读取是否出错。
    pub has_error: bool,
}

/// 一次自动切号判定的全部输入。
#[derive(Debug, Clone)]
pub struct EvaluationInput {
    pub provider: String,
    pub config: AutoSwitchConfig,
    pub client_running: bool,
    pub chat_sync_enabled: bool,
    pub current: Option<CandidateAccount>,
    pub candidates: Vec<CandidateAccount>,
    pub now_ms: i64,
}

/// 判定结果。
#[derive(Debug, Clone, PartialEq)]
pub enum SwitchDecision {
    /// 本次不切换，附带机器可读原因。
    Skip { reason: &'static str },
    /// 当前账号低于阈值但没有合格候选。
    NoCandidate {
        current_id: String,
        current_label: String,
        current_remaining: f64,
        threshold: u32,
    },
    /// 应当切换到目标账号。
    Trigger {
        from_id: String,
        from_label: String,
        from_remaining: f64,
        to_id: String,
        to_label: String,
        to_remaining: f64,
        threshold: u32,
        launch_client: bool,
        use_countdown: bool,
        countdown_secs: u32,
    },
}

/// 倒计时期间用户的选择。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountdownChoice {
    Pending,
    Cancelled,
    ConfirmNow,
}

/// 单个平台的运行时状态。
#[derive(Debug, Clone, Default)]
struct ProviderRuntime {
    last_switch_at_ms: Option<i64>,
    manual_switch_at_ms: Option<i64>,
    consecutive_failures: u32,
    paused_reason: Option<String>,
    cancelled_source_account_id: Option<String>,
    exhausted_notified_account_id: Option<String>,
    /// (countdown_id, source_account_id, choice)
    active_countdown: Option<(String, String, CountdownChoice)>,
}

/// 按平台维护的自动切号运行时状态管理器。
#[derive(Debug, Default)]
pub struct AutoSwitchRuntime {
    providers: HashMap<String, ProviderRuntime>,
}

impl AutoSwitchRuntime {
    /// 获取某平台的运行时视图。
    pub fn view(&self, provider: &str) -> AutoSwitchRuntimeView {
        match self.providers.get(provider) {
            Some(rt) => AutoSwitchRuntimeView {
                paused_reason: rt.paused_reason.clone(),
                consecutive_failures: rt.consecutive_failures,
                last_switch_at_ms: rt.last_switch_at_ms,
            },
            None => AutoSwitchRuntimeView::default(),
        }
    }

    /// 执行一次自动切号判定。
    pub fn evaluate(&mut self, input: &EvaluationInput) -> SwitchDecision {
        // 1. 平台是否开放
        if !supports(&input.provider) {
            return SwitchDecision::Skip {
                reason: "unsupported",
            };
        }
        // 2. 配置是否开启
        if !input.config.enabled {
            return SwitchDecision::Skip { reason: "disabled" };
        }
        // 3. WorkBuddy 必须开启会话同步，否则换号会丢失当前对话归属
        if input.provider == "workbuddy" && !input.chat_sync_enabled {
            return SwitchDecision::Skip {
                reason: "chat_sync_required",
            };
        }

        let rt = self.providers.entry(input.provider.clone()).or_default();

        // 4. 连续失败暂停中
        if rt.paused_reason.is_some() {
            return SwitchDecision::Skip {
                reason: "paused_failures",
            };
        }
        // 5. 客户端未检测到登录账号
        let Some(current) = &input.current else {
            return SwitchDecision::Skip {
                reason: "no_client_login",
            };
        };
        // 6. 当前账号积分异常
        if current.has_error || !current.remaining.is_finite() {
            return SwitchDecision::Skip {
                reason: "current_error",
            };
        }
        // 7. 账号已变化：清理绑定在旧账号上的取消 / 耗尽通知去重记录
        if rt
            .cancelled_source_account_id
            .as_deref()
            .is_some_and(|id| id != current.account_id)
        {
            rt.cancelled_source_account_id = None;
        }
        if rt
            .exhausted_notified_account_id
            .as_deref()
            .is_some_and(|id| id != current.account_id)
        {
            rt.exhausted_notified_account_id = None;
        }
        // 8. 仍在阈值及以上：仅严格低于阈值才触发，顺带清掉耗尽通知去重
        if current.remaining >= input.config.threshold as f64 {
            rt.exhausted_notified_account_id = None;
            return SwitchDecision::Skip {
                reason: "above_threshold",
            };
        }
        // 9. 用户对当前账号取消过本次倒计时
        if rt.cancelled_source_account_id.as_deref() == Some(current.account_id.as_str()) {
            return SwitchDecision::Skip {
                reason: "cancelled_for_current",
            };
        }
        // 10. 手动切号保护期
        if let Some(at) = rt.manual_switch_at_ms {
            if input.now_ms.saturating_sub(at) < MANUAL_GUARD_MS {
                return SwitchDecision::Skip {
                    reason: "manual_guard",
                };
            }
        }
        // 11. 自动切号冷却期
        if let Some(at) = rt.last_switch_at_ms {
            if input.now_ms.saturating_sub(at) < SWITCH_COOLDOWN_MS {
                return SwitchDecision::Skip {
                    reason: "cooldown",
                };
            }
        }

        // 12. 客户端运行状态与离线模式
        let (launch_client, use_countdown) = if input.client_running {
            (
                true,
                input.config.running_mode == AutoSwitchRunningMode::Countdown,
            )
        } else {
            // Trae 离线写会话需要客户端进程内密钥，未运行时一律跳过
            if input.provider == "trae"
                || input.config.offline_mode == AutoSwitchOfflineMode::Skip
            {
                return SwitchDecision::Skip {
                    reason: "offline_skip",
                };
            }
            match input.config.offline_mode {
                AutoSwitchOfflineMode::SilentWrite => (false, false),
                AutoSwitchOfflineMode::SwitchAndLaunch => (true, false),
                AutoSwitchOfflineMode::Skip => unreachable!("Skip 已在上面返回"),
            }
        };

        // 13. 选择最优候选
        let Some(best) = select_best_candidate(current, &input.candidates, &input.config, input.now_ms)
        else {
            // 14. 暂无合格候选
            return SwitchDecision::NoCandidate {
                current_id: current.account_id.clone(),
                current_label: current.label.clone(),
                current_remaining: current.remaining,
                threshold: input.config.threshold,
            };
        };

        // 15. 触发切换
        SwitchDecision::Trigger {
            from_id: current.account_id.clone(),
            from_label: current.label.clone(),
            from_remaining: current.remaining,
            to_id: best.account_id.clone(),
            to_label: best.label.clone(),
            to_remaining: best.remaining,
            threshold: input.config.threshold,
            launch_client,
            use_countdown,
            countdown_secs: input.config.countdown_secs,
        }
    }

    /// 记录「当前账号已耗尽提示过」，同一账号只通知一次。
    pub fn mark_exhausted_notified(&mut self, provider: &str, account_id: &str) -> bool {
        let rt = self.providers.entry(provider.to_string()).or_default();
        if rt.exhausted_notified_account_id.as_deref() == Some(account_id) {
            return false;
        }
        rt.exhausted_notified_account_id = Some(account_id.to_string());
        true
    }

    /// 开始一段切换前倒计时。
    pub fn begin_countdown(&mut self, provider: &str, countdown_id: String, source_account_id: String) {
        let rt = self.providers.entry(provider.to_string()).or_default();
        rt.active_countdown = Some((countdown_id, source_account_id, CountdownChoice::Pending));
    }

    /// 查询指定倒计时的用户选择。
    pub fn countdown_choice(&self, provider: &str, countdown_id: &str) -> Option<CountdownChoice> {
        let rt = self.providers.get(provider)?;
        let (id, _, choice) = rt.active_countdown.as_ref()?;
        if id == countdown_id {
            Some(*choice)
        } else {
            None
        }
    }

    /// 用户点了「取消本次」：记录取消，并把来源账号绑定为不再自动切换。
    pub fn cancel_countdown(&mut self, provider: &str, countdown_id: &str) -> bool {
        let rt = self.providers.entry(provider.to_string()).or_default();
        let mut bound_source = None;
        if let Some((id, source, choice)) = rt.active_countdown.as_mut() {
            if id == countdown_id {
                *choice = CountdownChoice::Cancelled;
                bound_source = Some(source.clone());
            }
        }
        match bound_source {
            Some(source) => {
                rt.cancelled_source_account_id = Some(source);
                true
            }
            None => false,
        }
    }

    /// 用户点了「立即切换」。
    pub fn confirm_countdown_now(&mut self, provider: &str, countdown_id: &str) -> bool {
        let rt = self.providers.entry(provider.to_string()).or_default();
        if let Some((id, _, choice)) = rt.active_countdown.as_mut() {
            if id == countdown_id {
                *choice = CountdownChoice::ConfirmNow;
                return true;
            }
        }
        false
    }

    /// 倒计时结束（已执行或已取消后清理）。
    pub fn finish_countdown(&mut self, provider: &str, countdown_id: &str) {
        let rt = self.providers.entry(provider.to_string()).or_default();
        let matches = rt
            .active_countdown
            .as_ref()
            .is_some_and(|(id, _, _)| id == countdown_id);
        if matches {
            rt.active_countdown = None;
        }
    }

    /// 记录一次自动切号成功：更新时间戳并清空失败 / 取消 / 去重状态。
    pub fn record_auto_switch_success(&mut self, provider: &str, now_ms: i64) {
        let rt = self.providers.entry(provider.to_string()).or_default();
        rt.last_switch_at_ms = Some(now_ms);
        rt.consecutive_failures = 0;
        rt.paused_reason = None;
        rt.cancelled_source_account_id = None;
        rt.exhausted_notified_account_id = None;
    }

    /// 记录一次自动切号失败；达到上限后暂停并返回 true。
    pub fn record_auto_switch_failure(&mut self, provider: &str, reason: &str) -> bool {
        let rt = self.providers.entry(provider.to_string()).or_default();
        rt.consecutive_failures = rt.consecutive_failures.saturating_add(1);
        if rt.consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
            rt.paused_reason = Some(format!(
                "连续 {} 次自动切号失败，已暂停：{}",
                rt.consecutive_failures, reason
            ));
            true
        } else {
            false
        }
    }

    /// 记录一次用户手动切号：进入保护期并清空取消 / 失败暂停状态。
    pub fn record_manual_switch(&mut self, provider: &str, now_ms: i64) {
        let rt = self.providers.entry(provider.to_string()).or_default();
        rt.manual_switch_at_ms = Some(now_ms);
        rt.cancelled_source_account_id = None;
        rt.consecutive_failures = 0;
        rt.paused_reason = None;
    }

    /// 用户手动恢复被暂停的自动切号。
    pub fn resume(&mut self, provider: &str) {
        let rt = self.providers.entry(provider.to_string()).or_default();
        rt.consecutive_failures = 0;
        rt.paused_reason = None;
        rt.cancelled_source_account_id = None;
        rt.exhausted_notified_account_id = None;
    }

    /// 用户主动修改自动切号配置（开关/阈值/选项）时重置保护与冷却窗口，让新配置立即可验证生效。
    pub fn reset_on_config_change(&mut self, provider: &str) {
        let rt = self.providers.entry(provider.to_string()).or_default();
        rt.consecutive_failures = 0;
        rt.paused_reason = None;
        rt.cancelled_source_account_id = None;
        rt.exhausted_notified_account_id = None;
        rt.manual_switch_at_ms = None;
        rt.last_switch_at_ms = None;
    }
}

/// 在候选账号中挑出满足全部条件的最优目标。
fn select_best_candidate<'a>(
    current: &CandidateAccount,
    candidates: &'a [CandidateAccount],
    config: &AutoSwitchConfig,
    now_ms: i64,
) -> Option<&'a CandidateAccount> {
    let threshold = config.threshold as f64;
    let mut eligible: Vec<&'a CandidateAccount> = candidates
        .iter()
        .filter(|c| {
            // 不能切回当前账号
            c.account_id != current.account_id
                // 目标账号必须支持切号同步
                && c.switchable_target
                // 目标账号积分必须正常
                && !c.has_error
                && c.remaining.is_finite()
                // 滞回：目标必须严格高于阈值（防止阈值附近来回切）
                && c.remaining > threshold
                // 滞回：目标必须严格高于当前余额
                && c.remaining > current.remaining
        })
        .filter(|c| match (&current.domain_zone, &c.domain_zone) {
            // 两边都有分区信息时要求同分区（忽略大小写）
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => true,
        })
        .filter(|c| {
            if config.account_scope == AutoSwitchAccountScope::Selected {
                config.selected_account_ids.contains(&c.account_id)
            } else {
                true
            }
        })
        .collect();

    match config.order {
        AutoSwitchOrder::RemainingDesc => {
            eligible.sort_by(|a, b| {
                b.remaining
                    .total_cmp(&a.remaining)
                    .then_with(|| a.last_used.cmp(&b.last_used))
                    .then_with(|| a.account_id.cmp(&b.account_id))
            });
        }
        AutoSwitchOrder::ExpiringFirst => {
            eligible.sort_by(|a, b| compare_expiring(a, b, now_ms));
        }
    }

    eligible.into_iter().next()
}

/// ExpiringFirst 排序：有未来到期时间者优先，到期时间越近越优先；
/// 之后按余额降序、最近使用升序、账号 id 升序兜底。
fn compare_expiring(a: &CandidateAccount, b: &CandidateAccount, now_ms: i64) -> Ordering {
    let expiry_key = |c: &CandidateAccount| -> Option<i64> {
        match c.earliest_expire_ms {
            Some(ts) if ts > now_ms => Some(ts),
            _ => None,
        }
    };
    let by_expiry = match (expiry_key(a), expiry_key(b)) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    };
    by_expiry
        .then_with(|| b.remaining.total_cmp(&a.remaining))
        .then_with(|| a.last_used.cmp(&b.last_used))
        .then_with(|| a.account_id.cmp(&b.account_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_000_000_000;

    fn enabled_config() -> AutoSwitchConfig {
        AutoSwitchConfig {
            enabled: true,
            threshold: 20,
            ..Default::default()
        }
    }

    fn account(id: &str, remaining: f64) -> CandidateAccount {
        CandidateAccount {
            account_id: id.to_string(),
            label: format!("label-{id}"),
            remaining,
            earliest_expire_ms: None,
            last_used: 0,
            switchable_target: true,
            domain_zone: None,
            has_error: false,
        }
    }

    fn base_input(provider: &str, current: CandidateAccount, candidates: Vec<CandidateAccount>) -> EvaluationInput {
        EvaluationInput {
            provider: provider.to_string(),
            config: enabled_config(),
            client_running: true,
            chat_sync_enabled: true,
            current: Some(current),
            candidates,
            now_ms: NOW,
        }
    }

    fn skip_reason(decision: SwitchDecision) -> &'static str {
        match decision {
            SwitchDecision::Skip { reason } => reason,
            other => panic!("expected Skip, got {:?}", other),
        }
    }

    #[test]
    fn platform_eligibility_excludes_miaoshou_and_supports_shared_providers() {
        assert!(supports("minimax"));
        assert!(supports("qoder"));
        assert!(supports("codearts"));
        assert!(supports("workbuddy"));
        assert!(!supports("miaoshou"));
        assert!(!supports("unknown"));
        assert_eq!(unsupported_reason("miaoshou").is_some(), true);
        assert!(unsupported_reason("minimax").is_none());
        assert!(unsupported_reason("workbuddy").is_none());
        // trae 的可用性与 chat_sync 一致（mac 不可用，Win 可用）
        assert_eq!(supports("trae"), crate::core::chat_sync::supports("trae"));
        assert_eq!(
            unsupported_reason("trae").is_some(),
            !crate::core::chat_sync::supports("trae")
        );
    }

    #[test]
    fn workbuddy_requires_chat_sync_enabled() {
        let mut rt = AutoSwitchRuntime::default();
        let mut input = base_input("workbuddy", account("a", 5.0), vec![account("b", 100.0)]);
        input.chat_sync_enabled = false;
        assert_eq!(skip_reason(rt.evaluate(&input)), "chat_sync_required");

        input.chat_sync_enabled = true;
        assert!(matches!(rt.evaluate(&input), SwitchDecision::Trigger { .. }));
    }

    #[test]
    fn current_error_or_nan_never_triggers() {
        let mut rt = AutoSwitchRuntime::default();
        let mut cur = account("a", 5.0);
        cur.has_error = true;
        let mut input = base_input("minimax", cur, vec![account("b", 100.0)]);
        assert_eq!(skip_reason(rt.evaluate(&input)), "current_error");

        input.current = Some(account("a", f64::NAN));
        assert_eq!(skip_reason(rt.evaluate(&input)), "current_error");

        input.current = Some(account("a", f64::INFINITY));
        assert_eq!(skip_reason(rt.evaluate(&input)), "current_error");
    }

    #[test]
    fn threshold_boundary_skips_equal_and_triggers_strictly_below() {
        let mut rt = AutoSwitchRuntime::default();
        let candidates = vec![account("b", 100.0)];

        // 等于阈值不触发
        let input = base_input("minimax", account("a", 20.0), candidates.clone());
        assert_eq!(skip_reason(rt.evaluate(&input)), "above_threshold");

        // 高于阈值不触发
        let input = base_input("minimax", account("a", 20.1), candidates.clone());
        assert_eq!(skip_reason(rt.evaluate(&input)), "above_threshold");

        // 严格低于阈值触发
        let input = base_input("minimax", account("a", 19.9), candidates);
        match rt.evaluate(&input) {
            SwitchDecision::Trigger {
                from_id,
                to_id,
                threshold,
                ..
            } => {
                assert_eq!(from_id, "a");
                assert_eq!(to_id, "b");
                assert_eq!(threshold, 20);
            }
            other => panic!("expected Trigger, got {:?}", other),
        }
    }

    #[test]
    fn hysteresis_requires_candidate_strictly_above_threshold_and_current() {
        let mut rt = AutoSwitchRuntime::default();
        let current = account("a", 15.0);

        // 目标等于阈值：不合格（必须严格高于阈值）
        let input = base_input("minimax", current.clone(), vec![account("b", 20.0)]);
        assert!(matches!(rt.evaluate(&input), SwitchDecision::NoCandidate { .. }));

        // 目标高于阈值但不高于当前（当前低于阈值时理论上不会出现，但需按规则过滤）
        let input = base_input("minimax", current.clone(), vec![account("c", 15.0)]);
        assert!(matches!(rt.evaluate(&input), SwitchDecision::NoCandidate { .. }));

        let input = base_input("minimax", current, vec![account("d", 14.0)]);
        assert!(matches!(rt.evaluate(&input), SwitchDecision::NoCandidate { .. }));
    }

    #[test]
    fn remaining_desc_ordering_and_last_used_tiebreak() {
        let mut rt = AutoSwitchRuntime::default();
        let current = account("a", 5.0);

        let mut b = account("b", 80.0);
        b.last_used = 100;
        let mut c = account("c", 100.0);
        c.last_used = 50;
        let input = base_input("minimax", current.clone(), vec![b, c]);
        match rt.evaluate(&input) {
            SwitchDecision::Trigger { to_id, .. } => assert_eq!(to_id, "c"),
            other => panic!("expected Trigger, got {:?}", other),
        }

        // 余额相同：last_used 更小（更久没用）优先
        let mut x = account("x", 100.0);
        x.last_used = 200;
        let mut y = account("y", 100.0);
        y.last_used = 10;
        let input = base_input("minimax", current.clone(), vec![x, y]);
        match rt.evaluate(&input) {
            SwitchDecision::Trigger { to_id, .. } => assert_eq!(to_id, "y"),
            other => panic!("expected Trigger, got {:?}", other),
        }

        // 余额与 last_used 都相同：按 account_id 升序
        let mut p = account("p", 100.0);
        p.last_used = 10;
        let mut q = account("q", 100.0);
        q.last_used = 10;
        let input = base_input("minimax", current, vec![q, p]);
        match rt.evaluate(&input) {
            SwitchDecision::Trigger { to_id, .. } => assert_eq!(to_id, "p"),
            other => panic!("expected Trigger, got {:?}", other),
        }
    }

    #[test]
    fn expiring_first_prefers_soonest_future_expiry_and_ignores_expired() {
        let mut rt = AutoSwitchRuntime::default();
        let mut cfg = enabled_config();
        cfg.order = AutoSwitchOrder::ExpiringFirst;
        let current = account("a", 5.0);

        let mut far = account("far", 500.0);
        far.earliest_expire_ms = Some(NOW + 100_000);
        let mut soon = account("soon", 100.0);
        soon.earliest_expire_ms = Some(NOW + 1_000);
        // 已过期的到期时间视为没有有效到期
        let mut expired = account("expired", 900.0);
        expired.earliest_expire_ms = Some(NOW - 1_000);
        // None 同样排在有未来到期之后
        let none = account("none", 800.0);

        let mut input = base_input("minimax", current.clone(), vec![far, expired, none, soon]);
        input.config = cfg;
        match rt.evaluate(&input) {
            SwitchDecision::Trigger { to_id, .. } => assert_eq!(to_id, "soon"),
            other => panic!("expected Trigger, got {:?}", other),
        }

        // 没有未来到期时，已过期与 None 之间退化为余额降序
        let mut expired2 = account("expired2", 900.0);
        expired2.earliest_expire_ms = Some(NOW - 1_000);
        let none2 = account("none2", 800.0);
        let input = base_input("minimax", current, vec![expired2, none2]);
        match rt.evaluate(&input) {
            SwitchDecision::Trigger { to_id, .. } => assert_eq!(to_id, "expired2"),
            other => panic!("expected Trigger, got {:?}", other),
        }
    }

    #[test]
    fn scope_switchable_target_and_domain_zone_filters() {
        let mut rt = AutoSwitchRuntime::default();
        let mut current = account("a", 5.0);
        current.domain_zone = Some("ZoneA".to_string());

        // switchable_target=false 被过滤
        let mut locked = account("locked", 500.0);
        locked.switchable_target = false;
        // domain_zone 不同被过滤（大小写不敏感比较）
        let mut other_zone = account("other", 400.0);
        other_zone.domain_zone = Some("zoneb".to_string());
        // 同分区（忽略大小写）通过
        let mut same_zone = account("same", 300.0);
        same_zone.domain_zone = Some("zonea".to_string());

        let input = base_input(
            "minimax",
            current.clone(),
            vec![locked, other_zone, same_zone],
        );
        match rt.evaluate(&input) {
            SwitchDecision::Trigger { to_id, .. } => assert_eq!(to_id, "same"),
            other => panic!("expected Trigger, got {:?}", other),
        }

        // Selected 范围只允许选中的账号
        let mut cfg = enabled_config();
        cfg.account_scope = AutoSwitchAccountScope::Selected;
        cfg.selected_account_ids = vec!["second".to_string()];
        let mut input = base_input(
            "minimax",
            current,
            vec![account("first", 400.0), account("second", 100.0)],
        );
        input.config = cfg;
        match rt.evaluate(&input) {
            SwitchDecision::Trigger { to_id, .. } => assert_eq!(to_id, "second"),
            other => panic!("expected Trigger, got {:?}", other),
        }
    }

    #[test]
    fn offline_modes_and_trae_force_skip() {
        let mut rt = AutoSwitchRuntime::default();
        let current = account("a", 5.0);
        let candidates = vec![account("b", 100.0)];

        // Skip：未运行直接跳过
        let mut cfg = enabled_config();
        cfg.offline_mode = AutoSwitchOfflineMode::Skip;
        let mut input = base_input("minimax", current.clone(), candidates.clone());
        input.config = cfg.clone();
        input.client_running = false;
        assert_eq!(skip_reason(rt.evaluate(&input)), "offline_skip");

        // SilentWrite：不拉起客户端、不倒计时
        cfg.offline_mode = AutoSwitchOfflineMode::SilentWrite;
        input.config = cfg.clone();
        match rt.evaluate(&input) {
            SwitchDecision::Trigger {
                launch_client,
                use_countdown,
                ..
            } => {
                assert!(!launch_client);
                assert!(!use_countdown);
            }
            other => panic!("expected Trigger, got {:?}", other),
        }

        // SwitchAndLaunch：拉起客户端但不倒计时
        cfg.offline_mode = AutoSwitchOfflineMode::SwitchAndLaunch;
        input.config = cfg.clone();
        match rt.evaluate(&input) {
            SwitchDecision::Trigger {
                launch_client,
                use_countdown,
                ..
            } => {
                assert!(launch_client);
                assert!(!use_countdown);
            }
            other => panic!("expected Trigger, got {:?}", other),
        }

        // 客户端运行中：Countdown 模式使用倒计时；Immediate 不倒计时
        let mut running_input = base_input("minimax", current.clone(), candidates.clone());
        running_input.config = enabled_config();
        match rt.evaluate(&running_input) {
            SwitchDecision::Trigger {
                launch_client,
                use_countdown,
                countdown_secs,
                ..
            } => {
                assert!(launch_client);
                assert!(use_countdown);
                assert_eq!(countdown_secs, 20);
            }
            other => panic!("expected Trigger, got {:?}", other),
        }
        let mut immediate = enabled_config();
        immediate.running_mode = AutoSwitchRunningMode::Immediate;
        running_input.config = immediate;
        match rt.evaluate(&running_input) {
            SwitchDecision::Trigger {
                launch_client,
                use_countdown,
                ..
            } => {
                assert!(launch_client);
                assert!(!use_countdown);
            }
            other => panic!("expected Trigger, got {:?}", other),
        }

        // Trae 离线强制跳过（即使配置为 SilentWrite）
        if supports("trae") {
            cfg.offline_mode = AutoSwitchOfflineMode::SilentWrite;
            let mut trae_input = base_input("trae", current, candidates);
            trae_input.config = cfg;
            trae_input.client_running = false;
            assert_eq!(skip_reason(rt.evaluate(&trae_input)), "offline_skip");
        }
    }

    #[test]
    fn cooldown_and_manual_guard_window_boundaries() {
        let mut rt = AutoSwitchRuntime::default();
        let current = account("a", 5.0);
        let candidates = vec![account("b", 100.0)];

        rt.record_auto_switch_success("minimax", NOW - SWITCH_COOLDOWN_MS + 1);
        let input = base_input("minimax", current.clone(), candidates.clone());
        assert_eq!(skip_reason(rt.evaluate(&input)), "cooldown");

        // 恰好满 10 分钟冷却结束
        let mut rt = AutoSwitchRuntime::default();
        rt.record_auto_switch_success("minimax", NOW - SWITCH_COOLDOWN_MS);
        assert!(matches!(rt.evaluate(&input), SwitchDecision::Trigger { .. }));

        // 手动切号保护 30 分钟
        let mut rt = AutoSwitchRuntime::default();
        rt.record_manual_switch("minimax", NOW - MANUAL_GUARD_MS + 1);
        assert_eq!(skip_reason(rt.evaluate(&input)), "manual_guard");

        let mut rt = AutoSwitchRuntime::default();
        rt.record_manual_switch("minimax", NOW - MANUAL_GUARD_MS);
        assert!(matches!(rt.evaluate(&input), SwitchDecision::Trigger { .. }));
    }

    #[test]
    fn cancel_countdown_binds_source_and_clears_when_source_changes() {
        let mut rt = AutoSwitchRuntime::default();
        rt.begin_countdown("minimax", "cd1".to_string(), "a".to_string());
        assert_eq!(
            rt.countdown_choice("minimax", "cd1"),
            Some(CountdownChoice::Pending)
        );
        assert!(rt.cancel_countdown("minimax", "cd1"));
        assert_eq!(
            rt.countdown_choice("minimax", "cd1"),
            Some(CountdownChoice::Cancelled)
        );
        // 非活动倒计时取消返回 false
        assert!(!rt.cancel_countdown("minimax", "other"));
        rt.finish_countdown("minimax", "cd1");
        assert_eq!(rt.countdown_choice("minimax", "cd1"), None);

        // 当前仍在来源账号 a：被取消记录挡住
        let candidates = vec![account("b", 100.0)];
        let input = base_input("minimax", account("a", 5.0), candidates.clone());
        assert_eq!(skip_reason(rt.evaluate(&input)), "cancelled_for_current");

        // 当前账号变成 c：旧账号 a 的取消绑定自动清理
        let input_c = base_input("minimax", account("c", 5.0), candidates.clone());
        assert!(matches!(rt.evaluate(&input_c), SwitchDecision::Trigger { .. }));

        // confirm_countdown_now 也能记录用户选择
        rt.begin_countdown("minimax", "cd2".to_string(), "c".to_string());
        assert!(rt.confirm_countdown_now("minimax", "cd2"));
        assert_eq!(
            rt.countdown_choice("minimax", "cd2"),
            Some(CountdownChoice::ConfirmNow)
        );
        assert!(!rt.confirm_countdown_now("minimax", "nope"));
    }

    #[test]
    fn consecutive_failure_pauses_at_two_and_resume_resets() {
        let mut rt = AutoSwitchRuntime::default();
        assert!(!rt.record_auto_switch_failure("minimax", "network"));
        assert_eq!(rt.view("minimax").consecutive_failures, 1);
        assert!(rt.view("minimax").paused_reason.is_none());

        assert!(rt.record_auto_switch_failure("minimax", "network"));
        let view = rt.view("minimax");
        assert_eq!(view.consecutive_failures, 2);
        assert!(view.paused_reason.is_some());

        let input = base_input("minimax", account("a", 5.0), vec![account("b", 100.0)]);
        assert_eq!(skip_reason(rt.evaluate(&input)), "paused_failures");

        rt.resume("minimax");
        let view = rt.view("minimax");
        assert_eq!(view.consecutive_failures, 0);
        assert!(view.paused_reason.is_none());
        assert!(matches!(rt.evaluate(&input), SwitchDecision::Trigger { .. }));
    }

    #[test]
    fn exhausted_notification_is_deduplicated_per_account() {
        let mut rt = AutoSwitchRuntime::default();
        assert!(rt.mark_exhausted_notified("minimax", "a"));
        assert!(!rt.mark_exhausted_notified("minimax", "a"));
        assert!(rt.mark_exhausted_notified("minimax", "b"));
        assert!(rt.mark_exhausted_notified("minimax", "a"));
    }

    #[test]
    fn exhausted_dedup_clears_when_above_threshold_or_account_changes() {
        let mut rt = AutoSwitchRuntime::default();
        assert!(rt.mark_exhausted_notified("minimax", "a"));

        // 当前账号余额回到阈值以上：清空去重记录
        let input = base_input("minimax", account("a", 50.0), vec![account("b", 100.0)]);
        assert_eq!(skip_reason(rt.evaluate(&input)), "above_threshold");
        assert!(rt.mark_exhausted_notified("minimax", "a"));

        // 当前账号从 a 变成 c：旧账号去重记录自动清理
        let input_c = base_input("minimax", account("c", 5.0), vec![account("b", 100.0)]);
        assert!(matches!(rt.evaluate(&input_c), SwitchDecision::Trigger { .. }));
        assert!(rt.mark_exhausted_notified("minimax", "a"));
    }

    #[test]
    fn success_resets_failure_state_and_updates_last_switch() {
        let mut rt = AutoSwitchRuntime::default();
        rt.record_auto_switch_failure("minimax", "err");
        rt.record_auto_switch_failure("minimax", "err");
        assert!(rt.view("minimax").paused_reason.is_some());

        rt.record_auto_switch_success("minimax", NOW);
        let view = rt.view("minimax");
        assert_eq!(view.last_switch_at_ms, Some(NOW));
        assert_eq!(view.consecutive_failures, 0);
        assert!(view.paused_reason.is_none());
    }
}
