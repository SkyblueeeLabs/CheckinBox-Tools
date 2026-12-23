# 平台能力矩阵（Windows / macOS）

> 这是双平台差异的**唯一事实源**。新功能合入 master 时必须更新本表；发布说明从这里生成。
> 状态含义：✅ 可用 · ⚠️ 可用但有差异 · ❌ 不支持 · 🔜 计划中 · ❓ 未验证

## 框架层

| 能力 | Windows | macOS | 差异说明 |
|---|---|---|---|
| UI（启动页/首页/设置/图表） | ✅ | ✅ | React 单份代码，两端共用同一份 `dist/` |
| 余额低于阈值自动切号 | ✅ WorkBuddy / MiniMax / Qoder / CodeArts / Trae CN | ✅ WorkBuddy / MiniMax / Qoder / CodeArts；❌ Trae CN | 纯积分阈值驱动（零代理/零注入），按平台独立开关与选项（运行中倒计时/立即切、未运行时静默写入/跳过/写入并启动、剩余最多/临近到期排序、全号/勾选范围）；macOS Trae 因 SIP 无法同步会话、妙手不做会话同步均不开放 |
| 账号池 / 调度器 / 积分流水 | ✅ | ✅ | 纯逻辑，无平台分支 |
| 换电脑迁移（导出/导入） | ✅ | ✅ | `core/transfer.rs` 只依赖文件系统与加密原语 |
| 托盘 / 单实例 | ✅ | ✅ | Tauri 插件自带 mac 支持 |
| 系统时区 → IANA | ✅ 注册表 + 映射表 | ✅ `/etc/localtime` | `core/platform/timezone.rs`；两边都在，取不到才回落 `Asia/Shanghai` |
| 开机自启 | ✅ 注册表 | 🔜 LaunchAgent | `tauri-plugin-autostart` 自带 mac 实现，待验证 |
| 应用内自动更新 | ✅ | ✅（v0.3.6 起） | Windows 读 NSIS 产物，macOS 读清单 `platforms["darwin-aarch64"]` 的 `.app.tar.gz`（ad-hoc 签名后打包 + minisign 签名）；应用内下载不经浏览器、不带 quarantine，后续升级不再触发 Gatekeeper |
| 更新提示 / 版本迁移弹窗 | ✅ | ✅ 已屏蔽 | mac 上 `installKind` 报 `macos`，前端不弹「便携版」提示（那套文案只对 Windows 有意义） |
| 分发签名 | 未签名可用 | ⚠️ 首次需放行一次 | mac 首次安装（浏览器下载的 dmg 带 quarantine）仍要点「仍要打开」或 `xattr` 放行；彻底免提示需 Apple Developer（$99/年）+ notarize |

## 平台依赖层（`core/platform/`）

平台分支只允许写在这里。已建：`crypto`（凭据加密）、`appdata`（应用数据根）、
`timezone`（系统时区）、`safe_storage`（Electron 钥匙串密钥）。

| 能力 | Windows 实现 | macOS 实现 |
|---|---|---|
| 账号池凭据加密 | ✅ DPAPI（`core/dpapi.rs`，`platform::crypto` 转发） | ✅ Keychain 主密钥 + AES-256-GCM（`com.skyblueee.checkinbox` / `credential-master-key`） |
| 客户端登录态解密（Electron safeStorage） | ✅ DPAPI 解 `Local State` 的 `encrypted_key` | ✅ 钥匙串条目 `<App> Safe Storage` → PBKDF2-SHA1 1003 轮 → AES-128-CBC（**固定 IV 16 空格**）；2026-12-03 用码道真机 blob 验过「解→回写→再解」一致 |
| 找客户端 | 注册表 App Paths（`winreg`） | ✅ 扫 `/Applications`、`~/Applications` 的 `.app`，返回应用包路径 |
| 客户端进程检测 | `Toolhelp32`（`core/launcher.rs`） | ✅ `pgrep -fl` 按命令行里的 `.app` 路径匹配（Trae / WorkBuddy 包内可执行文件都叫 `Electron`，只能这样区分） |
| 打开 / 关闭客户端 | `explorer.exe` / `taskkill` | ✅ `open <app>` / `SIGTERM`→`SIGKILL`（AppleScript `quit` 会等应用回话，客户端弹确认框就挂死，已弃用） |
| 换号写入客户端登录态 | 各平台凭据格式 | ✅ MiniMax / 妙手 / Trae / WorkBuddy / 码道 / Qoder 均已放行（码道按真机 blob 验过「解→写→再解」往返；Qoder 已实测双向换号） |
| Trae 会话库密钥扫描 | 进程内存扫描（`core/trae_key.rs`） | ❌ **永久不支持**：SIP 禁止扫进程内存 |

## 各平台业务功能

| 平台 | Windows | macOS | 差异说明 |
|---|---|---|---|
| MiniMax Code（签到/额度/导入/切号） | ✅ | ✅ 已实测（切号/关开/导入/状态额度；空转 token 强制刷新已验证） | `~/.minimax` 路径通用；客户端配置目录改走 `platform::appdata::roaming()`（mac `~/Library/Application Support/MiniMax`）。**领取**尚未在 mac 上跑过 |
| ZCode（导入/额度） | ✅ | ✅ 已实测（导入 + 额度查询） | JWT 存在 `~/.zcode/v2/credentials.json`（`enc:v2:os:`）；mac 密钥在钥匙串 `ZCode Credential Encryption`，账号是 `credentials.json` 绝对路径的 sha256。首次读取会弹一次授权框 |
| 妙手（导入/额度/切号） | ✅ | ✅ 已实测（导入 + 状态额度 + 关/开客户端） | `~/.meituan-catpaw` 路径通用；本机只有一个账号，换号未实测 |
| WorkBuddy（签到/切号/会话迁移） | ✅ | ✅ 已实测（切号双向、会话归属、回滚修复、多代备份） | mac 共享 auth 文件 + 客户端原生 binding 取密钥；会话按 `sessions.user_id` 跟随当前账号 |
| WorkBuddy 自动派猫（Buddy 旅行） | ✅ 接口与状态机已实测（2026-12-23） | ✅ 纯 HTTP + 通用缓存，两端同源 | 仅国内站（`codebuddy.cn` / `workbuddy.cn`）账号生效，国际站自动跳过；默认关闭，外放在 WorkBuddy 面板顶栏（开关 + 一键派猫），后台按预计到站时间动态退避，跨日保留在途行程 |
| WorkBuddy → CodeBuddy CLI 登录态同步 | ✅ | ✅ 已实测（CLI 2.191.3，settings.json env token 认证成功） | 写 `~/.codebuddy/settings.json` 的 `env.CODEBUDDY_AUTH_TOKEN` 与国内站环境缓存，切号/续期时更新；检测到 CLI 运行中跳过。两端目录与缓存命名一致，共用 `platform::codebuddy_cli` 实现（`CODEBUDDY_AUTH_TOKEN` 优先级高于 macOS Keychain 登录态） |
| Qoder CN | ✅ | ✅ 额度已实测；切号已实测（双向） | 数据目录走 `platform::appdata`（mac `~/Library/Application Support/com.qodercn.app.stable`）；`auth.v1.dat` 的钥匙串服务名是 `Qoder CN App Safe Storage`（目录名是包名，需单独映射）；会话库无账号归属列，本机共享、不搬历史 |
| CodeArts（码道） | ✅ | ✅ 签到/额度/导入/切号已实测（2026-12-03 双向切号，留两份备份） | `~/Library/Application Support/codearts`（`platform::appdata`）；`secretStorage` 已能解/加密回写。注意：客户端**从未运行过**时读不到 `Local State`，签到会报「读取码道本机密钥失败」，跑过一次客户端后恢复；旧版授权凭据（缺 `client_id`）不能作为切号目标 |
| Trae CN | ✅ 签到/切号/迁移 | ✅ 签到/导入/切号已实测（2026-12-03 双向切号 Skyblueee_3360 ⇄ Skyblueee，GUI 点击链路 + 多代备份可回滚） | 登录态写入 `~/Library/Application Support/Trae CN/User/globalStorage/storage.json`；**会话迁移永久不支持**：密钥是按安装随机生成的 32 字节，只存在于客户端进程内存，SIP 禁读 → 读写不了 SQLCipher 会话库。UI 不显示开关，切号时自动跳过 |
| Trae CN → Trae CLI 登录态同步 | ✅ 0.225.0 实测直写 `auth.json` 可用（含完整 Shell/MCP 与设备密钥刷新） | ✅ 0.225.0 已实测（2026-12-22 开启同步 + 来回切号，`auth.json` 跟随更新且 `traecli login status` 正常） | 直写 `~/.trae/cli/auth.json`（常规 `trae_personal_browser` + `cloud_ide_jwt` + ECDSA P-256 `personal_device`，不走 `--from-app`，避免 Windows 强制 `deny_read` 沙箱闪退及禁用 Shell/MCP）；若此前用过 `--from-app` 会自动把 `traecli.toml` 的 `cli_auth_credentials_store` 切回 `"file"` 并清理 `app-credential-sources.json` 与旧影子目录 |
| 豆包 | ✅ 导入/状态/自动签到（Win 本地观察中） | ✅ 导入/状态额度/关开客户端已实测；自动签到未在 mac 实测 | userData 两端布局不同：Windows `%LOCALAPPDATA%\Doubao\User Data`，macOS 直接是 `~/Library/Application Support/Doubao`（无 `User Data` 层）；mac 应用包名是 `Doubao.app`（不是「豆包.app」），launcher 的 app_name 已对齐。自动签到依赖本机 Edge / Chrome / Chromium（已写 mac 应用路径探测）；未安装时返回失败提示并回退手动确认 |
| 讯飞 Loomy | ✅ 2.0.2 导入/状态/余额/first-login 已实测（2026-12-23） | ❓ 代码就绪，待装客户端实测 | `auto` 档，暂不做切号与会话同步；支持 v2 加密 `Cache/official-models/session.enc`（走 `os_crypt`，读取 `Cache/auth/profile.json` 昵称/脱敏手机，macOS 钥匙串映射 `Loomy Safe Storage`）与旧版 v1 `auth-session.json`（含 Windows `C:\Users\Public\Loomy\<sha256前12位>\userData`），接入每日赠送积分刷新与常驻/每日分桶余额 |
| WPS 灵犀 | ✅ 导入/状态/自动签到/智点明细已实测（2026-12-23） | ❓ 代码就绪，待装客户端/登录实测 | `auto` 档，不做切号（不碰 WPS 主程序目录）；支持只读 `WPS 灵犀/Partitions/lingxi-*/Network/Cookies` 与 `Network/Cookies`（明文及 `os_crypt` 加密 Cookie，兼容 Chromium 130 域哈希前缀；Windows 运行中独占锁库时提示退出灵犀或改用内置登录窗）及内置登录窗授权，接入 7 天签到表（100~200 智点/日）与逐笔智点到期明细 |
| 商汤小浣熊 | ✅ 导入/状态/分桶余额已实测（2026-12-23） | ❓ 代码就绪，待装客户端/登录实测 | `manual` 档（上游每日 300 积分领取强制阿里云 Captcha 2.0 人机验证，仅自动监测待领状态与 4 分桶余额，不代签）；支持本机桌面端 `~/.office-raccoon/agent/config/auth.json` 与内置登录窗导入，暂不做切号 |
| 千问办公 | ✅ 2.8.0 导入/状态/钱包分桶额度已实测（2026-12-23） | ❓ 代码就绪，待装客户端实测 | `none` 档（仅查额度，无每日签到），不做切号也不主动轮换 `refresh_token`；只读 `QwenWorkCN/auth-v2.dat`（与 Qoder 同源的 `os_crypt`），走纯 REST 接口查个人钱包分桶（含到期时间）与团队额度（无需 WASM 签名） |
| 百度搭子 DuMate | ✅ 1.0.104 本机解密/状态/分桶余额已实测（2026-12-23） | ❓ 纯路径只读代码就绪，待装客户端实测 | `auto` 档，暂不做切号；只读 `qianfan-desktop-app/auth.json`（多 profile）+ `.cookie-key`（AES-256-GCM `[12B iv][16B tag][ct]`）；支持 `dumate.baidu.com` / `www.dumate.cn` 双域容灾、统计全部未过期活跃包（与客户端可用积分对齐，跨产品包如 Comate 在明细里标注「Comate 通用」），签到与状态查询均带完整 6 个桌面头并按前后差值记账 |

## 已知问题（跨平台共性，与 mac 无关）

- WorkBuddy 的 `CycleEndTime` 字符串按**用户机器时区**解析（`chrono::Local`）。
  探针样本来自 +8 时区，若上游语义是固定 +8，非 +8 时区用户的批次刷新时间会偏。
  目前没有非 +8 用户的真实反馈，暂不改动；CI 用 UTC 时区跑测试时须避免时区硬编码断言。

## 里程碑

- [x] **M1 编译通过**：`master`（原 `feat/macos` 已合并）在 CI macos runner 上 `cargo check --lib` 绿；
  2026-12-03 本地 arm64 复验：`cargo check`（lib + bin）零告警、`cargo test --lib` 通过
- [x] **M2 平台业务（v0.2.9 起随 dmg 发版）**：MiniMax / WorkBuddy / 妙手 / ZCode / 码道 / Qoder / Trae / 豆包
      的导入、状态/额度与（可切号平台的）换号已随版本发布；个别平台的能力边界与 mac 实测记录见本表「各平台业务功能」
- [x] **M3 凭据层**：`platform::crypto` mac 实现完成（Keychain 主密钥 + AES-256-GCM），
      Electron safeStorage 也补齐（`platform::safe_storage`：钥匙串 `<App> Safe Storage` → PBKDF2-SHA1 1003 轮 → AES-128-CBC 固定 IV）
- [~] **M4 发版（双端同 tag 已跑通，剩签名公证）**：**仅支持 Apple Silicon（M 系列），Intel Mac 不支持**。CI 已加 `macos` job（先出 dmg → artifact → Windows 那个 release job
      一并挂到 GitHub Release 和 Gitee 镜像），tag 一次出双端包。**仍需 Apple Developer
      签名 + 公证**：脚本对 .app 做 ad-hoc 签名（自洽但非可信），用户首次打开被 Gatekeeper 拦，
      macOS 15+ 到「系统设置 → 隐私与安全性」点「仍要打开」，或 `xattr -dr com.apple.quarantine`；
      没有这层 ad-hoc，签名与包内容不一致，网络下载后会被判「已损坏」。
      本地出包：`npm run dmg:mac` → `target/release/bundle/dmg/CheckinBox_<ver>_<arch>.dmg`
      （tauri 自带的 dmg 步骤在当前 macOS 上会挂在 `bundle_dmg.sh`，所以改走 `hdiutil create`，
      见 `scripts/build-mac-dmg.sh`）。应用内更新 mac 已支持（v0.3.6 起）：脚本在 ad-hoc 签名后打
      `CheckinBox_<ver>_<arch>.app.tar.gz` 并用 updater 私钥签名，清单写入 `darwin-aarch64`；
      应用内下载不带 quarantine，之后升级不再触发 Gatekeeper。旧客户端（<=v0.3.5）仍读清单顶层
      `macos.dmg` 字段提示手动下载，清单里继续保留该字段兼容
