import type { ReactNode } from "react";
import { api } from "../lib/api";
import { updateInstallKindLabel } from "../lib/update";

export interface AvailableUpdate {
  version: string;
  currentVersion: string;
  notes: string;
  date?: string;
}

export type UpdateActionState =
  | "available"
  | "downloading"
  | "installing"
  | "ready"
  | "error";

interface Props {
  open: boolean;
  update: AvailableUpdate | null;
  installKind: "nsis" | "msi" | "portable" | "macos" | null;
  action: UpdateActionState;
  progress: number;
  error?: string;
  onClose: () => void;
  onUpdate: () => void;
  onSkip: () => void;
  onRestart: () => void;
  onManualDownload: () => void;
  /** 打开更新说明里的链接（默认走系统浏览器） */
  onOpenLink?: (url: string) => void;
}

/**
 * 行内 Markdown：**加粗**、[文字](链接)、`行内代码`。
 * 更新说明里常带 PR / issue / 贡献者链接，渲染成可点击项让用户能直接跳转参与。
 */
function renderInline(
  value: string,
  openLink: (url: string) => void,
  keyPrefix: string
): ReactNode[] {
  const pattern = /\*\*(.+?)\*\*|\[([^\]]+)\]\((https?:\/\/[^)\s]+)\)|`([^`]+)`/g;
  const nodes: ReactNode[] = [];
  let last = 0;
  let seq = 0;
  let match: RegExpExecArray | null;
  while ((match = pattern.exec(value)) !== null) {
    if (match.index > last) nodes.push(value.slice(last, match.index));
    const key = `${keyPrefix}-${seq++}`;
    if (match[1] !== undefined) {
      nodes.push(<strong key={key}>{match[1]}</strong>);
    } else if (match[2] !== undefined && match[3] !== undefined) {
      const url = match[3];
      nodes.push(
        <a
          key={key}
          className="update-note-link"
          href={url}
          target="_blank"
          rel="noreferrer"
          title={url}
          onClick={(event) => {
            event.preventDefault();
            openLink(url);
          }}
        >
          {match[2]}
        </a>
      );
    } else if (match[4] !== undefined) {
      nodes.push(<code key={key}>{match[4]}</code>);
    }
    last = pattern.lastIndex;
  }
  if (last < value.length) nodes.push(value.slice(last));
  return nodes;
}

export function ReleaseNotes({
  notes,
  onOpenLink,
}: {
  notes: string;
  onOpenLink?: (url: string) => void;
}) {
  const text = notes.trim();
  if (!text) {
    return <p className="update-notes-empty">本次更新没有提供说明。</p>;
  }

  const openLink =
    onOpenLink ??
    ((url: string) => {
      void api.openExternal(url).catch(() => {});
    });
  const lines = text.split(/\r?\n/);
  const elements: ReactNode[] = [];
  let list: ReactNode[] = [];
  let quote: ReactNode[] = [];
  const flushList = () => {
    if (list.length === 0) return;
    elements.push(<ul key={`list-${elements.length}`}>{list}</ul>);
    list = [];
  };
  const flushQuote = () => {
    if (quote.length === 0) return;
    elements.push(
      <blockquote key={`quote-${elements.length}`} className="update-note-quote">
        {quote}
      </blockquote>
    );
    quote = [];
  };

  for (const raw of lines) {
    const line = raw.trim();
    if (!line) {
      flushList();
      flushQuote();
      continue;
    }
    const indent = raw.length - raw.trimStart().length;
    if (line.startsWith(">")) {
      flushList();
      const content = line.slice(1).trim();
      if (content) {
        quote.push(
          <p key={`q-${elements.length}-${quote.length}`}>
            {renderInline(content, openLink, `q-${elements.length}-${quote.length}`)}
          </p>
        );
      }
    } else if (line.startsWith("### ")) {
      flushList();
      flushQuote();
      elements.push(<h4 key={`h4-${elements.length}`}>{line.slice(4)}</h4>);
    } else if (line.startsWith("## ")) {
      flushList();
      flushQuote();
      elements.push(<h3 key={`h3-${elements.length}`}>{line.slice(3)}</h3>);
    } else if (line.startsWith("- ")) {
      flushQuote();
      list.push(
        <li
          key={`li-${elements.length}-${list.length}`}
          className={indent >= 2 ? "nested" : undefined}
        >
          {renderInline(line.slice(2), openLink, `li-${elements.length}-${list.length}`)}
        </li>
      );
    } else {
      flushList();
      flushQuote();
      elements.push(
        <p key={`p-${elements.length}`}>
          {renderInline(line, openLink, `p-${elements.length}`)}
        </p>
      );
    }
  }
  flushList();
  flushQuote();

  return <div className="update-notes">{elements}</div>;
}

export default function UpdateDialog({
  open,
  update,
  installKind,
  action,
  progress,
  error,
  onClose,
  onUpdate,
  onSkip,
  onRestart,
  onManualDownload,
  onOpenLink,
}: Props) {
  if (!open || !update) return null;

  const autoInstallable = installKind === "nsis" || installKind === "macos";
  const installing = action === "downloading" || action === "installing";
  const ready = action === "ready";
  const failed = action === "error";
  const clamped = Math.max(0, Math.min(100, Math.round(progress)));

  return (
    <div className="modal-overlay update-overlay" role="presentation">
      <div
        className="modal update-modal"
        role="dialog"
        aria-modal="true"
        aria-label="软件更新"
        onClick={(event) => event.stopPropagation()}
      >
        <div className="modal-header">
          <h2>软件更新</h2>
          <button
            className="modal-close"
            onClick={onClose}
            aria-label="关闭"
            disabled={installing}
          >
            ×
          </button>
        </div>

        <div className="modal-body update-body">
          <div className="update-version-line">
            <span className="update-version">v{update.version}</span>
            <span className="update-current">当前 v{update.currentVersion}</span>
            {update.date && <span className="update-date">{update.date}</span>}
          </div>

          {!autoInstallable && (
            <p className="update-hint">
              {`当前是 ${updateInstallKindLabel(
                installKind ?? "portable"
              )}，不支持应用内更新。可以下载新版手动替换；账号和配置不会丢。`}
            </p>
          )}

          {installing && (
            <div className="update-progress">
              <div className="update-progress-track">
                <div className="update-progress-fill" style={{ width: `${clamped}%` }} />
              </div>
              <span>
                {action === "installing" ? "正在安装…" : "正在下载…"} {clamped}%
              </span>
            </div>
          )}

          {ready && (
            <p className="update-hint update-ready">下载完成，重启后生效。</p>
          )}

          {failed && (
            <div className="update-error">
              <p>{error || "自动更新失败，可以手动下载新版。"}</p>
              <button className="btn small" onClick={onManualDownload}>
                手动下载
              </button>
            </div>
          )}

          <section className="update-notes-block">
            <h3>更新内容</h3>
            <ReleaseNotes notes={update.notes} onOpenLink={onOpenLink} />
          </section>
        </div>

        <div className="modal-footer update-actions">
          <button className="btn" onClick={onClose} disabled={installing}>
            稍后
          </button>
          {action === "available" && (
            <button className="btn" onClick={onSkip} disabled={installing}>
              跳过此版本
            </button>
          )}
          {ready ? (
            <button className="btn primary" onClick={onRestart}>
              重启
            </button>
          ) : autoInstallable ? (
            <button className="btn primary" onClick={onUpdate} disabled={installing}>
              {installing
                ? action === "installing"
                  ? "安装中…"
                  : "下载中…"
                : failed
                  ? "重试"
                  : "立即更新"}
            </button>
          ) : (
            <button className="btn primary" onClick={onManualDownload}>
              下载新版
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
