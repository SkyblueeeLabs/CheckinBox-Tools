import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import DashboardPanel from "../DashboardPanel";
import { buildGroups } from "../../lib/groups";
import { api } from "../../lib/api";
import type { AccountView, Overview } from "../../lib/types";

const DAY = 86_400_000;

function account(id: string, daysLeft: number, remaining: number): AccountView {
  const expireAtMs = Date.now() + daysLeft * DAY;
  return {
    account: { id, provider: "qoder", label: id, createdAt: 0, origin: "" },
    providerName: "Qoder CN",
    accent: "#6a5acd",
    status: null,
    quota: {
      totalGranted: remaining,
      totalConsumed: 0,
      totalRemaining: remaining,
      items: [
        {
          creditType: "free",
          granted: remaining,
          consumed: 0,
          remaining,
          grantedAtMs: 0,
          expireAtMs,
        },
      ],
      message: "",
    },
    isActive: false,
    isClientLogin: false,
    projectCount: 0,
    sessionCount: 0,
    isLow: false,
    alertThreshold: 200,
    trend: [],
    supportsClaim: true,
  };
}

const overview: Overview = {
  providers: [
    {
      id: "qoder",
      name: "Qoder CN",
      accent: "#6a5acd",
      docsUrl: "",
      supportsDiscovery: false,
      supportsOAuth: true,
      configured: true,
      hasClient: true,
      supportsClaim: true,
    },
  ],
  accounts: [account("晚到期", 5, 500), account("先到期", 1, 100)],
  todayPoints: 0,
  claimedCount: 0,
  totalCount: 2,
  schedulerEnabled: true,
  syncEnabled: true,
  agents: {},
  plans: {},
  dataDir: "C:\\data",
};

describe("DashboardPanel（7 天内到期）", () => {
  beforeEach(() => {
    window.localStorage.clear();
  });

  it("按紧迫度展示到期账号，支持点击头部收起/展开并记住状态", () => {
    const { unmount } = render(
      <DashboardPanel
        overview={overview}
        groups={buildGroups(overview)}
        visibility={{}}
        onOpenAgent={vi.fn()}
      />
    );

    const toggle = screen.getByRole("button", { name: /7 天内到期/ });
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    const rows = [...document.querySelectorAll(".dash-expiring-row")];
    expect(rows).toHaveLength(2);
    expect(rows[0].textContent).toContain("先到期");
    expect(rows[1].textContent).toContain("晚到期");

    // 点击收起：列表隐藏，仍保留汇总与展开提示
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(document.querySelectorAll(".dash-expiring-row")).toHaveLength(0);
    expect(toggle.textContent).toContain("展开");

    // 重新挂载仍保持收起状态
    unmount();
    render(
      <DashboardPanel
        overview={overview}
        groups={buildGroups(overview)}
        visibility={{}}
        onOpenAgent={vi.fn()}
      />
    );
    const toggleAgain = screen.getByRole("button", { name: /7 天内到期/ });
    expect(toggleAgain).toHaveAttribute("aria-expanded", "false");
    expect(document.querySelectorAll(".dash-expiring-row")).toHaveLength(0);

    // 再次点击恢复展开
    fireEvent.click(toggleAgain);
    expect(toggleAgain).toHaveAttribute("aria-expanded", "true");
    expect(document.querySelectorAll(".dash-expiring-row")).toHaveLength(2);
  });

  it("首页按三区分组，且默认展示所有平台（含仅查看额度）", () => {
    const withMiaoshou: Overview = {
      ...overview,
      providers: [
        ...overview.providers,
        {
          id: "zcode",
          name: "ZCode",
          accent: "#111",
          docsUrl: "",
          supportsDiscovery: true,
          supportsOAuth: false,
          configured: true,
          hasClient: true,
          supportsClaim: false,
          claimMode: "manual",
        },
        {
          id: "miaoshou",
          name: "妙手",
          accent: "#f60",
          docsUrl: "",
          supportsDiscovery: true,
          supportsOAuth: false,
          configured: true,
          hasClient: true,
          supportsClaim: false,
          claimMode: "none",
        },
      ],
      accounts: [
        ...overview.accounts,
        { ...account("z1", 5, 10), account: { id: "z1", provider: "zcode", label: "ZCode 账号", createdAt: 0, origin: "" } },
        { ...account("m1", 5, 10), account: { id: "m1", provider: "miaoshou", label: "妙手账号", createdAt: 0, origin: "" } },
      ],
    };
    render(
      <DashboardPanel
        overview={withMiaoshou}
        groups={buildGroups(withMiaoshou)}
        visibility={{}}
        onOpenAgent={vi.fn()}
      />
    );
    const titles = [...document.querySelectorAll(".dash-section-title")].map((n) => n.textContent);
    expect(titles).toEqual(["自动签到", "需手动领取", "仅查看额度", "网页福利"]);
    // 无每日福利的平台也上首页，状态如实写「仅查看额度」
    expect(screen.getAllByText("仅查看额度").length).toBeGreaterThan(0);
  });

  it("agent 卡片带官网角标：href 指向官方地址，点击走系统浏览器而非页面跳转", () => {
    const openExternal = vi.spyOn(api, "openExternal").mockResolvedValue(undefined);
    render(
      <DashboardPanel
        overview={overview}
        groups={buildGroups(overview)}
        visibility={{}}
        onOpenAgent={vi.fn()}
      />
    );
    const link = document.querySelector<HTMLAnchorElement>(".dash-agent-site")!;
    expect(link).not.toBeNull();
    expect(link.textContent).toContain("官网");
    expect(link.getAttribute("href")).toBe("https://qoder.com.cn");
    link.click();
    expect(openExternal).toHaveBeenCalledWith("https://qoder.com.cn");
    openExternal.mockRestore();
  });

  it("agent 卡片展示福利画像：每日数量 / 自动或手动 / 时间窗", () => {
    render(
      <DashboardPanel
        overview={overview}
        groups={buildGroups(overview)}
        visibility={{}}
        onOpenAgent={vi.fn()}
      />
    );

    // qoder 状态未加载（points=0）→ 只报节奏，不编数量
    const card = document.querySelector(".dash-agent")!;
    expect(card.querySelector(".welfare-amount")?.textContent).toBe("单账号每日福利");
    expect(card.querySelector(".welfare-mode")?.textContent).toBe("自动领取");
    expect(card.querySelector(".welfare-note")?.textContent).toBe(
      "10:00 后开放 · 06:00-08:00"
    );
    // 新注册限时 / 付费用户可领的规则也放在首页说明里
    expect(card.textContent).toContain("新注册用户限时领取");
    // 悬浮说明里有完整信息
    expect(card.querySelector(".dash-agent-welfare")?.getAttribute("title")).toContain(
      "数量未知"
    );
  });

  it("首页隐藏的平台：卡片与到期列表不显示，全局指标保持全量口径", () => {
    render(
      <DashboardPanel
        overview={overview}
        groups={buildGroups(overview)}
        visibility={{ qoder: { sidebar: true, home: false, launch: true } }}
        onOpenAgent={vi.fn()}
      />
    );
    expect(document.querySelector(".dash-agent:not(.web-perk-agent)")).toBeNull();
    expect(screen.queryByText("7 天内到期")).not.toBeInTheDocument();
    expect(screen.getByText(/所有平台已在首页隐藏/)).toBeInTheDocument();
    // 汇总仍含被隐藏平台（500+100=600），与顶栏口径一致
    expect(document.querySelectorAll(".dash-stat-value")[0].textContent).toBe("600");
  });

  it("包含 Token 平台（ZCode）时，通用积分与 Token 拆开展示", () => {
    const mixed: Overview = {
      ...overview,
      providers: [
        ...overview.providers,
        {
          id: "zcode",
          name: "ZCode",
          accent: "#111111",
          docsUrl: "",
          supportsDiscovery: false,
          supportsOAuth: false,
          configured: true,
          hasClient: true,
          supportsClaim: false,
        },
      ],
      accounts: [
        ...overview.accounts,
        {
          ...account("z1", 1, 300_000_000),
          account: { id: "z1", provider: "zcode", label: "ZCode账号", createdAt: 0, origin: "" },
          providerName: "ZCode",
          supportsClaim: false,
        },
      ],
    };
    render(
      <DashboardPanel
        overview={mixed}
        groups={buildGroups(mixed)}
        visibility={{}}
        onOpenAgent={vi.fn()}
      />
    );
    expect(screen.getByText("剩余通用积分")).toBeInTheDocument();
    expect(document.querySelectorAll(".dash-stat-value")[0].textContent).toBe("600");
    expect(screen.getByText("另 ZCode 3亿 Token")).toBeInTheDocument();
    expect(screen.getByText("不含 Token 额度")).toBeInTheDocument();
  });

  it("今日已签只统计应签账号：排除无每日福利、不可签与关闭自动签到的账号", () => {
    const view = (
      provider: string,
      id: string,
      state: "claimable" | "claimed" | "notAvailable",
      supportsClaim = true
    ): AccountView => ({
      ...account(id, 5, 10),
      account: { id, provider, label: id, createdAt: 0, origin: "" },
      providerName: provider,
      supportsClaim,
      status: { state, points: 0, streakDays: 0, message: "", bonusPoints: 0 },
    });
    const ov: Overview = {
      ...overview,
      providers: [
        { ...overview.providers[0], id: "workbuddy", name: "WorkBuddy", supportsClaim: true },
        { ...overview.providers[0], id: "qoder", name: "Qoder CN", supportsClaim: true },
        {
          ...overview.providers[0],
          id: "zcode",
          name: "ZCode",
          supportsClaim: false,
          claimMode: "manual",
        },
        {
          ...overview.providers[0],
          id: "miaoshou",
          name: "妙手",
          supportsClaim: false,
          claimMode: "none",
        },
      ],
      accounts: [
        view("workbuddy", "w1", "claimed"),
        view("workbuddy", "w2", "claimable"),
        view("qoder", "q1", "claimed"),
        view("zcode", "z1", "notAvailable", false),
        view("miaoshou", "m1", "claimed", false),
      ],
      agents: {
        qoder: {
          enabled: false,
          startMinute: 360,
          endMinute: 480,
          accountCount: 1,
          todayClaimed: 1,
          todayClaimable: 0,
          refreshIntervalMinutes: 10,
          switchable: false,
          chatSyncEnabled: true,
          chatSyncSupported: false,
        },
      },
    };
    render(
      <DashboardPanel
        overview={ov}
        groups={buildGroups(ov)}
        visibility={{}}
        onOpenAgent={vi.fn()}
      />
    );
    const values = [...document.querySelectorAll(".dash-stat-value")];
    expect(values[3].textContent).toBe("1 / 2");
    expect(values[3].getAttribute("title")).toContain(
      "无每日福利 1 · 今日不可签 1 · 已关自动签到 1"
    );
    expect(screen.getByText(/3 个未计入/)).toBeInTheDocument();
    expect(screen.getByText("自动签到已关闭")).toBeInTheDocument();
  });

  it("首页网页福利卡片复用 agent 卡片样式，点击走系统浏览器", () => {
    const openExternal = vi.spyOn(api, "openExternal").mockResolvedValue(undefined);
    render(
      <DashboardPanel
        overview={overview}
        groups={buildGroups(overview)}
        visibility={{}}
        onOpenAgent={vi.fn()}
      />
    );
    expect(screen.getByText("网页福利")).toBeInTheDocument();
    expect(screen.getByText("蚂蚁 MaaS")).toBeInTheDocument();
    expect(screen.getByText("AMD Token Factory")).toBeInTheDocument();
    expect(screen.getByText("蚂蚁数科（蚂蚁集团旗下）")).toBeInTheDocument();
    expect(screen.getByText("新用户注册送 1,000 Credits")).toBeInTheDocument();
    // 与 agent 卡片同一套结构：dash-agent-wrap + dash-agent + 官网角标
    expect(document.querySelectorAll(".web-perks-section .dash-agent-wrap")).toHaveLength(2);
    expect(document.querySelectorAll(".web-perks-section .dash-agent")).toHaveLength(2);
    const links = [
      ...document.querySelectorAll<HTMLAnchorElement>(".web-perks-section .dash-agent-site"),
    ];
    expect(links).toHaveLength(2);
    expect(links[0].getAttribute("href")).toBe("https://maas.antdigital.com/");
    links[0].click();
    expect(openExternal).toHaveBeenCalledWith("https://maas.antdigital.com/");
    openExternal.mockRestore();
  });
});
