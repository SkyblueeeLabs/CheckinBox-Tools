import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

function parseArgs(argv) {
  const args = {};
  for (let i = 0; i < argv.length; i += 1) {
    const token = argv[i];
    if (!token.startsWith("--")) continue;
    const key = token.slice(2);
    const value = argv[i + 1];
    if (!value || value.startsWith("--")) {
      args[key] = "true";
      continue;
    }
    args[key] = value;
    i += 1;
  }
  return args;
}

const args = parseArgs(process.argv.slice(2));
const packageVersion = JSON.parse(
  fs.readFileSync(path.join(root, "package.json"), "utf8")
).version;
const version = String(args.version || packageVersion).trim();
const changelogPath = path.resolve(
  root,
  args.file || "CHANGELOG.md"
);
const outputPath = args.output ? path.resolve(root, args.output) : null;
const releaseBodyPath = args["release-body"]
  ? path.resolve(root, args["release-body"])
  : null;

const escapeRegex = (value) => value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const header = new RegExp(`^## \\[v?${escapeRegex(version)}\\](?:\\s*-.*)?$`);
const lines = fs.readFileSync(changelogPath, "utf8").replace(/\r\n/g, "\n").split("\n");
const start = lines.findIndex((line) => header.test(line.trim()));
if (start < 0) {
  throw new Error(`CHANGELOG.md 缺少 ${version} 的版本段落`);
}

let end = lines.length;
for (let i = start + 1; i < lines.length; i += 1) {
  if (/^##\s+\[/.test(lines[i].trim())) {
    end = i;
    break;
  }
}

const body = lines.slice(start, end).join("\n").trim();
if (!body) {
  throw new Error(`CHANGELOG.md 的 ${version} 段落为空`);
}

function buildReleaseBody(notes, ver) {
  const tag = ver.startsWith("v") ? ver : `v${ver}`;
  const cleanVer = ver.replace(/^v/, "");
  return [
    notes,
    "",
    "---",
    "",
    "### 获取安装包",
    "",
    "| 系统 | 推荐包 | 适用说明 |",
    "|---|---|---|",
    `| **Windows 10 / 11** | \`CheckinBox_${cleanVer}_x64-setup.exe\` | **推荐**，支持应用内自动更新 |`,
    `| **Windows 便携** | \`CheckinBox_${cleanVer}_portable.exe\` | 免安装单文件，不自动安装更新 |`,
    `| **Windows MSI** | \`CheckinBox_${cleanVer}_x64_zh-CN.msi\` | 企业 / 静默部署 |`,
    `| **macOS（M 系列）** | \`CheckinBox_${cleanVer}_arm64.dmg\` | 拖入「应用程序」，后续升级走应用内更新（暂不支持 Intel） |`,
    "",
    `- 国内免代理：[Gitee Release](https://gitee.com/skyblueee_1024/CheckinBox-Tools/releases/tag/${tag}) · [官网镜像站](https://2i6tw9xlniltg.space.mcode.cn/#download)`,
    "- 附件里的 `*.sig`、`*.app.tar.gz`、`latest.json` 为自动更新元数据，**无需手动下载**；校验文件见 `SHA256SUMS.txt`。",
    "",
    "<details>",
    "<summary>首次运行遇到 Windows / macOS 安全拦截？点此展开放行步骤</summary>",
    "",
    "安装包暂未做商业代码签名，首次启动可能触发系统提示：",
    "- **Windows（SmartScreen）**：点 **「更多信息」→「仍要运行」** 即可。",
    "- **macOS（Gatekeeper）**：到 **「系统设置 → 隐私与安全性」** 点 **「仍要打开」**，或在终端执行：",
    "  ```bash",
    "  xattr -dr com.apple.quarantine /Applications/CheckinBox.app",
    "  ```",
    "",
    "</details>",
    "",
    "遇到异常或希望接入新平台，欢迎到 [GitHub Issues](https://github.com/SkyblueeeLabs/CheckinBox-Tools/issues) 提反馈。",
  ].join("\n");
}

if (outputPath) {
  fs.mkdirSync(path.dirname(outputPath), { recursive: true });
  fs.writeFileSync(outputPath, `${body}\n`, "utf8");
  console.log(`release notes written to ${outputPath}`);
} else if (!releaseBodyPath) {
  process.stdout.write(`${body}\n`);
}

if (releaseBodyPath) {
  fs.mkdirSync(path.dirname(releaseBodyPath), { recursive: true });
  fs.writeFileSync(releaseBodyPath, `${buildReleaseBody(body, version)}\n`, "utf8");
  console.log(`release body written to ${releaseBodyPath}`);
}
