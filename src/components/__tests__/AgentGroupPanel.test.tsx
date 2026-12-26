import { fireEvent, render, screen, within } from "@testing-library/react";
import type { ComponentProps } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import AgentGroupPanel from "../AgentGroupPanel";
import { api } from "../../lib/api";
import type { AgentGroup, ProviderView } from "../../lib/types";

const noop = vi.fn();
const closedSettings = { open: false, onOpen: noop, onClose: noop, onPathChanged: noop };

function provider(over: Partial<ProviderView> = {}): ProviderView {
  return {
    id: "workbuddy",
    name: "WorkBuddy",
    accent: "#0052d9",
    docsUrl: "https://www.codebuddy.cn",
    supportsDiscovery: true,
    supportsOAuth: true,
    configured: true,
    hasClient: true,
    supportsClaim: true,
    ...over,
  };
}

/** AgentScheduleView 的最小可用形态（聊天同步字段是本组件关心的） */
function group(over: Partial<AgentGroup> = {}): AgentGroup {
  return {
    provider: provider(),
    accounts: [],
    totalRemaining: 0,
    totalGranted: 0,
    claimableCount: 0,
    claimedToday: 0,
    schedule: {
      enabled: true,
      startMinute: 360,
      endMinute: 480,
      accountCount: 0,
      todayClaimed: 0,
      todayClaimable: 0,
      refreshIntervalMinutes: 10,
      switchable: true,
      chatSyncEnabled: false,
      chatSyncSupported: true,
    },
    ...over,
  };
}

function renderPanel(
  g: AgentGroup,
  onChatSyncChange = noop,
  extra: Partial<ComponentProps<typeof AgentGroupPanel>> = {}
) {
  return render(
    <AgentGroupPanel
      group={g}
      busy={false}
      quotaLoadingId={null}
      authPending={false}
      onCheckin={noop}
      onRefreshQuota={noop}
      onSetActive={noop}
      onLaunch={noop}
      onRemove={noop}
      onSetRemark={noop}
      onDiscover={noop}
      onAddAccount={noop}
      onSwitchClient={noop}
      onScheduleChange={noop}
      onChatSyncChange={onChatSyncChange}
      onCliSyncChange={noop}
      settings={closedSettings}
      {...extra}
    />
  );
}

function renderSettings(g: AgentGroup, onChatSyncChange = noop) {
  return renderPanel(g, onChatSyncChange, { settings: { ...closedSettings, open: true } });
}

beforeEach(() => {
  vi.spyOn(api, "getClientPath").mockResolvedValue({
    path: null, configuredPath: null, source: null, detectedPath: null, error: null,
  });
});
afterEach(() => vi.restoreAllMocks());

describe("AgentGroupPanel（换号同步聊天记录开关）", () => {
  it("支持同步的 agent（WorkBuddy）在设置弹窗显示开关和说明", () => {
    renderSettings(group());
    expect(screen.getByText("换号同步聊天记录")).toBeInTheDocument();
    // WorkBuddy 的专属说明：合并语义 + MiniMax 关系说明
    expect(screen.getByText(/合并进目标账号/)).toBeInTheDocument();
    expect(screen.getByText(/MiniMax 不受此开关影响/)).toBeInTheDocument();
  });

  it("Qoder 不提供「换号同步聊天记录」开关（会话在本机共享，不搬库）", () => {
    renderSettings(
      group({
        provider: provider({ id: "qoder", name: "Qoder CN" }),
        schedule: { ...group().schedule, chatSyncSupported: false },
      })
    );
    expect(screen.queryByText("换号同步聊天记录")).not.toBeInTheDocument();
    // 但仍然要在「换号」区说明为什么没有开关
    expect(screen.getByText("换号")).toBeInTheDocument();
    expect(screen.getByText(/会话索引在本机共享/)).toBeInTheDocument();
  });

  it("MiniMax 换号区说明会话在本机、不按账号隔离（无开关）", () => {
    renderSettings(
      group({
        provider: provider({ id: "minimax", name: "MiniMax Code" }),
        schedule: { ...group().schedule, chatSyncSupported: false },
      })
    );
    expect(screen.queryByText("换号同步聊天记录")).not.toBeInTheDocument();
    expect(screen.getByText(/会话存在本机/)).toBeInTheDocument();
  });

  it("Trae CN 提供开关并说明「挂到目标账号 + 需要客户端运行扫密钥」的边界", () => {
    renderSettings(
      group({
        provider: provider({ id: "trae", name: "Trae CN" }),
        schedule: { ...group().schedule, chatSyncSupported: true },
      })
    );
    expect(screen.getByText("换号同步聊天记录")).toBeInTheDocument();
    expect(screen.getByText(/挂到目标账号/)).toBeInTheDocument();
    expect(screen.getByText(/会话库密钥/)).toBeInTheDocument();
  });

  it("不支持的 agent（如 MiniMax）不渲染开关", () => {
    renderSettings(
      group({
        provider: provider({ id: "minimax", name: "MiniMax Code" }),
        schedule: {
          ...group().schedule,
          chatSyncEnabled: false,
          chatSyncSupported: false,
        },
      })
    );
    expect(screen.queryByText("换号同步聊天记录")).not.toBeInTheDocument();
  });

  it("勾选/取消会回调 onChatSyncChange", () => {
    const onChange = vi.fn();
    renderSettings(group(), onChange);
    const box = screen
      .getByText("换号同步聊天记录")
      .closest("label")!
      .querySelector("input")!;
    fireEvent.click(box);
    expect(onChange).toHaveBeenCalledWith("workbuddy", true);
  });

  it("开关勾选态跟随 chatSyncEnabled", () => {
    renderSettings(
      group({
        schedule: { ...group().schedule, chatSyncEnabled: true },
      })
    );
    const box = screen
      .getByText("换号同步聊天记录")
      .closest("label")!
      .querySelector("input")! as HTMLInputElement;
    expect(box.checked).toBe(true);
  });
});

describe("AgentGroupPanel（WorkBuddy 同步 CodeBuddy CLI 登录态开关）", () => {
  it("Windows 支持时显示开关，勾选/取消回调 onCliSyncChange", () => {
    const onCliSyncChange = vi.fn();
    const g = group({
      schedule: {
        ...group().schedule,
        cliSyncSupported: true,
        cliSyncEnabled: false,
      },
    });
    renderPanel(g, noop, {
      onCliSyncChange,
      settings: { ...closedSettings, open: true },
    });
    const box = screen
      .getByText("同步 CodeBuddy CLI 登录态")
      .closest("label")!
      .querySelector("input")! as HTMLInputElement;
    expect(box.checked).toBe(false);
    fireEvent.click(box);
    expect(onCliSyncChange).toHaveBeenCalledWith("workbuddy", true);
    expect(screen.getByText(/重启 CLI 后生效/)).toBeInTheDocument();
  });

  it("不支持时（macOS 或其它平台）不渲染 CLI 同步开关", () => {
    renderSettings(
      group({
        schedule: { ...group().schedule, cliSyncSupported: false },
      })
    );
    expect(screen.queryByText("同步 CodeBuddy CLI 登录态")).not.toBeInTheDocument();
  });

  it("Trae CN 支持时显示 Trae CLI 同步开关并回调 onCliSyncChange", () => {
    const onCliSyncChange = vi.fn();
    const g = group({
      provider: provider({ id: "trae", name: "Trae CN" }),
      schedule: {
        ...group().schedule,
        cliSyncSupported: true,
        cliSyncEnabled: false,
      },
    });
    renderPanel(g, noop, {
      onCliSyncChange,
      settings: { ...closedSettings, open: true },
    });
    const box = screen
      .getByText("同步 Trae CLI 登录态")
      .closest("label")!
      .querySelector("input")! as HTMLInputElement;
    expect(box.checked).toBe(false);
    fireEvent.click(box);
    expect(onCliSyncChange).toHaveBeenCalledWith("trae", true);
    expect(screen.getByText(/traecli 命令/)).toBeInTheDocument();
    expect(screen.getByText(/付费会员账号才可对话/)).toBeInTheDocument();
    expect(screen.queryByText("同步 CodeBuddy CLI 登录态")).not.toBeInTheDocument();
  });
});

describe("不代领的平台（ZCode）", () => {
  it("不代领的平台（ZCode）默认落在「需手动领取」，不显示时间窗设置", () => {
    renderSettings(
      group({
        provider: provider({ id: "zcode", name: "ZCode", supportsClaim: false }),
      })
    );
    expect(screen.getByRole("radio", { name: "需手动领取" })).toHaveAttribute("aria-checked", "true");
    expect(screen.queryByText("时间窗")).not.toBeInTheDocument();
    expect(screen.getByText(/需在官方客户端领取/)).toBeInTheDocument();
  });

  it("分区可以手动切换：点「自动签到」会回调", () => {
    const onClaimModeChange = vi.fn();
    renderPanel(
      group({
        provider: provider({ id: "zcode", name: "ZCode", supportsClaim: false }),
      }),
      noop,
      { settings: { ...closedSettings, open: true }, onClaimModeChange }
    );
    fireEvent.click(screen.getByRole("radio", { name: "自动签到" }));
    expect(onClaimModeChange).toHaveBeenCalledWith("zcode", "auto");
  });

  it("面板副标题说「今日已领取」而不是「今日已签」", () => {
    renderPanel(
      group({
        provider: provider({ id: "zcode", name: "ZCode", supportsClaim: false }),
        schedule: { ...group().schedule, todayClaimed: 1 },
      })
    );
    expect(screen.getByText(/今日已领取 1 个/)).toBeInTheDocument();
  });
});

function openWelfarePanel(providerName: string): HTMLElement {
  fireEvent.click(screen.getByRole("button", { name: `展开 ${providerName} 福利说明` }));
  return screen.getByRole("note", { name: `${providerName} 福利` });
}

describe("AgentGroupPanel（福利统一口径：收在标题旁胶囊，展开看积分/额度与免费模型）", () => {
  it("默认收在标题旁胶囊里不占正文行，点击可展开/收起详情，且标题旁展示官网入口", () => {
    const openExt = vi.spyOn(api, "openExternal").mockResolvedValue(undefined);
    renderPanel(group(), noop, { onRefreshFree: noop });
    expect(screen.queryByRole("note", { name: "WorkBuddy 福利" })).not.toBeInTheDocument();

    const siteLink = screen.getByRole("link", { name: "官网 ↗" });
    expect(siteLink).toHaveAttribute("href", "https://www.workbuddy.cn/");
    fireEvent.click(siteLink);
    expect(openExt).toHaveBeenCalledWith("https://www.workbuddy.cn/");

    const toggle = screen.getByRole("button", { name: "展开 WorkBuddy 福利说明" });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(toggle);
    const brief = screen.getByRole("note", { name: "WorkBuddy 福利" });
    expect(within(brief).getByText("积分/额度")).toBeInTheDocument();
    const closeToggle = screen.getByRole("button", { name: "收起 WorkBuddy 福利说明" });
    expect(closeToggle).toHaveAttribute("aria-expanded", "true");
    fireEvent.click(closeToggle);
    expect(screen.queryByRole("note", { name: "WorkBuddy 福利" })).not.toBeInTheDocument();
  });

  it("妙手：注册送 1,000 + 每月 200 统一自动到账 + 免费模型 chip + 核对月份", () => {
    renderPanel(
      group({ provider: provider({ id: "miaoshou", name: "妙手", supportsClaim: false }) })
    );
    const brief = openWelfarePanel("妙手");
    expect(within(brief).getByText("积分/额度")).toBeInTheDocument();
    expect(within(brief).getByText("注册")).toBeInTheDocument();
    expect(within(brief).getByText("注册送 1,000 积分")).toBeInTheDocument();
    expect(within(brief).getByText("每月")).toBeInTheDocument();
    expect(within(brief).getByText("每月 +200 积分")).toBeInTheDocument();
    expect(within(brief).getAllByText("自动到账")).toHaveLength(2);
    expect(within(brief).getByText("免费模型")).toBeInTheDocument();
    expect(within(brief).getByText("限时免费 · 以官方客户端为准")).toBeInTheDocument();
    expect(within(brief).getByText(/核对 2026-11/)).toBeInTheDocument();
  });

  it("ZCode：新用户 Start Plan + 周末福利（周五晚），不再显示已下线的午夜活动", () => {
    renderPanel(
      group({ provider: provider({ id: "zcode", name: "ZCode", supportsClaim: false }) })
    );
    const brief = openWelfarePanel("ZCode");
    expect(within(brief).queryByText("每日")).not.toBeInTheDocument();
    expect(within(brief).getByText("新用户")).toBeInTheDocument();
    expect(within(brief).getAllByText(/新用户 Start Plan/).length).toBeGreaterThan(0);
    expect(within(brief).getByText("周末")).toBeInTheDocument();
    expect(within(brief).getAllByText(/周五晚开放领取/).length).toBeGreaterThan(0);
    expect(within(brief).queryByText(/午夜爽瞪/)).not.toBeInTheDocument();
    expect(within(brief).queryByText(/19:00 开放领取/)).not.toBeInTheDocument();
    expect(within(brief).getAllByText("暂无免费模型").length).toBeGreaterThan(0);
  });

  it("WorkBuddy 未核对：每日自动 + 注册/每月自动到账 + 免费模型待核对", () => {
    renderPanel(group(), noop, { onRefreshFree: noop });
    const brief = openWelfarePanel("WorkBuddy");
    expect(within(brief).getByText("每日")).toBeInTheDocument();
    expect(within(brief).getByText("自动领取")).toBeInTheDocument();
    expect(within(brief).getByText("注册")).toBeInTheDocument();
    expect(within(brief).getByText("注册送 2,000 积分")).toBeInTheDocument();
    expect(within(brief).getByText("每月")).toBeInTheDocument();
    expect(within(brief).getByText("每月 +500 积分")).toBeInTheDocument();
    expect(within(brief).getAllByText("自动到账")).toHaveLength(2);
    expect(within(brief).getByText("06:00-08:00")).toBeInTheDocument();
    expect(within(brief).getByText("有免费模型 · 待实时核对")).toBeInTheDocument();
    expect(within(brief).getByRole("button", { name: "核对最新免费模型" })).toBeInTheDocument();
  });

  it("Trae CN：每日 → 注册 → 每月，免费模型待实时核对，支持浏览器授权", () => {
    renderPanel(
      group({
        provider: provider({
          id: "trae",
          name: "Trae CN",
          supportsClaim: true,
          supportsDiscovery: true,
          supportsOAuth: true,
          oauthReady: true,
        }),
      })
    );
    const brief = openWelfarePanel("Trae CN");
    expect(within(brief).getByText("每日")).toBeInTheDocument();
    expect(within(brief).getByText("单账号每日福利")).toBeInTheDocument();
    expect(within(brief).getByText("自动领取")).toBeInTheDocument();
    expect(within(brief).getByText("注册送 1,000 积分")).toBeInTheDocument();
    expect(within(brief).getByText("每月 +500 积分")).toBeInTheDocument();
    expect(within(brief).queryByText(/邀好友/)).not.toBeInTheDocument();
    const modelsRow = within(brief).getByText("免费模型").parentElement!;
    expect(within(modelsRow).getByText("有免费模型 · 待实时核对")).toBeInTheDocument();

    expect(screen.getByRole("button", { name: "添加账号" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "从本机导入" })).toBeEnabled();
  });

  it("Qoder：自动领取平台不显示「现在可领」标签，并标明免费用户停发规则", () => {
    renderPanel(group({ provider: provider({ id: "qoder", name: "Qoder CN" }) }));
    const brief = openWelfarePanel("Qoder CN");
    expect(within(brief).queryByText("现在可领")).not.toBeInTheDocument();
    expect(within(brief).queryByText("10:00 开放")).not.toBeInTheDocument();
    expect(within(brief).getByText(/10:00 后开放/)).toBeInTheDocument();
    expect(within(brief).getByText(/体验版（免费）老用户已停发/)).toBeInTheDocument();
    expect(
      within(brief).getByRole("button", { name: "官方说明 ↗" })
    ).toBeInTheDocument();
  });

  it("minimax：每日自动免费积分 + 暂无免费模型", () => {
    renderPanel(group({ provider: provider({ id: "minimax", name: "MiniMax Code" }) }));
    const brief = openWelfarePanel("MiniMax Code");
    expect(within(brief).getByText("自动领取")).toBeInTheDocument();
    expect(within(brief).getByText("暂无免费模型")).toBeInTheDocument();
  });

  it("WorkBuddy 实时免费模型：live chip + 实时标记 + 核对按钮回调", () => {
    const onRefreshFree = vi.fn();
    renderPanel(group(), noop, {
      liveFree: {
        models: [
          { id: "hy4", name: "Hy4", credits: "x0.00", free: true },
          { id: "pro", name: "Pro", credits: "x1", free: false },
        ],
        fetchedAt: Date.now(),
        loading: false,
        error: null,
      },
      onRefreshFree,
    });
    const brief = openWelfarePanel("WorkBuddy");
    expect(within(brief).getByText("Hy4")).toBeInTheDocument();
    expect(within(brief).queryByText("Pro")).not.toBeInTheDocument();
    expect(within(brief).getByText(/实时/)).toBeInTheDocument();
    fireEvent.click(within(brief).getByRole("button", { name: "核对最新免费模型" }));
    expect(onRefreshFree).toHaveBeenCalledOnce();
  });

  it("实时核对不可用：保留有免费模型标注 + 失败标记", () => {
    renderPanel(group(), noop, {
      liveFree: { models: [], fetchedAt: 0, loading: false, error: "HTTP 401" },
      onRefreshFree: noop,
    });
    const brief = openWelfarePanel("WorkBuddy");
    expect(within(brief).getByText(/实时核对不可用/)).toBeInTheDocument();
    expect(within(brief).getByText(/有免费模型/)).toBeInTheDocument();
  });

  it("Qoder：官方活动文档核对出的免费模型按 live chip 展示", () => {
    const onRefreshFree = vi.fn();
    renderPanel(
      group({ provider: provider({ id: "qoder", name: "Qoder CN" }) }),
      noop,
      {
        liveFree: {
          models: [
            { id: "hungerg-free", name: "HungerG", credits: "0.0×", free: true },
            { id: "qwen4max", name: "Qwen4-Max", credits: "0.4×", free: false },
          ],
          fetchedAt: Date.now(),
          loading: false,
          error: null,
        },
        onRefreshFree,
      }
    );
    const brief = openWelfarePanel("Qoder CN");
    expect(within(brief).getByText("HungerG")).toBeInTheDocument();
    expect(within(brief).queryByText("Qwen4-Max")).not.toBeInTheDocument();
    expect(within(brief).getByText(/实时/)).toBeInTheDocument();
    fireEvent.click(within(brief).getByRole("button", { name: "核对最新免费模型" }));
    expect(onRefreshFree).toHaveBeenCalledOnce();
  });

  it("Qoder：活动结束后核对结果为空，显示本期暂无免费模型", () => {
    renderPanel(
      group({ provider: provider({ id: "qoder", name: "Qoder CN" }) }),
      noop,
      {
        liveFree: { models: [], fetchedAt: Date.now(), loading: false, error: null },
        onRefreshFree: noop,
      }
    );
    const brief = openWelfarePanel("Qoder CN");
    expect(within(brief).getByText("本期暂无免费模型")).toBeInTheDocument();
  });

  it("Trae：官方活动文档核对出的免费模型按 live chip 展示", () => {
    const onRefreshFree = vi.fn();
    renderPanel(group({ provider: provider({ id: "trae", name: "Trae CN" }) }), noop, {
      liveFree: {
        models: [
          { id: "ide_kuka-t-model-two-week-free-trial", name: "Kuka-T", credits: "0 积分", free: true },
        ],
        fetchedAt: Date.now(),
        loading: false,
        error: null,
      },
      onRefreshFree,
    });
    const brief = openWelfarePanel("Trae CN");
    expect(within(brief).getByText("Kuka-T")).toBeInTheDocument();
    expect(within(brief).getByText(/实时/)).toBeInTheDocument();
    fireEvent.click(within(brief).getByRole("button", { name: "核对最新免费模型" }));
    expect(onRefreshFree).toHaveBeenCalledOnce();
  });

  it("WorkBuddy 顶栏直接外放自动派猫开关与立即派猫按钮（不藏在设置里），其他平台不显示", () => {
    const onTravelEnabledChange = vi.fn();
    const onRunTravel = vi.fn();
    const wbGroup = group({
      accounts: [
        {
          account: { id: "wb1", provider: "workbuddy", label: "主号", createdAt: 0, origin: "本机" },
          providerName: "WorkBuddy",
          accent: "#0052d9",
          status: null,
          quota: null,
          isActive: true,
          isClientLogin: true,
          projectCount: 0,
          sessionCount: 0,
          isLow: false,
          alertThreshold: 200,
          trend: [],
          supportsClaim: true,
          travelStatus: {
            accountId: "wb1",
            state: "arrived",
            locationName: "咖啡馆",
            departAtMs: 1000,
            arriveAtMs: 2000,
            recordId: 12,
            rewardCredit: 6,
            claimedToday: false,
            dailyLimitReached: false,
            message: "已到站",
            updatedAtMs: 2000,
            nextCheckAtMs: 3000,
          },
        },
      ],
      schedule: {
        ...group().schedule,
        accountCount: 1,
        travelEnabled: false,
      },
    });
    const { unmount } = renderPanel(wbGroup, noop, {
      onTravelEnabledChange,
      onRunTravel,
    });
    const bar = screen.getByRole("region", { name: "WorkBuddy 自动派猫" });
    expect(within(bar).getByText("Buddy 派猫")).toBeInTheDocument();
    expect(within(bar).getByText(/1 个已到站待领奖/)).toBeInTheDocument();
    const toggle = within(bar).getByRole("checkbox", { name: "自动派猫" });
    expect(toggle).not.toBeChecked();
    fireEvent.click(toggle);
    expect(onTravelEnabledChange).toHaveBeenCalledWith(true);
    fireEvent.click(within(bar).getByRole("button", { name: "立即派猫" }));
    expect(onRunTravel).toHaveBeenCalledWith();
    unmount();

    renderPanel(group({ provider: provider({ id: "trae", name: "Trae CN" }) }));
    expect(screen.queryByRole("region", { name: "WorkBuddy 自动派猫" })).not.toBeInTheDocument();
  });

  it("福利说明后展示支持模型胶囊，点击按供应商分组一览实时客户端模型并与福利说明互斥展开", () => {
    const traeGroup = group({
      provider: provider({ id: "trae", name: "Trae CN" }),
    });
    renderPanel(traeGroup, noop, {
      liveModels: {
        source: "Trae 实时目录",
        fetchedAt: Date.now(),
        loading: false,
        error: null,
        models: [
          { id: "Seed-2.2-Turbo", name: "Seed-2.2-Turbo", free: false },
          { id: "DeepSeek-V4.1-Flash-1214", name: "DeepSeek-V4.1-Flash-1214", free: false },
          { id: "GLM-5.4", name: "GLM-5.4", free: false },
        ],
      },
    });

    const welfareBtn = screen.getByRole("button", { name: /展开 Trae CN 福利说明/ });
    const modelsBtn = screen.getByRole("button", { name: /展开 Trae CN 支持模型/ });
    expect(welfareBtn.compareDocumentPosition(modelsBtn) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

    fireEvent.click(welfareBtn);
    expect(screen.getByRole("note", { name: "Trae CN 福利" })).toBeInTheDocument();

    fireEvent.click(modelsBtn);
    expect(screen.queryByRole("note", { name: "Trae CN 福利" })).not.toBeInTheDocument();
    const modelsRegion = screen.getByRole("region", { name: "Trae CN 支持模型" });
    expect(within(modelsRegion).getByText("字节豆包 / Seed")).toBeInTheDocument();
    expect(within(modelsRegion).getByText("DeepSeek")).toBeInTheDocument();
    expect(within(modelsRegion).getByText("GLM-5.4")).toBeInTheDocument();
    expect(within(modelsRegion).getByText("Trae 实时目录")).toBeInTheDocument();
  });
});

describe("AgentGroupPanel（顶栏不出现网页领取按钮）", () => {
  it("无客户端的平台顶栏不再显示「打开官网领取」，也不显示「打开 平台名」", () => {
    renderPanel(
      group({
        provider: provider({
          id: "xiaohuanxiong",
          name: "商汤小浣熊",
          supportsClaim: false,
          hasClient: false,
        }),
      })
    );
    expect(screen.queryByRole("button", { name: "打开官网领取" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "打开 商汤小浣熊" })).not.toBeInTheDocument();
  });

  it("有客户端的平台顶栏仍是「打开 平台名」", () => {
    renderPanel(
      group({
        provider: provider({
          id: "xiaohuanxiong",
          name: "商汤小浣熊",
          supportsClaim: false,
          hasClient: true,
        }),
      })
    );
    expect(screen.getByRole("button", { name: "打开 商汤小浣熊" })).toBeInTheDocument();
  });
});
