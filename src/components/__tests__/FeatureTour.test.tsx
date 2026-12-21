import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import FeatureTour from "../FeatureTour";

describe("FeatureTour（首次启动分步高亮）", () => {
  it("从欢迎步开始，可逐步前进与后退", () => {
    const onClose = vi.fn();
    render(<FeatureTour onClose={onClose} />);
    expect(screen.getByRole("dialog", { name: "功能引导" })).toBeInTheDocument();
    expect(screen.getByText("欢迎使用 CheckinBox")).toBeInTheDocument();
    expect(screen.getByText("1 / 10")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "开始了解" }));
    expect(screen.getByText("首页总览")).toBeInTheDocument();
    expect(screen.getByText("2 / 10")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    expect(screen.getByText("平台与签到卡片")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "上一步" }));
    expect(screen.getByText("首页总览")).toBeInTheDocument();
    expect(onClose).not.toHaveBeenCalled();
  });

  it("进入账号相关步骤时通知外层切换到平台面板", () => {
    const onNavigate = vi.fn();
    render(<FeatureTour onClose={vi.fn()} onNavigate={onNavigate} />);
    fireEvent.click(screen.getByRole("button", { name: "开始了解" }));
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    expect(screen.getByText("添加与管理账号")).toBeInTheDocument();
    expect(onNavigate).toHaveBeenLastCalledWith("agent");

    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    expect(screen.getByText("切号、备注与更多操作")).toBeInTheDocument();
    expect(onNavigate).toHaveBeenLastCalledWith("agent");

    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    expect(screen.getByText("侧栏导航")).toBeInTheDocument();
    expect(onNavigate).toHaveBeenLastCalledWith("home");
  });

  it("跳过引导与 Esc 都会关闭，方向键可切换步骤", () => {
    const onClose = vi.fn();
    render(<FeatureTour onClose={onClose} />);
    fireEvent.click(screen.getByRole("button", { name: "跳过引导" }));
    expect(onClose).toHaveBeenCalledOnce();

    fireEvent.keyDown(window, { key: "ArrowRight" });
    expect(screen.getByText("首页总览")).toBeInTheDocument();
    fireEvent.keyDown(window, { key: "ArrowLeft" });
    expect(screen.getByText("欢迎使用 CheckinBox")).toBeInTheDocument();

    fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(2);
  });

  it("目标元素存在时显示高亮框", () => {
    const target = document.createElement("div");
    target.className = "dash-hero";
    target.getBoundingClientRect = () =>
      ({
        left: 40,
        top: 60,
        right: 440,
        bottom: 180,
        width: 400,
        height: 120,
        x: 40,
        y: 60,
        toJSON: () => ({}),
      }) as DOMRect;
    document.body.appendChild(target);
    render(<FeatureTour onClose={vi.fn()} />);

    fireEvent.click(screen.getByRole("button", { name: "开始了解" }));
    const spot = document.querySelector<HTMLElement>(".tour-spotlight");
    expect(spot).not.toBeNull();
    expect(spot!.style.width).toBe("400px");
    target.remove();
  });
});
