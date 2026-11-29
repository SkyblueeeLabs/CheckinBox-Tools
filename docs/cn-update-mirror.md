# 国内更新源方案：Gitee Releases 镜像 + 多源回退

> 状态：**客户端改造 + 发版同步脚本已完成（dry-run 通过）；待配置 GITEE_TOKEN 实跑 + 发 v0.2.5**（2026-11-29）
> 目标版本：v0.2.5 起

## 1. 问题

不开代理的国内用户，当前有四个环节全部依赖 GitHub：

| 环节 | 当前地址 | 断网后果 |
| --- | --- | --- |
| 更新清单 | `github.com/.../releases/latest/download/latest.json` | 检查不到新版本 |
| 安装包下载 | 清单内 `platforms.*.url`（GitHub Release 资产） | 检查到了也下不动 |
| 首页公告 | `skyblueeelabs.github.io/.../announcement.json` | 只剩安装包内置的旧公告 |
| 便携版下载 / 发布页 | GitHub Releases 页面 | 手动更新同样走不通 |

### 关键约束

Tauri updater 的 `endpoints` 在 `tauri.conf.json` 里配置、**编译进 exe**，前端 `check()` API 不支持运行时传入 endpoints。
也就是说：**一个版本发布后，它的更新源列表就无法远程修改**。第一版必须一次写全多个源，不能只挂一个 Gitee。

## 2. 方案总览

```
检查更新（设置里可选更新源，默认「自动」按顺序回退；每个源 30s 超时）
  默认顺序：
  ① Gitee 清单（update 分支 raw 文件）  → 安装包 URL 指向 Gitee Release 附件
  ② GitHub          latest.json      → 安装包 URL 指向 GitHub（有代理的用户兜底）

用户可强制：只用国内镜像 / 只用 GitHub（失败直接报错，不再回退）
```

### 已实测的 Gitee 事实（2026-11-29）

| 地址 | 结果 |
| --- | --- |
| `gitee.com/<owner>/<repo>/releases/download/<tag>/<file>` | ✅ 匿名可下，302 到 `foruda.gitee.com` |
| `gitee.com/<owner>/<repo>/raw/<branch>/<file>` | ✅ 匿名可读，302 到 `raw.giteeusercontent.com`，0.3s |
| `gitee.com/<owner>/<repo>/releases/latest/download/<file>` | ❌ 404，**Gitee 没有 latest 别名** |

因此**清单必须用固定 URL**：放在 Gitee 仓库的 `update` 分支（`raw/update/latest-cn.json`），
发版时更新这个文件；安装包仍按版本放在 Release 附件，URL 不变。

- 两份清单的 `version` / `notes` / `signature` 完全一致，只有资产 URL 前缀不同；
- 安装包签名由 `tauri-plugin-updater` 用 `pubkey` 校验，镜像只搬运字节，**镜像被篡改也无法安装**；
- 公告同样多源回退：国内源 → GitHub Pages → 安装包内置。

> 迁移窗口：v0.2.4 及更早的客户端只内置了 GitHub 源，收不到这次改造。
> v0.2.5 必须通过公告 / 镜像站引导用户手动下载一次；从 v0.2.5 起自动更新才对国内用户真正可用。

## 3. 客户端改动

### 3.1 更新源选择（新增设置项）

设置 → 软件更新新增「更新源」下拉，落盘到 `config.update.source`：

| 档位 | 值 | 行为 |
| --- | --- | --- |
| 自动（默认，推荐） | `auto` | 依次尝试 Gitee → GitHub，第一个有效清单生效 |
| 国内镜像 | `gitee` | 只请求 Gitee，失败直接报错 |
| GitHub | `github` | 只请求 GitHub，失败直接报错 |

- 普通用户不需要理解源的区别，默认「自动」零配置可用；
- 强制档位用于排查「哪边挂了」或减少不必要的探测；失败时 toast 展示错误，可切回「自动」再点「检查更新」。

### 3.2 运行时选源的实现方式

`tauri-plugin-updater` 的 `check()` **不支持运行时传 endpoints**（只有 `headers/timeout/proxy/target`），源列表原本只能编译进 exe。绕开方式：

1. 在 Rust 侧新增命令 `check_update(source: String)`：
   - `webview.updater_builder().endpoints(按 source 计算出的地址列表).timeout(30s)`；
   - `check()` 成功后，把 `Update` 放进 `resources_table()`，返回与插件一致的 metadata（`rid` / `currentVersion` / `version` / `date` / `body` / `rawJson`）；
   - 前端用 `new Update(metadata)` 还原成插件的 `Update` 实例，后续 `downloadAndInstall()` 仍走插件原生命令，**不需要重写下载/安装/进度事件**。
2. endpoints 常量放在 Rust 侧（`src-tauri/src/core/updater.rs`）；`tauri.conf.json` 的 `plugins.updater.endpoints` 同步改为 `[Gitee, GitHub]` 兜底。
3. `useUpdater` 的自动检查、手动检查、侧栏快捷检查统一走这个命令。

> **已实现（v0.2.5 待发版）**：`src-tauri/src/core/updater.rs`（源选择 + 检查）、
> `commands::check_update`、`useUpdater`、设置 →「软件更新 → 更新源」三档下拉。

### 3.3 双清单

`scripts/build-update-manifest.mjs` 增加参数（如 `--asset-base-url`），同一份签名、哈希生成两份清单：

| 文件 | 托管位置 | 资产 URL 前缀 |
| --- | --- | --- |
| `latest.json` | GitHub Release | `https://github.com/...` |
| `latest-cn.json` | Gitee 仓库 `update` 分支（raw，固定 URL） | `https://gitee.com/skyblueee_1024/CheckinBox-Tools/releases/download/v<版本>/...` |

### 3.4 公告多源

`src/components/HomeAnnouncement.tsx` 改为候选数组，依次尝试：

1. Gitee：`https://gitee.com/skyblueee_1024/CheckinBox-Tools/raw/master/site/announcement.json`
2. GitHub Pages：`https://skyblueeelabs.github.io/CheckinBox-Tools/announcement.json`
3. 失败时保持现有行为：安装包内置 `site/announcement.json`

> **已实现**：6 秒总超时，单源失败自动尝试下一个，成功后写入本地缓存。

### 3.5 便携版下载与发布页

`src/lib/update.ts` 的 `portableDownloadUrl()` / `releasePageUrl()` 已改为 Gitee 镜像地址；
`UpdateDialog` 里便携版/MSI 的「下载新版」与「打开发布页」都指向 Gitee。

### 3.6 失败兜底（建议）

- 检查全部源失败时，侧栏更新区域显示「更新源不可达，去镜像站手动下载」，链接到 Qoder 镜像站；
- 可选：把最近一次成功的源记到配置里，下次优先请求，减少无谓探测。

### 3.7 可选增强：远程可修复的源

在 Rust 侧用一个自定义 `check_update` 命令，通过 `UpdaterBuilder::endpoints()` 传「配置里的源 + 内置默认源」；
公告 JSON 增加 `updateEndpoint` 字段，公告拉取成功后写入配置。这样即使 Gitee 某天失效，
只要公告渠道还通，就能给存量客户端下发新源。**注意这是额外工作量，且需要先完成多源公告。**

## 4. 发版流程改动

日常同步：`.github/workflows/gitee-mirror.yml` 在每次 push `master` 时单向强制同步 master，
README / 官网静态资源 / 公告 JSON 会立刻反映到 Gitee（不碰 `update` 分支与 Release）。

`release.yml` 已加入两步（未配置 `GITEE_TOKEN` 时自动跳过，不影响 GitHub 主发布）：

- `Stage Gitee mirror assets`：把安装包 / `.sig` / MSI / 便携版 / 校验和收拢到 `gitee-assets/`；
- `Sync Gitee mirror`：生成 `latest-cn.json` → 调 `scripts/sync-gitee-release.mjs`：
  0. **强制同步 master + tag**：镜像仓库是单向的，CI 用 token 把当前 commit 覆盖成 Gitee 的 `master`，再推同名 tag（不再需要手动同步）；
  1. 确保 `update` 分支存在；
  2. 确保 `v<版本>` 的 Release 存在（不存在则创建）；
  3. 上传附件（同名已存在则跳过，可重复执行）；
  4. 把 `latest-cn.json` 写到 `update` 分支根目录；
  5. HEAD 校验清单与安装包直链。
- 发布顺序：**Gitee 同步成功后才把 GitHub Release 从 draft 改成公开**；Gitee 失败则 workflow 失败，GitHub 保持 draft。

需要的仓库 Secrets：

| Secret | 说明 |
| --- | --- |
| `GITEE_TOKEN` | Gitee 私人令牌，需要 `projects` 权限（建 Release / 传附件 / 写文件） |
| `GITEE_OWNER` | 可选，默认 `skyblueee_1024` |
| `GITEE_REPO` | 可选，默认 `CheckinBox-Tools` |

本地演练（不经过 GitHub CI，直接对 Gitee 跑一次）：

```powershell
$env:GITEE_TOKEN = "<令牌>"
node scripts/sync-gitee-release.mjs --tag v0.2.4 --version 0.2.4 --assets-dir gitee-assets --manifest latest-cn.json --notes-file latest-notes.md --dry-run
```

去掉 `--dry-run` 即真实上传；`gitee-assets/` 里放安装包、`.sig`、便携版、`SHA256SUMS.txt`，`latest-cn.json` 用
`build-update-manifest.mjs --asset-base-url https://gitee.com/skyblueee_1024/CheckinBox-Tools/releases/download/v0.2.4` 生成。

### 安全与一致性

- 两份清单的 `signature` 必须来自同一个 `.sig` 文件，不允许重新签名；
- `SHA256SUMS.txt` 三处一致；
- 若 Gitee 上传失败，workflow 不应把 GitHub Release 置为公开（或至少打出醒目标记）。

## 5. Gitee 风险与应对

### 5.1 审核 / 合规

- Gitee 对公开仓库内容有主动处置权。本项目文案涉及「自动签到、调用客户端非公开接口、代领积分」，容易被判定为灰产类工具，可能被隐藏仓库、下架 Release 附件或限制账号。
- 应对：
  - 使用**独立的 releases-only 公开仓库**（只放 Release 附件和公告 JSON，不放源码），把暴露面与源码仓库隔开；
  - Release 说明、仓库简介保持中性措辞（避免"代签、破解、薅羊毛"等字眼）；
  - GitHub 始终是主发布渠道，Gitee 只做镜像。

### 5.2 大小 / 限流

- Gitee 免费版对单附件大小、仓库总容量、附件匿名下载频次都有限制（具体数值以 Gitee 当前规则为准，实施前需实测）；
- 集中下载可能触发登录要求、验证码或限速，表现为「检查到更新但下载失败」；
- 应对：安装包本身只有 3–5MB，压力不大；但仍建议**保留第二个国内源**（对象存储或 Qoder 镜像站），且清单优先放在直链静态文件上。

### 5.3 直链格式

- 已实测（2026-11-29）：`/releases/download/<tag>/<file>` 匿名可下；**`/releases/latest/download/<file>` 返回 404**，
  所以清单固定在 `update` 分支 raw 文件上；
- 应对：发版 workflow 增加 HEAD 探测；客户端多源回退保证单点失效不影响整体。

## 6. 需要的输入（实施前确认）

- [x] Gitee 仓库：`skyblueee_1024/CheckinBox-Tools`（公开、`master`、已有 v0.2.4 tag、暂无 Release）；
- [ ] 具有仓库写权限的私人令牌（写入 GitHub Secrets，**不要提交到仓库**）；
- [ ] 在 Gitee 建 `update` 分支（只放 `latest-cn.json`，镜像同步不会覆盖它）；
- [ ] 第二个国内源选型：对象存储（OSS/COS）或复用 Qoder 镜像站（建议至少留一个，源列表编译进 exe 后无法远程替换）；
- [ ] 是否要做 3.7 的「公告下发更新源」远程修复能力；
- [ ] 更新源选择器的默认档位确认（已按「自动」实现）。

## 7. 验收清单

- [x] 客户端可运行时选源（自动 / 国内镜像 / GitHub），默认自动；
- [x] 公告 Gitee → GitHub Pages 多源回退；
- [x] 便携版下载 / 发布页指向 Gitee；
- [ ] 断网（仅屏蔽 github.com）环境下：启动 1 分钟后能检查到新版本；
- [ ] 断网环境下：安装包能从国内源下载并通过签名校验、重启生效；
- [ ] 断网环境下：首页公告能拉到最新内容（不是安装包内置的旧公告）；
- [ ] 国内源与 GitHub 源返回的版本/签名/哈希一致；
- [ ] Gitee 直链失效时自动回退到 GitHub，检查与下载都不中断（可用 hosts 屏蔽模拟）；
- [ ] 便携版「下载新版」按钮在断网环境下指向可达镜像；
- [ ] 更新源切换为「仅 GitHub」时不再请求 Gitee，切回「自动」后恢复回退；
- [ ] 选源失败时的提示文案正确。
