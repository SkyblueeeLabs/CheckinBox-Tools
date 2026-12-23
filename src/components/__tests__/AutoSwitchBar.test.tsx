import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import AutoSwitchBar from "../AutoSwitchBar";
import AutoSwitchCountdown from "../AutoSwitchCountdown";
import type { AccountView, AutoSwitchConfig, AutoSwitchCountdownEvent } from "../../lib/types";

function config(over: Partial<AutoSwitchConfig> = {}): AutoSwitchConfig {
  return {
    enabled: false,
    threshold: 100,
    runningMode: "countdown",
    countdownSecs: 15,
    offlineMode: "skip",
    order: "remainingDesc",
    accountScope: "all",
    selectedAccountIds: [],
    riskAcknowledged: false,
    ...over,
  };
}

function account(label: string, remaining: number | null): AccountView {
  return {
    account: {
      id: `acc-${label}`,
      provider: "workbuddy",
      label,
      createdAt: 0,
      origin: "manual",
    },
    remark: null,
    providerName: "WorkBuddy",
    accent: "#0052d9",
    quota: remaining === null
      ? null
      : {
          totalGranted: remaining,
          totalConsumed: 0,
          totalRemaining: remaining,
          items: [],
          message: "",
        },
    isActive: false,
    isClientLogin: false,
    projectCount: 0,
    sessionCount: 0,
    isLow: false,
    alertThreshold: 100,
    trend: [],
    supportsClaim: true,
  };
}

function renderBar(
  cfg: AutoSwitchConfig,
  onChange = vi.fn(),
  extra: {
    providerId?: string;
    providerName?: string;
    accounts?: AccountView[];
    runtime?: { pausedReason?: string | null; consecutiveFailures: number };
    onResume?: () => void;
  } = {}
) {
  const onResume = extra.onResume ?? vi.fn();
  const utils = render(
    <AutoSwitchBar
      providerId={extra.providerId ?? "workbuddy"}
      providerName={extra.providerName ?? "WorkBuddy"}
      config={cfg}
      runtime={extra.runtime}
      accounts={extra.accounts ?? []}
      busy={false}
      onChange={onChange}
      onResume={onResume}
    />
  );
  return { ...utils, onChange, onResume };
}

describe("AutoSwitchBar", () => {
  it("首次开启时先弹风险确认；取消不落库，确认后带上 riskAcknowledged", () => {
    const { onChange } = renderBar(config());
    fireEvent.click(screen.getByRole("checkbox", { name: "自动切号" }));

    expect(screen.getByRole("dialog", { name: "开启自动切号风险提示" })).toBeInTheDocument();
    expect(onChange).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(onChange).not.toHaveBeenCalled();
    expect(screen.queryByRole("dialog", { name: "开启自动切号风险提示" })).toBeNull();

    fireEvent.click(screen.getByRole("checkbox", { name: "自动切号" }));
    fireEvent.click(screen.getByRole("button", { name: "已知晓风险并开启" }));
    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onChange).toHaveBeenCalledWith(
      expect.objectContaining({ enabled: true, riskAcknowledged: true })
    );
  });

  it("已确认过风险后，开/关都直接生效，不再弹风险框", () => {
    const { onChange } = renderBar(config({ riskAcknowledged: true }));
    fireEvent.click(screen.getByRole("checkbox", { name: "自动切号" }));
    expect(onChange).toHaveBeenCalledWith(
      expect.objectContaining({ enabled: true, riskAcknowledged: true })
    );
    expect(screen.queryByRole("dialog", { name: "开启自动切号风险提示" })).toBeNull();

    const { onChange: onChange2 } = renderBar(config({ enabled: true, riskAcknowledged: true }));
    fireEvent.click(screen.getAllByRole("checkbox", { name: "自动切号" })[1]);
    expect(onChange2).toHaveBeenCalledWith(
      expect.objectContaining({ enabled: false, riskAcknowledged: true })
    );
    expect(screen.queryByRole("dialog", { name: "开启自动切号风险提示" })).toBeNull();
  });

  it("内联阈值输入框在回车/失焦时提交新阈值", () => {
    const { onChange } = renderBar(config({ threshold: 100 }));
    const input = screen.getByLabelText("WorkBuddy 自动切号阈值") as HTMLInputElement;
    fireEvent.change(input, { target: { value: "250" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(onChange).toHaveBeenCalledWith(expect.objectContaining({ threshold: 250 }));

    onChange.mockClear();
    fireEvent.change(input, { target: { value: "300" } });
    fireEvent.blur(input);
    expect(onChange).toHaveBeenCalledWith(expect.objectContaining({ threshold: 300 }));
  });

  it("选项弹窗可以改运行模式/倒计时/离线模式/排序/账号范围并保存", () => {
    const { onChange } = renderBar(config({ runningMode: "immediate" }), undefined, {
      accounts: [account("账号甲", 500), account("账号乙", null)],
    });
    fireEvent.click(screen.getByRole("button", { name: "选项" }));
    expect(screen.getByRole("dialog", { name: "WorkBuddy 自动切号选项" })).toBeInTheDocument();

    fireEvent.click(screen.getByLabelText("倒计时后切换（可取消）"));
    fireEvent.change(screen.getByLabelText("倒计时秒数"), { target: { value: "20" } });
    fireEvent.click(screen.getByLabelText("写入并启动客户端"));
    fireEvent.click(screen.getByLabelText("临近到期积分优先"));
    fireEvent.click(screen.getByLabelText("仅勾选的账号"));
    fireEvent.click(screen.getByRole("checkbox", { name: /账号甲/ }));

    fireEvent.click(screen.getByRole("button", { name: "保存选项" }));
    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onChange).toHaveBeenCalledWith(
      expect.objectContaining({
        runningMode: "countdown",
        countdownSecs: 20,
        offlineMode: "switchAndLaunch",
        order: "expiringFirst",
        accountScope: "selected",
        selectedAccountIds: ["acc-账号甲"],
      })
    );
  });

  it("Trae 的静默写入选项不可用", () => {
    renderBar(config(), undefined, { providerId: "trae", providerName: "Trae" });
    fireEvent.click(screen.getByRole("button", { name: "选项" }));
    expect(screen.getByLabelText("静默写入登录态，不自动启动")).toBeDisabled();
    expect(
      screen.getByText("Trae Windows 需运行中读取会话密钥，未运行时自动跳过")
    ).toBeInTheDocument();
  });

  it("运行期暂停时展示暂停原因，恢复按钮回调 onResume", () => {
    const { onResume } = renderBar(config({ enabled: true }), undefined, {
      runtime: { pausedReason: "连续切换失败 3 次", consecutiveFailures: 3 },
    });
    expect(screen.getByText("已暂停：连续切换失败 3 次")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "恢复" }));
    expect(onResume).toHaveBeenCalledTimes(1);
  });
});

function countdownEvent(over: Partial<AutoSwitchCountdownEvent> = {}): AutoSwitchCountdownEvent {
  return {
    providerId: "workbuddy",
    providerName: "WorkBuddy",
    countdownId: "cd-1",
    fromAccountId: "acc-a",
    fromLabel: "账号甲",
    fromRemaining: 50,
    toAccountId: "acc-b",
    toLabel: "账号乙",
    toRemaining: 800,
    threshold: 100,
    secondsLeft: 15,
    phase: "active",
    ...over,
  };
}

describe("AutoSwitchCountdown", () => {
  it("展示倒计时文案并能取消 / 立即切换", () => {
    const onCancel = vi.fn();
    const onConfirmNow = vi.fn();
    render(
      <AutoSwitchCountdown
        event={countdownEvent()}
        onCancel={onCancel}
        onConfirmNow={onConfirmNow}
      />
    );
    expect(screen.getByText("WorkBuddy 余额低于阈值")).toBeInTheDocument();
    expect(
      screen.getByText(/账号甲（剩余 50 < 100），将在 15 秒后自动切换至 账号乙/)
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "取消本次" }));
    expect(onCancel).toHaveBeenCalledWith("workbuddy", "cd-1");

    fireEvent.click(screen.getByRole("button", { name: "立即切换" }));
    expect(onConfirmNow).toHaveBeenCalledWith("workbuddy", "cd-1");
  });

  it("倒计时结束（done）后不渲染", () => {
    const { container } = render(
      <AutoSwitchCountdown
        event={countdownEvent({ phase: "done" })}
        onCancel={vi.fn()}
        onConfirmNow={vi.fn()}
      />
    );
    expect(container.firstChild).toBeNull();
  });
});
