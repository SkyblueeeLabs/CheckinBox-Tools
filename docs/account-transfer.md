# 账号导入 / 导出（换电脑迁移）方案

> 起草 2026-12-02 · 状态：**待确认**（文末三个决策点）· 归属：`docs/account-transfer.md`
>
> 参考实现：`D:/Project/Github-Project/cockpit-tools`（`src/services/accountTransferService.ts`、
> `crates/cockpit-core/src/modules/*_account.rs` 的 `export_accounts`）。

## 1. 为什么不能直接拷 `accounts.json`

| 约束 | 说明 |
|---|---|
| **DPAPI 机器绑定** | `accounts.json` 里的凭据是 `CryptProtectData` 加密的（`core/dpapi.rs`），换个 Windows 用户/机器**解不开**。所以导出必须先用它能解的方式取出明文，再重新加密 |
| **凭据含机器相关字段** | MiniMax 存了 `auth_file`（本机绝对路径）、Trae 存了 `login_device_id` + 设备密钥对。这些在新机器上要么无效、要么有害 |
| **有设备绑定的凭据** | Trae 的 token 在服务端按设备绑定（2026-12-02 实测：设备号不一致 → `ExchangeToken` 401 `20403 Token device not match` → 客户端清登录态）。导出过去也**不能直接用** |
| **文件是 bearer 凭据** | 拿到文件等于拿到账号；必须默认加密，明文导出要二次确认 |

## 2. 端口性矩阵（决定"导过去能不能用"）

| 平台 | 凭据里有什么 | 换机器后 | 导入时怎么处理 |
|---|---|---|---|
| WorkBuddy | `uid` + access/refresh token | ✅ 可用（token 不绑设备） | 原样导入，首次调用若 401 走既有强制刷新 |
| MiniMax Code | access/refresh + `login_epoch` + `auth_file` | ✅ 可用 | **丢弃 `auth_file`**，首次签到按本机客户端重新定位；无客户端时走纯 API |
| Qoder CN | access/refresh + user_id（`auth.v1.dat` 已解出） | ✅ 可用 | 原样导入，切号时写回本机 `auth.v1.dat` |
| CodeArts（码道） | `refresh_token` + DPoP 密钥对（JWK） | ✅ 可用（密钥对可迁移） | 原样导入；切号写 `secretStorage` 前先备份 |
| ZCode | 本地 `credentials.json` 解出的 token | ✅ 可用 | 原样导入 |
| 豆包 / 妙手 | 网页 sessionid / token | ✅ 大概率可用（未实测） | 原样导入，标记「未实测」 |
| **Trae CN** | token + `login_device_id` + 设备 PEM + `ide_user_id` | ❌ **不能直接用**（设备绑定） | 只导入**身份信息**（`ide_user_id`/昵称），凭据标 `requires_reauth=true`，卡片提示「换机后需重新授权」；**不写设备字段**，避免造出一个"看着已登录其实登录不了"的账号 |

> 结论：**5 个平台真正可迁移，Trae 需要在新机器上重新授权一次**（授权流程现在不要求先登录客户端）。

## 3. 文件格式

### 3.1 原生格式（默认）

```jsonc
{
  "schema": "checkinbox.account-transfer",
  "version": 1,
  "exported_at": "2026-12-02T07:10:00Z",
  "source": { "app": "CheckinBox", "app_version": "0.2.6", "os": "windows", "machine": "a66b3c1b(前 8 位)" },
  "encrypted": true,                       // false 时直接内联 accounts
  "kdf":     { "alg": "pbkdf2-sha256", "iter": 210000, "salt": "base64" },
  "cipher":  { "alg": "aes-256-gcm", "nonce": "base64" },
  "payload": "base64(密文)",                // 明文结构见下
  "accounts": [ /* encrypted=false 时才出现 */ ]
}
```

明文 payload：

```jsonc
{
  "accounts": [
    {
      "provider": "workbuddy",
      "label": "Skyblueee.",
      "origin": "浏览器授权",
      "created_at": 1796177145,
      "portable": true,               // false = 换机不可用（Trae）
      "requires_reauth": false,
      "credential": {                 // 只放白名单字段
        "uid": "ea3f2957-…",
        "access_token": "…",
        "refresh_token": "…",
        "access_token_expires_at": 1796…
      }
    }
  ]
}
```

白名单在 `core/transfer.rs` 里按平台声明（例如 Trae 只导 `ide_user_id` / `nickname` / `cred_source`），
**不做通配拷贝** —— 避免把机器路径、设备私钥带出去。

### 3.2 兼容格式（可选，导出时勾选）

直接产出 cockpit-tools 的迁移包结构（在 Cockpit Tools「设置 → 数据管理 → 数据导入」使用），便于两边互相导入：

```jsonc
{
  "schema": "cockpit-tools.account-transfer",
  "version": 1,
  "exported_at": "2026-12-02T07:10:00Z",
  "summary": { "platform_count": 4, "account_count": 6 },
  "platforms": {
    "workbuddy":   { "account_count": 1, "exported_data": [ { "email": "", "uid": "...", "nickname": "...", "domain": "...", "access_token": "...", "refresh_token": "...", "expires_at": 1800000000000 } ] },
    "minimaxcode": { "account_count": 1, "exported_data": [ { "email": "", "uid": "...", "nickname": "...", "access_token": "...", "refresh_token": "...", "expires_at": 1800000000000 } ] },
    "qoder_cn":    { "account_count": 1, "exported_data": [ { "email": "", "user_id": "...", "display_name": "...", "auth_user_info_raw": { "id": "...", "name": "...", "token": "...", "refreshToken": "...", "expireTime": "1800000000000", "login_source": "qoder_cn" } } ] },
    "zcode":       { "account_count": 1, "exported_data": [ { "id": "", "auth_mode": "oauth", "provider": "bigmodel", "email": "", "user_id": "...", "display_name": "...", "access_token": "...", "zcode_jwt_token": "...", "created_at": 1796177145, "last_used": 1796177145 } ] }
  }
}
```

各平台与 Cockpit Tools 兼容结论：
- **WorkBuddy**（`workbuddy`）：✅ 双向完全互通（`expires_at` 统一为毫秒，保留 `domain` / `enterprise_id`）；
- **MiniMax Code**（`minimaxcode`）：✅ 双向完全互通（导出补齐 `uid` 避免多号碰撞，`expires_at` 保持毫秒）；
- **Qoder CN**（`qoder_cn`）：✅ 双向完全互通（对齐 `auth_user_info_raw` + `login_source: "qoder_cn"`）；
- **ZCode**（`zcode`）：✅ 双向互通（本机导入时同步采集 `oauth:active_provider` 与 `oauth:<provider>:access_token`，导出时输出完整 `ZcodeAccount`；若旧账号缺少 OAuth 令牌则提示重新导入本机登录态，不写入坏条目）；
- **Trae CN**（`trae_cn`）：❌ 不导出给 Cockpit（令牌按设备绑定），反向导入仅保留身份并标记需重新授权；
- **CodeArts（码道） / 豆包 / 妙手**：❌ Cockpit Tools 无对应平台，导出 Cockpit 包时跳过并明确提示，仅 CheckinBox 原生格式支持完整迁移。

### 3.3 导入端的识别顺序

1. `schema == "checkinbox.account-transfer"` → 原生；
2. `schema == "cockpit-tools.data-transfer"` → Cockpit 新版数据迁移包（解包内层 `accounts`）；
3. `schema == "cockpit-tools.account-transfer"` → Cockpit 账号迁移包，按 `platforms` 逐平台映射；
4. 顶层是数组（或显式指定了平台的单平台 JSON 对象）→ 视为**单平台导出**，按「选择平台」下拉映射；
5. 其它 → 报错，不猜。

## 4. 安全设计

| 项 | 取值 |
|---|---|
| 默认 | **必须设置口令**，PBKDF2-HMAC-SHA256 210k 轮 + AES-256-GCM（依赖已在 `Cargo.toml`：`pbkdf2` / `aes-gcm` / `sha2`）。**只对 CheckinBox 原生格式生效** |
| 与 cockpit 兼容格式的关系 | cockpit 的迁移包就是明文 JSON（`serde_json::to_string_pretty`，无加密、无口令），所以导出兼容包时**不出现密码**：UI 隐藏密码输入，换成「我知道这是明文」确认 + 红字警告；后端只返回「本格式不支持加密」的 warning。这是对方的格式能力，不是我们少做了一步 |
| AAD | 绑定 `schema|version|exported_at`，防止改包 |
| 明文导出 | 需要输入 `PLAINTEXT` 二次确认，文件头写 `"encrypted": false` 并在 UI 红字警告 |
| 保存位置 | 导出前弹「另存为」，**默认目录为「下载」**（找不到就退到「文档」→ 用户主目录），默认文件名 `checkinbox-accounts-YYYYMMDD-HHmm.cbtx.json`；取消则什么都不写 |
| 导入前 | 自动 `accounts.json.pre-import-<时间戳>` 快照（复用 `.bak` / `pre-migrate` 那套机制） |
| 不落日志 | 任何路径都不打印 token / refresh_token（沿用现有日志规范） |

## 5. 冲突与失败处理

- 账号身份用**既有规则**（`provider + 身份 id`）：WorkBuddy 用 uid、Trae 用 IDE uid、MiniMax/Qoder 用 uid、
  CodeArts 用 user_id —— 与 `account_from_cred` 一致，避免重复条目。
- 默认策略 **跳过已存在**（保留本机更新的 token），可勾选「用文件中的凭据覆盖」。
- 每条结果都记：`imported / skipped(existing) / skipped(requires_reauth) / failed(原因)`，UI 汇总一行 + 可展开明细。
- 单条失败**不中断**整体导入；全部失败才报错。

## 6. API / UI

后端（`src-tauri/src/core/transfer.rs` + `commands.rs`）：

```rust
pick_transfer_save_path(plaintext: bool, cockpit: bool) -> Option<String>          // 另存为对话框（建议文件名按格式区分）
export_accounts(path: String, passphrase: Option<String>, plaintext: bool, cockpit: bool) -> ExportOutcome
preview_import(path: String, passphrase: Option<String>) -> Result<ImportPreview>   // 只解析，展示将导入什么
import_accounts(path: String, passphrase: Option<String>, overwrite: bool) -> Result<ImportOutcome>
```

前端：设置 → 数据 → 「账号迁移」区：
- 「导出账号…」→ 口令输入（可选「兼容 cockpit 格式」勾选）
- 「导入账号…」→ 选文件 → 预览表格（平台/账号/是否可用/是否需重新授权）→ 确认导入
- 复用已引入的 `tauri-plugin-dialog`（`pick_file` / `save_file`），无需新依赖

## 7. 实施顺序（建议）

| 阶段 | 内容 | 价值 |
|---|---|---|
| **P0** | 原生格式导出 + 预览导入 + 冲突策略 + 单测（往返、篡改包、旧版本包、Trae 只导身份） | 换机可用（明文模式下） |
| **P1** | 口令加密（默认）+ 明文二次确认 | 可用且安全 |
| **P2** | cockpit 兼容导出/导入（5 平台映射 + 单平台裸数组） | 与其他工具互通 |
| P3 | UI 打磨（预览表、进度、错误明细导出） | 体验 |

不做的：`accounts.json` 直传、跨平台（macOS）导出、无口令的「一键导出」。

## 8. 待确认

1. **默认强制口令**（我的建议）还是默认明文、口令可选？
2. 兼容格式值是「P2 再做」还是「P0 就一起把 cockpit 导出做了」（多约 1~1.5 小时）？
3. Trae 这类设备绑定账号，导入时是**只导身份 + 标记需重新授权**（我的建议），还是把 token 也塞进去（能在旧机器上继续用，但新机器会登录失败）？

## 9. 怎么验证导出的文件真的能用

按「从便宜到真实」四层，前两层随时可做，第三层要动账号池但有快照兜底。

### L0 · 文件结构（不用密码）

```bash
# 加密包：能看到 schema / version / encrypted / kdf 参数，看不到任何令牌
head -c 400 checkinbox-accounts-*.cbtx.json
```

期望：`"schema": "checkinbox.account-transfer"`、`"version": 1`、`"encrypted": true`，
且**全文搜不到** `access_token` / `refresh_token` 字样（密文里不会有）。

### L1 · 解密 + 预览（在工具里）

设置 → 账号迁移 → 导入账号… → 选文件 → 输密码 → 自动解析。逐行看状态：

| 预览里的状态 | 含义 | 处理 |
|---|---|---|
| 可导入 | 令牌齐全、账号池里没有 | 正常 |
| 已存在（跳过） | 池里已有同 id 账号 | 想用文件里的凭据就勾「覆盖」 |
| 已过期 | 令牌到期时间已过 | 导入后第一次调用会自动刷新 |
| 无令牌 | 文件里没有可用凭据 | 不该出现；出现说明导出的是薄凭据 |
| 需重新授权 | Trae（设备绑定）或薄凭据 | 到新机器走一次「添加账号」 |

**条数对不上就是问题**：导出时报告了几个可迁移账号，这里「可导入 + 已存在」应该等于那个数。

### L2 · 凭据还原一致性（自动化）

```bash
cd src-tauri
cargo test --lib -- --ignored 本机导出后能还原到空账号池 --nocapture
```

它把真实账号池导出→加密→解密→灌进一个**空的内存账号池**，然后逐条断言：

- `access_token` / `refresh_token` / `jwt` / `sessionid` / `uid` 与原凭据逐字段相等；
- `auth_file`、`login_device_id` 等机器相关字段已被剥离；
- 导入后的账号 id 与原 id 一致（不会变成重复账号）。

> 这条测试在 2026-12-02 抓到过一个真 bug：豆包/妙手等平台的 `uid` 不在导出白名单里，
> 还原后 uid 丢失 → 导入端会当成另一个账号。已修（所有平台白名单统一保留 `uid`）。

### L3 · 端到端演练（可回滚，真验证"能用"）

> **2026-12-02 已在真机跑过（自动化版）**：
> ```bash
> cd src-tauri && cargo test --lib -- --ignored 演练_删掉账号后能从导出文件还原 --nocapture
> ```
> 它做的事：备份 `accounts.json` → 选一个非 Trae 账号 → 导出加密包 → **从池里删掉** → 用生产实现
> `transfer::import_into` 还原 → 逐字段比对令牌 → 整池从备份还原。本次结果：
> 样本 `doubao / Skyblueee`，删除后 8 条 → 导入「新增 1 / 跳过 0 / 需授权 0 / 失败 []」→
> 校验 9 条且 `sessionid`+`cookie` 一致 → 已还原。全程留下的文件：`accounts.json.pre-import-<时间戳>`、
> `accounts.json.bak`、`accounts.json.drill-backup-<时间戳>`。

下面是不依赖测试代码的手工版：

1. 关闭工具的调度（设置 → 自动签到关掉），避免演练期间自动签到干扰；
2. 备份：把 `%APPDATA%\CheckinBox\accounts.json` 复制一份手工备份；
3. 在工具里**删掉一个测试账号**（选一个不重要的，例如某平台的第二个号）；
4. 导入刚导出的文件 → 该账号应重新出现（状态「可导入」）；
5. 对它点「签到」/ 打开额度详情 → **能正常返回数据就说明凭据是活的**；
6. 还原：把第 2 步的备份覆盖回去（或直接用导入时自动生成的 `accounts.json.pre-import-<时间戳>`），重启工具。

### L4 · 换机真测（最终标准）

另一台电脑装好 CheckinBox → 导入同一文件 →

- WorkBuddy / MiniMax / Qoder / CodeArts（浏览器授权）/ ZCode / 豆包 / 妙手：应能直接签到或查额度；
- Trae CN：会出现在「需重新授权」清单里 —— 这是预期的（令牌设备绑定），点「添加账号」走一次授权即可；
- 若某平台导入后立刻 401/403：说明该平台令牌其实也是设备/环境绑定，需要在该机器重新授权，
  请把平台名记到本文档「端口性矩阵」里，把 `portable` 改成 `false`。
