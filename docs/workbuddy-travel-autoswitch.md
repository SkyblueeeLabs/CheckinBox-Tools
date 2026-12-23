# WorkBuddy 自动派猫 & 余额不足自动切号 —— 调研与实施方案

> 状态：待实现（仅完成调研与方案设计，尚未写代码）
> 日期：2026-12-22
> 适用读者：接手本任务的开发助手

---

## 0. 范围与已确认决策

本次只做 **WorkBuddy** 平台的两个能力，均属于可选增强，不影响现有签到 / 续期 / 手动切号逻辑。

已确认的决策（来自用户）：

1. **切号以 WorkBuddy 桌面客户端为主**。
2. **复用现有切号 / 同步写入链路**（`switch_account`），不重写凭据写入逻辑，不绕过客户端直接覆盖登录文件。
3. **不做 CodeBuddy CLI 自动轮换**（之前评估中提过，用户已明确去掉；CLI 登录态仍由现有切号时的 `cli_sync_enabled` 顺带写入）。
4. 项目红线：**不做反代、不监听端口、不拦截请求**，只做本地凭据管理与官方接口调用。
5. 「任务余额不足自动切号」不承诺任务进行中的无缝热切；必须关闭客户端再写入，因此要限制触发时机，避免打断正在跑的任务。

两个功能相互独立，建议按顺序实现：

| 功能 | 可行性 | 建议 |
|---|---|---|
| A. WorkBuddy 自动派猫（Buddy 旅行派发/领奖） | 高 | 先做，协议成熟、侵入小 |
| B. WorkBuddy 余额不足自动切号 | 中 | 后做，默认关闭，复用现有切号链路 |

---

## 1. 现有代码锚点

动手前先读这些位置，实现时尽量复用，不要另起炉灶。

### 1.1 WorkBuddy Provider

文件：`src-tauri/src/providers/workbuddy.rs`

- `base_of(cred)`（约 L48）：按凭据域名返回 API 基址（国内版默认 `https://www.codebuddy.cn`）
- `RESOURCE_PATH = "/v2/billing/meter/get-user-resource"`、`SUMMARY_PATH = "/billing/meter/get-user-resource-summary"`（约 L57-L60）
- `auth_headers(cred)`（约 L186）：当前注入 `Authorization: Bearer ...`、`X-User-Id`、`X-Domain` 等
- `post_json_auth` / `post_json_auth_with_headers`（约 L240 / L251）：带 401 自动续期重试的 POST 封装
- `quota(...)`（约 L1244）：查询账号额度与资源包
- `refresh_with_provider(...)`（约 L946）与 `refresh_request(...)`（约 L664）：续期链路
- 注意：现有 `post_json_auth` 只发 POST，派猫需要 `status` 的 GET 请求，要补一个等价的带鉴权 GET 封装，并复用现有 401 刷新重试和续期锁 / 客户端运行期避让逻辑。

### 1.2 切号链路

文件：`src-tauri/src/commands.rs`、`src-tauri/src/core/client_switch.rs`

- `switch_account(state, provider_id, account_id, report)`（commands.rs 约 L3662）：完整手动切号入口，顺序为：
  1. 校验 provider 可切换
  2. `state.client_switch_running.try_lock()` 单飞锁
  3. `require_client_exe` 找客户端 exe
  4. `prepare_switch_cred` + WorkBuddy 的 `wb_session::prepare_switch_key(&exe)`（约 L3686-L3688）
  5. `begin_switch` 关闭客户端并备份登录态（`client_switch.rs` 约 L151）
  6. `capture_client_login` 关闭后捕获当前账号最后提交的凭据
  7. `switch_cred_guard` 目标账号保活校验
  8. `finish_switch`（`client_switch.rs` 约 L188）：写凭据、同步聊天记录 / CLI、重启客户端
  9. `state.update_config` 更新 `active_accounts`
- `finish_switch` 里的 `ensure_client_stopped` 会拒绝在客户端运行时写文件；这是必须保留的保护。
- 已有备份文件 `<file>.bak`、失败回滚、WorkBuddy 5.11+/5.13+ 的根级 token / `sessionState` / `observation.json` 旁车 / `~/.workbuddy/auth` 适配都在该链路里，**自动切号必须直接复用**。

### 1.3 调度与配置

- `scheduler_loop(app)`（commands.rs 约 L4636）：每 30 秒一轮，负责跨天重排、到点签到、各 agent 自动同步。自动派猫和额度巡检可以挂在这里，或单独起后台循环并共用单飞 / 冷却状态。
- `AppConfig`（`src-tauri/src/core/config.rs` 约 L318-L380）：现有 `alert_thresholds`、`alert_enabled`、`scheduler.agents`（含 `chat_sync_enabled`、`cli_sync_enabled`）等。
- `set_active(provider, account_id)`（config.rs 约 L481）：切号后更新当前账号。
- `core/paths.rs`：新增状态缓存文件的落盘路径（按现有命名习惯）。

### 1.4 CodeBuddy CLI（仅作了解，不新增功能）

- `src-tauri/src/core/platform/codebuddy_cli.rs`：`has_live_session`（约 L122）、`sync_account_token`（约 L215）已用于现有切号同步，不需要为本次需求改动。

---

## 2. 方案 A：WorkBuddy 自动派猫

### 2.1 结论

可行，且不需要依赖 WorkBuddy 客户端运行，也不需要 wbipc 本地桥。

成熟实现 `workbuddy-shift`（GitHub: `magicapple123/workbuddy-shift`）已经用「本地解密出的 Bearer token 直接请求成长中心接口」跑通并投入生产。其 Rust 源码位于仓库的：

- `crates/wb-shift-core/src/modules/travel/config.rs`（基址、请求头、接口列表、错误分类）
- `crates/wb-shift-core/src/modules/travel/cycle.rs`（状态机与派发/领奖循环）

实现前可直接阅读这两个文件对齐细节。

### 2.2 接口事实（来自 workbuddy-shift）

- 基址：`https://www.codebuddy.cn`（走 `base_of(cred)`；**仅国内版**）
- 路径前缀：`/activity/growth/buddy/travel`，**没有 `/v2` 前缀**
  - `GET  /config`：活动开关与可用地点列表
  - `GET  /status`：当前旅行状态
  - `POST /depart`：派出，body `{ "location_id": <地点ID> }`
  - `POST /claim`：到站领奖，body `{ "record_id": <记录ID> }`
- 请求头：在现有 `auth_headers` 基础上补：
  - `x-client-platform: web`
  - `Origin: https://www.codebuddy.cn`
  - `Referer: https://www.codebuddy.cn/profile/growth-center`
- 响应以服务端 `data.state` 为权威状态，本地不做乐观状态：
  - `arrived`：先 `claim`
  - `traveling`：等待，不做动作
  - `idle` 且 `daily_limit_reached == false`：`depart`
  - `idle` 且 `daily_limit_reached == true`：今日已完成，停止
  - 缺少 / 未知 state：当作错误处理，**不要**当成 idle
- 错误分类：
  - 已在旅行 / 今日已达上限 / 账号没有 Buddy / 地点不可用 要分别识别；地点不可用可换下一个地点重试
  - HTTP 429 是限流，不能误判为「今日已派」
  - 401 先走现有续期再重试一次，失败如实报错
- 玩法事实：派出后 1–4 小时到站，领取 5–10 积分，每天一趟闭环；`daily_limit_reached` 会阻止二次派出。

> 说明：部分早期文章写的是 `www.workbuddy.cn` + Cookie 鉴权（无 `/v2`），而 workbuddy-shift 当前生产实现是 `www.codebuddy.cn` + Bearer + `x-client-platform: web`。以 workbuddy-shift 实现为准，但**上线前必须真机实测一次** status 接口，确认当前有效路径与字段。

### 2.3 不推荐的路线：wbipc 本地桥

腾讯云文章里的 `workbuddy_ipc` 本地桥方案可以代发带鉴权请求，但需要：

- WorkBuddy 客户端保持运行
- 找到 `~/.workbuddy/wbipc/endpoint.json` 并完成双向 HMAC 握手
- Windows 命名管道 / macOS 跨端适配

复杂度和维护成本远高于直连 Bearer，不适合 CheckinBox。仅在「直连 Bearer 被上游彻底封死」时作为后备方案。

### 2.4 实现设计

1. **Provider 方法**（`providers/workbuddy.rs`）
   - `travel_config(account, cred)`、`travel_status(account, cred)`、`travel_claim(account, cred, record_id)`、`travel_depart(account, cred, location_id)`
   - 新增带鉴权的 GET 方法（复用现有 401 刷新重试与续期锁 / 避让逻辑）
   - 请求中附加 `x-client-platform: web`、`Origin`、`Referer`
   - 国际版判断：基址不是国内版或账号域名非 CN 时直接跳过，不报错误

2. **自动派猫流程（按账号）**
   - 建议节奏参考 workbuddy-shift：启动时巡检一次；之后领奖巡检约每 15 分钟、派出巡检约每 30 分钟；多账号串行 + 随机抖动，避免同时打上游
   - 每次只做一个动作：先读 `status`，按 2.2 状态机决定 claim / depart / 等待 / 结束
   - 每个账号在本地缓存上次状态与预计到站时间（用于 UI 展示），但动作前必须以服务端 status 为准
   - 当天 `daily_limit_reached` 后记录当日完成，不再请求 depart

3. **配置**
   - 在 `AppConfig` 中新增 WorkBuddy 专属自动化配置（结构可参考第 3.8 节的统一结构）
   - `travelEnabled` 建议**首版默认关闭**，由用户手动开启；真机稳定 1–2 个版本后再评估默认开启
   - 国际版账号不参与，UI 不显示成失败

4. **UI 与日志**
   - WorkBuddy 账户卡片 / 面板显示：`派猫猫旅行中（预计 xx:xx 到达）`、`今日已派`、`今日已领 +N`、`活动未开放 / 无 Buddy` 等
   - 动作结果写入现有 `core/logging` 活动日志
   - 同步更新 `src/lib/welfare.ts` 中 WorkBuddy 每日福利说明、`README.md` 与 `CHANGELOG.md`（按 AGENTS.md 约定：平台能力变更要同步更新说明）

### 2.5 风险与边界

- 仅国内版；国际版账号跳过。
- 部分账号可能没有 Buddy 或活动被灰度下线，需如实展示，不要反复重试。
- 收益仅 5–10 积分/天，属于顺手薅，不应做成重型功能。
- 非公开接口，字段 / 路径可能随版本变化；接口失败不得伪造成成功。
- 当前客户端登录账号可能同时在用客户端刷新 token；派猫请求必须复用现有 WorkBuddy 续期锁与客户端运行期避让，避免并发刷新导致 refresh token 互相作废。
- 活动下线后功能应自动降级为「活动未开放」，不要影响签到主流程。

### 2.6 测试与验收

单元测试（mock 响应）：

- `arrived → claim`、`idle → depart`、`traveling → 等待`、`daily_limit_reached → 停止`、未知 state → 报错
- 401 时刷新一次并重试；刷新失败报错
- 429 不被当作 daily_limit
- 地点不可用时切换到下一个地点
- 国际版账号直接跳过

真机验收：

- 用现有解密出的 WorkBuddy token 实测 `GET https://www.codebuddy.cn/activity/growth/buddy/travel/status` 返回 200 及字段结构
- 连续跑 2–3 天，确认「派出 → 到站 → 领奖 → 今日结束」闭环、幂等、重复执行不重复领
- 多账号并行时不互相阻塞，错误各自独立记录

---

## 3. 方案 B：余额不足自动切号

### 3.1 结论与边界

**可行范围**：当前 WorkBuddy 客户端登录账号余额低于阈值或耗尽时，在客户端空闲 / 未运行的条件下，自动切换到账号池里余额充足的另一个 WorkBuddy 账号。

**不可行 / 不建议**：任务执行中的无缝热切换、请求级失败切号。原因：

- CheckinBox 不做反代，看不到客户端发往模型的请求，无法在失败瞬间实时换号；
- 桌面客户端切号必须关闭客户端 → 写凭据 → 重启，会中断正在运行的任务。

### 3.2 实现原则（用户已确认）

- 直接复用 `switch_account`（commands.rs L3662）及 `client_switch.rs` 的完整链路。
- 自动切号只负责：**触发判断 → 选目标账号 → 安全门控 → 调用 `switch_account`**。
- 不新增第二套写凭据逻辑，不绕过 `begin_switch` / `ensure_client_stopped`。
- 不实现 CodeBuddy CLI 自动轮换。

建议将 `switch_account` 的核心逻辑抽成可从后台任务调用的内部函数（例如 `switch_account_inner(state, provider_id, account_id, report)`），Tauri 命令只做参数解析 / 进度事件包装；自动切号直接调用内部函数。

### 3.3 GitHub 成熟方案参考

| 项目 | 做了什么 | 可借鉴 | 注意 |
|---|---|---|---|
| [cockpit-tools](https://github.com/jlcodes99/cockpit-tools) | Codex「运行中自动切号」：默认关闭；阈值触发；倒计时可取消或等任务结束；中断会话用续跑提示恢复；只管理自己启动的实例，识别不了状态就不强切 | 自动切号的安全交互与默认关闭策略 | 它管理自己启动的实例；WorkBuddy 不是它启动的，不能照搬「运行中切号」 |
| [workbuddy-shift](https://github.com/magicapple123/workbuddy-shift) | 积分到期监控、CodeBuddy CLI 自动轮换（按紧迫度选号、冷却、最小剩余、防抖动、CLI 运行中跳过并通知）、派猫猫旅行、限额监听（hook + 日志）、会话悬浮窗任务状态、切号时搬运定时任务 | **选号与冷却决策**、防抖、运行中门控、定时任务归属处理、派猫实现 | 只借鉴策略，不引入它的代理模式 |
| [workbuddy-switch (npm)](https://www.npmjs.com/package/workbuddy-switch) | 自动轮换：按积分紧迫度设置 CodeBuddy CLI 默认账号；检测到 CLI 会话运行中跳过 | 积分到期排序思路 | 本次不做 CLI 轮换 |
| [workbuddy2opencode](https://www.npmjs.com/package/workbuddy2opencode) | 账号池排序：可用优先 → 72 小时内到期优先 → 余额更大 → token 更新；错误分类：`14018`/402 余额耗尽、429 限流、11102 模型不可用；额度缓存 5 分钟；普通 5xx/鉴权错误不切 | 选号排序、失败分类口径、额度缓存 | 它是请求级代理池，只借鉴策略 |
| `dsh-workbuddy-xdpool` / `workbuddy2api` | 代理式账号池：429 冷却、403/11140 熔断、会话粘滞、猫猫旅行定时两趟 | 冷却 / 熔断 / 会话粘性概念 | 与 CheckinBox 不做反代的红线冲突，不采用代理架构 |

### 3.4 触发条件

- 复用后台巡检：在 `scheduler_loop` 或独立循环中定期刷新 WorkBuddy 额度（建议 1–5 分钟粒度，避免过频请求；也可直接复用现有自动同步后事件触发）。
- 只使用**新鲜且成功**的额度结果；查询失败、数据过期时一律不动作。
- 判定：当前客户端账号的剩余积分 ≤ `triggerThreshold`（默认 0，即彻底耗尽才切；可配置为如 50 预警）。
  - 当前账号识别优先用 `client_switch::detect("workbuddy")` 读客户端真实登录态，其次退回 `config.active_accounts["workbuddy"]`。
- 可附加「立即检查并切号」手动入口，便于用户主动触发。

### 3.5 选号策略

1. 候选账号：`workbuddy` 池内、凭据有效、额度查询成功、剩余积分 ≥ `minTargetBalance`、不是当前账号。
2. 排序（参考 workbuddy-shift + workbuddy2opencode）：
   - 余额够用的前提下，**优先最快到期**的账号（避免积分过期浪费）；
   - 再按余额从大到小；
   - 稳定 tie-break（账号 id / 添加顺序）。
3. 不要选刚刚耗尽、低于目标余额、正在冷却期内的账号。
4. 目标相对当前必须有足够提升（`minGain`，防止来回抖动）。
5. 没有候选：发通知提示「所有账号余额不足」，进入冷却，不反复重试。

### 3.6 安全门控（必须全部满足）

1. **单飞锁**：复用 `state.client_switch_running.try_lock()`；拿不到锁（用户在手动切号 / 其他客户端操作）直接跳过本轮。
2. **客户端状态**：
   - 推荐默认：`launcher::is_running("workbuddy")` 为 true 时**不自动切**，避免关客户端打断任务。
   - 可配置策略 `taskPolicy`：
     - `skip`（默认）：客户端在运行时跳过并通知；
     - `afterExit`（可选）：记录待切目标，等客户端退出后再执行；
     - `ask`（可选）：弹窗倒计时确认，用户同意后由现有 `switch_account` 关闭客户端并切号；
     - 不建议默认 `force`。
   - 诚实说明：没有 hook / 日志监控时，无法可靠判断「客户端在运行但任务空闲」；首版不要假装能做到。
3. **目标校验**：走 `switch_account` 现有 `prepare_switch_cred`、WorkBuddy `wb_session::prepare_switch_key`、`switch_cred_guard`；任一失败不写盘并记录原因。
4. **冷却与防抖**：全局自动切号冷却 `cooldownMinutes`（默认 60）；同一对账号不要反复互切；目标提升不足跳过。
5. **客户端 exe 缺失 / 平台不支持**：明确跳过并提示，不重试风暴。

### 3.7 执行与后处理

- 调用抽取出的切号内部函数，复用以下现有能力：
  - 关客户端后捕获当前凭据（`capture_client_login`）
  - 备份 `.bak` 与回滚
  - 刷新 token 轮换保护
  - WorkBuddy 5.11+/5.13+ 登录态适配
  - 聊天记录同步（受 `chat_sync_enabled` 控制）
  - CLI 同步（受 `cli_sync_enabled` 控制）
  - 更新 `active_accounts`
- 切号成功后：
  - 写一条活动日志（provider=`workbuddy`、账号、事件类型建议新增 `autoSwitch` 或复用现有记录字段，文案如「余额不足，已自动切换到 xxx」）
  - 发应用内 / 系统通知（受 `notifications_enabled` 控制）
  - 记录本次自动切号时间、来源账号、目标账号，用于冷却判断
- 切号失败：
  - 如实记录失败原因，进入冷却，不自动循环重试
  - 沿用现有错误恢复（`switch_cred_guard` 失败会重新打开原客户端）

### 3.8 配置建议

在 `AppConfig` 中增加 WorkBuddy 专属配置，避免污染通用字段（serde camelCase，保持老配置兼容）：

```json
{
  "workbuddyAutomation": {
    "travelEnabled": false,
    "autoSwitch": {
      "enabled": false,
      "triggerThreshold": 0,
      "minTargetBalance": 50,
      "cooldownMinutes": 60,
      "taskPolicy": "skip"
    }
  }
}
```

- 两个功能默认都关闭，用户在设置页 / WorkBuddy 面板中显式开启。
- 设置页布局遵循 AGENTS.md：新增设置块放在「说明」块之前，「说明」块始终最后。
- 额度阈值可复用或区分现有 `alert_thresholds["workbuddy"]`，但自动切号阈值独立配置更清晰。
- `taskPolicy`、目标余额和冷却默认值需与用户最终确认（见第 5 节）。

### 3.9 风险清单

| 风险 | 等级 | 应对 |
|---|---|---|
| 自动切号打断正在跑的任务 | 高 | 默认关闭；客户端运行时默认跳过；仅空闲 / 未运行或用户确认后切 |
| 额度接口失败 / 数据过期导致误切 | 中 | 只用新鲜成功数据；切前复核；失败不动作 |
| refresh token 刷新竞争 | 高 | 复用 `switch_account` 的关闭后捕获 + 续期锁，不另写写入逻辑 |
| 频繁互切、风控 | 中 | 冷却、最小提升阈值、优先快到期账号、单账号每日次数上限 |
| WorkBuddy 定时任务 / 会话归属变化 | 中 | 尊重 `chat_sync_enabled`；切号后提示原账号定时任务不会跟着走，首版不自动搬运 |
| 与手动切号 / 续期并发 | 中 | 复用 `client_switch_running` 单飞锁，冲突跳过 |
| 客户端 exe 找不到 / 无权限 | 低 | 跳过并提示，记录日志 |
| 国际版账号 | 低 | 自动切号只针对有额度的 CN 账号，国际版不参与或明确跳过 |

### 3.10 测试与验收

单元测试（mock / 纯逻辑函数）：

- 选号排序：余额足够、快到期优先、余额大优先、排除当前 / 冷却 / 低余额账号
- 防抖：冷却期内不切；提升不足不切；无候选通知
- 任务门控：`taskPolicy=skip` 且客户端运行中时跳过；`afterExit` 记录待切
- 陈旧 / 失败额度不触发
- 自动切号锁被占用时跳过

真机验收：

- 构造低余额账号（或测试阈值调高）→ 未运行客户端 → 确认自动切到目标账号、客户端重启后身份正确、`active_accounts` 更新、日志和通知生成
- 客户端运行中默认不切，不关闭用户任务
- 目标账号凭据失效时不会写入，原客户端状态不受影响
- 开启 `chat_sync_enabled` / `cli_sync_enabled` 时与手动切号行为一致

---

## 4. 推荐实施顺序

1. **方案 A：自动派猫**
   - 先真机验证 status 接口与请求头
   - Provider 方法 + 状态机 + 后台巡检 + 配置开关 + 卡片状态 + 单测
   - 更新 welfare / README / CHANGELOG / PLATFORM-MATRIX（如涉及平台能力说明）
2. **方案 B：余额不足自动切号**
   - 抽取 `switch_account` 内部可调用函数
   - 实现额度触发、选号、门控、冷却、日志通知
   - 配置与设置页 UI（默认关闭）
   - 单测 + 真机验证（未运行客户端场景优先）
3. 暂不做：hook / 日志级实时余额失败监听（后续如需要再作为实验功能单独立项）。

---

## 5. 待确认问题（接手前 / 实现前与用户对齐）

1. 自动派猫首版默认**开启还是关闭**？（建议先默认关闭）
2. 自动切号默认阈值：`triggerThreshold` 用 0（耗尽才切）还是 50 左右（低余额预警）？
3. `minTargetBalance`、`cooldownMinutes` 默认值是否用 50 / 60 分钟？
4. 客户端运行时的 `taskPolicy` 默认用 `skip`，是否还需要 `afterExit` 或倒计时确认 `ask`？
5. WorkBuddy 定时任务在切号时的处理：首版只提示不搬运是否可以？
6. 目标账号排序：足够余额前提下优先快到期（建议默认），还是优先余额最大？

---

## 6. 参考资料

- [workbuddy-shift（GitHub）](https://github.com/magicapple123/workbuddy-shift)
  - 派猫实现：`crates/wb-shift-core/src/modules/travel/config.rs`、`cycle.rs`
  - 自动轮换决策参考：`crates/wb-shift-core/src/modules/rotate/decision.rs`
- [cockpit-tools（GitHub）](https://github.com/jlcodes99/cockpit-tools)
- [workbuddy-switch（npm）](https://www.npmjs.com/package/workbuddy-switch)
- [workbuddy2opencode（npm）](https://www.npmjs.com/package/workbuddy2opencode)
- [dsh-workbuddy-xdpool](https://awesome-dsh-plugin.com/p/XDTrees/dsh-workbuddy-xdpool/)
- [我给 WorkBuddy 自动签到换了条路：不碰凭据，让客户端自己发请求（wbipc 参考）](https://cloud.tencent.com/developer/article/2794006)
- [自动化派猫猫旅行：绕过 JWT 误区、Cookie 鉴权与幂等状态机实战](https://cloud.tencent.cn/developer/article/2735446)
- [workbuddy2api 网关说明](https://sevens7n.com/archives/workbuddy2api-openai-gateway)

---

## 附录：百度搭子 DuMate 接入评估（2026-12-22）

> 独立平台评估，与上文 WorkBuddy 两个方案无依赖关系。
> **结论：接入 `auto`（自动签到）档位**，平台名「百度搭子 DuMate」；最低保底能力是仅查额度。

### A.1 社区调研结果

| 项目 | 最近更新 | 关键内容 |
|---|---|---|
| [JieZhiF/dsh-dumate-provider](https://github.com/JieZhiF/dsh-dumate-provider) | 2026-11-21 | 网页 Cookie 接入；查余额、每天 09:17 自动签到、余额阈值提醒；记录到「网页签到 +200，PC 客户端另有 +300」的差异 |
| [R227BOUT/magpie-dumate](https://github.com/R227BOUT/magpie-dumate) | 2026-11-13 | 只读读取桌面端 `auth.json` + `.cookie-key` 解密；三平台路径；签到按前后差值记账，不写死数额 |
| [RanceLee233/dumate-rance](https://github.com/RanceLee233/dumate-rance) | 2026-12-21 | 桌面登录态优先、跨平台路径测试、网关 token、签到（最新代码注释已写 +500） |
| [wearetheone777/dumate2api](https://github.com/wearetheone777/dumate2api) | 2026-12-22（v2.4.0） | 信息最全：桌面端登录态多账号解密、签到版本闸门修复、双域回退、积分包口径、任务与抽奖边界 |

#### 最新关键发现（dumate2api issue #30 实测）

1. **只读接口**（`loginBonusInfo`、`quota_overview`、`user/info`、积分明细）用网页 / 桌面 Cookie 都能查。
2. **签到写接口** `POST /api/dumate/points/loginBonus` 用普通 web 头会返回 `410105「您当前版本无法参加此活动」`；必须带**整套 6 个桌面形状头**才成功：
   - `X-Dumate-Client-Type: desktop`
   - `dumate-version`（社区实测 `1.0.100` / `1.0.102` 可用）
   - 桌面 UA（`qianfan-desktop-app/... Electron/...`）
   - `X-Requested-With: XMLHttpRequest`
   - `csrftoken`（取 Cookie 里的 `bce-user-info` 值）
   - `X-Dumate-Device-Id`（每账号一个虚拟设备 ID：`1|windows.<64hex>`，由随机 GUID 做 HMAC-SHA256 派生并落盘）
   - 少一个头都会被拦，必须成套。
3. 签到成功后当前实测是 **+500 积分**（此前口径为网页 +200 + PC +300），数额变过，**必须用签到前后 `totalPoints` 差值记账，不能写死 500**。
4. **域名容灾**：`www.dumate.cn` 近期出现两类问题——活动写接口裸 403、`quota_overview` 返回 HTTP 200 但空 body；同一 Cookie 切到 `dumate.baidu.com` 正常。只读接口应加 `dumate.baidu.com` 回退，且严禁把空 200 当成「余额 0」。
5. **积分口径**：接口原始 `totalPoints` 会混入百度其他产品，只应统计 `product === "dumate"` 且未过期的积分包；字段缺失按 `null` 处理，不要填 0。
6. 活动区还有任务和抽奖：`QUERY_INPUT` / `USE_SKILL` 类任务可自动完成，但不是每日重置；抽奖消耗次数且不可逆，社区也只做手动，首版不建议自动碰。
7. 社区明确提示：非官方接入，Cookie 等同登录态，可能与用户协议冲突或触发风控。

### A.2 接入可行性

#### 登录态（只读导入，可行）

桌面端是 Electron 应用，登录态目录：

| 平台 | 路径 |
|---|---|
| Windows | `%APPDATA%\qianfan-desktop-app` |
| macOS | `~/Library/Application Support/qianfan-desktop-app` |

- `auth.json`：`accountProfiles[]` 每个账号有 `profileId / loginType / bceAccountId / bceUserId / displayName / encryptedCookies`，顶层 `cookies` 是当前活跃账号（旧版兼容）。只取 `loginType === bce`（个人版）。
- `.cookie-key`：32 字节密钥。
- 解密：`auth.json.cookies` 或 `encryptedCookies` 是 base64，排布为 `[12B iv][16B tag][ciphertext]`，AES-256-GCM 解密后得到 Electron cookies 数组。
- 本仓库 `src-tauri/Cargo.toml` 已有 `aes-gcm = "0.10"`，可直接复用。
- 过滤统计域名（`.hm.baidu.com`、`hao123.com`、`yoojia.com`、`xlab.baidu.com` 等）与过期 Cookie，拼成 Cookie 头；账号身份取 `bceAccountId`（与 `user/info` 一致），昵称取 `displayName`。
- **只读导入，不切号、不改客户端登录态**（`is_switchable("dumate")` 保持 false）。可一次导入 `auth.json` 里的多个 profile；额外账号可考虑支持手动粘贴 Cookie（可选补充入口）。

#### 数据与签到接口

- 余额：`GET /api/dumate/points/quota_overview?clientType=desktop&timezone=Asia%2FShanghai&ignoreLoginBonus=true`。返回 `subscription` + `incremental` 积分包，展示剩余 / 总量 / 到期时间（可参考现有资源包展示方式）。
- 签到状态：`GET /api/dumate/points/loginBonusInfo`（`hasIssued`、`signInDays`、`totalPoints`、`issuedToast`）。
- 签到：`POST /api/dumate/points/loginBonus`，带整套 6 个桌面头；签到后回读 `loginBonusInfo` 确认 `hasIssued = true`，并用前后 `totalPoints` 差值计算本次获得积分。
- 账号信息：`GET /api/dumate/user/info`。
- 积分明细（可选）：`GET /api/dumate/points/records/charge`、`/records/usage`。
- Cookie 无 refresh 机制：失效判定为 401、302 重定向登录页、返回 HTML 登录页、业务码 `10001 / 10006`；失效后提示用户重新在桌面端登录再导入。
- 上游可能通过 302 + `Set-Cookie` 轮换 Cookie，需要把新 Cookie 写回凭据。
- 调度：复用现有调度器，按时间窗随机分钟执行，幂等；多账号串行并加抖动，避免高频请求。
- 双端：Windows / macOS 路径结构一致，只读文件、不依赖客户端 exe / 进程。

### A.3 档位判断

| 候选档位 | 是否合适 | 理由 |
|---|---|---|
| `auto` 自动签到 | ✅ **推荐** | 每日登录积分可全自动领取（社区已实测）；同时支持余额、签到状态查询 |
| `manual` 手动领取 | 不需要 | 没有人工步骤，可直接调接口领取 |
| `none` 仅查额度 | 保底 | 签到接口失效时作为降级形态保留 |

- **最终建议：`auto` 档**。展示：每日签到（按实际差额显示 +N）、连续签到天数、积分包余额（剩余 / 总量 / 到期时间）、低额度提醒（复用现有阈值机制）。
- 免费版每日签到积分不多（第三方口径约 500/天，且积分按轮扣减消耗较快），但自动领仍有意义；Pro / Max 的月度积分包按同一余额展示即可。
- **首版不做**：抽奖（消耗次数不可逆）、任务自动完成（非每日、部分要发消息消耗积分、类型受限）、客户端切号（无需，多账号直接读 `auth.json` profile 或 Cookie 导入）。

### A.4 风险与注意

1. **非官方接口**：Cookie 等同百度账号登录态（含 `BDUSS`），必须用 `platform::crypto` 加密存储，日志与界面不回显。
2. **协议 / 活动变化**：签到已有版本闸门，未来可能再变；接口拒签时按「签到暂不可用」降级到仅查额度，不误报成功。
3. **风控**：按正常用户节奏低频请求，带抖动、多账号串行；Cookie 失效能识别。
4. **余额口径**：只统计 `product === "dumate"` 的活跃包，不拿官网 `totalPoints` 直接展示。
5. **账号限制风险**：社区明确提示非官方接入可能触发风控，需在 README / 文档中如实说明。
6. **签到积分有效期**：有第三方页面称当日签到积分当日清零，也有社区实现按积分包 `expireDate` 展示，需真机确认实际到期规则后再在 UI 里准确写明。

### A.5 实现落点建议（给接手助手）

- Provider：`src-tauri/src/providers/dumate.rs`，id `dumate`，显示名「百度搭子 DuMate」，默认顺序追加在自动签到区末尾（符合现有「新平台三处全显示、默认配置不改」约定）。
- 凭据存储：至少 `bceAccountId`、昵称、Cookie（加密）、设备 ID（`1|windows.<hex>`，每账号稳定持久化）、`dumate-version` 可选配置默认值。
- 同步写入 / 切换：不支持客户端切号，不需要进度弹窗；本地只读导入即可。
- 更新 `welfare.ts` 福利说明、`README.md`、`CHANGELOG.md`、`docs/PLATFORM-MATRIX.md`（如涉及能力矩阵）。

### A.6 真机验证清单（实现前先做）

1. 本机登录 DuMate 桌面端，读取 `auth.json` + `.cookie-key` 解密，确认多 profile 的 `encryptedCookies` 情况与 Cookie 数量。
2. 用解密出的 Cookie 请求 `user/info`、`loginBonusInfo`、`quota_overview`，确认 `www.dumate.cn` 与 `dumate.baidu.com` 哪个返回正常。
3. 当日未签到时，带整套桌面头 POST `loginBonus`，确认成功并核对实际加分（看差值）。
4. 确认当前客户端对应的 `dumate-version` 值（可从安装目录 / 版本配置读取，或跟随社区默认并真机确认）。
5. 确认 Cookie 失效后的响应形态（401 / 302 / HTML）以及是否存在 Cookie 轮换。

### A.7 参考资料

- [JieZhiF/dsh-dumate-provider](https://github.com/JieZhiF/dsh-dumate-provider)
- [R227BOUT/magpie-dumate](https://github.com/R227BOUT/magpie-dumate)
- [RanceLee233/dumate-rance](https://github.com/RanceLee233/dumate-rance)
- [wearetheone777/dumate2api](https://github.com/wearetheone777/dumate2api)
- [dsh-dumate-provider (npm)](https://www.npmjs.com/package/dsh-dumate-provider)
- [dsh-connect-dumate-pro (npm，桌面端 auth.json 说明)](https://www.npmjs.com/package/dsh-connect-dumate-pro)
- [百度搭子 DuMate 官网](https://www.dumate.cn/)

---

> 本地项目约定见 `AGENTS.md`；发版与文档同步规则以仓库根目录约定为准。
