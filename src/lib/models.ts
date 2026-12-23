import type { ClientModel } from "./types";

export interface VendorModelGroup {
  vendor: string;
  color: string;
  models: ClientModel[];
}

interface VendorMeta {
  vendor: string;
  color: string;
  order: number;
}

const VENDOR_META: Record<string, VendorMeta> = {
  hunyuan: { vendor: "腾讯混元", color: "#006eff", order: 1 },
  doubao: { vendor: "字节豆包 / Seed", color: "#2563eb", order: 2 },
  qwen: { vendor: "通义千问", color: "#6366f1", order: 3 },
  deepseek: { vendor: "DeepSeek", color: "#3b82f6", order: 4 },
  glm: { vendor: "智谱 GLM", color: "#4f46e5", order: 5 },
  minimax: { vendor: "MiniMax", color: "#ec4899", order: 6 },
  kimi: { vendor: "Kimi", color: "#14b8a6", order: 7 },
  mimo: { vendor: "小米 MiMo", color: "#f97316", order: 8 },
  step: { vendor: "阶跃星辰", color: "#0ea5e9", order: 9 },
  bailing: { vendor: "蚂蚁百灵", color: "#1677ff", order: 10 },
  spark: { vendor: "讯飞星火", color: "#0284c7", order: 11 },
  sensenova: { vendor: "商汤日日新", color: "#7c3aed", order: 12 },
  ernie: { vendor: "百度文心", color: "#2932e1", order: 13 },
  huawei: { vendor: "华为自研", color: "#e11d48", order: 14 },
  longcat: { vendor: "美团 LongCat", color: "#d97706", order: 15 },
  anthropic: { vendor: "Anthropic", color: "#c2410c", order: 16 },
  openai: { vendor: "OpenAI", color: "#10a37f", order: 17 },
  google: { vendor: "Google", color: "#4285f4", order: 18 },
  other: { vendor: "其他", color: "#64748b", order: 99 },
};

/** 当前后端已接通「真实客户端内置模型」实时源的平台（其余平台待接通后再展示，不编静态表）。 */
export const LIVE_MODEL_PROVIDERS = new Set<string>([
  "workbuddy",
  "minimax",
  "loomy",
  "xiaohuanxiong",
  "trae",
  "zcode",
  "qwenwork",
  "doubao",
  "codearts",
  "lingxi",
  "qoder",
  "miaoshou",
]);

export function supportsLiveModels(providerId: string): boolean {
  return LIVE_MODEL_PROVIDERS.has(providerId);
}

/** 按模型 ID / 名称归类到对应供应商。 */
export function inferModelVendorKey(id: string, name: string): keyof typeof VENDOR_META {
  const s = `${id} ${name}`.toLowerCase();
  if (s.includes("deepseek") || s.includes("ds-")) return "deepseek";
  if (s.includes("glm") || s.includes("chatglm") || s.includes("zhipu")) return "glm";
  if (s.includes("minimax") || s.includes("abab")) return "minimax";
  if (s.includes("kimi") || s.includes("moonshot")) return "kimi";
  if (s.includes("qwen") || s.includes("qwq") || s.includes("通义")) return "qwen";
  if (
    s.includes("hunyuan") ||
    s.includes("hy4") ||
    s.includes("hy-image") ||
    s.includes("hy image") ||
    s.includes("混元")
  ) {
    return "hunyuan";
  }
  if (s.includes("doubao") || s.includes("seed") || s.includes("coze") || s.includes("豆包")) {
    return "doubao";
  }
  if (s.includes("mimo")) return "mimo";
  if (/\bstep[-\s]?\d/.test(s) || s.includes("step-") || s.includes("stepfun")) return "step";
  if (s.startsWith("ling-") || s.includes(" ling-") || s.includes("bailing")) return "bailing";
  if (s.includes("spark") || s.includes("星火")) return "spark";
  if (s.includes("sensenova") || s.includes("日日新")) return "sensenova";
  if (s.includes("ernie") || s.includes("文心")) return "ernie";
  if (s.includes("pangu") || s.includes("盘古")) return "huawei";
  if (s.includes("longcat")) return "longcat";
  if (s.includes("claude") || s.includes("anthropic")) return "anthropic";
  if (s.includes("gpt") || s.includes("openai") || /\bo[134](-|\b)/.test(s)) return "openai";
  if (s.includes("gemini") || s.includes("google")) return "google";
  return "other";
}

/** 将后端实时读出的客户端内置模型按供应商分组排序。 */
export function groupClientModelsByVendor(models: ClientModel[]): VendorModelGroup[] {
  const map = new Map<keyof typeof VENDOR_META, ClientModel[]>();
  for (const m of models) {
    const key = inferModelVendorKey(m.id, m.name);
    const list = map.get(key) ?? [];
    list.push(m);
    map.set(key, list);
  }
  return [...map.entries()]
    .sort(([a], [b]) => VENDOR_META[a].order - VENDOR_META[b].order)
    .map(([key, items]) => {
      const meta = VENDOR_META[key];
      return { vendor: meta.vendor, color: meta.color, models: items };
    });
}
