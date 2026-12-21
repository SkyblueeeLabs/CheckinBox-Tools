import { fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import ChangelogDialog from "../ChangelogDialog";
import { CHANGELOG_ENTRIES } from "../../lib/changelog";

const latest = CHANGELOG_ENTRIES[0];
const older = CHANGELOG_ENTRIES[1];

describe("ChangelogDialog（更新日志）", () => {
  it("默认展开最新版本并标记当前版本，可折叠/展开其他版本", () => {
    render(<ChangelogDialog currentVersion={latest.version} onClose={vi.fn()} />);
    const dialog = screen.getByRole("dialog", { name: "更新日志" });
    expect(within(dialog).getByText(`v${latest.version}`)).toBeInTheDocument();
    expect(within(dialog).getByText("当前版本")).toBeInTheDocument();
    const latestHead = within(dialog).getByRole("button", {
      name: new RegExp(`v${latest.version.replace(/\./g, "\\.")}`),
    });
    expect(latestHead).toHaveAttribute("aria-expanded", "true");

    // 旧版本默认收起
    const olderHead = within(dialog).getByRole("button", {
      name: new RegExp(`v${older.version.replace(/\./g, "\\.")}`),
    });
    expect(olderHead).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(olderHead);
    expect(olderHead).toHaveAttribute("aria-expanded", "true");
    expect(within(dialog).getAllByRole("listitem").length).toBeGreaterThan(0);
  });

  it("更新说明里的 PR / issue 链接交给系统浏览器打开", () => {
    const onOpenLink = vi.fn();
    render(
      <ChangelogDialog currentVersion={latest.version} onClose={vi.fn()} onOpenLink={onOpenLink} />
    );
    const dialog = screen.getByRole("dialog", { name: "更新日志" });
    fireEvent.click(within(dialog).getByRole("button", { name: /v0\.3\.5/ }));
    const prLink = within(dialog).getByRole("link", { name: "PR #8" });
    expect(prLink).toHaveAttribute(
      "href",
      "https://github.com/SkyblueeeLabs/CheckinBox-Tools/pull/8"
    );
    fireEvent.click(prLink);
    expect(onOpenLink).toHaveBeenCalledWith(
      "https://github.com/SkyblueeeLabs/CheckinBox-Tools/pull/8"
    );
  });

  it("Esc 与关闭按钮都会关闭弹窗", () => {
    const onClose = vi.fn();
    render(<ChangelogDialog currentVersion={latest.version} onClose={onClose} />);
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole("button", { name: "知道了" }));
    expect(onClose).toHaveBeenCalledTimes(2);
  });
});
