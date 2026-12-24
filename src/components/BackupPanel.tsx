import { useCallback, useEffect, useState } from "react";
import { api, fmtBytes, fmtDateTime } from "../lib/api";
import type { BackupRetentionConfig, ChatBackupEntry } from "../lib/types";

interface Props {
  /** provider id -> 显示名（来自 overview.providers） */
  providerNames: Record<string, string>;
  /** 每个 provider 的主题色，用于小圆点 */
  providerAccents: Record<string, string>;
  /** 历史备份自动保留策略（默认自动开启，保留 30 天） */
  retention?: BackupRetentionConfig;
  /** 保存保留策略并触发一次超期清理 */
  onRetentionChange?: (enabled: boolean, keepDays: number) => Promise<void> | void;
}

const DEFAULT_KEEP_DAYS = 30;

/**
 * 换号聊天记录备份管理（设置页「历史备份」tab）。
 *
 * 数据源是后端 `list_chat_backups`：只列 `chat_history\<平台>\_backups\<操作id>\`
 * 这些**换号前的现场备份**。账号归档（`<账号id>\payload`）是同步功能本身的数据源，
 * 不在这里列出、也不允许删除 —— 删了对应账号的历史就回不来了。
 *
 * 默认自动开启「只保留最近 30 天，超期自动删除」，应用启动、跨天和换号后自动清理；
 * 删除操作不可撤销，单条或手动批量清理前仍需用户确认。
 */
export default function BackupPanel({
  providerNames,
  providerAccents,
  retention,
  onRetentionChange,
}: Props) {
  const autoPruneEnabled = retention?.autoPruneEnabled ?? true;
  const savedKeepDays = retention?.keepDays ?? DEFAULT_KEEP_DAYS;

  const [entries, setEntries] = useState<ChatBackupEntry[]>([]);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [keepDaysInput, setKeepDaysInput] = useState(String(savedKeepDays));

  useEffect(() => {
    setKeepDaysInput(String(savedKeepDays));
  }, [savedKeepDays]);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      setEntries(await api.listChatBackups());
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const parsedDays = (() => {
    const n = Math.round(Number(keepDaysInput));
    if (!Number.isFinite(n) || n < 1) return null;
    return Math.min(3650, n);
  })();

  const isDaysDirty = parsedDays !== null && parsedDays !== savedKeepDays;

  const saveRetention = async (nextEnabled: boolean, nextDays: number) => {
    const days = Math.max(1, Math.min(3650, Math.round(nextDays)));
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      if (onRetentionChange) {
        await onRetentionChange(nextEnabled, days);
      } else {
        await api.setBackupRetention(nextEnabled, days);
      }
      setKeepDaysInput(String(days));
      if (nextEnabled) {
        setEntries(await api.listChatBackups());
        setNotice(`已开启自动清理：只保留最近 ${days} 天内的备份，超期自动删除`);
      } else {
        setNotice("已关闭自动清理超期备份");
      }
    } catch (e) {
      setError(`保存保留策略失败：${e}`);
    } finally {
      setBusy(false);
    }
  };

  const removeOne = async (entry: ChatBackupEntry) => {
    const name = providerNames[entry.provider] ?? entry.provider;
    const when = fmtDateTime(entry.createdAtMs);
    if (!window.confirm(`删除 ${name} 在 ${when} 的备份（${fmtBytes(entry.bytes)}）？\n删除后无法恢复。`)) {
      return;
    }
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      setEntries(await api.deleteChatBackup(entry.provider, entry.opId));
      setNotice("已删除该备份");
    } catch (e) {
      setError(`删除失败：${e}`);
    } finally {
      setBusy(false);
    }
  };

  const removeOld = async () => {
    const days = parsedDays ?? savedKeepDays;
    if (days < 1) return;
    const candidates = entries.filter(
      (e) => e.createdAtMs > 0 && e.createdAtMs < Date.now() - days * 24 * 3600 * 1000
    );
    if (candidates.length === 0) {
      setNotice(`没有早于 ${days} 天的备份`);
      return;
    }
    const bytes = candidates.reduce((sum, e) => sum + e.bytes, 0);
    if (
      !window.confirm(
        `将删除 ${candidates.length} 份早于 ${days} 天的备份（合计 ${fmtBytes(bytes)}），删除后无法恢复。继续？`
      )
    ) {
      return;
    }
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      setEntries(await api.deleteOldChatBackups(days));
      setNotice(`已清理 ${candidates.length} 份旧备份`);
    } catch (e) {
      setError(`清理失败：${e}`);
    } finally {
      setBusy(false);
    }
  };

  const totalBytes = entries.reduce((sum, e) => sum + e.bytes, 0);

  return (
    <div className="set-block backup-panel">
      <div className="backup-head">
        <div className="backup-head-main">
          <h3 className="backup-title">换号聊天记录备份</h3>
          <span className={`backup-status-pill ${autoPruneEnabled ? "is-on" : ""}`}>
            {autoPruneEnabled ? `自动保留 ${savedKeepDays} 天` : "自动清理已关闭"}
          </span>
        </div>
        <div className="backup-head-actions">
          <span className="backup-stats-pill num">
            共 <b>{entries.length}</b> 份 · <b>{fmtBytes(totalBytes)}</b>
          </span>
          <button
            type="button"
            className="btn small"
            onClick={() => void load()}
            disabled={loading || busy}
          >
            {loading ? "读取中…" : "刷新"}
          </button>
        </div>
      </div>

      <div className="backup-body">
        <div className="backup-policy-bar">
          <div className="backup-policy-toggle">
            <label className="switch">
              <input
                type="checkbox"
                aria-label="自动清理超期备份"
                checked={autoPruneEnabled}
                disabled={busy}
                onChange={(e) => void saveRetention(e.target.checked, parsedDays ?? savedKeepDays)}
              />
              <span className="backup-policy-title">自动清理超期备份</span>
            </label>
            <span className="backup-policy-desc">
              {autoPruneEnabled
                ? `默认只保留最近 ${savedKeepDays} 天内的备份，启动、跨天与换号后自动删除超期条目。`
                : "关闭后不会自动删除旧备份，需在此手动清理。"}
            </span>
          </div>

          <div className="backup-cleanup">
            <span className="sched-hint">保留最近</span>
            <input
              className="backup-days"
              aria-label="保留天数"
              type="number"
              min={1}
              max={3650}
              value={keepDaysInput}
              disabled={busy}
              onChange={(e) => setKeepDaysInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && parsedDays !== null && isDaysDirty) {
                  void saveRetention(autoPruneEnabled, parsedDays);
                }
              }}
            />
            <span className="sched-hint">天</span>
            {isDaysDirty && parsedDays !== null && (
              <button
                type="button"
                className="btn small primary"
                disabled={busy}
                onClick={() => void saveRetention(autoPruneEnabled, parsedDays)}
              >
                保存天数
              </button>
            )}
            <button
              type="button"
              className="btn small danger"
              onClick={() => void removeOld()}
              disabled={busy || loading || parsedDays === null}
            >
              批量清理
            </button>
          </div>
        </div>

        <p className="set-hint backup-hint">
          每次「切换客户端账号」并开启聊天记录同步时，会先把现场聊天数据完整备份到{" "}
          <code>chat_history\&lt;平台&gt;\_backups\&lt;操作id&gt;\</code>。
          <b> 账号归档不在列表中</b>——它是同步功能的数据源，不会被自动或手动清理。
        </p>

        {error && <p className="backup-msg err">{error}</p>}
        {notice && <p className="backup-msg ok">{notice}</p>}

        {loading ? (
          <div className="backup-empty">
            <p>正在读取备份…</p>
          </div>
        ) : entries.length === 0 ? (
          <div className="backup-empty">
            <p>还没有换号备份。开启「换号同步聊天记录」并切换一次客户端账号后，这里会出现备份。</p>
          </div>
        ) : (
          <div className="backup-table-wrap">
            <table className="set-table backup-table">
              <thead>
                <tr>
                  <th>平台</th>
                  <th>备份时间</th>
                  <th className="r">大小</th>
                  <th className="r">文件</th>
                  <th>内容</th>
                  <th className="r">操作</th>
                </tr>
              </thead>
              <tbody>
                {entries.map((e) => (
                  <tr key={`${e.provider}:${e.opId}`}>
                    <td>
                      <span className="backup-provider-cell">
                        <span
                          className="set-dot"
                          style={{ background: providerAccents[e.provider] ?? "#999" }}
                        />
                        <span>{providerNames[e.provider] ?? e.provider}</span>
                      </span>
                    </td>
                    <td className="backup-when">{fmtDateTime(e.createdAtMs)}</td>
                    <td className="r num">{fmtBytes(e.bytes)}</td>
                    <td className="r num">{e.files}</td>
                    <td className="backup-items" title={e.items.join("\n")}>
                      {e.items.length > 0 ? e.items.join("、") : "—"}
                    </td>
                    <td className="r">
                      <button
                        type="button"
                        className="btn small danger"
                        onClick={() => void removeOne(e)}
                        disabled={busy}
                      >
                        删除
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>
    </div>
  );
}
