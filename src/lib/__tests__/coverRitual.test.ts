import { beforeEach, describe, expect, it } from "vitest";
import {
  clearUnboxedToday,
  eggTierOf,
  formatTierHaulSummary,
  getCoverRitualEnabled,
  getCoverSoundEnabled,
  getUnboxedToday,
  markUnboxedToday,
  setCoverRitualEnabled,
  setCoverSoundEnabled,
  todayDateKey,
  type EggTier,
} from "../coverRitual";

describe("coverRitual（每日敲蛋仪式与金银铜蛋）", () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it("敲蛋仪式默认开启，开关持久化生效", () => {
    expect(getCoverRitualEnabled()).toBe(true);
    setCoverRitualEnabled(false);
    expect(getCoverRitualEnabled()).toBe(false);
    setCoverRitualEnabled(true);
    expect(getCoverRitualEnabled()).toBe(true);
  });

  it("敲蛋音效默认开启，开关持久化生效", () => {
    expect(getCoverSoundEnabled()).toBe(true);
    setCoverSoundEnabled(false);
    expect(getCoverSoundEnabled()).toBe(false);
    setCoverSoundEnabled(true);
    expect(getCoverSoundEnabled()).toBe(true);
  });

  it("每日已敲记录按本地日期隔离，跨天自动清空", () => {
    const day1 = "2026-12-23";
    const day2 = "2026-12-24";
    expect(getUnboxedToday(day1).size).toBe(0);

    markUnboxedToday("workbuddy", day1);
    markUnboxedToday(["minimax", "trae"], day1);
    expect(Array.from(getUnboxedToday(day1)).sort()).toEqual(["minimax", "trae", "workbuddy"]);

    // 换一天后视为未敲
    expect(getUnboxedToday(day2).size).toBe(0);

    clearUnboxedToday();
    expect(getUnboxedToday(day1).size).toBe(0);
  });

  it("todayDateKey 返回 YYYY-MM-DD 格式", () => {
    expect(todayDateKey(new Date(2026, 0, 5))).toBe("2026-01-05");
    expect(todayDateKey(new Date(2026, 11, 23))).toBe("2026-12-23");
  });

  it("eggTierOf 在同一天确定性一致，且能分布出金/银/铜三种品质", () => {
    const t1 = eggTierOf("workbuddy", "2026-12-23", 400);
    const t2 = eggTierOf("workbuddy", "2026-12-23", 400);
    expect(t1).toBe(t2);

    const seen = new Set<EggTier>();
    for (let i = 0; i < 60; i++) {
      seen.add(eggTierOf(`provider-${i}`, "2026-12-23", 100));
    }
    expect(seen.has("gold")).toBe(true);
    expect(seen.has("silver")).toBe(true);
    expect(seen.has("bronze")).toBe(true);
  });

  it("formatTierHaulSummary 按金/银/铜顺序跳过零项", () => {
    expect(formatTierHaulSummary([])).toBe("");
    expect(formatTierHaulSummary(["gold", "bronze", "gold", "silver"])).toBe(
      "金蛋 2 · 银蛋 1 · 铜蛋 1"
    );
    expect(formatTierHaulSummary(["silver", "silver"])).toBe("银蛋 2");
  });
});
