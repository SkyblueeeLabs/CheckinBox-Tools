import type { AgentGroup } from "./types";
import { fmtCompact, fmtPoints, formatMinute } from "./api";

/**
 * 各平台「福利」画像（平台面板 / 首页共用同一份条目）。
 *
 * 统一标准：
 *   1. 条目按固定顺序：每日签到 → 新用户 → 注册送 → 每月 → 周末活动 → 周期加成；
 *   2. 领取方式固定：每日 = 自动领取 / 手动领取；新用户、注册、每月 = 自动到账；
 *      周末活动 = 手动领取；周期加成跟随签到，不单独标方式；
 *   3. 数量优先取上游（签到状态 / 额度 / 周期面板）；注册 / 每月这类平台规则
 *      只写在 WELFARE_META 里，避免两处各写一份；
 *   4. 免费模型单独一行：面板给完整清单，首页给紧凑提示。
 */

export type WelfareBenefitKind =
  | "daily"
  | "newuser"
  | "signup"
  | "monthly"
  | "certification"
  | "studentMonthly"
  | "weekend"
  | "bonus";
export type BenefitMode = "auto" | "manual" | "credit";

export interface WelfareMeta {
  /** 数量单位（积分 / Credits / Token） */
  unit: string;
  /** 每日签到方式；没有每日签到的平台不填 */
  dailyMode?: "auto" | "manual";
  /** 每日签到的平台说明（开放时间等） */
  dailyNote?: string;
  /** 上游尚未加载时的每日积分兜底数量；不覆盖账号实时档位 */
  dailyAmount?: number;
  /** 领取/生效时段（如手动签到平台的分时段开放说明） */
  timing?: string;
  /** 每日开放领取的小时（UTC+8），仅手动领取平台用于实时提示 */
  openHour?: number;
  /** 注册送积分（平台规则） */
  signup?: number;
  /** 注册积分的有效天数（从发放日起算） */
  signupValidityDays?: number;
  /** 每月固定发放积分（平台规则） */
  monthly?: number;
  /** 需在官方页面完成的其他福利（如学生认证 / 月度学生福利） */
  extraBenefits?: Array<{
    kind: WelfareBenefitKind;
    label: string;
    mode?: BenefitMode;
  }>;
  /** 不属于「每日/注册/每月/加成」四类的平台福利说明 */
  extraNote?: string;
  /** 新用户福利说明（自动到账）；有实时 Start Plan 额度时会补上数量与模型 */
  newUserNote?: string;
  /** 周末限时活动说明（手动领取，如 ZCode 周五晚的 WEEKEND BUILD） */
  weekendNote?: string;
  /** 平台规则有变时的官方说明链接（面板里展示） */
  docs?: { label: string; url: string };
}

/** 各平台福利元数据（不含实时数量；改文案只改这里） */
export const WELFARE_META: Record<string, WelfareMeta> = {
  minimax: { unit: "积分", dailyMode: "auto" },
  qoder: {
    unit: "Credits",
    dailyMode: "auto",
    dailyNote: "10:00 后开放",
    // 2026-11-19 起体验版（免费）用户不再发放每日签到积分
    extraNote: "新注册用户限时领取，付费用户每日可领；体验版（免费）老用户已停发",
    docs: { label: "官方说明", url: "https://docs.qoder.cn/events/100credits" },
  },
  workbuddy: {
    unit: "积分",
    dailyMode: "auto",
    signup: 2000,
    monthly: 500,
    extraNote: "含成长中心 Buddy 派猫旅行（每日 5–10 积分，可在面板顶栏开启自动派猫或一键派猫）",
  },
  zcode: {
    unit: "Token",
    // 新用户 Start Plan：每日 0 点重置（GLM-5.4 300 万 + GLM-5.3-Flash 500 万），自动到账
    newUserNote: "新用户 Start Plan 每日额度（0 点重置，自动到账）",
    // 周末 WEEKEND BUILD：周五晚开放领取的一次性 3 亿 Token，必须在官方客户端领
    weekendNote: "周末 WEEKEND BUILD：周五晚开放领取，一次性 3 亿 Token",
    extraNote: "新用户额度每天 0 点重置、自动到账；周末福利为限时活动，需在 ZCode 官方客户端领取",
  },
  miaoshou: {
    unit: "积分",
    signup: 1000,
    monthly: 200,
    extraNote: "没有每日签到：注册一次性送 1,000，每月自动发 200 额度",
  },
  trae: {
    unit: "积分",
    dailyMode: "auto",
    // 官方《套餐与计费》当前口径：新用户注册一次性赠送 1,000 积分（历史曾为 1,500）
    signup: 1000,
    monthly: 500,
  },
  doubao: {
    unit: "积分",
    dailyMode: "auto",
    dailyAmount: 200,
    extraNote: "支持本机导入与内置登录窗多账号；自动签到为实验功能，由本机 Edge / Chrome 打开官方活动页完成（需安装 Edge 或 Chrome；周一翻倍 400 额度；遇平台风控可能签到失败，少数情况下当天额度无法领取）",
  },
  codearts: {
    unit: "积分",
    dailyMode: "auto",
    dailyNote: "当日有效，逾期作废",
    dailyAmount: 50,
    signup: 300,
    signupValidityDays: 30,
    extraBenefits: [
      {
        kind: "certification",
        label: "学生认证 +4,000 积分 · 90 天有效",
        mode: "manual",
      },
      {
        kind: "studentMonthly",
        label: "学生月度福利 +5,000 积分/月 · 11–12 月可领，可与认证奖励叠加",
        mode: "manual",
      },
    ],
    extraNote: "学生福利需在华为云完成认证并领取，可与新用户注册奖励叠加。支持本机导入与浏览器授权多账号，浏览器授权的账号由工具独立续期",
    docs: {
      label: "官方活动说明",
      url: "https://support.huaweicloud.com/offers-codeartsagent/codeartsagent_offers_0004.html",
    },
  },
  loomy: {
    unit: "积分",
    dailyMode: "auto",
    dailyNote: "当日有效",
    extraNote: "支持本机 Loomy（v1/v2）只读导入、每日积分自动刷新与余额/流水查看；暂不做客户端切号",
    docs: {
      label: "官方积分说明",
      url: "https://loomy.xunfei.cn/docs/user-guide/credits",
    },
  },
  lingxi: {
    unit: "智点",
    dailyMode: "auto",
    dailyAmount: 100,
    extraBenefits: [
      {
        kind: "monthly",
        label: "免费用户每月 +800 智点 · 需在客户端/官网手动领取",
        mode: "manual",
      },
    ],
    extraNote:
      "7 天连续签到：前 6 天每日 100 智点，第 7 天 200 智点；另免费用户每月可手动领取 800 智点；支持本机只读导入（不修改 WPS 主程序目录）与内置登录窗多账号，暂不做客户端切号",
    docs: {
      label: "官方帮助文档",
      url: "https://lingxi.wps.cn/official/docs",
    },
  },
  dumate: {
    unit: "积分",
    dailyMode: "auto",
    dailyNote: "按实领差值记账",
    extraNote: "每日签到领积分（约 500 积分，30 天有效）+ 每日登录赠送（100 积分，当日有效）；余额与客户端可用积分对齐，统计全部未过期活跃积分包（含千帆跨产品共享包）；支持本机桌面端多账号只读导入，暂不做客户端切号。非官方接口，若触发版本闸门会自动降级为仅查额度",
    docs: {
      label: "百度搭子官网",
      url: "https://www.dumate.cn/",
    },
  },
  xiaohuanxiong: {
    unit: "积分",
    dailyMode: "manual",
    dailyAmount: 300,
    extraNote: "免费版每日 300 积分（领取需完成阿里云人机验证，请在客户端或官网手动领取，工具自动监测待领状态与分桶余额）；支持本机导入与内置登录窗多账号，暂不做客户端切号",
    docs: {
      label: "官方定价说明",
      url: "https://www.xiaohuanxiong.com/pricing",
    },
  },
  qwenwork: {
    unit: "积分",
    signup: 300,
    signupValidityDays: 90,
    monthly: 100,
    extraNote: "2026-11-01 起无每日签到：新人送 300 积分（90 天有效），每月 1 号自动发 100 积分；只读消费本机 QwenWorkCN 登录态查询余额与钱包明细，不改动客户端",
    docs: {
      label: "官方权益说明",
      url: "https://help.aliyun.com/zh/qwenwork/personal-benefits",
    },
  },
};

/** 条目类型的固定文案（面板标签 / 首页不重复出现） */
export const WELFARE_KIND_TEXT: Record<WelfareBenefitKind, string> = {
  daily: "每日",
  newuser: "新用户",
  signup: "注册",
  monthly: "每月",
  certification: "认证",
  studentMonthly: "学生月享",
  weekend: "周末",
  bonus: "加成",
};

/** 免费模型核对信息（时效敏感，标注核对月份）。积分/额度福利见 WELFARE_META。 */
export interface FreeModelInfo {
  /** 当前确认免费的模型 */
  models?: string[];
  /** current=有免费模型；none=暂无免费模型 */
  status: "current" | "none";
  /** 清单由实时来源核对（WorkBuddy 模型目录 / Qoder 官方活动文档） */
  live?: boolean;
  note?: string;
  asOf?: string;
}

export const FREE_STATUS_TEXT: Record<FreeModelInfo["status"], string> = {
  current: "有免费模型",
  none: "暂无免费模型",
};

/** 各平台免费模型核对表（改内容只改这里）。积分/额度统一走 WELFARE_META。 */
export const FREE_MODELS: Record<string, FreeModelInfo> = {
  // 实时清单由 fetch_workbuddy_free_models 从模型目录核对；此处为回退标注。
  workbuddy: { status: "current", live: true, asOf: "2026-11-16" },
  miaoshou: {
    status: "current",
    // 模型目录走 SSO + 客户端本地 IPC，工具拿不到实时清单；不写死具体模型，
    // 避免限时免费结束后还继续宣称免费。
    note: "限时免费 · 以官方客户端为准",
    asOf: "2026-11-17",
  },
  zcode: { status: "none", asOf: "2026-11-16" },
  minimax: { status: "none", asOf: "2026-11-16" },
  // 实时清单由 fetch_qoder_free_models 从官方活动文档（events/*-free）核对
  qoder: { status: "current", live: true, asOf: "2026-11-25" },
  // 实时清单由 fetch_trae_free_models 从官方活动文档（llms.txt 的限免活动页）核对
  trae: { status: "current", live: true, asOf: "2026-12-09" },
  doubao: { status: "current", note: "豆包官方模型免费对话 · 额度按账号套餐/活动发放", asOf: "2026-11-26" },
  codearts: { status: "none", asOf: "2026-11-28" },
  loomy: {
    status: "current",
    note: "默认星火 X2.6 等限时免费模型 · 以客户端目录为准",
    asOf: "2026-12-22",
  },
  lingxi: {
    status: "current",
    note: "日常对话免费不限次 · 专家模式消耗智点",
    asOf: "2026-12-22",
  },
  xiaohuanxiong: {
    status: "current",
    note: "每日 300 积分可用商汤日日新标准模型",
    asOf: "2026-12-22",
  },
  qwenwork: {
    status: "none",
    note: "消耗月度/新人积分，无独立免费模型",
    asOf: "2026-12-22",
  },
  dumate: {
    status: "none",
    note: "按轮消耗积分，具体可用模型以客户端为准",
    asOf: "2026-12-23",
  },
};

/** 每日开放领取的实时状态（现在可领 / 未到点）。
 *
 * 只给**需要手动领取**的平台用：自动领取的平台由工具在时间窗内处理，
 * 时间到了不代表还没领，再显示「现在可领」会误报；其余平台返回 null。
 */
export function welfareOpenState(
  providerId: string,
  now: Date = new Date()
): { open: boolean; label: string } | null {
  const meta = WELFARE_META[providerId];
  const hour = meta?.openHour;
  if (hour === undefined || meta?.dailyMode !== "manual") return null;
  const open = now.getHours() >= hour;
  return { open, label: open ? "现在可领" : `${hour}:00 开放` };
}

/** 一条福利：类型 + 文案 + 领取方式 */
export interface WelfareBenefit {
  kind: WelfareBenefitKind;
  /** 主文案（含数量），如「单账号 +100 积分/日」「注册送 2,000 积分」 */
  label: string;
  /** 领取方式；周期加成跟随签到，不单独标 */
  mode?: BenefitMode;
  /** 方式徽标文案：自动领取 / 手动领取 / 自动到账 */
  modeText?: string;
}

export interface WelfareView {
  /** 固定顺序的福利条目 */
  benefits: WelfareBenefit[];
  /** 每日签到的时段 / 开放说明 */
  note: string;
  /** 四类之外、但仍需展示的平台福利说明（如邀请好友） */
  extraNote: string;
  /** 平台规则的官方说明链接（没有就不展示） */
  docs?: { label: string; url: string };
  /** 免费模型的紧凑提示（首页用；没有免费模型的平台为空） */
  freeText: string;
  /** 悬浮完整说明 */
  title: string;
}

/** 计算某个 agent 的福利概览（面板 / 首页共用） */
export function welfareOf(group: AgentGroup): WelfareView {
  const meta: WelfareMeta = WELFARE_META[group.provider.id] ?? {
    unit: "积分",
    dailyMode: group.provider.supportsClaim ? "auto" : "manual",
  };

  const fmt = (n: number) => (meta.unit === "Token" ? fmtCompact(n) : fmtPoints(n));
  const benefits: WelfareBenefit[] = [];
  const parts: string[] = [];
  let note = "";

  // 1) 每日签到
  if (meta.dailyMode) {
    // 时间窗（自动领取的执行区间）与平台说明并列，如「10:00 后开放 · 06:00-08:00」
    const window =
      meta.dailyMode === "auto"
        ? `${formatMinute(group.schedule.startMinute)}-${formatMinute(
            group.schedule.endMinute
          )}`
        : "";
    // 时段说明优先于普通说明
    note = meta.timing ?? [meta.dailyNote, window].filter(Boolean).join(" · ");
    const modeText = meta.dailyMode === "manual" ? "手动领取" : "自动领取";

    // 上游给的周期面板（MiniMax 7 天）：第 4/7 天 1,000、其余 400。
    // 只展示上游数据，不在前端硬编码天数规则。
    const cycle = group.accounts
      .map((a) => a.status?.days)
      .find((days) => days && days.length > 0);
    const cycleBase = cycle?.length ? Math.min(...cycle.map((d) => d.points)) : null;
    const cycleBonus = cycle?.filter((d) => d.points > (cycleBase ?? 0)) ?? [];

    // **单账号**数量：各账号今日积分（ZCode 为每日 Token 额度），0 = 未加载/未开放。
    const amounts = group.accounts.map((a) => {
      if (group.provider.id === "zcode") return a.quota?.totalGranted ?? 0;
      // 有周期面板时按基础档报数（加成单独成条，不把加成说成每天都有）
      const days = a.status?.days;
      if (days && days.length > 0) return Math.min(...days.map((d) => d.points));
      return a.status?.points ?? 0;
    });
    const known = amounts.filter((v) => v > 0);

    let label =
      meta.dailyAmount !== undefined
        ? `单账号 +${fmt(meta.dailyAmount)} ${meta.unit}/日`
        : "单账号每日福利";
    let totalPart = "";
    if (known.length > 0) {
      const min = Math.min(...known);
      const max = Math.max(...known);
      const rangeText = min === max ? fmt(min) : `${fmt(min)}~${fmt(max)}`;
      label = `单账号 +${rangeText} ${meta.unit}/日`;
      const total = known.reduce((s, v) => s + v, 0);
      totalPart =
        amounts.length > 1
          ? ` · ${amounts.length} 个账号${
              known.length < amounts.length
                ? `（已加载 ${known.length}/${amounts.length}）`
                : ""
            }合计 ${fmt(total)} ${meta.unit}`
          : "";
    }

    benefits.push({ kind: "daily", label, mode: meta.dailyMode, modeText });
    parts.push(
      `${known.length > 0 ? label + totalPart : "单账号每日福利数量未知"} · ${modeText}${
        note ? ` · ${note}` : ""
      }`
    );

    // 周期加成（上游面板里的高额天），固定排在每日之后
    if (cycleBonus.length > 0) {
      const bonusLabel = `第 ${cycleBonus.map((d) => d.dayNo).join("/")} 天 +${[
        ...new Set(cycleBonus.map((d) => d.points)),
      ]
        .sort((a, b) => a - b)
        .map(fmt)
        .join("/")}`;
      benefits.push({ kind: "bonus", label: bonusLabel });
      parts.push(bonusLabel);
    }
  }

  // 2) 新用户福利（自动到账；数量与模型优先取实时 Start Plan 额度，别只报一个模型）
  if (meta.newUserNote) {
    const startQuota = group.accounts
      .filter((a) => a.status?.message?.toLowerCase().includes("start plan"))
      .map((a) => a.quota)
      .find((q) => !!q && q.totalGranted > 0);
    let label = meta.newUserNote;
    if (startQuota) {
      const models = [
        ...new Set(
          startQuota.items
            .map((i) => i.packageName?.trim())
            .filter((n): n is string => !!n)
        ),
      ];
      label = `新用户 Start Plan：${fmt(startQuota.totalGranted)} ${meta.unit}/日${
        models.length > 0 ? `（${models.join(" + ")}）` : ""
      }`;
    }
    benefits.push({ kind: "newuser", label, mode: "credit", modeText: "自动到账" });
    parts.push(`${label}（自动到账）`);
  }

  // 3) 注册送（平台规则，自动到账）
  if (meta.signup !== undefined) {
    const validity = meta.signupValidityDays
      ? ` · ${meta.signupValidityDays} 天有效`
      : "";
    const label = `注册送 ${fmt(meta.signup)} ${meta.unit}${validity}`;
    benefits.push({ kind: "signup", label, mode: "credit", modeText: "自动到账" });
    parts.push(`${label}（自动到账）`);
  }

  // 3) 每月（平台规则，自动到账）
  if (meta.monthly !== undefined) {
    const label = `每月 +${fmt(meta.monthly)} ${meta.unit}`;
    benefits.push({ kind: "monthly", label, mode: "credit", modeText: "自动到账" });
    parts.push(`${label}（自动到账）`);
  }

  // 4) 平台补充福利（如 CodeArts 学生认证 / 月度学生福利，需在官方页面领取）
  for (const benefit of meta.extraBenefits ?? []) {
    const mode = benefit.mode ?? "manual";
    const modeText = mode === "auto" ? "自动领取" : mode === "credit" ? "自动到账" : "手动领取";
    benefits.push({ ...benefit, mode, modeText });
    parts.push(`${benefit.label}（${modeText}）`);
  }

  // 5) 周末限时活动（手动领取，如 ZCode 周五晚的 WEEKEND BUILD）
  if (meta.weekendNote) {
    benefits.push({
      kind: "weekend",
      label: meta.weekendNote,
      mode: "manual",
      modeText: "手动领取",
    });
    parts.push(`${meta.weekendNote}（手动领取）`);
  }

  if (!meta.dailyMode) parts.push("无每日签到");

  // 补充说明独立于固定顺序的福利条目。
  const extraNote = meta.extraNote ?? "";
  if (extraNote) parts.push(extraNote);

  // 4) 免费模型（单独一行；首页只给紧凑提示，完整清单在悬浮说明里）
  const free = FREE_MODELS[group.provider.id];
  const freeText = free
    ? free.models?.length
      ? `免费模型 ${free.models.join("、")}`
      : free.live
        ? "免费模型 实时核对"
        : free.note
          ? `免费模型 ${free.note}`
          : ""
    : "";
  const freeSuffix = free
    ? free.models?.length
      ? ` · 免费模型：${free.models.join("、")}`
      : free.live
        ? " · 有免费模型（清单实时核对）"
        : free.note
          ? ` · 免费模型：${free.note}`
          : ` · ${FREE_STATUS_TEXT[free.status]}`
    : "";

  return {
    benefits,
    note,
    extraNote,
    docs: meta.docs,
    freeText,
    title: `${parts.length > 0 ? parts.join(" · ") : "暂无福利"}${freeSuffix}`,
  };
}
