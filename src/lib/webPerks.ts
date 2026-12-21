export interface WebPerkHighlight {
  label: string;
  value: string;
}

export interface WebPerk {
  id: string;
  name: string;
  /** 卡片图标里的短字符 */
  mark: string;
  tag: string;
  /** 平台归属 / 运营方 */
  owner: string;
  description: string;
  highlights: WebPerkHighlight[];
  models: string[];
  url: string;
  accent: string;
}

/**
 * 网页福利 / 免费 API 入口（纯静态推广链接，不接账号和额度接口）。
 * 信息整理自公开页面，活动规则可能调整，以官网为准；新增或修改只改这里。
 */
export const WEB_PERKS: WebPerk[] = [
  {
    id: "ant-maas",
    name: "蚂蚁 MaaS",
    mark: "蚂",
    tag: "免费 API",
    owner: "蚂蚁数科（蚂蚁集团旗下）",
    description:
      "蚂蚁数科大模型服务平台，统一 API 接入 DeepSeek、Qwen、Kimi、GLM、MiniMax、百灵 Ling 等主流模型，覆盖文本、图像、视频与向量检索等场景。",
    highlights: [
      { label: "注册福利", value: "新用户注册送 1,000 Credits" },
      {
        label: "邀请福利",
        value: "填写邀请码 / 邀请好友最高再得 2,000 Credits（有效期 1 个月，合计最高 3,000）",
      },
      { label: "免费计划", value: "免费 Token Plan：100 次 Prompt / 5 小时，每周上限 1,000 次" },
    ],
    models: ["DeepSeek", "Qwen", "Kimi", "GLM", "MiniMax", "百灵 Ling"],
    url: "https://maas.antdigital.com/",
    accent: "#1677ff",
  },
  {
    id: "amd-token-factory",
    name: "AMD Token Factory",
    mark: "A",
    tag: "免费 API",
    owner: "AMD Radeon Cloud（AMD 开发者云中国站）",
    description:
      "AMD 面向开发者提供的免费模型 API 入口，兼容 OpenAI 接口，可直接接入常见客户端或 Agent 工具，每日提供免费调用额度。",
    highlights: [
      {
        label: "免费额度",
        value: "每日免费 API 额度，按 pts 限额，北京时间 0 点重置（具体额度以官网为准）",
      },
      { label: "接入方式", value: "OpenAI 兼容接口，API Key 以 rc- 开头" },
      { label: "注册方式", value: "支持手机号 / 邮箱 / GitHub / CSDN / 魔搭登录，部分新账号需审核" },
    ],
    models: ["DeepSeek-V4-Flash", "Qwen3.8", "GLM-5.3", "等 15+ 模型"],
    url: "https://developer.amd.com.cn/radeon/tokenfactory",
    accent: "#e2231a",
  },
];
