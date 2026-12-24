import { act, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import LaunchScreen from "../LaunchScreen";
import { setMotionEnabled } from "../../lib/theme";
import { clearUnboxedToday, setCoverRitualEnabled } from "../../lib/coverRitual";
import type { AccountView, AgentVisibility, Overview } from "../../lib/types";

function acct(provider: string, id: string): AccountView {
  return {
    account: { id, provider, label: id, createdAt: 0, origin: "" },
    providerName: provider,
    accent: "#0a84ff",
    status: { state: "claimed", points: 400, streakDays: 0, message: "", bonusPoints: 0 },
    quota: null,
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

function ov(): Overview {
  const ids = ["workbuddy", "minimax", "qoder"];
  return {
    providers: ids.map((id) => ({
      id, name: id, accent: "#24c06a", docsUrl: "",
      supportsDiscovery: true, supportsOAuth: false, configured: true,
      hasClient: true, supportsClaim: true,
    })),
    accounts: ids.map((id) => acct(id, `${id}-a`)),
    todayPoints: 1200,
    claimedCount: 3,
    totalCount: 3,
    schedulerEnabled: true,
    syncEnabled: true,
    agents: {},
    plans: {},
    dataDir: "",
  };
}

function props(
  over: Partial<Parameters<typeof LaunchScreen>[0]> = {}
): Parameters<typeof LaunchScreen>[0] {
  return {
    overview: null,
    loadError: null,
    busy: false,
    visibility: {} as Record<string, AgentVisibility>,
    onClaimAll: vi.fn(),
    onClaimProvider: vi.fn(),
    onOpenProvider: vi.fn(),
    onEnter: vi.fn(),
    onRetry: vi.fn(),
    ...over,
  };
}

describe("LaunchScreen 后台刷新不应重播入场", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    localStorage.clear();
    sessionStorage.clear();
    setMotionEnabled(true);
    setCoverRitualEnabled(true);
    clearUnboxedToday();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("overview 换新对象（数据相同）时蛋 DOM 不重挂载、is-intro 不复活", () => {
    const { container, rerender } = render(
      <LaunchScreen {...props({ overview: null, loadError: null, busy: false })} />
    );
    // 数据到达
    rerender(<LaunchScreen {...props({ overview: ov(), loadError: null, busy: false })} />);
    const launch = container.querySelector(".launch")!;
    expect(launch.classList.contains("is-intro")).toBe(true);
    const podsBefore = Array.from(container.querySelectorAll(".egg-pod.egg-slot"));
    expect(podsBefore.length).toBe(3);

    // 入场播完
    act(() => { vi.advanceTimersByTime(4000); });
    expect(launch.classList.contains("is-intro")).toBe(false);

    // 后台刷新：全新对象、相同数据
    rerender(<LaunchScreen {...props({ overview: ov(), loadError: null, busy: false })} />);
    const podsAfter = Array.from(container.querySelectorAll(".egg-pod.egg-slot"));
    expect(podsAfter.length).toBe(3);
    podsBefore.forEach((el, i) => expect(podsAfter[i]).toBe(el));
    expect(container.querySelector(".launch")!.classList.contains("is-intro")).toBe(false);
  });

  it("入场期间 overview 二次刷新（数据相同）蛋 DOM 也不重挂载", () => {
    const { container, rerender } = render(
      <LaunchScreen {...props({ overview: null, loadError: null, busy: false })} />
    );
    rerender(<LaunchScreen {...props({ overview: ov(), loadError: null, busy: false })} />);
    const podsBefore = Array.from(container.querySelectorAll(".egg-pod.egg-slot"));
    expect(podsBefore.length).toBe(3);

    act(() => { vi.advanceTimersByTime(1000); });
    rerender(<LaunchScreen {...props({ overview: ov(), loadError: null, busy: false })} />);
    const podsAfter = Array.from(container.querySelectorAll(".egg-pod.egg-slot"));
    podsBefore.forEach((el, i) => expect(podsAfter[i]).toBe(el));
  });

  it("骨架阶段不进入落位计时，真蛋落位 1.8s 后标记 drop-done", () => {
    const { container, rerender } = render(
      <LaunchScreen {...props({ overview: null, loadError: null, busy: false })} />
    );
    const launch = container.querySelector(".launch")!;
    expect(launch.classList.contains("drop-done")).toBe(false);
    const skeletons = Array.from(container.querySelectorAll(".egg-pod.egg-slot"));
    expect(skeletons.length).toBe(5);
    skeletons.forEach((el) => expect(el.classList.contains("is-loading")).toBe(true));

    // 骨架阶段停留超过 1.8s 也不应提前 drop-done（否则慢请求时真蛋没有入场动画）
    act(() => { vi.advanceTimersByTime(2500); });
    expect(launch.classList.contains("drop-done")).toBe(false);

    rerender(<LaunchScreen {...props({ overview: ov(), loadError: null, busy: false })} />);
    expect(launch.classList.contains("drop-done")).toBe(false);
    act(() => { vi.advanceTimersByTime(1799); });
    expect(launch.classList.contains("drop-done")).toBe(false);
    act(() => { vi.advanceTimersByTime(1); });
    expect(launch.classList.contains("drop-done")).toBe(true);

    act(() => { vi.advanceTimersByTime(2000); });
    expect(launch.classList.contains("drop-done")).toBe(true);
    expect(launch.classList.contains("is-intro")).toBe(false);
  });

  it("drop-done 后跨行重排（可见性变化）即使仍在 is-intro 内也不会重播落位", () => {
    const manyIds = Array.from({ length: 13 }, (_, i) => `p${i}`);
    const manyOv = (): Overview => ({
      ...ov(),
      providers: manyIds.map((id) => ({
        id, name: id, accent: "#24c06a", docsUrl: "",
        supportsDiscovery: true, supportsOAuth: false, configured: true,
        hasClient: true, supportsClaim: true,
      })),
      accounts: manyIds.map((id) => acct(id, `${id}-a`)),
    });
    const { container, rerender } = render(
      <LaunchScreen {...props({ overview: manyOv(), loadError: null, busy: false })} />
    );
    act(() => { vi.advanceTimersByTime(1800); });
    const launch = container.querySelector(".launch")!;
    expect(launch.classList.contains("drop-done")).toBe(true);
    expect(launch.classList.contains("is-intro")).toBe(true);

    // 隐藏后 7 个平台，蛋从双排变单排，跨行容器重挂载
    const visibility: Record<string, AgentVisibility> = {};
    manyIds.slice(6).forEach((id) => { visibility[id] = { home: true, sidebar: true, launch: false }; });
    rerender(
      <LaunchScreen {...props({ overview: manyOv(), visibility, loadError: null, busy: false })} />
    );
    expect(launch.classList.contains("drop-done")).toBe(true);
    expect(container.querySelectorAll(".egg-pod.egg-slot:not(.is-loading)").length).toBe(6);
  });
});