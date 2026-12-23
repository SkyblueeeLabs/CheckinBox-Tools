import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { api } from "../lib/api";
import { agentIcon, iconNeedsPad } from "../lib/agentIcons";
import type { ClientPathStatus, ProviderView } from "../lib/types";

interface Props {
  provider: ProviderView;
  children: ReactNode;
  prompt?: string;
  continueLabel?: string;
  onContinue?: () => void;
  onPathChanged: (path: string | null) => void;
  onClose: () => void;
}

const SOURCE_LABELS = {
  manual: "手动指定",
  running: "自动检测 · 运行中",
  installed: "自动检测 · 已找到",
};

export default function AgentSettingsDialog({
  provider, children, prompt, continueLabel, onContinue, onPathChanged, onClose,
}: Props) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const suppressCloseRef = useRef(false);
  const titleId = useId();
  const [status, setStatus] = useState<ClientPathStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(true);
  const [scanned, setScanned] = useState(false);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    if (!dialog.open) dialog.showModal();
    const reset = window.setTimeout(() => { suppressCloseRef.current = false; }, 0);
    return () => {
      window.clearTimeout(reset);
      // dev 下 StrictMode 会先清理 effect 再重跑：这里的 close() 产生的 close 事件
      // 不能让 onClose 把父级弹窗状态清掉，否则设置弹窗会一打开就消失。
      suppressCloseRef.current = true;
      if (dialog.open) dialog.close();
    };
  }, []);

  useEffect(() => {
    let active = true;
    void api.getClientPath(provider.id).then((result) => {
      if (active) setStatus(result);
    }).catch((reason) => {
      if (active) setError(String(reason));
    }).finally(() => {
      if (active) setBusy(false);
    });
    return () => { active = false; };
  }, [provider.id]);

  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
    }
  };

  const savePath = async (path: string | null) => {
    const next = await api.setClientPath(provider.id, path);
    setStatus(next);
    setScanned(false);
    onPathChanged(next.path);
  };

  const path = status?.path ?? status?.configuredPath;
  const source = status?.source ? SOURCE_LABELS[status.source] : status?.configuredPath ? "手动指定 · 路径失效" : "自动检测";
  const sourceTone = status?.source === "running" || status?.source === "installed"
    ? "ok"
    : status?.source === "manual"
      ? "manual"
      : busy
        ? "muted"
        : "warn";
  const icon = agentIcon(provider.id);
  // 路径已正常检测到时，把高频的「自动化 / 换号」放前面；路径缺失需要引导定位时才置顶显示。
  const pathFirst = !busy && (!status?.path || !!prompt);
  const pathSection = (
    <section className="agent-settings-section">
      <div className="agent-settings-section-head">
        <h3>客户端路径</h3>
        <span className={`agent-settings-badge is-${sourceTone}`}>{source}</span>
      </div>
      <div className={`agent-client-path ${path ? "" : "is-empty"}`} title={path ?? undefined}>
        {path ?? (busy ? "正在检测本机安装路径…" : "未自动找到客户端，请手动选择程序")}
      </div>
      <div className="agent-settings-actions">
        <button className="btn small" type="button" disabled={busy} onClick={() => void run(async () => {
          const next = await api.getClientPath(provider.id, true);
          setStatus(next);
          onPathChanged(next.path);
          setScanned(true);
        })}>重新检测</button>
        <button className="btn small" type="button" disabled={busy} onClick={() => void run(async () => {
          const selected = await api.pickClientExe();
          if (selected) await savePath(selected);
        })}>选择程序</button>
        {status?.configuredPath && (
          <button className="btn small" type="button" disabled={busy} onClick={() => void run(() => savePath(null))}>恢复自动</button>
        )}
      </div>
      {scanned && status?.configuredPath && (
        <p className="agent-settings-note">{status.detectedPath ? `自动检测：${status.detectedPath}` : "自动检测未找到其他路径"}</p>
      )}
      {(error || status?.error || (!status?.path && prompt)) && (
        <p className="agent-settings-error" role="alert">{error || status?.error || prompt}</p>
      )}
    </section>
  );

  return (
    <dialog
      ref={dialogRef}
      className="agent-settings-dialog"
      style={{ ["--agent-accent" as string]: provider.accent }}
      aria-labelledby={titleId}
      onClose={() => {
        if (suppressCloseRef.current) return;
        onClose();
      }}
    >
      <header className="agent-settings-head">
        <div className="agent-settings-title">
          <span className="agent-settings-mark">
            {icon ? (
              <img
                src={icon}
                alt=""
                className={`mark-img ${iconNeedsPad(provider.id) ? "pad" : ""}`}
                draggable={false}
              />
            ) : (
              provider.name.slice(0, 1)
            )}
          </span>
          <h2 id={titleId}>{provider.name} 设置</h2>
        </div>
        <button
          className="drawer-close-btn agent-settings-close"
          type="button"
          aria-label="关闭设置"
          onClick={() => dialogRef.current?.close()}
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" aria-hidden="true">
            <path d="M18 6 6 18M6 6l12 12" />
          </svg>
        </button>
      </header>
      <div className="agent-settings-body">
        {pathFirst ? (
          <>
            {pathSection}
            {children}
          </>
        ) : (
          <>
            {children}
            {pathSection}
          </>
        )}
      </div>
      {onContinue && (
        <footer className="agent-settings-footer">
          <button className="btn small" type="button" onClick={() => dialogRef.current?.close()}>取消</button>
          <button className="btn small primary" type="button" disabled={busy || !status?.path} onClick={onContinue}>{continueLabel}</button>
        </footer>
      )}
    </dialog>
  );
}
