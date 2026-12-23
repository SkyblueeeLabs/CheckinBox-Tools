import { useState, type ReactNode } from "react";
import { accountDisplayName, accountPrimaryName, agentVisibilityOf, type AgentGroup, type AgentVisibility, type Overview } from "../lib/types";
import { checkinProgress, claimModeOf, groupCheckinStats } from "../lib/groups";
import { fmtCompact, fmtPoints, fmtQuotaAmount, quotaUnit } from "../lib/api";
import { EXPIRY_WINDOW_DAYS, expiringAccounts } from "../lib/expiry";
import { agentIcon, iconNeedsPad } from "../lib/agentIcons";
import { welfareOf } from "../lib/welfare";
import { officialSiteOf } from "../lib/officialSites";
import { api } from "../lib/api";
import { WebPerkHomeCards, WEB_PERKS_FOOTNOTE } from "./WebPerks";

interface Props {
  overview: Overview;
  groups: AgentGroup[];
  /** 点击某个 agent 卡 → 跳到该平台的面板 */
  onOpenAgent: (id: string) => void;
  announcement?: ReactNode;
  /** 每个平台的显示开关；没列出的平台全部显示 */
  visibility: Record<string, AgentVisibility>;
  /** 打开网页福利外链（交给 App 的系统浏览器逻辑） */
  onOpenWebsite?: (url: string) => void;
}

/**
 * 首页总览。
 *
 * 上面是全局关键指标（剩余/发放总积分、账号总数、今日已签），
 * 下面是每个 agent 一张卡：官方图标、积分、账号数、今日签到状态，
 * 点击卡片跳到该平台的详情面板。
 */
const EXPIRING_COLLAPSED_KEY = "checkinbox.dash.expiringCollapsed";

function readExpiringCollapsed(): boolean {
  try {
    return window.localStorage.getItem(EXPIRING_COLLAPSED_KEY) === "1";
  } catch {
    return false;
  }
}

export default function DashboardPanel({ overview, groups, onOpenAgent, announcement, visibility, onOpenWebsite }: Props) {
  const [expiringCollapsed, setExpiringCollapsed] = useState<boolean>(readExpiringCollapsed);
  const toggleExpiringCollapsed = () => {
    setExpiringCollapsed((prev) => {
      const next = !prev;
      try {
        window.localStorage.setItem(EXPIRING_COLLAPSED_KEY, next ? "1" : "0");
      } catch {
        // 忽略受限环境下的存储异常
      }
      return next;
    });
  };
  // 全局指标保持全量口径（与顶栏「今日已签 N/M」一致）；
  // 首页隐藏只影响下面的到期列表和 agent 卡片，不改汇总数字。
  const homeVisible = (id: string) => agentVisibilityOf(visibility, id).home;
  // 首页按三区分组展示，和侧栏一致；默认所有平台都上首页（可在「管理平台显示」里关）
  const visibleGroups = groups.filter((g) => homeVisible(g.provider.id));
  const autoGroups = visibleGroups.filter((g) => claimModeOf(g) === "auto");
  const manualGroups = visibleGroups.filter((g) => claimModeOf(g) === "manual");
  const noneGroups = visibleGroups.filter((g) => claimModeOf(g) === "none");
  const sections = [
    {
      mode: "auto",
      label: "自动签到",
      hint: "WorkBuddy / MiniMax Code / Trae / 豆包免费用户每天可领；Qoder CN 限新注册或付费用户",
      items: autoGroups,
    },
    {
      mode: "manual",
      label: "需手动领取",
      hint: "ZCode 的 Tokens 活动暂时下线",
      items: manualGroups,
    },
    {
      mode: "none",
      label: "仅查看额度",
      hint: "没有每日签到，只展示额度：妙手是注册送 1,000 + 每月自动发 200",
      items: noneGroups,
    },
  ];
  // 今日已签：只统计应签账号（排除无每日福利 / 明确不可签 / 关闭自动签到的账号）
  const progress = checkinProgress(groups);
  const dailyAccountCount = progress.total;
  const claimedCount = progress.claimed;
  const autoClaimableCount = autoGroups
    .filter((g) => g.schedule.enabled)
    .reduce((s, g) => s + groupCheckinStats(g).claimable, 0);
  const manualClaimableCount = manualGroups.reduce(
    (s, g) => s + groupCheckinStats(g).claimable,
    0
  );
  const pointsGroups = groups.filter((g) => quotaUnit(g.provider.id) !== "Token");
  const tokenGroups = groups.filter((g) => quotaUnit(g.provider.id) === "Token");
  const pointsRemaining = pointsGroups.reduce((s, g) => s + g.totalRemaining, 0);
  const pointsGranted = pointsGroups.reduce((s, g) => s + g.totalGranted, 0);
  const tokenRemaining = tokenGroups.reduce((s, g) => s + g.totalRemaining, 0);
  const tokenGranted = tokenGroups.reduce((s, g) => s + g.totalGranted, 0);
  const hasTokenQuota = tokenRemaining > 0 || tokenGranted > 0;
  const tokenProviderLabel = tokenGroups
    .filter((g) => g.totalRemaining > 0 || g.totalGranted > 0)
    .map((g) => g.provider.name)
    .join("/") || "Token 平台";
  const accountCount = overview.accounts.length;
  const expiring = expiringAccounts(overview.accounts).filter((x) =>
    homeVisible(x.view.account.provider)
  );
  const totalExpiring = expiring.reduce((s, x) => s + x.credits.remaining, 0);
  // 到期汇总的计量单位：全部同一单位就说它，混合（ZCode Token + 其它积分）就标出来
  const expiringUnits = [...new Set(expiring.map((x) => quotaUnit(x.view.account.provider)))];
  const expiringUnitText = expiringUnits.length === 1 ? expiringUnits[0] : expiringUnits.join("+");

  const claimSub = (() => {
    const base = (() => {
      if (dailyAccountCount === 0) return "暂无可签账号";
      if (autoClaimableCount > 0 && manualClaimableCount > 0) {
        return `${autoClaimableCount} 个可签 · ${manualClaimableCount} 个待手领`;
      }
      if (autoClaimableCount > 0) return `${autoClaimableCount} 个待签`;
      if (manualClaimableCount > 0) return `${manualClaimableCount} 个待手领`;
      return "全部处理完毕";
    })();
    return progress.excluded > 0 ? `${base} · ${progress.excluded} 个未计入` : base;
  })();

  const excludedDetail = [
    progress.excludedNoDaily > 0 ? `无每日福利 ${progress.excludedNoDaily}` : "",
    progress.excludedNotAvailable > 0 ? `今日不可签 ${progress.excludedNotAvailable}` : "",
    progress.excludedAutoOff > 0 ? `已关自动签到 ${progress.excludedAutoOff}` : "",
  ]
    .filter(Boolean)
    .join(" · ");

  const claimedPct = progress.pct;
  const remainingPct =
    pointsGranted > 0 ? Math.min(100, Math.max(0, Math.round((pointsRemaining / pointsGranted) * 100))) : 0;

  // 通用积分与 Token 额度拆开展示，避免 3 亿 Token 把几千积分淹没成 300.0M
  const stats = [
    {
      label: hasTokenQuota ? "剩余通用积分" : "剩余总积分",
      value: fmtCompact(pointsRemaining),
      full: fmtPoints(pointsRemaining),
      sub: hasTokenQuota
        ? tokenRemaining > 0
          ? `另 ${tokenProviderLabel} ${fmtQuotaAmount(tokenRemaining, tokenGroups[0].provider.id)} Token`
          : "不含 Token 额度"
        : undefined,
      tone: undefined as "warn" | undefined,
      gauge: {
        pct: remainingPct,
        offset: Math.round(120 - (120 * remainingPct) / 100),
        color: "var(--blue)",
        delay: "0ms",
      },
    },
    {
      label: hasTokenQuota ? "累计发放积分" : "累计发放总积分",
      value: fmtCompact(pointsGranted),
      full: fmtPoints(pointsGranted),
      sub: hasTokenQuota ? "不含 Token 额度" : undefined,
      tone: undefined as "warn" | undefined,
      gauge: undefined,
    },
    {
      label: "账号总数",
      value: String(accountCount),
      full: undefined,
      sub: `${groups.length} 个平台`,
      tone: undefined as "warn" | undefined,
      gauge: undefined,
    },
    {
      label: "今日已签",
      value: `${claimedCount} / ${dailyAccountCount}`,
      full: excludedDetail ? `已排除 ${progress.excluded} 个账号：${excludedDetail}` : undefined,
      sub: claimSub,
      tone: (autoClaimableCount > 0 || manualClaimableCount > 0 ? "warn" : undefined) as "warn" | undefined,
      gauge: {
        pct: claimedPct,
        offset: Math.round(120 - (120 * claimedPct) / 100),
        color: "var(--green)",
        delay: "90ms",
      },
    },
  ];

  return (
    <section className="panel dash">
      {/* 顶部不再重复「总览」标题 —— 顶栏已经标了当前页面，面板头纯属多余
          （平台/账号数在侧栏与顶栏「今日已签 N/M」里都能看到） */}

      {announcement}

      {/* ---------- 全局关键指标（v0.3 磨砂光斑呼吸 Hero 容器） ---------- */}
      <div className="dash-hero breathing">
        <div className="orb-layer" aria-hidden="true">
          <div className="orb orb-1" />
          <div className="orb orb-2" />
          <div className="orb orb-3" />
        </div>
        <div className="dash-stats">
          {stats.map((s) => (
            <div key={s.label} className={`dash-stat ${s.gauge ? "has-gauge" : ""}`}>
              {s.gauge && (
                <div
                  className="gauge-wrap sweeping"
                  style={{
                    ["--target-offset" as string]: String(s.gauge.offset),
                    ["--gauge-color" as string]: s.gauge.color,
                    ["--delay" as string]: s.gauge.delay,
                  }}
                  aria-hidden="true"
                >
                  <svg className="gauge-svg" viewBox="0 0 56 56">
                    <path className="gauge-track" d="M 13.8 42.2 A 20 20 0 1 1 42.2 42.2" />
                    <path className="gauge-fill" d="M 13.8 42.2 A 20 20 0 1 1 42.2 42.2" />
                  </svg>
                  <span className="gauge-center">{s.gauge.pct}%</span>
                </div>
              )}
              <div className="dash-stat-copy">
                <span className="dash-stat-label">{s.label}</span>
                <span className="dash-stat-value" title={s.full}>{s.value}</span>
                {s.sub && (
                  <span className={`dash-stat-sub ${s.tone ?? ""}`} title={s.full}>
                    {s.sub}
                  </span>
                )}
              </div>
            </div>
          ))}
        </div>
      </div>

      {/* ---------- 即将到期（按紧迫度排序，可收起并记住状态） ---------- */}
      {expiring.length > 0 && (
        <div className={`dash-expiring ${expiringCollapsed ? "is-collapsed" : ""}`}>
          <button
            type="button"
            className="dash-expiring-head"
            aria-expanded={!expiringCollapsed}
            onClick={toggleExpiringCollapsed}
            title={expiringCollapsed ? "展开即将到期列表" : "收起即将到期列表"}
          >
            <span className="dash-expiring-title">{EXPIRY_WINDOW_DAYS} 天内到期</span>
            <span className="dash-expiring-meta">
              <span>
                {expiring.length} 个账号 · {fmtCompact(totalExpiring)} {expiringUnitText}
              </span>
              <span className="dash-expiring-toggle">
                <span>{expiringCollapsed ? "展开" : "收起"}</span>
                <svg
                  className="dash-expiring-caret"
                  viewBox="0 0 16 16"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="1.8"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  aria-hidden="true"
                >
                  <path d="M4 6l4 4 4-4" />
                </svg>
              </span>
            </span>
          </button>
          {!expiringCollapsed && (
            <div className="dash-expiring-list">
              {expiring.map(({ view, credits }) => {
                const icon = agentIcon(view.account.provider);
                return (
                  <button
                    key={`${view.account.provider}:${view.account.id}`}
                    className="dash-expiring-row"
                    style={{ ["--agent-accent" as string]: view.accent }}
                    onClick={() => onOpenAgent(view.account.provider)}
                    title={`${fmtQuotaAmount(credits.remaining, view.account.provider)} ${quotaUnit(view.account.provider)}将在 ${credits.daysLeft} 天内到期，点击去处理`}
                  >
                    <span className="side-mark">
                      {icon ? (
                        <img
                          src={icon}
                          alt=""
                          className={`mark-img ${iconNeedsPad(view.account.provider) ? "pad" : ""}`}
                          draggable={false}
                        />
                      ) : (
                        accountPrimaryName(view.account.label, view.remark).slice(0, 1)
                      )}
                    </span>
                    <span className="dash-expiring-name">
                      <strong>{accountDisplayName(view.account.label, view.remark)}</strong>
                      <span>{view.providerName}</span>
                    </span>
                    <span className="dash-expiring-pts">
                      <b className="num">{fmtQuotaAmount(credits.remaining, view.account.provider)}</b>
                      <span className={credits.daysLeft <= 3 ? "urgent" : undefined}>
                        {credits.daysLeft} 天
                      </span>
                    </span>
                  </button>
                );
              })}
            </div>
          )}
        </div>
      )}

      {/* ---------- 各 agent 卡 ---------- */}
      <div className="dash-agents">
        {visibleGroups.length === 0 && groups.length > 0 && (
          <p className="empty-state">
            所有平台已在首页隐藏。点侧栏 Agents 旁的眼睛图标可恢复显示。
          </p>
        )}
        {sections.map((section) => section.items.length > 0 && (
          <div className="dash-section" key={section.mode}>
            <h3 className="dash-section-title" title={section.hint}>{section.label}</h3>
            <div className="dash-section-grid">
        {section.items.map((g) => {
          const icon = agentIcon(g.provider.id);
          const mode = claimModeOf(g);
          const autoOff = mode === "auto" && !g.schedule.enabled;
          const gStats = groupCheckinStats(g);
          const allClaimed = gStats.total > 0 && gStats.claimed === gStats.total;
          // 不代领的平台（ZCode）说「领取」，其它说「签」
          const verb = g.provider.supportsClaim ? "签" : "领取";
          const stateText = (() => {
            if (g.accounts.length === 0) return "暂无账号";
            if (mode === "none") return "仅查看额度";
            if (autoOff) return "自动签到已关闭";
            if (gStats.total === 0) return "今日不可签";
            if (gStats.claimable > 0) return `${gStats.claimable} 个待${verb}`;
            if (allClaimed) return `今日全部已${verb}`;
            if (gStats.claimed > 0) return `已${verb} ${gStats.claimed}/${gStats.total}`;
            return "今日未处理";
          })();
          const stateTone = (() => {
            if (g.accounts.length === 0) return "dim";
            if (mode === "none" || autoOff || gStats.total === 0) return "dim";
            if (gStats.claimable > 0) return "warn";
            if (allClaimed) return "ok";
            return "dim";
          })();
          // 福利画像：每天大概多少、能不能自动领、不能领的节奏（一次性/时间窗）
          const welfare = welfareOf(g);
          const official = officialSiteOf(g.provider.id);
          return (
            <div className="dash-agent-wrap" key={g.provider.id}>
            <button
              className="dash-agent"
              style={{ ["--agent-accent" as string]: g.provider.accent }}
              onClick={() => onOpenAgent(g.provider.id)}
              title={`打开 ${g.provider.name} 面板`}
            >
              <header className="dash-agent-head">
                <span className="side-mark">
                  {icon ? (
                    <img
                      src={icon}
                      alt=""
                      className={`mark-img ${iconNeedsPad(g.provider.id) ? "pad" : ""}`}
                      draggable={false}
                    />
                  ) : (
                    g.provider.name.slice(0, 1)
                  )}
                </span>
                <span className="dash-agent-name">
                  <strong>{g.provider.name}</strong>
                  <span className={`dash-agent-state ${stateTone}`}>{stateText}</span>
                </span>
                <span className="dash-agent-count">{g.accounts.length} 个账号</span>
              </header>
              <div className="dash-agent-stats">
                <span className="dash-agent-stat">
                  <i>剩余</i>
                  <b className="num" title={fmtPoints(g.totalRemaining)}>
                    {fmtQuotaAmount(g.totalRemaining, g.provider.id)}
                  </b>
                </span>
                <span className="dash-agent-stat">
                  <i>发放</i>
                  <b className="num" title={fmtPoints(g.totalGranted)}>
                    {fmtQuotaAmount(g.totalGranted, g.provider.id)}
                  </b>
                </span>
              </div>

              <div className="dash-agent-welfare" title={welfare.title}>
                {welfare.benefits.map((b) => (
                  <span className="welfare-benefit" key={b.kind}>
                    <span className="welfare-amount">{b.label}</span>
                    {b.modeText && (
                      <span className={`welfare-mode ${b.mode}`}>{b.modeText}</span>
                    )}
                  </span>
                ))}
                {welfare.note && <span className="welfare-note">{welfare.note}</span>}
                {welfare.extraNote && (
                  <span className="welfare-note">{welfare.extraNote}</span>
                )}
                {welfare.freeText && (
                  <span className="welfare-note">{welfare.freeText}</span>
                )}
              </div>
            </button>
            {official && (
              <a
                className="dash-agent-site"
                href={official}
                target="_blank"
                rel="noreferrer"
                title={`打开 ${g.provider.name} 官网`}
                onClick={(e) => {
                  e.preventDefault();
                  e.stopPropagation();
                  void api.openExternal(official);
                }}
              >
                官网 ↗
              </a>
            )}
            </div>
          );
        })}
            </div>
          </div>
        ))}

        {/* ---------- 网页福利（纯推广链接，不计入账号与签到统计） ---------- */}
        <div className="dash-section web-perks-section">
          <h3 className="dash-section-title" title="免费 API 入口 · 点击跳转官网使用">网页福利</h3>
          <div className="dash-section-grid">
            <WebPerkHomeCards onOpenWebsite={onOpenWebsite} />
          </div>
          <p className="web-perks-footnote">{WEB_PERKS_FOOTNOTE}</p>
        </div>
      </div>
    </section>
  );
}
