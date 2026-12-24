import { useCallback, useEffect, useState } from "react";

export const COVER_RITUAL_STORAGE_KEY = "checkinbox-cover-ritual";
export const COVER_SOUND_STORAGE_KEY = "checkinbox-cover-sound";
export const COVER_UNBOXED_STORAGE_KEY = "checkinbox-cover-unboxed";

export type EggTier = "gold" | "silver" | "bronze";

export interface EggTierMeta {
  tier: EggTier;
  label: string;
  short: string;
  sparkRgb: string;
  ringRgb: string;
  yolkGradId: string;
  glowGradId: string;
  flashGradId: string;
  chipClass: string;
}

export const EGG_TIER_META: Record<EggTier, EggTierMeta> = {
  gold: {
    tier: "gold",
    label: "金蛋",
    short: "金",
    sparkRgb: "255,212,76",
    ringRgb: "245,176,32",
    yolkGradId: "eg-yolk-gold",
    glowGradId: "eg-yolk-glow-gold",
    flashGradId: "eg-flash-gold",
    chipClass: "egg-tier-gold",
  },
  silver: {
    tier: "silver",
    label: "银蛋",
    short: "银",
    sparkRgb: "204,220,242",
    ringRgb: "148,163,184",
    yolkGradId: "eg-yolk-silver",
    glowGradId: "eg-yolk-glow-silver",
    flashGradId: "eg-flash-silver",
    chipClass: "egg-tier-silver",
  },
  bronze: {
    tier: "bronze",
    label: "铜蛋",
    short: "铜",
    sparkRgb: "238,160,96",
    ringRgb: "205,127,50",
    yolkGradId: "eg-yolk-bronze",
    glowGradId: "eg-yolk-glow-bronze",
    flashGradId: "eg-flash-bronze",
    chipClass: "egg-tier-bronze",
  },
};

const ritualListeners = new Set<() => void>();
const soundListeners = new Set<() => void>();
const unboxedListeners = new Set<() => void>();

function readStorage(key: string): string | null {
  try {
    return typeof localStorage !== "undefined" ? localStorage.getItem(key) : null;
  } catch {
    return null;
  }
}

function writeStorage(key: string, value: string): void {
  try {
    if (typeof localStorage !== "undefined") {
      localStorage.setItem(key, value);
    }
  } catch {
    // 忽略无痕模式或受限环境写入失败
  }
}

function removeStorage(key: string): void {
  try {
    if (typeof localStorage !== "undefined") {
      localStorage.removeItem(key);
    }
  } catch {
    // ignore
  }
}

export function getCoverRitualEnabled(): boolean {
  const raw = readStorage(COVER_RITUAL_STORAGE_KEY);
  return raw !== "off";
}

export function setCoverRitualEnabled(enabled: boolean): void {
  writeStorage(COVER_RITUAL_STORAGE_KEY, enabled ? "on" : "off");
  ritualListeners.forEach((fn) => fn());
}

export function useCoverRitual(): [boolean, (enabled: boolean) => void] {
  const [enabled, setEnabled] = useState<boolean>(getCoverRitualEnabled);
  useEffect(() => {
    const sync = () => setEnabled(getCoverRitualEnabled());
    ritualListeners.add(sync);
    sync();
    return () => {
      ritualListeners.delete(sync);
    };
  }, []);
  const update = useCallback((next: boolean) => setCoverRitualEnabled(next), []);
  return [enabled, update];
}

export function getCoverSoundEnabled(): boolean {
  return readStorage(COVER_SOUND_STORAGE_KEY) !== "off";
}

export function setCoverSoundEnabled(enabled: boolean): void {
  writeStorage(COVER_SOUND_STORAGE_KEY, enabled ? "on" : "off");
  soundListeners.forEach((fn) => fn());
}

export function useCoverSound(): [boolean, (enabled: boolean) => void] {
  const [enabled, setEnabled] = useState<boolean>(getCoverSoundEnabled);
  useEffect(() => {
    const sync = () => setEnabled(getCoverSoundEnabled());
    soundListeners.add(sync);
    sync();
    return () => {
      soundListeners.delete(sync);
    };
  }, []);
  const update = useCallback((next: boolean) => setCoverSoundEnabled(next), []);
  return [enabled, update];
}

export function todayDateKey(now: Date = new Date()): string {
  const y = now.getFullYear();
  const m = String(now.getMonth() + 1).padStart(2, "0");
  const d = String(now.getDate()).padStart(2, "0");
  return `${y}-${m}-${d}`;
}

interface StoredUnboxed {
  date: string;
  ids: string[];
}

export function getUnboxedToday(dateKey: string = todayDateKey()): Set<string> {
  const raw = readStorage(COVER_UNBOXED_STORAGE_KEY);
  if (!raw) return new Set();
  try {
    const parsed = JSON.parse(raw) as Partial<StoredUnboxed>;
    if (parsed.date !== dateKey || !Array.isArray(parsed.ids)) {
      return new Set();
    }
    return new Set(parsed.ids.filter((id): id is string => typeof id === "string"));
  } catch {
    return new Set();
  }
}

export function markUnboxedToday(
  ids: string | string[],
  dateKey: string = todayDateKey()
): Set<string> {
  const next = getUnboxedToday(dateKey);
  const list = Array.isArray(ids) ? ids : [ids];
  let changed = false;
  for (const id of list) {
    if (id && !next.has(id)) {
      next.add(id);
      changed = true;
    }
  }
  const payload: StoredUnboxed = { date: dateKey, ids: Array.from(next) };
  writeStorage(COVER_UNBOXED_STORAGE_KEY, JSON.stringify(payload));
  if (changed) {
    unboxedListeners.forEach((fn) => fn());
  }
  return next;
}

export function clearUnboxedToday(): void {
  removeStorage(COVER_UNBOXED_STORAGE_KEY);
  unboxedListeners.forEach((fn) => fn());
}

export function useUnboxedToday(
  dateKey: string = todayDateKey()
): [Set<string>, (ids: string | string[]) => void, () => void] {
  const [unboxed, setUnboxed] = useState<Set<string>>(() => getUnboxedToday(dateKey));
  useEffect(() => {
    const sync = () => setUnboxed(getUnboxedToday(dateKey));
    unboxedListeners.add(sync);
    sync();
    return () => {
      unboxedListeners.delete(sync);
    };
  }, [dateKey]);
  const mark = useCallback(
    (ids: string | string[]) => {
      markUnboxedToday(ids, dateKey);
    },
    [dateKey]
  );
  const clear = useCallback(() => {
    clearUnboxedToday();
  }, []);
  return [unboxed, mark, clear];
}

function hashSeed(input: string): number {
  let h = 2166136261 >>> 0;
  for (let i = 0; i < input.length; i++) {
    h ^= input.charCodeAt(i);
    h = Math.imul(h, 16777619) >>> 0;
  }
  return h;
}

function mulberry32Next(seed: number): number {
  let s = (seed + 0x6d2b79f5) >>> 0;
  let t = Math.imul(s ^ (s >>> 15), 1 | s);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
}

/**
 * 为指定平台与日期确定性地开出「金蛋 / 银蛋 / 铜蛋」盲盒品质。
 * - 默认 salt=0 时，同一天同一平台始终稳定，跨天自动重新随机；
 * - 今日收获积分 >= 400 的蛋略微提升金蛋概率（28% vs 20%）；
 * - 纯视觉「再敲一遍」时可传入递增 salt 获得新鲜开盲盒体验。
 */
export function eggTierOf(
  providerId: string,
  dateKey: string = todayDateKey(),
  todayPoints = 0,
  salt = 0
): EggTier {
  const seed = hashSeed(`${dateKey}::${providerId}::egg-tier-v1::${salt}`);
  const roll = mulberry32Next(seed);
  const goldCutoff = todayPoints >= 400 ? 0.28 : 0.2;
  const silverCutoff = goldCutoff + 0.34;
  if (roll < goldCutoff) return "gold";
  if (roll < silverCutoff) return "silver";
  return "bronze";
}

export function formatTierHaulSummary(tiers: EggTier[]): string {
  if (tiers.length === 0) return "";
  let gold = 0;
  let silver = 0;
  let bronze = 0;
  for (const t of tiers) {
    if (t === "gold") gold++;
    else if (t === "silver") silver++;
    else bronze++;
  }
  const parts: string[] = [];
  if (gold > 0) parts.push(`金蛋 ${gold}`);
  if (silver > 0) parts.push(`银蛋 ${silver}`);
  if (bronze > 0) parts.push(`铜蛋 ${bronze}`);
  return parts.join(" · ");
}
