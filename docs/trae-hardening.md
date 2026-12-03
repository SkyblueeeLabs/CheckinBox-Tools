# Trae CN 协议与加固记录

测试客户端：Trae CN 3.4.20（tronBuild 2.3.103559），2026-11-17。
实现：`src-tauri/src/providers/trae.rs`。

> 所有接口都是客户端内部接口，随时可能变。改动前先跑下面的真机验证，
> 并重新确认客户端 `out/main.js` 里的端点、请求头和错误码。

## 1. 本机登录态

```text
%APPDATA%\Trae CN\User\globalStorage\storage.json
```

- `iCubeAuthInfo://icube.cloudide`：账号凭据，解密后是 JSON：
  `token` / `refreshToken` / `expiredAt` / `refreshExpiredAt` / `userId` /
  `host` / `userRegion` / `account.username` / `account.avatar_url`。
- `iCubeAuthInfo://icube-dc:<设备号>`：设备密钥，解密后是
  `privateKeyPEM` / `publicKeyPEM`（EC P-256，PKCS#8/SPKI PEM）。
- `iCubeAuthInfo://usertag`：uid → 区域标签（`cn`）映射。
- 设备号也写在键名里，不需要解密。
- 值不是明文，是 Trae 自己的 `tc` 格式：

```text
[magic 6 bytes]
[32 bytes key material]
[AES-128-CBC + PKCS7 ciphertext]

plaintext = [SHA-512(data) 64 bytes] [data]
key/iv = SHA-512( SHA-512(key material) || (A || B) ) 的前 32 字节
```

`A/B` 是客户端 `byteCrypto.js` 里两组硬编码常量；标准 magic 是
`74 63 05 10 00 00`（"tc"），少数版本用 private magic `12 39 20 20 02 03`。
解密后必须校验 SHA-512，校验不过按损坏处理。

## 2. 签到与积分

Base：`https://api.trae.cn`（账号凭据里的 `host` 优先）。

| 用途 | 请求 |
|---|---|
| 状态 | `POST /trae/api/v2/ug/checkin_credits/status` |
| 领取 | `POST /trae/api/v2/ug/checkin_credits/claim` |
| 积分 | `POST /trae/api/v2/pay/ide_user_ent_usage` |

公共请求头：

```text
Authorization: Cloud-IDE-JWT <access token>
X-User-Region: CN
x-device-id: <12~20 位纯数字 Aha 设备号>
Content-Type: application/json
```

签到 body：

```json
{"req_source": 1}
```

- IDE（Trae CN）：`req_source=1`，OAuth ClientID `ono9krqynydwx5`
- SOLO（Trae Solo CN）：`req_source=2`，OAuth ClientID `en1oxy7wnw8j9n`

实测状态响应（2026-11-17，未签）：

```json
{
  "checked_in": false,
  "code": 0,
  "credits": 100,
  "did_checked_in": false,
  "enable": true,
  "extra_credits": 100,
  "message": "success"
}
```

领取响应：`{"code":0,"message":"success"}`。
领取后状态变为 `checked_in=true`、`did_checked_in=true`，余额 500→600。

积分口径：

```text
可用积分 = usage_summary.total_amount - usage_summary.consumed_amount
```

`total_balance` 只做交叉校验。`user_entitlement_pack_list` 里：
- `group_name = "每日签到"`：`quota.credits_limit = 100`，31 天有效；
- `group_name = "每月登录积分"`：`quota.credits_limit = 500`，自然月有效；
- “免费”基础包没有 `credits_limit`，跳过。

`credits` 是免费用户当天实际可领；`extra_credits` 是客户端里的会员加成提示，
不能加进当天积分。

## 3. 错误码

| code | 含义 | 处理 |
|---|---|---|
| `0` | 成功 | 记录 |
| `9074` | 设备号不被认可 | 不重试同号；提示重新导入/检查设备号。文案「当前参与用户太多」是幌子 |
| `9095` | 本设备今日已签到 | 终局失败；一台设备一天只能签一个账号 |
| 200 + “太多/拥挤/繁忙/稍后” | 上游拥塞 | 退避后重试，不能记成功 |
| 401/403 | 登录态过期 | 先按刷新护栏处理；失败提示重新导入/授权 |

## 4. 刷新 token

当前客户端用 v3：

```text
POST https://api.trae.cn/trae/api/v3/oauth/ExchangeToken
Content-Type: application/json
x-cloudide-token: <当前 access token>
```

Body：

```json
{
  "ClientID": "ono9krqynydwx5",
  "ClientSecret": "",
  "RefreshToken": "<rt>",
  "DeviceInfo": {
    "DeviceID": "<真机号>",
    "MachineID": "<32 hex>",
    "PlatformCode": "IDE_PC",
    "DeviceType": "PC",
    "DeviceName": "<主机名>",
    "DeviceModel": "",
    "ClientVersion": "3.4.20",
    "DevicePublicKey": "<SPKI PEM>",
    "DeviceBrand": "",
    "DeviceCPU": "",
    "OSInfo": "Windows",
    "OSVersion": "10.0"
  },
  "DeviceProof": {
    "Signature": "<base64 DER>",
    "Timestamp": 1794898893,
    "Nonce": "<32 hex>"
  },
  "IDEVersion": "3.4.20"
}
```

签名原文（换行分隔）：

```text
POST
/trae/api/v3/oauth/ExchangeToken
<ClientID>
<RefreshToken>
<Timestamp>
<Nonce>
```

ECDSA P-256 / SHA-256，输出 **DER** 再 base64。Node 的 `crypto.sign` 默认就是 DER；
Rust 侧必须用 `Signature::to_der()`，不要用 raw `r||s`。

响应取 `Result.Token` / `Result.RefreshToken` / `Result.TokenExpireAt` /
`Result.RefreshExpireAt` / `Result.UserID`。时间戳兼容秒/毫秒。

旧 `/cloudide/api/v3/trae/oauth/ExchangeToken`（`ClientSecret:"-"`）只做兜底，
并且只在 v3 返回 `404/405/501` 时尝试；401、400、业务错误不回落。

## 5. 刷新护栏（与 MiniMax 同款）

Trae 的 RT 是否轮换、旧值是否立即失效尚未实测。为避免把桌面客户端顶下线：

1. 当前客户端登录的账号（`Same`）：
   - 客户端 `Running` / `Unknown`：只从 storage 捕获最新凭据，**绝不自行刷新**。
   - 客户端 `Absent`：可以刷新，刷新成功后备份并回写 `storage.json`。
   - 回写只改 `iCubeAuthInfo://icube.cloudide`，保留设备密钥、会话和其余字段。
2. 非当前账号（`Other`）：可以自刷，只更新账号池。
3. 身份不明（`Unknown`）：客户端 Running/Unknown 时不刷；只有 OAuth 账号且客户端
   确认 Absent 时才允许自刷。
4. 401 抢救：先重读账号池，再按上面的规则捕获或刷新，仍 401 就提示重新导入/授权。
5. 切换客户端账号前：先捕获当前登录，再关闭客户端，目标凭据临期则强制刷新；
   刷新失败拒绝切换（与 MiniMax 的 `switch_cred_guard` 同策略）。

## 6. 多账号设备号

一台设备一天只能签一个账号（`9095`）。账号凭据里拆成：

- `login_device_id`：真机号，OAuth 登录和刷新 DeviceInfo 用；
- `checkin_device_id`：签到 `x-device-id` 用。

第一个账号优先用真机号；后续账号从真机号同源衍生（前缀不变，末 4 位递增），
避免撞号。已有合法设备号必须沿用，不要每次导入都换。

衍生号是否会被 `9074` 拒还需第二个测试账号验证。验证不通过时，多账号只能退回
「一机一号」或独立 Windows 用户配置。

## 7. 已验证 / 未验证

已验证（2026-11-17，本机）：

- `tc` 解密能得到 token / refreshToken / userId / 昵称 / 设备密钥；
- 状态查询：未签 `checked_in=false`、`credits=100`、`enable=true`；
- 真实 claim：`code=0`，余额 500→600，状态变 `checked_in=true`；
- 积分包解析：每日 100 + 每月 500；
- ECDSA DER 签名可被本地公钥验证；
- 换号预检：目标账号 `CheckLogin=false` 时拒绝写入，当前客户端重新拉起并保持原账号登录；
- 浏览器 OAuth：PKCE + 本地回调 + v3 AuthCode 交换成功；OAuth token 绑定客户端同一把设备密钥；
- A↔B↔A 切换成功，`storage.json` 按代备份，`conversation-tips` / `ModularData` 等会话目录
  **文件保留未清空**（但列表按账号过滤，切过去看到的是空列表，见 §10），两个账号都可继续签到/续期；
- 多账号签到：A 用真机号、B 用同源衍生号，同机同日各 +100，未触发 9074/9095；
- v3 刷新（DeviceProof）真机成功：用 OAuth 独立凭据刷新后，新 token 已回写账号池。

未验证：

- 旧 refresh token 是否立即失效（现实现总是持久化新值，不依赖旧值）。

已补验证（2026-12-01）：切号后聊天记录**按账号隔离**，不是共享——详见 §10。

## 8. 换号实测与结论（2026-11-17）

- 本机导入两个账号后，在客户端手动登录新号，老号的 access token 调用
  `CheckLogin` 返回 `Result.IsLogin=false`，refresh 也返回失效。
- 直接切到老号：客户端启动后清空 `iCubeAuthInfo://icube.cloudide`，停在未登录状态。
  已从切换前的备份恢复新号。
- 已加换号预检：写入前先 `CheckLogin`；失败则强制刷新一次再校验；仍失败就拒绝写入，
  并重新拉起当前客户端。复测切到老号被拒绝，新号保持登录，`storage.json` 未被覆盖。
- 结论：本机导入只能保证「当前登录账号」的会话；手动登录另一账号会作废旧会话。
  多账号 A↔B 必须用 OAuth 独立授权（每个账号有自己的 refresh token）。
- OAuth 实测：浏览器登录老号拿到独立凭据后，切到老号成功；再切回新号也成功。
  换号只改 `iCubeAuthInfo://icube.cloudide` / `usertag`，设备密钥和会话目录不动；
  两个账号的 `CheckLogin` 均通过。换号预检继续保留，失效目标仍会被拒绝。

## 9. 验证命令

```bash
# 只读：本机登录态能解出
cd src-tauri
cargo test --lib -- --ignored 本机Trae登录态能解出

# 只读：本机签到状态能查
cargo test --lib -- --ignored 本机Trae签到状态能查

# 全部 Trae 单测
cargo test --lib trae
```

日志里不要出现 token / refreshToken / 设备私钥；需要取证时只记录状态码、code、
余额和脱敏后的字段名。

## 10. 会话记录与账号隔离（2026-12-01 实证）

现象：Trae CN 从账号 A 切到 B 后，会话列表为空；切回 A 列表恢复。**旧会话没有丢，是看不到。**

| 层 | 事实 | 取证 |
|---|---|---|
| 本地会话库 | `%APPDATA%\Trae CN\ModularData\ai-agent\database.db`（本机 55 MB），**SQLCipher 加密** | 文件头非 `SQLite format 3`；`modules/ai-agent/harness.dll` 含 `storage-db/src/connection/encryption.rs`、`sqlcipher_export('encrypted')` |
| 会话归属 | 会话表不直接带 uid：`chat_session.project_id → project.user_id` | 列表 SQL `FROM chat_session s JOIN project p ON p.project_id = s.project_id WHERE p.user_id = ? AND p.deleted_at IS NULL AND s.deleted_at = 0 …`（`sqlite_session_store/listing.rs`） |
| 账号隔离痕迹 | `User/globalStorage/state.vscdb` 里 `<uid>:revert:attachment-meta:v1:session:*`、`solo-lite-mode-state-map-<uid>`、`solo-lite:content-map:<uid>`；`conversation-tips/CN.<uid>.<hash>.json` 全部按 uid 命名 | 本机两个 uid `1241824878408939` / `498558650815546` 各自独立 |
| SOLO 远程会话 | `env: remote` 会话列表来自服务端 `GET /api/remote/v1/chat_sessions`（`chat.listSessions`），按当前账号 token 返回 | `node_modules/@byted-icube/solo-lite/dist/1504.*.mjs`；本地无法合并 |
| 密钥 | 不在任何环境变量里（ai-agent 启动只透传 `DB_PATH`/`FILE_BASE_DIR`），也不是 `machineid` 明文 | **未逆向出来** |
| uid 合并表 | 官方有 `uid_fusion_mapping(old_user_id → new_user_id)`，说明存在服务端账号合并时自动迁移的逻辑 | `harness/storage-db/migration/src/migration_version/m20260923_000001_create_uid_fusion_mapping.rs` |

与 WorkBuddy 的差别：WorkBuddy 的 `workbuddy.db` 是明文 SQLite，`chat_sync.rs` 直接改 `user_id`
即可把会话合并给目标账号；Trae 多出三道坎——① SQLCipher 密钥、② 归属走 `project` 表（迁移要同时处理
`project.user_id` 与 `project_kind`），③ SOLO 远程会话在服务端、本地改不了。

CheckinBox 现状（2026-12-02 起）：`core/chat_sync.rs::supports()` 对 `workbuddy | trae` 开放，Trae 切号时按
「换号同步聊天记录」开关（v0.3.0 起默认开）走 `core/trae_session.rs::sync_on_switch`，实现见 §12。
（之前：只对 `workbuddy` 开放，Trae 切号只备份 `storage.json`，不迁移会话。）

## 11. GitHub 方案调研与借鉴评估（2026-12-01）

### 11.1 候选仓库

| 仓库 | 许可证 | 语言/栈 | 与本需求的关系 |
|---|---|---|---|
| [bean0283/twin-switch](https://github.com/bean0283/twin-switch) | **MIT** | Tauri 2 + Rust + React（同栈） | **已实现「切号顺带复制会话」**：内存扫密钥 → 页级解密 → `copy_session` 改写归属 → 增量加密回写 → 原子替换。源码已拉到 `D:/Project/Github-Project/twin-switch/`（仅 core 模块） |
| [bean0283/trae-switch-cn](https://github.com/bean0283/trae-switch-cn) | MIT | 同上前身 | 只做 Trae CN，功能是 twin-switch 子集 |
| [yiyiqd/trae-session-export](https://github.com/yiyiqd/trae-session-export) | **无许可证** | Python | 页级解密 + 内存扫密钥的**原始思路来源**；**只能参考思路，不能抄代码** |
| [nerv-base/mytoken](https://github.com/nerv-base/mytoken) `internal/traekey` | MIT | Go | macOS 用 lldb 扫进程内存；独立佐证「密钥只存在于进程内存」 |
| [jlcodes99/cockpit-tools](https://github.com/jlcodes99/cockpit-tools) | 无 | Electron | 本项目既有参考；未做 Trae 会话迁移 |
| 810906591/TraeAccountSwitcher | MIT | C# WPF | 只切凭据，不碰会话 |

### 11.2 技术结论（三个独立来源互证）

- `database.db` 是 **SQLCipher 4**：AES-256-CBC、HMAC-SHA512、`page_size=4096`、`reserve=80`，逐页独立加密。
- 密钥 = **32 字节随机数、按安装生成、只存在于打开过库的进程内存里**（bundle / 配置 / keychain / 库文件里都没有）。
  获取方式：`VirtualQueryEx` + `ReadProcessMemory` 枚举 `Trae CN.exe` 内存，找 64 位 hex 候选，
  用首页 salt 做 HMAC-SHA512 校验（`verify_page1_hmac`）。**不需要链接 SQLCipher**，纯 RustCrypto 即可页级解/加密。
- 因此**必须在关闭客户端之前拿到密钥**；拿到后可存盘复用（twin-switch `save_key`/`load_saved_key`）。
- 会话归属改写 = 复制会话行（新 `session_id`/`message_id`）+ 新建/复用目标 uid 的 `project` 行
  （`user_id = dst_uid`）+ 补齐 `session_project` / `chat_turn` / `agent_run`，否则会话打开后无法继续对话。
  `dst_uid` 必须是**客户端真实 uid**（`1241824878408939` 这种），不能是工具内部账号 id。
- 已关联会话要做「就地同步」而不是再复制一份，否则每切一次号多出一个重复会话（twin-switch 2026-10-31 实测坑）。

### 11.3 能否做到 WorkBuddy 的效果

**能，但有三条边界要先说清：**

1. 只覆盖**本地库里的会话**（IDE Builder 对话、SOLO 本地缓存行）。SOLO `env: remote` 会话的正文在服务端
   （`GET /api/remote/v1/chat_sessions`），本地复制的是索引/缓存，能否在目标账号下正常打开**需真机验证**。
2. twin-switch 自己标注的未定义行为：目标账号的**云端同步可能清理本地孤儿行**，导入会话有被覆盖的风险。
3. 密钥扫描依赖客户端正在运行；若用户从未在运行中扫过、又直接用 CLI 冷切换，则复制步骤只能跳过
   （twin-switch 的处理：复制失败不阻断切号，单独报 `copy_error`）。

### 11.4 借鉴方案（映射到本项目）

| twin-switch 模块 | 行数 | 落到本项目 | 说明 |
|---|---|---|---|
| `trae_memory_scan.rs` | 928 | 新建 `core/trae_key.rs` | 改用本项目的 `windows-sys 0.59`（需加 `Win32_System_Diagnostics_Debug`、`Win32_System_Memory` 两个 feature）；密钥存 DPAPI（复用 `core/dpapi.rs`） |
| `trae_decrypt.rs` + `trae_import.rs::encrypt_sqlcipher_page / write_db_incremental` | ~600 | 新建 `core/trae_db.rs` | 页级解/加密 + 增量回写 + 原子替换；新增依赖 `pbkdf2 0.12`、`hex 0.4`，其余 `aes/sha2/hmac/rusqlite` 已有 |
| `trae_import.rs::copy_session` 及辅助 | ~670 | 并入 `core/trae_db.rs` | 动态列交集复制，补 `session_project/chat_turn/agent_run` |
| `trae_switch.rs::switch_to_with` 的时序 | — | 改 `core/client_switch.rs` 的 Trae 分支 | **关客户端前**扫密钥 → 关客户端 → **写凭据前**复制会话 → 写凭据 → 启动 |
| `trae_backup.rs`（页级增量备份） | 1103 | 第一期**不移植** | 改为整库 + WAL/SHM 文件级备份到现有 `backup_root("trae", op)`，复用 `BackupPanel`；本机库 55 MB 可接受 |
| UI 开关 | — | `AgentGroupPanel` 的「换号同步聊天记录」 | `chat_sync::supports()` 加 `"trae"`；`CHAT_SYNC_HINT` 加 Trae 文案与边界提示 |

预计移植量 ≈ 1.5k 行 Rust（裁掉 twin-switch 的多客户端/国际版/清理/网关部分）+ 测试 + 真机回归。
所有移植文件头保留 `// 移植自 bean0283/twin-switch (MIT)` 与版权声明，`ThirdPartyNotices` 补一条。

### 11.5 建议的验证顺序

1. 只读验证：用 twin-switch 的扫描逻辑在本机扫出密钥 → 解密 `database.db` 副本 → 确认能看到两个 uid 的
   `project` / `chat_session` 行（证明 §10 的归属结论）。
2. 副本写入验证：在解密副本上对 uid B 复制 uid A 的 1 条会话 → 加密回写到**临时文件** → 用密钥重新解密自检。
3. 真机 A→B：整库备份 → 切号并复制 → 客户端里确认会话可见、可打开、可继续对话；再 B→A 验证「就地同步」不重复。
4. 回归：其他 7 个平台切号零漂移；Trae 切号在「未扫到密钥」时退化为现有行为。

## 12. 实现（2026-12-02）

### 12.1 模块

| 模块 | 职责 | 来源 |
|---|---|---|
| `core/trae_key.rs` | 从运行中的 `Trae CN.exe` 进程内存扫 SQLCipher 密钥（`VirtualQueryEx` + `ReadProcessMemory`），首页 HMAC 校验；DPAPI 存盘于 `<data_dir>/trae_session_key.bin`，之后优先复用并每次校验 | 移植 twin-switch `trae_memory_scan.rs`（MIT），Win32 API 改为直接 `extern "system"` 声明 |
| `core/trae_db.rs` | SQLCipher 4 页级解 / 加密、整库解密、WAL 已提交帧合并、只重写变动页的增量回写（逐页回读校验）、原子替换（失败自动回滚） | 移植 twin-switch `trae_decrypt.rs` / `trae_import.rs` / `trae_delete.rs` / `trae_backup.rs`（MIT） |
| `core/trae_session.rs` | 在明文副本上改归属：`reassign_sessions(from_uid → to_uid)`；`sync_on_switch` 串起 解密 → 合并 WAL → 改归属 → checkpoint → 增量回写 → 原子替换 | 本项目；参考 twin-switch `ensure_project_for` |
| `core/chat_sync.rs` | `supports()` 加 `trae`；`sync_trae_on_switch` 把结果映射成 `ChatSyncReport{action:"moved"}`；备份列表 / 删除支持 `trae` | — |
| `core/client_switch.rs` / `commands.rs` | Trae 的来源 / 目标都用**真实 uid**（`cred.user_id`，不是账号池的哈希 id）；`switch_account` 在 `begin_switch` **关客户端之前**调用 `trae_key::prepare_before_close()` | — |
| `AgentGroupPanel.tsx` | 开关与边界提示文案 | — |

新增依赖：`pbkdf2 0.12`、`hex 0.4`。

### 12.2 与 §11.4 方案的差异

- **语义改为「挂到目标账号」（move）而不是「复制副本」（copy）**：与 WorkBuddy 的 `remap user_id` 一致 ——
  会话 id 不变、不新建副本，切回来再挂回去。twin-switch 选 copy 是为了「源账号也能继续看」，代价是每次切号
  多一份副本、需要额外的「关联 / 就地同步」子系统（`trae_session_links.rs` 2k 行）。本项目只要「跟着当前账号走」，
  move 更简单也不会重复。
- **不移植页级增量备份**：旧库三件套由原子替换整体移入 `chat_history\trae\_backups\<op>\_old\`（本机库 55 MB），
  复用现有 `BackupPanel` 的列出 / 删除。
- **扫描策略加了 `x'<key>'` 字面量**：本机实测密钥在内存里是 JS 字符串 `"x'<64hex>'"`，**后面不跟库盐**，
  twin-switch 的盐预筛命中不了、只能落到最慢的全量校验（本机 185 s）。按 `x'…'` 形态直接找后 **3.5 s** 命中。

### 12.3 本机验证结果（2026-12-02）

| 步骤 | 命令（`--ignored` 真机测试） | 结果 |
|---|---|---|
| 1 只读 | `本机Trae会话库能扫密钥并解密` | 密钥 64 hex；解密 13 830 页 466 ms；合并 WAL 99 帧；`integrity_check = ok`；uid …15546 10 条、…08939 1 条 |
| 1 扫描耗时 | `本机Trae密钥扫描耗时` | 盐预筛：私有堆 936 MB 7.3 s 未命中；`x'…'`：442 MB **3.5 s** 命中（pid 38288，utility 进程） |
| 2 临时副本端到端 | `本机Trae会话迁移临时副本端到端` | A→B 942 ms，moved=1（复用 B 同路径项目），回写 57 页 228 KB；重新解密核对 A=0 / B=11；B→A 694 ms，moved=11，新建 2 个项目；核对恢复 A=11 / B=0；备份目录留有 `_old/database.db.old` |
| 单测 | `cargo test --lib` | 178 通过（新增 11：页级加解密往返、增量回写、原子替换回滚、WAL 解析、x'…' 扫描、reassign 复用/新建/切回） |
| 前端 | `npm test` | 158 通过（新增 Trae 开关文案用例） |
| 3 真机切号 | 待用户在 Trae 运行时执行 A→B | **未做**：需确认 SOLO 远程会话在目标账号下能否正常打开 |

### 12.4 已知边界

- 密钥只在客户端运行时可扫；已存盘的密钥若因客户端重启而变化，`resolve_key` 会用首页 HMAC 发现失效并重扫；
  客户端没运行又没存过密钥 ⇒ 本次不迁移（日志 + toast 如实报）。
- 本机库为 WAL 模式：解密后必须合并 WAL，否则回写后客户端刚写的内容会丢（已做，且 `plain` 副本改完后强制 checkpoint）。
- SOLO `env: remote` 会话正文在服务端；本地只迁移索引 / 缓存行，客户端是否接受需真机确认。
- `work_mode='work'` 的项目：目标账号没有同路径项目时新建的项目 `work_mode` 置空（照抄会被客户端连会话一起清掉，
  twin-switch 2026-10-29 实测）。
- Trae 的账号池 id 是 `sha256(uid)[..16]`，**不能**写进 `project.user_id`；代码里来源 / 目标都取 `cred.user_id`。

## 13. 现场事故：切号后客户端「登录不完整」（2026-12-02）

现象（用户实测，开关**未开**）：从账号 B 切到 A 后，A 的会话列表空、Trae 内模型列表 / 页面加载失败；
再切回 B 同样空。用户怀疑是「换号同步聊天记录」把数据搬走或删了。

### 13.1 排查结论：数据没丢，也不是本功能干的

| 证据 | 结果 |
|---|---|
| `chat_history\trae\_backups` | **不存在** → `trae_session::sync_on_switch` 从未执行 |
| `%APPDATA%\CheckinBox\config.json` 的 `scheduler.agents.trae` | `{}`（`chat_sync_enabled` 默认 false） |
| `trae_session_key.bin` 修改时间 | 09:24（我的真机测试写的），不是切号时间 10:04 |
| 解密实时库副本（10:13） | 13 830 页、`integrity_check=ok`、uid …08939 **1 条**、uid …15546 **10 条**、`project` 行数与昨天一致 |
| `client_login_backups\trae` | 最新一条是 12-01 23:33；**今天没有新备份** → `switch_trae` 没执行过 |
| `config.json` / `accounts.json` 修改时间 | 都是 10:05:45（= 导入账号时刻），没有「切号后写 active 账号」的痕迹 |

也就是说：**本工具今天没有执行过切号**（`write_local_credential` 每次都会先备份 `storage.json`，没有备份就是没跑过）。
会话数据也完好（A 1 条、B 10 条），「看不到」是**客户端读不出来**，不是被搬走或删除。

时间线还原：10:04:31 导入 B → 10:04:39 客户端以 **A** 启动（用户在客户端里手动切过账号）→ 10:05:45 导入 A →
10:05:46 客户端以 **B** 启动。两次手动切号相隔约 1 分钟，Trae 服务端按「同一设备只保留一次有效登录」处理，
第二次登录后客户端就停在 `boot_config_not_ready`。

### 13.2 客户端为什么读不出来

`%APPDATA%\Trae CN\logs\20261202T1004*`：

```
[HubNet] user has logged in                     ← storage.json 里有登录态
[HubNet] startup recovery completed, loginSucceeded=false   ← 但 hub 登录失败
[ServerError] endpoint=chat.listSessions httpStatus=200 bizCode=5031001 message=boot_config_not_ready
[ModelService] Failed to load model list {"code":5031001,"message":"boot_config_not_ready"}
[RealtimeInitService] Local stream error: boot_config_not_ready
```

`boot_config_not_ready` 是服务端返回的「这个登录还没完成引导」。客户端因此：
会话列表（`chat.listSessions`）拿不到 → 空；模型列表拿不到 → 页面加载失败。**切回另一个账号也一样**，
因为每次切换写进去的都是「快照凭据」，客户端始终无法完成一次完整的引导登录。

### 13.3 根因与影响面

- 直接触发：**在客户端里手动连续切号**（两次相隔约 1 分钟）。Trae 同一设备只保留一次有效登录，
  第二次登录会作废前一次会话；客户端拿到一个「token 有效但引导未完成」的状态 ⇒ `loginSucceeded=false`
  ⇒ `chat.listSessions` / 模型列表全部 `503 boot_config_not_ready` ⇒ 会话列表空、页面加载失败。
- 与本功能无关：开关没开、代码没跑、库没改（13.1 的证据链）。
- 但**换号本身仍有风险**：两个账号都是 `cred_source = client_import`（本机导入），共用同一个设备号
  `4052129379832891` 与同一对设备密钥。§8（2026-11-17）早就写明「本机导入只能保证当前登录账号；
  多账号 A↔B 必须用 OAuth 独立授权」—— 用导入凭据去切号同样会让客户端进入上面这个状态。

### 13.4 处置

- **代码**：`providers/trae.rs::preflight_switch` 增加硬门槛 —— `cred_source != "oauth"` 直接拒绝切号，
  并提示「请先对该账号点『添加账号』用浏览器授权一次，再切号」。CLI 的 `cli_switch_client` 走同一条预检，
  一并拦住。这样工具不会再把客户端切进 `boot_config_not_ready`。
- **用户侧恢复**（客户端现在是坏的，与工具无关）：在 Trae 里**退出登录 → 重新登录**一次，
  客户端会重新拉 boot config，会话列表与页面即恢复；本地库与会话数据一直没动。
- **会话同步功能**：保留，但实际只在浏览器授权的账号上可用（导入账号现在被拦在切号之前）。

### 13.5 第二轮：浏览器授权的账号切过去仍显示未登录（同日修复）

用户按 §13.4 改成「浏览器授权」两个账号后切号，客户端启动即退回未登录。客户端日志给出了确切原因：

```
[OAuthMarscodeService] loaded device key pair from storage
[exchangeTokenByRefreshToken] POST https://api.trae.cn/trae/api/v3/oauth/ExchangeToken
[CodeWindow] Request failed: url=.../oauth/ExchangeToken, statusCode=401
[Request Error] Error.Code=20403, Message="Token device not match."
[MainICubeAuthManager] refreshToken failed RefreshTokenInvalid
[MainICubeAuthManager] clearUserInfo          ← 客户端把登录态清了
```

同时启动日志里有 `[ICDRS] did: 4052129379832891, rdid: 4052129379832891` —— 客户端**运行时设备号**是
`4052129379832891`，而授权时我们用的是 `3782232960342609`。

根因：`begin_authorization` 从 `read_local_auth()` 取设备身份，而后者要求「storage 里有 token+uid」。
用户当时客户端是**登出状态** ⇒ `read_local_auth()` 返回 None ⇒ 退回 `machine_device_id()` **自建设备号** +
自建密钥对。token 在服务端按设备绑定，写进客户端后 `ExchangeToken` 报 `Token device not match`，
客户端 401 → `clearUserInfo`。

修复（`providers/trae.rs`）：

- 新增 `client_runtime_device_id(app_dir)`：读 `%APPDATA%\Trae CN\ahanet\tt_net_config.config`
  里的 `device_id&#*<id>` —— 这是客户端 ICDRS 真正使用的设备号，**与登录态无关**。
- 新增 `client_device_identity(app_dir)`：真实设备号 + storage.json 里 `icube-dc:<id>` 的密钥对；
  登录态清空后这对密钥仍在，所以不依赖登录。
- `begin_authorization` 改为只用它；读不到就**拒绝授权并提示先启动一次客户端**，不再自建设备号。
- `preflight_switch` 增加校验：凭据 `login_device_id` 必须等于 `client_runtime_device_id`，
  否则拒绝切号并提示「该账号授权绑定的设备与本机不一致，请重新授权」。
- 真机验证：`本机Trae设备身份与客户端运行时一致`（ignored 测试）→ runtime = identity = `4052129379832891`，
  密钥对可解（登出状态下同样成立）。

注意：修复前授权的那两个账号（绑定 `3782232960342609`）已不可用，需要在本机重新点「添加账号」授权
（同 uid 会覆盖池内旧条目）。

### 13.6 第三轮：uid 融合（同日修复）

设备号修好后，窗口里开始出现另一种「未登录」：授权成功、切号也写入了，但客户端把它当成**新用户**——
会话一条看不到。根因是 Trae 做过一次 uid 融合：

- 客户端登录态里的 `auth.userId` 是**旧 IDE uid**（`project.user_id` 用的也是它）；
- OAuth / ExchangeToken 返回的是**业务 uid**；
- 两者靠 `auth.uidFusionInfo = {businessUid, oldUid, newUid, businessStatus}` 关联，
  客户端代码 `uidFusion.js` 里 `userId = uidFusionInfo.oldUid || userId`。

本机实测（客户端日志 `updateUidFusionInfo` + 解密库 `uid_fusion_mapping` 表）：

```
{"userId":"498558650815546",
 "uidFusionInfo":{"businessUid":"168680521850617","oldUid":"498558650815546",
                  "newUid":"168680521850617","businessStatus":3}}
uid_fusion_mapping: 1241824878408939 → 59804565116907
                    498558650815546 → 168680521850617
```

我们以前把 OAuth 返回的业务 uid 直接写成 `auth.userId` ⇒ 客户端按业务 uid 查 `project.user_id`，
而库里全是旧 IDE uid ⇒ 空列表。

修复：

- 新增 `trae_session::lookup_ide_uid(business_uid)`：从解密库 `uid_fusion_mapping` 查
  `old_user_id`（注意该表列是整型亲和，比较必须 `CAST(... AS TEXT)`，否则永远查不到）。
- `commands.rs::prepare_switch_cred` 的 trae 分支：切号前解析出 `ide_user_id` 写回凭据。
- `build_login_storage`：`auth.userId = ide_user_id`，并写
  `uidFusionInfo = {businessUid: 业务 uid, oldUid: ide uid, newUid: 业务 uid, businessStatus: 3}`；
  `usertag` 也按 IDE uid 记。
- `client_switch::finish_switch` 的会话迁移目标 uid 同样改用 `ide_user_id`（否则会「迁移 0 条」）。
- 真机验证：`lookup_ide_uid` → `59804565116907 → 1241824878408939`、`168680521850617 → 498558650815546`。

⚠️ 遗留：修复前授权的两个账号，凭据里 `user_id` 是业务 uid、`login_device_id` 是错设备，必须重新授权。

### 13.7 第四轮：同一账号出现两条 / 提示「不在账号池、与当前账号不一致」

现象：会话同步与登录都正常后，账号池里同一个 Trae 账号出现两条，其中一条被标成「与当前账号不一致」。

根因还是 uid 融合（§13.6）：**账号池的身份 id = `sha256(uid)[..16]`**，而两条记录用了不同的 uid ——

- 「从本机导入」的条目：uid = 客户端 `auth.userId` = **IDE uid**（`498558650815546`）；
- 「浏览器授权」的条目：uid = OAuth 返回的**业务 uid**（`168680521850617`）。

同一个账号因此有两个 id；同时 `client_login_state()` 拿客户端 `auth.userId`（IDE uid）去和凭据
`user_id`（业务 uid）比，永远不相等 ⇒ 提示「不在账号池 / 与当前账号不一致」。

修复：

- `credential_uid(cred)`：身份统一取 `ide_user_id`，没有才退回 `user_id`；
  `account_from_cred` / `client_login_state` 都改用它。
- 授权成功后立即 `lookup_ide_uid(业务 uid)` 填 `ide_user_id`（解析不到留空，切号前还会再试）。
- `AccountStore::migrate_trae_identity()`（`load()` 时一次性执行）：对每条 Trae 记录按 `ide_user_id`
  重算 id —— 目标不存在就改名；已存在就**合并**（同一账号优先保留可切号的 `oauth` 凭据，其次保留较新的）；
  凭据缺 `ide_user_id` 的，先用本地库映射补上并写回。
- 单测：`Trae账号按IDE_uid合并并优先保留oauth凭据`。
- 顺带清理：`build_login_storage` 每次切号只保留**本次目标设备**的 `icube-dc:<id>` 键，
  历史版本在「客户端登出状态」下自建的多余设备键会被删掉（客户端只认
  `ahanet/tt_net_config.config` 里的设备号，多余键没有作用）。

### 13.8 升级影响面（给用户答疑）

| 用户情况 | 升级后要不要重新授权 |
|---|---|
| 只用签到，从不切号 | **不用**。导入凭据照常刷新，签到不受影响 |
| 用「本机导入」账号切号 | **要**（一次）。导入凭据没有独立登录会话，切号会被拦并提示授权 |
| 升级前浏览器授权、且授权时客户端处于**登出**状态 | **要**（一次）。token 绑在自建设备号上，切号会被拦 |
| 升级前浏览器授权、且授权时客户端**已登录** | **不用**。设备号一致；`ide_user_id` 启动时自动回填 |
| 账号池里出现重复条目 | **不用**。启动时自动按 IDE uid 合并（oauth 优先） |
| 之前被旧版本切坏客户端（`boot_config_not_ready`） | 需要在 Trae 里退出重登一次，工具无法替客户端完成引导 |

重新授权**不需要**用户先在 Trae 里手动登录：授权流程现在直接读 `ahanet` 里的真实设备号，
登出状态也能拿到正确的设备身份。

### 13.9 重新授权会不会多出一条账号

不会。三层保证：

1. **同一 id 覆盖**：账号池 id = `sha256(IDE uid)[..16]`，重新授权算出同一个 id ⇒
   `AccountStore::upsert` 走同 key 覆盖（昵称/时间/凭据都更新，不新增）。
2. **身份兜底**：授权时若本地库查不到 `uid_fusion_mapping`（`ide_user_id` 为空），算出的 id 会与旧条目不同。
   `upsert` 会先在池里按「同 IDE uid 或同业务 uid」找现有条目，找到就**沿用它的 id** 覆盖
   （`find_trae_same_identity`）。
3. **启动迁移**：`migrate_trae_identity()` 在 `load()` 时把任何残留的同身份条目合并（oauth 优先）。

单测：`Trae重新授权覆盖原条目而不是新增`（先按业务 uid 建、再带 ide_user_id 授权 → 仍只有一条）。
