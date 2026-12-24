import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import LaunchScreen from "../LaunchScreen";
import { setMotionEnabled } from "../../lib/theme";
import { clearUnboxedToday, setCoverRitualEnabled } from "../../lib/coverRitual";
import type { AccountView, AgentVisibility, Overview } from "../../lib/types";

function acct(
  provider: string,
  id: string,
  state: "claimable" | "claimed" | "notAvailable"
): AccountView {
  return {
    account: { id, provider, label: id, createdAt: 0, origin: "" },
    providerName: provider,
    accent: "#0a84ff",
    status: { state, points: 400, streakDays: 0, message: "", bonusPoints: 0 },
    quota: null,
    isActive: false,
    isClientLogin: false,
    projectCount: 0,
    sessionCount: 0,
    isLow: false,
    alertThreshold: 200,
    trend: [],
    supportsClaim: provider !== "zcode",
  };
}

function ov(accounts: AccountView[]): Overview {
  return {
    providers: [
      {
        id: "workbuddy", name: "WorkBuddy", accent: "#24c06a", docsUrl: "",
        supportsDiscovery: true, supportsOAuth: false, configured: true,
        hasClient: true, supportsClaim: true,
      },
      {
        id: "zcode", name: "ZCode", accent: "#111111", docsUrl: "",
        supportsDiscovery: false, supportsOAuth: false, configured: true,
        hasClient: true, supportsClaim: false,
      },
      {
        id: "minimax", name: "MiniMax Code", accent: "#0a84ff", docsUrl: "",
        supportsDiscovery: false, supportsOAuth: true, configured: true,
        hasClient: true, supportsClaim: true,
      },
    ],
    accounts,
    todayPoints: 400,
    claimedCount: accounts.filter((a) => a.status?.state === "claimed").length,
    totalCount: accounts.length,
    schedulerEnabled: true,
    syncEnabled: true,
    agents: {},
    plans: {},
    dataDir: "",
  };
}

function props(over: Partial<Parameters<typeof LaunchScreen>[0]> = {}) {
  return {
    visibility: {} as Record<string, AgentVisibility>,
    onClaimAll: vi.fn(),
    onClaimProvider: vi.fn(),
    onOpenProvider: vi.fn(),
    onEnter: vi.fn(),
    onRetry: vi.fn(),
    ...over,
  };
}

describe("LaunchScreen（赛博鸡蛋孵化舱）", () => {
  beforeEach(() => {
    localStorage.clear();
    clearUnboxedToday();
    setCoverRitualEnabled(true);
    setMotionEnabled(false);
  });

  it("加载态：主题标题、骨架蛋与数蛋文案，可直接进入", () => {
    const p = props();
    render(<LaunchScreen overview={null} loadError={null} busy={false} {...p} />);
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe(
      "今日的赛博鸡蛋，领了嘛？"
    );
    expect(screen.getByText("正在数蛋…")).toBeInTheDocument();
    expect(document.querySelectorAll(".egg-pod.is-loading")).toHaveLength(5);
    fireEvent.click(screen.getByRole("button", { name: /进入 CheckinBox/ }));
    expect(p.onEnter).toHaveBeenCalledOnce();
  });

  it("蛋状态：可领=领按钮、需手动=去领取、已领=裂壳计数，统计条实时", () => {
    // ZCode 默认不上启动页，这里显式打开以覆盖三种蛋状态
    const p = props({
      visibility: { zcode: { sidebar: false, home: true, launch: true } },
    });
    render(
      <LaunchScreen
        overview={ov([
          acct("workbuddy", "w1", "claimable"),
          acct("minimax", "m1", "claimed"),
          acct("zcode", "z1", "claimable"),
        ])}
        loadError={null}
        busy={false}
        {...p}
      />
    );
    expect(screen.getByText("1 枚待领")).toBeInTheDocument();
    expect(screen.getByText("1 枚待领取")).toBeInTheDocument();
    expect(screen.getByText("已领 1/1")).toBeInTheDocument();
    expect(screen.getByText("/ 3 枚已领")).toBeInTheDocument();
    expect(screen.getByText("+400")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "领" }));
    expect(p.onClaimProvider).toHaveBeenCalledWith("workbuddy");
    fireEvent.click(screen.getByRole("button", { name: "去领取" }));
    expect(p.onOpenProvider).toHaveBeenCalledWith("zcode");
  });

  it("关闭敲蛋仪式时全部已领：主按钮禁用为「今日蛋已领完」，文案报满员", () => {
    setCoverRitualEnabled(false);
    const p = props();
    render(
      <LaunchScreen overview={ov([acct("workbuddy", "w1", "claimed")])} loadError={null} busy={false} {...p} />
    );
    expect(screen.getByRole("button", { name: "今日蛋已领完" })).toBeDisabled();
    expect(screen.getByText("领完了！今日孵化舱满员运转。")).toBeInTheDocument();
  });

  it("开启敲蛋仪式（默认）：已代领的蛋保留为待敲开，敲开后揭晓金银铜蛋且可纯视觉再敲一遍", () => {
    const p = props();
    render(
      <LaunchScreen overview={ov([acct("workbuddy", "w1", "claimed")])} loadError={null} busy={false} {...p} />
    );
    expect(document.querySelector(".egg-pod.is-unbox")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "敲开" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "一键敲开今日收获（1）" })).toBeEnabled();

    fireEvent.click(screen.getByRole("button", { name: "敲开" }));
    expect(p.onClaimProvider).not.toHaveBeenCalled();
    expect(p.onClaimAll).not.toHaveBeenCalled();

    // 敲开后进入已破壳态，显示金/银/铜蛋徽章与收获总结，并出现「再敲一遍」
    expect(document.querySelector(".egg-pod.is-done")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /^(金蛋|银蛋|铜蛋)$/ })).toBeInTheDocument();
    expect(screen.getByText(/领完了！今日孵化舱满员运转 · (金蛋|银蛋|铜蛋) 1/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "今日蛋已领完" })).toBeDisabled();

    // 点击「再敲一遍」只做视觉重置，不触发任何签到请求
    fireEvent.click(screen.getByRole("button", { name: "再敲一遍" }));
    expect(document.querySelector(".egg-pod.is-unbox")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "一键敲开今日收获（1）" })).toBeEnabled();
    expect(p.onClaimAll).not.toHaveBeenCalled();
  });

  it("今日无可领与无每日福利的蛋可敲开为空蛋壳，不计入金银铜战报且支持再敲一遍", () => {
    const base = ov([
      acct("workbuddy", "w1", "notAvailable"),
      acct("zcode", "z1", "claimable"),
      acct("minimax", "m1", "claimed"),
    ]);
    const overview: Overview = {
      ...base,
      providers: base.providers.map((pr) =>
        pr.id === "zcode" ? { ...pr, claimMode: "none" } : pr
      ),
    };
    const p = props({
      visibility: {
        zcode: { sidebar: false, home: true, launch: true },
        minimax: { sidebar: true, home: true, launch: false },
      },
    });
    render(<LaunchScreen overview={overview} loadError={null} busy={false} {...p} />);

    // 未敲前都是完整待敲蛋，标签保留真实福利状态
    expect(document.querySelectorAll(".egg-pod.is-unbox")).toHaveLength(2);
    expect(document.querySelector(".egg-pod.is-wait")).toBeNull();
    expect(document.querySelector(".egg-pod.is-none")).toBeNull();
    expect(screen.getByText("今日无可领")).toBeInTheDocument();
    expect(screen.getByText("无每日福利")).toBeInTheDocument();

    const [firstCrack] = screen.getAllByRole("button", { name: "敲开" });
    fireEvent.click(firstCrack);
    expect(document.querySelectorAll(".egg-pod.is-emptyShell")).toHaveLength(1);
    expect(document.querySelector(".egg-pod.is-emptyShell .egg-status")?.textContent).toBe("空蛋壳");
    expect(document.querySelector(".egg-float-pop.egg-pop-empty")?.textContent).toBe("空蛋壳");
    expect(p.onClaimProvider).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "敲开" }));
    expect(document.querySelectorAll(".egg-pod.is-emptyShell")).toHaveLength(2);
    const statusTexts = [...document.querySelectorAll(".egg-pod.is-emptyShell .egg-status")].map(
      (el) => el.textContent
    );
    expect(statusTexts).toEqual(["空蛋壳", "空蛋壳"]);

    // 纯空壳不计入金银铜收获统计；今日已敲记录持久化
    expect(screen.queryByRole("button", { name: /^(金蛋|银蛋|铜蛋)$/ })).toBeNull();
    const saved = JSON.parse(localStorage.getItem("checkinbox-cover-unboxed") || "{}");
    expect(saved.ids).toEqual(expect.arrayContaining(["workbuddy", "zcode"]));

    // 纯视觉再敲一遍可重置空壳蛋
    fireEvent.click(screen.getByRole("button", { name: "再敲一遍" }));
    expect(document.querySelectorAll(".egg-pod.is-unbox")).toHaveLength(2);
    expect(document.querySelector(".egg-pod.is-emptyShell")).toBeNull();
  });

  it("混合已领与无福利：空壳敲开不影响金蛋战报计数", () => {
    const base = ov([
      acct("workbuddy", "w1", "claimed"),
      acct("zcode", "z1", "notAvailable"),
    ]);
    const overview: Overview = {
      ...base,
      providers: base.providers.map((pr) =>
        pr.id === "zcode" ? { ...pr, claimMode: "none" } : pr
      ),
    };
    render(
      <LaunchScreen
        overview={overview}
        loadError={null}
        busy={false}
        {...props({
          visibility: { zcode: { sidebar: false, home: true, launch: true } },
        })}
      />
    );
    fireEvent.click(screen.getByRole("button", { name: /一键敲/ }));
    expect(document.querySelectorAll(".egg-pod.is-done")).toHaveLength(1);
    expect(document.querySelectorAll(".egg-pod.is-emptyShell")).toHaveLength(1);
    expect(document.querySelector(".launch-answer")?.textContent).toMatch(/· (金蛋|银蛋|铜蛋) 1/);
  });

  it("关闭敲蛋仪式时：今日无可领 / 无每日福利保持原状态与跳转行为", () => {
    setCoverRitualEnabled(false);
    const base = ov([
      acct("workbuddy", "w1", "notAvailable"),
      acct("zcode", "z1", "claimable"),
    ]);
    const overview: Overview = {
      ...base,
      providers: base.providers.map((pr) =>
        pr.id === "zcode" ? { ...pr, claimMode: "none" } : pr
      ),
    };
    const p = props({
      visibility: { zcode: { sidebar: false, home: true, launch: true } },
    });
    render(<LaunchScreen overview={overview} loadError={null} busy={false} {...p} />);
    expect(document.querySelector(".egg-pod.is-wait")).toBeInTheDocument();
    expect(document.querySelector(".egg-pod.is-none")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "敲开" })).toBeNull();
    fireEvent.click(document.querySelector(".egg-pod.is-none .egg-visual")!);
    expect(p.onOpenProvider).toHaveBeenCalledWith("zcode");
  });

  it("ZCode / Qoder CN 真的领到后显示正常已领金/银/铜蛋，不被空壳覆盖", () => {
    const base = ov([
      acct("workbuddy", "w1", "claimed"),
      acct("zcode", "z1", "notAvailable"),
    ]);
    // 极端场景：ZCode 被放进「无每日福利」分区，且此前作为空壳敲开过（已写入今日已敲记录）
    const zcodeOverview: Overview = {
      ...base,
      providers: [
        ...base.providers.map((pr) =>
          pr.id === "zcode"
            ? { ...pr, claimMode: "none" as const, supportsClaim: false }
            : pr.id === "workbuddy"
              ? { ...pr, supportsClaim: false }
              : pr
        ),
      ],
    };
    const p = props({
      visibility: { zcode: { sidebar: false, home: true, launch: true } },
    });
    const { rerender } = render(
      <LaunchScreen overview={zcodeOverview} loadError={null} busy={false} {...p} />
    );
    // 先把 ZCode 当空壳敲开，再把 WorkBuddy 敲开避免干扰
    fireEvent.click(screen.getAllByRole("button", { name: "敲开" })[0]);
    fireEvent.click(screen.getByRole("button", { name: "敲开" }));
    expect(document.querySelectorAll(".egg-pod.is-emptyShell")).toHaveLength(1);

    // ZCode 真领到套餐（status 变为 claimed），即使已在今日空壳已敲名单里，也显示正常已领裂壳蛋与品质徽章
    const claimedZcode: Overview = {
      ...zcodeOverview,
      accounts: [
        acct("workbuddy", "w1", "claimed"),
        { ...acct("zcode", "z1", "claimed"), status: { ...acct("zcode", "z1", "claimed").status!, points: 0 } },
      ],
    };
    rerender(<LaunchScreen overview={claimedZcode} loadError={null} busy={false} {...p} />);
    expect(document.querySelectorAll(".egg-pod.is-emptyShell")).toHaveLength(0);
    expect(document.querySelectorAll(".egg-pod.is-done")).toHaveLength(2);
    expect(screen.getAllByRole("button", { name: /^(金蛋|银蛋|铜蛋)$/ })).toHaveLength(2);

    // 未提前敲过的 Qoder CN：从「今日无可领」变为真领到后，仍是可敲开的已领盲盒而非空壳
    const qoderPid = "qoder";
    const qoderBase: Overview = {
      ...base,
      providers: [
        {
          id: qoderPid, name: "Qoder CN", accent: "#24c06a", docsUrl: "",
          supportsDiscovery: true, supportsOAuth: false, configured: true,
          hasClient: true, supportsClaim: true, claimMode: "auto",
        },
      ],
      accounts: [{ ...acct(qoderPid, "q1", "notAvailable"), providerName: "Qoder CN" }],
    };
    const { rerender: rerenderQoder } = render(
      <LaunchScreen overview={qoderBase} loadError={null} busy={false} {...props()} />
    );
    expect(document.querySelector(".egg-pod.is-unbox")).toBeInTheDocument();
    const qoderClaimed: Overview = {
      ...qoderBase,
      accounts: [{ ...acct(qoderPid, "q1", "claimed"), providerName: "Qoder CN" }],
    };
    rerenderQoder(<LaunchScreen overview={qoderClaimed} loadError={null} busy={false} {...props()} />);
    expect(document.querySelector(".egg-pod.is-emptyShell")).toBeNull();
    expect(document.querySelector(".egg-pod.is-unbox, .egg-pod.is-done")).not.toBeNull();
  });

  it("手动领取平台：有福利没领点蛋提示「还没领哦」并跳平台；漏领敲开显示「漏领 · 空壳」与去领取入口", () => {
    const base = ov([
      acct("workbuddy", "w1", "notAvailable"),
      acct("zcode", "z1", "claimable"),
    ]);
    const overview: Overview = {
      ...base,
      providers: base.providers.map((pr) =>
        pr.id === "workbuddy" ? { ...pr, claimMode: "manual" as const, supportsClaim: false } : pr
      ),
    };
    const p = props({
      visibility: { zcode: { sidebar: false, home: true, launch: true } },
    });
    const { rerender } = render(
      <LaunchScreen overview={overview} loadError={null} busy={false} {...p} />
    );

    // ZCode（manual）有可领未领：不变成空壳候选，点蛋轻敲提示并跳平台领取，不写入已敲记录
    const manualPod = document.querySelector(".egg-pod.is-manual")!;
    expect(manualPod.textContent).toContain("1 枚待领取");
    fireEvent.click(manualPod.querySelector(".egg-visual")!);
    expect(document.querySelector(".egg-pod.is-manual .egg-float-pop")?.textContent).toBe("还没领哦");
    expect(p.onOpenProvider).toHaveBeenCalledWith("zcode");
    expect(document.querySelector(".egg-pod.is-manual")).not.toBeNull();

    // 同平台变为漏领（无可领且未领）：可敲开为「漏领 · 空壳」并给「去领取」入口
    const missedOverview: Overview = {
      ...overview,
      accounts: [
        acct("workbuddy", "w1", "notAvailable"),
        { ...acct("zcode", "z1", "notAvailable") },
      ],
    };
    rerender(<LaunchScreen overview={missedOverview} loadError={null} busy={false} {...p} />);
    expect(document.querySelectorAll(".egg-pod.is-unbox")).toHaveLength(2);
    expect(screen.getAllByText("今日未领")).toHaveLength(2);
    fireEvent.click(screen.getAllByRole("button", { name: "敲开" })[0]);
    expect(document.querySelectorAll(".egg-pod.is-emptyShell")).toHaveLength(1);
    expect(document.querySelector(".egg-pod.is-emptyShell .egg-status")?.textContent).toBe("漏领 · 空壳");
    const missedGoBtn = document.querySelector(".egg-pod.is-emptyShell .egg-action-slot button")!;
    expect(missedGoBtn.textContent).toBe("去领取");
    fireEvent.click(missedGoBtn);
    expect(p.onOpenProvider).toHaveBeenCalledTimes(2);
  });

  it("有可领蛋：一键领蛋回调；孵化中禁用并摇蛋", () => {
    const p = props();
    const overview = ov([acct("workbuddy", "w1", "claimable")]);
    const { rerender } = render(
      <LaunchScreen overview={overview} loadError={null} busy={false} {...p} />
    );
    fireEvent.click(screen.getByRole("button", { name: "一键领蛋（1）" }));
    expect(p.onClaimAll).toHaveBeenCalledOnce();

    rerender(<LaunchScreen overview={overview} loadError={null} busy={true} {...p} />);
    expect(screen.getByRole("button", { name: "孵化中…" })).toBeDisabled();
    expect(document.querySelector(".egg-pod.is-hatching")).toBeInTheDocument();
  });

  it("加载失败：重试回调；Esc 直接进入", () => {
    const p = props();
    render(<LaunchScreen overview={null} loadError="网络断开" busy={false} {...p} />);
    expect(screen.getByRole("alert")).toHaveTextContent("账号与积分加载失败");
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    expect(p.onRetry).toHaveBeenCalledOnce();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(p.onEnter).toHaveBeenCalledOnce();
  });

  it("launch 隐藏的平台：蛋不上封面，统计保持全量口径", () => {
    const p = props({
      visibility: { zcode: { sidebar: true, home: true, launch: false } },
    });
    render(
      <LaunchScreen
        overview={ov([
          acct("workbuddy", "w1", "claimable"),
          acct("minimax", "m1", "claimed"),
          acct("zcode", "z1", "claimable"),
        ])}
        loadError={null}
        busy={false}
        {...p}
      />
    );
    expect(screen.queryByText("1 枚待领取")).not.toBeInTheDocument();
    expect(screen.getByText("1 枚待领")).toBeInTheDocument();
    expect(screen.getByText("/ 3 枚已领")).toBeInTheDocument();
    expect(document.querySelectorAll(".egg-pod")).toHaveLength(2);
  });

  it("全部 launch 隐藏：封面空态提示，无蛋舱", () => {
    const hide = { sidebar: true, home: true, launch: false };
    const p = props({
      visibility: { workbuddy: hide, minimax: hide, zcode: hide },
    });
    render(
      <LaunchScreen overview={ov([acct("workbuddy", "w1", "claimed")])} loadError={null} busy={false} {...p} />
    );
    expect(screen.getByText(/所有平台的蛋已在封面隐藏/)).toBeInTheDocument();
    expect(document.querySelectorAll(".egg-pod")).toHaveLength(0);
  });

  it("浮层模式：返回按钮与 Esc 回原页面，不显示进入按钮", () => {
    const onBack = vi.fn();
    const p = props({ onBack });
    render(
      <LaunchScreen overview={ov([acct("workbuddy", "w1", "claimed")])} loadError={null} busy={false} {...p} />
    );
    expect(screen.queryByRole("button", { name: /进入 CheckinBox/ })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /返回原页面/ }));
    expect(onBack).toHaveBeenCalledOnce();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onBack).toHaveBeenCalledTimes(2);
  });

  it("13 个平台按双排紧凑蛋托（7 + 6）排布，不拆成 3 排挤压上下文字", () => {
    const providers = Array.from({ length: 13 }, (_, i) => ({
      id: `p${i + 1}`,
      name: `平台 ${i + 1}`,
      accent: "#0a84ff",
      docsUrl: "",
      supportsDiscovery: true,
      supportsOAuth: false,
      configured: true,
      hasClient: true,
      supportsClaim: true,
    }));
    const many: Overview = {
      ...ov([]),
      providers,
      accounts: providers.map((pr) => acct(pr.id, `${pr.id}-a1`, "claimable")),
    };
    render(<LaunchScreen overview={many} loadError={null} busy={false} {...props()} />);
    const trays = [...document.querySelectorAll(".egg-tray")];
    expect(trays).toHaveLength(2);
    expect(trays[0].querySelectorAll(".egg-pod")).toHaveLength(7);
    expect(trays[1].querySelectorAll(".egg-pod")).toHaveLength(6);
    expect(document.querySelector(".launch-inner")).toHaveClass("is-compact");
  });
});