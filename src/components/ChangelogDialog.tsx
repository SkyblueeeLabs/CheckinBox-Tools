import { useEffect, useState } from "react";
import { CHANGELOG_ENTRIES } from "../lib/changelog";
import { ReleaseNotes } from "./UpdateDialog";

interface Props {
  currentVersion?: string;
  onClose: () => void;
  onOpenLink?: (url: string) => void;
}

function normalizeVersion(version: string): string {
  return version.trim().replace(/^v/i, "");
}

/** 更新日志弹窗：按版本列出每个版本更新了什么，当前版本展开，其余可折叠 */
export default function ChangelogDialog({ currentVersion, onClose, onOpenLink }: Props) {
  const entries = CHANGELOG_ENTRIES;
  const current = normalizeVersion(currentVersion ?? "");
  const [expanded, setExpanded] = useState<string | null>(
    entries[0]?.version ?? null
  );

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  return (
    <div className="modal-overlay update-overlay" role="presentation">
      <div
        className="modal changelog-modal"
        role="dialog"
        aria-modal="true"
        aria-label="更新日志"
        onClick={(event) => event.stopPropagation()}
      >
        <div className="modal-header">
          <h2>更新日志</h2>
          <button className="modal-close" onClick={onClose} aria-label="关闭">
            ×
          </button>
        </div>
        <div className="modal-body changelog-body">
          <p className="update-hint">
            {currentVersion ? `当前版本 v${normalizeVersion(currentVersion)} · ` : ""}
            共 {entries.length} 个版本，点击版本标题展开查看。
          </p>
          <div className="changelog-list">
            {entries.map((entry) => {
              const isCurrent = !!current && normalizeVersion(entry.version) === current;
              const isOpen = expanded === entry.version;
              return (
                <section
                  key={entry.version}
                  className={`changelog-entry ${isOpen ? "open" : ""}`}
                >
                  <button
                    type="button"
                    className="changelog-head"
                    aria-expanded={isOpen}
                    onClick={() => setExpanded(isOpen ? null : entry.version)}
                  >
                    <span className="changelog-chevron" aria-hidden="true">
                      ▸
                    </span>
                    <strong className="changelog-version">v{entry.version}</strong>
                    {isCurrent && <span className="changelog-current">当前版本</span>}
                    {entry.date && <span className="changelog-date">{entry.date}</span>}
                  </button>
                  {isOpen && (
                    <div className="changelog-content">
                      <ReleaseNotes notes={entry.notes} onOpenLink={onOpenLink} />
                    </div>
                  )}
                </section>
              );
            })}
          </div>
        </div>
        <div className="modal-footer">
          <button className="btn primary" onClick={onClose}>
            知道了
          </button>
        </div>
      </div>
    </div>
  );
}
