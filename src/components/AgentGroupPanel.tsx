import { useEffect, useState } from "react";
import {
  accountDisplayName,
  type AgentGroup,
  type AutoSwitchConfig,
  type ClaimMode,
  type LiveFreeModels,
  type LivePlatformModels,
} from "../lib/types";
import { api, fmtQuotaAmount, quotaLabels } from "../lib/api";
import { WELFARE_KIND_TEXT, WELFARE_META, FREE_MODELS, FREE_STATUS_TEXT, welfareOpenState, welfareOf } from "../lib/welfare";
import { groupClientModelsByVendor, supportsLiveModels } from "../lib/models";
import { officialSiteOf } from "../lib/officialSites";
import TimeInput from "./TimeInput";
import { agentIcon, iconNeedsPad } from "../lib/agentIcons";
import AccountCard from "./AccountCard";
import AgentSettingsDialog from "./AgentSettingsDialog";
import AutoSwitchBar from "./AutoSwitchBar";

interface Props {
  group: AgentGroup;
  busy: boolean;
  quotaLoadingId: string | null;
  authPending: boolean;
  onCheckin: (providerId: string, accountId: string, label: string) => void;
  onRefreshQuota: (providerId: string, accountId: string) => void;
  onSetActive: (providerId: string, accountId: string) => void;
  onLaunch: (providerId: string, accountId: string) => void;
  onRemove: (providerId: string, accountId: string, label: string) => void;
  /** 改账号备注（传空串清除） */
  onSetRemark: (
    providerId: string,
    accountId: string,
    remark: string,
    primary: import("../lib/types").RemarkPrimary
  ) => void | Promise<void>;
  onDiscover: (providerId: string) => void;
  onScheduleChange: (
    providerId: string,
    patch: { enabled?: boolean; startMinute?: number; endMinute?: number }
  ) => void;
  /** 发起设备授权 */
  onAddAccount: (providerId: string) => void;
  /** 把客户端切换成这个账号（改写客户端凭据文件） */
  onSwitchClient: (providerId: string, accountId: string) => void;
  /** 手动调整平台分区（自动签到 / 需手动领取 / 仅查看额度） */
  onClaimModeChange?: (providerId: string, mode: ClaimMode) => void;
  /** 改「换号同步聊天记录」开关（仅 WorkBuddy 显示） */
  onChatSyncChange: (providerId: string, enabled: boolean) => void;
  /** 改「同步对应 CLI 登录态」开关（WorkBuddy / Trae CN 均支持 Windows / macOS） */
  onCliSyncChange: (providerId: string, enabled: boolean) => void;
  /** WorkBuddy 自动派猫开关与一键触发（外放在面板顶栏，不藏在设置里） */
  travelBusy?: boolean;
  onTravelEnabledChange?: (enabled: boolean) => void;
  onRunTravel?: (accountId?: string) => void;
  /** 余额低于阈值自动切号（仅会话可同步或本地共享的平台展示） */
  onAutoSwitchChange?: (providerId: string, config: AutoSwitchConfig) => void;
  onResumeAutoSwitch?: (providerId: string) => void;
  settings: {
    open: boolean;
    onOpen: () => void;
    onClose: () => void;
    onPathChanged: (path: string | null) => void;
    prompt?: string;
    continueLabel?: string;
    onContinue?: () => void;
  };
  /** WorkBuddy 实时免费模型核对状态 */
  liveFree?: LiveFreeModels | null;
  onRefreshFree?: () => void;
  /** 客户端实时读取的内置可用模型（只展示真实客户端模型，不含静态猜测与 BYOK） */
  liveModels?: LivePlatformModels | null;
  onRefreshModels?: () => void;
}

/**
 * 各平台「活动刷新时刻」的提示。
 * 时间窗如果配在刷新之前，到点只会拿到「未开始」，然后被标记成今天已处理。
 */
const RESET_HINT: Record<string, string> = {
  qoder: "Qoder 的每日活动 10:00（UTC+8）才刷新，时间窗要放在 10:00 之后",
};

/** 分区可手动调整：自动签到 / 需手动领取 / 仅查看额度 */
const CLAIM_MODE_OPTIONS: { mode: ClaimMode; label: string }[] = [
  { mode: "auto", label: "自动签到" },
  { mode: "manual", label: "需手动领取" },
  { mode: "none", label: "仅查看额度" },
];

/**
 * 「换号同步聊天记录」的说明（借鉴 Cockpit 的 share_sessions_on_switch）。
 * 两个客户端的存储形态不同，措辞分开写：
 *   * WorkBuddy 会话按账号 uid 分目录 —— 开关做的是「合并到目标账号名下」；
 *   * Qoder 的聊天库在本机共享 —— 切号时默认保留，不需要账号迁移开关。
 */
const CHAT_SYNC_HINT: Record<string, string> = {
  workbuddy:
    "开启后，切换客户端账号时会把当前账号的本地会话合并进目标账号；关闭则不碰聊天记录，各账号只看到自己名下的会话",
  trae:
    "开启后，切换客户端账号时会把当前账号名下的本地会话挂到目标账号（切回来再挂回去，不复制、不丢）。需要 Trae 客户端在切号时处于运行状态以读取会话库密钥；扫不到密钥时本次只换号、不动会话。SOLO 远程会话的正文在服务端，本地只迁移缓存行",
};

/**
 * 换号时**不需要**同步会话的平台，说明原因（没有开关时也要讲清楚，别让人以为功能缺失）。
 * 依据见 docs/PROJECT-STATUS.md「各平台会话归属」。
 */
const CHAT_SYNC_NOT_NEEDED: Record<string, string> = {
  qoder:
    "换号只切登录态，不动聊天数据：Qoder 的会话索引在本机共享（没有账号字段），各账号看到的是同一份历史",
  codearts:
    "换号只切登录态，不动聊天数据：码道的会话按工作区存放、不记账号，各账号共用同一份",
  minimax:
    "换号只切登录态，不动聊天数据：MiniMax Code 的会话存在本机（~/.minimax，不按账号隔离），各账号共用同一份历史",
  miaoshou:
    "换号只切登录态，不迁移会话：妙手的积分只有注册奖励和每月自动发放，没有每日签到，不值得为它做会话同步（原账号会话仍留在本地，切回可见）",
};

/** 与 MiniMax 自动同步的关系说明（开关只在 WorkBuddy / Trae 上渲染）。 */
const CHAT_SYNC_MINIMAX_NOTE =
  "MiniMax 不受此开关影响：它的会话存在本机且不按账号隔离，换号后看到的是同一份历史";

/** 「同步 CLI 登录态」开关：不同 agent 对应的 CLI 和注意事项不同。 */
const CLI_SYNC_META: Record<string, { label: string; hint: string }> = {
  workbuddy: {
    label: "同步 CodeBuddy CLI 登录态",
    hint: "开启后，切换 WorkBuddy 账号时同步 CodeBuddy CLI（codebuddy 命令）的默认登录账号，续期后也会更新 token；切换时若检测到 CLI 正在运行会跳过本次同步，重启 CLI 后生效",
  },
  trae: {
    label: "同步 Trae CLI 登录态",
    hint: "开启后，切换 Trae CN 账号时同步 Trae CLI（traecli 命令）的默认登录账号（写入 ~/.trae/cli/auth.json），续期后也会更新凭据；已打开的 CLI 会话重开后生效。注：TRAE CLI 目前需付费会员账号才可对话，免费账号仅可同步登录态",
  },
};

/**
 * 单个 agent 的面板。
 *
 * 自动签到配置**属于这个 agent 自己**（开关 + 时间窗），不再有全局时间窗 ——
 * 这样 Qoder 这种 10:00 才刷新活动的平台可以单独配窗口。
 */
export default function AgentGroupPanel({
  group,
  busy,
  quotaLoadingId,
  authPending,
  onCheckin,
  onRefreshQuota,
  onSetActive,
  onLaunch,
  onRemove,
  onSetRemark,
  onDiscover,
  onAddAccount,
  onSwitchClient,
  onClaimModeChange,
  onScheduleChange,
  onChatSyncChange,
  onCliSyncChange,
  travelBusy = false,
  onTravelEnabledChange,
  onRunTravel,
  onAutoSwitchChange,
  onResumeAutoSwitch,
  settings,
  liveFree,
  onRefreshFree,
  liveModels,
  onRefreshModels,
}: Props) {
  const { provider, accounts, schedule } = group;
  const accent = provider.accent;
  const panelIcon = agentIcon(provider.id);
  // 每日福利获取方式：auto 可自动签到 / manual 需手动 / none 无每日福利
  const claimMode = provider.claimMode ?? (provider.supportsClaim ? "auto" : "manual");
  // ZCode 的额度是 Token（3 亿级），其它平台是积分 —— 标签与格式跟着单位走
  const labels = quotaLabels(provider.id);

  // 客户端实际登录的账号，和工具里选中的当前账号对不对得上
  const clientAccount = schedule.clientAccount;
  const clientPoolAccount = clientAccount
    ? accounts.find((a) => a.account.id === clientAccount.accountId)
    : undefined;
  const clientAccountLabel = clientPoolAccount
    ? accountDisplayName(clientPoolAccount.account.label, clientPoolAccount.remark)
    : clientAccount?.label;
  const activeId = accounts.find((a) => a.isActive)?.account.id;
  const mismatch =
    !!clientAccount && !!activeId && clientAccount.accountId !== activeId;
  const formatMinute = (minute: number) => `${String(Math.floor(minute / 60)).padStart(2, "0")}:${String(minute % 60).padStart(2, "0")}`;
  const free = FREE_MODELS[provider.id];
  // 能实时核对免费模型的平台：WorkBuddy（模型目录）/ Qoder、Trae（官方活动文档）
  const hasLiveFree =
    provider.id === "workbuddy" || provider.id === "qoder" || provider.id === "trae";
  const openState = welfareOpenState(provider.id);
  const welfare = welfareOf(group);
  const meta = WELFARE_META[provider.id];
  const officialSite = officialSiteOf(provider.id) ?? provider.docsUrl;
  const liveModelList = Array.isArray(liveModels?.models) ? liveModels.models : [];
  const hasLiveModels = supportsLiveModels(provider.id) || liveModelList.length > 0;
  const modelVendorGroups = liveModelList.length
    ? groupClientModelsByVendor(liveModelList)
    : [];
  const [drawerTab, setDrawerTab] = useState<"welfare" | "models" | null>(null);
  const welfareOpen = drawerTab === "welfare";
  const modelsOpen = drawerTab === "models";
  useEffect(() => {
    setDrawerTab(null);
  }, [provider.id]);
  const liveFreeNames = liveFree?.models.filter((m) => m.free).map((m) => m.name) ?? [];
  const freeSummaryText = (() => {
    if (!free) return null;
    if (hasLiveFree) {
      if (liveFreeNames.length > 0) return `含 ${liveFreeNames.length} 个免费模型`;
      if (liveFree && !liveFree.loading && !liveFree.error) return "本期暂无免费模型";
      return "含免费模型";
    }
    if (free.models?.length) return `含 ${free.models.length} 个免费模型`;
    return free.note ?? FREE_STATUS_TEXT[free.status];
  })();
  const welfareSummary = [
    ...welfare.benefits.map((b) => (b.modeText ? `${b.label}（${b.modeText}）` : b.label)),
    openState?.label,
    freeSummaryText,
  ].filter(Boolean).join(" · ");
  // 缺省视为已就绪；Trae 首版先展示「即将开放」。
  const oauthReady = provider.oauthReady !== false;
  const hasTravel = provider.id === "workbuddy";
  const hasAutoSwitch = Boolean(
    schedule.autoSwitchSupported && schedule.autoSwitch && onAutoSwitchChange
  );
  const travelSummary = (() => {
    if (!hasTravel) return null;
    const states = accounts
      .map((a) => a.travelStatus)
      .filter((t): t is NonNullable<typeof t> => !!t);
    if (states.length === 0) {
      return "每日 5–10 积分";
    }
    const arrived = states.filter((s) => s.state === "arrived").length;
    const traveling = states.filter((s) => s.state === "traveling").length;
    const done = states.filter((s) => s.state === "done").length;
    const claimedCredits = states
      .filter((s) => s.claimedToday && s.rewardCredit > 0)
      .reduce((sum, s) => sum + s.rewardCredit, 0);
    const parts: string[] = [];
    if (arrived > 0) parts.push(`${arrived} 个已到站待领奖`);
    if (traveling > 0) parts.push(`${traveling} 只旅行中`);
    if (claimedCredits > 0) parts.push(`已领 +${claimedCredits}`);
    else if (done > 0) parts.push(`${done} 个已完成`);
    if (parts.length === 0) return "每日 5–10 积分";
    return parts.join(" · ");
  })();

  return (
    <section className="panel agent-panel" style={{ ["--agent-accent" as string]: accent }}>
      <header className="panel-head">
        <div className="panel-title">
          <span className="panel-mark">
            <img
              src={panelIcon}
              alt=""
              className={`mark-img ${iconNeedsPad(provider.id) ? "pad" : ""}`}
              draggable={false}
            />
          </span>
          <div>
            <div className="panel-title-row">
              <h2>{provider.name}</h2>
              {officialSite && (
                <a
                  className="panel-site-link"
                  href={officialSite}
                  target="_blank"
                  rel="noreferrer"
                  title={`打开 ${provider.name} 官网下载与说明`}
                  onClick={(e) => {
                    e.preventDefault();
                    void api.openExternal(officialSite);
                  }}
                >
                  官网 ↗
                </a>
              )}
              {meta && (
                <button
                  type="button"
                  className={`panel-welfare-pill ${welfareOpen ? "open" : ""}`}
                  aria-expanded={welfareOpen}
                  aria-label={welfareOpen ? `收起 ${provider.name} 福利说明` : `展开 ${provider.name} 福利说明`}
                  title={welfareSummary || welfare.title}
                  onClick={() => setDrawerTab((cur) => (cur === "welfare" ? null : "welfare"))}
                >
                  <span>福利说明</span>
                  <span aria-hidden="true">{welfareOpen ? "▴" : "▾"}</span>
                </button>
              )}
              {hasLiveModels && (
                <button
                  type="button"
                  className={`panel-welfare-pill panel-models-pill ${modelsOpen ? "open" : ""}`}
                  aria-expanded={modelsOpen}
                  aria-label={modelsOpen ? `收起 ${provider.name} 支持模型` : `展开 ${provider.name} 支持模型`}
                  title={`查看 ${provider.name} 客户端真实内置可用模型（按供应商分组）`}
                  onClick={() => {
                    const opening = drawerTab !== "models";
                    setDrawerTab(opening ? "models" : null);
                    if (opening && !liveModels?.loading && liveModelList.length === 0) {
                      onRefreshModels?.();
                    }
                  }}
                >
                  <span>支持模型</span>
                  {liveModelList.length > 0 && (
                    <span className="panel-models-count">{liveModelList.length}</span>
                  )}
                  <span aria-hidden="true">{modelsOpen ? "▴" : "▾"}</span>
                </button>
              )}
            </div>
            <p className="panel-sub">
              {accounts.length} 个账号
              {claimMode === "none"
                ? " · 仅查看额度"
                : ` · 今日${provider.supportsClaim ? "已签" : "已领取"} ${schedule.todayClaimed} 个${
                    schedule.todayClaimable > 0
                      ? ` · ${schedule.todayClaimable} 个${provider.supportsClaim ? "可签" : "待领取"}`
                      : ""
                  }`}
            </p>
            {provider.id === "zcode" && (
              <p className="panel-sub">
                多账号：ZCode 只能在它自己的客户端切号——打开 ZCode →「设置 → 模型供应商 → Coding Plan → 切换账号」，切完回来刷新一下就会自动加入账号池（不用再点导入）；各账号额度独立查询，不受当前登录影响
              </p>
            )}
            {clientAccount && (
              <p className={`client-line ${mismatch ? "warn" : ""}`}>
                客户端当前登录 <b>{clientAccountLabel}</b>
                {!clientAccount.inPool && <span className="client-note">（不在账号池里）</span>}
                {mismatch && <span className="client-note"> · 与当前账号不一致</span>}
              </p>
            )}
          </div>
        </div>

        <div className="panel-actions">
          {provider.hasClient && (
            <button className="btn small" onClick={() => onLaunch(provider.id, "")} disabled={busy}>
              打开 {provider.name}
            </button>
          )}
          {provider.supportsDiscovery && (
            <button
              className="btn small"
              onClick={() => onDiscover(provider.id)}
              disabled={busy}
            >
              从本机导入
            </button>
          )}
          {provider.supportsOAuth && (
            <button
              className="btn small"
              onClick={() => onAddAccount(provider.id)}
              disabled={busy || authPending || !oauthReady}
              title={
                !oauthReady
                  ? "Trae CN 浏览器授权即将开放，先使用「从本机导入」"
                  : undefined
              }
            >
              {!oauthReady
                ? "添加账号（即将开放）"
                : authPending
                  ? "等待授权…"
                  : "添加账号"}
            </button>
          )}
          <button
            type="button"
            className="btn small agent-options-btn"
            aria-label={`${provider.name} 设置`}
            aria-haspopup="dialog"
            aria-expanded={settings.open}
            title={
              provider.supportsClaim
                ? schedule.enabled
                  ? `${formatMinute(schedule.startMinute)}–${formatMinute(schedule.endMinute)} 自动签到`
                  : "自动签到已关闭"
                : claimMode === "none"
                  ? "仅查看额度"
                  : "官方页面领取"
            }
            onClick={settings.onOpen}
          >
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" aria-hidden="true"><path d="M4 7h7m4 0h5M4 17h3m4 0h9" /><circle cx="13" cy="7" r="2" /><circle cx="9" cy="17" r="2" /></svg>
            <span>设置</span>
            {provider.supportsClaim && (
              <span className="agent-options-badge">
                {schedule.enabled ? `${formatMinute(schedule.startMinute)}–${formatMinute(schedule.endMinute)}` : "已关"}
              </span>
            )}
          </button>
        </div>
      </header>

      {/* 福利说明：默认收在标题旁胶囊里节省纵向空间，点击后展开完整积分/额度与免费模型详情 */}
      {meta && welfareOpen && (
        <div
          className="welfare-brief open"
          role="note"
          aria-label={`${provider.name} 福利`}
        >
          <div className="wb-details">
            <div className="wb-row">
              <span className="wb-label">积分/额度</span>
              {welfare.benefits.map((b) => (
                <span className="wb-benefit" key={b.kind}>
                  <span className="wb-cadence">{WELFARE_KIND_TEXT[b.kind]}</span>
                  <span className="wb-credits">{b.label}</span>
                  {b.modeText && <span className={`wb-mode ${b.mode}`}>{b.modeText}</span>}
                </span>
              ))}
              {openState && (
                <span className={`wb-open ${openState.open ? "on" : ""}`}>{openState.label}</span>
              )}
              {welfare.note && <span className="wb-note">{welfare.note}</span>}
              {welfare.extraNote && (
                <span className="wb-note">{welfare.extraNote}</span>
              )}
              {welfare.docs && (
                <button
                  type="button"
                  className="wb-docs"
                  onClick={() => void api.openExternal(welfare.docs!.url)}
                >
                  {welfare.docs.label} ↗
                </button>
              )}
            </div>
            {free && (
              <div className="wb-row">
                <span className="wb-label">免费模型</span>
                {hasLiveFree ? (
                  <>
                    {liveFree?.models
                      .filter((m) => m.free)
                      .map((m) => (
                        <span key={m.id} className="wb-chip" title={`计费倍率 ${m.credits || "未知"}`}>
                          {m.name}
                        </span>
                      ))}
                    {liveFree &&
                      !liveFree.loading &&
                      !liveFree.error &&
                      !liveFree.models.some((m) => m.free) && (
                        <span className="wb-none">
                          {provider.id === "workbuddy"
                            ? "本期目录暂无免费模型"
                            : "本期暂无免费模型"}
                        </span>
                      )}
                    {!liveFree && <span className="wb-none">有免费模型 · 待实时核对</span>}
                    {liveFree?.loading && <span className="wb-none">核对中…</span>}
                    {liveFree?.error && (
                      <span className="wb-none">有免费模型 · 实时核对不可用</span>
                    )}
                    {liveFree && !liveFree.loading && !liveFree.error && (
                      <span className="wb-live">
                        实时{" "}
                        {new Date(liveFree.fetchedAt).toLocaleTimeString("zh-CN", {
                          hour: "2-digit",
                          minute: "2-digit",
                        })}
                      </span>
                    )}
                    {onRefreshFree && (
                      <button
                        className={`wb-refresh ${liveFree?.loading ? "is-loading" : ""}`}
                        onClick={onRefreshFree}
                        disabled={liveFree?.loading}
                        aria-label="核对最新免费模型"
                        title={
                          provider.id === "workbuddy"
                            ? "从 WorkBuddy 模型目录实时核对当前免费模型"
                            : "从官方活动文档核对当前免费模型"
                        }
                      >
                        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                          <path d="M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8" />
                          <path d="M21 3v5h-5" />
                        </svg>
                      </button>
                    )}
                  </>
                ) : free.models?.length ? (
                  free.models.map((m) => (
                    <span key={m} className="wb-chip">{m}</span>
                  ))
                ) : (
                  <span className="wb-none">{free.note ?? FREE_STATUS_TEXT[free.status]}</span>
                )}
                {free.asOf && <span className="wb-asof">核对 {free.asOf}</span>}
              </div>
            )}
          </div>
        </div>
      )}

      {/* 支持模型：紧随「福利说明」胶囊，只展示从客户端真实接口/配置读出的内置模型 */}
      {hasLiveModels && modelsOpen && (
        <div
          className="models-brief"
          role="region"
          aria-label={`${provider.name} 支持模型`}
        >
          <div className="models-brief-head">
            <div className="models-brief-title">
              <span className="models-brief-badge">客户端内置模型</span>
              {liveModelList.length > 0 && (
                <span className="models-brief-stat">
                  {modelVendorGroups.length} 家供应商 · {liveModelList.length} 个模型
                </span>
              )}
              {liveModels?.source && (
                <span className="models-source-pill">{liveModels.source}</span>
              )}
            </div>
            <div className="models-brief-meta">
              {liveModels?.loading ? (
                <span className="wb-asof">读取中…</span>
              ) : liveModels?.fetchedAt ? (
                <span className="wb-live">
                  实时{" "}
                  {new Date(liveModels.fetchedAt).toLocaleTimeString("zh-CN", {
                    hour: "2-digit",
                    minute: "2-digit",
                  })}
                </span>
              ) : null}
              {onRefreshModels && (
                <button
                  type="button"
                  className={`wb-refresh ${liveModels?.loading ? "is-loading" : ""}`}
                  onClick={onRefreshModels}
                  disabled={liveModels?.loading}
                  aria-label="刷新实时模型列表"
                  title="重新从客户端接口或本机同步配置读取最新内置模型"
                >
                  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                    <path d="M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8" />
                    <path d="M21 3v5h-5" />
                  </svg>
                </button>
              )}
            </div>
          </div>

          {liveModels?.loading && modelVendorGroups.length === 0 ? (
            <p className="models-brief-note">正在读取客户端内置模型列表…</p>
          ) : liveModels?.error && modelVendorGroups.length === 0 ? (
            <p className="models-brief-note">暂未读取到客户端内置模型：{liveModels.error}</p>
          ) : modelVendorGroups.length === 0 ? (
            <p className="models-brief-note">暂未读取到内置模型，请先打开对应客户端登录一次后点击右侧刷新。</p>
          ) : (
            <div
              className={`model-vendor-grid ${modelVendorGroups.length === 1 ? "is-single" : ""}`}
            >
              {modelVendorGroups.map((vg) => (
                <div className="model-vendor-group" key={vg.vendor}>
                  <div className="model-vendor-head">
                    <span
                      className="model-vendor-dot"
                      style={{ background: vg.color }}
                      aria-hidden="true"
                    />
                    <strong className="model-vendor-name">{vg.vendor}</strong>
                    <span className="model-vendor-count">{vg.models.length}</span>
                  </div>
                  <div className="model-chip-list">
                    {vg.models.map((m) => (
                      <span
                        key={m.id}
                        className={`model-chip ${m.free ? "is-free" : ""}`}
                        title={m.context ? `${m.name} · 上下文 ${m.context}` : m.name}
                      >
                        <span>{m.name}</span>
                        {m.tag && (
                          <span className={`model-chip-tag ${m.free ? "is-free" : ""}`}>
                            {m.tag}
                          </span>
                        )}
                        {m.context && (
                          <span className="model-chip-ctx">{m.context}</span>
                        )}
                      </span>
                    ))}
                  </div>
                </div>
              ))}
            </div>
          )}
        </div>
      )}

      {/* 快捷自动化单行栏：WorkBuddy 合并展示「派猫 + 自动切号」，其他支持平台展示单行「自动切号」 */}
      {(hasTravel || hasAutoSwitch) && (
        <div className={`agent-quickbar ${hasTravel && hasAutoSwitch ? "is-split" : ""}`}>
          {hasTravel && (
            <div className="wb-travel-inline" role="region" aria-label="WorkBuddy 自动派猫">
              <div className="wb-travel-main">
                <span className="wb-travel-title">Buddy 派猫</span>
                <span className="wb-travel-summary" title={travelSummary ?? undefined}>
                  {travelSummary}
                </span>
              </div>
              <div className="wb-travel-actions">
                <label
                  className="switch"
                  title="开启后后台自动派发 Buddy 旅行并在到站后自动领奖（仅国内站账号生效）"
                >
                  <input
                    type="checkbox"
                    checked={schedule.travelEnabled ?? false}
                    disabled={busy}
                    onChange={(e) => onTravelEnabledChange?.(e.target.checked)}
                  />
                  <span>自动派猫</span>
                </label>
                <button
                  type="button"
                  className="btn small wb-travel-run-btn"
                  disabled={busy || travelBusy || accounts.length === 0}
                  title="立刻检查所有 WorkBuddy 账号的 Buddy 状态，已到站自动领奖，空闲则派出旅行"
                  onClick={() => onRunTravel?.()}
                >
                  {travelBusy ? "派猫中…" : "立即派猫"}
                </button>
              </div>
            </div>
          )}

          {hasAutoSwitch && schedule.autoSwitch && onAutoSwitchChange && (
            <AutoSwitchBar
              providerId={provider.id}
              providerName={provider.name}
              config={schedule.autoSwitch}
              runtime={schedule.autoSwitchRuntime}
              accounts={accounts}
              chatSyncEnabled={schedule.chatSyncEnabled}
              busy={busy}
              inline={hasTravel}
              onChange={(next) => onAutoSwitchChange(provider.id, next)}
              onResume={
                onResumeAutoSwitch ? () => onResumeAutoSwitch(provider.id) : undefined
              }
            />
          )}
        </div>
      )}

      {settings.open && (
        <AgentSettingsDialog
          provider={provider}
          onClose={settings.onClose}
          onPathChanged={settings.onPathChanged}
          prompt={settings.prompt}
          continueLabel={settings.continueLabel}
          onContinue={settings.onContinue}
        >
          <section className="agent-settings-section">
            <div className="agent-settings-section-head">
              <h3>自动化</h3>
              <span className="agent-settings-sub">签到分区与调度时间窗</span>
            </div>
            <div className="claim-mode-picker" role="radiogroup" aria-label={`${provider.name} 分区`}>
              {CLAIM_MODE_OPTIONS.map((opt) => (
                <button
                  key={opt.mode}
                  type="button"
                  role="radio"
                  aria-checked={claimMode === opt.mode}
                  className={`claim-mode-option ${claimMode === opt.mode ? "active" : ""}`}
                  onClick={() => {
                    if (claimMode !== opt.mode) onClaimModeChange?.(provider.id, opt.mode);
                  }}
                >
                  {opt.label}
                </button>
              ))}
            </div>
            {claimMode === "auto" ? (
              <div className="agent-setting-list">
                <div className="agent-setting-row">
                  <label className="switch">
                    <input
                      type="checkbox"
                      checked={schedule.enabled}
                      onChange={(e) => onScheduleChange(provider.id, { enabled: e.target.checked })}
                    />
                    <span>自动签到</span>
                  </label>
                  <span className="agent-setting-hint">窗内每账号随机错峰执行</span>
                </div>

                <div className={`agent-setting-row ${schedule.enabled ? "" : "is-dim"}`}>
                  <span className="agent-setting-label">时间窗</span>
                  <span className="sched-win">
                    <TimeInput
                      value={schedule.startMinute}
                      onCommit={(m) => onScheduleChange(provider.id, { startMinute: m })}
                      ariaLabel={`${provider.name} 时间窗起`}
                    />
                    <span className="sched-dash">→</span>
                    <TimeInput
                      value={schedule.endMinute}
                      onCommit={(m) => onScheduleChange(provider.id, { endMinute: m })}
                      ariaLabel={`${provider.name} 时间窗止`}
                    />
                  </span>
                </div>
                {RESET_HINT[provider.id] && (
                  <p className="agent-setting-warn">{RESET_HINT[provider.id]}</p>
                )}
              </div>
            ) : (
              <p className="agent-settings-note">
                {claimMode === "none"
                  ? `${provider.name} 没有每日福利，这里只展示额度。`
                  : (provider.claimBlockedReason ??
                    `${provider.name} 每日额度需在官方客户端领取${
                      WELFARE_META[provider.id]?.timing
                        ? `（${WELFARE_META[provider.id].timing}）`
                        : ""
                    }，本工具只展示余额并提醒`)}
              </p>
            )}
          </section>
          {(schedule.switchable || schedule.chatSyncSupported) && (
            <section className="agent-settings-section">
              <div className="agent-settings-section-head">
                <h3>换号</h3>
                <span className="agent-settings-sub">会话与 CLI 联动</span>
              </div>
              <div className="agent-setting-list">
                {schedule.chatSyncSupported ? (
                  <div className="agent-setting-item">
                    <label className="switch">
                      <input
                        type="checkbox"
                        checked={schedule.chatSyncEnabled}
                        onChange={(e) => onChatSyncChange(provider.id, e.target.checked)}
                      />
                      <span>换号同步聊天记录</span>
                    </label>
                    <p className="agent-setting-desc" title={CHAT_SYNC_MINIMAX_NOTE}>
                      {CHAT_SYNC_HINT[provider.id] ?? "切换客户端账号时保留各账号的本地会话"}
                      <span className="agent-setting-desc-sub">（{CHAT_SYNC_MINIMAX_NOTE}）</span>
                    </p>
                  </div>
                ) : (
                  <div className="agent-setting-item">
                    <p className="agent-setting-desc">
                      {schedule.chatSyncNote ??
                        CHAT_SYNC_NOT_NEEDED[provider.id] ??
                        "换号只切登录态，不动聊天数据：本平台的会话不按账号隔离，不需要迁移"}
                    </p>
                  </div>
                )}
                {schedule.cliSyncSupported && CLI_SYNC_META[provider.id] && (
                  <div className="agent-setting-item">
                    <label className="switch">
                      <input
                        type="checkbox"
                        checked={schedule.cliSyncEnabled ?? false}
                        onChange={(e) => onCliSyncChange(provider.id, e.target.checked)}
                      />
                      <span>{CLI_SYNC_META[provider.id].label}</span>
                    </label>
                    <p className="agent-setting-desc">{CLI_SYNC_META[provider.id].hint}</p>
                  </div>
                )}
                {!schedule.autoSwitchSupported && schedule.autoSwitchNote && (
                  <div className="agent-setting-item">
                    <p className="agent-setting-desc">{schedule.autoSwitchNote}</p>
                  </div>
                )}
              </div>
            </section>
          )}
        </AgentSettingsDialog>
      )}

      {accounts.length === 0 ? (
        <div className="empty-state">
          <p>
            还没有账号。
            {provider.supportsDiscovery
              ? "点「从本机导入」读取本机客户端登录态。"
              : "点「添加账号」走一次浏览器授权。"}
          </p>
        </div>
      ) : (
        <>
          <div className="quota-stats summary">
            <div className="qstat">
              <span className="q-label">{labels.granted}</span>
              <span className="q-value lg">{fmtQuotaAmount(group.totalGranted, provider.id)}</span>
            </div>
            <div className="qstat">
              <span className="q-label">{labels.remaining}</span>
              <span className="q-value lg">{fmtQuotaAmount(group.totalRemaining, provider.id)}</span>
            </div>
            <div className="qstat">
              <span className="q-label">
                {claimMode === "none" ? "每日福利" : provider.supportsClaim ? "今日已签" : "今日已领取"}
              </span>
              <span className="q-value lg">
                {claimMode === "none" ? "无" : `${schedule.todayClaimed} / ${accounts.length}`}
              </span>
            </div>
          </div>

          <div className="acct-grid">
            {accounts.map((view) => (
              <AccountCard
                key={`${view.account.provider}:${view.account.id}`}
                view={view}
                busy={busy}
                quotaLoading={quotaLoadingId === `${view.account.provider}:${view.account.id}`}
                switchable={schedule.switchable}
                onSwitchClient={() =>
                  onSwitchClient(view.account.provider, view.account.id)
                }
                onCheckin={() =>
                  onCheckin(view.account.provider, view.account.id, accountDisplayName(view.account.label, view.remark))
                }
                onRefreshQuota={() =>
                  onRefreshQuota(view.account.provider, view.account.id)
                }
                onSetActive={() =>
                  onSetActive(view.account.provider, view.account.id)
                }
                onLaunch={() => onLaunch(view.account.provider, view.account.id)}
                onRemove={() =>
                  onRemove(view.account.provider, view.account.id, accountDisplayName(view.account.label, view.remark))
                }
                onSetRemark={(remark, primary) =>
                  onSetRemark(view.account.provider, view.account.id, remark, primary)
                }
                travelBusy={travelBusy}
                onRunTravel={
                  provider.id === "workbuddy" && onRunTravel
                    ? () => onRunTravel(view.account.id)
                    : undefined
                }
              />
            ))}
          </div>
        </>
      )}
    </section>
  );
}
