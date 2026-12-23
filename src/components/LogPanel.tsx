import { useState } from "react";
import type { LogEntry } from "../lib/types";
import { maskId, setMasked, useMasked } from "../lib/mask";
import { agentIcon, iconNeedsPad } from "../lib/agentIcons";
import { fmtPoints } from "../lib/api";

interface Props {
  logs: LogEntry[];
  /** 当前选中的 agent id；`null` 表示「全部」 */
  providerId: string | null;
  /** 当前 agent 的展示名，用于标题 */
  providerName: string;
  /** provider id -> 展示名（「全部」视图里用） */
  providerNames: Record<string, string>;
  /** `provider:accountId` -> 当前名字：按 id 解析记录归属账号的现名 */
  accountNames: Record<string, string>;
  visible: boolean;
  onToggle: () => void;
  /** v0.3 右侧滑出抽屉模式（不传则保持独立折叠块，兼容单测与内联嵌入） */
  drawer?: boolean;
  /** 今日积分汇总（抽屉顶部展示） */
  todayPoints?: number;
  /** 抽屉底部快捷打开数据目录 */
  onOpenDataDir?: () => void;
}

const STATUS_TEXT: Record<string, string> = {
  success: "成功",
  already: "已签",
  travel: "派猫",
  switch: "切号",
  failed: "失败",
  skipped: "跳过",
};

/** 兼容 "YYYY-MM-DD HH:mm:ss" 与 ISO 时间戳，输出紧凑不换行的 MM-DD HH:mm:ss */
function formatLogTs(ts: string): string {
  const clean = ts.replace("T", " ").replace(/\.\d+Z?$/, "").replace(/Z$/, "");
  return clean.length > 5 ? clean.slice(5) : clean;
}

/** 打码开关的存储键（每个 agent 独立记忆，与账号小卡片共用）。「全部」视图用 __all__。 */
function maskKeyOf(providerId: string | null): string {
  return providerId ?? "__all__";
}

/**
 * 签到记录。
 *
 * 默认只显示**当前选中 agent** 的记录 —— 各平台的签到互不相关，
 * 混在一起看反而对不上号。切到「全部」才合并展示。
 *
 * 账号名是**写入时的快照**，同名账号分不清 —— 所以每行在名字下面带一个
 * 副名字（账号 id，记录里永远有），顶部有每个 agent 独立的「打码」开关：
 * 打码时只显示 `头2****尾2`，够区分、不泄露。账号小卡片共用这个开关。
 */
export default function LogPanel({
  logs,
  providerId,
  providerName,
  providerNames,
  accountNames,
  visible,
  onToggle,
  drawer = false,
  todayPoints = 0,
  onOpenDataDir,
}: Props) {
  const masked = useMasked(maskKeyOf(providerId));
  const [filter, setFilter] = useState<"all" | "ok" | "err">("all");

  const toggleMask = () => setMasked(maskKeyOf(providerId), !masked);

  const shown = providerId ? logs.filter((l) => l.provider === providerId) : logs;
  const okCount = shown.filter(
    (l) =>
      l.status === "success" ||
      l.status === "already" ||
      l.status === "travel" ||
      l.status === "switch"
  ).length;
  const errCount = shown.filter((l) => l.status === "failed").length;
  const drawerItems =
    filter === "ok"
      ? shown.filter(
          (l) =>
            l.status === "success" ||
            l.status === "already" ||
            l.status === "travel" ||
            l.status === "switch"
        )
      : filter === "err"
        ? shown.filter((l) => l.status === "failed")
        : shown;

  /**
   * 记录行的账号名：**按 id 解析当前名字**，解析不到（账号已移出池）才用
   * 写入时的快照。快照名字在账号改名/换人用旧名后会误导 —— 身份认 id。
   */
  const displayName = (log: LogEntry): { name: string; stale: boolean } => {
    const current = accountNames[`${log.provider}:${log.accountId}`];
    return current !== undefined ? { name: current, stale: false } : { name: log.label, stale: true };
  };

  if (drawer) {
    return (
      <section className="logs logs-in-drawer">
        <div className="drawer-head">
          <div className="drawer-head-title">
            <h3>签到记录</h3>
            <span className="logs-count">
              {providerId ? providerName : "全部 agent"} · 近 7 天 · {shown.length} 条
            </span>
          </div>
          <div className="drawer-head-actions">
            <label className="switch" title="账号 id 打码显示（头2****尾2），关闭可看全号">
              <input type="checkbox" checked={masked} onChange={toggleMask} />
              <span>打码</span>
            </label>
            <button
              type="button"
              className="drawer-close-btn"
              onClick={onToggle}
              aria-label="关闭签到记录"
              title="关闭（Esc）"
            >
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" aria-hidden="true">
                <path d="M18 6 6 18M6 6l12 12" />
              </svg>
            </button>
          </div>
        </div>

        <div className="drawer-filters">
          <div className="drawer-filter-pills" role="tablist" aria-label="记录筛选">
            <button
              type="button"
              role="tab"
              aria-selected={filter === "all"}
              className={`drawer-filter-pill ${filter === "all" ? "active" : ""}`}
              onClick={() => setFilter("all")}
            >
              全部 {shown.length}
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={filter === "ok"}
              className={`drawer-filter-pill ${filter === "ok" ? "active" : ""}`}
              onClick={() => setFilter("ok")}
            >
              成功 {okCount}
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={filter === "err"}
              className={`drawer-filter-pill ${filter === "err" ? "active" : ""}`}
              onClick={() => setFilter("err")}
            >
              失败 {errCount}
            </button>
          </div>
          {todayPoints > 0 && (
            <span className="drawer-today-pts num">今日 +{fmtPoints(todayPoints)}</span>
          )}
        </div>

        <div className="drawer-body">
          {drawerItems.length === 0 ? (
            <p className="logs-empty">
              {shown.length === 0
                ? providerId
                  ? `${providerName} 最近 7 天没有签到记录。`
                  : "还没有记录。"
                : "当前筛选条件下没有记录。"}
            </p>
          ) : (
            <div className="drawer-log-list">
              {drawerItems.map((log) => {
                const { name, stale } = displayName(log);
                const icon = agentIcon(log.provider);
                const pName = providerNames[log.provider] ?? log.provider;
                return (
                  <div key={log.id} className={`drawer-log-row ${log.status}`}>
                    <div className="drawer-log-top">
                      <div className="drawer-log-who">
                        <span className="drawer-log-icon" aria-hidden="true">
                          {icon ? (
                            <img
                              src={icon}
                              alt=""
                              className={iconNeedsPad(log.provider) ? "pad" : undefined}
                              draggable={false}
                            />
                          ) : (
                            pName.slice(0, 2).toUpperCase()
                          )}
                        </span>
                        {!providerId && (
                          <span className="drawer-log-provider">{pName}</span>
                        )}
                        <span
                          className={`log-name${stale ? " stale" : ""}`}
                          title={stale ? `${name}（记录时的名字，该账号已不在账号池）` : name}
                        >
                          {name}
                        </span>
                        <span className="log-sub" title={log.accountId}>
                          {masked ? maskId(log.accountId) : log.accountId}
                        </span>
                      </div>
                      <div className="drawer-log-right">
                        {log.points > 0 ? (
                          <span className="log-pts">+{log.points}</span>
                        ) : null}
                        <span className="log-tag">{STATUS_TEXT[log.status] ?? log.status}</span>
                      </div>
                    </div>
                    <div className="drawer-log-bottom">
                      <span className="drawer-log-msg" title={log.message}>{log.message}</span>
                      <span className="log-ts">{formatLogTs(log.timestamp)}</span>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>

        <div className="drawer-foot">
          <span>保留最近 7 天自动/手动记录</span>
          {onOpenDataDir && (
            <button type="button" className="pop-link" onClick={onOpenDataDir}>
              打开数据目录
            </button>
          )}
        </div>
      </section>
    );
  }

  return (
    <section className="logs">
      <div className="logs-head">
        <button className="logs-title" onClick={onToggle} aria-expanded={visible}>
          <h3>
            签到记录
            <span className="logs-count">
              {providerId ? providerName : "全部 agent"} · 近 7 天 · {shown.length} 条
            </span>
          </h3>
          <span className={`logs-caret ${visible ? "open" : ""}`}>▾</span>
        </button>
        <label className="switch" title="账号 id 打码显示（头2****尾2），关闭可看全号">
          <input type="checkbox" checked={masked} onChange={toggleMask} />
          <span>打码</span>
        </label>
      </div>

      {visible &&
        (shown.length === 0 ? (
          <p className="logs-empty">
            {providerId ? `${providerName} 最近 7 天没有签到记录。` : "还没有记录。"}
          </p>
        ) : (
          <div className={`logs-list ${providerId ? "single" : "all"}`}>
            {shown.map((log) => {
              const { name, stale } = displayName(log);
              return (
                <div key={log.id} className={`log-row ${log.status}`}>
                  <span className="log-ts">{formatLogTs(log.timestamp)}</span>
                  {!providerId && (
                    <span className="log-provider">
                      {providerNames[log.provider] ?? log.provider}
                    </span>
                  )}
                  <span className="log-label">
                    <span
                      className={`log-name${stale ? " stale" : ""}`}
                      title={stale ? `${name}（记录时的名字，该账号已不在账号池）` : name}
                    >
                      {name}
                    </span>
                    <span className="log-sub" title={log.accountId}>
                      {masked ? maskId(log.accountId) : log.accountId}
                    </span>
                  </span>
                  <span className="log-what">{log.message}</span>
                  <span className="log-tag">{STATUS_TEXT[log.status] ?? log.status}</span>
                  {log.points > 0 ? (
                    <span className="log-pts">+{log.points}</span>
                  ) : null}
                </div>
              );
            })}
          </div>
        ))}
    </section>
  );
}
