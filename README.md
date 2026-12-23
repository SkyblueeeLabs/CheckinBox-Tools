# CheckinBox

> 今日的赛博鸡蛋，领了嘛？

![release](https://img.shields.io/github/v/release/SkyblueeeLabs/CheckinBox-Tools) ![downloads](https://img.shields.io/github/downloads/SkyblueeeLabs/CheckinBox-Tools/total) ![website](https://img.shields.io/badge/website-online-14887c) ![stars](https://img.shields.io/github/stars/SkyblueeeLabs/CheckinBox-Tools) ![stack](https://img.shields.io/badge/Tauri_2-6366f1) ![rust](https://img.shields.io/badge/Rust-stable-orange) ![react](https://img.shields.io/badge/React-18-61dafb) ![platform](https://img.shields.io/badge/platform-Windows%20%7C%20macOS-0078d4)

**CheckinBox** 是一个 Windows / macOS 桌面工具。它把本机已登录的 AI 编程客户端接进来，每日积分收进一个窗口。
开电脑先看蛋：能领的点一下，领完进主界面；自动签到、账号续期、换号保留聊天记录，都在后台跑。

> **官网**：[skyblueeelabs.github.io/CheckinBox-Tools](https://skyblueeelabs.github.io/CheckinBox-Tools/)
>
> **国内镜像站**：[2i6tw9xlniltg.space.mcode.cn](https://2i6tw9xlniltg.space.mcode.cn/) ——
> 官网的静态镜像，GitHub Pages 打不开时用它看介绍和公告；安装包下载仍走下面的 Gitee / GitHub。
>
> **直接下载**：[GitHub Releases](https://github.com/SkyblueeeLabs/CheckinBox-Tools/releases/latest) ·
> [Gitee 国内下载](https://gitee.com/skyblueee_1024/CheckinBox-Tools/releases) ——
> Windows 安装包、MSI 和免安装便携版。想从源码构建或参与开发，见[从源码构建](#从源码构建开发者)。
>
> **主仓库在 GitHub**：开发、Issue、PR 都走 GitHub。Gitee 仓库只是**国内下载 / 自动更新镜像**
> （由 CI 单向强制同步，不接受 PR）；国内网络打不开 GitHub 时，用上面的 Gitee 下载或国内镜像站。

![启动页：赛博孵化舱](docs/images/launch.jpg)

## 这是什么 / 不是什么

用一句话说清边界，避免被误当成"账号池代理"或"官方客户端"。

**这是一个本地工具**

- 账号、凭据、聊天归档全部只存在**你自己的电脑**上（`%APPDATA%\CheckinBox\`，token 用 Windows DPAPI 加密）。
- 只操作**你自己已登录**的账号：把每日领取、额度查询、多账号切换收进一个窗口，相当于替你在官方客户端上点「领取」。
- 调用的是各客户端的内部接口（非公开 OpenAPI），所以接口一变、功能就可能失效——这是这类工具的共同宿命。

**这不是什么**

| 不是 | 说明 |
|---|---|
| 不是反向代理 | 不监听任何端口、不对外提供 API、不转发模型请求 |
| 不共享 / 不代领 / 不转售 | 账号和积分只属于你自己，工具不提供任何"帮别人领"或"卖额度"的能力 |
| 不改客户端本体 | 只写登录态、清理多余设备键，且写入前一律备份、失败回滚 |
| 不是官方产品 | 与各平台没有任何合作关系 |

**风险提示（请先读这段再用）**

- 使用非公开内部接口，**可能违反各平台的用户协议**；账号被限制或封禁的风险由使用者自行承担。
- 多账号签到（包括为每个 Trae 账号分配独立签到设备号以避免同设备冲突）本质上是**规避单设备限制**，这是本工具最敏感的一环。
- 导出的迁移文件里是**可直接登录的凭据**：加密包需要口令，cockpit 兼容格式是明文。不要发给他人，用完及时删除。
- 只添加你自己真实持有的账号。不要把这个工具用于代他人领取、批量注册或任何形式的额度转售。

## 赛博鸡蛋：每天第一眼就知道领没领

- **一个平台一枚蛋**：已领是裂壳金蛋，可领是青光脉动，需手动领取是青圈，空巢 / 今日无可领是暗蛋，读取失败可以当场重试。
- **点「领」就领**：单个平台会把该平台所有可签账号依次签完；「一键领蛋」扫描全部平台，只处理真正可领的账号。
- **数字一眼看清**：已领 / 总账号、今日积分、还剩几枚待领，和主界面数字对得上。
- **不挡路**：每次进程启动只展示一次，进入主界面后不再弹出；托盘唤醒直接进主界面。顶栏的蛋图标可以随时打开封面浮层再看一眼，Esc / 返回回到原页面，导航状态不丢。
- **隐藏不等于停用**：在侧栏 Agents 旁的眼睛按钮里可以关掉某平台的侧栏、首页卡片或封面蛋。隐藏只影响显示，自动签到与后台同步照常运行。

## 核心能力

### 按「能不能自动领」分三区

- 侧栏与首页同一口径：**自动签到 / 需手动领取 / 仅查看额度**。「今日已签」只统计真正需要签到的平台，妙手这类不签到的不会拉低分子。
- **换区**：把侧栏平台拖到别的区，或在平台「设置 → 自动化」里三选一；配置落盘（`config.claimModes`），切回「自动签到」会清掉当天已处理标记。
- **拖拽调序**：同区内按住上下拖，浮动卡 + 骨架槽 + 平滑让位，顺序持久化；隐藏平台不会打乱剩余平台的顺序。
- **默认全显示**：所有平台默认同时出现在首页卡片、侧栏和启动页封面蛋里；在侧栏 Agents 旁的眼睛按钮（「管理平台显示」）里可以分别关掉某平台的侧栏 / 首页卡片 / 封面蛋。隐藏只影响显示，自动签到与后台同步照常运行。
- 「自动签到」档位的平台默认就开着自动签到（WorkBuddy / MiniMax Code / Trae CN / CodeArts / 豆包 / 讯飞 Loomy / WPS 灵犀 / 百度搭子 DuMate / Qoder CN，Qoder 排在最后）；ZCode 与商汤小浣熊默认是「需手动领取」，妙手与千问办公是「仅查看额度」。

### 自动领取积分

- 每个平台独立的时间窗（Qoder 跟随每天 10:00 的活动刷新，其他平台默认 06:00–08:00），窗内给每个账号分配**确定性随机分钟**——同账号同一天重启也不变，避免同一秒打爆上游接口。
- 窗内补跑 + 错过时间窗补签（默认开）：窗内晚开不会漏；窗口结束后再打开也会补跑一次，窗口还没开始的平台不会被提前签。设置里可关闭补签；修改时间窗会自动重排。
- **总闸 + 每平台开关**：关掉总闸后所有 agent 都不跑；单个平台可以单独停。
- **自动同步**：按平台各自的间隔刷新积分、签到状态和账号资料；跨天强制同步一次，保证「今日已签 / 今日可签」不会停在昨天。
- **失败如实报错**：宁可显示「签到失败：xxx」，也不谎报「已签到」。失败流水有 10 分钟节流，不会刷屏。
- **前台刷新可调**：设置页提供界面自动刷新间隔（0 / 15 / 30 / 45 / 60 / 120 / 300 / 600 秒或自定义 10–3600 秒），与后台同步间隔相互独立；设为 0 后只在手动刷新或后台同步完成时更新界面。

### 账号管理

- **两个入口**：13 个平台全部支持点「从本机导入」读取本机客户端登录态；WorkBuddy / MiniMax / Trae CN / Qoder CN / CodeArts（华为码道）另支持「添加账号」走浏览器授权，豆包 / WPS 灵犀 / 商汤小浣熊支持内置登录窗添加多账号。
- **官网直达与福利折叠**：平台标题旁直接挂「官网 ↗」与「福利说明 ▾」胶囊，默认收起节省纵向空间，点开可查看每日/注册/每月福利与实时免费模型清单。
- **账号池里的每个号都是「活的」**：客户端同一时刻只能登一个账号，但 CheckinBox 会给不在客户端的账号自动续期（refresh token 轮换后回写），早上的自动签到照样能签。码道通过「添加账号」授权的账号自带独立凭据，客户端切到别的号也不影响它续期和签到。
- **一眼分清账号**：账号卡显示「客户端登录」徽标和平台色头像描边；支持设为当前账号、签到、打开/切换客户端、查看明细、刷新积分或额度、移除账号。
- **侧栏拖拽调序**，顺序持久化；隐藏平台不会打乱剩余平台的顺序。
- **积分与趋势**：每账号显示剩余 / 已用 / 发放、用量条、发放批次明细、最近 7 天趋势迷你图；低于预警阈值自动标红。
- **到期与福利**：首页列出 7 天内到期账号与积分；福利条统一展示积分/额度与免费模型。WorkBuddy 的免费模型清单从模型目录实时核对，Qoder CN / Trae CN 从官方活动文档核对进行中的限时免费活动（如 HungerG、Kuka-T），并标注核对月份。

### 切换账号，会话留存

客户端同一时刻只能登一个账号。切号不是简单改个 token：

- **一条龙切换**：自动关闭客户端 → 捕获当前登录态 → 多代备份 → 写入目标凭据 → 以目标账号重启，全程不用手动退出。
- **客户端运行中护栏**：身份探测分 `Same / Other / Unknown` 三态。客户端正在运行且状态未知时**不自动刷新**——宁可这次签到失败，也不把客户端手里的 refresh token 轮换掉导致掉登录。
- **会话留存（WorkBuddy / Trae CN / Qoder）**：
  - WorkBuddy 在面板里有 **「换号同步聊天记录」** 开关（**默认开**）：开启后切号会把本地会话带给目标账号，目标账号已有会话只增不删。用 NTFS 目录联接（`mklink /J`）把多个账号的会话目录指到同一物理目录也能正常工作（只拒绝真符号链接）。
  - Trae CN 同样有这个开关（**默认开**）：它的会话库是 SQLCipher 加密、按 `project.user_id` 隔离的（切号后旧会话不丢但看不到）。开启后切号会把当前账号名下的本地会话**挂到目标账号**（切回来再挂回去，不复制、不重复）。密钥只存在于运行中的客户端进程内存里，所以**切号时 Trae 要在运行**（工具会在关闭它之前自动扫描并存盘，之后复用）；扫不到密钥时本次只换号、不动会话。SOLO 远程会话的正文在服务端，本地只迁移缓存行。⚠️ Trae 的**本机导入账号不能切号**（导入的只是当前登录的一次性快照，切过去客户端会登录不完整：会话列表空、页面加载失败），请先点「添加账号」走一次浏览器授权。
  - Qoder 的本地会话索引没有账号归属字段，各账号共用；切号只保留、不搬库、不清空。
  - CodeArts（华为码道）的本地会话在 `~/.codearts/kernel/sessions`，按工作区分组、元数据里没有账号字段，各账号共用；切号同样只保留、不搬、不清空。
  - 码道切号写回的是 `secretStorage` 里的 `{session, loginContext}`（PKCE + DPoP），写前自动备份；只有通过「添加账号」授权过的账号可切，本机导入的薄凭据不具备续期材料。
  - MiniMax Code 的会话存在**本机**（`~/.minimax/v2/sqlite/runtime-state.sqlite` 的 `local_runtime_sessions`，另有 `~/.minimax/sessions/` 目录），但表结构**没有账号字段**，各账号共用同一份历史，切号不需要迁移。
  - 一张表看清各平台：**只有 WorkBuddy 与 Trae CN 的会话按账号隔离、需要迁移**；Qoder / CodeArts / MiniMax Code / ZCode 的会话都在本机且不记账号，换号直接可见。详见下表。
- **改之前先备份**：WorkBuddy 会话合并、Qoder 旧归档恢复前，都会把数据库与 WAL/SHM 完整备份到独立目录；Trae 会话迁移用「原子替换」保证旧库三件套整体移入备份目录、替换失败自动回滚；每次换号的客户端凭据也按「代」留存，可列出、回滚、裁剪。
- **同步失败不阻塞换号**：结果如实显示在切换提示里；客户端运行中拒绝执行会话修改。
- **WorkBuddy 5.13 起的登录态位置**：新版把登录态迁到 `~/.workbuddy/auth/workbuddy-desktop.info`
  （首次启动 copy 一份并留下 `.migrated` 标记），之后只认新位置。本工具按客户端同一规则读写，不用手动处理；
  若你在 5.13 之后用旧版切过号、出现「账号没变 / 会话变空」，升级到 v0.3.2 后**任意切换一次账号**即可恢复，历史不会丢。

### 余额低自动切号与 WorkBuddy 自动派猫

- **余额低自动切号**：纯积分阈值驱动（不做网络代理、不注入客户端进程），默认关闭，首次开启前先弹风险确认。支持 WorkBuddy / MiniMax Code / Qoder CN / CodeArts / Trae CN（Windows；macOS Trae 因 SIP 无法同步会话、妙手不做会话同步均不开放）。
  - 每个平台独立开关、阈值（默认 100 积分）与选项：客户端运行中可选「倒计时确认（可点立即切 / 取消，默认 20s；轻量模式后台唤起时自动补足至 ≥30s 并弹系统通知且自动切到目标平台界面）」或「直接切号」；客户端未运行时可选「静默写入凭据 / 跳过 / 写入并启动」；目标账号支持按「剩余积分最多」或「临近到期优先」排序，且可限定参与自动切号的账号范围。
  - 触发前强制回刷实时额度与客户端实际账号（防陈旧快照误判），切完后带 5 分钟冷却与连续 3 次失败熔断保护。
- **WorkBuddy 自动派猫（Buddy 旅行）**：支持 WorkBuddy 成长中心「Buddy 旅行」（每日 5–10 积分，仅国内站账号生效、国际站自动跳过）。外放在 WorkBuddy 面板顶部控制栏，提供「自动派猫」开关与「立即派猫」按钮，后台按预计到站时间动态退避，到站自动领奖并可继续派出。
- **CLI 登录态同步**：WorkBuddy 切号/续期可同步写入 `~/.codebuddy/settings.json`（CodeBuddy CLI）；Trae CN 可同步写入 `~/.trae/cli/auth.json`（Trae CLI，需付费套餐可用），检测到 CLI 运行中自动跳过。

### 换电脑迁移账号

设置 → **账号迁移**：

- **导出账号…**：点完先弹「另存为」自己选位置，默认用口令加密（PBKDF2-SHA256 21 万轮 + AES-256-GCM）；
  明文导出需要勾两次确认。也可以勾「兼容 cockpit-tools 格式」，导出对方能直接导入的迁移包。
- **导入账号…**：先解析预览（谁会进来、谁已存在、谁需重新授权），确认后才写库；导入前自动给账号池留
  `accounts.json.pre-import-<时间戳>` 快照。默认跳过已存在账号，可勾选覆盖。
- **凭据端口性**：WorkBuddy / MiniMax Code / Qoder / CodeArts（浏览器授权）/ ZCode / 豆包 / 妙手 / 讯飞 Loomy / WPS 灵犀 / 商汤小浣熊 / 千问办公 / 百度搭子 DuMate 的令牌可直接换机使用；
  **Trae CN 的令牌按设备绑定**，只导出账号身份，导入后需在新机器重新授权；本机导入的「薄凭据」（只有 user_id、
  没有令牌）同样会被标为需重新授权。
- 兼容范围：cockpit-tools 兼容包支持 **WorkBuddy / MiniMax Code / Qoder CN（`qoder_cn`） / ZCode** 四个平台双向互通
  （导出后请在 Cockpit Tools「设置 → 数据管理 → 数据导入」导入；ZCode 需通过本机导入捕获 OAuth 令牌后才可导出给 Cockpit）；
  **Trae CN** 因设备绑定只做单向身份提示、不会写入 Cockpit 包，其余 Cockpit 无对应平台的账号不会写入。
  反向导入同时兼容 Cockpit 新版 `cockpit-tools.data-transfer`、旧版 `cockpit-tools.account-transfer` 与单平台 JSON 导出。
  方案与格式细节见 `docs/account-transfer.md`。

### 各平台会话归属（换号要不要同步）

| 平台 | 会话存在哪 | 换号后 | 需要同步 | 面板里的开关 |
|---|---|---|---|---|
| WorkBuddy | `~/.workbuddy/workbuddy.db`（`sessions.user_id` 过滤） | 新账号看不到旧会话 | **要** | 「换号同步聊天记录」 |
| Trae CN | 加密库 `database.db`（`chat_session → project.user_id`） | 列表直接空 | **要** | 「换号同步聊天记录」 |
| Qoder CN | `main.sqlite`，无账号字段 | 照常可见 | 不要（本机共享） | 无，面板里写明原因 |
| CodeArts（码道） | `~/.codearts/kernel/sessions/`，无账号字段 | 照常可见 | 不要（本机共享） | 无，面板里写明原因 |
| MiniMax Code | `~/.minimax/v2/sqlite/runtime-state.sqlite`（`local_runtime_sessions`，无账号字段） | 照常可见 | 不要（本机共享） | 无，面板里写明原因 |
| 豆包 / ZCode / 讯飞 Loomy / WPS 灵犀 / 商汤小浣熊 / 千问办公 / 百度搭子 DuMate | 客户端本地目录或网页账号态 | — | 不涉及 | 不支持在工具内切号（只读导入 / 查额 / 签到） |
| 妙手 | `%APPDATA%\catpaw-moon\catpaw-memory-<uid>.db`（按账号分库）+ `~/.meituan-catpaw/<uid>/` | 不迁移，切回原账号仍可见 | 不做（积分只有注册奖励与每月发放，无每日签到） | 无，面板里写明原因 |

### 托盘、后台与提醒

- 点窗口右上角 × 默认询问「最小化到托盘 / 直接退出」，可记住选择；设置页随时可改。
- 托盘左键恢复窗口，右键查看提醒、签到记录、打开设置、立即签到/同步、隐藏窗口和退出。
- 开机启动（静默驻留）：登录 Windows 后直接进托盘，不弹窗、不抢焦点，后台签到不依赖手动打开程序。
- 应用内提醒：签到失败、额度过低、7 天内到期或出现可领取时生成提醒；窗口隐藏时照常保存，重启后可查看最近 100 条，可发送测试提醒。

## 支持的平台

> 官方客户端下载入口（需装客户端或浏览器授权的平台从这里下载）：
> WorkBuddy <https://www.workbuddy.cn/> ·
> MiniMax Code <https://code.minimax.cn/about> ·
> Trae CN <https://www.trae.cn/ide> ·
> Qoder CN <https://qoder.com.cn> ·
> CodeArts（华为码道）<https://codearts.huaweicloud.com/> ·
> 豆包 <https://www.doubao.com/download/desktop> ·
> 讯飞 Loomy <https://loomy.xunfei.cn/> ·
> WPS 灵犀 <https://lingxi.wps.cn/> ·
> 百度搭子 DuMate <https://www.dumate.cn/> ·
> ZCode <https://zcode.z.ai/> ·
> 商汤小浣熊 <https://www.xiaohuanxiong.com/> ·
> 妙手（美团 CatPaw）<https://catpaw.meituan.com> ·
> 千问办公 <https://qwenwork.cn/>


侧栏与首页都按「**能不能自动领**」分成三区。拖拽侧栏里的平台就能换区，也可以在平台「设置 → 自动化」里三选一，自动签到会跟着改。

### 自动签到（工具自己领）

| 平台 | 客户端登录态 | 每日福利 | 积分查询 | 换号 | 账号导入方式 |
|---|---|---|---|---|---|
| **WorkBuddy**（腾讯 CodeBuddy） | `state.vscdb`（safeStorage） | 每日 100（注册 2,000、每月 500 自动到账） | ✅ | ✅ | 本机导入 / 浏览器授权 |
| **MiniMax Code** | `~/.minimax/auth/**/auth.json`（明文） | 每日领取（基础 400，第 4/7 天 1,000） | ✅ | ✅ | 本机导入 / 浏览器设备码授权 |
| **Trae CN**（字节 TRAE 国内版） | `%APPDATA%\Trae CN\User\globalStorage\storage.json`（tc 加密） | 每日 50（会员 150，2026-12-14 起；注册 1,000、每月 500 自动到账） | ✅ | ✅ A↔B 实测 | 本机导入 / 浏览器授权 |
| **CodeArts（华为码道）** | `%APPDATA%\codearts\secretStorage`（safeStorage + DPAPI） | 每日 50 积分（AK/SK 签名直连策略中心） | ✅ 含即将到期 | ✅ 需浏览器授权 | 本机导入 / 浏览器授权 |
| **豆包**（Doubao） | `%LOCALAPPDATA%\Doubao\User Data\Local State`（多账号 sessionid） | 每日 200 额度（周一翻倍 400）；自动签到为**实验功能**，通过本机 Edge / Chrome 打开官方活动页；需安装 Edge 或 Chrome，遇风控可能失败，少数情况下当天额度无法领取 | ✅ 额度 / 签到状态 | ❌ | 本机导入 / 内置登录窗 |
| **讯飞 Loomy** | `Cache/official-models/session.enc`（os_crypt）及旧版 `auth-session.json` | 每日登录赠送积分刷新（当日有效） | ✅ 常驻 / 每日分桶 | ❌ | 本机导入 |
| **WPS 灵犀** | `WPS 灵犀/Partitions/lingxi-*/Network/Cookies`（只读，不碰 WPS 主目录） | 7 天连续签到（前 6 天每日 100 智点，第 7 天 200 智点） | ✅ 逐笔到期明细 | ❌ | 本机导入 / 内置登录窗 |
| **百度搭子 DuMate** | `<roaming>/qianfan-desktop-app/auth.json` + `.cookie-key`（AES-256-GCM） | 每日签到约 500 积分（30 天有效，按前后差值记账）+ 每日登录赠 100 积分 | ✅ 4 分桶（对齐客户端） | ❌ | 本机导入（支持多 profile） |
| **Qoder CN** | Electron safeStorage（`auth.v1.dat`） | 活动领取制，每天 10:00 刷新（体验版免费老用户已停发，新注册 / 付费用户每日可领） | ✅ | ✅ | 本机导入 / 浏览器授权 |

> Qoder CN 放在自动签到区**最后一个**：免费老用户 2026-11-19 起没有每日签到了，但新注册用户和付费用户仍每天可领，所以它仍按自动签到处理。

### 需手动领取（只展示 + 提醒，不代领）

| 平台 | 客户端登录态 | 福利口径 | 积分查询 | 换号 | 账号导入方式 |
|---|---|---|---|---|---|
| **ZCode**（智谱 Z.ai） | `~/.zcode/v2/credentials.json`（AES-256-GCM） | 新用户 Start Plan 每日额度自动到账；周末 WEEKEND BUILD 周五晚开放、需在客户端领 | ✅ 余额 / 已用 / 到期 | ❌ 客户端内切换，工具只读展示 | 本机导入 |
| **商汤小浣熊** | `~/.office-raccoon/agent/config/auth.json` | 免费版每日 300 积分（领取需过阿里云人机验证，工具只自动监测待领状态与分桶余额） | ✅ 4 分桶余额 | ❌ | 本机导入 / 内置登录窗 |

### 仅查看额度（没有每日签到）

| 平台 | 客户端登录态 | 福利口径 | 积分查询 | 换号 | 账号导入方式 |
|---|---|---|---|---|---|
| **妙手**（美团 CatPaw） | `~/.meituan-catpaw/auth.json`（明文） | 注册送 1,000，每月自动发 200 额度 | ✅ | ✅ | 本机导入 |
| **千问办公** | `<roaming>/QwenWorkCN/auth-v2.dat`（os_crypt） | 新人送 300 积分（90 天有效），每月 1 号自动发 100 积分，无每日签到 | ✅ 个人钱包 / 团队额度 | ❌ | 本机导入 |

> **分区是「能力」而不是「平台」**：同一个平台换了套餐可能从「自动签到」掉到「仅查看额度」（比如 Qoder CN 的体验版免费老用户），
> 拖到别的区只是改展示与自动签到行为，账号、积分与历史记录都不动。

> **华为码道不需要一直开着客户端**：它的 STS 登录态只有 2 小时，客户端在跑时自己每小时续期；
> 客户端没在跑时由工具用 `refresh_token` + PKCE + DPoP 续期并回写客户端登录文件。
> 客户端在跑或进程状态不明时绝不插手，避免把它的 refresh token 撞废。

> **Qoder CN 每日 100 Credits 的适用范围变了**：自 2026-11-19 10:00 起，体验版（免费）用户不再开放领取；
> 仅试用期、个人付费订阅及会员卡用户可领。详见[官方说明](https://docs.qoder.cn/events/100credits)。

> **ZCode 为什么只提醒不代领**：周末 WEEKEND BUILD 的 3 亿 Token（以及每日 0 点重置的
> 新用户 Start Plan 额度）只能在官方客户端领取/使用，领取要过阿里云验证码，
> 而验证码只在 ZCode 的 Electron 渲染进程里生得出来。所以面板会显示「可领取」并提醒，
> 点「去领取」拉起官方客户端，由你自己点。

> 所有上游接口都是**非公开的内部接口**，随时可能变。本工具的原则是失败就如实报错，
> 不猜字段、不谎报状态。

## 界面一览

- **亮 / 暗双主题**：默认跟随系统，也可在「设置 → 外观与动效」固定浅色或深色；卡片层级、描边、蛋托封面与弹窗自动适配。
- **动效可关**：270° 扫针、光斑呼吸、准星锁定、签到成功抬升等微交互可在同一处关闭，并自动尊重系统的「减少动态效果」。
- **封面领蛋**：启动页「晨光蛋托」按「蓄力 → 破壳 → 蛋黄弹出 → 数字充能」四拍播放；一键领蛋会错峰连锁处理全部平台。
- **日志抽屉**：底部日志改为右侧滑出，主内容区不再被常驻占用。

**首页总览**——三个分区一眼分开，所有平台的关键指标和积分一屏看全：

![首页总览](docs/images/dashboard.jpg)

**Agent 面板**——账号方块卡片按窗口宽度并排展示，卡片直接显示余额，下面是该平台的签到记录：

![Agent 面板](docs/images/agent-panel.jpg)

展开福利说明（每日 / 注册 / 每月各自标注领取方式，免费模型清单实时核对）：

![Agent 面板展开](docs/images/agent-panel-expanded.jpg)

**签到记录**——按 agent 过滤，账号 id 副名字可打码：

![签到记录](docs/images/checkin-logs.jpg)

> 侧栏支持按住上下拖动调序（同区内），浮动卡 + 骨架槽 + 平滑让位；顺序会持久化。

## 下载使用

- **官网（GitHub Pages）**：<https://skyblueeelabs.github.io/CheckinBox-Tools/>
- **国内镜像站（免代理）**：<https://2i6tw9xlniltg.space.mcode.cn/> —— 官网的静态镜像，页面内容与官网一致，下载按钮指向 Gitee
- **最新版（GitHub Releases）**：<https://github.com/SkyblueeeLabs/CheckinBox-Tools/releases/latest>
- **Gitee 国内下载（免代理）**：<https://gitee.com/skyblueee_1024/CheckinBox-Tools/releases>

> 镜像站和 Gitee 是两条不同的通道：**镜像站只镜像官网页面**，方便国内打开介绍 / 公告；
> **安装包统一从 Gitee Releases 下载**。镜像站当前托管在 MiniMax Code 站点，以后换托管会同步更新上面的地址。

| 文件 | 适用场景 |
|---|---|
| `CheckinBox_<版本>_x64-setup.exe` | **推荐**：中文安装向导，用户级安装，不需要管理员权限 |
| `CheckinBox_<版本>_x64_zh-CN.msi` | 企业部署（组策略 / 批量分发） |
| `CheckinBox_<版本>_portable.exe` | 免安装，双击即用 |
| `CheckinBox_<版本>_arm64.dmg` | macOS（Apple Silicon）：拖进「应用程序」；首次打开按下方「macOS 首次打开」放行 |
| `SHA256SUMS.txt` | 下载校验 |

- 系统要求：Windows 10/11（Win11 自带 WebView2，Win10 没装的话需要先装 Evergreen Runtime）；
  macOS 仅支持 Apple Silicon（M 系列），dmg 拖进「应用程序」即可，首次打开见下方说明。
- 安装包未做代码签名，首次运行可能提示「未知发布者」：点「更多信息 → 仍要运行」。
- 安装版装到 `%LOCALAPPDATA%\CheckinBox\`；卸载会保留 `%APPDATA%\CheckinBox\` 数据目录。
- 便携版的配置和账号数据同样在 `%APPDATA%\CheckinBox\`，换 exe 不影响数据。

### macOS 首次打开被 Gatekeeper 拦截

macOS 版只做了 ad-hoc 签名，没有 Apple Developer ID 签名与公证，首次打开会提示
「Apple 无法验证 “CheckinBox.app” 是否包含可能危害 Mac 安全或泄漏隐私的恶意软件」。
这不是检测到病毒，按任一方式放行即可：

- **macOS 15（Sequoia）及以上**：先双击一次并关闭提示 → 打开「系统设置 → 隐私与安全性」
  → 在「安全性」区域点「仍要打开」→ 用 Touch ID / 密码确认 → 再双击应用，点「打开」。
- **macOS 14 及更早**：右键（或 Control+点击）应用 →「打开」→ 再点「打开」。
- **终端（任意版本，最省事）**：

  ```bash
  xattr -dr com.apple.quarantine /Applications/CheckinBox.app
  ```

  如果提示「已损坏，无法打开」，也是这条命令。

不要用 `spctl --master-disable` 全局关闭 Gatekeeper。

### 自动更新

- **安装版（NSIS）**：启动 1 分钟后自动检查更新，挂机期间按间隔（默认 6 小时）复查；设置 → 软件更新可关闭自动检查、切换更新源（自动 / 国内 Gitee 镜像 / GitHub）或手动检查，侧栏左下角版本号旁也有「检查更新」快捷按钮。更新弹窗显示版本、更新内容和下载进度，安装后重启生效。
- **便携版 / MSI 版**：不自动安装，会提示下载新版；账号和配置不会丢。
- **macOS 版**：从 v0.3.6 起支持应用内自动更新——首次安装仍需按上方「macOS 首次打开」放行一次，之后的版本在应用内下载、替换并重启，不再触发 Gatekeeper。
- **从 v0.2.4 及更早版本升级**：这些版本没有多源能力，国内无代理时收不到新版本，需要从 [Gitee 镜像](https://gitee.com/skyblueee_1024/CheckinBox-Tools/releases) 手动下载一次 **v0.2.5 或更新版本**；装上 v0.2.5 及之后版本即可自动更新。
- **维护者发版**：先更新 `CHANGELOG.md` 对应版本段落，`node scripts/sync-version.mjs` 同步版本号，再打 `v<version>` tag。Release workflow 会生成 `latest.json`，并自动把 master 与 tag 强制同步到 Gitee（镜像仓库是单向的）、创建 Release、更新 `update` 分支的 `latest-cn.json`；镜像同步成功后才公开 GitHub Release。
- **Gitee 镜像**：每次 push 到 master 会由 `Gitee Mirror` workflow 单向强制同步到 Gitee（README、官网、公告都会跟着更新）；Gitee 只读，Issue / PR 请走 GitHub。
- 更新签名使用 Tauri updater 密钥（GitHub Secrets：`TAURI_SIGNING_PRIVATE_KEY` / `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`），和 Windows Authenticode 是两套东西。
- 维护细节见 [docs/auto-update.md](docs/auto-update.md)。

### 第一次使用

1. **导入账号**：点「从本机导入」读取本机已登录客户端的账号（13 个平台均支持）；WorkBuddy / MiniMax / Trae CN / Qoder CN / CodeArts 可点「添加账号」走浏览器授权，豆包 / WPS 灵犀 / 商汤小浣熊支持内置登录窗加多号。
2. **启动页领蛋**：每天打开先看赛博孵化舱，点「一键领蛋」或单个平台的「领」。
3. **进入主界面**：首页看总览，平台面板管理账号、积分和调度。
4. **自动签到**：确认总闸和每个平台的时间窗，之后交给托盘常驻。
5. **换号**：账号卡里点「切换并打开客户端」，需要保留聊天记录时先打开「换号同步聊天记录」。
6. **按需调设置**：关闭窗口行为、开机启动、提醒、界面刷新间隔、平台显示开关都在设置页。

## 从源码构建（开发者）

### 环境要求

- Windows 10/11（凭据用 DPAPI 加密，绑定本机本用户）
- macOS（仅 Apple Silicon；凭据用钥匙串主密钥 + AES-256-GCM 加密，同样绑定本机本用户）
- Node 18+、Rust stable（`rust-version = 1.77`）
- WebView2 运行时（Win11 自带；Win10 可能需装 Evergreen Runtime）

```bash
npm install                 # 前端依赖
npm run tauri:dev           # 开发模式
```

### 打包独立 exe（免装环境，约 9 MB）

```bash
taskkill //IM CheckinBox.exe //F        # 构建前先结束正在运行的实例
npx tauri build --no-bundle --features custom-protocol
```

产物：`src-tauri/target/release/CheckinBox.exe`。

> 构建时踩过的坑：
> 1. 直接 `cargo build --release` **不会**嵌入前端界面，运行时去连 `devUrl`，窗口显示
>    「localhost 拒绝连接」。必须用 `tauri build` 并显式带 `--features custom-protocol`；
>    `lib.rs` 里有编译期护栏，忘带特性会直接编译失败。
> 2. tauri-cli 2.12+ 不再自动带 `custom-protocol`；`npm run tauri build -- --no-bundle`
>    里的 `--no-bundle` 会被 npm 吃掉，用 `npx`。
> 3. 找不到 `cargo` 时把 `%USERPROFILE%\.cargo\bin` 加进 PATH。
> 4. 正在运行的 CheckinBox 会占用 exe，导致最后一步替换文件失败
>    （`拒绝访问 (os error 5)`）。「关窗口」≠「进程结束」，按进程名确认。
>    若进程没退干净，新 exe 还会因 WebView2 用户数据目录被占用而静默退出（0x800700AA）。

### 打包安装程序（NSIS / MSI）

```bash
npx tauri build --features custom-protocol
```

产物在 `src-tauri/target/release/bundle/`：

| 文件 | 大小 | 说明 |
|---|---|---|
| `nsis/CheckinBox_<版本>_x64-setup.exe` | 约 2.1 MB | 推荐：中文安装向导，用户级安装 |
| `msi/CheckinBox_<版本>_x64_zh-CN.msi` | 约 3.5 MB | 企业部署（组策略/批量分发） |

- 用户级安装，不需要管理员权限，装到 `%LOCALAPPDATA%\CheckinBox\`。
- 卸载会移除程序文件、快捷方式和注册表项，但保留 `%APPDATA%\CheckinBox\` 数据目录。
- 静默安装 / 卸载：`setup.exe /S`、`uninstall.exe /S`。

### 发布到 GitHub Releases（自动）

推 `v*` tag 会触发 [`.github/workflows/release.yml`](.github/workflows/release.yml)，在
`windows-latest` 上构建并创建 **draft Release**：

```bash
# 1. 先同步三处版本号：package.json / src-tauri/tauri.conf.json / src-tauri/Cargo.toml
# 2. 提交后打 tag 并推送
git tag v0.1.0
git push origin v0.1.0
```

Release 资产：

- `CheckinBox_<版本>_x64-setup.exe`：NSIS 安装包（推荐）
- `CheckinBox_<版本>_x64_zh-CN.msi`：企业部署
- `CheckinBox_<版本>_portable.exe`：免安装便携版
- `SHA256SUMS.txt`：校验和

构建完成后到 Actions 确认结果、到 Releases 检查资产，再点发布。也可以在
Actions → Release → Run workflow 手动填一个已存在的 tag 重跑。不需要额外 secret，
使用仓库内置的 `GITHUB_TOKEN`。

### 测试

```bash
npx vitest run                              # 前端测试
cd src-tauri && cargo test --lib            # Rust 测试
npx tsc --noEmit                            # 前端类型检查
```

## 数据与安全

所有 token 用 **Windows DPAPI** 加密后落盘，换用户 / 换机器读不到；明文只存在于内存。
日志和界面里不出现任何 token，账号 id 默认打码。

```
%APPDATA%\CheckinBox\
  ├── config.json              应用配置（调度/间隔/阈值/侧栏顺序/显示开关/关闭行为/提醒）
  ├── notifications.json       最近 100 条应用内提醒及已读状态
  ├── accounts.json            账号池（凭据 DPAPI 加密后 base64）
  ├── scheduler_state.json     当日调度计划（随机分钟偏移 + 今日已处理标记）
  ├── auth_pending.json        未完成的浏览器授权会话（重启后恢复轮询）
  ├── quota_history.jsonl      积分快照（趋势图数据源，最多 4000 条）
  ├── chat_history\            换号同步的聊天记录归档与备份
  ├── client_login_backups\    客户端登录态的多代备份（可回滚）
  └── logs\checkin-YYYY-MM.jsonl  签到流水，按月分文件
```

> 旧版本数据目录 `%APPDATA%\AgentCheckinTools\` 会在首次启动时整目录复制到新位置，
> 新目录已存在则不动，旧目录原样保留作备份。

## 实现要点（择要）

### MiniMax Code

- 签到必须带 `?timezone_id=<IANA>`（Windows 时区名经注册表映射），否则报 `invalid timezone_id`。
- 请求按桌面客户端协议签名：公共查询参数 + `x-timestamp` / `x-signature` / `yy`，`user_id` 取实时 `realUserID`。
  缺签名时上游可能返回「成功」但不真正入账（2026-12-17 实测踩坑）。
- 域名优先新版 `code.minimax.cn`，网络错误 / 5xx / 404 自动回退旧版 `agent.minimax.cn`（两套域名共用登录态）。
- token 约 1 小时寿命，refresh token 每次刷新都会轮换，刷新后必须回写；**绝不能刷客户端当前登录的账号**。
- 客户端运行态是三态（`Running / Absent / Unknown`），`Unknown` 按「可能在跑」处理，不自动刷新。
- 写凭据必须连同 `auth-state.json` 一起写（generation 严格一致），否则客户端启动弹重新登录。
- 换号备份按「代」成组留存，可列出、回滚、删除、裁剪。

### Qoder CN

- 签到是「活动领取制」：先拉活动列表再领取，只认 `benefit.kind == CREDITS`。
- 活动周期按「今天 10:00 起的窗口」判定，不能把昨天的 CLAIMED 当成今天已签。
- 请求必须带设备风控头（`Cosy-MachineToken / MachineCode / MachineType`）。
- 登录态是 Electron safeStorage（`v10` + AES-256-GCM），同一 Windows 用户可解可写。
- 本机导入会解密 `auth.v1.dat` 读取当前登录账号；access token 临期时自动调用 `/api/v1/deviceToken/refresh` 续期，轮换后的 refresh token 回写账号池。旧 refresh token 不会立即失效，不会把桌面客户端顶下线。

### WorkBuddy（腾讯 CodeBuddy）

- 凭据在 `state.vscdb` 的 safeStorage Buffer 里，解密链与 Qoder 同款。
- 每日签到 100 积分；注册送 2,000、每月 500 自动到账，不用领取（只有每日要签到）。
- 接口基址跟随账号 domain（`.cn` / `.ai`），网关要求浏览器 UA + `X-User-Id` + `X-Domain`。
- 导入后凭据复制进本工具账号池，运行时不依赖外部工具。
- 积分到期取 `PackageEndTime`；免费模型从模型目录实时核对。

### Trae CN

- 签到接口是 `/trae/api/v2/ug/checkin_credits/{status,claim}`，请求头要带 `Cloud-IDE-JWT`、`X-User-Region: CN` 和真机 `x-device-id`。
- 本机登录态在 `%APPDATA%\Trae CN\User\globalStorage\storage.json`，是 Trae 自己的 `tc` 格式；设备条目里同时存着 EC P-256 设备密钥。
- 刷新走客户端同款 v3 `ExchangeToken`，用设备私钥签名。当前登录账号在客户端运行时只捕获、不自行刷新；客户端确认退出后才刷新并回写 `storage.json`，回写前按代备份。
- 每日签到 50 积分，会员 150（2026-12-14 起由 100 / 200 下调，积分 31 天有效）；注册 1,000、每月 500 是平台自动到账，工具只展示不代领；邀请好友同样只展示。
- 浏览器授权走 PKCE + 本地回调 + v3 AuthCode 交换；每个账号有独立 refresh token，不影响客户端当前登录的账号。
- 换号前会校验目标账号 `CheckLogin`；失效会话直接拒绝并重新拉起当前客户端。已完成 A↔B 实测，写前按代备份 `storage.json`，聊天记录目录共享不搬。
- 一台设备一天只能签一个账号（`9095`），多账号需要各自的签到设备号；设备号不被认可是 `9074`，不能当拥塞重试。两个账号同机签到已实测通过（真机号 + 同源衍生号）。
- 协议与实测记录见 [docs/trae-hardening.md](docs/trae-hardening.md)。

### 豆包（Doubao）

- 登录态按账号存 `sessionid`（`%LOCALAPPDATA%\Doubao\User Data\Local State`），同机多个号可以分别入池。
- **自动签到（实验功能）**：用本机 Edge / Chrome 无头模式打开 `https://www.doubao.com/pc/agent-explore`，注入账号 Cookie 后用真实鼠标事件点击官方活动页上的「立即签到」，由页面自己的 SDK 生成签名参数；不再直接调用 `landing/checkin`。本功能尚未完成连续多天的稳定性验证，仍属实验性，后续可能随官方活动页调整。
- **使用条件**：本机已安装 Edge 或 Chrome（macOS 仅装 Safari 不行）、账号已导入且登录态有效、该账号被官方活动页投放每日签到任务。
- 点击后用活动详情与额度流水复核是否真的到账；每个账号每天只自动点击一次（记录落盘，重启后仍生效），失败会记录日志并提示手动确认。
- **风控说明**：若遇平台风控、灰度或非领取时段，可能返回 `710010702` 导致当天自动签到失败；少数情况下平台会把当天资格判为「暂不符合领取条件」，导致当天 200 / 400 额度无法领取，次日会重置。请不要在失败后反复重试。

### ZCode（智谱 Z.ai）

- 登录态在 `~/.zcode/v2/credentials.json`（AES-256-GCM，密钥来自 Windows 凭据管理器）。
- **多账号**：账号池可同时存多个号，各自用池里的 jwt 查额度 / 套餐，不用切客户端。切号走 ZCode 自带的「设置 → 模型供应商 → Coding Plan → 切换账号」，切完刷新自动入池（同一账号重新登录会顺带更新 jwt）。
- **可领活动要看两个接口**：`billing/preview` 只认四段版本号（`4.0.0.x`）；周末 WEEKEND BUILD 这类限时活动只在营销位 `marketing/touch` 下发，命中带 `zcode_plan` 的横幅/弹窗才标「可领取」，再用 `billing/balance` 交叉验证是否已领。
- **额度按模型拆开**：Start Plan 的 GLM-5.4 300 万 + GLM-5.3-Flash 500 万会分别展示，不再只取第一个 entitlement。

### CodeArts（华为码道）

- 登录态在 `%APPDATA%\codearts\secretStorage`（Electron safeStorage + DPAPI），解出来是 `{ session, loginContext }`。
- **浏览器授权（多账号 + 一键切号）**：本地起 `127.0.0.1` 回调 + PKCE + DPoP，用**桌面客户端自己的** OAuth 身份（`client_id=codearts`，从安装目录 `resources/product.json` 读取）打开华为码道登录页，换 `security_token` + 临时 AK/SK + `refresh_token`；登录响应不带 `user_id`，所以再用 `/snap-manager/v1/current/user` 探测稳定身份当账号键。每个账号的 `refresh_token`、DPoP 私钥与 `code_verifier` 独立存进账号池（DPAPI 加密），客户端切到别的号不影响它们续期。切客户端账号时会关客户端、备份 `secretStorage`、按客户端原格式写回目标账号的 `{session, loginContext}` 再启动。
- 福利接口用华为 `SDK-HMAC-SHA256`（AK/SK + `X-Security-Token`）直连策略中心：`/v1/ops/delivery` 查活动、`/v1/ops/claim` 领取、`/v1/ops/confirm` 确认到账，没有验证码，可以自动领。
- 积分余额取 `snap-manager/v1/statistics/plugin` 的 `usageTotalPackageCredit`（`/api/v1/user/tokens/balance` 对码道账号固定报 `4000 invalid channel, group not found`）。
- STS 凭证 2 小时过期：客户端没在跑时用 `refresh_token` + PKCE `code_verifier` + DPoP（ES256，密钥在 `loginContext`）续期，并把新 session 回写 `secretStorage`；客户端在跑或进程状态不明时只读文件、绝不刷新。浏览器授权的账号走自己那份凭据，提前 30 分钟续期，不碰客户端文件。

### 妙手（美团 CatPaw）

- 鉴权要**同时**带 `X-Auth-Token` 和 `access-token`（同值），少一个返回 4011。
- 没有每日签到；注册送 1,000 积分，之后每月自动发 200 积分，不用领取。
- `nextRefreshTime` 是套餐刷新时间而不是积分到期；到期取订阅接口的 `expireTime`。

### 讯飞 Loomy / WPS 灵犀 / 商汤小浣熊 / 千问办公 / 百度搭子 DuMate

- **讯飞 Loomy**：兼容 v2 加密 `Cache/official-models/session.enc`（走 `os_crypt`，读取 `Cache/auth/profile.json` 昵称/脱敏手机）与旧版 v1 `auth-session.json`，接入每日赠送积分刷新与常驻/每日分桶余额。
- **WPS 灵犀**：只读 `WPS 灵犀/Partitions/lingxi-*/Network/Cookies`（兼容明文与 Chromium 130 `os_crypt` Cookie，不触碰 WPS 主程序目录），并支持内置登录窗多账号；接入 7 天签到表（100–200 智点）与逐笔智点到期明细。
- **商汤小浣熊**：只读 `~/.office-raccoon/agent/config/auth.json` 或走内置登录窗导入；因每日 300 积分领取强制阿里云 Captcha 2.0 人机验证，按 `manual` 档仅自动监测待领状态与 4 分桶余额，不代签。
- **千问办公**：只读 `QwenWorkCN/auth-v2.dat`（与 Qoder 同源的 `os_crypt`），走纯 REST 接口查个人钱包分桶与团队额度（无每日签到、不轮换 `refresh_token`）。
- **百度搭子 DuMate**：只读 `qianfan-desktop-app/auth.json`（多 profile）+ `.cookie-key`（32 字节 AES-256-GCM `[12B iv][16B auth_tag][ciphertext]`）；`dumate.baidu.com` / `www.dumate.cn` 双域容灾（空 HTTP 200 绝不当余额 0），签到与状态查询统一带完整 6 个桌面头并按前后 `totalPoints` 差值记账，余额统计所有未过期活跃积分包并与客户端可用积分对齐（跨产品共享包在明细里标注「Comate 通用」）。

详细的协议、踩坑记录与加固设计见 [docs/PROJECT-STATUS.md](docs/PROJECT-STATUS.md) 和
[docs/minimax-hardening/](docs/minimax-hardening/)。

## 命令行入口（不启 GUI）

```bash
# 自检：DPAPI 加解密 → 时区 → 各平台发现/状态/积分 → safeStorage roundtrip
.\src-tauri\target\release\CheckinBox.exe --selftest

# 把本机客户端登录态的账号全部导入
.\src-tauri\target\release\CheckinBox.exe --import-local

# 命令行版浏览器授权（发起会话并落盘，轮询交给应用）
.\src-tauri\target\release\CheckinBox.exe --device-auth qoder

# 命令行版切换客户端账号（自动关客户端 → 备份 → 写入 → 重启）
.\src-tauri\target\release\CheckinBox.exe --switch-client minimax <account_id>

# 列出 / 回滚客户端登录态的多代备份
.\src-tauri\target\release\CheckinBox.exe --list-client-backups minimax
.\src-tauri\target\release\CheckinBox.exe --restore-client-backup minimax <操作id>

# 导入换机迁移包（等价于设置 → 账号迁移 → 导入账号），可选 --overwrite / --platform
.\src-tauri\target\release\CheckinBox.exe --import-accounts <迁移包.json> --password <口令>
.\src-tauri\target\release\CheckinBox.exe --list-accounts

# 只读探测 / 打开或关闭客户端 / 环境诊断（诊断报告写进数据目录的 _diagnose.txt）
.\src-tauri\target\release\CheckinBox.exe --check-accounts
.\src-tauri\target\release\CheckinBox.exe --open-client trae
.\src-tauri\target\release\CheckinBox.exe --close-client trae
.\src-tauri\target\release\CheckinBox.exe --diagnose
```

> release 版没有控制台：`--import-local` 的结果写到
> `%APPDATA%\CheckinBox\_cli-output.txt`，备份 / 回滚命令的结果写到
> `%APPDATA%\CheckinBox\client_login_backups\<平台>\_cli-output.txt`，都会自动打开。

## 项目结构

```
src/                        React 前端
  App.tsx                   全局状态 + 命令调用 + 轮询
  components/               LaunchScreen / VisibilityMenu / DashboardPanel / Sidebar
                            AgentGroupPanel / AutoSwitchBar / AutoSwitchCountdown
                            AccountCard / QuotaCard / TrendLine / LogPanel
                            NotificationsDialog / SettingsPanel / BackupPanel
  lib/api.ts                invoke 封装 + 事件订阅
  lib/groups.ts             overview → 分组（账号排序）
  lib/officialSites.ts      各平台官方下载/说明地址
  lib/welfare.ts            福利与免费模型口径
  lib/mask.ts               账号 id 打码
  styles.css / styles-v03.css 样式表
src-tauri/src/
├── core/
│   ├── provider.rs         Provider trait + 领域模型
│   ├── store.rs            账号池持久化（DPAPI / Keychain 加密凭据）
│   ├── platform/           Windows / macOS 平台分支（crypto / appdata / timezone / safe_storage / cli）
│   ├── os_crypt.rs         Electron safeStorage（OSCrypt v10）加解密
│   ├── config.rs           应用配置（调度/间隔/阈值/顺序/显示开关/自动切号）
│   ├── scheduler.rs        时间窗 + 确定性随机偏移 + 跨天重排
│   ├── auto_switch.rs      余额低于阈值自动切号引擎（冷却 / 熔断 / 倒计时）
│   ├── wb_travel.rs        WorkBuddy 自动派猫旅行状态机
│   ├── logging.rs          签到流水（按月 JSONL）
│   ├── quota_history.rs    积分快照
│   ├── paths.rs            数据目录布局 + 原子写
│   ├── launcher.rs         客户端 exe / .app 定位 + 进程检测 + 关闭/启动
│   ├── client_switch.rs    改写客户端登录态实现换号
│   └── chat_sync.rs        换号会话处理与备份管理
├── providers/              minimax.rs / qoder.rs / miaoshou.rs / workbuddy.rs
│                           zcode.rs / trae.rs / doubao.rs / codearts.rs
│                           loomy.rs / lingxi.rs / xiaohuanxiong.rs / qwenwork.rs / dumate.rs
├── commands.rs             Tauri 命令层 + 调度器后台循环
├── tray.rs                 系统托盘
├── selftest.rs             --selftest 自检
└── lib.rs / main.rs        入口 + 命令行分发
docs/
├── PROJECT-STATUS.md       项目现状、关键决策、已知坑与待办
├── minimax-hardening/      MiniMax 稳定性加固记录
└── images/                 README 截图
```

## 免责声明

调用的是各客户端的**非公开内部接口**，归各厂商所有，可能随时变更或下线。
本项目与各厂商无任何隶属、授权或合作关系，仅供个人学习自用，禁止商业用途。
使用前请自行评估并遵守相关服务条款与法律法规，风险由使用者承担。

## 致谢

- [Cockpit Tools](https://github.com/jlcodes99/cockpit-tools)
- [TwinSwitch](https://github.com/bean0283/twin-switch)（MIT）—— Trae 会话库（SQLCipher 4）页级解 / 加密、进程内存扫密钥、原子替换的做法与部分代码（`src-tauri/src/core/trae_db.rs`、`trae_key.rs`）移植自此项目，Copyright (c) 2026 TwinSwitch (bean0283)

---

> 接手这个项目（人或 AI）请先读 **[docs/PROJECT-STATUS.md](docs/PROJECT-STATUS.md)**。
