import { fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import UpdateDialog, { type AvailableUpdate } from "../UpdateDialog";

const update: AvailableUpdate = {
  version: "0.2.1",
  currentVersion: "0.2.0",
  date: "2026-11-18",
  notes: "### 新增\n- 测试更新\n- **重要** 修复",
};

function renderDialog(over: Partial<Parameters<typeof UpdateDialog>[0]> = {}) {
  return render(
    <UpdateDialog
      open
      update={update}
      installKind="nsis"
      action="available"
      progress={0}
      onClose={vi.fn()}
      onUpdate={vi.fn()}
      onSkip={vi.fn()}
      onRestart={vi.fn()}
      onManualDownload={vi.fn()}
      {...over}
    />
  );
}

describe("UpdateDialog", () => {
  it("安装版显示版本、更新内容和立即更新", () => {
    renderDialog();
    const dialog = screen.getByRole("dialog", { name: "软件更新" });
    expect(within(dialog).getByText("v0.2.1")).toBeInTheDocument();
    expect(within(dialog).getByText("当前 v0.2.0")).toBeInTheDocument();
    expect(within(dialog).getByText("测试更新")).toBeInTheDocument();
    expect(within(dialog).getByText("重要")).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "立即更新" })).toBeEnabled();
    expect(within(dialog).getByRole("button", { name: "跳过此版本" })).toBeEnabled();
  });

  it("便携版不显示立即更新，改为下载新版", () => {
    renderDialog({ installKind: "portable" });
    expect(screen.getByRole("button", { name: "下载新版" })).toBeEnabled();
    expect(screen.queryByRole("button", { name: "立即更新" })).not.toBeInTheDocument();
    expect(screen.getByText(/不支持应用内更新/)).toBeInTheDocument();
  });

  it("macOS 版支持应用内立即更新", () => {
    renderDialog({ installKind: "macos" });
    expect(screen.getByRole("button", { name: "立即更新" })).toBeEnabled();
    expect(screen.queryByRole("button", { name: "下载新版" })).not.toBeInTheDocument();
    expect(screen.queryByText(/不支持应用内更新/)).not.toBeInTheDocument();
  });

  it("下载中显示进度并禁止关闭", () => {
    renderDialog({ action: "downloading", progress: 42 });
    expect(screen.getByText(/正在下载… 42%/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "关闭" })).toBeDisabled();
  });

  it("下载完成后显示重启", () => {
    const onRestart = vi.fn();
    renderDialog({ action: "ready", progress: 100, onRestart });
    const button = screen.getByRole("button", { name: "重启" });
    fireEvent.click(button);
    expect(onRestart).toHaveBeenCalled();
  });

  it("更新说明里的 PR / issue / 贡献者链接可点击并交给系统浏览器", () => {
    const onOpenLink = vi.fn();
    const url = "https://github.com/SkyblueeeLabs/CheckinBox-Tools/pull/8";
    const prUrl = "https://github.com/SkyblueeeLabs/CheckinBox-Tools/issues/9";
    renderDialog({
      onOpenLink,
      update: {
        ...update,
        notes:
          "### 新增\n- **账号备注**：感谢 [@Qc-qingci](https://github.com/Qc-qingci) 提交 [PR #8](" +
          url +
          ")\n- **轻量模式**：[issue #9](" +
          prUrl +
          ")",
      },
    });
    const prLink = screen.getByRole("link", { name: "PR #8" });
    expect(prLink).toHaveAttribute("href", url);
    fireEvent.click(prLink);
    expect(onOpenLink).toHaveBeenCalledWith(url);
    expect(screen.getByRole("link", { name: "@Qc-qingci" })).toHaveAttribute(
      "href",
      "https://github.com/Qc-qingci"
    );
    expect(screen.getByRole("link", { name: "issue #9" })).toHaveAttribute(
      "href",
      prUrl
    );
  });

  it("更新说明顶部的速览引用块渲染为独立摘要卡且不保留原始 > 前缀", () => {
    renderDialog({
      update: {
        ...update,
        notes:
          "> **涉及平台**：`WorkBuddy` · `讯飞 Loomy`\n" +
          "> **如何升级**：覆盖安装保留账号池。\n\n" +
          "### 平台与体验更新\n- **WorkBuddy**：认证域更新",
      },
    });
    const quote = document.querySelector("blockquote.update-note-quote");
    expect(quote).not.toBeNull();
    expect(quote?.textContent).toContain("涉及平台");
    expect(quote?.textContent).toContain("WorkBuddy");
    expect(quote?.textContent).not.toContain(">");
  });
});
