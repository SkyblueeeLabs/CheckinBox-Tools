# CheckinBox —— 代理协作约定

## 常用命令

```bash
npm run tauri:dev                                  # 开发模式
npm run tauri:build                               # release exe（tauri build --no-bundle --features custom-protocol）
npx vitest run                                     # 前端测试
cd src-tauri && cargo test --lib                   # Rust 测试
npx tsc --noEmit                                   # 前端类型检查

# 无 GUI 的常用入口（mac 上把 exe 换成 ./target/debug/CheckinBox）
./target/debug/CheckinBox --selftest                       # 自检：加解密 / 时区 / 各平台发现
./target/debug/CheckinBox --import-accounts <包> --password <口令>   # 导入迁移包
./target/debug/CheckinBox --list-accounts                  # 核对账号池
```

## 构建 release：先杀进程，不用问用户

`target/release/CheckinBox.exe` 被占用时构建会**在最后一步失败**（`拒绝访问 (os error 5)`），
Rust 已经编译完了、只差替换文件。所以构建前：

```bash
taskkill //IM CheckinBox.exe //F        # Git Bash；PowerShell 用 /IM /F
tasklist //FI "IMAGENAME eq CheckinBox.exe"   # 确认杀干净
```

- **直接杀，不用问用户**（用户明确要求过）；
- 「关窗口」≠「进程结束」——关窗口默认可能只是最小化到托盘，必须按进程名确认；
- 杀掉会中断正在跑的操作（调度签到 / 切换客户端），所以别在用户明显正操作时杀；
- 构建完直接把 exe 拉起来（`explorer.exe <exe 路径>`）。

更完整的构建坑（cargo PATH、custom-protocol 特性、WebView2 数据目录占用等）
见 `README.md` 的「打包独立 exe」小节。

## 双平台开发规则（Windows + macOS）

> 背景：v0.2.7 起项目开始适配 macOS（分支 `feat/macos`）。以下是保证两端一致性的硬规则，新增功能前先读。

### 分支模型

- `master` = 主线，**永远保持 Windows 可发版**；发版 tag 只打在 master 上。
- `feat/macos` = macOS 适配分支，半成品只待在这里，成熟一个里程碑（如「P0 三平台跑通」）合并一次。
- 合并回 master 前必须在 Windows 侧跑全量回归（`cargo test --lib` + `npm test`）确认零漂移。

### 新增功能前先回答一个问题：这个功能碰平台层了吗？

- **没碰**（UI、签到逻辑、积分解析、迁移文件格式……）→ 正常写，天然双端一致；
- **碰了**（凭据加密、客户端路径、进程检测）→ 必须同时提供两个平台的实现，或在
  `docs/PLATFORM-MATRIX.md` 明确标记 ❌ 并在 UI 上隐藏对应入口；
- **禁止在业务代码里散落 `#[cfg(windows)]`**：平台分支只允许出现在
  `src-tauri/src/core/platform/` 与 provider 内部的平台子模块里。

### 平台层现状（`src-tauri/src/core/platform/`）

平台分支的**唯一合法落点**。目前收进来的能力：

| 模块 | 提供 | Windows | macOS |
|---|---|---|---|
| `platform::crypto` | `protect` / `unprotect` / `backend` | DPAPI（`core/dpapi.rs`） | Keychain 主密钥 + AES-256-GCM（密文前缀 `MC1`） |
| `platform::timezone` | `hint()` 系统时区 → IANA | 注册表 + 映射表 | `/etc/localtime` 符号链接 |

**新代码一律调 `platform::*`，不要再直接调 `core::dpapi`**（`dpapi` 现在只是 Windows 实现细节，
`core/os_crypt.rs` 里那一处是唯一例外：它解的是 Chromium 自己的 DPAPI blob）。

**还散落在业务文件里的 cfg**（M2 待收口，改到这些文件时顺手处理，别新增）：

- `core/launcher.rs` —— 客户端 exe 定位、Toolhelp32 进程检测
- `core/wb_session.rs` —— WorkBuddy 登录态解密（借客户端 exe 跑 Electron 脚本）
- `core/chat_sync.rs` —— junction / 符号链接判定
- `core/trae_key.rs` —— 进程内存扫密钥（mac 永久不支持，桩函数已在）

### 本机 mac 开发环境（不走系统代理）

rustup 官方源在国内实测约 50 KB/s，装一次要半小时以上。装工具链用 USTC 镜像：

```bash
export RUSTUP_DIST_SERVER=https://mirrors.ustc.edu.cn/rust-static
export RUSTUP_UPDATE_ROOT=https://mirrors.ustc.edu.cn/rust-static/rustup
sh rustup-init.sh -y --default-toolchain stable --profile minimal --no-modify-path
```

`--no-modify-path` 意味着 PATH 要自己加：`export PATH="$HOME/.cargo/bin:$PATH"`。

### 平台差异的三个已知事实

1. 凭据加密：Windows 用 DPAPI，macOS 用 Keychain（Electron safeStorage 的密钥也在 Keychain）；
2. Trae 会话迁移在 macOS **永久不支持**（SIP 禁止扫进程内存），UI 不显示开关；
3. Windows 上**无法**交叉编译/检查 macOS 目标（依赖的 build 脚本要 mac 的 cc），
   mac 编译验证只能走 CI 的 macos runner 或用户真机——CI 日志里的报错就是权威待办清单。

### 发版清单（打 tag 前后）

1. 版本号三处 + Cargo.lock → CHANGELOG → release_notes → 官网 site/index.html + site/announcement.json；
2. **官网下载直链随版本更新**：`site/index.html` 里搜 `releases/download/v<版本>`（hero 与下载区共 4 处，Windows exe + macOS dmg），不发新版会 404；
3. 打 tag `v<版本>` → Release workflow（Windows + macOS dmg 双平台）→ 核对双更新源 latest 与官网 announcement。

### 设置页布局约定

「说明」块永远是设置页**最后一块**（`wide`，占满整行），后续新增设置项只排在它上面。
