import { useCallback, useEffect, useRef, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { Update, type DownloadEvent } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";
import { api } from "../lib/api";
import type { AppConfig, InstallInfo, UpdateConfigPatch } from "../lib/types";
import {
  isTauriRuntime,
  isVersionNewer,
  portableDownloadUrl,
  releasePageUrl,
  shouldAutoCheck,
} from "../lib/update";
import type { AvailableUpdate, UpdateActionState } from "../components/UpdateDialog";

type NoticeKind = "ok" | "warn" | "err";

/** 启动后多久做第一次自动检查：每次进程启动只做一次，不受检查间隔限制 */
const STARTUP_CHECK_DELAY_MS = 60_000;
/** 长时间挂机时的心跳：每 30 分钟判断一次是否已经到了检查间隔 */
const AUTO_CHECK_TICK_MS = 30 * 60 * 1000;

export interface VersionJumpInfo {
  version: string;
  notes: string;
}

export function useUpdater(
  config: AppConfig | null,
  setConfig: (config: AppConfig) => void,
  notify: (kind: NoticeKind, text: string) => void
) {
  const [currentVersion, setCurrentVersion] = useState("");
  const [installInfo, setInstallInfo] = useState<InstallInfo | null>(null);
  const [update, setUpdate] = useState<AvailableUpdate | null>(null);
  const [dialogOpen, setDialogOpen] = useState(false);
  const [checking, setChecking] = useState(false);
  const [action, setAction] = useState<UpdateActionState>("available");
  const [progress, setProgress] = useState(0);
  const [error, setError] = useState("");
  const [migrationNotice, setMigrationNotice] = useState<InstallInfo | null>(null);
  const [versionJump, setVersionJump] = useState<VersionJumpInfo | null>(null);

  /**
   * macOS 版走 dmg 分发，而更新清单是 Windows 发版流程生成的（只有 exe / nsis 产物）。
   * 在 mac 上照常检查只会拿到「有新版、但拿不到 darwin 包」，点了也装不上 ——
   * 整条应用内更新链路在 mac 上直接关掉，改为提示手动下载。
   */
  const isMacRef = useRef(false);
  /** 当前版本号（mac 分支要在回调里比版本，state 会拿到旧值） */
  const currentVersionRef = useRef("");
  /** 清单里给出的 mac dmg 直链（没有就退回发布页） */
  const macDmgUrlRef = useRef("");

  const configRef = useRef(config);
  const notifyRef = useRef(notify);
  const setConfigRef = useRef(setConfig);
  const pluginUpdateRef = useRef<Update | null>(null);
  const checkingRef = useRef(false);
  const promptedRef = useRef<Set<string>>(new Set());
  const bootstrappedRef = useRef(false);
  const downloadedRef = useRef(0);
  const contentLengthRef = useRef(0);

  configRef.current = config;
  notifyRef.current = notify;
  setConfigRef.current = setConfig;

  const patchConfig = useCallback(async (patch: UpdateConfigPatch) => {
    const next = await api.patchUpdateConfig(patch);
    setConfigRef.current(next);
    return next;
  }, []);

  useEffect(() => {
    if (!config || bootstrappedRef.current) return;
    bootstrappedRef.current = true;
    if (!isTauriRuntime()) return;

    void (async () => {
      let version = "";
      try {
        version = await getVersion();
      } catch {
        // 非 Tauri 或读取失败时用后端版本兜底
      }

      let info: InstallInfo | null = null;
      try {
        info = await api.getInstallInfo();
        setInstallInfo(info);
      } catch {
        // 读不到安装信息时按便携版处理，仍可检查更新
      }
      isMacRef.current = info?.installKind === "macos";
      if (!version && info?.version) {
        version = info.version;
      }
      setCurrentVersion(version);
      currentVersionRef.current = version;

      const updateConfig = configRef.current?.update;
      if (version) {
        const lastRun = updateConfig?.lastRunVersion ?? "";
        if (lastRun && lastRun !== version && isVersionNewer(version, lastRun)) {
          const notes =
            updateConfig?.pendingNotesVersion === version
              ? updateConfig?.pendingNotes ?? ""
              : "";
          setVersionJump({ version, notes });
        }
        try {
          await patchConfig({
            lastRunVersion: version,
            pendingNotesVersion: "",
            pendingNotes: "",
          });
        } catch {
          // 配置写失败不影响主流程
        }
      }

      if (info) {
        const migrationKey = `checkinbox.update.migration.${version || "unknown"}`;
        let dismissed = false;
        try {
          dismissed = localStorage.getItem(migrationKey) === "1";
        } catch {
          // localStorage 不可用时不记 dismissed
        }
        const hasOldInstall = info.oldInstalls.length > 0;
        // macOS 版走 .app 分发，没有「便携版 / 安装版」这回事，提示只会误导读用户
        const windowsOnly = info.installKind !== "macos";
        if (!dismissed && windowsOnly && (hasOldInstall || info.installKind !== "nsis")) {
          setMigrationNotice(info);
        }
      }
    })();
  }, [config, patchConfig]);

  const checkNow = useCallback(
    async (manual: boolean) => {
      if (checkingRef.current) return;
      if (!isTauriRuntime()) {
        if (manual) notifyRef.current("warn", "仅桌面版支持检查更新");
        return;
      }
      checkingRef.current = true;
      setChecking(true);
      setError("");
      try {
        // macOS：清单里没有 darwin 产物，走不了插件的下载/安装流程。
        // 但「有没有新版本」只要清单的 version 字段 —— 查到就提示去 Releases 下 dmg。
        if (isMacRef.current) {
          const manifest = await api.checkLatestManifest(
            configRef.current?.update?.source ?? "auto"
          );
          const version = String(manifest?.version ?? "").trim();
          const current = currentVersionRef.current;
          if (!version || !current || !isVersionNewer(version, current)) {
            if (manual) notifyRef.current("ok", "已是最新版本");
            await patchConfig({ lastCheckAt: Math.floor(Date.now() / 1000) });
            return;
          }
          // 清单只在**这一版真的出了 mac 包**时才带 macos 字段；
          // 没有就别引导去下载（Releases 里根本没有 dmg），如实说一句。
          const macDmg = String(manifest?.macos?.dmg ?? "").trim();
          const hasMacBuild = macDmg.length > 0;
          if (!hasMacBuild) {
            if (manual) {
              notifyRef.current(
                "warn",
                `上游已发布 v${version}，但还没有 macOS 安装包`
              );
            }
            await patchConfig({ lastCheckAt: Math.floor(Date.now() / 1000) });
            return;
          }
          macDmgUrlRef.current = macDmg;
          const skipped = configRef.current?.update?.skippedVersion === version;
          setUpdate({
            version,
            currentVersion: current,
            notes: String(manifest?.notes ?? ""),
            date:
              typeof manifest?.pub_date === "string"
                ? manifest.pub_date.slice(0, 10)
                : undefined,
          });
          setAction("available");
          setProgress(0);
          const shouldOpen =
            manual || (!skipped && !promptedRef.current.has(version));
          if (shouldOpen) {
            promptedRef.current.add(version);
            setDialogOpen(true);
            if (!manual) {
              notifyRef.current("ok", `发现新版本 v${version}`);
            }
          } else if (skipped && !manual) {
            setUpdate(null);
          }
          await patchConfig({ lastCheckAt: Math.floor(Date.now() / 1000) });
          return;
        }

        // 走自定义命令：插件不支持运行时选更新源
        const metadata = await api.checkUpdate(
          configRef.current?.update?.source ?? "auto"
        );
        if (!metadata) {
          if (manual) notifyRef.current("ok", "已是最新版本");
          await patchConfig({ lastCheckAt: Math.floor(Date.now() / 1000) });
          return;
        }

        // 后端返回的 metadata 与插件 check 同构，直接还原成 Update 实例，
        // 后续 downloadAndInstall 仍走插件原生逻辑（签名校验 + 进度事件）
        const result = new Update(metadata);

        pluginUpdateRef.current = result;
        const dto: AvailableUpdate = {
          version: result.version,
          currentVersion: result.currentVersion,
          notes: result.body ?? "",
          date: result.date,
        };
        const skipped =
          configRef.current?.update?.skippedVersion === result.version;
        setUpdate(dto);
        setAction("available");
        setProgress(0);
        const shouldOpen =
          manual ||
          (!skipped && !promptedRef.current.has(result.version));
        if (shouldOpen) {
          promptedRef.current.add(result.version);
          setDialogOpen(true);
          if (!manual) {
            notifyRef.current("ok", `发现新版本 v${result.version}`);
          }
        } else if (skipped && !manual) {
          setUpdate(null);
        }
        await patchConfig({ lastCheckAt: Math.floor(Date.now() / 1000) });
      } catch (reason) {
        // 失败也算一次检查，避免自动检查在每次配置变化后立刻重试。
        try {
          await patchConfig({ lastCheckAt: Math.floor(Date.now() / 1000) });
        } catch {
          // 写配置失败不影响错误提示
        }
        if (manual) {
          notifyRef.current("err", `检查更新失败：${String(reason)}`);
        }
      } finally {
        checkingRef.current = false;
        setChecking(false);
      }
    },
    [patchConfig]
  );

  // 自动检查更新分两条路径：
  // 1) 启动检查：进程启动 1 分钟后必查一次，不看上次检查时间 —— 新版本发布后
  //    重开软件就能发现，不必等满 6 小时间隔（原来的 20 秒 + 间隔闸门会漏掉）；
  // 2) 挂机心跳：每 30 分钟判断一次是否到了 checkIntervalHours（默认 6 小时）。
  const autoCheckEnabled = config?.update?.autoCheck !== false;
  useEffect(() => {
    if (!isTauriRuntime() || !autoCheckEnabled) return;

    const startup = window.setTimeout(() => {
      void checkNow(false);
    }, STARTUP_CHECK_DELAY_MS);

    const tick = window.setInterval(() => {
      const updateConfig = configRef.current?.update;
      if (!shouldAutoCheck(updateConfig?.lastCheckAt, updateConfig?.checkIntervalHours)) {
        return;
      }
      void checkNow(false);
    }, AUTO_CHECK_TICK_MS);

    return () => {
      window.clearTimeout(startup);
      window.clearInterval(tick);
    };
  }, [autoCheckEnabled, checkNow]);

  const startUpdate = useCallback(async () => {
    const pluginUpdate = pluginUpdateRef.current;
    if (!pluginUpdate) return;
    if (installInfo?.installKind !== "nsis") {
      void api.openExternal(releasePageUrl());
      return;
    }
    setAction("downloading");
    setProgress(0);
    setError("");
    downloadedRef.current = 0;
    contentLengthRef.current = 0;
    try {
      await patchConfig({
        pendingNotesVersion: pluginUpdate.version,
        pendingNotes: pluginUpdate.body ?? "",
      });
      await pluginUpdate.downloadAndInstall((event: DownloadEvent) => {
        if (event.event === "Started") {
          downloadedRef.current = 0;
          contentLengthRef.current = event.data.contentLength ?? 0;
          setProgress(0);
        } else if (event.event === "Progress") {
          downloadedRef.current += event.data.chunkLength;
          const total = contentLengthRef.current;
          setProgress(
            total > 0
              ? Math.min(100, Math.round((downloadedRef.current / total) * 100))
              : Math.min(95, progress + 1)
          );
        } else {
          setProgress(100);
          setAction("installing");
        }
      });
      setAction("ready");
      setProgress(100);
      notifyRef.current("ok", "下载完成，重启后生效");
    } catch (reason) {
      setAction("error");
      setError(String(reason));
      notifyRef.current("err", `更新失败：${String(reason)}`);
    }
  }, [installInfo?.installKind, patchConfig, progress]);

  const restart = useCallback(async () => {
    try {
      await relaunch();
    } catch (reason) {
      notifyRef.current("err", `重启失败：${String(reason)}`);
    }
  }, []);

  const skipVersion = useCallback(async () => {
    const version = update?.version;
    if (!version) return;
    try {
      await patchConfig({ skippedVersion: version });
      setDialogOpen(false);
      setUpdate(null);
      notifyRef.current("ok", `已跳过 v${version}`);
    } catch (reason) {
      notifyRef.current("err", `保存跳过版本失败：${String(reason)}`);
    }
  }, [patchConfig, update?.version]);

  const clearSkippedVersion = useCallback(async () => {
    try {
      await patchConfig({ skippedVersion: "" });
      notifyRef.current("ok", "已取消跳过版本");
    } catch (reason) {
      notifyRef.current("err", `取消跳过失败：${String(reason)}`);
    }
  }, [patchConfig]);

  const manualDownload = useCallback(() => {
    // mac：清单里带了 dmg 直链就直接下，省掉在 Releases 里翻
    if (installInfo?.installKind === "macos" && macDmgUrlRef.current) {
      void api.openExternal(macDmgUrlRef.current);
      return;
    }
    const url = update
      ? installInfo?.installKind === "portable"
        ? portableDownloadUrl(update.version)
        : releasePageUrl()
      : releasePageUrl();
    void api.openExternal(url);
  }, [installInfo?.installKind, update]);

  const setAutoCheck = useCallback(
    async (enabled: boolean) => {
      try {
        await patchConfig({ autoCheck: enabled });
      } catch (reason) {
        notifyRef.current("err", `保存自动检查设置失败：${String(reason)}`);
      }
    },
    [patchConfig]
  );

  const setSource = useCallback(
    async (source: "auto" | "gitee" | "github") => {
      try {
        await patchConfig({ source });
      } catch (reason) {
        notifyRef.current("err", `保存更新源失败：${String(reason)}`);
      }
    },
    [patchConfig]
  );

  const openDialog = useCallback(() => {
    if (update) setDialogOpen(true);
  }, [update]);

  const closeDialog = useCallback(() => {
    if (action === "downloading" || action === "installing") return;
    setDialogOpen(false);
  }, [action]);

  const dismissMigration = useCallback(() => {
    if (migrationNotice) {
      try {
        localStorage.setItem(
          `checkinbox.update.migration.${currentVersion || "unknown"}`,
          "1"
        );
      } catch {
        // 忽略 localStorage 异常
      }
    }
    setMigrationNotice(null);
  }, [currentVersion, migrationNotice]);

  const dismissVersionJump = useCallback(() => {
    setVersionJump(null);
  }, []);

  return {
    currentVersion,
    installInfo,
    update,
    dialogOpen,
    checking,
    action,
    progress,
    error,
    migrationNotice,
    versionJump,
    checkNow,
    startUpdate,
    restart,
    skipVersion,
    clearSkippedVersion,
    manualDownload,
    setAutoCheck,
    setSource,
    openDialog,
    closeDialog,
    dismissMigration,
    dismissVersionJump,
    skippedVersion: config?.update?.skippedVersion ?? "",
    autoCheck: config?.update?.autoCheck !== false,
    updateSource: config?.update?.source ?? "auto",
    lastCheckAt: config?.update?.lastCheckAt ?? 0,
  };
}
