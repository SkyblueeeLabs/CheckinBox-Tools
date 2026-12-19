import { useCallback, useEffect, useState } from "react";
import { api, formatMinute } from "../lib/api";
import type { LightweightSummary } from "../lib/types";

/** 轻量模式迷你状态窗：只展示关键信息与快捷操作，不加载完整应用。 */
export default function MiniPanel() {
  const [summary, setSummary] = useState<LightweightSummary | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      setSummary(await api.lightweightSummary());
      setError(null);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  useEffect(() => {
    void load();
    const timer = window.setInterval(() => void load(), 5000);
    return () => window.clearInterval(timer);
  }, [load]);

  const toggleScheduler = async () => {
    if (!summary || busy) return;
    setBusy(true);
    try {
      await api.setSchedulerEnabled(!summary.schedulerEnabled);
      await load();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const checkin = async () => {
    if (busy) return;
    setBusy(true);
    try {
      await api.checkinAll();
      await load();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const openMain = async () => {
    try {
      await api.openMainWindow();
    } catch (e) {
      setError(String(e));
    }
  };

  const closeMini = async () => {
    try {
      await api.closeMiniWindow();
    } catch (e) {
      setError(String(e));
    }
  };

  const nextPlan = summary
    ? summary.nextPlanMinute != null
      ? formatMinute(summary.nextPlanMinute)
      : summary.schedulerEnabled
        ? summary.accountCount > 0 && summary.todayClaimed >= summary.accountCount
          ? "已全部完成"
          : "待调度"
        : "未启用"
    : "--";

  return (
    <div className="mini-root">
      <header className="mini-head">
        <div className="mini-title">
          <strong>CheckinBox</strong>
          <span>轻量模式</span>
        </div>
        <span className={`mini-dot ${summary?.schedulerEnabled ? "on" : ""}`} aria-hidden="true" />
      </header>

      {error && <p className="mini-error">{error}</p>}
      {!summary ? (
        <p className="mini-loading">正在读取状态…</p>
      ) : (
        <>
          <div className="mini-stats">
            <button
              type="button"
              className={`mini-stat mini-toggle ${summary.schedulerEnabled ? "on" : "off"}`}
              onClick={() => void toggleScheduler()}
              disabled={busy}
              title="点击切换自动签到总闸"
            >
              <span className="mini-label">自动签到</span>
              <b>{summary.schedulerEnabled ? "已开启" : "已关闭"}</b>
            </button>
            <div className="mini-stat">
              <span className="mini-label">今日已签</span>
              <b>
                {summary.todayClaimed} / {summary.accountCount}
              </b>
            </div>
            <div className="mini-stat">
              <span className="mini-label">下次计划</span>
              <b>{nextPlan}</b>
            </div>
            <div className="mini-stat">
              <span className="mini-label">未读提醒</span>
              <b>{summary.unreadNotices}</b>
            </div>
          </div>

          <div className="mini-actions">
            <button
              type="button"
              className="mini-btn primary"
              onClick={() => void checkin()}
              disabled={busy}
            >
              {busy ? "处理中…" : "立即签到"}
            </button>
            <button type="button" className="mini-btn" onClick={() => void openMain()}>
              完整界面
            </button>
            <button
              type="button"
              className="mini-btn ghost"
              onClick={() => void closeMini()}
              title="收起回完全静默后台"
            >
              收起
            </button>
          </div>
        </>
      )}
    </div>
  );
}
