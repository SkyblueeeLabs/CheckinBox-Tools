import type { CreditGroup, CreditItem } from "../lib/types";
import { fmtCredits, fmtDateTime, fmtPoints, fmtQuotaAmount, quotaLabels } from "../lib/api";
import { groupExpiring, groupUsageKnown } from "../lib/credits";

interface Props {
  groups: CreditGroup[];
  /** 有效批次（算「包含即将到期的积分」标记用） */
  items: CreditItem[];
  /** 平台 id：决定数字格式（如 ZCode Token 缩写、WorkBuddy 保留小数）与单位文案 */
  providerId?: string;
  /** 打开指定分组的资源包 */
  onGroup?: (kind: string) => void;
}

/**
 * 统一的积分 / 额度分组概览（套餐基础 / 套餐赠送 / 平台奖励 / 购买 / 模型分桶等）。
 * 数字与小卡片同口径，支持积分与 Token 两种单位。
 */
export default function CreditGroupsOverview({ groups, items, providerId, onGroup }: Props) {
  const now = Date.now();
  const labels = quotaLabels(providerId);
  const fmt = (n: number) => (providerId ? fmtQuotaAmount(n, providerId) : fmtCredits(n));
  const exact = (n: number) => (labels.unit === "Token" ? fmtPoints(n) : fmt(n));

  return (
    <div className="credit-groups">
      {groups.map((g) => {
        const usageKnown = groupUsageKnown(providerId, g);
        const remainPct = g.total > 0 ? Math.min(100, Math.floor((g.remaining / g.total) * 100)) : 0;
        const usedPct = g.total > 0 ? Math.min(100, (g.used / g.total) * 100) : 0;
        const expiring = groupExpiring(items, g.kind, now);
        return (
          <div className="credit-group" data-kind={g.kind} key={g.kind}>
            <div className="credit-group-line">
              <strong title={g.name}>{g.name}</strong>
              <span
                className="credit-group-remaining"
                title={`剩余 ${exact(g.remaining)} ${labels.unit}`}
              >
                {fmt(g.remaining)}
              </span>
            </div>
            {usageKnown ? (
              <>
                <div className="credit-group-line muted">
                  <span title={`已使用 ${exact(g.used)} / ${exact(g.total)} ${labels.unit}`}>
                    已使用 {fmt(g.used)}/{fmt(g.total)}
                  </span>
                  <span>剩余{remainPct}%</span>
                </div>
                <div className="credit-group-track" aria-hidden="true">
                  <span style={{ width: `${usedPct}%` }} />
                </div>
              </>
            ) : (
              <div className="credit-group-line muted">
                <span>平台仅提供可用余额</span>
              </div>
            )}
            {g.timeMs ? (
              <div className="credit-group-time muted">
                {g.usesExpiry ? "最近到期" : "下次刷新"} {fmtDateTime(g.timeMs)}
              </div>
            ) : null}
            {expiring && <span className="credit-group-expiry">包含即将到期的{labels.unit}</span>}
            {onGroup && (
              <button
                className="link credit-group-action"
                aria-label={`查看详情 · ${g.name}`}
                onClick={() => onGroup(g.kind)}
              >
                查看详情 ›
              </button>
            )}
          </div>
        );
      })}
    </div>
  );
}
