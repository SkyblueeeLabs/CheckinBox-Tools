export type ClaimState = "claimable" | "claimed" | "notAvailable" | "unknown";

/** 点窗口右上角 × 时的行为 */
export type CloseAction = "ask" | "tray" | "exit" | "lightweight";
/** 轻量模式档位：迷你状态窗 / 完全静默后台 */
export type LightweightStyle = "mini" | "silent";
export type NoticeKind = "ok" | "warn" | "err";
export type WindowRequest = "close" | "notices" | "logs" | "settings";

export interface Notice {
  id: string;
  title: string;
  body: string;
  kind: NoticeKind;
  createdAt: number;
  read: boolean;
}

export interface TaskSummary {
  kind: NoticeKind;
  message: string;
}

/** 周期签到面板的一天（MiniMax 的 7 天连签等，上游原样给出奖励） */
export interface CheckinDay {
  /** 周期内第几天（1 起） */
  dayNo: number;
  isToday: boolean;
  /** 这一天的奖励积分（已含上游加成） */
  points: number;
  bonusPoints: number;
  claimed: boolean;
}

export interface CheckinStatus {
  state: ClaimState;
  points: number;
  streakDays: number;
  message: string;
  dayIndex?: number | null;
  bonusPoints: number;
  /** 本轮周期面板；平台没有该数据时为空 */
  days?: CheckinDay[];
}

export interface CreditItem {
  creditType: string;
  granted: number;
  consumed: number;
  remaining: number;
  grantedAtMs: number;
  expireAtMs: number;
  /** 平台给的包名（WorkBuddy PackageName），没有为空串 */
  packageName?: string;
  /** 本批次下一次刷新时间（毫秒；0 = 平台未提供） */
  refreshAtMs?: number;
}

/** 统一的积分 / 额度分组（基础 / 奖励 / 购买 / 模型分桶等） */
export interface CreditGroup {
  /** 标准 kind（plan_base / plan_bonus / benefit / addon）或平台自定义桶（如 model_0） */
  kind: string;
  /** 分组展示名（如「套餐基础积分」「签到赠送积分」「GLM-5.3-Flash」） */
  name: string;
  total: number;
  used: number;
  remaining: number;
  /** 组内资源包 / 批次数 */
  count: number;
  /** 时间线索：最近到期或下次刷新（毫秒；0 = 无） */
  timeMs?: number;
  /** true = timeMs 是「最近到期」，false =「下次刷新」 */
  usesExpiry?: boolean;
}

export interface Quota {
  totalGranted: number;
  totalConsumed: number;
  totalRemaining: number;
  items: CreditItem[];
  message: string;
  /** 平台返回的即将到期剩余数量（未提供精确到期时间；目前 CodeArts 使用） */
  expiringAmount?: number;
  /** 平台下一次额度刷新 / 发放时间（毫秒；0 = 平台未提供，目前妙手会返回） */
  refreshAtMs?: number;
  /** 统一的积分 / 额度分组；上游仅返回总量时为空 */
  creditGroups?: CreditGroup[];
}

/** WorkBuddy 积分明细弹窗里的一个资源包 */
export interface CreditPackage {
  id: string;
  /** 发放原因（grantReason），没有则用平台包名 */
  name: string;
  total: number;
  used: number;
  remaining: number;
  expireAtMs: number;
}

export interface CreditPackagePage {
  items: CreditPackage[];
  total: number;
  hasMore: boolean;
}

/** WorkBuddy 消耗明细的一行（近 30 天） */
export interface CreditUsageRow {
  requestId: string;
  /** 服务端给的本地时间字符串（YYYY-MM-DD HH:mm:ss） */
  time: string;
  input: string;
  inputTrunc: string;
  credit: number;
  model: string;
}

export interface CreditUsagePage {
  items: CreditUsageRow[];
  total: number;
}

export interface Account {
  id: string;
  provider: string;
  label: string;
  createdAt: number;
  lastUsed?: number | null;
  origin: string;
}

/** 备注与账号昵称谁做主显示 */
export type RemarkPrimary = "label" | "remark";

/** 账号备注（独立对照表 remarks.json，不写进账号池） */
export interface AccountRemark {
  text: string;
  primary: RemarkPrimary;
}

/** 账号主显示文本：备注为主时返回备注，否则返回原昵称 */
export function accountPrimaryName(label: string, remark?: AccountRemark | null): string {
  const text = remark?.text?.trim();
  return text && remark?.primary === "remark" ? text : label;
}

/** 账号展示名：主显示在前、另一个放括号里，用于提示、确认框等纯文本场景 */
export function accountDisplayName(label: string, remark?: AccountRemark | null): string {
  const text = remark?.text?.trim();
  if (!text) return label;
  return remark?.primary === "remark" ? `${text}（${label}）` : `${label}（${text}）`;
}

/** WorkBuddy 成长中心自动派猫单账号状态 */
export type TravelPhase =
  | "idle"
  | "traveling"
  | "arrived"
  | "done"
  | "noBuddy"
  | "unsupported"
  | "error";

export interface TravelAccountState {
  accountId: string;
  state: TravelPhase;
  locationName: string;
  departAtMs: number;
  arriveAtMs: number;
  recordId: number;
  rewardCredit: number;
  claimedToday: boolean;
  dailyLimitReached: boolean;
  message: string;
  updatedAtMs: number;
  nextCheckAtMs: number;
}

export interface TravelRunOutcome {
  status: "ok" | "busy" | "noAccounts";
  departed: number;
  claimed: number;
  claimedCredits: number;
  traveling: number;
  alreadyDone: number;
  skipped: number;
  errors: number;
  message: string;
  accounts: Record<string, TravelAccountState>;
}

export interface WorkbuddyAutomationConfig {
  travelEnabled: boolean;
}

export type AutoSwitchRunningMode = "countdown" | "immediate";
export type AutoSwitchOfflineMode = "skip" | "silentWrite" | "switchAndLaunch";
export type AutoSwitchOrder = "remainingDesc" | "expiringFirst";
export type AutoSwitchAccountScope = "all" | "selected";

export interface AutoSwitchConfig {
  enabled: boolean;
  threshold: number;
  runningMode: AutoSwitchRunningMode;
  countdownSecs: number;
  offlineMode: AutoSwitchOfflineMode;
  order: AutoSwitchOrder;
  accountScope: AutoSwitchAccountScope;
  selectedAccountIds: string[];
  riskAcknowledged: boolean;
}

/** 自动切号在运行期的状态摘要（用于展示暂停原因/恢复按钮） */
export interface AutoSwitchRuntimeView {
  pausedReason?: string | null;
  consecutiveFailures: number;
  lastSwitchAtMs?: number | null;
}

/** 切前倒计时事件载荷（后端 `auto-switch-countdown` 广播） */
export interface AutoSwitchCountdownEvent {
  providerId: string;
  providerName: string;
  countdownId: string;
  fromAccountId: string;
  fromLabel: string;
  fromRemaining: number;
  toAccountId: string;
  toLabel: string;
  toRemaining: number;
  threshold: number;
  /** 剩余秒数；0 表示倒计时结束或已被取消/清理 */
  secondsLeft: number;
  /** active = 倒计时中 / done = 已清除 */
  phase: "active" | "done";
}

export interface AccountView {
  account: Account;
  /** 用户备注（独立对照表 remarks.json，不写进账号池） */
  remark?: AccountRemark | null;
  providerName: string;
  accent: string;
  status?: CheckinStatus | null;
  quota?: Quota | null;
  quotaError?: string | null;
  error?: string | null;
  todayLog?: LogEntry | null;
  /** 是否为该 agent 的当前账号 */
  isActive: boolean;
  /** 客户端当前实际登录的是不是这个账号 */
  isClientLogin: boolean;
  /** 客户端数据目录 */
  dataDir?: string | null;
  projectCount: number;
  sessionCount: number;
  /** 积分是否低于预警阈值 */
  isLow: boolean;
  /** 积分预警阈值 */
  alertThreshold: number;
  /** 最近 7 天积分快照（升序） */
  trend: QuotaPoint[];
  /** Qoder 每日领取的本地记录（平台逐包明细需要网页登录态） */
  trackedGrants?: CreditItem[];
  /** 是否支持自动领取（false = 只展示 + 提醒，不调用领取接口） */
  supportsClaim: boolean;
  /** 每日福利获取方式：auto 可自动签到 / manual 需手动 / none 无每日福利 */
  claimMode?: ClaimMode;
  /** 不能代签时给用户看的原因（有值时展示置灰不可点的签到按钮） */
  claimBlockedReason?: string | null;
  /** WorkBuddy 成长中心自动派猫状态（仅 WorkBuddy 有值） */
  travelStatus?: TravelAccountState | null;
}

/** 每日福利获取方式（与后端 ClaimMode 对应） */
export type ClaimMode = "auto" | "manual" | "none";

export interface QuotaPoint {
  timestamp: string;
  remaining: number;
}

export interface ProviderView {
  id: string;
  name: string;
  accent: string;
  docsUrl: string;
  supportsDiscovery: boolean;
  /** 支持浏览器授权导入账号（设备码 / OAuth 页） */
  supportsOAuth: boolean;
  /** 浏览器授权后端是否已就绪；缺省视为已就绪，未接入时后端可显式置 false */
  oauthReady?: boolean;
  configured: boolean;
  hasClient: boolean;
  clientExe?: string | null;
  /** 是否支持自动领取（false = 只展示 + 提醒，不调用领取接口） */
  supportsClaim: boolean;
  /** 每日福利获取方式：auto / manual / none */
  claimMode?: ClaimMode;
  /** 不能代签时给用户看的原因（供面板说明使用） */
  claimBlockedReason?: string | null;
}

/** 单个 agent 自己的自动签到配置 */
export interface AgentScheduleView {
  enabled: boolean;
  startMinute: number;
  endMinute: number;
  accountCount: number;
  todayClaimed: number;
  todayClaimable: number;
  alertThreshold?: number;
  /** 该 agent 是否开启额度提醒（缺省开启） */
  alertEnabled?: boolean;
  /** 该 agent 的数据自动同步间隔（分钟） */
  refreshIntervalMinutes: number;
  /** 客户端当前实际登录的账号（读不到就是 undefined） */
  clientAccount?: ClientAccountView;
  /** 能不能靠「写凭据文件」给这个客户端换账号 */
  switchable: boolean;
  /** 换号时是否同步客户端本地聊天记录 */
  chatSyncEnabled: boolean;
  /** 这个平台的客户端是否支持聊天记录同步（决定开关显不显示） */
  chatSyncSupported: boolean;
  /** 会话同步不可用时的原因（mac 上的 Trae） */
  chatSyncNote?: string | null;
  /** 换号时是否同步对应 CLI 登录态（WorkBuddy → CodeBuddy CLI，Trae CN → Trae CLI） */
  cliSyncEnabled?: boolean;
  /** 当前平台是否支持同步对应 CLI 登录态 */
  cliSyncSupported?: boolean;
  /** WorkBuddy 自动派猫开关（仅 WorkBuddy 有意义） */
  travelEnabled?: boolean;
  /** 当前平台是否支持余额低自动切号（仅会话可同步或本地共享的平台支持） */
  autoSwitchSupported?: boolean;
  /** 不支持自动切号时的说明（如 macOS Trae） */
  autoSwitchNote?: string | null;
  /** 该平台的自动切号配置 */
  autoSwitch?: AutoSwitchConfig;
  /** 自动切号运行期状态（如连续失败暂停原因） */
  autoSwitchRuntime?: AutoSwitchRuntimeView;
}

/** 客户端当前登录的账号 */
export interface ClientAccountView {
  accountId: string;
  label: string;
  /** 这个账号在不在我们的账号池里 */
  inPool: boolean;
}

/** 切换客户端账号的结果 */
export interface SwitchOutcome {
  /** 客户端原登录态的备份路径 */
  backup?: string;
  /** 写入的凭据文件 */
  targetFile: string;
  clientExe: string;
  launchError?: string;
  configError?: string;
  /** 聊天记录同步结果（开关没开就是 undefined） */
  chatSync?: {
    action: string;
    detail: string;
    files: number;
    bytes: number;
    added: number;
    replaced: number;
  };
  /** CLI 登录态同步结果（开关没开/平台不支持就是 undefined） */
  cliSync?: {
    action: string;
    detail: string;
  };
}

export interface ClientPathStatus {
  configuredPath: string | null;
  path: string | null;
  source: "manual" | "running" | "installed" | null;
  detectedPath: string | null;
  error: string | null;
}

export type SwitchProgressStage =
  | "closing"
  | "capturing"
  | "validating"
  | "syncing"
  | "syncSkipped"
  | "writing"
  | "launching";

export interface SwitchProgress {
  providerId: string;
  accountId: string;
  accountLabel: string;
  stage: SwitchProgressStage;
}

export interface Overview {
  accounts: AccountView[];
  providers: ProviderView[];
  todayPoints: number;
  claimedCount: number;
  totalCount: number;
  /** 签到总闸 */
  schedulerEnabled: boolean;
  /** 自动同步（积分 / 状态 / 资料）总开关 */
  syncEnabled: boolean;
  /** 每个 agent 自己的调度配置 */
  agents: Record<string, AgentScheduleView>;
  /** 每个账号今天的计划执行时刻（分钟） */
  plans: Record<string, number>;
  /** 应用数据目录 */
  dataDir: string;
  /** 账号池加载失败等需要让用户知道的警告（正常为 null） */
  storeWarning?: string | null;
}

export interface AgentGroup {
  provider: ProviderView;
  accounts: AccountView[];
  totalRemaining: number;
  totalGranted: number;
  claimableCount: number;
  claimedToday: number;
  schedule: AgentScheduleView;
}

/** 首页的虚拟 id（不是真实 provider）。 */
export const HOME_ID = "__home__";

export interface AccountResult {
  accountId: string;
  provider: string;
  label: string;
  status: "success" | "already" | "failed" | "skipped";
  points: number;
  message: string;
}

export interface LogEntry {
  id: string;
  timestamp: string;
  date: string;
  provider: string;
  accountId: string;
  label: string;
  status: string;
  points: number;
  message: string;
}

export interface AgentScheduleConfig {
  enabled: boolean;
  startMinute: number;
  endMinute: number;
  /** 该 agent 的数据自动同步间隔（分钟） */
  refreshIntervalMinutes: number;
  /** 换号时是否同步客户端本地聊天记录 */
  chatSyncEnabled?: boolean;
  /** 换号时是否同步对应 CLI 登录态（WorkBuddy → CodeBuddy CLI，Trae CN → Trae CLI） */
  cliSyncEnabled?: boolean;
}

/** 一条换号聊天记录备份（设置页「历史备份」） */
export interface ChatBackupEntry {
  /** workbuddy / qoder */
  provider: string;
  /** 操作 id（`<毫秒时间戳>-<进程号>`） */
  opId: string;
  /** 备份时间（毫秒时间戳；0 = 解析不出来） */
  createdAtMs: number;
  files: number;
  bytes: number;
  /** 顶层内容（main.sqlite / history 等） */
  items: string[];
}

export interface SchedulerConfig {
  enabled: boolean;
  /** 自动同步（积分 / 签到状态 / 账号资料）总开关 */
  syncEnabled: boolean;
  /** 错过时间窗后，软件打开时是否补跑一次；缺省视为开启 */
  catchUpMissedWindow?: boolean;
  agents: Record<string, AgentScheduleConfig>;
}

/** 单个平台的显示开关：隐藏只影响显示，不影响签到与同步 */
export interface AgentVisibility {
  sidebar: boolean;
  home: boolean;
  /** 该平台的蛋是否上启动页封面 */
  launch: boolean;
}

/** 用户没配置过时的默认显示：所有平台在首页、侧栏、启动页封面都显示
 *  （与后端 AgentVisibility::default_for 保持一致）。想收起来可以在「管理平台显示」里关。 */
export function defaultAgentVisibility(_providerId: string): AgentVisibility {
  return {
    sidebar: true,
    home: true,
    launch: true,
  };
}

export function agentVisibilityOf(
  visibility: Record<string, AgentVisibility> | undefined,
  providerId: string
): AgentVisibility {
  return visibility?.[providerId] ?? defaultAgentVisibility(providerId);
}

/** WorkBuddy 实时模型目录里的一条模型 */
export interface FreeModel {
  id: string;
  name: string;
  /** 计费倍率原文（如 "x0.00"） */
  credits: string;
  free: boolean;
}

/** 实时免费模型核对状态（福利提示条用） */
export interface LiveFreeModels {
  models: FreeModel[];
  fetchedAt: number;
  loading: boolean;
  error: string | null;
}

/** 某平台客户端真实内置可用模型 */
export interface ClientModel {
  id: string;
  name: string;
  /** 可选徽标（如 "免费" / "限时免费" / "x0.15" / "x2.0"） */
  tag?: string;
  free: boolean;
  /** 可选上下文窗口简写（如 "1M" / "512K"） */
  context?: string;
}

export interface PlatformModelsResult {
  providerId: string;
  source: string;
  models: ClientModel[];
}

export interface LivePlatformModels {
  source: string;
  models: ClientModel[];
  fetchedAt: number;
  loading: boolean;
  error: string | null;
}

/** 更新源：自动（国内镜像优先、GitHub 兜底）/ 仅国内镜像 / 仅 GitHub */
export type UpdateSource = "auto" | "gitee" | "github";

export interface UpdateConfig {
  autoCheck?: boolean;
  checkIntervalHours?: number;
  /** 更新源；缺省按 auto 处理 */
  source?: UpdateSource;
  skippedVersion?: string;
  lastCheckAt?: number;
  lastRunVersion?: string;
  pendingNotesVersion?: string;
  pendingNotes?: string;
}

export interface UpdateConfigPatch {
  autoCheck?: boolean;
  checkIntervalHours?: number;
  source?: UpdateSource;
  skippedVersion?: string;
  lastCheckAt?: number;
  lastRunVersion?: string;
  pendingNotesVersion?: string;
  pendingNotes?: string;
}

/** 后端 check_update 的返回：与插件 check 的 metadata 同构，可直接 new Update(...) */
export interface UpdateMetadata {
  rid: number;
  currentVersion: string;
  version: string;
  date?: string;
  body?: string;
  rawJson: Record<string, unknown>;
}

export interface OldInstallInfo {
  displayName: string;
  version: string;
  installLocation: string;
  uninstallString: string;
}

export interface InstallInfo {
  version: string;
  exePath: string;
  installDir: string;
  hasUninstaller: boolean;
  installKind: "nsis" | "msi" | "portable" | "macos";
  oldInstalls: OldInstallInfo[];
}

export interface BackupRetentionConfig {
  autoPruneEnabled: boolean;
  keepDays: number;
}

export interface AppConfig {
  scheduler: SchedulerConfig;
  /** WorkBuddy 专属自动化（自动派猫等） */
  workbuddyAutomation?: WorkbuddyAutomationConfig;
  /** 各平台独立的余额低自动切号配置 */
  autoSwitch?: Record<string, AutoSwitchConfig>;
  /** 自动更新设置；缺省按默认值处理 */
  update?: UpdateConfig;
  /** 历史备份自动保留策略（默认开启，只保留最近 30 天） */
  backupRetention?: BackupRetentionConfig;
  /** 每个 agent 当前激活的账号 id */
  activeAccounts: Record<string, string>;
  alertThresholds: Record<string, number>;
  /** 每个 agent 的额度提醒开关（缺省开启） */
  alertEnabled: Record<string, boolean>;
  /** 关闭主窗口时的行为（默认每次询问） */
  closeAction: CloseAction;
  /** 是否开启轻量模式：开启后关闭主窗口优先进入轻量模式 */
  lightweightEnabled?: boolean;
  /** 轻量模式档位（迷你状态窗 / 完全静默） */
  lightweightStyle?: LightweightStyle;
  /** 是否生成自动提醒（签到失败、低额度、到期、可领取） */
  notificationsEnabled: boolean;
  /** 界面自动刷新间隔（秒）；0 = 关闭前台轮询，仅手动刷新 / 后台同步事件更新 */
  uiRefreshSeconds: number;
  /** 每个平台的显示开关（侧栏 / 首页 / 启动页）；没列出的平台按平台默认值 */
  agentVisibility: Record<string, AgentVisibility>;
}

export interface ImportedClientAccount {
  account: Account;
  alreadyAdded: boolean;
}

export interface AuthChallenge {
  sessionId: string;
  authUrl: string;
  /** 发起授权的 provider */
  provider?: string;
  /** 授权码有效期（秒）—— 上游 device code 只有 5 分钟 */
  expiresInSecs?: number;
}

/** 账号导出结果（换电脑迁移） */
export interface ExportOutcome {
  /** 落盘路径 */
  path: string;
  /** 写进文件的账号数（cockpit 格式可能少于池内总数） */
  accounts: number;
  /** 是否口令加密 */
  encrypted: boolean;
  /** native / cockpit */
  format: string;
  warnings: string[];
}

/** 导入预览里的一条账号 */
export interface ImportPreviewEntry {
  provider: string;
  providerName: string;
  label: string;
  /** 换机器后能否直接用（Trae = false） */
  portable: boolean;
  /** 需要在新机器重新授权 */
  requiresReauth: boolean;
  /** 账号池里已存在 */
  exists: boolean;
  note?: string | null;
  /** 凭据里有没有可用令牌 */
  hasToken: boolean;
  /** 令牌到期时间（毫秒），0 = 未知 */
  expiresAtMs: number;
  /** 已过期 */
  expired: boolean;
}

export interface ImportPreview {
  /** native / cockpit / raw */
  format: string;
  encrypted: boolean;
  exportedAt?: string | null;
  entries: ImportPreviewEntry[];
  warnings: string[];
}

/** 轻量模式（迷你状态窗 / 托盘）用的本地摘要 */
export interface LightweightSummary {
  schedulerEnabled: boolean;
  syncEnabled: boolean;
  notificationsEnabled: boolean;
  lightweightStyle: LightweightStyle;
  accountCount: number;
  todayClaimed: number;
  nextPlanMinute?: number | null;
  unreadNotices: number;
}

export interface ImportOutcome {
  imported: number;
  skipped: number;
  /** 只保留身份、需重新授权的账号说明 */
  requiresReauth: string[];
  failed: string[];
  /** 导入前的账号池快照路径 */
  snapshot?: string | null;
  warnings: string[];
}
