import { describe, expect, it } from "vitest";
import { buildGroups, checkinProgress, groupCheckinStats } from "../groups";
import type { AccountView, ClaimState, Overview, ProviderView } from "../types";

function provider(id: string): ProviderView {
  return {
    id,
    name: id,
    accent: "#000",
    docsUrl: "",
    supportsDiscovery: true,
    supportsOAuth: true,
    configured: true,
    hasClient: true,
    supportsClaim: true,
  };
}

function account(
  id: string,
  prov: string,
  over: Partial<AccountView> = {}
): AccountView {
  return {
    account: { id, provider: prov, label: id, createdAt: 0, origin: "" },
    providerName: prov,
    accent: "#000",
    status: null,
    quota: null,
    isActive: false,
    isClientLogin: false,
    projectCount: 0,
    sessionCount: 0,
    isLow: false,
    alertThreshold: 200,
    trend: [],
    supportsClaim: true,
    ...over,
  };
}

function overview(accounts: AccountView[], agents: Overview["agents"] = {}): Overview {
  const providerIds = [...new Set(accounts.map((a) => a.account.provider))];
  return {
    accounts,
    providers: providerIds.map(provider),
    todayPoints: 0,
    claimedCount: 0,
    totalCount: accounts.length,
    schedulerEnabled: true,
    syncEnabled: true,
    agents,
    plans: {},
    dataDir: "",
  };
}

describe("buildGroups", () => {
  it("按 provider 分组并聚合积分与签到计数", () => {
    const ov = overview([
      account("a1", "minimax", {
        quota: { totalGranted: 100, totalConsumed: 40, totalRemaining: 60, items: [], message: "" },
        status: { state: "claimable", points: 400, streakDays: 0, message: "", bonusPoints: 0 },
      }),
      account("a2", "minimax", {
        quota: { totalGranted: 50, totalConsumed: 50, totalRemaining: 0, items: [], message: "" },
        status: { state: "claimed", points: 0, streakDays: 0, message: "", bonusPoints: 0 },
      }),
      account("b1", "qoder", {
        quota: { totalGranted: 10, totalConsumed: 0, totalRemaining: 10, items: [], message: "" },
      }),
    ]);

    const groups = buildGroups(ov);
    expect(groups).toHaveLength(2);

    const minimax = groups.find((g) => g.provider.id === "minimax")!;
    expect(minimax.accounts).toHaveLength(2);
    expect(minimax.totalRemaining).toBe(60);
    expect(minimax.totalGranted).toBe(150);
    expect(minimax.claimableCount).toBe(1);
    expect(minimax.claimedToday).toBe(1);

    const qoder = groups.find((g) => g.provider.id === "qoder")!;
    expect(qoder.accounts).toHaveLength(1);
    expect(qoder.totalRemaining).toBe(10);
  });

  it("没有账号的 provider 也保留分组（空态引导添加账号）", () => {
    const ov = overview([account("a1", "minimax")], {});
    // 手动补一个没有账号的 provider
    ov.providers.push(provider("miaoshou"));
    const groups = buildGroups(ov);
    expect(groups).toHaveLength(2);
    expect(groups.find((g) => g.provider.id === "miaoshou")!.accounts).toHaveLength(0);
  });

  it("客户端登录中的账号排最前，然后是当前账号，再是可签/已签", () => {
    const ov = overview([
      account("plain", "minimax"),
      account("claimed", "minimax", {
        status: { state: "claimed", points: 0, streakDays: 0, message: "", bonusPoints: 0 },
      }),
      account("active", "minimax", { isActive: true }),
      account("client", "minimax", { isClientLogin: true }),
      account("claimable", "minimax", {
        status: { state: "claimable", points: 0, streakDays: 0, message: "", bonusPoints: 0 },
      }),
    ]);

    const order = buildGroups(ov)[0].accounts.map((a) => a.account.id);
    expect(order).toEqual(["client", "active", "claimable", "claimed", "plain"]);
  });

  it("agents 里没有配置的 provider 用默认调度值兜底", () => {
    const ov = overview([account("a1", "qoder")], {});
    const group = buildGroups(ov)[0];
    expect(group.schedule.enabled).toBe(true);
    expect(group.schedule.startMinute).toBe(6 * 60);
    expect(group.schedule.refreshIntervalMinutes).toBe(10);
  });

  it("预警阈值从该分组的第一个账号带过来", () => {
    const ov = overview([account("a1", "minimax", { alertThreshold: 888 })], {});
    expect(buildGroups(ov)[0].schedule.alertThreshold).toBe(888);
  });
});

function status(state: ClaimState): AccountView["status"] {
  return { state, points: 0, streakDays: 0, message: "", bonusPoints: 0 };
}

function agentEnabled(id: string, enabled: boolean): Overview["agents"] {
  return {
    [id]: {
      enabled,
      startMinute: 360,
      endMinute: 480,
      accountCount: 0,
      todayClaimed: 0,
      todayClaimable: 0,
      refreshIntervalMinutes: 10,
      switchable: false,
      chatSyncEnabled: true,
      chatSyncSupported: false,
    },
  };
}

describe("checkinProgress", () => {
  it("排除无每日福利、今日不可签和关闭自动签到的账号（分子分母同口径）", () => {
    const ov = overview(
      [
        account("w1", "workbuddy", { status: status("claimed") }),
        account("w2", "workbuddy", { status: status("claimable") }),
        // 关闭自动签到的平台：即使已签也不计入
        account("q1", "qoder", { status: status("claimed") }),
        // 手动领取平台明确不可签
        account("z1", "zcode", {
          supportsClaim: false,
          status: status("notAvailable"),
        }),
        // 无每日福利（仅查看额度）
        account("m1", "miaoshou", {
          supportsClaim: false,
          status: status("claimed"),
        }),
      ],
      agentEnabled("qoder", false)
    );
    const groups = buildGroups(ov);
    // 测试桩 provider 默认 supportsClaim=true，这里按平台能力修正
    for (const g of groups) {
      if (g.provider.id === "zcode") g.provider.claimMode = "manual";
      if (g.provider.id === "miaoshou") g.provider.claimMode = "none";
    }

    const p = checkinProgress(groups);
    expect(p).toMatchObject({
      claimed: 1,
      total: 2,
      pct: 50,
      excluded: 3,
      excludedNoDaily: 1,
      excludedNotAvailable: 1,
      excludedAutoOff: 1,
    });
  });

  it("手动领取平台不受自动签到开关影响；状态未加载仍算应签账号", () => {
    const ov = overview(
      [
        account("z1", "zcode", { supportsClaim: false, status: status("claimable") }),
        account("w1", "workbuddy", { status: null }),
      ],
      agentEnabled("zcode", false)
    );
    const groups = buildGroups(ov);
    for (const g of groups) {
      if (g.provider.id === "zcode") g.provider.claimMode = "manual";
    }
    const p = checkinProgress(groups);
    expect(p.claimed).toBe(0);
    expect(p.total).toBe(2);
    expect(p.excluded).toBe(0);
  });

  it("分组统计使用同一套资格判断", () => {
    const ov = overview([
      account("w1", "workbuddy", { status: status("claimed") }),
      account("w2", "workbuddy", { status: status("notAvailable") }),
      account("w3", "workbuddy", { status: status("claimable") }),
    ]);
    const group = buildGroups(ov)[0];
    expect(groupCheckinStats(group)).toEqual({ claimed: 1, total: 2, claimable: 1 });
  });
});
