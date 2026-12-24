import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import QuotaCard from "../QuotaCard";
import type { CreditGroup, CreditItem, Quota } from "../../lib/types";

const DAY = 86_400_000;
const NOW = Date.now();

function item(over: Partial<CreditItem> = {}): CreditItem {
  return {
    creditType: "benefit",
    granted: 100,
    consumed: 0,
    remaining: 100,
    grantedAtMs: 0,
    expireAtMs: NOW + 2 * DAY,
    ...over,
  };
}

function group(over: Partial<CreditGroup> = {}): CreditGroup {
  return {
    kind: "benefit",
    name: "平台奖励积分",
    total: 4443,
    used: 1137.49999907,
    remaining: 3305.50000093,
    count: 47,
    timeMs: NOW + 2 * DAY,
    usesExpiry: true,
    ...over,
  };
}

function wbQuota(over: Partial<Quota> = {}): Quota {
  return {
    totalGranted: 4943,
    totalConsumed: 1137.49999907,
    totalRemaining: 3805.50000093,
    items: [item(), item({ creditType: "plan_base", remaining: 500, expireAtMs: 0, refreshAtMs: NOW + 3 * DAY })],
    message: "剩余 3805.5 / 共 4943 credits",
    creditGroups: [
      group({ kind: "plan_base", name: "套餐基础积分", total: 500, used: 0, remaining: 500, count: 1, timeMs: NOW + 3 * DAY, usesExpiry: false }),
      group(),
    ],
    ...over,
  };
}

describe("QuotaCard（WorkBuddy 四分组概览）", () => {
  it("有官方分组时渲染分组概览，不再显示批次表格和单独到期行", () => {
    render(<QuotaCard quota={wbQuota()} providerId="workbuddy" />);
    expect(screen.getByText("积分分组")).toBeInTheDocument();
    expect(screen.getByText("套餐基础积分")).toBeInTheDocument();
    expect(screen.getByText("平台奖励积分")).toBeInTheDocument();
    // 剩余数字保留小数口径
    expect(screen.getByText("3,805.5")).toBeInTheDocument();
    expect(screen.getByText("3,305.5")).toBeInTheDocument();
    expect(screen.getByText("已使用 1,137.5/4,443")).toBeInTheDocument();
    expect(screen.getByText("剩余74%")).toBeInTheDocument();
    expect(screen.getByText("剩余100%")).toBeInTheDocument();
    // 时间线索：套餐看刷新、奖励看到期
    expect(screen.getByText(/^下次刷新/)).toBeInTheDocument();
    expect(screen.getByText(/^最近到期/)).toBeInTheDocument();
    // 批次表格被分组取代
    expect(screen.queryByText(/个发放批次/)).not.toBeInTheDocument();
  });

  it("benefit 组有 3 天内到期的剩余批次时显示即将到期标记", () => {
    render(<QuotaCard quota={wbQuota()} providerId="workbuddy" />);
    expect(screen.getByText("包含即将到期的积分")).toBeInTheDocument();
  });

  it("点分组详情时传递分组类型", () => {
    const onGroup = vi.fn();
    render(<QuotaCard quota={wbQuota()} providerId="workbuddy" onGroup={onGroup} />);
    fireEvent.click(screen.getByRole("button", { name: /查看详情 · 平台奖励积分/ }));
    expect(onGroup).toHaveBeenCalledWith("benefit");
  });

  it("summary 失败（无分组）退回批次表格，类别列按 kind 正确标注", () => {
    render(
      <QuotaCard
        quota={wbQuota({ creditGroups: [] })}
        providerId="workbuddy"
      />
    );
    expect(screen.queryByText("积分分组")).not.toBeInTheDocument();
    expect(screen.getByText(/个发放批次/)).toBeInTheDocument();
    // 旧 bug：WorkBuddy 包代码全被标成「签到」；现在按 kind 标注
    expect(screen.getByText("平台奖励")).toBeInTheDocument();
    expect(screen.getByText("套餐基础")).toBeInTheDocument();
  });

  it("其它平台无分组时退回展开的批次表格 + 取整数字", () => {
    const quota: Quota = {
      totalGranted: 1000,
      totalConsumed: 600,
      totalRemaining: 400,
      items: [item({ creditType: "plan", expireAtMs: NOW + 30 * DAY })],
      message: "",
    };
    render(<QuotaCard quota={quota} providerId="minimax" />);
    expect(screen.queryByText("积分分组")).not.toBeInTheDocument();
    expect(screen.getByText("400")).toBeInTheDocument();
    expect(screen.getByText("套餐")).toBeInTheDocument();
  });

  it("上游只有可用余额的平台不显示「已用 0 / 发放」，改为仅显示可用余额", () => {
    const quota: Quota = {
      totalGranted: 1199.26,
      totalConsumed: 0,
      totalRemaining: 1199.26,
      items: [item({ creditType: "plan", granted: 1199.26, remaining: 1199.26, expireAtMs: 0, packageName: "体验版" })],
      message: "体验版 · 可用 1199 Credits",
    };
    render(<QuotaCard quota={quota} providerId="miaoshou" />);
    expect(screen.getByText("仅显示可用余额")).toBeInTheDocument();
    expect(screen.getByText(/平台仅提供可用余额，未提供总发放 \/ 已用明细/)).toBeInTheDocument();
    expect(screen.queryByText("已用")).not.toBeInTheDocument();
    expect(screen.queryByRole("columnheader", { name: "已用" })).not.toBeInTheDocument();
  });

  it("非 WorkBuddy 平台有分组时同时展示分组概览与可折叠批次明细，并支持 free/purchased 临期提醒", () => {
    const quota: Quota = {
      totalGranted: 1400,
      totalConsumed: 200,
      totalRemaining: 1200,
      items: [
        item({ creditType: "free", granted: 400, consumed: 200, remaining: 200, expireAtMs: NOW + 2 * DAY }),
        item({ creditType: "purchased", granted: 1000, consumed: 0, remaining: 1000, expireAtMs: NOW + 30 * DAY }),
      ],
      message: "剩余 1200 积分",
      creditGroups: [
        group({
          kind: "benefit",
          name: "签到赠送积分",
          total: 400,
          used: 200,
          remaining: 200,
          count: 1,
          timeMs: NOW + 2 * DAY,
          usesExpiry: true,
        }),
        group({
          kind: "addon",
          name: "购买积分",
          total: 1000,
          used: 0,
          remaining: 1000,
          count: 1,
          timeMs: NOW + 30 * DAY,
          usesExpiry: true,
        }),
      ],
    };
    const { container } = render(<QuotaCard quota={quota} providerId="minimax" />);
    expect(screen.getByText("积分分组")).toBeInTheDocument();
    expect(screen.getByText("签到赠送积分")).toBeInTheDocument();
    expect(screen.getByText("购买积分")).toBeInTheDocument();
    expect(screen.getByText("包含即将到期的积分")).toBeInTheDocument();
    expect(screen.getByText("2 个发放批次")).toBeInTheDocument();
    expect(container.querySelector("details.quota-details")).not.toHaveAttribute("open");
  });

  it("ZCode 分组使用 Token 缩写格式与额度分组标题", () => {
    const quota: Quota = {
      totalGranted: 300_000_000,
      totalConsumed: 1_109_567,
      totalRemaining: 298_890_433,
      items: [
        item({
          creditType: "model_0",
          packageName: "GLM-5.3-Flash",
          granted: 300_000_000,
          consumed: 1_109_567,
          remaining: 298_890_433,
          expireAtMs: NOW + DAY,
        }),
      ],
      message: "GLM-5.3-Flash 剩余 2.99亿 / 共 3.00亿",
      creditGroups: [
        group({
          kind: "model_0",
          name: "GLM-5.3-Flash",
          total: 300_000_000,
          used: 1_109_567,
          remaining: 298_890_433,
          count: 1,
          timeMs: NOW + DAY,
          usesExpiry: true,
        }),
      ],
    };
    const { container } = render(<QuotaCard quota={quota} providerId="zcode" />);
    expect(screen.getByText("额度分组")).toBeInTheDocument();
    expect(screen.getAllByText("GLM-5.3-Flash").length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText("已使用 111万/3亿")).toBeInTheDocument();
    const rem = container.querySelector(".credit-group-remaining");
    expect(rem).toHaveTextContent("2.99亿");
    expect(rem).toHaveAttribute("title", "剩余 298,890,433 Token");
  });

  it("豆包有分组时默认展开逐包批次明细，并按分组标记 3 天内即将到期", () => {
    const quota: Quota = {
      totalGranted: 1600,
      totalConsumed: 738,
      totalRemaining: 862,
      items: [
        item({
          creditType: "doubao_3_0",
          packageName: "活动赠送额度",
          granted: 1000,
          consumed: 738,
          remaining: 262,
          expireAtMs: NOW + 2 * DAY,
        }),
        item({
          creditType: "doubao_3_0",
          packageName: "活动赠送额度",
          granted: 400,
          consumed: 0,
          remaining: 400,
          expireAtMs: NOW + 5 * DAY,
        }),
        item({
          creditType: "doubao_3_1",
          packageName: "每日签到赠送",
          granted: 200,
          consumed: 0,
          remaining: 200,
          expireAtMs: NOW + 15 * DAY,
        }),
      ],
      message: "当前套餐：免费体验",
      creditGroups: [
        group({
          kind: "doubao_3_0",
          name: "活动赠送额度",
          total: 1400,
          used: 738,
          remaining: 662,
          count: 2,
          timeMs: NOW + 2 * DAY,
          usesExpiry: true,
        }),
        group({
          kind: "doubao_3_1",
          name: "每日签到赠送",
          total: 200,
          used: 0,
          remaining: 200,
          count: 1,
          timeMs: NOW + 15 * DAY,
          usesExpiry: true,
        }),
      ],
    };
    const { container } = render(<QuotaCard quota={quota} providerId="doubao" />);
    expect(screen.getByText("3 个发放批次")).toBeInTheDocument();
    expect(container.querySelector("details.quota-details")).toHaveAttribute("open");
    expect(screen.getByText("已使用 738/1,400")).toBeInTheDocument();
    expect(screen.getByText("262")).toBeInTheDocument();
    expect(screen.getAllByText("包含即将到期的积分")).toHaveLength(1);
  });
});
