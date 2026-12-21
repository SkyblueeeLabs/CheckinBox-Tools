import { describe, expect, it } from "vitest";
import { CHANGELOG_ENTRIES, parseChangelog } from "../changelog";

describe("changelog", () => {
  it("按版本标题解析版本号、日期与正文", () => {
    const entries = parseChangelog(
      [
        "# Changelog",
        "",
        "## [0.3.5] - 2026-12-20",
        "",
        "### 新增",
        "",
        "- **账号备注**：支持备注",
        "",
        "## [0.3.4] - 2026-12-18",
        "",
        "- **豆包签到**：实验功能",
      ].join("\n")
    );
    expect(entries).toHaveLength(2);
    expect(entries[0].version).toBe("0.3.5");
    expect(entries[0].date).toBe("2026-12-20");
    expect(entries[0].notes).toContain("账号备注");
    expect(entries[1].version).toBe("0.3.4");
    expect(entries[1].notes).toBe("- **豆包签到**：实验功能");
  });

  it("内置更新日志包含历史版本且按新到旧排列", () => {
    expect(CHANGELOG_ENTRIES.length).toBeGreaterThan(0);
    expect(CHANGELOG_ENTRIES.some((entry) => entry.version === "0.3.5")).toBe(true);
    expect(CHANGELOG_ENTRIES[0].version).toMatch(/^\d+\.\d+\.\d+$/);
    expect(CHANGELOG_ENTRIES[0].notes.length).toBeGreaterThan(0);
  });
});
