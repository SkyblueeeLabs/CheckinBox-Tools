import { describe, expect, it } from "vitest";
import {
  groupClientModelsByVendor,
  inferModelVendorKey,
  supportsLiveModels,
} from "../models";

describe("models（真实客户端内置模型按供应商分组）", () => {
  it("准确识别各供应商（含 MiMo / Step / Spark / SenseNova / Coze / Seed）", () => {
    expect(inferModelVendorKey("DeepSeek-V4.1-Flash", "DeepSeek V4.1 Flash")).toBe("deepseek");
    expect(inferModelVendorKey("GLM-5.4", "GLM-5.4")).toBe("glm");
    expect(inferModelVendorKey("MiniMax-M4", "MiniMax-M4")).toBe("minimax");
    expect(inferModelVendorKey("Kimi-K3.2-Flash", "Kimi-K3.2-Flash")).toBe("kimi");
    expect(inferModelVendorKey("hy4flash-free", "Hunyuan 4 Flash")).toBe("hunyuan");
    expect(inferModelVendorKey("Hy-Image-3.5-preview", "Hy image 3.5 preview")).toBe("hunyuan");
    expect(inferModelVendorKey("Qwen4-Max", "Qwen4-Max")).toBe("qwen");
    expect(inferModelVendorKey("Seed-2.2-Turbo", "Seed-2.2-Turbo")).toBe("doubao");
    expect(inferModelVendorKey("Coze-2.2-Turbo", "Coze-2.2-Turbo")).toBe("doubao");
    expect(inferModelVendorKey("seed-2-2-preview", "豆包 2.2 Turbo")).toBe("doubao");
    expect(inferModelVendorKey("MiMo-V2.6-Pro", "MiMo-V2.6-Pro")).toBe("mimo");
    expect(inferModelVendorKey("Step-5", "Step-5")).toBe("step");
    expect(inferModelVendorKey("person-step-5", "Step 5")).toBe("step");
    expect(inferModelVendorKey("ling-3.1-flash", "Ling-3.1-Flash")).toBe("bailing");
    expect(inferModelVendorKey("spark-x2.6", "Spark-X2.6 正式版")).toBe("spark");
    expect(inferModelVendorKey("sn-sensenova-6-9-flash", "SenseNova 6.9 Flash")).toBe("sensenova");
    expect(inferModelVendorKey("openpangu-2.1-pro", "OpenPangu-2.1-Pro")).toBe("huawei");
    expect(inferModelVendorKey("claude-sonnet-4", "Claude Sonnet 4")).toBe("anthropic");
    expect(inferModelVendorKey("gpt-5", "GPT-5")).toBe("openai");
    expect(inferModelVendorKey("gemini-2.5-pro", "Gemini 2.5 Pro")).toBe("google");
    expect(inferModelVendorKey("custom-xyz", "Custom")).toBe("other");
  });

  it("按供应商稳定顺序分组并保留免费/倍率/上下文标签", () => {
    const groups = groupClientModelsByVendor([
      { id: "DeepSeek-V4.1-Flash", name: "DeepSeek V4.1 Flash", tag: "x2.0", free: false, context: "1M" },
      { id: "spark-x2.6", name: "Spark-X2.6 正式版", tag: "限时免费", free: true, context: "1M" },
      { id: "GLM-5.3-Flash", name: "GLM 5.3 Flash", tag: "x0.8", free: false },
    ]);
    expect(groups.map((g) => g.vendor)).toEqual(["DeepSeek", "智谱 GLM", "讯飞星火"]);
    expect(groups[2].models[0]).toMatchObject({ name: "Spark-X2.6 正式版", free: true, tag: "限时免费", context: "1M" });
  });

  it("只对已接通真实模型源的平台开启支持模型入口", () => {
    for (const id of [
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
    ]) {
      expect(supportsLiveModels(id)).toBe(true);
    }
  });
});
