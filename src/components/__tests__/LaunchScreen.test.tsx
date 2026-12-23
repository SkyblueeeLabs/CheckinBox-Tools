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