import { useEffect, useMemo, useState, type ReactNode } from "react";
import { api } from "../lib/api";
import type { AppConfig, CloseAction, LightweightStyle, Overview, UpdateSource } from "../lib/types";
import { updateInstallKindLabel } from "../lib/update";
import { useMotion, useTheme, type ThemePref } from "../lib/theme";
import { useCoverRitual, useCoverSound } from "../lib/coverRitual";
import TimeInput from "./TimeInput";
import BackupPanel from "./BackupPanel";
import TransferDialog from "./TransferDialog";

const GITHUB_REPO_URL = "https://github.com/SkyblueeeLabs/CheckinBox-Tools";
const GITHUB_PR_URL = `${GITHUB_REPO_URL}/pulls`;
const GITHUB_ISSUE_URL = `${GITHUB_REPO_URL}/issues/new`;

const CLOSE_OPTIONS: Array<{ value: CloseAction; label: string; desc: string }> = [
  { value: "ask", label: "每次询问", desc: "弹确认框，自己选最小化还是退出" },
  { value: "tray", label: "最小化到系统托盘", desc: "后台继续签到和同步" },
  { value: "exit", label: "直接退出", desc: "关闭窗口即结束程序" },
];

const LIGHTWEIGHT_STYLE_OPTIONS: Array<{ value: LightweightStyle; label: string; desc: string }> = [
  { value: "mini", label: "迷你状态窗", desc: "保留关键信息和快捷签到按钮" },
  { value: "silent", label: "完全静默", desc: "不保留窗口，只留托盘和后台任务，最省内存" },
];

/** 界面自动刷新间隔预设（秒），交互照 Cockpit Tools 的「预设 + 自定义」下拉 */
const UI_REFRESH_PRESETS: Array<{ value: number; label: string }> = [
  { value: 0, label: "关闭（仅手动刷新）" },
  { value: 15, label: "15 秒" },
  { value: 30, label: "30 秒" },
  { value: 45, label: "45 秒（默认）" },
  { value: 60, label: "1 分钟" },
  { value: 120, label: "2 分钟" },
  { value: 300, label: "5 分钟" },
  { value: 600, label: "10 分钟" },
];

/** 设置页的可折叠卡片：默认收起，点标题展开。 */
function SetBlock({
  id,
  title,
  pill,
  meta,
  action,
  wide,
  open,
  onToggle,
  children,
}: {
  id?: string;
  title: string;
  pill?: string;
  meta?: string;
  action?: ReactNode;
  /** 占满整行（说明这类长文本块用） */
  wide?: boolean;
  open: boolean;
  onToggle: () => void;
  children: ReactNode;
}) {
  return (
    <div id={id} className={`set-block ${open ? "open" : ""} ${wide ? "wide" : ""}`.trim()}>
      <div className="set-block-head">
        <button
          type="button"
          className="set-toggle"
          aria-expanded={open}
          onClick={onToggle}
        >
          <svg
            className="set-chevron"
            width="14"
            height="14"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden
          >
            <path d="m6 9 6 6 6-6" />
          </svg>
          <span className="set-title">{title}</span>
          {pill && <span className="set-meta-pill">{pill}</span>}
          {meta && <span className="set-meta">{meta}</span>}
        </button>
        {action && <div className="set-head-action">{action}</div>}
      </div>
      {open && <div className="set-block-body">{children}</div>}
    </div>
  );
}

interface Props {
  overview: Overview;
  config: AppConfig;
  busy: boolean;
  syncing: boolean;
  onSchedulerEnabled: (enabled: boolean) => void;
  onSyncEnabled: (enabled: boolean) => void;
  onCatchUpMissedWindow?: (enabled: boolean) => void;
  currentVersion?: string;
  updateChecking?: boolean;
  updateAutoCheck?: boolean;
  updateSource?: UpdateSource;
  updateSkippedVersion?: string;
  updateLastCheckAt?: number;
  installKind?: "nsis" | "msi" | "portable" | "macos" | null;
  onUpdateAutoCheck?: (enabled: boolean) => void;
  onUpdateSourceChange?: (source: UpdateSource) => void;
  onCheckUpdate?: () => void;
  onClearSkippedVersion?: () => void;
  onRefreshInterval: (providerId: string, minutes: number) => void;
  onUiRefreshInterval: (seconds: number) => void;
  onScheduleChange: (
    providerId: string,
    patch: { enabled?: boolean; startMinute?: number; endMinute?: number }
  ) => void;
  onSyncNow: () => void;
  onOpenDataDir: () => void;
  onCloseAction: (action: CloseAction) => void;
  onLightweightModeChange: (enabled: boolean, style: LightweightStyle) => void;
  /** null = 状态还没读到 / 读取失败 */
  autostartEnabled: boolean | null;
  onAutostartChange: (enabled: boolean) => void;
  onNotificationsEnabled: (enabled: boolean) => void;
  onAlertChange: (providerId: string, value: number) => void;
  onAlertEnabledChange: (providerId: string, enabled: boolean) => void;
  onTestNotification: () => void;
  /** 重新查看功能引导（切回首页并打开分步高亮） */
  onStartTour?: () => void;
  /** 打开更新日志弹窗 */
  onOpenChangelog?: () => void;
  /** 打开外部网页链接 */
  onOpenWebsite?: (url: string) => void;
  /** 修改历史备份自动清理策略 */
  onBackupRetentionChange?: (enabled: boolean, keepDays: number) => Promise<void> | void;
  /** 从通知等入口跳转过来时，自动展开并定位到指定设置块 */
  focusBlock?: { block: string; nonce: number } | null;
}

/**
 * 设置页。
 *
 * 「自动同步」参考 Cockpit Tools 的 `*_auto_refresh_minutes`：按 agent 各自配间隔，
 * 后台到点就刷新积分 / 签到状态 / 账号资料。跨天时不看间隔，强制同步一次 ——
 * 这样新的一天开始后，「今日已签 / 今日可签」不会停在昨天。
 * 界面自动刷新（前台轮询）的间隔也在这里开放，预设 + 自定义同样照上游交互。
 */
export default function SettingsPanel({
  overview,
  config,
  busy,
  syncing,
  onSchedulerEnabled,
  onSyncEnabled,
  onCatchUpMissedWindow,
  currentVersion,
  updateChecking,
  updateAutoCheck,
  updateSource,
  updateSkippedVersion,
  updateLastCheckAt,
  installKind,
  onUpdateAutoCheck,
  onUpdateSourceChange,
  onCheckUpdate,
  onClearSkippedVersion,
  onRefreshInterval,
  onUiRefreshInterval,
  onScheduleChange,
  onSyncNow,
  onOpenDataDir,
  onCloseAction,
  onLightweightModeChange,
  autostartEnabled,
  onAutostartChange,
  onNotificationsEnabled,
  onAlertChange,
  onAlertEnabledChange,
  onTestNotification,
  onStartTour,
  onOpenChangelog,
  onOpenWebsite,
  onBackupRetentionChange,
  focusBlock,
}: Props) {
  const providers = overview.providers;
  const agents = overview.agents;
  const { pref: themePref, setPref: setThemePref } = useTheme();
  const { enabled: motionEnabled, setEnabled: setMotionEnabled } = useMotion();
  const [coverRitualEnabled, setCoverRitualEnabled] = useCoverRitual();
  const [coverSoundEnabled, setCoverSoundEnabled] = useCoverSound();

  /** 设置页分 tab：「常规」放同步/调度/数据说明，「历史备份」放换号聊天记录的备份管理。 */
  const [tab, setTab] = useState<"general" | "backups">("general");
  /** 展开的卡片（默认全收起）。允许多张同时展开。 */
  // 「说明」默认展开：里面是使用边界与风险声明，第一次打开设置就该看到
  const [openBlocks, setOpenBlocks] = useState<Set<string>>(() => new Set(["about"]));

  useEffect(() => {
    if (!focusBlock) return;
    setTab("general");
    setOpenBlocks((prev) => {
      if (prev.has(focusBlock.block)) return prev;
      const next = new Set(prev);
      next.add(focusBlock.block);
      return next;
    });
    const timer = window.setTimeout(() => {
      const element = document.getElementById(`set-block-${focusBlock.block}`);
      const scrollRoot = element?.closest(".main") as HTMLElement | null;
      if (scrollRoot && element) {
        // 顶部 tab 栏在设置页内吸顶（top: 70px 给顶栏让位），把目标板块定位到
        // 吸顶 tab 栏下方，既不会太低，也不至于把 tab 栏滚走。
        const header = scrollRoot.querySelector<HTMLElement>(".set-header");
        const stickyHeaderHeight = 70 + (header?.offsetHeight ?? 0) + 12;
        const rootRect = scrollRoot.getBoundingClientRect();
        const targetRect = element.getBoundingClientRect();
        const nextTop =
          scrollRoot.scrollTop + (targetRect.top - rootRect.top) - stickyHeaderHeight;
        scrollRoot.scrollTop = Math.max(0, nextTop);
      } else {
        element?.scrollIntoView?.({ block: "start" });
      }
    }, 0);
    return () => window.clearTimeout(timer);
  }, [focusBlock]);
  const toggleBlock = (id: string) =>
    setOpenBlocks((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  const closeLabel =
    CLOSE_OPTIONS.find((o) => o.value === config.closeAction)?.label ?? "";
  const autoCheck = updateAutoCheck !== false;
  const lastCheckLabel = updateLastCheckAt
    ? new Date(updateLastCheckAt * 1000).toLocaleString("zh-CN", {
        month: "2-digit",
        day: "2-digit",
        hour: "2-digit",
        minute: "2-digit",
      })
    : "";

  // 界面自动刷新：预设下拉 + 自定义秒数（10–3600），照上游 onBlur/Enter 提交
  const uiSeconds = config.uiRefreshSeconds ?? 45;
  const uiIsPreset = UI_REFRESH_PRESETS.some((p) => p.value === uiSeconds);
  const [uiCustomMode, setUiCustomMode] = useState(false);
  const [uiCustomDraft, setUiCustomDraft] = useState("45");
  /** 账号迁移对话框：null = 关闭 */
  const [transferMode, setTransferMode] = useState<"export" | "import" | null>(null);
  const commitUiCustom = () => {
    const n = Number(uiCustomDraft);
    const seconds =
      uiCustomDraft.trim() === "" || !Number.isFinite(n)
        ? 45
        : Math.min(3600, Math.max(10, Math.round(n)));
    setUiCustomMode(false);
    onUiRefreshInterval(seconds);
  };

  const providerNames = useMemo(
    () => Object.fromEntries(providers.map((p) => [p.id, p.name])),
    [providers]
  );
  const providerAccents = useMemo(
    () => Object.fromEntries(providers.map((p) => [p.id, p.accent])),
    [providers]
  );
  const uiRefreshBadge =
    uiSeconds <= 0
      ? "手动刷新"
      : uiSeconds >= 60 && uiSeconds % 60 === 0
        ? `${uiSeconds / 60} 分钟刷新`
        : `${uiSeconds} 秒界面刷新`;
  const schedProviders = providers.filter((p) => !!agents[p.id]);
  const schedEnabledCount = schedProviders.filter((p) => agents[p.id]?.enabled).length;
  const updateSourceLabel =
    updateSource === "gitee" ? "国内镜像" : updateSource === "github" ? "GitHub" : "自动源";

  const openExternal = (url: string) => {
    if (onOpenWebsite) {
      onOpenWebsite(url);
    } else {
      void api.openExternal(url);
    }
  };

  return (
    <section className="panel settings">
      <div className="settings-wrap">
        <div className="set-community-banner" role="region" aria-label="开源共建与反馈">
          <div className="set-community-info">
            <span className="set-community-mark" aria-hidden="true">
              <svg width="20" height="20" viewBox="0 0 24 24" fill="currentColor">
                <path d="M12 2C6.477 2 2 6.484 2 12.017c0 4.425 2.865 8.18 6.839 9.504.5.092.682-.217.682-.483 0-.237-.008-.868-.013-1.703-2.782.605-3.369-1.343-3.369-1.343-.454-1.158-1.11-1.466-1.11-1.466-.908-.62.069-.608.069-.608 1.003.07 1.53 1.032 1.53 1.032.892 1.53 2.341 1.088 2.91.832.092-.647.35-1.088.636-1.338-2.22-.253-4.555-1.113-4.555-4.951 0-1.093.39-1.988 1.029-2.688-.103-.253-.446-1.272.098-2.65 0 0 .84-.27 2.75 1.026A9.564 9.564 0 0 1 12 6.844a9.59 9.59 0 0 1 2.504.337c1.909-1.296 2.747-1.027 2.747-1.027.546 1.379.202 2.398.1 2.651.64.7 1.028 1.595 1.028 2.688 0 3.848-2.339 4.695-4.566 4.943.359.309.678.92.678 1.855 0 1.338-.012 2.419-.012 2.747 0 .268.18.58.688.482A10.02 10.02 0 0 0 22 12.017C22 6.484 17.522 2 12 2Z" />
              </svg>
            </span>
            <div className="set-community-copy">
              <strong className="set-community-title">开源共建 · 欢迎一起打磨 CheckinBox</strong>
              <p className="set-community-desc">
                觉得不错可以点个 Star，觉得不够好欢迎提 PR 一起建设，发现问题随时来提 Issue。
              </p>
            </div>
          </div>
          <div className="set-community-actions">
            <button
              type="button"
              className="btn small set-community-btn is-star"
              onClick={() => openExternal(GITHUB_REPO_URL)}
              title="前往 GitHub 仓库点个 Star"
            >
              <svg width="13" height="13" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                <path d="M12 2.6l2.92 5.92 6.53.95-4.72 4.6 1.11 6.5L12 17.5l-5.84 3.07 1.11-6.5-4.72-4.6 6.53-.95L12 2.6z" />
              </svg>
              点个 Star
            </button>
            <button
              type="button"
              className="btn small set-community-btn"
              onClick={() => openExternal(GITHUB_PR_URL)}
              title="前往 GitHub Pull Requests 参与共建"
            >
              参与建设 PR
            </button>
            <button
              type="button"
              className="btn small set-community-btn"
              onClick={() => openExternal(GITHUB_ISSUE_URL)}
              title="前往 GitHub 提交问题或建议"
            >
              提 Issue
            </button>
          </div>
        </div>

        <div className="set-header">
          <div className="set-tabs" role="tablist">
            <button
              role="tab"
              aria-selected={tab === "general"}
              className={`set-tab ${tab === "general" ? "active" : ""}`}
              onClick={() => setTab("general")}
            >
              常规
            </button>
            <button
              role="tab"
              aria-selected={tab === "backups"}
              className={`set-tab ${tab === "backups" ? "active" : ""}`}
              onClick={() => setTab("backups")}
            >
              历史备份
            </button>
          </div>
          <div className="set-header-actions">
            <button className="btn small" onClick={onSyncNow} disabled={busy || syncing}>
              {syncing ? "同步中…" : "立即同步"}
            </button>
            <button className="btn small" onClick={onOpenDataDir} disabled={busy}>
              打开数据目录
            </button>
          </div>
        </div>

      {tab === "backups" ? (
        <BackupPanel
          providerNames={providerNames}
          providerAccents={providerAccents}
          retention={config.backupRetention}
          onRetentionChange={onBackupRetentionChange}
        />
      ) : (
        <div className="set-grid">
        <div className="set-group-label">外观与系统</div>

        {/* ---------- 外观与动效（v0.3 语义化亮 / 暗双主题 + 精致微交互开关 + 每日敲蛋仪式） ---------- */}
        <SetBlock
          title="外观与动效"
          meta={`${themePref === "system" ? "跟随系统" : themePref === "dark" ? "深色" : "浅色"}${motionEnabled ? "" : " · 减弱动效"}${coverRitualEnabled ? " · 敲蛋仪式" : ""}`}
          open={openBlocks.has("appearance")}
          onToggle={() => toggleBlock("appearance")}
        >
          <div className="set-row">
            <div className="set-row-label">
              <span className="set-row-title">界面主题</span>
              <span className="set-row-desc">所有卡片层级、描边、蛋托封面与弹窗自动适配深浅色。</span>
            </div>
            <div className="theme-seg" role="radiogroup" aria-label="界面主题">
              {(
                [
                  { value: "light", label: "浅色" },
                  { value: "dark", label: "深色" },
                  { value: "system", label: "跟随系统" },
                ] as Array<{ value: ThemePref; label: string }>
              ).map((opt) => (
                <button
                  key={opt.value}
                  type="button"
                  role="radio"
                  aria-checked={themePref === opt.value}
                  className={`theme-seg-btn ${themePref === opt.value ? "active" : ""}`}
                  onClick={() => setThemePref(opt.value)}
                >
                  {opt.label}
                </button>
              ))}
            </div>
          </div>
          <div className="set-row">
            <div className="set-row-label">
              <span className="set-row-title">精致微交互</span>
              <span className="set-row-desc">开启 270° 扫针自检、光斑呼吸、准星锁定与签到成功抬升反馈。</span>
            </div>
            <label className="switch">
              <input
                type="checkbox"
                checked={motionEnabled}
                onChange={(e) => setMotionEnabled(e.target.checked)}
              />
              <span>{motionEnabled ? "已开启" : "已减弱"}</span>
            </label>
          </div>
          <div className="set-row">
            <div className="set-row-label">
              <span className="set-row-title">启动页敲蛋仪式</span>
              <span className="set-row-desc">
                积分仍照常自动领取不延迟；开启后当天已代领的蛋在启动页保留为待敲开状态，每天可亲手敲一次，随机开出金蛋、银蛋或铜蛋；今日无可领与无每日福利的蛋敲开是空蛋壳，手动领取没领到的敲出「漏领」空壳并引导去领。
              </span>
            </div>
            <label className="switch">
              <input
                type="checkbox"
                aria-label="启动页敲蛋仪式"
                checked={coverRitualEnabled}
                onChange={(e) => setCoverRitualEnabled(e.target.checked)}
              />
              <span>{coverRitualEnabled ? "已开启" : "已关闭"}</span>
            </label>
          </div>
          <div className="set-row">
            <div className="set-row-label">
              <span className="set-row-title">敲蛋音效</span>
              <span className="set-row-desc">
                亲手敲蛋与盲盒揭晓时播放轻柔的瓷壳敲击、碎壳与品质泛音；仅在交互时发声，进入封面自动落位不响。
              </span>
            </div>
            <label className="switch">
              <input
                type="checkbox"
                aria-label="敲蛋音效"
                checked={coverSoundEnabled}
                onChange={(e) => setCoverSoundEnabled(e.target.checked)}
              />
              <span>{coverSoundEnabled ? "已开启" : "已关闭"}</span>
            </label>
          </div>
          <div className="set-row">
            <div className="set-row-label">
              <span className="set-row-title">功能引导</span>
              <span className="set-row-desc">重新浏览首页总览、平台签到、侧栏、自动签到和网页福利。</span>
            </div>
            <div className="set-row-control">
              <button type="button" className="btn small" onClick={() => onStartTour?.()}>
                重新查看引导
              </button>
            </div>
          </div>
        </SetBlock>

        {/* ---------- 关闭窗口 ---------- */}
        <SetBlock
          title="关闭窗口"
          pill={closeLabel || undefined}
          open={openBlocks.has("close")}
          onToggle={() => toggleBlock("close")}
        >
          <p className="set-hint">
            点右上角 × 时的行为。最小化到托盘后，自动签到和后台同步会继续运行；
            要彻底结束程序，用托盘右键菜单里的「退出」。
            {config.lightweightEnabled && "（已开启轻量模式，关闭窗口时优先按轻量模式处理）"}
          </p>
          <div className="close-choices">
            {CLOSE_OPTIONS.map((opt) => (
              <label
                key={opt.value}
                className={`close-choice ${config.closeAction === opt.value ? "active" : ""}`}
              >
                <input
                  type="radio"
                  name="close-action"
                  value={opt.value}
                  checked={config.closeAction === opt.value}
                  onChange={() => onCloseAction(opt.value)}
                />
                <span className="close-choice-text">
                  <span className="close-choice-label">{opt.label}</span>
                  <span className="close-choice-desc">{opt.desc}</span>
                </span>
              </label>
            ))}
          </div>
        </SetBlock>

        {/* ---------- 轻量模式 ---------- */}
        <SetBlock
          title="轻量模式"
          meta={
            config.lightweightEnabled
              ? (config.lightweightStyle ?? "mini") === "silent"
                ? "已开启 · 完全静默"
                : "已开启 · 迷你状态窗"
              : "未开启"
          }
          open={openBlocks.has("lightweight")}
          onToggle={() => toggleBlock("lightweight")}
          action={
            <label className="switch">
              <input
                type="checkbox"
                checked={config.lightweightEnabled === true}
                onChange={(e) =>
                  onLightweightModeChange(
                    e.target.checked,
                    config.lightweightStyle ?? "mini"
                  )
                }
              />
              <span>{config.lightweightEnabled ? "已开启" : "已关闭"}</span>
            </label>
          }
        >
          <p className="set-hint">
            开启后，关闭主窗口会销毁界面释放 WebView 内存，自动签到和后台同步继续运行；
            可从托盘菜单或再次打开程序切回完整界面。若开启了「自动切号（倒计时模式）」，触发时会自动发桌面提醒、拉起主窗口并补足唤醒倒计时（至少 30 秒），在加载页即可直接取消。
          </p>
          <div className="close-choices">
            {LIGHTWEIGHT_STYLE_OPTIONS.map((opt) => {
              const enabled = config.lightweightEnabled === true;
              const active = enabled && (config.lightweightStyle ?? "mini") === opt.value;
              return (
                <label
                  key={opt.value}
                  className={`close-choice ${active ? "active" : ""} ${enabled ? "" : "disabled"}`}
                >
                  <input
                    type="radio"
                    name="lightweight-style"
                    value={opt.value}
                    checked={active}
                    disabled={!enabled}
                    onChange={() => onLightweightModeChange(true, opt.value)}
                  />
                  <span className="close-choice-text">
                    <span className="close-choice-label">{opt.label}</span>
                    <span className="close-choice-desc">{opt.desc}</span>
                  </span>
                </label>
              );
            })}
          </div>
        </SetBlock>

        {/* ---------- 开机启动 ---------- */}
        <SetBlock
          title="开机启动"
          meta={autostartEnabled === null ? "读取中" : "静默驻留托盘，不弹窗不抢焦点"}
          open={openBlocks.has("autostart")}
          onToggle={() => toggleBlock("autostart")}
          action={
            <label className="switch">
              <input
                type="checkbox"
                checked={autostartEnabled === true}
                disabled={autostartEnabled === null}
                onChange={(e) => onAutostartChange(e.target.checked)}
              />
              <span>
                {autostartEnabled === null
                  ? "读取中"
                  : autostartEnabled
                    ? "已开启"
                    : "已关闭"}
              </span>
            </label>
          }
        >
          <p className="set-hint">
            开机后静默启动到系统托盘，自动签到不用等你手动打开；
            启动时不弹窗、不抢焦点。要彻底结束程序，用托盘右键「退出」。
          </p>
        </SetBlock>

        {/* ---------- 应用内提醒 ---------- */}
        <SetBlock
          id="set-block-notify"
          title="应用内提醒"
          meta="签到失败 · 低额度 · 即将到期"
          open={openBlocks.has("notify")}
          onToggle={() => toggleBlock("notify")}
          action={
            <label className="switch">
              <input
                type="checkbox"
                checked={config.notificationsEnabled}
                onChange={(e) => onNotificationsEnabled(e.target.checked)}
              />
              <span>{config.notificationsEnabled ? "已开启" : "已关闭"}</span>
            </label>
          }
        >
          <p className="set-hint">
            自动签到失败、额度低于预警线、即将到期或可领取时会生成提醒。
            窗口隐藏时也会保存，可通过窗口顶部或托盘右键的「应用内提醒」查看。
          </p>
          <div className="set-alert-list">
            {providers.map((provider) => {
              const enabled = config.alertEnabled?.[provider.id] ?? true;
              const threshold = config.alertThresholds?.[provider.id] ?? 200;
              return (
                <div className="set-row" key={provider.id}>
                  <div className="set-row-label">
                    <span className="set-row-title">{provider.name}</span>
                    <span className="set-row-desc">
                      {enabled
                        ? `剩余低于 ${threshold} 时标红并提醒`
                        : "额度提醒已关闭：不标红，也不发送低额度 / 到期提醒"}
                    </span>
                  </div>
                  <div className="set-row-control">
                    <label className="set-inline-input">
                      <span className="set-row-desc">预警线</span>
                      <input
                        type="number"
                        min={0}
                        disabled={!enabled}
                        aria-label={`${provider.name} 预警阈值`}
                        value={threshold}
                        onChange={(e) => {
                          const v = Number(e.target.value);
                          if (Number.isFinite(v) && v >= 0) {
                            onAlertChange(provider.id, Math.round(v));
                          }
                        }}
                      />
                    </label>
                    <label className="switch">
                      <input
                        type="checkbox"
                        checked={enabled}
                        aria-label={`${provider.name} 额度提醒`}
                        onChange={(e) => onAlertEnabledChange(provider.id, e.target.checked)}
                      />
                      <span>{enabled ? "启用" : "关闭"}</span>
                    </label>
                  </div>
                </div>
              );
            })}
          </div>
          {import.meta.env.DEV && (
            <button
              className="btn small"
              style={{ alignSelf: "flex-start" }}
              onClick={onTestNotification}
              title="仅开发模式显示，正式发版自动隐藏"
            >
              发送测试提醒（仅开发模式）
            </button>
          )}
        </SetBlock>

        <div className="set-group-label">同步与自动签到调度</div>

        {/* ---------- 自动同步 ---------- */}
        <SetBlock
          title="自动同步"
          pill={uiRefreshBadge}
          meta={`${providers.length} 个平台后台间隔`}
          open={openBlocks.has("sync")}
          onToggle={() => toggleBlock("sync")}
          action={
            <label className="switch">
              <input
                type="checkbox"
                checked={config.scheduler.syncEnabled}
                onChange={(e) => onSyncEnabled(e.target.checked)}
              />
              <span>{config.scheduler.syncEnabled ? "已开启" : "已关闭"}</span>
            </label>
          }
        >
          <div className="set-row">
            <div className="set-row-label">
              <span className="set-row-title">界面自动刷新</span>
              <span className="set-row-desc">
                窗口打开时按此间隔拉取最新积分与签到状态；关闭后只在手动刷新或后台同步完成时更新
              </span>
            </div>
            <div className="set-row-control">
              {uiCustomMode ? (
                <span className="set-inline-input">
                  <input
                    type="number"
                    min={10}
                    max={3600}
                    value={uiCustomDraft}
                    aria-label="自定义界面刷新秒数"
                    onChange={(e) =>
                      setUiCustomDraft(e.target.value.replace(/[^\d]/g, ""))
                    }
                    onBlur={commitUiCustom}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        commitUiCustom();
                      } else if (e.key === "Escape") {
                        setUiCustomMode(false);
                      }
                    }}
                  />
                  <span className="set-input-unit">秒</span>
                </span>
              ) : (
                <select
                  className="set-select"
                  aria-label="界面自动刷新间隔"
                  value={String(uiSeconds)}
                  onChange={(e) => {
                    const val = e.target.value;
                    if (val === "custom") {
                      setUiCustomDraft(String(uiSeconds > 0 ? uiSeconds : 45));
                      setUiCustomMode(true);
                      return;
                    }
                    setUiCustomMode(false);
                    onUiRefreshInterval(Number(val));
                  }}
                >
                  {!uiIsPreset && (
                    <option value={String(uiSeconds)}>{uiSeconds} 秒</option>
                  )}
                  {UI_REFRESH_PRESETS.map((p) => (
                    <option key={p.value} value={String(p.value)}>
                      {p.label}
                    </option>
                  ))}
                  <option value="custom">自定义…</option>
                </select>
              )}
            </div>
          </div>
          <p className="set-hint">
            后台按下面的间隔刷新每个平台的积分、签到状态和账号资料（与上面的界面刷新相互独立）。
            跨天时会无视间隔强制同步一次，保证「今日已签 / 今日可签」是新的一天的状态。
          </p>

          <table className="set-table">
            <thead>
              <tr>
                <th>平台</th>
                <th className="r">间隔（分钟）</th>
                <th className="r">账号</th>
              </tr>
            </thead>
            <tbody>
              {providers.map((p) => {
                const view = agents[p.id];
                return (
                  <tr key={p.id}>
                    <td>
                      <span
                        className="set-dot"
                        style={{ background: p.accent }}
                      />
                      {p.name}
                    </td>
                    <td className="r">
                      <input
                        type="number"
                        min={1}
                        max={1440}
                        value={view?.refreshIntervalMinutes ?? 10}
                        onChange={(e) => {
                          const v = Number(e.target.value);
                          if (Number.isFinite(v) && v >= 1 && v <= 1440) {
                            onRefreshInterval(p.id, Math.round(v));
                          }
                        }}
                      />
                    </td>
                    <td className="r num">{view?.accountCount ?? 0}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </SetBlock>

        {/* ---------- 自动签到调度 ---------- */}
        <SetBlock
          title="自动签到调度"
          pill="错峰执行"
          meta={
            schedProviders.length > 0
              ? `${schedEnabledCount} / ${schedProviders.length} 平台启用`
              : "按平台时间窗运行"
          }
          open={openBlocks.has("schedule")}
          onToggle={() => toggleBlock("schedule")}
          action={
            <label className="switch">
              <input
                type="checkbox"
                checked={config.scheduler.enabled}
                onChange={(e) => onSchedulerEnabled(e.target.checked)}
              />
              <span>{config.scheduler.enabled ? "已开启" : "已关闭"}</span>
            </label>
          }
        >
          <p className="set-hint">
            总闸关掉后所有平台都不再自动签到。每个平台有自己独立的时间窗，
            窗内给每个账号随机分配一个错峰分钟。错过时间窗后自动补签每天
            每账号最多尝试一次。
          </p>

          <div className="set-row">
            <div className="set-row-label">
              <span className="set-row-title">错过时间窗自动补签</span>
              <span className="set-row-desc">
                软件没在时间窗内运行，之后打开时仍补跑一次；窗口还没开始的平台不会被提前签。
              </span>
            </div>
            <div className="set-row-control">
              <label className="switch">
                <input
                  type="checkbox"
                  checked={config.scheduler.catchUpMissedWindow !== false}
                  onChange={(e) => onCatchUpMissedWindow?.(e.target.checked)}
                  aria-label="错过时间窗自动补签"
                />
                <span>
                  {config.scheduler.catchUpMissedWindow !== false
                    ? "已开启"
                    : "已关闭"}
                </span>
              </label>
            </div>
          </div>

          <table className="set-table">
            <thead>
              <tr>
                <th>平台</th>
                <th className="c">启用</th>
                <th className="c">时间窗</th>
              </tr>
            </thead>
            <tbody>
              {providers.map((p) => {
                const view = agents[p.id];
                if (!view) return null;
                return (
                  <tr key={p.id} className={view.enabled ? undefined : "is-disabled"}>
                    <td>
                      <span className="set-dot" style={{ background: p.accent }} />
                      {p.name}
                    </td>
                    <td className="c">
                      <input
                        type="checkbox"
                        checked={view.enabled}
                        onChange={(e) =>
                          onScheduleChange(p.id, { enabled: e.target.checked })
                        }
                      />
                    </td>
                    <td className="c">
                      <span className="set-win">
                        <TimeInput
                          value={view.startMinute}
                          onCommit={(m) => onScheduleChange(p.id, { startMinute: m })}
                          ariaLabel={`${p.name} 时间窗起`}
                        />
                        <span className="sched-dash">→</span>
                        <TimeInput
                          value={view.endMinute}
                          onCommit={(m) => onScheduleChange(p.id, { endMinute: m })}
                          ariaLabel={`${p.name} 时间窗止`}
                        />
                      </span>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </SetBlock>

        <div className="set-group-label">更新、数据与换机迁移</div>

        {/* ---------- 软件更新 ---------- */}
        <SetBlock
          title="软件更新"
          pill={currentVersion ? `v${currentVersion}` : undefined}
          meta={`${updateSourceLabel}${lastCheckLabel ? ` · 上次检查 ${lastCheckLabel}` : ""}`}
          open={openBlocks.has("update")}
          onToggle={() => toggleBlock("update")}
        >
          <p className="set-hint">
            {installKind === "macos"
              ? "macOS 版通过 dmg 分发：可以检查有没有新版本，但不会自动安装；查到新版会给你 Releases 链接，下载后覆盖安装即可，账号和配置不会丢。"
              : "安装版支持自动更新；便携版和 MSI 版会提示下载新版。"}
            {installKind && installKind !== "nsis"
              ? ` 当前是${updateInstallKindLabel(installKind)}。`
              : ""}
          </p>
          <div className="set-row">
            <div className="set-row-label">
              <span className="set-row-title">自动检查更新</span>
              <span className="set-row-desc">
                启动 1 分钟后自动检查一次，之后按间隔（默认 6 小时）检查；默认开启。
              </span>
            </div>
            <div className="set-row-control">
              <label className="switch">
                <input
                  type="checkbox"
                  checked={autoCheck}
                  onChange={(e) => onUpdateAutoCheck?.(e.target.checked)}
                  aria-label="自动检查更新"
                />
                <span>{autoCheck ? "已开启" : "已关闭"}</span>
              </label>
            </div>
          </div>
          <div className="set-row">
            <div className="set-row-label">
              <span className="set-row-title">更新源</span>
              <span className="set-row-desc">
                自动：国内镜像（Gitee）优先，失败回退 GitHub；强制档位失败后不再回退，便于排查。
              </span>
            </div>
            <div className="set-row-control">
              <select
                className="set-select"
                aria-label="更新源"
                value={updateSource ?? "auto"}
                onChange={(e) =>
                  onUpdateSourceChange?.(e.target.value as UpdateSource)
                }
              >
                <option value="auto">自动（推荐）</option>
                <option value="gitee">国内镜像（Gitee）</option>
                <option value="github">GitHub</option>
              </select>
            </div>
          </div>
          <div className="set-row">
            <div className="set-row-label">
              <span className="set-row-title">当前版本</span>
              <span className="set-row-desc">
                {currentVersion ? `v${currentVersion}` : "版本未知"}
                {lastCheckLabel
                  ? ` · 上次检查 ${lastCheckLabel}`
                  : " · 还没有检查过更新"}
              </span>
            </div>
            <div className="set-row-control">
              <button
                className="btn small"
                onClick={onCheckUpdate}
                disabled={updateChecking}
              >
                {updateChecking ? "检查中…" : "检查更新"}
              </button>
            </div>
          </div>
          {updateSkippedVersion && (
            <div className="set-row">
              <div className="set-row-label">
                <span className="set-row-title">
                  已跳过 v{updateSkippedVersion}
                </span>
                <span className="set-row-desc">
                  该版本不会再自动弹窗；新版本仍会提示。
                </span>
              </div>
              <div className="set-row-control">
                <button className="btn small" onClick={onClearSkippedVersion}>
                  取消跳过
                </button>
              </div>
            </div>
          )}
          <div className="set-row">
            <div className="set-row-label">
              <span className="set-row-title">更新日志</span>
              <span className="set-row-desc">
                查看每个版本的更新内容、修复和贡献者链接。
              </span>
            </div>
            <div className="set-row-control">
              <button className="btn small" onClick={() => onOpenChangelog?.()}>
                查看更新日志
              </button>
            </div>
          </div>
        </SetBlock>

        {/* ---------- 数据 ---------- */}
        <SetBlock
          title="数据与加密存储"
          meta="本机钥匙串 / DPAPI 加密落盘"
          open={openBlocks.has("data")}
          onToggle={() => toggleBlock("data")}
        >
          <p className="set-hint">
            账号池、配置、调度计划和签到流水都存在这里。凭据经系统加密（Windows DPAPI / macOS 钥匙串）后落盘，
            明文只存在于内存，不会写进日志。
          </p>
          <div className="set-path-box">
            <p className="set-path">{overview.dataDir}</p>
            <button className="btn small" onClick={onOpenDataDir} disabled={busy}>
              打开目录
            </button>
          </div>
        </SetBlock>

        {/* ---------- 账号迁移 ---------- */}
        <SetBlock
          title="账号迁移"
          meta="换电脑导入 / 导出"
          open={openBlocks.has("transfer")}
          onToggle={() => toggleBlock("transfer")}
        >
          <p className="set-hint">
            导出的文件可以拿到另一台电脑导入。默认用口令加密，导入时输入同一口令即可；
            导入前会自动给账号池留一份快照，可随时还原。
          </p>
          <p className="set-hint">
            只有 WorkBuddy / MiniMax Code / Qoder / CodeArts / ZCode / 豆包 / 妙手 的凭据能直接换机使用；
            <b>Trae CN 的令牌按设备绑定</b>，只导出账号身份，导入后需要重新授权一次。
          </p>
          <div className="set-row">
            <div className="set-row-control">
              <button className="btn small" onClick={() => setTransferMode("export")}>
                导出账号…
              </button>
              <button className="btn small" onClick={() => setTransferMode("import")}>
                导入账号…
              </button>
            </div>
          </div>
        </SetBlock>

        <div className="set-group-label">关于</div>

        {/* ---------- 说明（永远通栏置底：使用边界 / 风险 / 分区口径） ---------- */}
        <SetBlock
          title="说明"
          meta="使用边界 · 风险 · 分区口径"
          wide
          open={openBlocks.has("about")}
          onToggle={() => toggleBlock("about")}
        >
          <div className="about-cols">
            <div className="about-col">
              <h4 className="about-title">这是什么</h4>
              <ul className="set-list">
                <li>一个<b>本地</b>桌面工具：账号、凭据、聊天归档都只存在你自己的电脑上。</li>
                <li>只操作<b>你自己已登录</b>的账号，把每日领取、额度查询、多账号切换收进一个窗口。</li>
                <li>相当于替你在各平台的官方客户端上点「领取」，帮你把多个账号的进度对齐。</li>
                <li>调用的是各客户端的内部接口（非公开 OpenAPI），因此接口变更后功能可能失效。</li>
              </ul>
            </div>
            <div className="about-col">
              <h4 className="about-title">这不是什么</h4>
              <ul className="set-list">
                <li>
                  <b>不是反向代理</b>：不监听任何端口，不对外提供 API，不转发模型请求。
                </li>
                <li><b>不共享、不代领、不转售</b> 账号或积分；账号只属于你自己。</li>
                <li>不修改客户端程序本体（只写登录态、清理多余设备键，且写入前一律备份）。</li>
                <li>不是官方产品，与各平台没有合作关系。</li>
              </ul>
            </div>
          </div>

          <p className="about-warn">
            风险提示：本工具使用非公开内部接口，<b>可能违反各平台服务条款</b>；多账号签到（含为每个
            Trae 账号分配独立签到设备号）属于规避单设备限制的行为，存在被限制或封号的风险。
            请只添加你自己真实持有的账号，并自行承担使用后果。导出的迁移文件里是可直接登录的凭据
            （加密包需口令，兼容格式为明文），不要发给他人、用完及时删除。
          </p>

          <p className="set-hint">
            平台按「每天能不能自动领」分三区，可在侧栏拖到别的区，或在平台「设置 → 自动化」里改：
          </p>
          <ul className="set-list">
            <li>
              <b>自动签到</b>：WorkBuddy、MiniMax Code、Trae、豆包的免费用户每天都有积分可领；
              豆包自动签到目前为实验功能，需本机安装 Edge 或 Chrome，且账号被官方投放每日签到活动。
              工具通过本机 Edge / Chrome 打开官方活动页完成签到；若遇平台风控、灰度或非领取时段，可能返回
              <code>710010702</code> 导致当天签到失败，少数情况下当天资格会暂不可领取（次日重置）；工具每账号每天只自动点击一次。
              Qoder CN 只有新注册用户限时领取或付费用户每日领取。
            </li>
            <li>
              <b>需手动领取</b>：ZCode 的「午夜爽瞪 Tokens」活动暂时下线，当前没有每日可领。
            </li>
            <li>
              <b>仅查看额度</b>：妙手是注册一次性 1,000 积分 + 每月自动发 200 额度，不需要每天签到。
            </li>
          </ul>
        </SetBlock>
        </div>
      )}
      </div>
      {transferMode && (
        <TransferDialog
          mode={transferMode}
          onClose={() => setTransferMode(null)}
        />
      )}
    </section>
  );
}
