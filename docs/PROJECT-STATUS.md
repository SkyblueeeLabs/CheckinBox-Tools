# CheckinBox —— 项目现状与交接

> 这份文档面向**接手这个项目的人或 AI**。目标是：读完它 + `README.md`，就能在没有
> 原作者在场的情况下继续开发、排查、发布。
>
> 最后更新：2026-12-07 · 版本 `0.3.0` · 主线 `master`（macOS 支持已并入 master）

---

## 1. TL;DR

- **是什么**：Windows 桌面工具（Tauri 2 + React 18 + Rust），把本机已登录的 AI 编程客户端
  接进来，统一看积分 + 按平台自己的活动刷新时刻自动签到 + 看流水和趋势。
- **现在能跑**：**8 个平台**接入完成 —— 自动签到：WorkBuddy、MiniMax Code、Trae CN、
  CodeArts（华为码道）、Qoder CN（排在自动签到区最后，免费老用户已停发但新注册 / 付费
  用户每日可领）；需手动领取（只展示 + 提醒）：豆包、ZCode；仅查看额度：妙手。
  账号接入 / 签到 / 积分 / 趋势 / 流水全部打通，能出独立 exe 和 NSIS/MSI 安装包。
- **0.3.0（2026-12-07，待发布）**：界面全面翻新——浅色 / 深色双主题、晨光蛋托封面、
  精致微交互与 macOS 沉浸式标题栏；账号迁移兼容 Cockpit Tools，多平台积分统一分组展示。
- **0.2.10（2026-12-05，已发布）**：额度到期徽标与 7 天提醒；修复 WorkBuddy 5.12+ 本机导入与
  镜像更新签名校验失败。
- **0.2.9（2026-12-04，已发布）**：正式支持 macOS（Apple Silicon），dmg 分发；修复 Trae 多账号
  签到设备号冲突、MiniMax Code 自动拉起客户端续期与积分分页统计。
- **0.2.8（2026-12-03，已发布）**：紧急修复——换号后无法在 WorkBuddy 分组新建会话：
  迁移漏了分组表归属 + `deleted_at=-1` 哨兵未识别（上游 cockpit-tools 同样存在，均未修）。
- **0.2.7（2026-12-03，已发布）**：Trae CN 换号**保留聊天记录**（默认开启）、**换电脑迁移账号**
  （加密导出 / 预览导入 / cockpit 兼容包）；修复 Trae 切号未登录、会话不可见、账号重复与导出丢 uid；
  账号池写入加三道保护；设置「说明」重写。
- **0.2.6（2026-11-30，已发布）**：CodeArts（华为码道）支持**浏览器授权多账号**与
  **一键切换客户端账号**；每个号独立凭据、独立续期，客户端切到别的号不影响其他号签到；
  切走前捕获客户端最新整份会话，避免共用 `refresh_token` 互相挤掉。修复豆包领取后
  剩余积分显示为 0（千分位数字解析失败）。README 明确区分官网 / 国内镜像站 / Gitee 下载，
  镜像站目录改为 `site-mirror/` 且不再纳入版本库。
- **0.2.5（2026-11-29，已发布）**：修复新版本检测被 6 小时间隔挡住
  （启动 1 分钟后必查一次，挂机每 30 分钟复查间隔）；更新源可选（自动 / Gitee 国内镜像 /
  GitHub，自动优先 Gitee、失败回退 GitHub）；侧栏左下角快捷「检查更新」；公告多源
  （Gitee → GitHub Pages → 内置）并支持换行完整显示；便携版下载与发布页改指 Gitee；
  发版流程同步 Gitee Release 与 `update` 分支清单。**v0.2.4 及更早版本没有多源能力，
  需要手动下载一次 v0.2.5。**
- **0.2.4（2026-11-29，已本地提交、待 push）**：CodeArts（华为码道）整条接入
  （自动领每日 50 积分 + 积分套餐余额 + 登录态自动续期 + 改名与图标）；ZCode 多账号、
  周末福利探测、多模型额度；默认全平台三处显示；Qoder CN 归入自动签到（排最后）；
  WorkBuddy 换号同步放行 junction；文档与官网截图按三区分组刷新。见 §9 顶部。
- **MiniMax 链路已加固**（2026-11-12）：客户端运行态三态守卫、多代备份可回滚、
  设备授权导入锚定登录态路径；人工回归全项通过。设计与实施记录见 `docs/minimax-hardening/`。
- **最大不确定性**：所有接口都是**客户端内部非公开接口**，没有文档、没有契约、随时可能变。
  代码里每处协议都写了实测结论，改之前先读注释。
- **最需要注意的约束**：`master` 仍是**纯 Windows** 项目（凭据用 DPAPI 加密）；macOS 适配在
  `feat/macos` 分支推进，进度以 `docs/PLATFORM-MATRIX.md` 为准，合并前不得影响 Windows 发版。
- **数据目录**：2026-10-29 起为 `%APPDATA%\CheckinBox\`，旧目录 `AgentCheckinTools`
  首次启动时自动复制迁移（见 §5 / §7）。

---

## 2. 定位与边界

**做**：本机客户端的登录态复用、每日领取、积分/趋势展示、自动调度、签到流水、
客户端换号、系统托盘常驻。当前 **8 个平台**接入（自动签到 5：WorkBuddy / MiniMax /
Trae CN / CodeArts（华为码道）/ Qoder CN（排最后）；需手动领取 2：豆包 / ZCode；
仅查看额度 1：妙手），按「能不能自动领」三区分组展示；自动更新（NSIS 安装版，
2026-11-18 接入）。

**不做**（刻意的）：

- ~~不做 Trae~~ → 2026-11-17 起已接入 Trae CN；多账号与换号在后续阶段补。
- **不代签豆包**：官方活动页要求前端 SDK 生成风控字段（`710010702`），只展示 + 提醒。
- **不代领 ZCode**（周末 WEEKEND BUILD / Start Plan 每日额度）：要过阿里云验证码，
  验证码只在官方客户端渲染进程里生得出来；也**不做**工具内一键切号（见 §8.15）。
- **码道凭据**：本机导入只在客户端没运行时续期并回写登录文件；浏览器授权的账号用工具自己保存的独立凭据，并支持一键切号（关客户端 → 备份 → 写回 `secretStorage` → 启动，见 §6）。
- 不做「每个账号一份隔离的客户端 userData」—— 那是更大的架构改动（见 `core/launcher.rs` 顶部注释）。
- 不做云端同步 / 多机共享 —— 凭据 DPAPI 加密天然绑定本机本用户。
- 自动更新不覆盖便携版/MSI 版：只提示下载新版；只有 NSIS 安装版走自动安装。

---

## 3. 完成度清单

| 功能 | 状态 | 入口 |
|---|---|---|
| 平台适配器抽象（`Provider` trait；新增平台还要在 `AppState::new` 和 `commands.rs` 几处 `matches!` 登记） | ✅ | `src-tauri/src/core/provider.rs` |
| MiniMax Code：本机导入 / 状态 / 领取 / 积分 | ✅ 真机验证 | `providers/minimax.rs` |
| Qoder CN：本机客户端导入 / 设备授权 / 活动领取 / 积分 / 真实昵称 / token 自动续期 | ✅ 真机验证 | `providers/qoder.rs` |
| 妙手：本机导入 / 积分（**无每日签到**） | ✅ 真机验证 | `providers/miaoshou.rs` |
| WorkBuddy（CodeBuddy）：Cockpit 账号库多账号导入 / 本机客户端导入 / 积分 / 签到（当前账号域未开活动时如实显示） | ✅ 真机验证（4 账号积分正常） | `providers/workbuddy.rs` |
| ZCode（智谱 Z.ai）：本机导入 / 多账号池 / **余额展示 + 领取提醒**。**刻意不代领** —— 周末 WEEKEND BUILD 与每日 Start Plan 额度的领取要过阿里云验证码，只有官方客户端的 Electron 渲染进程能生成；切号也用它自带的「设置 → 模型供应商 → Coding Plan → 切换账号」 | ✅ 真机验证（解密 + 余额/预览/营销位接口已通，池内 2 账号各自查额度） | `providers/zcode.rs` |
| ZCode 领取提醒（每轮先看营销位 `marketing/touch`，命中 `zcode_plan` 才标可领取并用 `billing/balance` 交叉验证；每天每账号一条） | ✅ 接口已通 | `commands.rs::notify_claim_reminder` |
| 豆包（Doubao）：本机导入（多账号 sessionid）/ 额度与签到状态 / 只展示 + 提醒 | ✅ 真机验证；代签被官方风控固定拦截（`710010702`），已放弃代签 | `providers/doubao.rs` |
| CodeArts（华为码道，客户端 `CodeArts.exe`）：本机导入（Electron secretStorage）/ 浏览器授权多账号（OAuth2 + PKCE + DPoP，每号独立 refresh_token）/ 一键切号（写回 `{session, loginContext}`）/ 每日 50 积分自动领取 / 积分套餐余额 / 登录态自动续期 | ✅ 本机导入、浏览器授权、A↔B 切号均真机验证（切号后客户端日志用目标账号 AK 签名） | `providers/codearts.rs`、`core/client_switch.rs` |
| 平台三区分组（自动签到 / 需手动领取 / 仅查看额度；侧栏拖拽换区或设置里三选一，`config.claimModes`） | ✅ 有前端测试 + 真机验证 | `lib/groups.ts`、`Sidebar.tsx`、`AgentGroupPanel.tsx`、`config.rs` |
| 凭据 DPAPI 加密落盘 | ✅ | `core/dpapi.rs` + `core/store.rs` |
| Electron safeStorage（OSCrypt v10）加解密 | ✅ 有单测 + selftest roundtrip | `core/os_crypt.rs` |
| 账号池（多账号 / 当前账号 / 移除） | ✅ | `core/store.rs`、`core/config.rs` |
| 按 agent 独立的自动签到（开关 + 时间窗） | ✅ | `core/scheduler.rs`、`commands.rs::scheduler_loop` |
| 确定性随机错峰 + 窗内补跑 + 时间窗变更重排 | ✅ 有单测 | `core/scheduler.rs` |
| 自动同步（每 agent 间隔 + 跨天强制） | ✅ | `commands.rs::sync_one` / `scheduler_loop` |
| 签到流水（按月 JSONL，按 agent 过滤） | ✅ | `core/logging.rs`、`components/LogPanel.tsx` |
| 积分趋势（快照 + 迷你图 + 悬浮数值） | ✅ | `core/quota_history.rs`、`components/TrendLine.tsx` |
| 积分预警阈值（低于阈值标红） | ✅ | `config.rs::alert_threshold_of` |
| 客户端换号（关客户端→捕获→写入→启动） | ✅ **五个平台**（Qoder / WorkBuddy / MiniMax / Trae / CodeArts；Qoder 走 safeStorage 解密重加密；WorkBuddy 5.6+ 走共享 auth 文件的官方加密信封读写、5.6 前走 state.vscdb secret 键；MiniMax 写前强制保活；CodeArts 写回 `{session, loginContext}`，旧 `codearts-agent` 凭据需重新授权）；ZCode 单账号，无换号入口 | `core/client_switch.rs`、`core/wb_session.rs`、`commands.rs::switch_cred_guard` |
| 换号会话保留（WorkBuddy 迁移开关；Qoder 本机会话与工作区目录默认共享、切号不搬库；**Trae 按账号隔离、库加密，2026-12-02 起支持「挂到目标账号」迁移**） | ✅ 有 WorkBuddy 合并与备份测试；Trae 页级加解密 / 归属改写单测 + 真机临时副本端到端 | `core/chat_sync.rs`、`core/trae_key.rs`、`core/trae_db.rs`、`core/trae_session.rs` |
| 换电脑迁移账号（导出 / 导入，口令加密 + cockpit 兼容包） | ✅ 7 条单测（加解密往返、篡改拒绝、版本拒绝、cockpit 映射、白名单、薄凭据、裸数组）+ 真机账号池往返 | `core/transfer.rs`、`commands.rs`、`components/TransferDialog.tsx` |
| 历史备份管理（设置页 tab：按平台列出每次换号备份，逐条/按天批量删除） | ✅ 有前端测试（只列 `_backups`，账号归档不可删） | `components/BackupPanel.tsx` |
| 换号前检测客户端是否在运行（运行则拦截） | ✅ 已实测（Toolhelp32 快照） | `core/launcher.rs::client_process_state`（三态）、`is_running`（布尔兼容层） |
| 自动更新（NSIS 安装版） | ✅ v0.1.0→v0.2.0 覆盖安装、安装形态识别、`latest.json` 签名清单已验证；v0.2.5 起多源（Gitee 优先 / GitHub 兜底）与运行时选源，Gitee 端到端待发版复验 | `tauri-plugin-updater`、`core/updater.rs`、`scripts/build-update-manifest.mjs`、`scripts/sync-gitee-release.mjs`、`components/UpdateDialog.tsx`、`docs/auto-update.md`、`docs/cn-update-mirror.md` |
| MiniMax 客户端运行态守卫（三态 `Running`/`Absent`/`Unknown`，未知按「可能在跑」处理，不顶掉客户端 RT）；401 且本地会话就是本号但客户端没在跑时**自动拉起客户端**等它自己续期（30 秒，失败关回去），不自己刷 RT | ✅ 有单测 | `core/launcher.rs`、`providers/minimax.rs::allow_self_refresh`、`kick_client_for_fresh_token` |
| MiniMax 换号备份改成**多代成组**（`auth.json` + `auth-state.json` 同代，可列出/回滚/删除/裁剪） | ✅ 有单测 | `core/client_backup.rs`、`commands.rs` |
| MiniMax 设备授权导入记录客户端登录态路径（`auth_file`，只记路径不取凭据） | ✅ | `providers/minimax.rs::local_auth_path` |
| 客户端 exe 动态定位（App Paths 注册表 + 目录扫描 + 兜底） | ✅ 已实测 | `core/launcher.rs` |
| 客户端当前登录账号检测（只读） | ✅ 六个平台（Qoder 优先解密 auth.v1.dat；WorkBuddy 读 state.vscdb；Trae 读 storage.json；CodeArts 解 secretStorage；ZCode 单账号，返回 None） | `core/client_switch.rs::detect` |
| 设置页（卡片默认收起，点标题展开；同步 / 调度 / 关闭行为 / 数据 / 说明） | ✅ 有前端测试 + 真机验证 | `SettingsPanel.tsx` |
| 动效规范（统一缓动、<300ms、prefers-reduced-motion、@starting-style 入场） | ✅ 真机验证（computed style + 媒体模拟） | `styles.css` |
| 签到记录（默认收起，点标题展开；标题旁显示条数） | ✅ 有前端测试 | `LogPanel.tsx` |
| 系统托盘（提醒与未读数、签到记录、设置、立即签到和同步、显示与隐藏窗口、退出） | ✅ | `tray.rs` |
| 开机自启 + 静默驻留（登录后 `--silent` 进托盘，不弹窗） | ✅ 真机验证（注册表 + 进程/窗口） | `tauri-plugin-autostart`、`lib.rs` |
| 应用内提醒（失败、低额度、7 天内到期、可领取、托盘任务结果） | ✅ 支持本地留存、标为已读和发送测试提醒 | `notifications.rs`、`NotificationsDialog.tsx` |
| 积分到期（首页 7 天内到期列表 + 账号卡徽标 + 详情「最近到期」+ 批次到期日） | ✅ 真机对照多平台接口验证（码道取 `package_credit_expiring_amount`，显示「N 即将到期」） | `lib/expiry.ts`、`QuotaCard.tsx`、`DashboardPanel.tsx`、`AccountCard.tsx` |
| Qoder 每日领取记录（签到日志回填，领取时间 + 30 天到期） | ✅ 真机验证（10 批回填） | `commands.rs::qoder_tracked_grants`、`QuotaCard.tsx` |
| 妙手「下次刷新」独立展示（本地时区） | ✅ 真机验证 | `Quota.refresh_at_ms`、`QuotaCard.tsx` |
| 关闭窗口行为（每次询问 / 最小化到托盘 / 直接退出，可记住选择） | ✅ 真机验证 | `lib.rs` + `CloseConfirmDialog.tsx`、`SettingsPanel.tsx` |
| 前端事件通道（签到进度 toast / 自动同步刷新 / 关闭确认） | ✅ 真机验证（此前缺少 capabilities，事件被 ACL 静默拒绝） | `src-tauri/capabilities/default.json` |
| 首页总览（全局指标卡 + 各 agent 积分卡，默认落地页） | ✅ | `DashboardPanel.tsx` |
| 福利画像（各 agent 卡片：**单账号**每天多少 / 自动还是需手动 / 节奏与时间窗） | ✅ 前端单测；数量为实时（**单账号**今日积分，各账号不同时给区间；多账号合计放悬浮说明；ZCode 取 Start Plan 每日额度并按模型拆开），节奏为平台规则（`lib/welfare.ts`）；福利条目固定顺序为 每日 → 新用户 → 注册 → 每月 → 周末活动 → 周期加成 | `lib/welfare.ts`、`DashboardPanel.tsx`；qoder 已领取时也上报当天积分（`Cycle::Claimed(points)`） |
| 侧栏 agent 拖拽调序（pointer 自实现；顺序落盘 config.agentOrder） | ✅ 有单测 | `config.rs::sort_provider_ids`、`Sidebar.tsx` |
| 浮动卡跟手 DOM 直改（绕过 setState 帧延迟，漂移实测 ±1px） | ✅ | `Sidebar.tsx` |
| 账号小卡片（收起关键信息 + 点击展开详情） | ✅ 有前端测试 | `AccountCard.tsx` |
| 签到记录 id 副名字 + 每 agent 打码开关 + 按 id 解析当前名字 | ✅ 有前端测试 | `LogPanel.tsx`、`lib/mask.ts` |
| 命令行入口（`--selftest` / `--import-local` / `--device-auth` / `--switch-client`） | ✅ | `main.rs` |
| 独立 exe / NSIS / MSI 打包 | ✅ | 见 README「快速开始」 |
| 单元测试 | ✅ Rust **152 passed / 0 failed / 21 ignored**（诊断测试默认跳过）；前端 **159 passed** | `cargo test --lib`、`npx vitest run` |
| 前端自动化测试 | ✅ 159 个（分组聚合与三区分档 + 账号卡/签到记录渲染/折叠 + 聊天同步开关 + 设置页 tab/折叠/关闭行为/通知开关 + 关闭确认框 + 备份管理 + 到期计算/到期文案/总览到期列表 + Qoder 本地批次 + ZCode 不代领与新用户/周末福利 + 码道福利口径） | `npm test` |
| CI | ✅ GitHub Actions：`windows` 全量测试 + `macos` 编译检查与 `cargo test --lib`（已转为硬门禁，mac 任务不再 `continue-on-error`） |

---

## 4. 架构地图

### 4.1 分层

```
┌─ 前端 React（src/）─────────────────────────────────────┐
│  App.tsx  全局状态；调 invoke；45s 轮询；订阅事件        │
│  components/  纯展示 + 回调，不含业务逻辑                │
│  lib/api.ts   invoke 封装 + 事件订阅（唯一出口）          │
└──────────────────────┬──────────────────────────────────┘
                       │ Tauri IPC（34 个命令）
┌──────────────────────▼──────────────────────────────────┐
│  commands.rs  命令层 + 调度器后台循环（30s 一轮）         │
│    · 组装 Overview（前端一次拿全）                        │
│    · run_checkin：查状态 → 需要才领取                     │
│    · sync_one：刷新状态 + 积分快照 + 账号资料             │
└──────────────────────┬──────────────────────────────────┘
┌──────────────────────▼──────────────────────────────────┐
│  core/   领域层：provider 抽象 / store / config /         │
│          scheduler / logging / quota_history /            │
│          client_switch / chat_sync / launcher /           │
│          dpapi / tz / paths                               │
└──────────────────────┬──────────────────────────────────┘
┌──────────────────────▼──────────────────────────────────┐
│  providers/   平台实现：minimax.rs / qoder.rs / miaoshou.rs /  │
│               workbuddy.rs / trae.rs / doubao.rs / zcode.rs /  │
│               codearts.rs                                      │
│  （只依赖 core::provider 的 trait，互不感知）              │
└──────────────────────────────────────────────────────────┘
```

**关键约定**：上层只依赖 `Provider` trait（`core/provider.rs`）。
新增平台 = 在 `providers/` 加一个实现 + 在 `providers/mod.rs::all()` 登记，
`core/`、`commands.rs`、前端都不用改（图标除外，见 §11）。

### 4.2 数据流（一次签到）

```
scheduler_loop（30s）
  → 跨天？roll_over 重排计划（按各 agent 的时间窗）
  → 该账号今天没处理 && now >= 计划分钟 && now <= 窗口结束？
      → run_checkin(provider.status → 需要则 provider.claim)
      → record_result：落流水 + 广播 checkin-progress 事件给前端
  → 按 agent 间隔到点？sync_one（状态 + 积分快照 + 资料）
      → 广播 accounts-synced 事件 → 前端 refresh()
```

### 4.3 前端状态

`App.tsx` 一个 `overview` 对象装下所有东西（providers / accounts / agents / 汇总），
由后端 `overview` 命令一次组装。前端不做数据合并，只做展示和乐观更新
（改阈值/时间窗时先改本地再落盘）。

---

## 5. 关键设计决策

| 决策 | 原因 | 影响 |
|---|---|---|
| **凭据用 DPAPI 加密** | token 不能明文落盘 | 数据绑本机本用户；换机器要重新导入 |
| **生产构建必须带 `custom-protocol` 特性** | 不带则界面不嵌入 exe，运行时连 devUrl（localhost:5173）→「localhost 拒绝连接」错误页 | lib.rs 有 compile_error 护栏（release 且无特性 = 直接编译失败）；tauri-cli 2.12+ 不再自动带，必须显式：`npx tauri build --no-bundle --features custom-protocol` 或 `cargo build --release --features custom-protocol` |
| **MiniMax 凭据双通道保鲜** | 当前登录账号由客户端自己续期（工具只捕获，不动它的 RT）；非当前登录账号只能靠自己存着的 RT 续 | 见 `commands.rs::ensure_fresh_cred`：按账号加锁 → 重读池 → 刷新 → 落盘 → 解锁 |
| **401 时立即强制 RT 刷新抢救** | 上游会提前吊销 token（客户端切号/重新登录作废旧会话）：`expires_at_ms` 未到也会 401，等到期刷新是等不来的（2026-10-27 实测） | `providers/minimax.rs::request_with_retry`：非当前登录 401 → 先采纳池内新凭据（防重复轮换）→ 否则强制刷新并落盘 → 新 token 重试一次；仍 401 才报「需重新导入」 |
| **调度配置按 agent 独立，无全局时间窗** | Qoder 每天 10:00 才刷新活动，其他平台是自然日 | 每个平台可以配不同窗口；UI 里配置嵌在各 agent 面板顶部 |
| **确定性随机分钟偏移**（FNV-1a of `date:key`） | 多账号同时打同一上游容易被风控 | 同账号同一天重启后计划不变，可复现 |
| **时间窗内补跑 + 窗变更重排** | 晚启动不该整天漏签；改窗口后旧计划会失效 | `scheduler.rs::roll_over` 会清掉「已处理」标记 |
| **错过时间窗补签**（2026-11-18） | 软件没开时窗口会整段错过 | 全局开关默认开；窗口结束后每账号每天补跑一次；失败也记补过，避免 30 秒重试；窗口未开始的平台不提前签 |
| **自动更新走 Tauri updater + latest.json**（2026-11-18） | 旧版没有更新模块，不能远程推策略 | NSIS 安装版自动检查/下载/安装；便携/MSI 提示下载；`v0.1.0` 需手动安装一次桥接版；更新说明来自 `CHANGELOG.md` |
| **流水只记「成功（当天每账号一条）」和「失败（10 分钟节流）」** | 「今日已签」反复落没有信息量，只会刷屏（2026-10-26 用户反馈）；失败不节流会被调度器 30 秒重试刷成灾难（2026-10-27 实测 16 分钟 32 条） | `record_result` 按状态判定（`should_record_status`），成功用 `logging::has_success_today` 去重、失败用 `has_recent_failure` 节流；`recent()` 读取时过滤历史 already 存量（磁盘原始数据保留） |
| **跨天强制同步，不看间隔** | 否则界面会停在昨天的「今日已签」 | 每天第一次同步一定发生 |
| **活动周期用「今天 10:00 起的窗口」判定** | 活动行是跨天窗口（10:00 → 次日 09:59） | 修掉了「10:00 前显示今日已签」的假阳性，有 6 个单测 |
| **客户端换号 = 改写客户端凭据文件** | 客户端单账号，没有官方多账号机制 | 必须先完全退出客户端，否则内存里的旧登录态会覆盖；**运行中会被自动拦截**（Toolhelp32 进程检测）；会留 `.bak` 备份；换号成功后「当前账号」自动同步 |
| **换号时保留本地会话** | WorkBuddy 5.x 使用 `~/.workbuddy/workbuddy.db` 的 `sessions.user_id` 过滤会话；Trae CN 用加密库 `chat_session → project.user_id`；Qoder 的本地数据库和项目文件没有账号归属；**MiniMax Code 的会话也在本机**（`~/.minimax/v2/sqlite/runtime-state.sqlite` 的 `local_runtime_sessions`，无账号字段，2026-12-02 实证 14 会话 / 8307 消息） | WorkBuddy 备份后把未删除会话索引改到目标 UID；Trae 页级解密 + 改归属 + 原子替换；Qoder / CodeArts / MiniMax 切号不搬本地历史（会话本就共用）；只有 WorkBuddy 与 Trae 提供迁移开关，关闭时不改动会话数据 |
| **Qoder 换号 = safeStorage 解密重加密** | token 是 `v10`+AES-256-GCM，密钥在 `Local State` 里由 DPAPI 保护，同用户可解可写 | 依赖 `core/os_crypt.rs`；roundtrip 在 `--selftest` 常驻验证；上游改加密方案时 selftest 会立刻暴露 |
| **客户端 exe 动态定位**（App Paths 注册表 + 标准目录两级扫描 + 旧路径兜底） | 换机器/换安装位置不用改代码 | `core/launcher.rs`；Qoder 的 `.qoder-versions\<版本>\` 布局单独处理 |
| **数据目录已改为 `CheckinBox`**（2026-10-29） | 旧名 `AgentCheckinTools` 与产品名不一致，用户也找不到数据 | `paths.rs::data_dir` 首次访问时把旧目录**整目录复制**（先写临时目录再 rename）到新目录；新目录已存在则不动（绝不覆盖），旧目录保留作备份；迁移失败退回旧目录；有 4 个单测 |
| **关闭窗口默认「每次询问」**（2026-10-29） | 既要能后台常驻（自动签到依赖进程活着），也要能彻底退出；一刀切最小化会让想退出的人困惑 | `lib.rs` 拦 `CloseRequested`：tray = `prevent_close + hide`、exit = 放行、ask = prevent + 广播 `close-requested`；前端确认框可「记住选择」，设置页可随时改三选一 |
| **事件必须用 `app.emit` 广播 + 声明 capabilities**（2026-10-29） | ① `window.emit` 的目标是 Window，而 JS `listen` 默认监听 `{kind:"Any"}`，收不到；② 没有 capabilities 文件时 `plugin:event|listen` 被 ACL 拒绝（`Command plugin:event|listen not allowed by ACL`），所有事件监听静默失效 | `src-tauri/capabilities/default.json` 声明 `core:event:default`；后端统一用 `app.emit`；新增事件监听前先确认这一层通 |
| **动效规范：统一 `--ease-out`、UI <300ms、尊重 reduced-motion**（2026-10-29） | toast/展开/弹窗原先用 keyframes + 内置 `ease`，批量触发会重播、不可打断；且全站没有减少动态效果降级 | `styles.css` 增加 `--ease-out`（`cubic-bezier(0.23,1,0.32,1)`）；toast/设置展开/弹窗改为 `transition + @starting-style`；按钮按压 120ms；总览卡去掉 hover 位移；末尾加 `prefers-reduced-motion` 降级块（关位移/扫光，保留透明度与颜色） |
| **开机自启用 `tauri-plugin-autostart`，注册 `--silent`**（2026-10-29） | 自动签到依赖进程活着；登录后弹窗抢焦点很烦 | 主窗口 `visible: false`，由 setup 决定是否显示：正常启动 show + focus，`--silent` 只驻留托盘；OS 注册表是唯一状态源，不另存配置 |
| **提醒由 Rust 侧写入本地收件箱**（2026-11-09） | 主窗口隐藏时照常接收，恢复后可回看 | 失败、低额度、可领取按天去重，到期按最早到期时刻去重。自动提醒开关沿用 `config.notificationsEnabled` |
| **到期口径统一 7 天**（2026-10-29） | 前后端各算一次容易不一致 | Rust `Quota::expiring_within(7, now)` 与前端 `lib/expiry.ts` 使用同一窗口与「只算 remaining>0 且未过期」规则；首页列表按 daysLeft 升序、同天按剩余降序；9999 年视为长期有效 |
| **到期字段按平台各自解析**（2026-10-29 真机核对） | 各平台字段语义不同，猜错会误报 | MiniMax 用每批 `expire_at_ms`；WorkBuddy 优先 `PackageEndTime`、兼容秒/毫秒/字符串；Qoder `expiresAt` 9999 → 长期；妙手只用订阅 `expireTime`，**`nextRefreshTime` 不能当到期** |
| **Trae 刷新与客户端共存** | 当前登录账号在客户端运行时自行刷新会轮换 RT，可能把桌面端顶掉 | `ensure_fresh_trae`：Same + Running/Unknown 只捕获；Same + Absent 才刷新并回写 storage；非当前账号才自刷；OAuth 账号独立 |
| **Trae 多账号设备号** | 同一设备一天只能签一个账号（9095） | 导入时给每个账号分配 `checkin_device_id`；第一个账号用真机号，其余同源衍生；已有合法号沿用。同机两账号撞号会让**每天固定一个号失败**，启动/导入/切号时统一去重。2026-12-04 mac 实测：衍生号可正常签到（+100），与 Windows 一致；撞号或 9074 时用 `--reassign-checkin-device trae <account_id>` 换号 |
| **Trae 换号先校验 CheckLogin**（2026-11-17） | 手动登录另一账号会作废旧账号会话；写死凭据会让客户端启动后清空登录态 | `switch_cred_guard`：临期刷新 → `CheckLogin` → 强制刷新再校验；失败拒绝写入并重新拉起当前客户端 |
| **Trae 只有 OAuth 账号能切号**（2026-12-02） | 本机导入的凭据是「当前登录」的一次性快照；写进客户端后 HubNet 登录不完整（`loginSucceeded=false` → `chat.listSessions` 503 `boot_config_not_ready`），会话列表空、模型/页面加载失败，还会作废原账号会话。两个导入账号共用同一设备号 `4052129379832891`，服务端同一设备只保留一次有效登录 | `providers/trae.rs::preflight_switch` 要求 `cred_source == "oauth"`，否则拒绝并提示先用「添加账号」授权；CLI 同拦 |
| **Trae 授权必须绑客户端真实设备号**（2026-12-02） | 客户端登出时 `read_local_auth()` 为空，以前会退化成 `machine_device_id()` 自建设备号；token 按设备绑定，切进客户端后 `ExchangeToken` 401 `20403 Token device not match` → `clearUserInfo` 变未登录（真机日志实证） | 新增 `client_runtime_device_id()`（读 `%APPDATA%\Trae CN\ahanet\tt_net_config.config` 的 `device_id`）与 `client_device_identity()`；授权只用它，切号前校验 `login_device_id` 必须相等 |
| **Trae 账号身份 = IDE uid，不是业务 uid**（2026-12-02） | uid 融合后 OAuth 返回业务 uid（`168680521850617`），客户端 `auth.userId` 与 `project.user_id` 用旧 IDE uid（`498558650815546`）。用业务 uid 算账号池 id ⇒ 同账号出现两条；`client_login_state` 拿两者对比 ⇒ 永远「与当前账号不一致」 | `providers/trae.rs::credential_uid()` 统一取 `ide_user_id`；`AccountStore::migrate_trae_identity()` 在启动时按 IDE uid 重命名/合并（oauth 优先），缺 `ide_user_id` 的凭据用 `uid_fusion_mapping` 回填 |
| **账号池绝不能被「非用户操作」改写**（2026-12-02 事故） | 一条单测对真实 `AccountStore` 调了 `upsert()`，`save()` 直接写真实 `accounts.json`，把 14 个账号冲成 1 条 | ① `AccountStore::default()` = `detached`，`save()` no-op，只有 `load*()` 出来的实例才落盘（回归测试 `分离账号池的写入不落盘`）；② `save_to()` 覆盖前留 `accounts.json.bak`；③ 迁移重写前留 `accounts.json.pre-migrate-<时间戳>` |
| **Trae 多账号用 OAuth 独立授权**（2026-11-17） | 客户端单一登录态，手动换号会作废旧会话 | 每个账号独立 refresh token；OAuth token 绑定客户端同一把设备密钥，切进客户端后可继续续期 |
| **客户端运行中刷新护栏**（2026-11-02 实测掉线） | 旧逻辑：`capture_current_cred` 探测失败 → 当作非当前账号，自行刷新 RT；而 RT 每次轮换，客户端手里的旧 RT 随即 `invalid_grant`（16:00:46 实测） | 三态 `ClientLoginState`：`Same` 只捕获不刷、`Other` 可刷、**`Unknown` 且客户端运行时不刷**；401 抢救同样先判断。宁可本次签到失败，也不能把客户端顶下线 |
| **客户端运行态用三态而不是布尔**（2026-11-12） | 布尔 `is_running` 分不出「探测失败」和「确实没跑」；上游正是这样在客户端运行时抄 RT 去刷新，RT 一轮换客户端就掉线（2026-11-11 在上游实测复现） | `core/launcher.rs::client_process_state` 返回 `Running`/`Absent`/`Unknown`（非 Windows 一律 `Unknown`）；`allow_self_refresh` 只在 `Absent` 时允许自刷新，`Unknown` 保守当作「可能在跑」；401 路径新增 `blocked` 原因写进错误文案 |
| **换号备份按「代」成组多代留存**（2026-11-12） | 单一 `.bak` 覆盖写，切错就回不去；`auth.json` 与 `auth-state.json` 缺一半会让客户端弹登录框 | `core/client_backup.rs`：每次换号把 `auth.json` + `auth-state.json` + `meta.json` 存成一代；新增 `list/restore/delete/prune_client_login_backups` 四个 Tauri 命令与 `--list-client-backups` / `--restore-client-backup` 两个 CLI 入口 |
| **备份放应用数据目录，不放客户端目录**（2026-11-12） | 放在客户端目录下会被「递归找 auth.json」的扫描当成候选登录态 → 串号（2026-10-25 踩过） | 落点固定 `%APPDATA%\CheckinBox\client_login_backups\<平台>\<操作id>\`，搜索路径不覆盖它 |
| **Qoder 每日 100 用签到日志回填**（2026-11-02） | 网页逐包接口要 Cookie+CSRF，设备 token 401；不能为了到期引入更敏感的网页会话 | `commands.rs::qoder_tracked_grants` 从最近 35 天日志按天去重，领取时间 + 消息里的「N 天有效」（默认 30）算到期；只覆盖本工具领过的批次，详情页明确说明 |
| **妙手下次刷新按本地时区展示**（2026-11-02） | 后端 `fmt_ts` 用 UTC 格式化，跨日会显示成前一天（实测 12-01 显示成 11-30/10-31） | `Quota.refresh_at_ms` 单独字段，前端 `fmtDate` 本地时区；消息里不再重复「下次刷新」 |
| **产品名用纯 ASCII** | WiX 的 `LGHT0311`（代码页 1252 装不下中文） | 安装包能直接打；中文只在窗口标题/界面上出现 |
| **release profile: `panic = "abort"` + LTO + strip** | 体积（约 4 MB） | panic 不能 unwind，别依赖 catch_unwind |

---

## 6. 上游协议要点与坑

> 三份协议的**实测结论**都写在各自文件顶部注释里，这是最有价值的资产，改动前必读。

### MiniMax Code（`providers/minimax.rs`）

- 登录态：`~/.minimax/auth/<buildEnv>/<region>/<clientId>/auth.json`，**明文**。
  层级随版本变 → 递归查找（深度 ≤ 4），不写死层数。
- ⚠️ **记录键的 hash 是设备级的（2026-10-24 实测）**：`<clientId>\0<设备hash>`，
  在客户端里换号登录后**键不变、只有 token 换**。三大后果（都已按此实现）：
  1. 账号 id 必须用客户端配置 `%APPDATA%\MiniMax\minimax-agent-cn-config.json` 里的
     `sharedUser.userID`（账号级）。用记录键 hash 当 id 会造成「导入新号覆盖旧号」
     （启动时有 `migrate_device_key_ids` 一次性迁移旧池条目）。
  2. 「凭据属于谁」的判定（`client_login_is`）= `sharedUser.userID == 账号 id`，
     不能比对记录键 —— 否则会拿当前登录号的 token 给池里所有号用（数据串号）。
  3. 客户端换号（`switch_minimax`）优先**沿用客户端真实用过的记录键**（登录态文件
     里的，或 `auth.json.bak` / `auth.json.cockpit.bak` 里的）；一个都没有时按客户端
     自己的命名空间公式**推导**（2026-11-03 实测：记录键不是随机的，客户端
     app.asar 的 `namespace.js` 里是
     `base64url(sha256("{authHome}\0mcode-public"))` 拼 `com.minimax.mcode.oauth.{buildEnv}.{region}`）。
     所以**不再需要「先在客户端登录一次」**——客户端卡在 `authorizing` 中途时
     `records` 是空的，按老逻辑会直接卡死换号。
- ⚠️ **客户端配置里的 `sharedUser.userID` 不可信**（2026-10-25 实测踩坑）：它只在
  客户端自己走登录流程时更新，外部切换（我们写文件）后一直是陈旧的 —— 信它会
  把 A 账号的凭据捕获进 B 账号的池条目（污染账号池）。**身份判定一律走 token 实测**：
  `GET agent.minimax.cn/v1/api/user/info?device_platform=mcode&biz_id=3&app_id=3001…`
  → `data.userInfo.{userID, subUserName}`（`minimax.rs::client_session`，按 token
  前缀缓存，轮换自动重探）。另：**refresh token 轮换即作废**（invalid_grant），
  切换前的捕获必须在写文件**之前**做，否则旧会话的 RT 就永久丢了。
- ⚠️ **客户端有带防篡改围栏的鉴权状态机**（`auth-state.json`，与 auth.json 同目录）：
  登录成功态是 `status: "authenticated"` 且 **generation 必须与凭据文件严格一致**。
  只写 auth.json 不写状态日记，客户端启动会判会话不可信、直接弹重新登录
  （2026-10-24 实测踩坑）。`switch_minimax` 现在**双文件一起写**（凭据 + 配套的
  authenticated 状态，generation 取两者最大值 +1），两个文件都会先备份。
- 签到接口**必须带 `?timezone_id=<IANA>`**，否则 `1406010011 invalid timezone_id`。
  IANA 名由 `core/tz.rs` 从注册表 `TimeZoneKeyName` 映射得到（表里没有则退回 `Asia/Shanghai`）。
- 响应包一层 `base_resp.status_code`（0 成功）。
- 面板语义：`days[].status` 1=Upcoming 2=Claimable 3=Claimed 4=Disabled；
  `claim_result` 1=Claimed 2=AlreadyClaimed。
- 连签加成由上游下发（`bonus_points` / `day_no`），不要在前端硬编码天数规则。
- 401 处理：客户端没在运行 → **快速失败**（不退避白等，加载中卡半分钟的主因）；
  登录的是别的账号 → 快速失败并提示「重新导入 / 切换客户端账号」；
  登录的是本账号且客户端在运行 → 退避重试（等客户端续期 token）。
- **OAuth 刷新（2026-10-24 从 app.asar 逆向 + 实测）**：
  `POST https://account.minimax.cn/oauth2/token`（form 编码），
  `grant_type=refresh_token & refresh_token=<mmort_…> & client_id=mcode-public
  & scope=agent.default & audience=agent-backend` →
  `{access_token(1h), refresh_token, expires_in:3600}`。
  **refresh token 每次轮换（旧作废）** → 刷新后必须回写池；且绝不能刷
  「客户端当前登录」的账号（会踩坏客户端手里的 RT）。凭据保鲜的完整策略见
  `commands.rs::ensure_fresh_cred`（捕获当前登录 + 自刷新非当前 + 切换前捕获，
  方案借鉴 Cockpit Tools 的 `trae_account_core_refresh` / 运行中账号保护）。
- **2026-11-12 加固落地（A/B/C 已执行）**，设计与实施记录见 `docs/minimax-hardening/`：
  1. **A 客户端运行态三态**：`core/launcher.rs::client_process_state` → `Running` /
     `Absent` / `Unknown`（非 Windows 一律 `Unknown`）；
     `providers/minimax.rs::allow_self_refresh` 只在 `Absent`（确认没在跑）时允许自刷新，
     `Unknown` 按「可能在跑」处理；401 路径新增 `blocked` 原因写进错误文案。
  2. **B 多代备份**：`core/client_backup.rs` 成组存 `auth.json` + `auth-state.json` +
     `meta.json`；换号接入（MiniMax / 妙手 / Qoder）；回滚前现场另存一代。
  3. **C 导入锚定**：`providers/minimax.rs::local_auth_path` 只取路径不取凭据，
     设备授权成功后把 `auth_file` 写进凭据；`auth_files()` 排序确定化（prod+cn 优先）。
- **与上游 cockpit-tools 的关系**：上游 main（≈v1.3.81）**仍无**客户端运行态守卫，
  刷新时会先抄客户端 `auth.json` 里的 refreshToken 再用它刷新，RT 一轮换 → 客户端
  `invalid_grant` → `delete_credentials` → 掉线（2026-11-11 在上游实测复现）。
  上游的会员配额改造只做了一半（后端存 membership 快照，前端仍按 `credit/details` 解析），
  所以**照抄上游也不对**。D（会员接口）暂缓不接入，见
  `docs/minimax-hardening/03-quota-membership-api.md`。

### Qoder CN（`providers/qoder.rs`）

三个坑，全部已在代码里处理：

1. **设备风控头必须带**：`Cosy-MachineToken` / `Cosy-MachineCode` / `Cosy-MachineType`，
   来源是本机 `~/.qoder-cn/umid-cache.json`。少了活动根本不下发。
2. **活动周期按「10:00 刷新」算**：活动行 `[startAt, endAt]` 是跨天窗口。
   「今天能不能签」= 今天 10:00 起的那个窗口。直接找 `CLAIMED` 行会把上一个周期的
   记录当成今天已签 → 10:00 前一直显示「今日已签」。
3. **只认 `benefit.kind == CREDITS` 的活动**：列表里混着 `REDEMPTION_CODE` 类
   （如「发布站点领奶茶兑换卡」），不筛会领错东西。

另外：`expires_at` 实测是 ISO 字符串不是数字；账号 id = `sha256(uid)` 前 16 位十六进制；
真实昵称走 `GET /api/v1/userinfo`（授权只给 uid，界面默认只能显示 `Qoder 01a1348c-3fc`）。

**客户端登录态（换号基础，2026-10-24 破解）**：`%APPDATA%\com.qodercn.app.stable\auth.v1.dat`
是 Electron safeStorage（Chromium OSCrypt）加密的 JSON：
`"v10" || nonce(12B) || AES-256-GCM 密文 || tag(16B)`；AES 密钥（32 字节）在旁边
`Local State` 的 `os_crypt.encrypted_key`（base64，`DPAPI` 前缀 + CryptProtectData 输出）。
同一 Windows 用户可以用 DPAPI 解出密钥 → 解密登录态，也可以重新加密写回，
因此 **Qoder 支持换号**（`core/os_crypt.rs` + `client_switch.rs::switch_qoder`）。
解密出的 JSON 结构：`{schemaVersion, token(dt-…), refreshToken(drt-…), expiresAt,
refreshTokenExpiresAt, user:{id,name,email,phone,avatarUrl}, authenticationContext}`，
其中 `authenticationContext` 是账号无关的受众列表，切换时从现有文件抄或用实测默认值。

### WorkBuddy（`providers/workbuddy.rs`）

- 福利口径：每日签到 100 积分；注册送 2,000、每月 500 自动到账（只有每日需要签到）。
- 凭据来源（discover 按「Cockpit 库 → 本机客户端」顺序）：
  1. **Cockpit Tools 账号库**（多账号）：`~/.cockpit_tools/workbuddy_accounts/<id>.json`
     是 AES-256-GCM 信封（`nonce`/`ciphertext` 字段），密钥是
     `~/.cockpit_tools/secure-account-storage.key`（base64 的 32 字节），无 AAD，已实测解密。
  2. **本机 WorkBuddy 客户端**（单账号），两代存储按客户端版本选：
     - **5.6+**：共享 auth 文件 `%LOCALAPPDATA%\CodeBuddyExtension\Data\Public\auth\
       workbuddy-desktop.info`，敏感字段（accessToken/refreshToken/nickname/phoneNumber/
       departmentFullName）带官方 AES-256-GCM 信封 `$wbEncrypted`；读写走
       `core/wb_session.rs`（密钥经客户端 exe 的 Node 模式 native binding 取出）。
     - **5.6 之前**：`%APPDATA%\WorkBuddy\User\globalStorage\state.vscdb`
       （SQLite **TEXT** 列）键 `secret://{"extensionId":"tencent-cloud.coding-copilot","key":"planning-genie.new.accessTokencn"}`，
       值是 safeStorage（v10）Buffer——和 Qoder 同一套，复用 `core/os_crypt.rs`。
     （旧版 CodeBuddy 客户端是 `%APPDATA%\CodeBuddy` + `accessToken`，不在接管范围）
- **协议（参考 jlcodes99/cockpit-tools 的 codebuddy_cn 实现 + 本机实测）**：
  签到状态 `POST /v2/billing/meter/checkin-activity-status`（退回 `/checkin-status`）、
  签到 `POST /v2/billing/meter/daily-checkin`、积分 `POST /v2/billing/meter/get-user-resource`
  （body 带 `PageNumber/PageSize/ProductCode:"p_tcaca"/Status:[0,3]` + 时间范围）、
  刷新 `POST /v2/plugin/auth/token/refresh`（`X-Refresh-Token` 头）。
- **目录联接（junction）放行**（2026-11-29）：Windows 的 `FileType::is_symlink()` 对
  junction 和真符号链接都返回 true。用户常用 `mklink /J` 把多个账号的会话目录指到同一
  物理目录来共享会话；一刀切拒绝会让切号在同步阶段中断，或静默跳过会话合并
  （cockpit-tools #3159 的根因）。现在 `chat_sync::is_real_symlink` 按 reparse tag 区分：
  junction 当普通目录处理（复制/递归加 32 层深度兜底），只拒绝真符号链接，读 tag
  失败按链接兜底（fail-closed）。
- **两个必须踩对的点**：
  1. **基址跟随账号 domain**（`www.workbuddy.cn` / `www.codebuddy.cn` / 国际版 `.ai`）——
     写死 `.cn` 会让国际版 401；
  2. **网关要求浏览器 UA + `X-User-Id`(uid) + `X-Domain` 头**——少一个就 401
     （HTML 页的 401 Authorization Required 是 nginx 层拦的）。
- 字段兼容 snake_case（`today_checked_in`）和 camelCase（`todayCheckedIn`）两种响应。
- 国际版/部分账号「签到活动未开启」（`active:false`）时如实显示「暂无可签」，不报错。

### Trae CN（`providers/trae.rs`）

- 本机登录态在 `%APPDATA%\Trae CN\User\globalStorage\storage.json`；`iCubeAuthInfo://*`
  是 `tc` 格式（AES-128-CBC + SHA-512 完整性校验），支持标准/private 两种 magic。
- 设备键 `iCubeAuthInfo://icube-dc:<号>` 里是 EC P-256 密钥对；刷新 token 要用私钥对
  `POST\n/path\nClientID\nRefreshToken\nTimestamp\nNonce` 签名，签名格式 DER + base64。
- 签到状态/领取：`checked_in` / `enable` / `credits`；积分余额取
  `usage_summary.total_amount - consumed_amount`，`total_balance` 只做交叉校验。
- 错误码：`9074` 设备号不被认可，`9095` 本设备今日已签；两者都不能记成功或原号重试。
- 2026-11-17 本机实测：未签时 `credits=100`，claim 返回 code 0，余额 500→600，状态变为
  `checked_in=true`。详见 `docs/trae-hardening.md`。
- 换号：写入前必须 `CheckLogin`。实测在客户端手动登录新号后，老号的 access/refresh 均已失效，
  直接写会让客户端启动后清空登录态；已加预检，失败时重新拉起当前客户端。
- 浏览器授权：PKCE + 127.0.0.1 回调 + v3 AuthCode 交换；OAuth token 绑定客户端同一把设备密钥，
  独立于客户端当前登录。2026-11-17 真机完成 A↔B↔A：storage 按代备份，会话目录文件保留未清空，
  两个账号都可继续签到/续期。
- 会话记录与账号（2026-12-01 实证）：切号后聊天列表**按账号隔离**，旧会话不丢但新账号看不到。
  本地库 `%APPDATA%\Trae CN\ModularData\ai-agent\database.db` 为 SQLCipher 加密（key 在
  `harness.dll` 内，未逆向），归属链 `chat_session.project_id → project.user_id`；SOLO 远程会话列表来自
  服务端 `GET /api/remote/v1/chat_sessions`。详见 `docs/trae-hardening.md` §10。
- 会话迁移（2026-12-02 实现，借鉴 bean0283/twin-switch MIT）：密钥从运行中的客户端进程内存扫
  （`x'<key>'` 字面量，本机 3.5 s）并 DPAPI 存盘；页级解密 + 合并 WAL + 把来源账号的会话挂到目标账号的
  同路径 project（move 语义，不复制副本）+ 增量回写 + 原子替换。「换号同步聊天记录」开关 v0.2.7 起默认开（老配置启动时一次性打开，用户仍可关）；
  扫不到密钥时只换号不动会话。真机 A→B 切号验证待做。详见 `docs/trae-hardening.md` §11–§12。
- 多账号签到：两个账号同机实测通过（A 用真机号、B 用同源衍生号），均 +100，未触发
  9074/9095；B 的累计发放 2,100（注册 1,500 + 每月 500 + 签到 100）。
- v3 刷新（DeviceProof）真机通过：OAuth 独立凭据刷新成功，新 token 回写账号池；旧 RT
  是否立即失效未单独验证，实现始终持久化新值。

### 妙手（`providers/miaoshou.rs`）

- 鉴权要**同时**带 `X-Auth-Token` 和 `access-token`（同值），少一个 `4011`。
- **没有每日签到**：`credit/register` 只是「注册到积分中心 + 新用户奖励」，老用户返回
  「用户已注册」。积分来自套餐。别去实现「每日领取」。
- **免费模型拿不到实时清单**（2026-11-17 实测）：客户端模型目录
  `/api/agent/maas/model-types` 走 SSO（ai.catpaw.meituan.com）+ 本地 catdesk IPC，
  用积分中心的 catx token 请求是 404 / SSO 失败；本地也没有可读缓存。界面只写
  「限时免费 · 以官方客户端为准」，**不写死具体模型名**，避免限时活动结束后继续宣称免费。

### ZCode（`providers/zcode.rs`）

- 登录态 `~/.zcode/v2/credentials.json`（AES-256-GCM），密钥在 Windows 凭据管理器
  （含密钥指纹校验）。
- **多账号**：池里每个号存自己的 jwt，额度/套餐各查各的，界面不依赖客户端当前登录。
  切号仍走客户端自带 OAuth（「设置 → 模型供应商 → Coding Plan → 切换账号」），
  切完 `overview` 里的 `capture_zcode_login_if_new` 自动入池并更新 jwt。
- **可领活动有两个来源**：`billing/preview` 只认**四段**版本号（`4.0.0.x`；传三段服务端返回
  `{"code":0}` 且无 `data`，会被误判成「没有可领」）；周末 WEEKEND BUILD 这类限时活动只在
  营销位 `GET /api/v1/marketing/touch?seq=N` 的 `deliveries[].banner.background.args.zcode_plan`
  下发，命中才标「可领取」，再用 `billing/balance` 交叉验证是否已领。
- 请求头要补齐客户端同款 `X-Device-Mid`（缺了直接 400）、时区、`X-Title`。
- 额度按 entitlement 的模型名拆开展示（Start Plan 是 GLM-5.4 300 万 + GLM-5.3-Flash 500 万）。
- 池内 id 取 jwt 里的 `user_id`；旧版用 onboarding userId 会认错人，导入时走
  `merge_zcode_pool_duplicates` 收敛重复条目。

### 豆包（`providers/doubao.rs`）

- 登录态是多账号 `sessionid`（`%LOCALAPPDATA%\Doubao\User Data\Local State`），同机多号可入池。
- 领取接口要官方活动页 SDK 生成的 `a_bogus` / `msToken` 等风控字段，纯接口提交固定
  `710010702`，账号状态不变；隐藏 WebView2 代点也没跑通（登录态没落到独立 profile，
  页面卡在未登录重定向）。结论：**只展示 + 提醒，不代签**。

### CodeArts（华为码道，`providers/codearts.rs`）

- 登录态：`%APPDATA%\codearts\secretStorage\<sha256>.enc` = base64(`v10` || AES-256-GCM)，
  密钥来自 `Local State` 的 `os_crypt.encrypted_key`（DPAPI），复用 `core/os_crypt.rs`；
  解密后是 `{ session, loginContext }`。
- 签到：`GET /v1/ops/delivery?channel=DESKTOP` 找 `type=USER_LOGIN` 的每日签到，
  再 `POST /v1/ops/claim` + `POST /v1/ops/confirm`。鉴权是华为 `SDK-HMAC-SHA256`
  （AK/SK + `X-Security-Token`），canonicalUri 每段百分号编码并补尾 `/`。
- 余额：`GET {policyCenter}/snap-manager/v1/statistics/plugin` 里
  `name=usageTotalPackageCredit` 的 `package_credit_amount / used / remain / available /
  expiring_amount`。**不要用** `/api/v1/user/tokens/balance` —— 对码道账号固定返回
  `{"error_code":"4000","error_msg":"invalid channel, group not found"}`。
- 续期：`POST https://sts.cn-north-4.myhuaweicloud.com/v1/oauth2/tokens`，form 为
  `client_id=codearts&code_verifier&grant_type=refresh_token&refresh_token`，必须带 `DPoP`
  （ES256 JWT：header `{alg:"ES256", typ:"dpop+jwt", jwk:公钥}` + payload
  `{htm,htu,iat,jti}`）；材料就在 `loginContext.pkcePair.codeVerifier` 与
  `loginContext.dpopKeyPair`。响应取 `credentials.access_key_id / secret_access_key /
  security_token / expiration` 加顶层 `refresh_token`（**会轮换**），成功后按原格式重新
  加密回写同一个 `.enc`，客户端下次启动读到的就是新 token。
- 过期策略：STS 凭证 **2 小时**；客户端跑着时每小时自己续期并回写。我们只在
  `client_process_state("codearts") == Absent`（确认没跑）且临过期时才自己刷，
  客户端在跑或状态未知时只读文件、绝不插手。
- **浏览器授权（2026-11-30 新增）**：`POST` 本地 `127.0.0.1` 回调 + PKCE(verifier 64B、
  challenge=SHA-256) + DPoP；授权页 `https://codearts.huaweicloud.com/portal/authorize`
  必须用**桌面客户端自己的** OAuth 身份：`client_id/uri_scheme` 取安装目录
  `resources/product.json` 的 `auth.clientId`（当前 `codearts`），`plugin-version` 取
  `auth.pluginVersion`（当前 5.1.0），并带 `port`、`ticket_id`（32 字节 hex）、
  `plugin-name=snap_AIIDE`；code 换 token 的 form 带
  `redirect_uri=http://127.0.0.1:{port}/oauth/callback`。**不要用 `codearts-agent`**：
  客户端刷新 token 时硬编码 `client_id=codearts`，两边不一致写回去 2 小时后续期必失败。
  登录响应 `user_id/user_name` 是空串，拿 token 后再请求
  `GET /snap-manager/v1/current/user` 取稳定 `user_id` 当账号键（失败则退回 DPoP 公钥哈希）。
  每个账号独立保存 `refresh_token + DPoP 私钥 + code_verifier + client_id`（DPAPI 加密），
  提前 **30 分钟**续期，不读写客户端 `secretStorage`，因此客户端切号不影响池里其他码道账号。
- **一键切号（2026-11-30 新增）**：客户端 `secretStorage/<sha256>.enc` 解密后结构固定为
  `session`（id/userId/userName/domainId/accessKey/secretKey/securityToken/refreshToken/
  expiresAt/clientId/stationType/createdAt/updatedAt）+ `loginContext`（pkcePair +
  dpopKeyPair，两个 JWK 都存成 JSON 字符串），**没有设备绑定字段**。切号时备份原文件，
  用目标账号凭据重建这两段（`codeChallenge` 由 `code_verifier` 现算）并用 OSCrypt 加密写回原路径。
  客户端恢复登录会调 `/v5/caller-identity` 校验，目标 token 必须有效，所以写前会先刷新。
  旧版 `codearts-agent` 授权的账号因 client_id 不匹配会被拒绝，需重新点「添加账号」授权。
- **续期归属（2026-11-30 修正）**：切号后客户端与账号池共用同一个 `refresh_token`，
  谁先刷新都会轮换它。因此：**当前客户端登录的号由客户端续期**，工具只读客户端
  `secretStorage` 会话、不主动刷新；**其余账号由工具独立续期**（提前 30 分钟）。
  切走前会把客户端最新提交的整份会话捕获回账号池，保证池里的 token 不是旧值。
- **本地会话不随账号**：`~/.codearts/kernel/sessions/<工作区>-<hash>/<session_id>/`
  存 `meta.json` + `history.jsonl` + `messages.index.jsonl`，根 `index.v2.json` 只做
  `sessionId → 工作区目录` 映射；`meta.json` 里没有 `user_id` / 账号字段。切号不会清空或
  搬走会话，各账号共用同一份本地历史（WorkBuddy 那种「换号同步聊天记录」在这里不需要做）。

---

## 7. 数据与凭据

数据目录 `%APPDATA%\CheckinBox\`（布局见 README「数据目录」；旧名 `AgentCheckinTools`
首次访问时自动复制迁移，旧目录保留作备份）。

- `accounts.json`：凭据字段是 DPAPI 密文的 base64，账号元信息（昵称/来源/时间）明文。
- 账号键：`provider:id`。各平台 id 来源不同：
  - `minimax`：客户端配置里的 `sharedUser.userID`（身份一律用 token 实测确认；
    `auth.json` 的 records 键 hash 是**设备级**的，不能当账号 id，见 §6）
  - `qoder`：`sha256(uid)` 前 16 位十六进制
  - `miaoshou`：`account.uid`
  - `workbuddy`：登录态里的 uid（随账号 domain 走）
- 客户端登录态备份：`<应用数据目录>\client_login_backups\<平台>\<操作id>\`
  （`auth.json` + `auth-state.json` + `meta.json`），按代留存，可回滚。
- 落盘一律走 `paths::atomic_write`（写 `.tmp` 再 rename）。
- **日志和 UI 里不出现任何 token**。加日志时注意别把 `cred` 整体打出来。

---

## 8. 已知问题与限制

1. **MiniMax token 约 1 小时**，工具已能靠 refresh token 自动续期（`ensure_fresh_cred`
   按账号加锁 + 重读池 + 刷新落盘，见 §7「已清掉的坑」最后一条）。仍然存在的边界情况：
   账号**从未**进过客户端（纯设备授权导入）且长期不刷新，RT 到期后只能重新导入。

   **2026-11-05 修复「切换后丢账号态」**：根因是切换流程的**捕获时机**——
   旧流程「先捕获客户端登录态 → 再关客户端 → 写入目标凭据」，而 MiniMax 客户端
   约每小时自己刷新一次 token 并**轮换 refresh token**。实测事故（09:33:49 捕获
   账号 A → 09:33:51 客户端刷新轮换了 RT → 09:34:2x 切回该账号时把
   已作废的 RT 写进 auth.json → 客户端启动刷新 `invalid_grant` →
   **`delete_credentials` 删掉凭据**退回登录页，用户被迫重新录入）。
   修复：`client_switch::switch` 拆成 `begin_switch`（关客户端）+ `finish_switch`
   （同步/写入/启动），捕获改到**关客户端之后**（文件里是它最后一次提交的凭据，
   没有捕获→刷新→写入的竞态）；并新增 `switch_cred_guard`：写前若 access token
   临期/已过期，**强制刷新成功才写**，RT 已死就直接报错拒写（写死凭据 = 用户重新
   走授权，代价比「这次不切」大得多）。其他平台 token 是天级有效期，不受影响。
2. **Qoder 换号的端到端链路**（写入 auth.v1.dat 后客户端真实读回）只做到了
   加解密 roundtrip 实测（selftest 常驻），没有做过「真切换一次再看客户端登录」
   的全链路验证 —— 有 `.bak` 备份兜底，首次真机切换时留意一下。
3. **WorkBuddy 换号是 2026-10-28 新补的能力**。2026-11-05 定位并修复了
   「启动换号链路有问题」的根因：**客户端 5.6+ 把登录态从 state.vscdb 迁到了
   共享 auth 文件** `%LOCALAPPDATA%\CodeBuddyExtension\Data\Public\auth\
   workbuddy-desktop.info`（敏感字段带官方 AES-256-GCM 信封 `$wbEncrypted`），
   旧实现只写 `%APPDATA%\WorkBuddy\...\state.vscdb` 的 secret 键，新客户端
   根本不读 —— 表现同样是「提示切换成功、客户端账号没变」。
   现已对齐 Cockpit Tools 的做法（`core/wb_session.rs`）：有共享 auth 文件
   就以它为准读写（官方密钥由客户端 exe 的 Node 模式经 native binding 取出，
   缓存 60s；解密后仍有未知加密字段则拒绝写回）；没有这个文件才走 state.vscdb
   老路。协议层已真机验证（密钥 keyId 与文件 envelope 一致、真实会话解密/再
   加密往返通过，见两条 `--ignored` 诊断测试）；**完整「关闭→写入→启动→客户端
   登成目标账号」的真机切换仍待用户操作确认**，失败可回滚 `.bak`。
4. **换号同步聊天记录的边界**：Qoder 的聊天库版本升级加新表/新文件时，同步
   范围只覆盖 `chat_sync.rs::QODER_CHAT_FILES` 里列出的三个库，新文件不会被
   同步（不丢数据，只是那部分不带过去）；CodeBuddy 的 `genie-history`
   （`%APPDATA%\CodeBuddy\User\globalStorage\tencent-cloud.coding-copilot\`，
   插件自己的对话历史，不按 uid 分目录）目前**不在**合并范围内，只合并
   `CodeBuddyExtension\Data` 下按 uid 分目录的会话。
5. **上游接口随时可能变更或下线**，且没有版本协商。出问题时第一件事是
   用 `--selftest` 看是哪一个平台挂了，再去抓对应客户端的真实请求对比。
   Qoder 若改了加密方案，selftest 的 OSCrypt roundtrip 也会立刻报出来。
6. **窗口尺寸**固定初值 1240×760（可缩放，最小 1024×640）。
7. **数据目录迁移只做一次**：仅当 `%APPDATA%\CheckinBox\` 不存在且旧目录存在时复制；
   迁移后又运行旧版本往旧目录写，新目录不会二次同步（数据不丢，手动复制即可）。
   确认新目录数据正常后，旧目录 `AgentCheckinTools` 可手动删除。
8. CI 已有（`.github/workflows/ci.yml`）：Windows 全量、macOS 编译检查。Rust 单测仍只能在 Windows 上全跑。
9. **积分到期时间不是所有平台都有**（2026-10-29 真机核对）：
   - MiniMax：每个批次都有 `expire_at_ms`，最准；
   - WorkBuddy：取 `PackageEndTime`（`CycleEndTime` 在纯积分包上常为 0）；
   - Qoder：`expiresAt` 返回 9999 年，界面显示「长期有效」；
   - 妙手：`nextRefreshTime` 是套餐刷新时间，**不是到期**；到期取订阅
     `expireTime`，体验版不返回时显示「平台未提供」（此前误把刷新时间当到期，
     会多出一条假的「3 天到期」提醒，已修）。
10. **Qoder 网页端有逐包明细，但工具拿不到**：`/api/v2/me/usages/big_model_credits`
    返回 `details[].expiresAt`（每天 100、30 天顺延），但认证靠网页 Cookie +
    `X-CSRF-TOKEN`；用账号池里的设备 token 调用是 401 `User not authenticated`。
    桌面客户端的 cookie 库被运行时独占锁定且 `qoder-browser` 分区为空，没有可复用
    的网页会话。**已实现替代方案**：从签到日志回填「每日领取记录（本地）」，
    显示领取时间 + 30 天到期；只覆盖本工具领过的批次，客户端手动领的无法还原。
11. **妙手只有余额与下次刷新**：余额接口返回 `availableCredits` / `planName` /
    `nextRefreshTime`，没有注册奖励或每月发放的历史流水，`expireTime` 体验版也
    不返回；界面如实显示「平台未提供」，下次刷新按本地时区单独一行。
    界面的「注册送 1,000 / 每月自动发 200」按平台规则写死，不从接口推算。
12. **MiniMax 会员配额接口暂缓**（2026-11-12 决定）：手上没有订阅了会员套餐的账号，
    接口返回结构未经实测，不做猜测实现；现有 `credit/details` 逻辑一行不动。
    上游自己只改了一半（前端仍按旧字段解析），照抄反而会显示错数据。
13. **客户端登录态备份目前只有命令行 / Tauri 命令入口**，设置页 UI 还没接
    （`list/restore/delete/prune_client_login_backups` 后端已就绪）；
    老账号（设备授权导入、凭据里没有 `auth_file` 的）也还没做数据迁移。
14. **码道的 refresh_token 是一次性的**（2026-11-28 实测踩坑）：每次续期都会轮换，
    旧值立刻作废，而且**失败请求也可能把它消耗掉**。所以：

    - 不要用真实 token 反复手动试续期接口 —— 会把用户当前登录态烧掉，客户端下一次
      自动续期就会 `invalid_grant` 退登录；
    - 任何探测请用假 token 或不带 `DPoP`（网关会直接拒，不消耗 token）；
    - 判断「客户端是否在跑」必须用 `client_process_state`（三态），`Unknown` 按
      「可能在跑」处理，绝不自己刷。
15. **ZCode 不能代切号**：切号只能用它自己的 OAuth（「设置 → 模型供应商 → Coding Plan
    → 切换账号」）。工具能做的只有：切完刷新自动入池、每个号用池里的 jwt 各查各的额度。
    回写 `credentials.json` 的自动切号**没做**（要整份快照 + 回写 + 重启 + 备份回滚，
    风险收益比暂时不划算）。
16. **码道在封面蛋卡里的名字会折成两行**（`CodeArts（华为码 / 道）`）：显示名按要求是
    `CodeArts（华为码道）`，蛋卡宽度不够。要处理得改蛋卡换行样式（按括号前断行，
    或把括号部分降一号字），属于 UI 改动，待定。
17. **官网镜像站（`site-mirror/`）是部署工具生成的产物**，不能手改：改完 `site/`
    要走部署流程重新生成并发布，线上才会更新。目录名与托管商无关：当前发布在 Qoder 站点，
    以后换其他静态托管（或 Qoder 收费）时直接换部署目标即可，不需要再改目录名。

---

## 9. 待办 / 待决策

**0.2.6 待发布（2026-11-30）**

- 版本号已切到 `0.2.6`；`release_notes::NOTES`、CHANGELOG、官网横幅与 `site/announcement.json` 已同步。
- 已验证：码道 A↔B 切号、当前号刷新不掉线；非当前号由工具在 16:31 自动续期，当前号由客户端在 16:01 / 17:01 自动续期。
- 待办：按功能拆本地提交（不 push）→ 构建复验 → 打 `v0.2.6` tag 触发发版；发布后重新部署镜像站并公告。

**0.2.5 已发布（2026-11-29）**

- GitHub Release 已公开；CI 已自动把 master/tag 强制同步到 Gitee，并生成 Release 附件与 `update` 分支的 `latest-cn.json`；实测清单与安装包直链均 200。
- 发版坑：`actions/checkout` 默认浅克隆会被 Gitee 拒绝（`shallow update not allowed`），release workflow 已改 `fetch-depth: 0`。
- 待办：重新部署镜像站（`site-mirror/`）并公告；引导 v0.2.4 及更早用户手动下载一次；无代理真机验证 v0.2.5 启动 1 分钟后能走 Gitee 检查更新。

**0.2.4 已收尾（2026-11-29）**

- 三处版本号、`release_notes::NOTES`、CHANGELOG、官网横幅与 `site/announcement.json` 已切到 0.2.4。
- 待人工决策：是否 push + 打 `v0.2.4` tag（CI 出 NSIS/MSI/便携版并建 draft Release）；
  镜像站（`site-mirror/`）需要在发布后重新部署才会同步新内容。

**本版包含的改动**

- `feat(codearts)` 接入华为码道：自动领每日 50 积分 + 积分套餐余额 + 登录态自动续期。
- `feat(zcode)` 多账号池 + 周末福利探测 + 多模型额度。
- `docs` / `docs(site)` README 与官网按三区分组刷新，截图用真机数据重截。
- 默认显示改为**所有平台三处都展示**（首页 / 侧栏 / 启动页蛋）：`AgentVisibility::default_for`
  与前端 `defaultAgentVisibility` 都不再对 Qoder / 妙手 / ZCode 做「只上首页」特例；
  「自动签到」档位的平台默认开启（`AgentScheduleConfig::default_for` 一直是 true，
  这次补了单测钉住）。已有用户的自定义显示配置不受影响。
- Qoder CN 归到**自动签到区最后一位**（`default_agent_order` 固定顺序：workbuddy /
  minimax / trae / codearts / qoder / doubao / zcode / miaoshou）：免费老用户 2026-11-19
  起停发每日积分，但新注册 / 付费用户仍每天可领，所以能力上仍是 `ClaimMode::Auto`。
- `site-mirror/` 已加入 `.gitignore`，不再跟踪；旧的 `site-qoder/` 跟踪记录随本次提交移除。
  临时目录 `temp/`、`.screenshots/`、`.trae-html-share-packages/`、`.agent-kernel/` 已清理并加入 `.gitignore`。

**待用户决策**

- [ ] 镜像站是否重新部署（`site/` 已改好，镜像站还是旧内容）。
- [ ] 蛋卡里 `CodeArts（华为码道）` 的换行要不要改成「CodeArts + 小一号括号」。
- [x] `.agent-kernel/`、`.screenshots/`、`.trae-html-share-packages/` 已加入 `.gitignore`，对应临时文件已清理。

**明确待做**

- [ ] 码道续期长跑验证：只实测过「关客户端 → 手动续期一次」，还没观察「工具独自跨过
      2 小时有效期连续续期」（建议连续挂一天看日志 + 客户端重启后是否仍登录）。
- [ ] 下一个版本发版前：在 `release_notes::NOTES` 补新版本条目（有单测强制要求，
      漏了会编译期报错）；同步三处版本号 + CHANGELOG + 官网横幅。
- [ ] ZCode 工具内一键切号（整份 `credentials.json` 快照 + 回写 + 重启 + 备份回滚），
      当前只能靠客户端自己切（见 §8.15）。
- [ ] Qoder 换号的真机端到端验证：找一台机器真的切一次，确认客户端启动后
      登录的是目标账号（roundtrip 已过，只差这一步，见 §8.2）。
- [ ] WorkBuddy 换号 + 换号同步聊天记录的真机端到端验证（同上，见 §8.3）。
- [ ] CI（GitHub Actions：`cargo test` + `npm test` + `npm run build`）。
- [ ] 设置页 UI 接入客户端登录态备份的列表 / 回滚（后端命令已就绪）。
- [ ] 老账号迁移 `auth_file`（设备授权导入但凭据无该字段的池条目）。
- [ ] WorkBuddy 备份并入多代机制（现在仍走「已有就不覆盖」语义）。
- [ ] 向上游提 PR-A（客户端运行态守卫）：基于上游最新 main 开分支，最小切口。

**2026-11-12 已完成**

- [x] MiniMax 加固 A / B / C 全部落地，**人工回归六项判定点全过**
      （备份代数 / 回滚到第 2 代 / auth_file / 客户端不掉线 / 退出后可自动刷新 / 无刷屏），
      清单见 `docs/minimax-hardening/REGRESSION-CHECKLIST.md`。
- [x] D（会员接口）暂缓，并写明不接入的原因与将来条件（无订阅账号，不猜字段）。
- [x] Rust 单测增至 86（新增 6 个：进程三态 2 + 多代备份 4），前端测试同步到 103。
- [x] release exe 重新构建（`src-tauri\target\release\CheckinBox.exe`）。

**2026-11-02 已完成**

- [x] Qoder 每日领取记录：从最近 35 天签到日志回填（按天去重），显示领取时间
      + 30 天到期；真机回填出 10 批，日期与网页资源包一致。网页逐包接口仍需
      Cookie+CSRF，未引入。
- [x] 妙手「下次刷新」独立字段 + 本地时区修正（前端显示 2026-12-01）；
      到期仍如实显示「平台未提供」。
- [x] WorkBuddy 到期改用 `PackageEndTime`（修复此前 0/空日期）。
- [x] 修正妙手把 `nextRefreshTime` 当到期导致的假「3 天到期」提醒。
- [x] MiniMax「客户端一起开就掉登录」根因修复：客户端日志 16:00:46
      `invalid_grant`，确认 RT 被我们提前轮换。凭据保鲜改为三态判断，
      客户端运行且身份未知时不再自动刷新；401 抢救同步加护栏。

**2026-10-29 已完成**

- [x] 项目名统一为 CheckinBox：crate/lib 名 `agent-checkin-tools` →
      `checkinbox` / `checkinbox_lib`；数据目录迁到 `%APPDATA%\CheckinBox\`
      （首次启动整目录复制，旧目录保留作备份，迁移失败退回旧目录，4 个单测覆盖）；
      文档同步刷新。
- [x] 关闭窗口行为：默认每次询问（最小化到系统托盘 / 直接退出，可勾选「记住我的
      选择」），设置页可随时改三选一；选择落盘 `config.closeAction`。托盘驻留时
      调度器和自动同步继续运行。
- [x] 补 `src-tauri/capabilities/default.json`（`core:event:default`）：此前没有
      capabilities，前端 `listen()` 全部被 ACL 拒绝，签到进度 toast / 自动同步刷新
      / 关闭确认都收不到事件。顺带把后端事件统一为 `app.emit` 广播
      （`window.emit` 的目标是 Window，JS 默认监听 Any，收不到）。
- [x] 设置页视觉：五张卡片（自动同步 / 自动签到调度 / 关闭窗口 / 数据 / 说明）
      默认全部收起，点标题展开（`aria-expanded` + 旋转箭头），可多张同时展开；
      「关闭窗口」收起时在标题旁显示当前选择。
- [x] 视觉细节：签到记录默认收起；侧栏「设置」换成齿轮图标、删除左下角
      「积分仅用于平台内 AI 任务消耗」提示，设置按钮固定在侧栏最底部；
      设置页标题前的空白方块也补上齿轮。
- [x] 动效审查修复（用 `review-animations` 技能按 Emil Kowalski 标准审了一遍）：
      统一 `--ease-out`；toast / 设置展开 / 弹窗改 `transition + @starting-style`
      （可打断、140–180ms）；按钮按压 60ms → 120ms；总览卡去掉 hover 位移；
      开关与箭头统一 160ms；补 `prefers-reduced-motion` 降级（关位移/骨架扫光）。
      拖拽让位（150ms、只动 transform）与转圈保持不变。
- [x] 后台可靠性三件套：开机自启（`--silent` 静默驻留托盘）、Windows 系统通知
      （失败 / 低额度 / 7 天内到期，按账号去重，设置页可关闭 + 测试按钮）、
      积分到期展示（首页「7 天内到期」按紧迫度排序 + 账号卡徽标）。
      顺带把调度器「凭据读取失败」分支改为走 `record_result`，补上原本缺失的
      10 分钟失败节流。
- [x] 到期字段真机核对与修正：妙手不再把 `nextRefreshTime` 当到期（假提醒消失）；
      WorkBuddy 改用 `PackageEndTime`（实测有真实日期）；Qoder 9999 年显示
      「长期有效」；账号详情新增「最近到期」汇总，批次表用「未提供 / 长期有效 /
      日期」三态展示。

**2026-10-24 已清掉的坑**

- [x] ~~客户端换号前检测客户端是否在运行，在运行就拦住并提示~~
      → `launcher.rs::is_running`（Toolhelp32 快照）+ 前端预检 + 后端兜底拦截，已实测。
- [x] ~~通用空态类 `.empty` 改名成 `.empty-state`，拆掉类名冲突的雷~~
- [x] ~~`core/launcher.rs` 的客户端路径改成「注册表/开始菜单搜索 + 候选列表」~~
      → App Paths 注册表（`winreg`）+ 标准安装根两级扫描 + 旧路径兜底，MiniMax / Qoder / 妙手三个平台真机定位成功（WorkBuddy 候选路径已接入，待真机确认）。
- [x] ~~前端加测试~~ → vitest + testing-library，14 个（`src/lib/__tests__`、`src/components/__tests__`）。
- [x] ~~Qoder 客户端换号~~ → safeStorage（OSCrypt v10）破解：DPAPI 解密钥 + AES-256-GCM，
      可解可写，roundtrip 在 selftest 常驻验证（见 §6 Qoder 节）。
- [x] ~~MiniMax 图标满幅视觉偏大~~ → 满幅图标自动补白边（`agentIcons.ts::iconNeedsPad`）。
- [x] ~~趋势图无悬浮数值~~ → 每个数据点带 `<title>` 提示（时间 + 剩余积分）。
- [x] 多账号展示：客户端登录中的账号排最前、头像平台色描边 + 「客户端登录」徽标，
      与「当前账号」徽标明确区分；换号成功后「当前账号」自动同步。
- [x] ~~MiniMax 换号后「从本机导入」覆盖旧号、只剩一个账号~~ → 根因：登录态记录键的
      hash 是**设备级**的（换号不变），旧代码拿它当账号 id。已改为用 `sharedUser.userID`
      （账号级），detect/switch/token 判定三处联动修正，旧池条目启动时自动迁移
      （见 §6 MiniMax 节）。被覆盖丢失的旧号凭据救不回来：在客户端登录它 → 重新导入即可。
- [x] **MiniMax 多账号状态保存**（借鉴 Cockpit Tools）：当前登录的账号每次同步
      捕获最新凭据回池；非当前账号临过期自动 OAuth 刷新（RT 轮换回写）；
      切换客户端账号前先捕获当前登录（Qoder 也支持，解密 auth.v1.dat），
      池里的账号不再「切走就死」。自动签到前也会刷新，非当前账号的 morning 签到不再漏。
- [x] **切换一条龙（2026-10-25）**：借鉴 Cockpit 的 `launch_on_switch` —— 点击
      「切换并打开客户端」自动 **关闭客户端（优雅→强制→稳定退出确认）→ 捕获当前
      登录 → 备份 → 写入目标凭据+状态日记 → 以目标账号重启**，不再要求手动退出。
      稳定退出确认是必须的：客户端退出时的收尾写盘晚于主进程，等得不干净写入会被覆盖。
- [x] ~~Qoder 换号后刷新 token 时长信息不完整~~ → 设备授权轮询现在会捕获
      `refreshTokenExpiresAt` 存进凭据（`providers/qoder.rs`）。
- [x] **MiniMax 账号约 1 小时就「凭据已失效（HTTP 401）」** → 根因：MiniMax 的
      refresh token 每次刷新都轮换，而 `overview`（前端每 45 秒轮询）走的是
      **纯凭据层** `ensure_fresh_cred_minimax_only`，**刷新后没有把新 RT 回写账号池**。
      于是池里留的是已作废的旧 RT，下次刷新必然 `invalid_grant`，账号永久失效，
      只能重新导入或切客户端账号（2026-10-26 实测：账号 A 失效 5.7 小时、
      账号 B 复活后 54 分钟再次失效）。
      修法分两步，最终对齐了官方 MiniMax CLI 与 Cockpit Tools 的做法：
      1. 刷新结果必须落盘（RT 轮换与回写成对发生）；
      2. `commands.rs::ensure_fresh_cred` 改成**账号池感知**，做三道防线：
         **按账号加锁**（同一账号串行、不同账号并行）→ **拿到锁后重读账号池**
         （别人刚刷新过就直接采纳，不拿旧 RT 去撞 `invalid_grant`）→
         **先落盘再解锁**（后面的调用方重读到的就是新 RT）。
      因为要读写账号池，凭据保鲜从 `overview` 的并发任务挪到了主循环
      （网络请求仍并行，不受影响）。
      其余平台不受影响——它们的 token 有效期是「天」级，`ensure_fresh_cred`
      第一行就直接返回，压根不走刷新。
      参考：`MiniMax-AI/cli` 的 `src/auth/refresh.ts`（single-flight + 落盘在共享
      promise 内）、`jlcodes99/cockpit-tools` 的 `prepare_account_tokens_before_exchange`。
- [x] **重编 exe 后打开是「localhost 拒绝连接」（ERR_CONNECTION_REFUSED）错误页**
      → 裸 `cargo build --release` 不带 `custom-protocol` 特性，界面不嵌入 exe，
      运行时去连 devUrl（http://localhost:5173）。README「打包独立 exe」一节
      其实早就写了这条，但只靠文档拦不住——本次三重防护：
      ① `Cargo.toml` 补上标准的 `[features] custom-protocol = ["tauri/custom-protocol"]`；
      ② `lib.rs` 加 compile_error 护栏（release 且无特性 = 编译期直接报错，
      不再产出能跑但白屏的 exe）；
      ③ README 补上可搜索的症状描述 + 托盘常驻导致的 WebView2 目录锁（0x800700AA）。
      连带教训：**排查"打不开"别只看进程活没活，要看窗口实际加载的 URL**
      （`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222`
      启动后 curl `http://127.0.0.1:9222/json` 可看到页面真实地址）。

**已废弃 / 不要再加回来**

- ❌ **千问办公（QwenWork）**：曾实现过，后来整个移除。原因有二：
  上游 `cn_daily_check_in_legacy` 已经是 `DISABLED`（活动停用），
  且它和 Qoder 共用同一个授权账号体系，接进来只会重复。**不要重新加。**

**可以做的体验打磨（优先级低）**

- 趋势图目前是迷你折线，没有坐标轴。

---

## 10. 接手须知

### 10.1 构建与验证

```bash
npm install
npm run tauri:dev                      # 开发
npx tauri build --no-bundle --features custom-protocol   # 独立 exe（2.12+ 必须显式带特性）
npx tauri build --features custom-protocol               # NSIS + MSI
cd src-tauri && cargo test             # 单测
.\src-tauri\target\release\CheckinBox.exe --selftest   # 不启 GUI 的自检
```

### 10.2 三个必踩的坑

1. **`cargo build --release` 单独跑会白屏** —— 它不走 Tauri 的前端嵌入流程，
   产物去加载 `devUrl`（localhost）。必须用 `tauri build`。
2. **`npm run tauri build -- --no-bundle` 里的 `--no-bundle` 会被 npm 吃掉**，用 `npx`。
3. **shell 里没有 `cargo` 时**，`tauri build` 报
   `failed to run 'cargo metadata' ... program not found`；
   把 `%USERPROFILE%\.cargo\bin` 加进 PATH。
4. **客户端不能作为本进程的直接子进程启动**（2026-11-03 实测）：Electron 客户端
   启动时先拿单实例锁，拿不到就 `app.quit()` 秒退（退出码 0、无日志、无崩溃事件）。
   从 GUI 宿主（本工具）直接 spawn 必现，从 explorer / 控制台启动则正常 ——
   `core::launcher::launch()` 因此**经 `explorer.exe` 分离启动**（等价于用户双击），
   并在启动后确认进程真的出现，起不来时如实报退出码，别再报「已切换并重启」。

### 10.3 改代码时的注意点

- 前端只通过 `src/lib/api.ts` 调后端；新增命令要同时改 `lib.rs` 的 `invoke_handler` 列表。
- **前端事件监听要确认 capabilities**：没有 `src-tauri/capabilities/default.json`
  里的 `core:event:default` 时，`listen()` 会被 ACL 拒绝且**静默失效**；
  后端发事件统一用 `app.emit`（`window.emit` 到不了 JS 的 `{kind:"Any"}` 监听器）。
- 后端返回给前端的所有结构体都 `#[serde(rename_all = "camelCase")]`，前端类型定义在
  `src/lib/types.ts`，改字段两边一起改。
- 涉及「今日」的判断一律用 `core::scheduler::today()`（本地日期），不要用 UTC。
- 任何会写文件的地方都用 `paths::atomic_write`。
- 平台相关的魔法值/协议注释写在对应 `providers/*.rs` 顶部，不要散落在 `commands.rs`。

### 10.4 验证一次改动的清单

- [ ] `cd src-tauri && cargo test` 全绿
- [ ] `npm run build`（含 `tsc --noEmit`）无错
- [ ] `--selftest` 里各平台都能读到状态和积分（码道 / 豆包按各自能力，见 §3）
- [ ] 改码道相关：确认「客户端在跑 → 不自己续期」这条护栏没被绕过（别拿真 token 试接口，见 §8.14）
- [ ] 界面上：侧栏三行等高、积分/状态/趋势正常、切 agent 后日志跟着过滤
- [ ] 改了调度相关：跨天和「改时间窗」两种情况下行为正确
- [ ] 改关闭相关：三种行为（每次询问 / 最小化到托盘 / 直接退出）与「记住选择」都正确
- [ ] 改事件相关：签到进度 toast / 自动同步刷新 / 关闭确认都能收到（capabilities 生效）
- [ ] 改后台相关：开机自启注册表正确、`--silent` 不显示窗口、正常启动显示窗口
- [ ] 改通知相关：设置页「发送测试通知」能收到；关闭通知后不再发送

---

## 11. 如何新增一个平台

1. `src-tauri/src/providers/<name>.rs`：实现 `Provider` trait。
   至少实现 `id` / `display_name` / `accent` / `docs_url` / `status` / `claim`；
   能自动发现就实现 `discover`，有积分接口就实现 `quota`，有昵称接口就实现 `profile`。
2. `providers/mod.rs`：`pub mod <name>;` + 在 `all()` 里 `Arc::new(...)`。
3. `core/config.rs::AgentScheduleConfig::default_for`：如果这个平台的活动不是自然日刷新，
   在这里给它一个合适的默认时间窗（参考 Qoder 的 10:00–11:00）。
4. `core/launcher.rs`：如果它有客户端 exe，加进 `candidates()`。
5. `core/client_switch.rs`：如果登录态是明文文件，可以加 `detect_*` / `switch_*`
   并更新 `is_switchable`。
6. `src/lib/agentIcons.ts` + `src/assets/agents/<name>.png`：放官方图标
   （从客户端安装目录里取原图，不要自己画）。取色板参考 `Provider::accent`。
7. 跑一遍 `--selftest`（`selftest.rs` 里也可以顺手加一段），再开界面验证。

---

## 12. 开发历史（commit 线索）

```
084496a feat: 聚合签到工具初始实现（Tauri 2 + React）
03e8b39 chore: 零告警清理 + 首次运行落盘默认配置
6cc7925 feat: 积分展示 + cockpit 风格分组 UI
0a400e9 docs: README 更新积分与分组 UI 说明
e79613e fix: dev 端口 1420 -> 5173
2651b9e fix: 设备授权会话持久化，重启/热更新后不丢
0d763f1 fix: Qoder 账号入库 + 积分解析 + 日志去重
d49829a feat: 按 agent 独立调度 + 多账号切换/打开客户端 + 仪表盘风格重设计
7a519a1 docs: README 更新界面与调度说明
624d5a4 feat: 接入妙手 + 千问办公，修两个 bug
760df59 feat: 借鉴 Cockpit/Tokdash —— 积分预警阈值 + 积分趋势
1cc3e39 docs: 补充 release exe 打包说明（tauri build --no-bundle）
ecf7915 feat: 日志按 agent 分开 + Qoder 真实昵称 + 自动同步设置页
b275202 移除千问办公：活动上游已停用，且与 Qoder 共用授权账号
c98ef71 视觉重构：照 Neo Financial 的浅色 iOS 风重做界面
d565674 界面细节：侧边栏/面板换官方图标，修账号行积分区对齐
283da65 feat: 切换客户端实际登录的账号（借鉴 Cockpit 的换凭据做法）
9050cd3 改名 CheckinBox + 换新图标
9fe569d 图标换成生图模型出的版本
391d5d6 图标换成生图的第二批（先放 c2 占位，等选终版）
52fe5fa 图标定稿：cb1（黑底 + 几何 CB + CheckinBox）
...（v0.2.0 ~ v0.2.3：Trae CN 接入、自动更新、客户端路径设置、Qoder 免费模型核对、
     三区分组、豆包改只展示+提醒、WorkBuddy 5.11 切号修复等）
716f688 feat(grouping): 平台按每日福利三区分组，豆包改为只展示+提醒
517d41d fix(workbuddy): 修复 5.11 客户端切号后不登录
e92e542 chore(release): v0.2.3
6ff39ea feat(zcode): 多账号池与周末福利探测
8e4b71d feat(codearts): 接入华为码道自动签到、积分余额与登录态续期
fc64698 docs: 补充 ZCode 与 CodeArts 的福利/接入口径
4e06274 docs(site): 更新截图与平台口径（含码道、三区分组）
61c9fd2 feat(defaults): 默认所有平台三处都显示，自动签到档默认开启
77b22b5 feat(grouping): Qoder CN 归入自动签到区并排在最后
```

**参考对象**：Cockpit Tools（调度模型、自动刷新间隔、换凭据换号）、
Tokdash / syrtis（积分快照做趋势）、Neo Financial（界面视觉）。

**最初的设计规格**：`docs/superpowers/specs/2026-10-22-agent-checkin-tools-design.md`
（写于动手前，部分内容已被实现超越，以代码为准）。
- [x] **CLI `--device-auth` 只支持 qoder** → 补上 minimax 的 OAuth 设备授权
      （字段映射与 `begin_device_auth` 命令一致：nonce 存 poll_code、extra 存
      poll_param/interval）。2026-10-27 首次实战：恢复了 RT 被上游吊销的
      1w4g 账号——浏览器确认授权即可，不依赖客户端重新登录。
