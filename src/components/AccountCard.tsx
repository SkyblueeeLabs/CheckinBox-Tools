import { useEffect, useId, useRef, useState } from "react";
import {
  accountDisplayName,
  accountPrimaryName,
  type AccountView,
  type RemarkPrimary,
  type TravelAccountState,
} from "../lib/types";
import { fmtPoints, fmtQuotaAmount, quotaLabels } from "../lib/api";
import { groupUsageKnown, quotaUsageKnown } from "../lib/credits";
import { accountExpiryBadge } from "../lib/expiry";
import { maskId, useMasked } from "../lib/mask";
import { prefersReducedMotionNow } from "../lib/theme";
import { useCountUp } from "../lib/useCountUp";
import { webClaimUrlOf } from "../lib/webClaim";
import CreditsDialog from "./CreditsDialog";

interface Props {
  view: AccountView;
  busy: boolean;
  quotaLoading: boolean;
  /** 这个平台的客户端能不能靠写凭据文件换账号 */
  switchable: boolean;
  /** 本机是否检测到该平台桌面客户端；未检测到且登记了网页领取入口时改为跳转官网 */
  hasClient?: boolean;
  onSwitchClient: () => void;
  onCheckin: () => void;
  onRefreshQuota: () => void;
  onSetActive: () => void;
  onLaunch: () => void;
  onRemove: () => void;
  onSetRemark: (remark: string, primary: RemarkPrimary) => void | Promise<void>;
  /** WorkBuddy 自动派猫操作状态与单账号触发（仅 WorkBuddy 使用） */
  travelBusy?: boolean;
  onRunTravel?: () => void;
}

function formatArriveClock(arriveAtMs: number): string | null {
  if (!arriveAtMs || arriveAtMs <= 0) return null;
  const d = new Date(arriveAtMs);
  if (Number.isNaN(d.getTime())) return null;
  return d.toLocaleTimeString("zh-CN", { hour: "2-digit", minute: "2-digit", hour12: false });
}

function formatTravelDisplay(travel: TravelAccountState): {
  tone: "traveling" | "arrived" | "done" | "error" | "muted";
  label: string;
  meta: string | null;
  actionLabel: string | null;
  title: string;
} {
  const clock = formatArriveClock(travel.arriveAtMs);
  const loc = travel.locationName?.trim();
  switch (travel.state) {
    case "traveling":
      return {
        tone: "traveling",
        label: loc ? `派猫中 · ${loc}` : "派猫旅行中",
        meta: clock ? `预计 ${clock} 到站` : null,
        actionLabel: null,
        title: travel.message || (clock ? `预计 ${clock} 到站自动领奖` : "Buddy 旅行中"),
      };
    case "arrived":
      return {
        tone: "arrived",
        label:
          travel.rewardCredit > 0
            ? `派猫已到站 · +${fmtPoints(travel.rewardCredit)}`
            : "派猫已到站",
        meta: loc ? `来自「${loc}」` : "待领奖",
        actionLabel: "领奖",
        title: travel.message || "Buddy 已到站，点击领取积分奖励",
      };
    case "done":
      return {
        tone: "done",
        label:
          travel.claimedToday && travel.rewardCredit > 0
            ? `今日派猫 +${fmtPoints(travel.rewardCredit)}`
            : "今日已派猫",
        meta: null,
        actionLabel: null,
        title: travel.message || "今日派猫已完成",
      };
    case "noBuddy":
      return {
        tone: "muted",
        label: "暂无 Buddy",
        meta: "需先在客户端启用",
        actionLabel: null,
        title: travel.message || "当前账号暂无激活 Buddy",
      };
    case "unsupported":
      return {
        tone: "muted",
        label: "国际站不支持派猫",
        meta: null,
        actionLabel: null,
        title: travel.message || "成长中心派猫仅支持国内站账号",
      };
    case "error":
      return {
        tone: "error",
        label: "派猫失败",
        meta: null,
        actionLabel: "重试",
        title: travel.message || "派猫状态同步失败",
      };
    default:
      return {
        tone: "muted",
        label: "待派猫",
        meta: null,
        actionLabel: "派猫",
        title: travel.message || "今日尚未派猫",
      };
  }
}

/**
 * 状态徽章文案。
 *
 * `supportsClaim === false` 的平台（ZCode）不代领 —— 领取要过官方客户端的
 * 阿里云验证码，所以文案说「待领取 / 已领取」，按钮也是「打开客户端领取」。
 */
function stateText(supportsClaim: boolean, state: string): string {
  if (!supportsClaim) {
    switch (state) {
      case "claimable":
        return "待领取";
      case "claimed":
        return "已领取";
      case "notAvailable":
        return "暂无可领";
      default:
        return "状态未知";
    }
  }
  switch (state) {
    case "claimable":
      return "可签到";
    case "claimed":
      return "今日已签";
    case "notAvailable":
      return "暂无可签";
    default:
      return "状态未知";
  }
}

/** 小卡片上的一句话状态摘要 */
function summaryText(view: AccountView): string {
  const s = view.status;
  if (view.error) return "状态读取失败，点「重试」或重新导入";
  if (!s) return "正在读取…";
  const reminder = !view.supportsClaim;
  switch (s.state) {
    case "claimable":
      return reminder ? "待领取" : `可领 +${fmtPoints(s.points)}`;
    case "claimed":
      return reminder
        ? "已领取"
        : s.points > 0
          ? `已领 +${fmtPoints(s.points)}`
          : "今日已签";
    case "notAvailable":
      return reminder ? "暂无可领" : "今日无可签";
    default:
      return "状态未知";
  }
}

/**
 * 卡片展示账号状态、余额和常用操作，诊断信息可展开。
 */
export default function AccountCard({
  view,
  busy,
  quotaLoading,
  switchable,
  hasClient = true,
  onSwitchClient,
  onCheckin,
  onRefreshQuota,
  onSetActive,
  onLaunch,
  onRemove,
  onSetRemark,
  travelBusy = false,
  onRunTravel,
}: Props) {
  const [open, setOpen] = useState(false);
  const [creditsOpen, setCreditsOpen] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const [lifting, setLifting] = useState(false);
  const [remarkDraft, setRemarkDraft] = useState("");
  const [remarkPrimaryDraft, setRemarkPrimaryDraft] = useState<RemarkPrimary>("label");
  const [remarkSaving, setRemarkSaving] = useState(false);
  const [remarkOpen, setRemarkOpen] = useState(false);
  const infoId = useId();
  const removeTitleId = useId();
  const remarkTitleId = useId();
  const removeDialog = useRef<HTMLDialogElement>(null);
  const remarkDialog = useRef<HTMLDialogElement>(null);
  const moreWrapRef = useRef<HTMLDivElement>(null);
  const { status, error, quotaError, account } = view;
  const remarkText = view.remark?.text?.trim() ?? "";
  const remarkIsPrimary = remarkText !== "" && view.remark?.primary === "remark";
  const primaryName = accountPrimaryName(account.label, view.remark);
  const displayName = accountDisplayName(account.label, view.remark);
  const state = status?.state ?? "unknown";
  const remaining = view.quota?.totalRemaining;
  const { display: animatedRemaining, charging: balanceCharging } = useCountUp(remaining);
  const prevStateRef = useRef(state);

  // 监测单张账号卡从可签到翻转到已签到，触发阴影抬升 + 绿色完成印章
  useEffect(() => {
    const prev = prevStateRef.current;
    prevStateRef.current = state;
    if (prev === "claimable" && state === "claimed" && !prefersReducedMotionNow()) {
      setLifting(true);
      const t = window.setTimeout(() => setLifting(false), 950);
      return () => window.clearTimeout(t);
    }
  }, [state]);

  // 点击卡片外部或 Esc 收起底部「更多操作」菜单
  useEffect(() => {
    if (!menuOpen) return;
    const onDown = (e: MouseEvent) => {
      if (moreWrapRef.current && !moreWrapRef.current.contains(e.target as Node)) {
        setMenuOpen(false);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setMenuOpen(false);
    };
    window.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [menuOpen]);
  // ZCode 的额度是 Token，其它平台是积分 —— 标签和数字格式都跟着单位走
  const unit = quotaLabels(account.provider);
  const detailsLabel = unit.unit === "Token" ? "额度明细" : "积分明细";
  const groups = view.quota?.creditGroups ?? [];
  const summary = summaryText(view);
  // 账号凭据失效这类错误会把卡片撑高 —— 收起态也要能一眼看出异常
  const hasError = !!error;
  const badge = hasError ? "读取失败" : stateText(view.supportsClaim, state);
  const canSwitchClient = switchable && !view.isClientLogin;
  const usesWebClaim = !hasClient && Boolean(webClaimUrlOf(account.provider));
  const launchLabel = canSwitchClient
    ? "切换并打开客户端"
    : usesWebClaim
      ? state === "claimable" ? "去官网领取" : "打开官网"
      : !view.supportsClaim && !view.claimBlockedReason && state === "claimable"
        ? `打开${view.providerName}领取`
        : "打开客户端";
  const checkinLabel = hasError && state !== "claimable" ? "重试" : "签到";
  const primaryCheckin = view.supportsClaim && state === "claimable" && !hasError;
  const primaryCheckinText =
    status && status.points > 0 ? `立即签到 +${fmtPoints(status.points)}` : "立即签到";
  const refreshLabel = unit.unit === "Token" ? "刷新额度" : "刷新积分";
  // 积分和签到状态常报同一个错（同一个 401）：只显示一次，别把卡片撑高
  const shownQuotaError = quotaError && quotaError !== error ? quotaError : null;
  // 账号 id 副名字（与签到记录共用的打码开关）
  const masked = useMasked(account.provider);
  const subId = masked ? maskId(account.id) : account.id;
  // 所有平台共用的最近到期徽标；没有到期数据时不占位置
  const expiry = accountExpiryBadge(
    view.quota,
    account.provider,
    Date.now(),
    view.trackedGrants
  );
  const openRemarkDialog = () => {
    setRemarkDraft(view.remark?.text ?? "");
    setRemarkPrimaryDraft(view.remark?.primary === "remark" ? "remark" : "label");
    setRemarkOpen(true);
    remarkDialog.current?.showModal();
  };
  // 备注弹窗里的实时预览
  const draftText = remarkDraft.trim();
  const previewRemarkPrimary = draftText !== "" && remarkPrimaryDraft === "remark";
  const previewPrimary = previewRemarkPrimary ? draftText : account.label;
  const previewSecondary = draftText
    ? previewRemarkPrimary
      ? account.label
      : draftText
    : null;
  const saveRemark = async () => {
    const trimmed = remarkDraft.trim();
    setRemarkSaving(true);
    try {
      await onSetRemark(trimmed, trimmed ? remarkPrimaryDraft : "label");
      remarkDialog.current?.close();
      setRemarkOpen(false);
    } finally {
      setRemarkSaving(false);
    }
  };
  // 周期面板（MiniMax 7 天）的逐天奖励，悬浮在「第 X/7 天」上
  const cycleTitle = status?.days?.length
    ? `本轮奖励：${status.days
        .map((d) => `第${d.dayNo}天 ${fmtPoints(d.points)}`)
        .join(" · ")}`
    : undefined;

  return (
    <article className={`acct-card ${state} ${view.isClientLogin ? "client-current" : ""} ${hasError ? "error" : ""} ${open ? "open" : ""} ${lifting ? "lifting" : ""}`}>
      <div className="reticle" aria-hidden="true">
        <i className="tl-c" />
        <i className="tr-c" />
        <i className="bl-c" />
        <i className="br-c" />
      </div>
      <div className="check-burst" aria-hidden="true">
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="3" strokeLinecap="round" strokeLinejoin="round">
          <polyline points="20 6 9 17 4 12" />
        </svg>
      </div>
      <button
        className="acct-mini"
        onClick={() => setOpen((v) => !v)}
        aria-expanded={open}
        aria-controls={open ? infoId : undefined}
        title={open ? "收起账号信息" : "展开账号信息"}
      >
        <span className="acct-mini-head">
          <span className={`acct-avatar ${view.isClientLogin ? "live" : ""}`}>
            {(primaryName || "?").slice(0, 1)}
          </span>
          <span className="acct-mini-title">
            <span className="acct-name-row">
              <strong title={displayName}>{primaryName}</strong>
              {remarkText && (
                <span
                  className={`acct-remark ${remarkIsPrimary ? "acct-label-chip" : ""}`}
                  title={remarkIsPrimary ? `原账号：${account.label}` : `备注：${remarkText}`}
                >
                  {remarkIsPrimary ? account.label : remarkText}
                </span>
              )}
            </span>
            <span className="acct-mini-sub" title={account.id}>
              {subId}
            </span>
          </span>
          <span className={`acct-caret ${open ? "open" : ""}`} aria-hidden="true">▾</span>
        </span>

        <span className="acct-badges">
          {view.isClientLogin && <span className="chip-client">客户端登录</span>}
          {view.isActive && !view.isClientLogin && <span className="chip-active">当前账号</span>}
          {expiry && (
            <span
              className={`chip-expiry ${expiry.urgent ? "urgent" : ""}`}
              title={expiry.title}
            >
              {expiry.label}
            </span>
          )}
          {!view.isClientLogin && !view.isActive && !expiry && <span className="acct-saved">已保存账号</span>}
        </span>
      </button>

      <div className="acct-balance">
        <div className="acct-balance-head">
          <span className="acct-balance-label">{unit.remaining}</span>
          <button className="acct-credits-link" aria-haspopup="dialog" onClick={() => setCreditsOpen(true)}>
            {detailsLabel} <span aria-hidden="true">›</span>
          </button>
        </div>
        <div className="acct-mini-remaining">
          {remaining !== undefined && remaining !== null ? (
            <b
              className={`num ${view.isLow ? "low" : ""} ${balanceCharging ? "charge-text charging" : ""}`}
              title={`剩余 ${unit.unit === "Token" ? fmtPoints(remaining) : fmtQuotaAmount(remaining, account.provider)} ${unit.unit}`}
            >
              {fmtQuotaAmount(animatedRemaining ?? remaining, account.provider)}
            </b>
          ) : (
            <b className="num dim" title={quotaError ? "额度读取失败，可在明细中重试" : "暂无额度数据"}>—</b>
          )}
        </div>
        {groups.length > 0 ? (
          <dl className="acct-credit-groups">
            {groups.map((group) => {
              const usageKnown = groupUsageKnown(account.provider, group);
              return (
                <div key={group.kind}>
                  <dt>{group.name}</dt>
                  <dd className="num">{fmtQuotaAmount(group.remaining, account.provider)}</dd>
                  {usageKnown && (
                    <dd className="acct-credit-track" aria-hidden="true" title={`剩余 ${fmtQuotaAmount(group.remaining, account.provider)} / ${fmtQuotaAmount(group.total, account.provider)}`}>
                      <span style={{ width: `${group.total > 0 ? Math.min(100, Math.max(0, group.remaining / group.total * 100)) : 0}%` }} />
                    </dd>
                  )}
                </div>
              );
            })}
          </dl>
        ) : view.quota && !quotaUsageKnown(account.provider, view.quota) ? (
          <dl className="acct-credit-totals">
            <div><dt>额度口径</dt><dd>仅显示可用余额</dd></div>
          </dl>
        ) : (
          <dl className="acct-credit-totals">
            <div><dt>累计发放</dt><dd>{view.quota ? fmtQuotaAmount(view.quota.totalGranted, account.provider) : "—"}</dd></div>
            <div><dt>累计使用</dt><dd>{view.quota ? fmtQuotaAmount(view.quota.totalConsumed, account.provider) : "—"}</dd></div>
          </dl>
        )}
        <div className="acct-status-line">
          <span className={`acct-badge ${hasError ? "error" : state}`}>{badge}</span>
          {summary !== badge && <span className="acct-mini-summary" title={summary}>{summary}</span>}
        </div>
        {account.provider === "workbuddy" && view.travelStatus && (() => {
          const travel = formatTravelDisplay(view.travelStatus);
          return (
            <div className={`acct-travel-line ${travel.tone}`} title={travel.title}>
              <span className="acct-travel-tag">{travel.label}</span>
              <span className="acct-travel-right">
                {travel.meta && <span className="acct-travel-meta">{travel.meta}</span>}
                {travel.actionLabel && onRunTravel && (
                  <button
                    type="button"
                    className="acct-travel-btn"
                    disabled={busy || travelBusy}
                    onClick={onRunTravel}
                  >
                    {travelBusy ? "…" : travel.actionLabel}
                  </button>
                )}
              </span>
            </div>
          );
        })()}
      </div>

      <div className="acct-footer" role="group" aria-label="账号操作">
        {primaryCheckin ? (
          <button
            className="acct-launch is-checkin"
            onClick={onCheckin}
            disabled={busy}
            aria-label={checkinLabel}
            title={primaryCheckinText}
          >
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
              <rect x="4" y="5" width="16" height="15" rx="2" />
              <path d="M8 3v4m8-4v4M4 10h16m-11 5 2 2 4-4" />
            </svg>
            <span>{primaryCheckinText}</span>
          </button>
        ) : (
          <button
            className="acct-launch"
            onClick={canSwitchClient ? onSwitchClient : onLaunch}
            disabled={busy}
            aria-label={launchLabel}
            title={canSwitchClient ? "备份原登录态，切换到此账号并重启客户端" : launchLabel}
          >
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
              <path d="M13 5h6v6m0-6-9 9m7-1v5a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V8a1 1 0 0 1 1-1h5" />
            </svg>
            <span>{canSwitchClient ? "切换并打开" : launchLabel}</span>
          </button>
        )}
        <div className="acct-tools">
          <button
            type="button"
            className={`acct-tool acct-remark-btn ${remarkText ? "has-remark" : ""}`}
            onClick={openRemarkDialog}
            disabled={busy}
            aria-label={remarkText ? "修改备注" : "添加备注"}
            aria-haspopup="dialog"
            title={remarkText ? `备注：${remarkText}（点击修改）` : "添加备注"}
          >
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
              <path d="M12 20h9" />
              <path d="M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4Z" />
            </svg>
          </button>
          {primaryCheckin && (
            <button
              className="acct-tool"
              onClick={canSwitchClient ? onSwitchClient : onLaunch}
              disabled={busy}
              aria-label={launchLabel}
              title={canSwitchClient ? "备份原登录态，切换到此账号并重启客户端" : launchLabel}
            >
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                <path d="M13 5h6v6m0-6-9 9m7-1v5a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V8a1 1 0 0 1 1-1h5" />
              </svg>
            </button>
          )}
          <button
            className={`acct-tool acct-refresh ${quotaLoading ? "is-loading" : ""}`}
            onClick={onRefreshQuota}
            disabled={busy || quotaLoading}
            aria-label={refreshLabel}
            title={quotaLoading ? "正在刷新…" : `${refreshLabel}（立即拉取最新数据）`}
          >
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
              <path d="M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8" />
              <path d="M21 3v5h-5" />
            </svg>
          </button>
          {view.supportsClaim && !primaryCheckin && (
            <button
              className="acct-tool"
              onClick={onCheckin}
              disabled={busy || (state !== "claimable" && !hasError)}
              aria-label={checkinLabel}
              title={hasError ? "重新拉取状态并尝试签到" : "签到"}
            >
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                <rect x="4" y="5" width="16" height="15" rx="2" />
                <path d="M8 3v4m8-4v4M4 10h16m-11 5 2 2 4-4" />
              </svg>
            </button>
          )}
          <div className="acct-more-wrap" ref={moreWrapRef}>
            <button
              type="button"
              className={`acct-tool ${menuOpen ? "is-open" : ""}`}
              aria-label="更多操作"
              aria-haspopup="menu"
              aria-expanded={menuOpen}
              title="更多操作"
              onClick={() => setMenuOpen((v) => !v)}
            >
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                <circle cx="12" cy="12" r="1" />
                <circle cx="19" cy="12" r="1" />
                <circle cx="5" cy="12" r="1" />
              </svg>
            </button>
            {menuOpen && (
              <div className="acct-more-menu" role="menu" aria-label="账号更多操作">
                <button
                  type="button"
                  role="menuitem"
                  className="acct-menu-item"
                  disabled={busy || view.isActive}
                  onClick={() => {
                    setMenuOpen(false);
                    onSetActive();
                  }}
                >
                  {view.isActive ? "已是当前账号" : "设为当前"}
                </button>
                <button
                  type="button"
                  role="menuitem"
                  className="acct-menu-item"
                  onClick={() => {
                    setMenuOpen(false);
                    setCreditsOpen(true);
                  }}
                >
                  查看{detailsLabel}
                </button>
                <button
                  type="button"
                  role="menuitem"
                  className="acct-menu-item"
                  onClick={() => {
                    setMenuOpen(false);
                    setOpen((v) => !v);
                  }}
                >
                  {open ? "收起诊断信息" : "展开诊断信息"}
                </button>
                <div className="acct-menu-sep" role="separator" />
                <button
                  type="button"
                  role="menuitem"
                  className="acct-menu-item danger"
                  disabled={busy}
                  onClick={() => {
                    setMenuOpen(false);
                    removeDialog.current?.showModal();
                  }}
                >
                  移除账号
                </button>
              </div>
            )}
          </div>
        </div>
      </div>

      {open && (
        <div className="acct-detail" id={infoId}>
          <p className="acct-origin-line">{account.origin}</p>
          {shownQuotaError && <p className="acct-error">{shownQuotaError}</p>}

          <div>
            {error ? (
              <p className="acct-error" title={error}>
                {error}
              </p>
            ) : status ? (
              <p className="acct-status-msg">{status.message}</p>
            ) : (
              <p className="acct-status-msg dim">正在读取签到状态…</p>
            )}

            <div className="acct-meta">
              {status?.dayIndex ? <span title={cycleTitle}>第 {status.dayIndex}/7 天</span> : null}
              {status && status.streakDays > 0 ? (
                <span>连签 {status.streakDays} 天</span>
              ) : null}
              {status && status.bonusPoints > 0 ? (
                <span className="acct-bonus">额外 +{status.bonusPoints}</span>
              ) : null}
            </div>
          </div>

          <div className="acct-local">
            {view.projectCount} 项目 · {view.sessionCount} 会话
          </div>

          {view.dataDir && (
            <div className="acct-local">
              <span className="path">{view.dataDir}</span>
            </div>
          )}
        </div>
      )}
      <dialog className="confirm-dialog" ref={removeDialog} aria-labelledby={removeTitleId}>
        <div className="modal-card">
          <h2 id={removeTitleId}>移除账号？</h2>
          <p className="modal-text">
            将从 CheckinBox 移除 {view.providerName} 的账号「{displayName}」，并停止为它自动签到和同步。
          </p>
          <div className="modal-actions">
            <button className="btn" onClick={() => removeDialog.current?.close()}>
              取消
            </button>
            <button
              className="btn danger"
              disabled={busy}
              onClick={() => {
                removeDialog.current?.close();
                onRemove();
              }}
            >
              确认移除
            </button>
          </div>
        </div>
      </dialog>
      <dialog
        className="confirm-dialog"
        ref={remarkDialog}
        aria-labelledby={remarkTitleId}
        onClose={() => setRemarkOpen(false)}
      >
        <form
          className="modal-card"
          onSubmit={(e) => {
            e.preventDefault();
            void saveRemark();
          }}
        >
          <h2 id={remarkTitleId}>账号备注</h2>
          <p className="modal-text">
            给「{account.label}」加个备注，方便区分多个账号；留空即清除备注。
          </p>
          <input
            className="modal-input"
            type="text"
            value={remarkDraft}
            maxLength={40}
            placeholder="例如：主号 / 工作号"
            aria-label="账号备注"
            onChange={(e) => setRemarkDraft(e.target.value)}
            autoFocus
          />
          <div className="remark-primary-field">
            <span className="remark-field-label">主显示</span>
            <div className="claim-mode-picker remark-primary-picker" role="radiogroup" aria-label="备注主显示">
              <button
                type="button"
                role="radio"
                aria-checked={remarkPrimaryDraft === "label"}
                className={`claim-mode-option ${remarkPrimaryDraft === "label" ? "active" : ""}`}
                disabled={!remarkDraft.trim()}
                onClick={() => setRemarkPrimaryDraft("label")}
              >
                账号昵称
              </button>
              <button
                type="button"
                role="radio"
                aria-checked={remarkPrimaryDraft === "remark"}
                className={`claim-mode-option ${remarkPrimaryDraft === "remark" ? "active" : ""}`}
                disabled={!remarkDraft.trim()}
                onClick={() => setRemarkPrimaryDraft("remark")}
              >
                备注
              </button>
            </div>
            <span className="remark-primary-hint">
              {remarkPrimaryDraft === "remark"
                ? "主标题显示备注，账号昵称作为标签跟在旁边"
                : "主标题显示账号昵称，备注作为标签跟在旁边"}
            </span>
          </div>
          {remarkOpen && (
            <div className="remark-preview" role="group" aria-label="备注效果预览">
              <span className="remark-field-label">效果预览</span>
              <div className="remark-preview-card">
                <span className={`acct-avatar ${view.isClientLogin ? "live" : ""}`}>
                  {(previewPrimary || "?").slice(0, 1)}
                </span>
                <span className="acct-mini-title">
                  <span className="acct-name-row">
                    <strong title={previewSecondary ? `${previewPrimary}（${previewSecondary}）` : previewPrimary}>
                      {previewPrimary}
                    </strong>
                    {previewSecondary && (
                      <span
                        className={`acct-remark ${previewRemarkPrimary ? "acct-label-chip" : ""}`}
                        title={previewRemarkPrimary ? `原账号：${previewSecondary}` : `备注：${previewSecondary}`}
                      >
                        {previewSecondary}
                      </span>
                    )}
                  </span>
                  <span className="acct-mini-sub">{subId}</span>
                </span>
              </div>
            </div>
          )}
          <div className="modal-actions">
            <button
              type="button"
              className="btn"
              onClick={() => {
                setRemarkOpen(false);
                remarkDialog.current?.close();
              }}
            >
              取消
            </button>
            <button type="submit" className="btn primary" disabled={remarkSaving}>
              {remarkSaving ? "保存中…" : "保存"}
            </button>
          </div>
        </form>
      </dialog>
      {creditsOpen && (
        <CreditsDialog
          accountId={account.id}
          accountLabel={displayName}
          providerId={account.provider}
          providerName={view.providerName}
          quota={view.quota}
          error={quotaError}
          loading={quotaLoading}
          onRefresh={onRefreshQuota}
          alertThreshold={view.alertThreshold}
          isLow={view.isLow}
          trend={view.trend}
          trackedGrants={view.trackedGrants}
          onClose={() => setCreditsOpen(false)}
        />
      )}
    </article>
  );
}
