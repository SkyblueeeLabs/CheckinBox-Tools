import { useCallback, useEffect, useRef, useState } from "react";
import {
  api,
  onAccountsChanged,
  onAutoSwitchCountdown,
  onNoticesChanged,
  onSwitchProgress,
  onWindowRequested,
} from "./lib/api";
import { buildGroups, checkinProgress } from "./lib/groups";
import { supportsLiveModels } from "./lib/models";
import { webClaimUrlOf } from "./lib/webClaim";
import type {
  AgentVisibility,
  AppConfig,
  AutoSwitchConfig,
  AutoSwitchCountdownEvent,
  ClaimMode,
  CloseAction,
  LightweightStyle,
  LiveFreeModels,
  LivePlatformModels,
  LogEntry,
  Notice,
  NoticeKind,
  Overview,
  RemarkPrimary,
  SwitchProgressStage,
} from "./lib/types";
import Sidebar, { SETTINGS_ID, WEB_PERKS_ID } from "./components/Sidebar";
import WebPerksPanel from "./components/WebPerks";
import AgentGroupPanel from "./components/AgentGroupPanel";
import AutoSwitchCountdown from "./components/AutoSwitchCountdown";
import DashboardPanel from "./components/DashboardPanel";
import FeatureTour, { TOUR_SEEN_KEY, type TourRoute } from "./components/FeatureTour";
import HomeAnnouncement from "./components/HomeAnnouncement";
import LaunchScreen from "./components/LaunchScreen";
import SettingsPanel from "./components/SettingsPanel";
import LogPanel from "./components/LogPanel";
import CloseConfirmDialog from "./components/CloseConfirmDialog";
import ChangelogDialog from "./components/ChangelogDialog";
import NotificationsDialog from "./components/NotificationsDialog";
import SwitchProgressDialog from "./components/SwitchProgressDialog";
import UpdateDialog from "./components/UpdateDialog";
import UpdateMigrationNotice from "./components/UpdateMigrationNotice";
import VersionJumpNotice from "./components/VersionJumpNotice";
import { useUpdater } from "./hooks/useUpdater";
import { prefersReducedMotionNow, useTheme } from "./lib/theme";
import { useCountUp } from "./lib/useCountUp";
import { accountDisplayName, agentVisibilityOf, HOME_ID } from "./lib/types";

interface Toast {
  id: number;
  kind: NoticeKind;
  text: string;
}

interface SwitchProgressState {
  providerId: string;
  providerName: string;
  accountId: string;
  accountLabel: string;
  chatSyncEnabled: boolean;
  stage: SwitchProgressStage | "preparing" | "completed" | "failed" | "launchFailed";
  detail?: string;
  error?: string;
  clientExe?: string;
}

type AgentSettingsResume =
  | { kind: "open" }
  | { kind: "switch"; accountId: string }
  | { kind: "restart"; progress: SwitchProgressState };

interface AgentSettingsRequest {
  providerId: string;
  resume?: AgentSettingsResume;
  prompt?: string;
}

function clientActionMessage(error: unknown): string {
  if (error && typeof error === "object" && "message" in error && typeof error.message === "string") {
    return error.message;
  }
  return String(error);
}

function needsClientPath(error: unknown): boolean {
  return !!error && typeof error === "object" && "needsPath" in error && error.needsPath === true;
}

export default function App() {
  const { resolved: theme, setPref: setThemePref } = useTheme();
  const [overview, setOverview] = useState<Overview | null>(null);
  const [logs, setLogs] = useState<LogEntry[]>([]);
  const [config, setConfig] = useState<AppConfig | null>(null);
  const [autostart, setAutostart] = useState<boolean | null>(null);
  const [selected, setSelected] = useState<string>(HOME_ID);
  const [busy, setBusy] = useState(false);
  const [switchProgress, setSwitchProgress] = useState<SwitchProgressState | null>(null);
  const [agentSettings, setAgentSettings] = useState<AgentSettingsRequest | null>(null);
  const [syncing, setSyncing] = useState(false);
  const [travelBusy, setTravelBusy] = useState(false);
  const [autoSwitchCountdown, setAutoSwitchCountdown] =
    useState<AutoSwitchCountdownEvent | null>(null);
  const [quotaLoadingId, setQuotaLoadingId] = useState<string | null>(null);
  const [toasts, setToasts] = useState<Toast[]>([]);
  const [authSession, setAuthSession] = useState<string | null>(null);
  const [authUrl, setAuthUrl] = useState<string | null>(null);
  const [authProvider, setAuthProvider] = useState<string | null>(null);
  const [authDeadline, setAuthDeadline] = useState<number | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const [logsOpen, setLogsOpen] = useState(false);
  const [logsRequested, setLogsRequested] = useState(false);
  const [schedOpen, setSchedOpen] = useState(false);
  const [closePrompt, setClosePrompt] = useState(false);
  /** 启动页（赛博鸡蛋孵化舱）：每次进程启动展示一次，进入主界面后不再出现 */
  const [launchDone, setLaunchDone] = useState(false);
  /** 功能引导：首次进入主界面自动展示，设置里可重新查看 */
  const [tourOpen, setTourOpen] = useState(false);
  const [tourRequested, setTourRequested] = useState(false);
  /** 更新日志弹窗 */
  const [changelogOpen, setChangelogOpen] = useState(false);
  /** 「随时看一眼」封面浮层：顶栏蛋图标打开，Esc/返回 关闭，不丢导航状态 */
  const [coverOpen, setCoverOpen] = useState(false);
  /** 实时免费模型核对结果（按平台分开缓存；福利提示条用） */
  const [liveFreeByProvider, setLiveFreeByProvider] = useState<Record<string, LiveFreeModels>>({});
  const [liveModelsByProvider, setLiveModelsByProvider] = useState<Record<string, LivePlatformModels>>({});
  const [loadError, setLoadError] = useState<string | null>(null);
  const [notices, setNotices] = useState<Notice[] | null>(null);
  const [noticeError, setNoticeError] = useState<string | null>(null);
  const [noticesOpen, setNoticesOpen] = useState(false);
  /** 从通知等入口跳转设置页时，要求展开并定位到指定设置块 */
  const [settingsFocus, setSettingsFocus] = useState<{ block: string; nonce: number } | null>(null);
  const [markingNotices, setMarkingNotices] = useState(false);
  const toastSeq = useRef(0);
  const refreshSeq = useRef(0);
  const noticesSeq = useRef(0);
  const loaded = useRef(false);
  const storeWarningShown = useRef<string | null>(null);
  const logsSection = useRef<HTMLElement>(null);
  const schedWrapRef = useRef<HTMLDivElement>(null);
  const noticeWrapRef = useRef<HTMLDivElement>(null);
  /** 正在请求中的 CLI 同步开关（防止用户连续点击并发触发多次 CLI 登录） */
  const cliSyncPendingRef = useRef(new Set<string>());
  /** 已自动跳转过对应平台页面的倒计时 id（同一次倒计时只跳一次，不跟用户抢焦点） */
  const autoSwitchNavigatedIdRef = useRef<string | null>(null);

  const schedTargetLabel = !config
    ? "SCHED · AUTO"
    : config.scheduler.enabled && config.scheduler.syncEnabled
      ? "SCHED · AUTO"
      : config.scheduler.enabled
        ? "SCHED · SIGN"
        : config.scheduler.syncEnabled
          ? "SCHED · SYNC"
          : "SCHED · OFF";
  const [schedDisplayLabel, setSchedDisplayLabel] = useState(schedTargetLabel);
  const prevSchedLabelRef = useRef(schedTargetLabel);

  useEffect(() => {
    const prev = prevSchedLabelRef.current;
    prevSchedLabelRef.current = schedTargetLabel;
    if (prev === schedTargetLabel || prefersReducedMotionNow()) {
      setSchedDisplayLabel(schedTargetLabel);
      return;
    }
    const chars = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789·";
    const totalFrames = 6;
    let frame = 0;
    const id = window.setInterval(() => {
      frame += 1;
      if (frame >= totalFrames) {
        window.clearInterval(id);
        setSchedDisplayLabel(schedTargetLabel);
        return;
      }
      const reveal = Math.floor((frame / totalFrames) * schedTargetLabel.length);
      let out = "";
      for (let i = 0; i < schedTargetLabel.length; i++) {
        const ch = schedTargetLabel[i];
        if (i < reveal || ch === " " || ch === "·") out += ch;
        else out += chars[(i * 7 + frame * 11) % chars.length];
      }
      setSchedDisplayLabel(out);
    }, 30);
    return () => window.clearInterval(id);
  }, [schedTargetLabel]);

  const { display: animatedTopPoints, charging: topPointsCharging } = useCountUp(
    overview?.todayPoints ?? 0
  );

  const pushToast = useCallback((kind: Toast["kind"], text: string) => {
    const id = ++toastSeq.current;
    setToasts((prev) => [...prev.slice(-3), { id, kind, text }]);
    setTimeout(() => setToasts((prev) => prev.filter((t) => t.id !== id)), 5200);
  }, []);

  const openWebsite = (url: string) => {
    void api.openExternal(url).catch((e) => pushToast("err", `打开网站失败：${e}`));
  };

  const updater = useUpdater(
    config,
    (next) => setConfig(next),
    pushToast
  );

  const refresh = useCallback(async () => {
    const request = ++refreshSeq.current;
    setLoadError(null);
    // 日志与系统自启状态独立加载，避免它们拖住账号页。
    void api.getLogs(7).then((entries) => {
      if (request === refreshSeq.current) setLogs(entries);
    }).catch((e) => {
      if (request === refreshSeq.current) pushToast("err", `读取签到记录失败：${e}`);
    });
    void api.autostartEnabled().then((enabled) => {
      if (request === refreshSeq.current) setAutostart(enabled);
    }).catch(() => {
      if (request === refreshSeq.current) setAutostart(null);
    });
    try {
      const ov = await api.overview();
      const cfg = await api.getConfig();
      if (request !== refreshSeq.current) return;
      setOverview(ov);
      setConfig(cfg);
      loaded.current = true;
      if (ov.storeWarning && ov.storeWarning !== storeWarningShown.current) {
        storeWarningShown.current = ov.storeWarning;
        pushToast("warn", ov.storeWarning);
      }
      setSelected((prev) =>
        prev === SETTINGS_ID || prev === HOME_ID || prev === WEB_PERKS_ID || ov.providers.some((p) => p.id === prev)
          ? prev
          : HOME_ID
      );
    } catch (e) {
      if (request !== refreshSeq.current) return;
      if (loaded.current) pushToast("err", `刷新账号失败：${e}`);
      else setLoadError(String(e));
    }
  }, [pushToast]);

  const refreshNotices = useCallback(async () => {
    const request = ++noticesSeq.current;
    try {
      const items = await api.listNotices();
      if (request !== noticesSeq.current) return;
      setNotices(items);
      setNoticeError(null);
    } catch (e) {
      if (request === noticesSeq.current) setNoticeError(`读取提醒失败：${e}`);
    }
  }, []);

  const openNotices = useCallback(() => {
    setClosePrompt(false);
    setNoticesOpen(true);
    void refreshNotices();
  }, [refreshNotices]);

  useEffect(() => {
    let active = true;
    const handleRequest = async () => {
      if (!active) return;
      const request = await api.takeWindowRequest();
      if (!active) return;
      // 托盘 / 单实例唤起时直接进主界面，不让启动页挡路；无请求时保持启动页
      if (typeof request === "string") {
        setLaunchDone(true);
        setCoverOpen(false);
      }
      if (request === "settings" || request === "logs") {
        setClosePrompt(false);
        setNoticesOpen(false);
      }
      switch (request) {
        case "close":
          setNoticesOpen(false);
          setClosePrompt(true);
          break;
        case "notices": openNotices(); break;
        case "settings": setSelected(SETTINGS_ID); break;
        case "logs":
          setSelected(HOME_ID);
          setLogsOpen(true);
          setLogsRequested(true);
          break;
      }
    };
    const accounts = onAccountsChanged(() => { if (active) void refresh(); });
    const reminders = onNoticesChanged((notice) => {
      if (!active) return;
      void refreshNotices();
      if (notice && document.visibilityState === "visible" && document.hasFocus()) {
        pushToast(notice.kind, notice.title);
      }
    });
    const windows = onWindowRequested(() => {
      void handleRequest().catch((e) => {
        if (active) pushToast("err", `读取窗口操作失败：${e}`);
      });
    });
    const countdowns = onAutoSwitchCountdown((event) => {
      if (!active) return;
      if (event.phase === "done" || event.secondsLeft <= 0) {
        if (autoSwitchNavigatedIdRef.current === event.countdownId) {
          autoSwitchNavigatedIdRef.current = null;
        }
        setAutoSwitchCountdown((prev) =>
          prev && prev.countdownId === event.countdownId ? null : prev
        );
      } else {
        setAutoSwitchCountdown(event);
        // 同一轮倒计时首次到达时，自动跳过启动页并直接切到触发切号的对应平台面板
        if (autoSwitchNavigatedIdRef.current !== event.countdownId) {
          autoSwitchNavigatedIdRef.current = event.countdownId;
          setLaunchDone(true);
          setCoverOpen(false);
          setSelected(event.providerId);
        }
      }
    });
    // 先建立订阅，再读取状态，覆盖窗口尚未加载时产生的提醒与托盘操作。
    void reminders.then(() => { if (active) void refreshNotices(); })
      .catch((e) => { if (active) setNoticeError(String(e)); });
    void windows.then(handleRequest)
      .catch((e) => { if (active) pushToast("err", `读取窗口操作失败：${e}`); });
    void accounts.catch((e) => {
      if (active) pushToast("err", `订阅账号更新失败：${e}`);
    }).then(() => { if (active) void refresh(); });
    return () => {
      active = false;
      ++refreshSeq.current;
      ++noticesSeq.current;
      for (const subscription of [accounts, reminders, windows, countdowns]) {
        void subscription.then((unlisten) => unlisten()).catch(() => {});
      }
    };
  }, [openNotices, refresh, refreshNotices, pushToast]);

  useEffect(() => {
    if (!logsRequested) return;
    setLogsOpen(true);
    setLogsRequested(false);
  }, [logsRequested, overview, config]);

  useEffect(() => {
    if (!schedOpen && !logsOpen && !noticesOpen) return;
    const onPointerDown = (e: MouseEvent) => {
      if (schedOpen && schedWrapRef.current && !schedWrapRef.current.contains(e.target as Node)) {
        setSchedOpen(false);
      }
      if (noticesOpen && noticeWrapRef.current && !noticeWrapRef.current.contains(e.target as Node)) {
        setNoticesOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      if (schedOpen) {
        setSchedOpen(false);
      } else if (logsOpen && !coverOpen && !noticesOpen) {
        setLogsOpen(false);
      }
    };
    window.addEventListener("mousedown", onPointerDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("mousedown", onPointerDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [schedOpen, logsOpen, coverOpen, noticesOpen]);

  // 前台轮询（积分和签到状态都会变）；间隔在设置里可调，0 = 关闭。
  // config.json 可手改，非零值钳制到 10–3600 秒，避免 1 秒级轮询打爆上游接口。
  const rawUiRefresh = config?.uiRefreshSeconds ?? 45;
  const uiRefreshSeconds =
    rawUiRefresh <= 0 ? 0 : Math.min(3600, Math.max(10, rawUiRefresh));
  useEffect(() => {
    if (uiRefreshSeconds <= 0) return;
    const timer = setInterval(() => void refresh(), uiRefreshSeconds * 1000);
    return () => clearInterval(timer);
  }, [refresh, uiRefreshSeconds]);

  // 首次进入主界面（首页）时自动展示功能引导；只弹一次
  const mainReady = launchDone && !!overview && !!config;
  useEffect(() => {
    if (!mainReady || selected !== HOME_ID) return;
    let seen = false;
    try {
      seen = localStorage.getItem(TOUR_SEEN_KEY) === "1";
    } catch {
      seen = true;
    }
    if (seen) return;
    const timer = window.setTimeout(() => setTourOpen(true), 350);
    return () => window.clearTimeout(timer);
  }, [mainReady, selected]);

  // 设置里点「重新查看引导」：先切回首页，等首页渲染完再打开
  useEffect(() => {
    if (!tourRequested || selected !== HOME_ID) return;
    setTourRequested(false);
    setTourOpen(true);
  }, [tourRequested, selected]);

  const finishTour = useCallback(() => {
    try {
      localStorage.setItem(TOUR_SEEN_KEY, "1");
    } catch {
      // 本地存储不可用时忽略，仅关闭本次引导
    }
    setTourOpen(false);
    setSelected(HOME_ID);
  }, []);

  const startTour = useCallback(() => {
    setSelected(HOME_ID);
    setTourRequested(true);
  }, []);

  const runAll = async () => {
    setBusy(true);
    try {
      const summary = await api.checkinAll();
      pushToast(summary.kind, summary.message);
    } catch (e) {
      pushToast("err", `签到失败：${e}`);
    } finally {
      setBusy(false);
    }
  };

  const runOne = async (providerId: string, accountId: string, label: string) => {
    setBusy(true);
    try {
      const result = await api.checkinAccount(providerId, accountId);
      if (result.status === "success") pushToast("ok", `${label} +${result.points}`);
      else if (result.status === "already") pushToast("warn", `${label} 今日已签`);
      else pushToast(result.status === "failed" ? "err" : "warn", `${label}：${result.message}`);
    } catch (e) {
      pushToast("err", `${label}：${e}`);
    } finally {
      setBusy(false);
      await refresh();
    }
  };

  const refreshOneQuota = async (providerId: string, accountId: string) => {
    setQuotaLoadingId(`${providerId}:${accountId}`);
    try {
      await api.refreshQuota(providerId, accountId);
      await refresh();
    } catch (e) {
      pushToast("err", `积分刷新失败：${e}`);
    } finally {
      setQuotaLoadingId(null);
    }
  };

  /** 启动页按平台领蛋：把该平台所有可签账号依次签完，汇总一条提示 */
  const claimProvider = async (providerId: string) => {
    const targets = (overview?.accounts ?? []).filter(
      (a) => a.account.provider === providerId && a.status?.state === "claimable"
    );
    if (targets.length === 0) return;
    setBusy(true);
    let ok = 0;
    let points = 0;
    let failed = 0;
    try {
      for (const t of targets) {
        try {
          const r = await api.checkinAccount(providerId, t.account.id);
          if (r.status === "success") {
            ok += 1;
            points += r.points;
          } else if (r.status === "already") {
            ok += 1;
          } else {
            failed += 1;
          }
        } catch {
          failed += 1;
        }
      }
      pushToast(
        failed > 0 ? "warn" : "ok",
        failed > 0
          ? `领蛋完成：成功 ${ok} 枚，失败 ${failed} 枚`
          : `领蛋 +${points} 积分（${ok} 枚）`
      );
    } finally {
      setBusy(false);
      await refresh();
    }
  };

  const discover = async (providerId: string) => {
    setBusy(true);
    try {
      const imported = await api.importClientAccounts(providerId);
      if (imported.length === 0) {
        pushToast("warn", "没有找到本机客户端登录态");
        return;
      }
      const fresh = imported.filter((entry) => !entry.alreadyAdded);
      if (fresh.length > 0) {
        pushToast("ok", `已导入 ${fresh.length} 个账号：${fresh.map((entry) => entry.account.label).join("、")}`);
      } else {
        pushToast(
          "ok",
          `已更新账号登录态：${imported.map((entry) => entry.account.label).join("、")}`
        );
      }
    } catch (e) {
      pushToast("err", `导入失败：${e}`);
    } finally {
      setBusy(false);
      await refresh();
    }
  };

  const startDeviceAuth = async (providerId: string) => {
    try {
      const challenge = await api.beginDeviceAuth(providerId);
      setAuthSession(challenge.sessionId);
      setAuthProvider(providerId);
      setAuthUrl(challenge.authUrl);
      setAuthDeadline(
        challenge.expiresInSecs ? Date.now() + challenge.expiresInSecs * 1000 : null,
      );
      if (challenge.authUrl) {
        await api.openExternal(challenge.authUrl);
        pushToast("warn", "请在浏览器里确认授权");
      } else {
        pushToast("warn", "请在弹出的内置登录窗口中完成登录");
      }
    } catch (e) {
      pushToast("err", `发起授权失败：${e}`);
    }
  };

  // 上一次授权查询完成后再轮询，避免网络慢时重复提交同一个授权结果。
  useEffect(() => {
    if (!authSession) return;
    let polling = false;
    let cancelled = false;
    const timer = setInterval(async () => {
      if (polling) return;
      polling = true;
      try {
        const account = await api.pollDeviceAuth(authProvider ?? "qoder", authSession);
        if (account && !cancelled) {
          setAuthSession(null);
          setAuthDeadline(null);
          pushToast("ok", `已添加账号：${account.label}`);
          await refresh();
        }
      } catch (e) {
        if (cancelled) return;
        setAuthSession(null);
        setAuthDeadline(null);
        pushToast("err", `授权失败：${e}`);
      } finally {
        polling = false;
      }
    }, 2500);
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  }, [authSession, authProvider, pushToast, refresh]);

  // 轻量模式重建主窗口时跳过启动页动画
  useEffect(() => {
    let cancelled = false;
    void api
      .takeMainReopened()
      .then((reopened) => {
        if (!cancelled && reopened === true) setLaunchDone(true);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);

  // 授权倒计时：上游的 device code 只有 5 分钟左右，过期后网页会报
  // 「授权链接无效 / 缺少有效的 user_code」，横幅上把剩余时间显示出来
  useEffect(() => {
    if (!authDeadline) return;
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [authDeadline]);

  // 有待完成的授权时直接进主界面（授权横幅只在主界面里）
  useEffect(() => {
    if (authSession) setLaunchDone(true);
  }, [authSession]);

  // 应用重启后恢复未完成的授权轮询
  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        const pending = await api.pendingAuth();
        if (!cancelled && pending.length > 0) {
          setAuthSession(pending[0].sessionId);
          setAuthUrl(pending[0].authUrl);
          setAuthDeadline(
            pending[0].expiresInSecs
              ? Date.now() + pending[0].expiresInSecs * 1000
              : null,
          );
          // 待完成会话自带 provider（命令行入驻时可能直接指定）
          setAuthProvider(pending[0].provider ?? "qoder");
        }
      } catch {
        /* 忽略 */
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  const removeAccount = async (providerId: string, accountId: string, label: string) => {
    setBusy(true);
    try {
      await api.removeAccount(providerId, accountId);
      pushToast("warn", `已移除：${label}`);
      await refresh();
    } catch (e) {
      pushToast("err", `移除失败：${e}`);
    } finally {
      setBusy(false);
    }
  };

  /** 改账号备注（空串 = 清除备注）；只更新本地展示，不重新拉取积分 / 状态 */
  const setRemark = async (
    providerId: string,
    accountId: string,
    remark: string,
    primary: RemarkPrimary
  ) => {
    const trimmed = remark.trim();
    const nextPrimary: RemarkPrimary = trimmed ? primary : "label";
    try {
      await api.setAccountRemark(providerId, accountId, trimmed, nextPrimary);
      setOverview((prev) =>
        prev
          ? {
              ...prev,
              accounts: prev.accounts.map((a) =>
                a.account.provider === providerId && a.account.id === accountId
                  ? {
                      ...a,
                      remark: trimmed ? { text: trimmed, primary: nextPrimary } : null,
                    }
                  : a
              ),
            }
          : prev
      );
      pushToast("ok", trimmed ? "备注已保存" : "备注已清除");
    } catch (e) {
      pushToast("err", `保存备注失败：${e}`);
    }
  };

  const setActive = async (providerId: string, accountId: string) => {
    try {
      await api.setActiveAccount(providerId, accountId);
      pushToast("ok", "已设为当前账号");
      await refresh();
    } catch (e) {
      pushToast("err", `切换失败：${e}`);
    }
  };

  const showAgentSettings = (providerId: string, resume?: AgentSettingsResume, prompt?: string) => {
    setSelected(providerId);
    setAgentSettings({ providerId, resume, prompt });
  };

  const launch = async (providerId: string) => {
    // 没检测到桌面客户端、但该平台支持纯网页领取时，直接去官方领取页，
    // 让用户在浏览器里完成人机验证后手动签到（目前只有商汤小浣熊）。
    const webUrl = webClaimUrlOf(providerId);
    const hasClient = overview?.providers.some(
      (p) => p.id === providerId && p.hasClient
    );
    if (webUrl && !hasClient) {
      try {
        await api.openExternal(webUrl);
        pushToast("ok", "已在浏览器打开官方领取页");
      } catch (e) {
        pushToast("err", `打开网站失败：${e}`);
      }
      return;
    }
    try {
      await api.launchClient(providerId);
      pushToast("ok", `已打开客户端`);
    } catch (e) {
      if (needsClientPath(e)) {
        showAgentSettings(providerId, { kind: "open" }, clientActionMessage(e));
      } else {
        pushToast("err", clientActionMessage(e));
      }
    }
  };

  /**
   * 把客户端切换成这个账号：**关闭客户端 → 备份登录态 → 写入这个账号的凭据 →
   * 以它重启客户端**，一条龙（借鉴 Cockpit 的 launch_on_switch）。
   * 客户端在运行也没关系，后端会先自动收掉它；当前登录的账号切走前会被捕获进池。
   */
  const switchClient = async (providerId: string, accountId: string) => {
    const view = overview?.accounts.find(
      (a) => a.account.provider === providerId && a.account.id === accountId
    );
    const label = view ? accountDisplayName(view.account.label, view.remark) : accountId;
    const chatSyncEnabled = Boolean(
      overview?.agents[providerId]?.chatSyncSupported &&
      config?.scheduler.agents[providerId]?.chatSyncEnabled
    );
    const providerName = overview?.providers.find((provider) => provider.id === providerId)?.name ?? providerId;
    setBusy(true);
    setSwitchProgress({ providerId, providerName, accountId, accountLabel: label, chatSyncEnabled, stage: "preparing" });
    let unlisten = () => {};
    try {
      unlisten = await onSwitchProgress((progress) => {
        if (progress.providerId === providerId && progress.accountId === accountId) {
          setSwitchProgress((current) => current ? { ...current, stage: progress.stage } : current);
        }
      });
    } catch {
      // 即使进度事件不可用，切换命令仍继续；结果和错误仍由 invoke 返回。
    }
    try {
      const result = await api.switchClientAccount(providerId, accountId);
      const syncDetail = [result.chatSync?.detail, result.cliSync?.detail]
        .filter(Boolean)
        .join("；");
      const syncNote = syncDetail ? `；${syncDetail}` : "";
      setSwitchProgress((current) => current ? {
        ...current,
        stage: result.launchError ? "launchFailed" : "completed",
        clientExe: result.clientExe,
        detail: syncDetail || undefined,
        error: result.launchError,
      } : current);
      if (result.configError) pushToast("err", result.configError);
      if (!result.launchError) {
        pushToast("ok", `${label}：已切换客户端账号并重启${result.backup ? "（原登录态已备份）" : ""}${syncNote}`);
      }
      await refresh();
    } catch (e) {
      if (needsClientPath(e)) {
        setSwitchProgress(null);
        showAgentSettings(providerId, { kind: "switch", accountId }, clientActionMessage(e));
      } else {
        setSwitchProgress((current) => current ? { ...current, stage: "failed", error: clientActionMessage(e) } : current);
      }
    } finally {
      unlisten();
      setBusy(false);
    }
  };

  const retryClientLaunch = async (progress: SwitchProgressState) => {
    setBusy(true);
    setSwitchProgress({ ...progress, stage: "launching", error: undefined });
    try {
      await api.launchClient(progress.providerId, progress.clientExe);
      setSwitchProgress({ ...progress, stage: "completed", error: undefined });
      await refresh();
    } catch (e) {
      const message = clientActionMessage(e);
      if (needsClientPath(e)) {
        setSwitchProgress(null);
        showAgentSettings(progress.providerId, { kind: "restart", progress }, message);
      } else {
        setSwitchProgress({ ...progress, stage: "launchFailed", error: message });
      }
    } finally {
      setBusy(false);
    }
  };

  const continueAgentSettings = () => {
    if (!agentSettings?.resume) return;
    const { providerId, resume } = agentSettings;
    setAgentSettings(null);
    switch (resume.kind) {
      case "switch": void switchClient(providerId, resume.accountId); break;
      case "restart": void retryClientLaunch(resume.progress); break;
      case "open": void launch(providerId); break;
    }
  };

  /** 改某个 agent 的「同步聊天记录」开关（乐观更新 + 后端落盘，重启后保持） */
  const patchChatSync = useCallback(
    (providerId: string, enabled: boolean) => {
      setOverview((prev) => {
        if (!prev) return prev;
        const cur = prev.agents[providerId];
        if (!cur) return prev;
        return {
          ...prev,
          agents: {
            ...prev.agents,
            [providerId]: { ...cur, chatSyncEnabled: enabled },
          },
        };
      });
      void api
        .setChatSync(providerId, enabled)
        .then((cfg) => setConfig(cfg))
        .catch((e) => pushToast("err", `保存失败：${e}`));
    },
    [pushToast]
  );

  /** 改 WorkBuddy / Trae CN 的「同步对应 CLI 登录态」开关（后端校验通过后再更新 UI） */
  const patchCliSync = useCallback(
    (providerId: string, enabled: boolean) => {
      if (cliSyncPendingRef.current.has(providerId)) return;
      cliSyncPendingRef.current.add(providerId);
      const cliName = providerId === "trae" ? "Trae CLI" : "CodeBuddy CLI";
      void api
        .setCliSync(providerId, enabled)
        .then((cfg) => {
          cliSyncPendingRef.current.delete(providerId);
          setConfig(cfg);
          setOverview((prev) => {
            const agent = prev?.agents[providerId];
            if (!prev || !agent) return prev;
            return {
              ...prev,
              agents: {
                ...prev.agents,
                [providerId]: { ...agent, cliSyncEnabled: enabled },
              },
            };
          });
          pushToast("ok", enabled ? `已开启 ${cliName} 登录态同步` : `已关闭 ${cliName} 登录态同步`);
        })
        .catch((e) => {
          cliSyncPendingRef.current.delete(providerId);
          pushToast("err", `保存失败：${e}`);
        });
    },
    [pushToast]
  );

  /** 开关 WorkBuddy 自动派猫（外放在 WorkBuddy 面板顶栏） */
  const patchWorkbuddyTravelEnabled = useCallback(
    (enabled: boolean) => {
      const prevEnabled = overview?.agents.workbuddy?.travelEnabled ?? false;
      setOverview((prev) => {
        const agent = prev?.agents.workbuddy;
        if (!prev || !agent) return prev;
        return {
          ...prev,
          agents: {
            ...prev.agents,
            workbuddy: { ...agent, travelEnabled: enabled },
          },
        };
      });
      void api
        .setWorkbuddyTravelEnabled(enabled)
        .then((cfg) => {
          setConfig(cfg);
          pushToast(
            "ok",
            enabled
              ? "已开启 WorkBuddy 自动派猫，后台将自动派发与到站领奖"
              : "已关闭 WorkBuddy 自动派猫"
          );
        })
        .catch((e) => {
          setOverview((prev) => {
            const agent = prev?.agents.workbuddy;
            if (!prev || !agent) return prev;
            return {
              ...prev,
              agents: {
                ...prev.agents,
                workbuddy: { ...agent, travelEnabled: prevEnabled },
              },
            };
          });
          pushToast("err", `保存派猫开关失败：${e}`);
        });
    },
    [overview?.agents.workbuddy?.travelEnabled, pushToast]
  );

  /** 手动一键执行 WorkBuddy 派猫（全量或单账号） */
  const runWorkbuddyTravel = useCallback(
    (accountId?: string) => {
      if (travelBusy) return;
      setTravelBusy(true);
      void api
        .runWorkbuddyTravel(accountId)
        .then(async (outcome) => {
          const kind: NoticeKind =
            outcome.errors > 0 && outcome.claimed === 0 && outcome.departed === 0
              ? "warn"
              : "ok";
          pushToast(kind, outcome.message);
          await refresh();
        })
        .catch((e) => {
          pushToast("err", `派猫失败：${e}`);
        })
        .finally(() => {
          setTravelBusy(false);
        });
    },
    [pushToast, refresh, travelBusy]
  );

  /** 保存某平台的余额低于阈值自动切号配置 */
  const patchAutoSwitchConfig = useCallback(
    (providerId: string, next: AutoSwitchConfig) => {
      const prevCfg = overview?.agents[providerId]?.autoSwitch;
      setOverview((prev) => {
        const agent = prev?.agents[providerId];
        if (!prev || !agent) return prev;
        return {
          ...prev,
          agents: {
            ...prev.agents,
            [providerId]: {
              ...agent,
              autoSwitch: next,
              autoSwitchRuntime: {
                ...(agent.autoSwitchRuntime ?? { consecutiveFailures: 0 }),
                pausedReason: null,
                consecutiveFailures: 0,
              },
            },
          },
        };
      });
      void api
        .setAutoSwitchConfig(providerId, next)
        .then((cfg) => {
          setConfig(cfg);
          const turnedOn = !prevCfg?.enabled && next.enabled;
          const turnedOff = prevCfg?.enabled && !next.enabled;
          pushToast(
            "ok",
            turnedOn
              ? `已开启自动切号（低于 ${next.threshold} 积分触发）`
              : turnedOff
                ? "已关闭自动切号"
                : "已保存自动切号设置"
          );
        })
        .catch((e) => {
          if (prevCfg) {
            setOverview((prev) => {
              const agent = prev?.agents[providerId];
              if (!prev || !agent) return prev;
              return {
                ...prev,
                agents: {
                  ...prev.agents,
                  [providerId]: { ...agent, autoSwitch: prevCfg },
                },
              };
            });
          }
          pushToast("err", `保存自动切号设置失败：${e}`);
        });
    },
    [overview?.agents, pushToast]
  );

  const handleResumeAutoSwitch = useCallback(
    (providerId: string) => {
      void api
        .resumeAutoSwitch(providerId)
        .then(async () => {
          pushToast("ok", "已恢复自动切号");
          await refresh();
        })
        .catch((e) => pushToast("err", `恢复自动切号失败：${e}`));
    },
    [pushToast, refresh]
  );

  const handleCancelAutoSwitch = useCallback(
    (providerId: string, countdownId: string) => {
      setAutoSwitchCountdown(null);
      void api
        .cancelAutoSwitch(providerId, countdownId)
        .then(() => pushToast("ok", "已取消本次自动切号（换号前不再重复提醒）"))
        .catch((e) => pushToast("err", `取消自动切号失败：${e}`));
    },
    [pushToast]
  );

  const handleConfirmAutoSwitchNow = useCallback(
    (providerId: string, countdownId: string) => {
      setAutoSwitchCountdown(null);
      void api
        .confirmAutoSwitchNow(providerId, countdownId)
        .catch((e) => pushToast("err", `立即切号失败：${e}`));
    },
    [pushToast]
  );

  /** 改某个 agent 的积分预警阈值 */
  const patchAlert = useCallback((providerId: string, value: number) => {
    setOverview((prev) => {
      if (!prev) return prev;
      const alertEnabled = prev.agents[providerId]?.alertEnabled ?? true;
      return {
        ...prev,
        accounts: prev.accounts.map((a) =>
          a.account.provider === providerId
            ? { ...a, isLow: alertEnabled && (a.quota?.totalRemaining ?? 0) < value, alertThreshold: value }
            : a
        ),
      };
    });
    void api
      .setAlertThreshold(providerId, value)
      .then((cfg) => setConfig(cfg))
      .catch((e) => pushToast("err", `保存失败：${e}`));
  }, [pushToast]);

  /** 开关某个 agent 的额度提醒 */
  const patchAlertEnabled = useCallback((providerId: string, enabled: boolean) => {
    setOverview((prev) => {
      if (!prev) return prev;
      const agent = prev.agents[providerId];
      return {
        ...prev,
        agents: agent
          ? { ...prev.agents, [providerId]: { ...agent, alertEnabled: enabled } }
          : prev.agents,
        accounts: prev.accounts.map((a) =>
          a.account.provider === providerId
            ? { ...a, isLow: enabled && (a.quota?.totalRemaining ?? 0) < (a.alertThreshold ?? 200) }
            : a
        ),
      };
    });
    void api
      .setAlertEnabled(providerId, enabled)
      .then((cfg) => setConfig(cfg))
      .catch((e) => pushToast("err", `保存失败：${e}`));
  }, [pushToast]);

  /** 仅保存本次改动的调度字段，校验通过后更新显示。 */
  const patchSchedule = useCallback(
    (providerId: string, patch: { enabled?: boolean; startMinute?: number; endMinute?: number }) => {
      void api
        .setAgentSchedule(providerId, patch)
        .then((cfg) => {
          setConfig(cfg);
          setOverview((prev) => {
            const agent = prev?.agents[providerId];
            if (!prev || !agent) return prev;
            return { ...prev, agents: { ...prev.agents, [providerId]: { ...agent, ...patch } } };
          });
        })
        .catch((e) => pushToast("err", `保存失败：${e}`));
    },
    [pushToast]
  );

  /** 手动调整平台分区（自动签到 / 需手动领取 / 仅查看额度）：落盘后重新拉 overview */
  const changeClaimMode = useCallback(
    (providerId: string, mode: ClaimMode) => {
      void api
        .setClaimMode(providerId, mode)
        .then((cfg) => {
          setConfig(cfg);
          // 乐观更新：分组与统计立刻跟着变，随后 refresh 拿后端最终结果
          setOverview((prev) =>
            prev
              ? {
                  ...prev,
                  providers: prev.providers.map((p) =>
                    p.id === providerId
                      ? { ...p, claimMode: mode, supportsClaim: mode === "auto" }
                      : p
                  ),
                  accounts: prev.accounts.map((a) =>
                    a.account.provider === providerId
                      ? { ...a, claimMode: mode, supportsClaim: mode === "auto" }
                      : a
                  ),
                }
              : prev
          );
          void refresh();
        })
        .catch((e) => pushToast("err", `调整分区失败：${e}`));
    },
    [pushToast, refresh]
  );

  const patchRefreshInterval = useCallback(
    (providerId: string, minutes: number) => {
      setOverview((prev) => {
        if (!prev) return prev;
        const cur = prev.agents[providerId];
        if (!cur) return prev;
        return {
          ...prev,
          agents: {
            ...prev.agents,
            [providerId]: { ...cur, refreshIntervalMinutes: minutes },
          },
        };
      });
      void api
        .setRefreshInterval(providerId, minutes)
        .then((cfg) => setConfig(cfg))
        .catch((e) => pushToast("err", `保存失败：${e}`));
    },
    [pushToast]
  );

  /** 界面自动刷新间隔（秒）：乐观更新 + 落盘，轮询定时器随 config 重建 */
  const patchUiRefreshInterval = useCallback(
    (seconds: number) => {
      setConfig((prev) => (prev ? { ...prev, uiRefreshSeconds: seconds } : prev));
      void api
        .setUiRefreshInterval(seconds)
        .then((cfg) => setConfig(cfg))
        .catch((e) => pushToast("err", `保存失败：${e}`));
    },
    [pushToast]
  );

  /** 实时核对免费模型：WorkBuddy 走模型目录，Qoder / Trae 走官方活动文档 */
  const refreshFreeModels = useCallback(async (providerId: string) => {
    setLiveFreeByProvider((prev) => ({
      ...prev,
      [providerId]: {
        models: prev[providerId]?.models ?? [],
        fetchedAt: prev[providerId]?.fetchedAt ?? 0,
        loading: true,
        error: null,
      },
    }));
    try {
      const models =
        providerId === "workbuddy"
          ? await api.fetchWorkbuddyFreeModels()
          : providerId === "qoder"
            ? await api.fetchQoderFreeModels()
            : providerId === "trae"
              ? await api.fetchTraeFreeModels()
              : [];
      setLiveFreeByProvider((prev) => ({
        ...prev,
        [providerId]: { models, fetchedAt: Date.now(), loading: false, error: null },
      }));
    } catch (e) {
      setLiveFreeByProvider((prev) => ({
        ...prev,
        [providerId]: {
          models: prev[providerId]?.models ?? [],
          fetchedAt: prev[providerId]?.fetchedAt ?? 0,
          loading: false,
          error: String(e),
        },
      }));
    }
  }, []);

  // 进入 WorkBuddy / Qoder / Trae 面板时自动核对一次最新免费模型
  useEffect(() => {
    if (
      (selected === "workbuddy" || selected === "qoder" || selected === "trae") &&
      !liveFreeByProvider[selected]
    ) {
      void refreshFreeModels(selected);
    }
  }, [selected, liveFreeByProvider, refreshFreeModels]);

  /** 实时读取某平台客户端真实内置可用模型（不含静态表与 BYOK） */
  const refreshPlatformModels = useCallback(async (providerId: string) => {
    if (!supportsLiveModels(providerId)) return;
    setLiveModelsByProvider((prev) => ({
      ...prev,
      [providerId]: {
        source: prev[providerId]?.source ?? "",
        models: prev[providerId]?.models ?? [],
        fetchedAt: prev[providerId]?.fetchedAt ?? 0,
        loading: true,
        error: null,
      },
    }));
    try {
      const result = await api.fetchPlatformModels(providerId);
      const models = Array.isArray(result?.models) ? result.models : [];
      const source = typeof result?.source === "string" ? result.source : "";
      setLiveModelsByProvider((prev) => ({
        ...prev,
        [providerId]: {
          source,
          models,
          fetchedAt: Date.now(),
          loading: false,
          error: null,
        },
      }));
    } catch (e) {
      setLiveModelsByProvider((prev) => ({
        ...prev,
        [providerId]: {
          source: prev[providerId]?.source ?? "",
          models: prev[providerId]?.models ?? [],
          fetchedAt: prev[providerId]?.fetchedAt ?? 0,
          loading: false,
          error: String(e),
        },
      }));
    }
  }, []);

  useEffect(() => {
    if (selected && supportsLiveModels(selected) && !liveModelsByProvider[selected]) {
      void refreshPlatformModels(selected);
    }
  }, [selected, liveModelsByProvider, refreshPlatformModels]);

  /** 平台显示开关：乐观更新 + 落盘；隐藏侧栏时若正停留在该平台页则回首页 */
  const patchVisibility = useCallback(
    (providerId: string, patch: Partial<AgentVisibility>) => {
      setConfig((prev) => {
        if (!prev) return prev;
        const cur = agentVisibilityOf(prev.agentVisibility, providerId);
        return {
          ...prev,
          agentVisibility: {
            ...prev.agentVisibility,
            [providerId]: { ...cur, ...patch },
          },
        };
      });
      if (patch.sidebar === false) {
        setSelected((prev) => (prev === providerId ? HOME_ID : prev));
      }
      void api
        .setAgentVisibility(providerId, patch)
        .then((cfg) => setConfig(cfg))
        .catch((e) => pushToast("err", `保存失败：${e}`));
    },
    [pushToast]
  );

  const toggleMaster = async (enabled: boolean) => {
    try {
      const cfg = await api.setSchedulerEnabled(enabled);
      setConfig(cfg);
    } catch (e) {
      pushToast("err", `${e}`);
    }
  };

  const toggleSync = async (enabled: boolean) => {
    try {
      const cfg = await api.setSyncEnabled(enabled);
      setConfig(cfg);
      pushToast("ok", enabled ? "自动同步已开启" : "自动同步已关闭");
    } catch (e) {
      pushToast("err", `${e}`);
    }
  };

  const toggleCatchUp = async (enabled: boolean) => {
    try {
      const cfg = await api.setCatchUpMissedWindow(enabled);
      setConfig(cfg);
      pushToast(
        "ok",
        enabled ? "错过时间窗自动补签已开启" : "错过时间窗自动补签已关闭"
      );
    } catch (e) {
      pushToast("err", `${e}`);
    }
  };

  const syncNow = async () => {
    setSyncing(true);
    try {
      const summary = await api.syncNow();
      pushToast(summary.kind, summary.message);
    } catch (e) {
      pushToast("err", `同步失败：${e}`);
    } finally {
      setSyncing(false);
    }
  };

  /** 设置页里改「关闭窗口」行为（落盘，重启后保持） */
  const changeCloseAction = useCallback(
    async (action: CloseAction) => {
      try {
        const cfg = await api.setCloseAction(action);
        setConfig(cfg);
      } catch (e) {
        pushToast("err", `保存失败：${e}`);
      }
    },
    [pushToast]
  );

  /** 设置页里改轻量模式（开关 + 档位） */
  const changeLightweightMode = useCallback(
    async (enabled: boolean, style: LightweightStyle) => {
      try {
        const cfg = await api.setLightweightMode(enabled, style);
        setConfig(cfg);
      } catch (e) {
        pushToast("err", `保存失败：${e}`);
      }
    },
    [pushToast]
  );

  /** 开启 / 关闭开机自启（真实状态以操作系统为准） */
  const changeAutostart = useCallback(
    async (enabled: boolean) => {
      try {
        const actual = await api.setAutostart(enabled);
        setAutostart(actual);
        pushToast(
          "ok",
          actual ? "已开启开机启动（静默驻留托盘）" : "已关闭开机启动"
        );
      } catch (e) {
        pushToast("err", `设置开机启动失败：${e}`);
      }
    },
    [pushToast]
  );

  /** 自动提醒总开关 */
  const changeNotifications = useCallback(
    async (enabled: boolean) => {
      try {
        const cfg = await api.setNotificationsEnabled(enabled);
        setConfig(cfg);
        pushToast("ok", enabled ? "自动提醒已开启" : "自动提醒已关闭");
      } catch (e) {
        pushToast("err", `保存失败：${e}`);
      }
    },
    [pushToast]
  );

  const changeBackupRetention = useCallback(
    async (enabled: boolean, keepDays: number) => {
      const days = Math.max(1, Math.min(3650, Math.round(keepDays)));
      try {
        const cfg = await api.setBackupRetention(enabled, days);
        setConfig(cfg);
        pushToast(
          "ok",
          enabled
            ? `已开启超期备份自动清理（保留最近 ${days} 天）`
            : "已关闭超期备份自动清理"
        );
      } catch (e) {
        pushToast("err", `保存备份保留策略失败：${e}`);
        throw e;
      }
    },
    [pushToast]
  );

  const testNotification = useCallback(async () => {
    try {
      await api.sendTestNotification();
      openNotices();
    } catch (e) {
      pushToast("err", `发送测试提醒失败：${e}`);
    }
  }, [openNotices, pushToast]);

  const markNoticesRead = async () => {
    const ids = notices?.filter((notice) => !notice.read).map((notice) => notice.id) ?? [];
    if (!ids.length) return;
    setMarkingNotices(true);
    try {
      await api.markNoticesRead(ids);
      await refreshNotices();
    } catch (e) {
      setNoticeError(`标为已读失败：${e}`);
    } finally {
      setMarkingNotices(false);
    }
  };

  /** 关闭确认框的选择结果：执行一次；勾了「记住」才写进配置 */
  const resolveClose = useCallback(
    async (action: "tray" | "exit", remember: boolean) => {
      setClosePrompt(false);
      try {
        await api.resolveCloseAction(action, remember);
        if (remember) {
          setConfig((prev) => (prev ? { ...prev, closeAction: action } : prev));
        }
      } catch (e) {
        pushToast("err", `关闭失败：${e}`);
      }
    },
    [pushToast]
  );

  const openDataDir = async () => {
    try {
      await api.openDataDir();
    } catch (e) {
      pushToast("err", `${e}`);
    }
  };

  const openSettingsBlock = useCallback((block: string) => {
    setSettingsFocus({ block, nonce: Date.now() });
    setSelected(SETTINGS_ID);
  }, []);

  // 离开设置页后清掉跳转定位，之后从侧栏正常进入设置时恢复默认折叠状态
  useEffect(() => {
    if (selected !== SETTINGS_ID) setSettingsFocus(null);
  }, [selected]);

  const unread = notices?.filter((notice) => !notice.read).length ?? 0;
  const noticesButton = (
    <div className="notice-popover-wrap" ref={noticeWrapRef}>
      <button
        type="button"
        className={`icon-button notices-button ${noticesOpen ? "active" : ""}`}
        onClick={() => {
          if (noticesOpen) setNoticesOpen(false);
          else {
            setSchedOpen(false);
            openNotices();
          }
        }}
        aria-haspopup="dialog"
        aria-expanded={noticesOpen}
        aria-label={unread ? `应用内提醒，${unread} 条未读` : "应用内提醒"}
        title={unread ? `应用内提醒（${unread} 条未读）` : "应用内提醒"}
      >
        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
          <path d="M18 8a6 6 0 0 0-12 0c0 7-3 9-3 9h18s-3-2-3-9" />
          <path d="M13.73 21a2 2 0 0 1-3.46 0" />
        </svg>
        {unread > 0 && <span className="notices-dot" aria-hidden="true" />}
      </button>
      {noticesOpen && launchDone && (
        <NotificationsDialog
          anchored
          notices={notices}
          error={noticeError}
          marking={markingNotices}
          onMarkRead={() => void markNoticesRead()}
          onRetry={() => void refreshNotices()}
          onClose={() => setNoticesOpen(false)}
          onOpenSettings={() => openSettingsBlock("notify")}
        />
      )}
    </div>
  );
  const overlays = (
    <>
      <div className="toasts" role="status" aria-live="polite">
        {toasts.map((t) => (
          <div key={t.id} className={`toast ${t.kind}`}>{t.text}</div>
        ))}
      </div>
      {closePrompt && (
        <CloseConfirmDialog
          onCancel={() => setClosePrompt(false)}
          onResolve={(action, remember) => void resolveClose(action, remember)}
        />
      )}
      {noticesOpen && !launchDone && (
        <NotificationsDialog
          notices={notices}
          error={noticeError}
          marking={markingNotices}
          onMarkRead={() => void markNoticesRead()}
          onRetry={() => void refreshNotices()}
          onClose={() => setNoticesOpen(false)}
        />
      )}
      {switchProgress && (
        <SwitchProgressDialog
          providerName={switchProgress.providerName}
          accountLabel={switchProgress.accountLabel}
          stage={switchProgress.stage}
          chatSyncEnabled={switchProgress.chatSyncEnabled}
          detail={switchProgress.detail}
          error={switchProgress.error}
          onRetryLaunch={() => void retryClientLaunch(switchProgress)}
          onEditPath={() => {
            setSwitchProgress(null);
            showAgentSettings(switchProgress.providerId, { kind: "restart", progress: switchProgress });
          }}
          onClose={() => setSwitchProgress(null)}
        />
      )}
      <UpdateDialog
        open={updater.dialogOpen}
        update={updater.update}
        installKind={updater.installInfo?.installKind ?? null}
        action={updater.action}
        progress={updater.progress}
        error={updater.error}
        onClose={updater.closeDialog}
        onUpdate={() => void updater.startUpdate()}
        onSkip={() => void updater.skipVersion()}
        onRestart={() => void updater.restart()}
        onManualDownload={updater.manualDownload}
        onOpenLink={openWebsite}
      />
      {updater.migrationNotice && (
        <UpdateMigrationNotice
          info={updater.migrationNotice}
          onClose={updater.dismissMigration}
        />
      )}
      {updater.versionJump && (
        <VersionJumpNotice
          version={updater.versionJump.version}
          notes={updater.versionJump.notes}
          onClose={updater.dismissVersionJump}
          onOpenLink={openWebsite}
        />
      )}
      <AutoSwitchCountdown
        event={autoSwitchCountdown}
        onCancel={handleCancelAutoSwitch}
        onConfirmNow={handleConfirmAutoSwitchNow}
      />
    </>
  );

  // 启动页：赛博鸡蛋孵化舱。进入主界面后本次进程不再展示（托盘唤醒不重弹）。
  if (!launchDone) {
    return (
      <div className="shell launch-shell">
        <LaunchScreen
          overview={overview}
          loadError={loadError}
          busy={busy}
          visibility={config?.agentVisibility ?? {}}
          onClaimAll={() => void runAll()}
          onClaimProvider={(id) => void claimProvider(id)}
          onOpenProvider={(id) => {
            setLaunchDone(true);
            setSelected(id);
          }}
          onEnter={() => setLaunchDone(true)}
          onRetry={() => void refresh()}
        />
        {overlays}
      </div>
    );
  }

  // 首屏骨架：不等 overview（它要等各平台网络请求，3 秒级）。
  // 立即渲染界面结构 + 骨架占位，数据到了自动填充（定时轮询 / 事件驱动）。
  if (!overview || !config) {
    return (
      <div className="shell">
        <aside className="sidebar">
          <div className="mac-drag-strip" data-tauri-drag-region aria-hidden="true" />
          <div className="side-item side-home active">
            <span className="side-mark home-mark">
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
                <path d="M3 10.5 12 3l9 7.5" />
                <path d="M5 9.5V21h14V9.5" />
                <path d="M9.5 21v-6h5v6" />
              </svg>
            </span>
            <span className="side-body">
              <span className="side-name">首页</span>
              <span className="side-sub">总览 · 关键指标</span>
            </span>
          </div>
          <div className="sidebar-head">
            <span className="sidebar-title">Agents</span>
          </div>
          <nav className="sidebar-list">
            {[0, 1, 2, 3].map((i) => (
              <div key={i} className="side-item skeleton-item">
                <span className="skeleton skeleton-mark" />
                <span className="side-body">
                  <span className="skeleton skeleton-line" />
                  <span className="skeleton skeleton-line short" />
                </span>
              </div>
            ))}
          </nav>
        </aside>
        <div className="main">
          <header className="topbar">
            <div className="brand">
              <span className="brand-name">{selected === SETTINGS_ID ? "设置" : selected === HOME_ID ? "总览" : selected === WEB_PERKS_ID ? "网页福利" : "CheckinBox"}</span>
            </div>
            {noticesButton}
          </header>
          {loadError ? (
            <section className="panel load-error" role="alert">
              <h2>账号与积分加载失败</h2>
              <p>{loadError}</p>
              <button className="btn primary" onClick={() => void refresh()}>重试</button>
            </section>
          ) : (
            <>
              <section className="panel dash" aria-hidden="true">
                <div className="dash-stats">
                  {[0, 1, 2, 3].map((i) => (
                    <div key={i} className="dash-stat">
                      <span className="skeleton skeleton-line" />
                      <span className="skeleton skeleton-value" />
                    </div>
                  ))}
                </div>
                <div className="dash-agents">
                  {[0, 1, 2, 3].map((i) => (
                    <div key={i} className="dash-agent skeleton-item">
                      <span className="skeleton skeleton-mark" />
                      <span className="skeleton skeleton-line" />
                      <span className="skeleton skeleton-line short" />
                    </div>
                  ))}
                </div>
              </section>
              <div className="loading-hint" role="status">
                <div className="loading-mark" />
                <p>正在加载账号与积分…</p>
              </div>
            </>
          )}
        </div>
        {overlays}
      </div>
    );
  }

  const groups = buildGroups(overview);
  const checkin = checkinProgress(groups);
  // 功能引导里展示账号面板时，优先选一个已有账号的平台
  const tourAgentId =
    groups.find((g) => g.accounts.length > 0)?.provider.id ?? groups[0]?.provider.id ?? null;
  const navigateTour = (route: TourRoute) => {
    if (route === "home") setSelected(HOME_ID);
    else if (tourAgentId) setSelected(tourAgentId);
  };
  // 侧栏只列「侧栏显示」的平台；首页卡片在 DashboardPanel 内按 home 开关过滤。
  // current 仍用全量 groups：首页卡片点进被侧栏隐藏的平台页也允许。
  const sidebarGroups = groups.filter(
    (g) => agentVisibilityOf(config.agentVisibility, g.provider.id).sidebar
  );
  const inSettings = selected === SETTINGS_ID;
  const inHome = selected === HOME_ID;
  const inWebPerks = selected === WEB_PERKS_ID;
  const current = groups.find((g) => g.provider.id === selected);
  const autoClaimableCount = groups
    .filter((g) => g.provider.supportsClaim)
    .reduce((sum, g) => sum + g.claimableCount, 0);
  const providerNames = Object.fromEntries(
    overview.providers.map((p) => [p.id, p.name])
  );
  // 账号 id → 当前名字：签到记录按 id 解析「现在叫什么」，
  // 不用写入时的快照（账号改名/换人用旧名后，历史名字会误导）
  const accountNames = Object.fromEntries(
    overview.accounts.map((a) => [`${a.account.provider}:${a.account.id}`, a.account.label])
  );
  // 授权码剩余秒数（上游 device code 只有 5 分钟左右）
  const authLeft = authDeadline
    ? Math.max(0, Math.round((authDeadline - now) / 1000))
    : null;
  const authExpired = authLeft !== null && authLeft <= 0;

  return (
    <div className="shell">
      <Sidebar
        groups={sidebarGroups}
        selected={selected}
        onSelect={setSelected}
        onOpenHome={() => setSelected(HOME_ID)}
        onOpenSettings={() => setSelected(SETTINGS_ID)}
        onOpenWebsite={openWebsite}
        providers={overview.providers}
        visibility={config.agentVisibility}
        onVisibilityChange={patchVisibility}
        version={updater.currentVersion}
        updateChecking={updater.checking}
        onCheckUpdate={() => void updater.checkNow(true)}
        onOpenChangelog={() => setChangelogOpen(true)}
        updateNotice={
          updater.action === "ready" && updater.update
            ? {
                version: updater.update.version,
                ready: true,
                onOpen: () => void updater.restart(),
              }
            : updater.update && !updater.dialogOpen
              ? {
                  version: updater.update.version,
                  ready: false,
                  onOpen: updater.openDialog,
                }
              : null
        }
        onReorder={(order) => {
          // order 只含当前可见平台：隐藏的平台保持原槽位，合并成完整顺序再落盘
          const visible = new Set(order);
          const queue = [...order];
          const merged = overview.providers.map((p) =>
            visible.has(p.id) ? (queue.shift() as string) : p.id
          );
          // 乐观更新本地顺序，落盘失败再回滚刷新
          setOverview((prev) =>
            prev
              ? {
                  ...prev,
                  providers: merged
                    .map((id) => prev.providers.find((p) => p.id === id))
                    .filter((p): p is NonNullable<typeof p> => !!p),
                }
              : prev
          );
          void api
            .setAgentOrder(merged)
            .then((cfg) => setConfig(cfg))
            .catch((e) => {
              pushToast("err", `保存顺序失败：${e}`);
              void refresh();
            });
        }}
        onClaimModeChange={changeClaimMode}
      />

      <div className="main">
        {authSession && (
          <div className="auth-banner">
            <div className="auth-text">
              <strong>等待 {providerNames[authProvider ?? ""] ?? "平台"} {authUrl ? "授权" : "登录"}</strong>
              <span>
                {authExpired ? (
                  <>登录或授权已超时，请重新发起。</>
                ) : authUrl ? (
                  <>已在浏览器打开授权页。</>
                ) : (
                  <>已在内置登录窗口打开登录页，登录成功后将自动导入账号。</>
                )}
                {authLeft !== null && !authExpired && <>（{authLeft} 秒内有效）</>}
                {authUrl && (
                  <>
                    <button className="link" onClick={() => api.openExternal(authUrl)}>
                      重新打开
                    </button>
                    用要登录的账号点「确认授权」。
                  </>
                )}
              </span>
            </div>
            {authExpired ? (
              <button
                className="btn small"
                onClick={() => {
                  const provider = authProvider ?? "qoder";
                  setAuthSession(null);
                  setAuthProvider(null);
                  setAuthDeadline(null);
                  void startDeviceAuth(provider);
                }}
              >
                重新发起
              </button>
            ) : (
              <button
                className="btn small"
                onClick={() => {
                  setAuthSession(null);
                  setAuthProvider(null);
                  setAuthDeadline(null);
                }}
              >
                取消
              </button>
            )}
          </div>
        )}

        <header className="topbar" data-tauri-drag-region>
          <div className="brand" data-tauri-drag-region>
            <span className="brand-name">{inHome ? "总览" : inSettings ? "设置" : "CheckinBox"}</span>
            <span className="brand-sub">
              今日已签 <b>{checkin.claimed}</b> / {checkin.total}
              {overview.todayPoints > 0 && (
                <>
                  {" · "}
                  <span className={`topbar-today-pts charge-text num ${topPointsCharging ? "charging" : ""}`}>
                    今日 +{animatedTopPoints ?? overview.todayPoints}
                  </span>
                </>
              )}
            </span>
          </div>

          <div className="topbar-right">
            {updater.action === "ready" && (
              <button
                className="btn primary update-chip"
                onClick={() => void updater.restart()}
              >
                重启更新
              </button>
            )}
            <div className="sched-popover-wrap" ref={schedWrapRef}>
              <button
                type="button"
                className={`status-pill ${schedOpen ? "open" : ""}`}
                onClick={() => setSchedOpen((v) => !v)}
                aria-expanded={schedOpen}
                aria-haspopup="dialog"
                title="自动签到与同步开关"
              >
                <span
                  className={`status-dot ${config.scheduler.enabled || config.scheduler.syncEnabled ? "" : "off"}`}
                  aria-hidden="true"
                />
                <span className="status-pill-text">{schedDisplayLabel}</span>
                <svg className={`status-pill-caret ${schedOpen ? "open" : ""}`} viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                  <path d="m4.5 6.5 3.5 3.5 3.5-3.5" />
                </svg>
              </button>
              {schedOpen && (
                <div className="sched-popover" role="dialog" aria-label="调度与同步开关">
                  <div className="sched-pop-head">
                    <strong>后台调度</strong>
                    <span>
                      {config.scheduler.enabled && config.scheduler.syncEnabled
                        ? "自动签到与同步运行中"
                        : config.scheduler.enabled
                          ? "仅自动签到运行中"
                          : config.scheduler.syncEnabled
                            ? "仅自动同步运行中"
                            : "后台调度已暂停"}
                    </span>
                  </div>
                  <label className="sched-pop-row" title="总闸：关掉后所有 agent 都不跑">
                    <span className="sched-pop-copy">
                      <strong>总闸</strong>
                      <span>按各平台时间窗自动签到</span>
                    </span>
                    <span className="switch">
                      <input
                        type="checkbox"
                        checked={config.scheduler.enabled}
                        onChange={(e) => toggleMaster(e.target.checked)}
                      />
                    </span>
                  </label>
                  <label className="sched-pop-row" title="后台自动同步积分 / 签到状态 / 账号资料">
                    <span className="sched-pop-copy">
                      <strong>自动同步</strong>
                      <span>定时刷新积分与签到状态</span>
                    </span>
                    <span className="switch">
                      <input
                        type="checkbox"
                        checked={config.scheduler.syncEnabled}
                        onChange={(e) => toggleSync(e.target.checked)}
                      />
                    </span>
                  </label>
                  <div className="sched-pop-foot">
                    <span className="mono">
                      {uiRefreshSeconds > 0 ? `${uiRefreshSeconds}s 界面刷新` : "手动刷新"}
                    </span>
                    <button
                      type="button"
                      className="pop-link"
                      onClick={() => {
                        setSchedOpen(false);
                        setSelected(SETTINGS_ID);
                      }}
                    >
                      调度设置 ›
                    </button>
                  </div>
                </div>
              )}
            </div>
            <button
              type="button"
              className={`logs-drawer-btn ${logsOpen ? "active" : ""}`}
              onClick={() => setLogsOpen((v) => !v)}
              aria-label="签到记录"
              aria-expanded={logsOpen}
              title="签到记录（近 7 天）"
            >
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                <path d="M9 5H7a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V7a2 2 0 0 0-2-2h-2" />
                <rect x="9" y="3" width="6" height="4" rx="1" />
                <path d="M9 12h6M9 16h4" />
              </svg>
            </button>
            <button
              type="button"
              className="theme-toggle-btn"
              onClick={() => setThemePref(theme === "dark" ? "light" : "dark")}
              aria-label={theme === "dark" ? "切换为浅色主题" : "切换为深色主题"}
              title={theme === "dark" ? "切换为浅色主题" : "切换为深色主题"}
            >
              {theme === "dark" ? (
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                  <circle cx="12" cy="12" r="4" />
                  <path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41" />
                </svg>
              ) : (
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                  <path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" />
                </svg>
              )}
            </button>
            {noticesButton}
            <button
              className="cover-button"
              onClick={() => setCoverOpen(true)}
              aria-label="看一眼赛博鸡蛋"
              title={
                autoClaimableCount > 0
                  ? `看一眼赛博鸡蛋（${autoClaimableCount} 枚待领）`
                  : "看一眼赛博鸡蛋（启动页封面）"
              }
            >
              <svg viewBox="0 0 120 150" fill="none" stroke="currentColor" strokeWidth="10" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                <path d="M60 8 C88 8 108 44 108 82 C108 116 86 142 60 142 C34 142 12 116 12 82 C12 44 32 8 60 8 Z" />
              </svg>
              {autoClaimableCount > 0 && <span className="cover-amber-dot" aria-hidden="true" />}
            </button>
            <button className="btn primary topbar-claim-btn" onClick={runAll} disabled={busy}>
              <span>{busy ? "签到中…" : "一键全部签到"}</span>
              {!busy && autoClaimableCount > 0 && (
                <span className="btn-count num" aria-hidden="true">{autoClaimableCount}</span>
              )}
            </button>
          </div>
        </header>

        {inHome ? (
          <DashboardPanel
            overview={overview}
            groups={groups}
            visibility={config.agentVisibility}
            onOpenAgent={(id) => setSelected(id)}
            announcement={<HomeAnnouncement onOpenDetails={openWebsite} />}
            onOpenWebsite={openWebsite}
          />
        ) : inSettings ? (
          <SettingsPanel
            overview={overview}
            config={config}
            busy={busy}
            syncing={syncing}
            onSchedulerEnabled={toggleMaster}
            onSyncEnabled={toggleSync}
            onCatchUpMissedWindow={toggleCatchUp}
            currentVersion={updater.currentVersion}
            updateChecking={updater.checking}
            updateAutoCheck={updater.autoCheck}
            updateSource={updater.updateSource}
            updateSkippedVersion={updater.skippedVersion}
            updateLastCheckAt={updater.lastCheckAt}
            installKind={updater.installInfo?.installKind ?? null}
            onUpdateAutoCheck={(enabled) => void updater.setAutoCheck(enabled)}
            onUpdateSourceChange={(source) => void updater.setSource(source)}
            onCheckUpdate={() => void updater.checkNow(true)}
            onClearSkippedVersion={() => void updater.clearSkippedVersion()}
            onRefreshInterval={patchRefreshInterval}
            onUiRefreshInterval={patchUiRefreshInterval}
            onScheduleChange={(id, patch) => patchSchedule(id, patch)}
            onSyncNow={syncNow}
            onOpenDataDir={openDataDir}
            onCloseAction={(action) => void changeCloseAction(action)}
            onLightweightModeChange={(enabled, style) => void changeLightweightMode(enabled, style)}
            autostartEnabled={autostart}
            onAutostartChange={(enabled) => void changeAutostart(enabled)}
            onNotificationsEnabled={(enabled) => void changeNotifications(enabled)}
            onAlertChange={patchAlert}
            onAlertEnabledChange={patchAlertEnabled}
            onTestNotification={() => void testNotification()}
            onStartTour={startTour}
            onOpenChangelog={() => setChangelogOpen(true)}
            onOpenWebsite={openWebsite}
            onBackupRetentionChange={changeBackupRetention}
            focusBlock={settingsFocus}
          />
        ) : inWebPerks ? (
          <WebPerksPanel onOpenWebsite={openWebsite} />
        ) : current ? (
          <AgentGroupPanel
            group={current}
            busy={busy}
            quotaLoadingId={quotaLoadingId}
            authPending={authSession !== null}
            onCheckin={runOne}
            onRefreshQuota={refreshOneQuota}
            onSetActive={setActive}
            onLaunch={launch}
            onSwitchClient={switchClient}
            onRemove={removeAccount}
            onSetRemark={setRemark}
            onDiscover={(id) => discover(id)}
            onAddAccount={(id: string) => { void startDeviceAuth(id); }}
            onScheduleChange={(id, patch) => patchSchedule(id, patch)}
            onClaimModeChange={changeClaimMode}
            onChatSyncChange={patchChatSync}
            onCliSyncChange={patchCliSync}
            travelBusy={travelBusy}
            onTravelEnabledChange={patchWorkbuddyTravelEnabled}
            onRunTravel={runWorkbuddyTravel}
            onAutoSwitchChange={patchAutoSwitchConfig}
            onResumeAutoSwitch={handleResumeAutoSwitch}
            settings={{
              open: agentSettings?.providerId === current.provider.id,
              onOpen: () => showAgentSettings(current.provider.id),
              onClose: () => setAgentSettings(null),
              onPathChanged: (path) => {
                setOverview((previous) => previous ? {
                  ...previous,
                  providers: previous.providers.map((provider) => provider.id === current.provider.id
                    ? { ...provider, hasClient: !!path, clientExe: path }
                    : provider),
                } : previous);
                setAgentSettings((previous) => previous?.providerId === current.provider.id && previous.resume?.kind === "restart" ? {
                  ...previous,
                  resume: { kind: "restart", progress: { ...previous.resume.progress, clientExe: path ?? undefined } },
                } : previous);
              },
              prompt: agentSettings?.prompt,
              continueLabel: agentSettings?.resume?.kind === "switch" ? "继续换号"
                : agentSettings?.resume?.kind === "restart" ? "重试启动" : "打开客户端",
              onContinue: agentSettings?.resume ? continueAgentSettings : undefined,
            }}
            liveFree={liveFreeByProvider[current.provider.id] ?? null}
            onRefreshFree={() => void refreshFreeModels(current.provider.id)}
            liveModels={liveModelsByProvider[current.provider.id] ?? null}
            onRefreshModels={() => void refreshPlatformModels(current.provider.id)}
          />
        ) : (
          <div className="empty-state">
            <p>还没有任何 agent 分组。先在左侧选择一个平台添加账号。</p>
          </div>
        )}

        <div
          className={`drawer-backdrop ${logsOpen ? "open" : ""}`}
          onClick={() => setLogsOpen(false)}
          aria-hidden="true"
        />
        <aside
          ref={logsSection}
          className={`log-drawer ${logsOpen ? "open" : ""}`}
          aria-label="签到记录抽屉"
          aria-hidden={!logsOpen}
        >
          <LogPanel
            drawer
            logs={logs}
            providerId={current?.provider.id ?? null}
            providerName={current?.provider.name ?? "全部"}
            providerNames={providerNames}
            accountNames={accountNames}
            visible={logsOpen}
            onToggle={() => setLogsOpen((v) => !v)}
            todayPoints={overview.todayPoints}
            onOpenDataDir={() => {
              setLogsOpen(false);
              void openDataDir();
            }}
          />
        </aside>
      </div>
      {coverOpen && (
        <div className="cover-overlay" role="dialog" aria-label="赛博鸡蛋封面">
          <LaunchScreen
            overview={overview}
            loadError={loadError}
            busy={busy}
            visibility={config.agentVisibility}
            onClaimAll={() => void runAll()}
            onClaimProvider={(id) => void claimProvider(id)}
            onOpenProvider={(id) => {
              setCoverOpen(false);
              setSelected(id);
            }}
            onEnter={() => setCoverOpen(false)}
            onBack={() => setCoverOpen(false)}
            onRetry={() => void refresh()}
          />
        </div>
      )}
      {overlays}
      {tourOpen && <FeatureTour onClose={finishTour} onNavigate={navigateTour} />}
      {changelogOpen && (
        <ChangelogDialog
          currentVersion={updater.currentVersion}
          onClose={() => setChangelogOpen(false)}
          onOpenLink={openWebsite}
        />
      )}
    </div>
  );
}
