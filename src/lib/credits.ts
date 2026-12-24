import type { CreditGroup, CreditItem, Quota } from "./types";

/** 官方分组固定展示顺序（与后端 parse_summary 一致） */
export const CREDIT_GROUP_ORDER = ["plan_base", "plan_bonus", "benefit", "addon"] as const;

/** 分组 kind → 中文名（服务端没返回该组时用它兜底，如弹窗里的空组入口） */
export const CREDIT_GROUP_LABELS: Record<string, string> = {
  plan_base: "套餐基础积分",
  plan_bonus: "套餐赠送积分",
  benefit: "平台奖励积分",
  addon: "购买积分",
};

export function groupLabel(kind: string): string {
  return CREDIT_GROUP_LABELS[kind] ?? kind;
}

/**
 * 该分组是否有「总发放 / 已用」口径。
 *
 * 部分平台上游只返回当前可用余额，硬套「发放 = 剩余、已用 = 0」会误导：
 * - 妙手：余额接口只有 availableCredits，没有总量与消费流水；
 * - 千问办公：个人钱包各桶只有 balance，只有团队「成员积分」返回 used；
 * - 商汤小浣熊：只有每日积分能按当日发放推算已用，月度 / 奖励 / 充值桶只有余额。
 */
export function groupUsageKnown(providerId: string | undefined, group: CreditGroup): boolean {
  switch (providerId) {
    case "miaoshou":
      return false;
    case "qwenwork":
      return group.name === "成员积分";
    case "xiaohuanxiong":
      return group.name === "每日积分";
    default:
      return true;
  }
}

/** 整个额度是否有可信的「发放 / 已用」口径；混合分组里有任一未知就按未知展示。 */
export function quotaUsageKnown(providerId: string | undefined, quota: Quota): boolean {
  const groups = quota.creditGroups ?? [];
  if (groups.length > 0) return groups.every((g) => groupUsageKnown(providerId, g));
  return providerId !== "miaoshou" && providerId !== "qwenwork";
}

/** 单个批次的发放 / 已用是否可信（未知时界面显示「—」或隐藏对应列）。 */
export function itemUsageKnown(
  providerId: string | undefined,
  item: CreditItem,
  quota: Quota
): boolean {
  if (providerId === "miaoshou" || providerId === "qwenwork") return false;
  if (providerId === "xiaohuanxiong") {
    return (item.packageName ?? "").startsWith("每日");
  }
  const groups = quota.creditGroups ?? [];
  if (groups.length === 0) return true;
  const group = groups.find((g) => g.kind === item.creditType);
  return group ? groupUsageKnown(providerId, group) : true;
}

const DAY_MS = 86_400_000;

function matchesGroupKind(creditType: string, kind: string): boolean {
  if (creditType === kind) return true;
  if (kind === "addon" && creditType === "purchased") return true;
  if (kind === "benefit" && (creditType === "free" || creditType === "daily")) return true;
  return false;
}

/** benefit/addon 或豆包到期分组里是否有 3 天内到期的剩余批次（「包含即将到期的积分」标记） */
export function groupExpiring(items: CreditItem[], kind: string, now = Date.now()): boolean {
  if (kind !== "benefit" && kind !== "addon" && !kind.startsWith("doubao_")) return false;
  const limit = now + 3 * DAY_MS;
  return items.some(
    (i) =>
      matchesGroupKind(i.creditType, kind) &&
      i.remaining > 0 &&
      i.expireAtMs > now &&
      i.expireAtMs <= limit
  );
}

/** 批次表格的类别列：兼容各平台的旧取值与统一分组 kind */
export function creditTypeLabel(t: string): string {
  switch (t) {
    case "purchased":
    case "addon":
      return "购买";
    case "plan":
      return "套餐";
    case "plan_base":
      return "套餐基础";
    case "plan_bonus":
      return "套餐赠送";
    case "benefit":
      return "平台奖励";
    case "free":
    case "daily":
      return "签到";
    default:
      return t.startsWith("model_") ? "模型额度" : "其他";
  }
}