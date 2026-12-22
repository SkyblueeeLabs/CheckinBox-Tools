import type { AccountView, AgentGroup, ClaimMode, Overview } from "./types";

/** 每日福利获取方式；缺省按 supportsClaim 兜底（老数据 / 测试桩） */
export function claimModeOf(group: AgentGroup): ClaimMode {
  return group.provider.claimMode ?? (group.provider.supportsClaim ? "auto" : "manual");
}

export interface CheckinProgress {
  /** 已签账号数（只算参与统计的账号） */
  claimed: number;
  /** 今日应签账号数（排除无每日福利 / 明确不可签 / 自动签到已关闭） */
  total: number;
  pct: number;
  /** 未计入统计的账号总数及原因明细 */
  excluded: number;
  excludedNoDaily: number;
  excludedNotAvailable: number;
  excludedAutoOff: number;
}

type Eligibility = "eligible" | "noDaily" | "notAvailable" | "autoOff";

/**
 * 账号是否参与「今日已签」统计：
 * - 无每日福利（仅查看额度）不算；
 * - 状态明确为 notAvailable（今日不可签 / 无权益）不算；
 * - 自动签到平台被用户关闭自动签到后不算（手动领取平台不受该开关影响）。
 */
function eligibilityOf(group: AgentGroup, account: AccountView): Eligibility {
  const mode = claimModeOf(group);
  if (mode === "none") return "noDaily";
  if (account.status?.state === "notAvailable") return "notAvailable";
  if (mode === "auto" && !group.schedule.enabled) return "autoOff";
  return "eligible";
}

/** 某个平台分组里参与统计的账号：已签 / 应签 / 可签 */
export function groupCheckinStats(group: AgentGroup): {
  claimed: number;
  total: number;
  claimable: number;
} {
  const eligible = group.accounts.filter((a) => eligibilityOf(group, a) === "eligible");
  return {
    claimed: eligible.filter((a) => a.status?.state === "claimed").length,
    total: eligible.length,
    claimable: eligible.filter((a) => a.status?.state === "claimable").length,
  };
}

/**
 * 全局「今日已签」统计：分子分母使用同一批应签账号，
 * 不再把不能签到的账号和关闭自动签到的账号算进 9/12 里。
 */
export function checkinProgress(groups: AgentGroup[]): CheckinProgress {
  let claimed = 0;
  let total = 0;
  let excludedNoDaily = 0;
  let excludedNotAvailable = 0;
  let excludedAutoOff = 0;
  for (const group of groups) {
    for (const account of group.accounts) {
      const reason = eligibilityOf(group, account);
      if (reason === "noDaily") excludedNoDaily++;
      else if (reason === "notAvailable") excludedNotAvailable++;
      else if (reason === "autoOff") excludedAutoOff++;
      else {
        total++;
        if (account.status?.state === "claimed") claimed++;
      }
    }
  }
  const excluded = excludedNoDaily + excludedNotAvailable + excludedAutoOff;
  const pct = total > 0 ? Math.min(100, Math.round((claimed / total) * 100)) : 100;
  return {
    claimed,
    total,
    pct,
    excluded,
    excludedNoDaily,
    excludedNotAvailable,
    excludedAutoOff,
  };
}

/**
 * 账号在分组内的排序：客户端登录中的账号最靠前（它就是这个客户端的「现场」），
 * 其次是工具里的当前账号，然后按可签 → 已签 → 其他。
 * 同级保持原有顺序（稳定排序）。
 */
function accountWeight(a: AccountView): number {
  if (a.isClientLogin) return 0;
  if (a.isActive) return 1;
  const state = a.status?.state;
  if (state === "claimable") return 2;
  if (state === "claimed") return 3;
  return 4;
}

/** 把 overview 折成侧边栏/面板要用的分组 */
export function buildGroups(overview: Overview): AgentGroup[] {
  return overview.providers.map((provider) => {
    const accounts = [...overview.accounts.filter((a) => a.account.provider === provider.id)]
      .sort((x, y) => accountWeight(x) - accountWeight(y));
    return {
      provider,
      accounts,
      totalRemaining: accounts.reduce((s, a) => s + (a.quota?.totalRemaining ?? 0), 0),
      totalGranted: accounts.reduce((s, a) => s + (a.quota?.totalGranted ?? 0), 0),
      claimableCount: accounts.filter((a) => a.status?.state === "claimable").length,
      claimedToday: accounts.filter((a) => a.status?.state === "claimed").length,
      schedule: {
        ...(overview.agents[provider.id] ?? {
          enabled: true,
          startMinute: 6 * 60,
          endMinute: 8 * 60,
          accountCount: accounts.length,
          todayClaimed: 0,
          todayClaimable: 0,
          refreshIntervalMinutes: 10,
        }),
        alertThreshold: overview.accounts
          .find((a) => a.account.provider === provider.id)
          ?.alertThreshold,
        alertEnabled: overview.agents[provider.id]?.alertEnabled ?? true,
      },
    };
  });
}
