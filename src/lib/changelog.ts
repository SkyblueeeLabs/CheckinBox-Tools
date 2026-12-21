import raw from "../../CHANGELOG.md?raw";

export interface ChangelogEntry {
  version: string;
  date: string;
  /** 该版本正文（Markdown，交给 ReleaseNotes 渲染） */
  notes: string;
}

/**
 * 解析 CHANGELOG.md：按 `## [版本] - 日期` 切段，保留原始 Markdown。
 * 版本顺序与文件一致（新版本在前）。
 */
export function parseChangelog(markdown: string): ChangelogEntry[] {
  const entries: ChangelogEntry[] = [];
  let current: ChangelogEntry | null = null;
  for (const line of markdown.replace(/\r\n/g, "\n").split("\n")) {
    const match = /^## \[v?([^\]]+)\](?:\s*-\s*(.+))?$/.exec(line.trim());
    if (match) {
      current = {
        version: match[1].trim(),
        date: (match[2] ?? "").trim(),
        notes: "",
      };
      entries.push(current);
      continue;
    }
    if (current) {
      current.notes += `${current.notes ? "\n" : ""}${line}`;
    }
  }
  return entries.map((entry) => ({ ...entry, notes: entry.notes.trim() }));
}

/** 随安装包内置的完整更新日志（来源于仓库根目录 CHANGELOG.md） */
export const CHANGELOG_ENTRIES: ChangelogEntry[] = parseChangelog(raw);
