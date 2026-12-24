import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { act, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "../App";
import type { AccountView, AppConfig, Overview } from "../lib/types";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));

const IDS = ["workbuddy", "minimax", "qoder", "trae", "doubao", "codearts", "lingxi"];

function makeOverview(state: "claimable" | "claimed"): Overview {
  const accounts: AccountView[] = IDS.map((id) => ({
    account: { id: `${id}-a`, provider: id, label: id, createdAt: 0, origin: "" },
    providerName: id,
    accent: "#0a84ff",
    status: { state, points: 400, streakDays: 0, message: "", bonusPoints: 0 },
    quota: null,
    isActive: false, isClientLogin: false, projectCount: 0, sessionCount: 0,
    isLow: false, alertThreshold: 200, trend: [], supportsClaim: true,
  }));
  return {
    providers: IDS.map((id) => ({
      id, name: id, accent: "#24c06a", docsUrl: "",
      supportsDiscovery: true, supportsOAuth: false, configured: true,
      hasClient: true, supportsClaim: true,
    })),
    accounts,
    todayPoints: state === "claimed" ? 2800 : 0,
    claimedCount: state === "claimed" ? IDS.length : 0,
    totalCount: IDS.length,
    schedulerEnabled: true, syncEnabled: true, agents: {}, plans: {}, dataDir: "",
  };
}

const config: AppConfig = {
  scheduler: { enabled: true, syncEnabled: true, agents: {} },
  activeAccounts: {}, alertThresholds: {}, alertEnabled: {},
  closeAction: "ask", notificationsEnabled: true, uiRefreshSeconds: 45,
  agentVisibility: {},
};

describe("App 封面后台刷新", () => {
  let accountsHandler: (() => void) | null;
  let overviewState: "claimable" | "claimed";

  beforeEach(() => {
    vi.useFakeTimers();
    localStorage.clear();
    accountsHandler = null;
    overviewState = "claimable";
    vi.mocked(listen).mockImplementation(async (event: string, handler: any) => {
      if (event === "accounts-changed") accountsHandler = handler;
      return () => {};
    });
    vi.mocked(invoke).mockImplementation(async (command: string) => {
      switch (command) {
        case "overview": return makeOverview(overviewState);
        case "get_config": return config;
        case "take_main_reopened": return false;
        case "pending_auth": return [];
        case "list_notices": return [];
        case "get_logs": return [];
        case "autostart_enabled": return false;
        default: return [];
      }
    });
  });
  afterEach(() => { vi.useRealTimers(); vi.resetAllMocks(); });

  async function flushMicrotasks() {
    await act(async () => { await Promise.resolve(); await Promise.resolve(); await Promise.resolve(); });
  }

  it("入场结束后后台刷新（ready→claimed）不应重新出现骨架或重播入场", async () => {
    const { container } = render(<App />);
    await flushMicrotasks();
    // 数据到达，蛋出现
    expect(container.querySelector(".egg-pod.egg-slot")).toBeTruthy();
    const podsBefore = Array.from(container.querySelectorAll(".egg-pod.egg-slot"));
    expect(container.querySelector(".launch")!.classList.contains("is-intro")).toBe(true);

    // 入场播完
    await act(async () => { vi.advanceTimersByTime(4000); });
    expect(container.querySelector(".launch")!.classList.contains("is-intro")).toBe(false);

    // 后台刷新：调度器代领完成 → accounts-changed
    overviewState = "claimed";
    await act(async () => { accountsHandler?.(); });
    await flushMicrotasks();

    // 不应重新出现 loading 骨架
    expect(container.querySelector(".egg-pod.is-loading")).toBeNull();
    expect(container.querySelector(".launch")!.classList.contains("is-intro")).toBe(false);
    const podsAfter = Array.from(container.querySelectorAll(".egg-pod.egg-slot"));
    expect(podsAfter.length).toBe(podsBefore.length);
    podsBefore.forEach((el, i) => expect(podsAfter[i]).toBe(el));
  });

  it("入场期间后台刷新也不重挂载蛋", async () => {
    const { container } = render(<App />);
    await flushMicrotasks();
    const podsBefore = Array.from(container.querySelectorAll(".egg-pod.egg-slot"));
    expect(podsBefore.length).toBe(IDS.length);

    await act(async () => { vi.advanceTimersByTime(1000); });
    overviewState = "claimed";
    await act(async () => { accountsHandler?.(); });
    await flushMicrotasks();

    const podsAfter = Array.from(container.querySelectorAll(".egg-pod.egg-slot"));
    expect(podsAfter.length).toBe(podsBefore.length);
    podsBefore.forEach((el, i) => expect(podsAfter[i]).toBe(el));
  });
});