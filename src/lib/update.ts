// 国内镜像仓库（Gitee）：清单在 update 分支，安装包按版本放在 Release 附件
export const GITEE_REPO = "skyblueee_1024/CheckinBox-Tools";

export function compareVersions(left: string, right: string): number {
  const parse = (value: string) =>
    value
      .trim()
      .replace(/^v/i, "")
      .split(/[^\d]+/)
      .filter(Boolean)
      .map((part) => Number.parseInt(part, 10))
      .filter((part) => Number.isFinite(part) && part >= 0);

  const a = parse(left);
  const b = parse(right);
  const length = Math.max(a.length, b.length);
  for (let i = 0; i < length; i += 1) {
    const x = a[i] ?? 0;
    const y = b[i] ?? 0;
    if (x > y) return 1;
    if (x < y) return -1;
  }
  return 0;
}

export function isVersionNewer(candidate: string, current: string): boolean {
  return compareVersions(candidate, current) > 0;
}

export function releasePageUrl(): string {
  // 国内用户打不开 GitHub Release 页，手动下载统一走 Gitee 镜像
  return `https://gitee.com/${GITEE_REPO}/releases`;
}

export function portableDownloadUrl(version: string): string {
  return `https://gitee.com/${GITEE_REPO}/releases/download/v${version}/CheckinBox_${version}_portable.exe`;
}

export function updateInstallKindLabel(
  kind: "nsis" | "msi" | "portable" | "macos"
): string {
  switch (kind) {
    case "nsis":
      return "安装版";
    case "msi":
      return "MSI 版";
    case "macos":
      return "macOS 版";
    default:
      return "便携版";
  }
}

export function shouldAutoCheck(
  lastCheckAt: number | undefined,
  intervalHours: number | undefined,
  nowMs = Date.now()
): boolean {
  const interval = Math.max(1, intervalHours || 6);
  const last = (lastCheckAt || 0) * 1000;
  return nowMs - last >= interval * 3600 * 1000;
}

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}
