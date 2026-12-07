import { useEffect } from "react";
import { fmtDateTime } from "../lib/api";
import type { Notice } from "../lib/types";

interface Props {
  notices: Notice[] | null;
  error: string | null;
  marking: boolean;
  onMarkRead: () => void;
  onRetry: () => void;
  onClose: () => void;
  /** true = 锚定在顶栏铃铛下方 Popover；false = 居中/顶右浮层（如启动页期间由托盘唤起） */
  anchored?: boolean;
  onOpenSettings?: () => void;
}

export default function NotificationsDialog({
  notices,
  error,
  marking,
  onMarkRead,
  onRetry,
  onClose,
  anchored = false,
  onOpenSettings,
}: Props) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const unread = notices?.filter((notice) => !notice.read).length ?? 0;

  return (
    <div
      className={`notices-popover ${anchored ? "is-anchored" : "is-floating"}`}
      role="dialog"
      aria-labelledby="notices-title"
    >
      <header className="notices-header">
        <div>
          <h2 id="notices-title">应用内提醒</h2>
          <p>{unread > 0 ? `${unread} 条未读 · ` : ""}保留最近 100 条</p>
        </div>
        <div className="notices-actions">
          <button
            type="button"
            className="pop-link"
            onClick={onMarkRead}
            disabled={unread === 0 || marking}
          >
            {marking ? "正在标记…" : "全部标为已读"}
          </button>
          <button
            type="button"
            className="drawer-close-btn"
            onClick={onClose}
            aria-label="关闭"
            autoFocus
          >
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" aria-hidden="true">
              <path d="M18 6 6 18M6 6l12 12" />
            </svg>
          </button>
        </div>
      </header>

      <div className="notices-scroll">
        {error && (
          <div className="notices-empty" role="alert">
            <p>{error}</p>
            <button type="button" className="btn small" onClick={onRetry}>重试</button>
          </div>
        )}
        {!error && notices === null && (
          <p className="notices-empty" role="status">正在读取提醒…</p>
        )}
        {!error && notices?.length === 0 && (
          <p className="notices-empty">暂无提醒</p>
        )}
        {!!notices?.length && (
          <ul className="notices-list">
            {notices.map((notice) => (
              <li key={notice.id} className={`notice-row ${notice.kind}`}>
                <div className="notice-meta">
                  <strong>{notice.title}</strong>
                  {!notice.read && <span className="notice-unread">未读</span>}
                  <time dateTime={new Date(notice.createdAt).toISOString()}>
                    {fmtDateTime(notice.createdAt)}
                  </time>
                </div>
                <p>{notice.body}</p>
              </li>
            ))}
          </ul>
        )}
      </div>

      {onOpenSettings && (
        <footer className="notices-foot">
          <span />
          <button
            type="button"
            className="pop-link"
            onClick={() => {
              onClose();
              onOpenSettings();
            }}
          >
            提醒设置 ›
          </button>
        </footer>
      )}
    </div>
  );
}
