# 平台能力矩阵（Windows / macOS）

> 这是双平台差异的**唯一事实源**。新功能合入 master 时必须更新本表；发布说明从这里生成。
> 状态含义：✅ 可用 · ⚠️ 可用但有差异 · ❌ 不支持 · 🔜 计划中 · ❓ 未验证

## 框架层

| 能力 | Windows | macOS | 差异说明 |
|---|---|---|---|
| UI（启动页/首页/设置/图表） | ✅ | ✅ | React 单份代码，两端共用同一份 `dist/` |
| 账号池 / 调度器 / 积分流水 | ✅ | ✅ | 纯逻辑，无平台分支 |
| 换电脑迁移（导出/导入） | ✅ | ✅ | `core/transfer.rs` 只依赖文件系统与加密原语 |
| 托盘 / 单实例 | ✅ | ✅ | Tauri 插件自带 mac 支持 |
| 系统时区 → IANA | ✅ 注册表 + 映射表 | ✅ `/etc/localtime` | `core/platform/timezone.rs`；两边都在，取不到才回落 `Asia/Shanghai` |
| 开机自启 | ✅ 注册表 | 🔜 LaunchAgent | `tauri-plugin-autostart` 自带 mac 实现，待验证 |
| 应用内自动更新 | ✅ | 🔜 | Tauri updater 支持 mac，但分发必须签名+公证 |
| 更新提示 / 版本迁移弹窗 | ✅ | ✅ 已屏蔽 | mac 上 `installKind` 报 `macos`，前端不弹「便携版」提示（那套文案只对 Windows 有意义） |
| 分发签名 | 未签名可用 | ❌ 待办 | mac 陌生用户安装必须 Apple Developer（$99/年）+ notarize |

## 平台依赖层（`core/platform/`）

平台分支只允许写在这里。已建：`crypto`（凭据加密）、`timezone`（系统时区）。

| 能力 | Windows 实现 | macOS 实现 |
|---|---|---|
| 账号池凭据加密 | ✅ DPAPI（`core/dpapi.rs`，`platform::crypto` 转发） | ✅ Keychain 主密钥 + AES-256-GCM（`com.skyblueee.checkinbox` / `credential-master-key`） |
| 客户端登录态解密（Electron safeStorage） | ✅ DPAPI 解 `Local State` 的 `encrypted_key` | ❌ 待做：mac 的 safeStorage 密钥在 Keychain 条目 `<App> Safe Storage`，派生算法是 PBKDF2-SHA1 1003 轮 + AES-128-CBC |
| 找客户端 | 注册表 App Paths（`winreg`） | ✅ 扫 `/Applications`、`~/Applications` 的 `.app`，返回应用包路径 |
| 客户端进程检测 | `Toolhelp32`（`core/launcher.rs`） | ✅ `pgrep -fl` 按命令行里的 `.app` 路径匹配（Trae / WorkBuddy 包内可执行文件都叫 `Electron`，只能这样区分） |
| 打开 / 关闭客户端 | `explorer.exe` / `taskkill` | ✅ `open <app>` / `SIGTERM`→`SIGKILL`（AppleScript `quit` 会等应用回话，客户端弹确认框就挂死，已弃用） |
| 换号写入客户端登录态 | 各平台凭据格式 | ⚠️ 放行 MiniMax / 妙手 / **Trae**（storage.json 自有 tc 加密，格式与 Windows 一致，2026-12-03 实测切号成功）；WorkBuddy / Qoder / 码道待 safeStorage 适配 |
| Trae 会话库密钥扫描 | 进程内存扫描（`core/trae_key.rs`） | ❌ **永久不支持**：SIP 禁止扫进程内存 |

## 各平台业务功能

| 平台 | Windows | macOS | 差异说明 |
|---|---|---|---|
| MiniMax Code（签到/额度/导入） | ✅ | ✅ 状态+额度已实测 | `~/.minimax` 路径通用；2026-12-03 mac 真机用迁移包凭据读到签到状态与额度。**领取**尚未在 mac 上跑过 |
| ZCode（导入/额度） | ✅ | ❌ | 余额接口返回 HTTP 400 `parameter error`：本机没有 `~/.zcode` 登录态，`x-device-mid` 为空。需客户端在 mac 上先登录一次再验证 |
| 妙手（导入/额度） | ✅ | ✅ 状态+额度已实测 | `~/.meituan-catpaw` 路径通用，迁移包凭据直接可用 |
| WorkBuddy（签到/切号/会话迁移） | ✅ | ⚠️ 只读可用 | 账号池凭据能查签到状态与额度；**换号/本机导入**依赖 safeStorage（mac 在 Keychain，未适配），会话迁移逻辑跨平台 |
| Qoder CN | ✅ | ⚠️ 只读可用 | 额度可读；签到活动当天未下发、换号依赖 `auth.v1.dat` safeStorage（未适配） |
| CodeArts（码道） | ✅ | ❌ | 路径已改走 `platform::appdata`（`~/Library/Application Support/codearts`），但客户端在 mac 上还没登录过，`secretStorage` 不存在 |
| Trae CN | ✅ 签到/切号/迁移 | ⚠️ 签到/切号已实测 | 本机导入按 `~/Library/Application Support/Trae CN` 读 storage.json；切号写入同一格式（写前按代备份）；**会话迁移永久不支持**（SIP 禁读进程内存），切号时自动跳过 |
| 豆包 | ✅ 导入/状态 | ⚠️ 只读可用 | 路径改走 `platform::appdata::local()`；状态与额度已实测，代签本来就不做 |

## 已知问题（跨平台共性，与 mac 无关）

- WorkBuddy 的 `CycleEndTime` 字符串按**用户机器时区**解析（`chrono::Local`）。
  探针样本来自 +8 时区，若上游语义是固定 +8，非 +8 时区用户的批次刷新时间会偏。
  目前没有非 +8 用户的真实反馈，暂不改动；CI 用 UTC 时区跑测试时须避免时区硬编码断言。

## 里程碑

- [x] **M1 编译通过**：`feat/macos` 在 CI macos runner 上 `cargo check --lib` 绿；
  2026-12-03 本地 arm64 复验：`cargo check`（lib + bin）零告警、`cargo test --lib` **193 passed / 0 failed**
- [~] **M2 P0 三平台**：MiniMax / 妙手 的状态与额度已在 mac 真机跑通（凭据来自 Windows 迁移包）；
      **领取**、ZCode、以及 `platform::client`（客户端定位 + 进程检测，现在 `core/launcher.rs` 还是空桩）待做
- [x] **M3 凭据层（账号池）**：`platform::crypto` mac 实现完成（Keychain 主密钥 + AES-256-GCM），
      账号池能落盘；**仍缺**客户端登录态解密（Electron safeStorage 在 mac 的 Keychain 条目）
- [ ] **M4 发版**：CI 出 dmg + 更新 manifest，双平台 tag 一次发布（前置：签名公证决策）
