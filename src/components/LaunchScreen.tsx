import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { agentVisibilityOf, type AgentGroup, type AgentVisibility, type Overview } from "../lib/types";
import { buildGroups, checkinProgress } from "../lib/groups";
import { fmtPoints } from "../lib/api";
import { agentIcon, iconNeedsPad } from "../lib/agentIcons";
import { prefersReducedMotionNow, useMotion, useTheme, type ResolvedTheme } from "../lib/theme";
import {
  EGG_TIER_META,
  eggTierOf,
  formatTierHaulSummary,
  todayDateKey,
  useCoverRitual,
  useUnboxedToday,
  type EggTier,
} from "../lib/coverRitual";
import { playEggCrack, playEggTap } from "../lib/coverSound";
import { useCountUp } from "../lib/useCountUp";

interface Props {
  overview: Overview | null;
  loadError: string | null;
  busy: boolean;
  /** 每个平台的显示开关；launch=false 的平台蛋不上封面 */
  visibility: Record<string, AgentVisibility>;
  onClaimAll: () => void;
  onClaimProvider: (providerId: string) => void;
  onOpenProvider: (providerId: string) => void;
  onEnter: () => void;
  onRetry: () => void;
  /** 提供时为「随时看一眼」浮层模式：Esc / 返回 回到原页面 */
  onBack?: () => void;
  /** 可选覆盖（单测或外部场景控制），省略时读取设置页的「启动页敲蛋仪式」开关 */
  ritualEnabled?: boolean;
}

type BaseEggState = "done" | "ready" | "manual" | "wait" | "none" | "empty" | "error";
type EggState = "loading" | "unbox" | "emptyShell" | BaseEggState;

const SVG_NS = "http://www.w3.org/2000/svg";
const TAU = Math.PI * 2;
const CHARGE_MS = 620;
const EGG = { cx: 60, cy: 86, a: 31, b: 45, k: 0.12, crackY: 72, ryC: 7.2 };
const CUP = { cy: 116, rx: 40, ry: 12.5 };
const HAMMER = { px: -1.2, py: 42.2, hit: 30, cx: 35, cy: 63, scale: 1.3, taps: [172, 352], out: 200 };
const DIGITS = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];

const TITLE_PARTS: Array<{ text: string; highlight?: boolean }> = [
  { text: "今日的" },
  { text: "赛博鸡蛋", highlight: true },
  { text: "，领了嘛？" },
];

const clamp = (v: number, a = 0, b = 1) => Math.min(b, Math.max(a, v));
const smooth = (a: number, b: number, x: number) => {
  const t = clamp((x - a) / (b - a));
  return t * t * (3 - 2 * t);
};
const easeInOutCubic = (t: number) =>
  t < 0.5 ? 4 * t * t * t : 1 - Math.pow(-2 * t + 2, 3) / 2;
const f1 = (n: number) => Math.round(n * 100) / 100;

function eggHalfWidth(y: number): number {
  const c = (EGG.cy - y) / EGG.b;
  if (Math.abs(c) >= 1) return 0;
  return EGG.a * Math.sqrt(1 - c * c) * (1 - EGG.k * c);
}

/** 确定性伪随机，保证蛋壳细斑与浮尘初始位置稳定不闪烁 */
function mulberry32(seed: number): () => number {
  let s = seed;
  return () => {
    s += 0x6d2b79f5;
    let t = Math.imul(s ^ (s >>> 15), s | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

interface EggGeometry {
  eggD: string;
  capClip: string;
  bottomClip: string;
  innerD: string;
  crackD: string;
  cupFront: string;
}

const EGG_GEOM: EggGeometry = (() => {
  const pts: Array<[number, number]> = [];
  for (let i = 0; i < 144; i++) {
    const t = (i / 144) * TAU;
    pts.push([
      EGG.cx + EGG.a * Math.sin(t) * (1 - EGG.k * Math.cos(t)),
      EGG.cy - EGG.b * Math.cos(t),
    ]);
  }
  const eggD = "M" + pts.map((p) => `${f1(p[0])} ${f1(p[1])}`).join(" L") + " Z";

  const hw = eggHalfWidth(EGG.crackY);
  const jit = [2.6, -2.0, 3.0, -2.4, 1.8, -2.9, 2.4, -1.8, 2.9, -2.2, 2.0, -2.7, 2.3, -2.1, 2.7, -1.9];
  const xL = EGG.cx - hw - 4;
  const xR = EGG.cx + hw + 4;
  const step = 4.4;
  const front: Array<[number, number]> = [];
  const back: Array<[number, number]> = [];
  const ell = (x: number) => {
    const u = (x - EGG.cx) / hw;
    return Math.sqrt(Math.max(0, 1 - u * u));
  };
  let k = 0;
  for (let x = xL; x <= xR + 0.01; x += step / 2, k++) {
    const isVertex = k % 2 === 0;
    const vi = Math.floor(k / 2);
    const off = isVertex
      ? jit[vi % jit.length]
      : (jit[vi % jit.length] + jit[(vi + 1) % jit.length]) / 2;
    front.push([x, EGG.crackY + EGG.ryC * ell(x) + off]);
    back.push([x, EGG.crackY - EGG.ryC * ell(x) + off * 0.55]);
  }
  const P = (arr: Array<[number, number]>) =>
    arr.map((p) => `${f1(p[0])} ${f1(p[1])}`).join(" L");
  const fr = front.slice().reverse();
  const capClip = `M-20 -60 H140 V${f1(fr[0][1])} L${P(fr)} L-20 ${f1(front[0][1])} Z`;
  const bottomClip = `M-20 ${f1(front[0][1])} L${P(front)} L140 ${f1(front[front.length - 1][1])} V170 H-20 Z`;
  const innerD = `M${P(back)} L${P(fr)} Z`;
  const crackD = `M${P(front)}`;
  const cupFront = `M-30 -80 H150 V${CUP.cy} H${EGG.cx + CUP.rx} A${CUP.rx} ${CUP.ry} 0 0 1 ${EGG.cx - CUP.rx} ${CUP.cy} H-30 Z`;
  return { eggD, capClip, bottomClip, innerD, crackD, cupFront };
})();

/** 离屏 Canvas 2x 预渲染真实蛋壳材质（按浅/深色各缓存 1 张，避免实时 SVG feTurbulence 掉帧） */
const eggBitmapCache: Partial<Record<ResolvedTheme, string>> = {};

let canvas2dAvailable: boolean | null = null;

function safeGet2dContext(cv: HTMLCanvasElement | null): CanvasRenderingContext2D | null {
  if (!cv || canvas2dAvailable === false) return null;
  if (typeof navigator !== "undefined" && /jsdom/i.test(navigator.userAgent)) {
    canvas2dAvailable = false;
    return null;
  }
  try {
    const ctx = cv.getContext("2d");
    if (!ctx) canvas2dAvailable = false;
    else canvas2dAvailable = true;
    return ctx;
  } catch {
    canvas2dAvailable = false;
    return null;
  }
}

function getEggShellBitmap(theme: ResolvedTheme): string | null {
  if (eggBitmapCache[theme]) return eggBitmapCache[theme]!;
  if (typeof document === "undefined") return null;
  try {
    const scale = 2;
    const W = 120;
    const H = 150;
    const cv = document.createElement("canvas");
    cv.width = W * scale;
    cv.height = H * scale;
    const ctx = safeGet2dContext(cv);
    if (!ctx) return null;
    ctx.scale(scale, scale);

    const isDark = theme === "dark";
    const pal = isDark
      ? {
          hi: "#f6ecdd",
          mid: "#d8c2a5",
          lo: "#826b50",
          shade: "rgba(31,19,7,0.46)",
          ao: "rgba(0,0,0,0.64)",
          rim: "rgba(255,226,187,0.32)",
          speck: "rgba(78,50,25,",
        }
      : {
          hi: "#fffefa",
          mid: "#f5ecdf",
          lo: "#d5bfa1",
          shade: "rgba(116,82,45,0.20)",
          ao: "rgba(79,55,29,0.42)",
          rim: "rgba(255,255,255,0.82)",
          speck: "rgba(112,79,48,",
        };

    ctx.save();
    ctx.beginPath();
    for (let i = 0; i <= 144; i++) {
      const t = (i / 144) * TAU;
      const x = EGG.cx + EGG.a * Math.sin(t) * (1 - EGG.k * Math.cos(t));
      const y = EGG.cy - EGG.b * Math.cos(t);
      if (i === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    }
    ctx.closePath();
    ctx.clip();

    const gBase = ctx.createRadialGradient(EGG.cx - 10, EGG.cy - 20, 4, EGG.cx - 2, EGG.cy - 4, 62);
    gBase.addColorStop(0, pal.hi);
    gBase.addColorStop(0.52, pal.mid);
    gBase.addColorStop(1, pal.lo);
    ctx.fillStyle = gBase;
    ctx.fillRect(0, 0, W, H);

    const rand = mulberry32(42);
    for (let i = 0; i < 12; i++) {
      const mx = 30 + rand() * 60;
      const my = 42 + rand() * 88;
      const mr = 8 + rand() * 16;
      const mg = ctx.createRadialGradient(mx, my, 0, mx, my, mr);
      mg.addColorStop(0, `${pal.speck}${(0.022 + rand() * 0.026).toFixed(3)})`);
      mg.addColorStop(1, `${pal.speck}0)`);
      ctx.fillStyle = mg;
      ctx.beginPath();
      ctx.arc(mx, my, mr, 0, TAU);
      ctx.fill();
    }
    for (let i = 0; i < 72; i++) {
      const sx = 28 + rand() * 64;
      const sy = 42 + rand() * 88;
      const sr = 0.3 + rand() * 0.58;
      ctx.fillStyle = `${pal.speck}${(0.045 + rand() * 0.105).toFixed(3)})`;
      ctx.beginPath();
      ctx.arc(sx, sy, sr, 0, TAU);
      ctx.fill();
    }

    const gShade = ctx.createRadialGradient(EGG.cx + 19, EGG.cy + 18, 4, EGG.cx + 19, EGG.cy + 18, 48);
    gShade.addColorStop(0, pal.shade);
    gShade.addColorStop(1, "rgba(0,0,0,0)");
    ctx.fillStyle = gShade;
    ctx.fillRect(0, 0, W, H);

    const gAo = ctx.createLinearGradient(0, 41, 0, 132);
    gAo.addColorStop(0.62, "rgba(0,0,0,0)");
    gAo.addColorStop(1, pal.ao);
    ctx.fillStyle = gAo;
    ctx.fillRect(0, 0, W, H);

    const gBounce = ctx.createRadialGradient(80, 111, 1, 80, 111, 31);
    gBounce.addColorStop(0, isDark ? "rgba(255,209,151,0.17)" : "rgba(255,255,255,0.28)");
    gBounce.addColorStop(1, "rgba(255,255,255,0)");
    ctx.fillStyle = gBounce;
    ctx.fillRect(0, 0, W, H);

    ctx.beginPath();
    for (let i = 0; i <= 144; i++) {
      const t = (i / 144) * TAU;
      const x = EGG.cx + EGG.a * Math.sin(t) * (1 - EGG.k * Math.cos(t));
      const y = EGG.cy - EGG.b * Math.cos(t);
      if (i === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    }
    ctx.closePath();
    ctx.strokeStyle = pal.rim;
    ctx.lineWidth = 3.2;
    ctx.stroke();

    ctx.save();
    ctx.translate(47, 62);
    ctx.rotate((-20 * Math.PI) / 180);
    const gSpec1 = ctx.createRadialGradient(0, 0, 0, 0, 0, 17);
    gSpec1.addColorStop(0, "rgba(255,255,255,0.48)");
    gSpec1.addColorStop(1, "rgba(255,255,255,0)");
    ctx.fillStyle = gSpec1;
    ctx.scale(0.65, 1);
    ctx.beginPath();
    ctx.arc(0, 0, 17, 0, TAU);
    ctx.fill();
    ctx.restore();

    ctx.save();
    ctx.translate(46.5, 57);
    ctx.rotate((-20 * Math.PI) / 180);
    const gSpec2 = ctx.createRadialGradient(0, 0, 0, 0, 0, 6);
    gSpec2.addColorStop(0, "rgba(255,255,255,0.82)");
    gSpec2.addColorStop(1, "rgba(255,255,255,0)");
    ctx.fillStyle = gSpec2;
    ctx.scale(0.55, 1);
    ctx.beginPath();
    ctx.arc(0, 0, 6, 0, TAU);
    ctx.fill();
    ctx.restore();

    ctx.restore();
    const url = cv.toDataURL("image/png");
    eggBitmapCache[theme] = url;
    return url;
  } catch {
    return null;
  }
}

function makeSprite(rgb: string): HTMLCanvasElement | null {
  if (typeof document === "undefined") return null;
  const s = document.createElement("canvas");
  s.width = 64;
  s.height = 64;
  const c = safeGet2dContext(s);
  if (!c) return null;
  const g = c.createRadialGradient(32, 32, 0, 32, 32, 32);
  g.addColorStop(0, `rgba(${rgb},1)`);
  g.addColorStop(0.35, `rgba(${rgb},0.45)`);
  g.addColorStop(1, `rgba(${rgb},0)`);
  c.fillStyle = g;
  c.fillRect(0, 0, 64, 64);
  return s;
}

function createHammerNodes(): { hammer: SVGGElement; star: SVGGElement } {
  const hammer = document.createElementNS(SVG_NS, "g");
  hammer.setAttribute("class", "hammer");
  hammer.setAttribute("opacity", "0");
  hammer.innerHTML =
    '<g transform="translate(1.1 1.7)" opacity=".16" fill="#000"><rect x="-1.5" y="-1.7" width="23" height="3.4" rx="1.7"/><rect x="19" y="-8" width="10" height="16" rx="2.6"/></g>' +
    '<rect class="hammer-handle" x="-1.5" y="-1.7" width="23" height="3.4" rx="1.7"/>' +
    '<rect class="hammer-head" x="19" y="-8" width="10" height="16" rx="2.6"/>' +
    '<rect class="hammer-band" x="20.3" y="-8" width="1.4" height="16"/>' +
    '<rect class="hammer-band" x="26.3" y="-8" width="1.4" height="16"/>';

  const star = document.createElementNS(SVG_NS, "g");
  star.setAttribute("class", "tap-star");
  star.setAttribute("opacity", "0");
  star.innerHTML =
    '<path d="M-2.8 -1.6 L-6.5 -3.75 M-3.2 .45 L-7.4 1 M-1.2 -3 L-2.8 -7 M-2.2 2.3 L-5.2 5.4 M.9 -3.1 L2.1 -7.2"/>';

  return { hammer, star };
}

/** 每日福利获取方式；缺省按 supportsClaim 兜底（老数据 / 测试桩） */
function claimModeOf(group: AgentGroup) {
  return group.provider.claimMode ?? (group.provider.supportsClaim ? "auto" : "manual");
}

function baseStateOf(g: AgentGroup): BaseEggState {
  if (g.accounts.length === 0) return "empty";
  if (g.accounts.every((a) => !!a.error)) return "error";
  // 真的领到了优先显示已领蛋；只有未领到时才按「无每日福利」分区显示空壳候选
  if (claimModeOf(g) === "none" && g.claimedToday === 0) return "none";
  if (g.claimableCount > 0) return g.provider.supportsClaim ? "ready" : "manual";
  if (g.claimedToday > 0) return "done";
  return "wait";
}

function groupTodayPoints(g: AgentGroup): number {
  let sum = 0;
  for (const a of g.accounts) {
    if (a.status?.state === "claimed" && a.status.points > 0) {
      sum += a.status.points;
    }
  }
  return sum;
}

function coverDateLabel(): string {
  const d = new Date();
  const wk = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"][d.getDay()];
  return `${String(d.getMonth() + 1).padStart(2, "0")}/${String(d.getDate()).padStart(2, "0")} ${wk}`;
}

/** 超过 6 个平台时均匀分成多排（13 个 → 7 + 6），保证零叠压、无需滚动条 */
function splitTrayRows<T>(items: T[]): T[][] {
  const n = items.length;
  if (n === 0) return [];
  const rowCount = n <= 6 ? 1 : Math.ceil(n / 8);
  const perRow = Math.ceil(n / rowCount);
  const rows: T[][] = [];
  for (let r = 0; r < rowCount; r++) {
    rows.push(items.slice(r * perRow, (r + 1) * perRow));
  }
  return rows;
}

/** 共享 SVG 定义（蛋壳贴图 + 金/银/铜三色蛋黄 + 动态光照 + 裂纹与裁剪路径） */
function EggSharedDefs({ shellUrl }: { shellUrl: string | null }) {
  return (
    <svg className="eg-defs" aria-hidden="true" focusable="false">
      <defs>
        <radialGradient id="eg-fallback-base" cx="0.36" cy="0.3" r="0.78">
          <stop offset="0" style={{ stopColor: "var(--egg-hi)" }} />
          <stop offset="0.52" style={{ stopColor: "var(--egg-mid)" }} />
          <stop offset="1" style={{ stopColor: "var(--egg-lo)" }} />
        </radialGradient>
        <linearGradient id="eg-inner" x1="0.18" y1="0" x2="0.82" y2="1">
          <stop offset="0" style={{ stopColor: "var(--egg-inner-a)" }} />
          <stop offset="0.42" style={{ stopColor: "var(--egg-mid)" }} />
          <stop offset="0.78" style={{ stopColor: "var(--egg-inner-b)" }} />
          <stop offset="1" style={{ stopColor: "var(--egg-inner-c)" }} />
        </linearGradient>
        <linearGradient id="eg-inner-hollow" x1="0.18" y1="0" x2="0.82" y2="1">
          <stop offset="0" style={{ stopColor: "var(--hollow-inner-a)" }} />
          <stop offset="0.56" style={{ stopColor: "var(--hollow-inner-a)" }} />
          <stop offset="1" style={{ stopColor: "var(--hollow-inner-b)" }} />
        </linearGradient>

        {/* 默认 / 金蛋 / 银蛋 / 铜蛋：多段金属反射带 + 柔光箱高光 */}
        <radialGradient id="eg-yolk" cx="0.36" cy="0.28" r="0.76">
          <stop offset="0" style={{ stopColor: "var(--yolk-a)" }} />
          <stop offset="0.48" style={{ stopColor: "var(--yolk-b)" }} />
          <stop offset="0.78" style={{ stopColor: "var(--yolk-b)" }} />
          <stop offset="1" style={{ stopColor: "var(--yolk-c)" }} />
        </radialGradient>
        <radialGradient id="eg-yolk-gold" cx="0.32" cy="0.24" r="0.82">
          <stop offset="0" stopColor="#fffdf0" />
          <stop offset="0.16" stopColor="#fff0ad" />
          <stop offset="0.38" stopColor="#f6c94f" />
          <stop offset="0.58" stopColor="#dda022" />
          <stop offset="0.76" stopColor="#f0bd45" />
          <stop offset="0.9" stopColor="#b9740b" />
          <stop offset="1" stopColor="#6f3d06" />
        </radialGradient>
        <radialGradient id="eg-yolk-silver" cx="0.32" cy="0.24" r="0.82">
          <stop offset="0" stopColor="#ffffff" />
          <stop offset="0.18" stopColor="#f4f7fa" />
          <stop offset="0.4" stopColor="#cdd7e1" />
          <stop offset="0.58" stopColor="#8d9dad" />
          <stop offset="0.74" stopColor="#d9e2e9" />
          <stop offset="0.9" stopColor="#7b8a9a" />
          <stop offset="1" stopColor="#465361" />
        </radialGradient>
        <radialGradient id="eg-yolk-bronze" cx="0.32" cy="0.24" r="0.82">
          <stop offset="0" stopColor="#fff4e4" />
          <stop offset="0.18" stopColor="#f4c48f" />
          <stop offset="0.4" stopColor="#d28a4c" />
          <stop offset="0.58" stopColor="#a95827" />
          <stop offset="0.75" stopColor="#d8975c" />
          <stop offset="0.9" stopColor="#894018" />
          <stop offset="1" stopColor="#4e260f" />
        </radialGradient>
        <radialGradient id="eg-yolk-spec" cx="0.5" cy="0.5" r="0.5">
          <stop offset="0" stopColor="#fff" stopOpacity="0.92" />
          <stop offset="0.38" stopColor="#fff" stopOpacity="0.38" />
          <stop offset="1" stopColor="#fff" stopOpacity="0" />
        </radialGradient>
        <linearGradient id="eg-yolk-band" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor="#fff" stopOpacity="0" />
          <stop offset="0.46" stopColor="#fff" stopOpacity="0.3" />
          <stop offset="0.62" stopColor="#fff" stopOpacity="0.08" />
          <stop offset="1" stopColor="#fff" stopOpacity="0" />
        </linearGradient>

        <linearGradient id="eg-cup" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" style={{ stopColor: "var(--cup-a)" }} />
          <stop offset="0.58" style={{ stopColor: "var(--cup-a)" }} />
          <stop offset="1" style={{ stopColor: "var(--cup-b)" }} />
        </linearGradient>
        <radialGradient id="eg-cup-well" cx="0.48" cy="0.18" r="0.86">
          <stop offset="0" style={{ stopColor: "var(--cup-well-a)" }} />
          <stop offset="0.56" style={{ stopColor: "var(--cup-well-b)" }} />
          <stop offset="1" style={{ stopColor: "var(--cup-well-c)" }} />
        </radialGradient>
        <linearGradient id="eg-cup-lip" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0" style={{ stopColor: "var(--cup-rim)" }} />
          <stop offset="0.42" style={{ stopColor: "var(--cup-a)" }} />
          <stop offset="0.72" style={{ stopColor: "var(--cup-rim)" }} />
          <stop offset="1" style={{ stopColor: "var(--cup-back)" }} />
        </linearGradient>
        <radialGradient id="eg-lamp" cx="0.5" cy="0.55" r="0.5">
          <stop offset="0" stopColor="#ffc56b" stopOpacity="0.75" />
          <stop offset="1" stopColor="#ffc56b" stopOpacity="0" />
        </radialGradient>
        <radialGradient id="eg-lamp-err" cx="0.5" cy="0.55" r="0.5">
          <stop offset="0" stopColor="#ef4444" stopOpacity="0.55" />
          <stop offset="1" stopColor="#ef4444" stopOpacity="0" />
        </radialGradient>
        <radialGradient id="eg-lamp-cool" cx="0.5" cy="0.55" r="0.5">
          <stop offset="0" stopColor="#60a5fa" stopOpacity="0.45" />
          <stop offset="1" stopColor="#60a5fa" stopOpacity="0" />
        </radialGradient>
        <radialGradient id="eg-bloom" cx="0.5" cy="0.5" r="0.5">
          <stop offset="0" stopColor="#ffbf5e" stopOpacity="0.5" />
          <stop offset="0.55" stopColor="#ffbf5e" stopOpacity="0.14" />
          <stop offset="1" stopColor="#ffbf5e" stopOpacity="0" />
        </radialGradient>

        {/* 三色破壳闪光 + 蛋黄微光 */}
        <radialGradient id="eg-flash-gold" cx="0.5" cy="0.5" r="0.5">
          <stop offset="0" stopColor="#fff8d6" stopOpacity="0.68" />
          <stop offset="0.5" stopColor="#ffd25a" stopOpacity="0.26" />
          <stop offset="1" stopColor="#ffd25a" stopOpacity="0" />
        </radialGradient>
        <radialGradient id="eg-flash-silver" cx="0.5" cy="0.5" r="0.5">
          <stop offset="0" stopColor="#ffffff" stopOpacity="0.62" />
          <stop offset="0.5" stopColor="#cbd5e1" stopOpacity="0.24" />
          <stop offset="1" stopColor="#cbd5e1" stopOpacity="0" />
        </radialGradient>
        <radialGradient id="eg-flash-bronze" cx="0.5" cy="0.5" r="0.5">
          <stop offset="0" stopColor="#ffeed8" stopOpacity="0.6" />
          <stop offset="0.5" stopColor="#e39452" stopOpacity="0.22" />
          <stop offset="1" stopColor="#e39452" stopOpacity="0" />
        </radialGradient>

        <radialGradient id="eg-yolk-glow-gold" cx="0.5" cy="0.5" r="0.5">
          <stop offset="0" stopColor="#ffe169" stopOpacity="0.72" />
          <stop offset="0.6" stopColor="#f7b731" stopOpacity="0.2" />
          <stop offset="1" stopColor="#f7b731" stopOpacity="0" />
        </radialGradient>
        <radialGradient id="eg-yolk-glow-silver" cx="0.5" cy="0.5" r="0.5">
          <stop offset="0" stopColor="#e2ecf7" stopOpacity="0.64" />
          <stop offset="0.6" stopColor="#94a3b8" stopOpacity="0.18" />
          <stop offset="1" stopColor="#94a3b8" stopOpacity="0" />
        </radialGradient>
        <radialGradient id="eg-yolk-glow-bronze" cx="0.5" cy="0.5" r="0.5">
          <stop offset="0" stopColor="#ffcf9e" stopOpacity="0.62" />
          <stop offset="0.6" stopColor="#d9823b" stopOpacity="0.18" />
          <stop offset="1" stopColor="#d9823b" stopOpacity="0" />
        </radialGradient>

        {/* 嵌章玻璃高光 + 动态蛋壳光照 + 小木槌 */}
        <linearGradient id="eg-med-sheen" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0" stopColor="#fff" stopOpacity="0.58" />
          <stop offset="0.45" stopColor="#fff" stopOpacity="0.06" />
          <stop offset="1" stopColor="#000" stopOpacity="0.08" />
        </linearGradient>
        <radialGradient id="eg-key">
          <stop offset="0" stopColor="#fff" stopOpacity="0.5" />
          <stop offset="0.45" stopColor="#fff" stopOpacity="0.17" />
          <stop offset="1" stopColor="#fff" stopOpacity="0" />
        </radialGradient>
        <radialGradient id="eg-rim">
          <stop offset="0.6" stopColor="#fff" stopOpacity="0" />
          <stop offset="0.86" stopColor="#fff" stopOpacity="0.36" />
          <stop offset="1" stopColor="#fff" stopOpacity="0" />
        </radialGradient>
        <radialGradient id="eg-shade">
          <stop offset="0" stopColor="#2a1604" stopOpacity="0.22" />
          <stop offset="0.6" stopColor="#2a1604" stopOpacity="0.08" />
          <stop offset="1" stopColor="#2a1604" stopOpacity="0" />
        </radialGradient>
        <radialGradient id="eg-sub" cx="0.5" cy="0.6" r="0.5">
          <stop offset="0" stopColor="#ffb84d" stopOpacity="0.62" />
          <stop offset="1" stopColor="#ffb84d" stopOpacity="0" />
        </radialGradient>
        <linearGradient id="eg-sheen" x1="0" y1="0" x2="1" y2="0">
          <stop offset="0" stopColor="#fff" stopOpacity="0" />
          <stop offset="0.5" stopColor="#fff" stopOpacity="0.62" />
          <stop offset="1" stopColor="#fff" stopOpacity="0" />
        </linearGradient>
        <linearGradient id="eg-hammer" x1="0" y1="0" x2="1" y2="0">
          <stop offset="0" stopColor="#8f6030" />
          <stop offset="0.38" stopColor="#d8ad76" />
          <stop offset="1" stopColor="#946434" />
        </linearGradient>

        <path id="eg-path" d={EGG_GEOM.eggD} />
        <clipPath id="eg-clip">
          <path d={EGG_GEOM.eggD} />
        </clipPath>
        <clipPath id="eg-cap-clip">
          <path d={EGG_GEOM.capClip} />
        </clipPath>
        <clipPath id="eg-bottom-clip">
          <path d={EGG_GEOM.bottomClip} />
        </clipPath>
        <clipPath id="eg-cupfront-clip">
          <path d={EGG_GEOM.cupFront} />
        </clipPath>
        <clipPath id="eg-med-clip">
          <circle cx="60" cy="100" r="15.1" />
        </clipPath>
        <clipPath id="eg-med-pad-clip">
          <circle cx="60" cy="100" r="14.0" />
        </clipPath>
        <clipPath id="eg-yolk-clip">
          <circle cx="60" cy="76" r="14.5" />
        </clipPath>
        <path id="eg-inner-path" d={EGG_GEOM.innerD} />
        <path id="eg-crack-path" d={EGG_GEOM.crackD} />

        <g id="eg-stack">
          {shellUrl ? (
            <image href={shellUrl} x="0" y="0" width="120" height="150" />
          ) : (
            <use href="#eg-path" fill="url(#eg-fallback-base)" />
          )}
          <use href="#eg-path" fill="none" stroke="rgba(70,46,20,0.14)" strokeWidth="0.6" />
        </g>
      </defs>
    </svg>
  );
}

/** 蛋壳动态光照叠加层 */
function EggLightOverlay() {
  return (
    <g className="egg-light" clipPath="url(#eg-clip)">
      <ellipse className="l-shade" cx="60" cy="88" rx="36" ry="46" fill="url(#eg-shade)" />
      <ellipse className="l-sub" cx="60" cy="124" rx="30" ry="26" fill="url(#eg-sub)" />
      <ellipse className="l-key" cx="60" cy="80" rx="26" ry="32" fill="url(#eg-key)" />
      <ellipse className="l-rim" cx="60" cy="86" rx="42" ry="56" fill="url(#eg-rim)" />
      <g transform="rotate(20 60 86)">
        <rect className="l-sheen" x="-34" y="20" width="26" height="132" fill="url(#eg-sheen)" />
      </g>
    </g>
  );
}

/** 滚动里程表数字：读屏与测试读 .sr-only 纯文本，视觉呈现纵向滚动位列 */
function OdometerPoints({
  value,
  pulse,
  delta,
  motionOk,
}: {
  value: number;
  pulse: boolean;
  delta: { id: number; text: string } | null;
  motionOk: boolean;
}) {
  const formatted = fmtPoints(value);
  const chars = useMemo(() => [...formatted], [formatted]);
  return (
    <div className="points-wrap">
      <b className={`num od${pulse ? " pulse" : ""}${motionOk ? "" : " no-anim"}`}>
        <span className="sr-only">{`+${formatted}`}</span>
        <span className="od-visual" aria-hidden="true">
          <span className="od-sign">+</span>
          {chars.map((c, idx) => {
            if (c >= "0" && c <= "9") {
              const d = Number(c);
              return (
                <span className="od-digit" key={`d-${chars.length - idx}`}>
                  <span
                    className="od-col"
                    style={
                      {
                        "--di": idx,
                        transform: `translate3d(0, calc(${-d} * var(--od-h, 26px)), 0)`,
                      } as CSSProperties
                    }
                  >
                    {DIGITS.map((digit) => (
                      <span key={digit}>{digit}</span>
                    ))}
                  </span>
                </span>
              );
            }
            return (
              <span className="od-sep" key={`s-${chars.length - idx}-${c}`}>
                {c}
              </span>
            );
          })}
        </span>
      </b>
      {delta && (
        <span key={delta.id} className="od-delta" aria-hidden="true">
          {delta.text}
        </span>
      )}
    </div>
  );
}

interface EggRuntime {
  id: string;
  el: HTMLDivElement;
  svg: SVGSVGElement | null;
  liftEl: SVGGElement | null;
  capEl: SVGGElement | null;
  fragLayer: SVGGElement | null;
  crackEl: SVGUseElement | null;
  cx: number;
  cy: number;
  lift: number;
  liftV: number;
  lean: number;
  leanV: number;
  hover: boolean;
  charging: boolean;
  state: EggState;
}

interface Mote {
  x: number;
  y: number;
  z: number;
  r: number;
  a: number;
  bx: number;
  by: number;
  vx: number;
  vy: number;
  ph: number;
  sp: number;
}

interface Spark {
  x0: number;
  y0: number;
  cx: number;
  cy: number;
  x1: number;
  y1: number;
  t: number;
  dur: number;
  size: number;
  rgb: string;
  ringRgb: string;
  onArrive: (() => void) | null;
}

interface Ring {
  x: number;
  y: number;
  t: number;
  rgb: string;
}

type Actor = (dt: number) => boolean;

function setCssVar(el: HTMLElement | null, name: string, val: string) {
  if (!el) return;
  const cache = ((el as HTMLElement & { __cv?: Record<string, string> }).__cv ??= {});
  if (cache[name] !== val) {
    cache[name] = val;
    el.style.setProperty(name, val);
  }
}

export default function LaunchScreen({
  overview,
  loadError,
  busy,
  visibility,
  onClaimAll,
  onClaimProvider,
  onOpenProvider,
  onEnter,
  onRetry,
  onBack,
  ritualEnabled: ritualProp,
}: Props) {
  const { resolved: theme } = useTheme();
  const { enabled: motionPref } = useMotion();
  const [ritualSetting] = useCoverRitual();
  const ritualEnabled = ritualProp ?? ritualSetting;
  const dateKey = useMemo(() => todayDateKey(), []);
  const [unboxedToday, markUnboxedToday] = useUnboxedToday(dateKey);

  const shellUrl = useMemo(() => getEggShellBitmap(theme), [theme]);
  const motionOk = motionPref && !prefersReducedMotionNow();
  const loading = overview === null && !loadError;

  // 入场编排：等数据加载完成并完整播完所有入场动效（含 3.2s 窗光与 13 枚蛋落位）后再移除 is-intro。
  const [introActive, setIntroActive] = useState(true);
  useEffect(() => {
    if (!introActive || loading) return;
    const t = window.setTimeout(() => setIntroActive(false), 3400);
    return () => window.clearTimeout(t);
  }, [introActive, loading]);

  // 落位动画只作用于数据到达后的真蛋（骨架占位杯不播 egg-drop），播完一次即摘除动画规则。
  // 这样后续后台刷新、跨行重排或节点重挂载都不会再触发「全部蛋重新掉一遍」。
  const [dropDone, setDropDone] = useState(false);
  useEffect(() => {
    if (dropDone || loading) return;
    // 最晚一枚蛋：380ms + 12*54ms 延迟 + 640ms 动画 ≈ 1.67s，留余量取 1.8s
    const t = window.setTimeout(() => setDropDone(true), 1800);
    return () => window.clearTimeout(t);
  }, [dropDone, loading]);

  // 纯视觉「再敲一遍」轮次（0 = 今日真实敲蛋状态；> 0 = 本轮视觉重敲，不触发任何后端请求）
  const [replayRound, setReplayRound] = useState(0);
  const [replayCracked, setReplayCracked] = useState<Set<string>>(() => new Set());
  const [chargingIds, setChargingIds] = useState<Set<string>>(() => new Set());
  const [crackingIds, setCrackingIds] = useState<Set<string>>(() => new Set());
  const [crackingAll, setCrackingAll] = useState(false);
  const [floatPops, setFloatPops] = useState<Record<string, { id: number; text: string; tier: EggTier | null }>>({});
  const [pointsPulse, setPointsPulse] = useState(false);
  const [pointsDelta, setPointsDelta] = useState<{ id: number; text: string } | null>(null);

  const popNonceRef = useRef(1);
  const coverRef = useRef<HTMLDivElement>(null);
  const keyLightRef = useRef<HTMLDivElement>(null);
  const tray3dRef = useRef<HTMLDivElement>(null);
  const stackRef = useRef<HTMLDivElement>(null);
  const backCanvasRef = useRef<HTMLCanvasElement>(null);
  const frontCanvasRef = useRef<HTMLCanvasElement>(null);
  const pointsAnchorRef = useRef<HTMLDivElement>(null);
  const gaugeFillRef = useRef<SVGPathElement>(null);
  const gaugeHeadRef = useRef<SVGCircleElement>(null);
  const gaugePctRef = useRef<HTMLSpanElement>(null);

  // 高频物理引擎状态（全部放在 ref 里，60fps 零 React 重渲染）
  const eggMapRef = useRef<Map<string, EggRuntime>>(new Map());
  const actorsRef = useRef<Actor[]>([]);
  const sparksRef = useRef<Spark[]>([]);
  const ringsRef = useRef<Ring[]>([]);
  const motesRef = useRef<Mote[]>([]);
  const spritesRef = useRef<Record<string, HTMLCanvasElement | null>>({});
  const pointerRef = useRef({ x: 0, y: 0, active: false });
  const lightRef = useRef({ x: 414, y: 168 });
  const tiltRef = useRef({ x: 0, y: 0 });
  const viewRef = useRef({ W: 1200, H: 800, cx: 600, cy: 360, w: 720, h: 200, restX: 360, restY: 160 });
  const gaugeRef = useRef({ x: 0, v: 0, target: 0 });
  const qualityRef = useRef({ motes: true, tilt: true, perfT: 0, perfN: 0 });
  const canvasFlagRef = useRef({ dpr: 1, dprBack: 1, motesStill: false, frontClean: true, moteClock: 0 });
  const themeRef = useRef<ResolvedTheme>(theme);
  const motionOkRef = useRef(motionOk);
  const timeoutsRef = useRef<number[]>([]);
  const waitHammerStopRef = useRef<Map<string, () => void>>(new Map());

  themeRef.current = theme;
  motionOkRef.current = motionOk;

  const scheduleTimeout = useCallback((fn: () => void, ms: number) => {
    const id = window.setTimeout(() => {
      timeoutsRef.current = timeoutsRef.current.filter((x) => x !== id);
      fn();
    }, ms);
    timeoutsRef.current.push(id);
    return id;
  }, []);

  useEffect(() => {
    return () => {
      timeoutsRef.current.forEach((id) => window.clearTimeout(id));
      timeoutsRef.current = [];
      waitHammerStopRef.current.forEach((stop) => stop());
      waitHammerStopRef.current.clear();
    };
  }, []);

  const allGroups = useMemo(() => (overview ? buildGroups(overview) : []), [overview]);
  const groups = useMemo(
    () => allGroups.filter((g) => agentVisibilityOf(visibility, g.provider.id).launch),
    [allGroups, visibility]
  );
  const hiddenByUser = allGroups.length > 0 && groups.length === 0;
  const rows = useMemo(() => splitTrayRows(groups), [groups]);
  const isCompact = rows.length > 1;

  // 每个平台的展示状态与盲盒品质（金蛋 / 银蛋 / 铜蛋）
  const eggMetaById = useMemo(() => {
    const map = new Map<
      string,
      { base: BaseEggState; state: EggState; mode: ReturnType<typeof claimModeOf>; tier: EggTier; pts: number; claimed: number; total: number; claimable: number }
    >();
    for (const g of groups) {
      const pid = g.provider.id;
      const base = baseStateOf(g);
      const pts = groupTodayPoints(g);
      const claimed = g.claimedToday;
      const claimable = g.claimableCount;
      const tier = eggTierOf(pid, dateKey, pts, replayRound);
      let state: EggState = base;
      if (ritualEnabled && (base === "done" || base === "wait" || base === "none")) {
        const isOpened = replayRound > 0 ? replayCracked.has(pid) : unboxedToday.has(pid);
        if (!isOpened) {
          state = "unbox";
        } else if (base === "wait" || base === "none") {
          state = "emptyShell";
        }
      }
      map.set(pid, {
        base,
        state,
        mode: claimModeOf(g),
        tier,
        pts,
        claimed,
        total: g.accounts.length,
        claimable,
      });
    }
    return map;
  }, [groups, dateKey, replayRound, ritualEnabled, replayCracked, unboxedToday]);

  // 汇总统计（与首页 / 顶栏保持同一全量口径；待敲开与金银铜盲盒统计封面可见平台）
  const progress = useMemo(() => checkinProgress(allGroups), [allGroups]);

  const stats = useMemo(() => {
    const autoReady = allGroups
      .filter((g) => g.provider.supportsClaim)
      .reduce((s, g) => s + g.claimableCount, 0);
    const ready = allGroups.reduce((s, g) => s + g.claimableCount, 0);
    const accountCount = allGroups.reduce((s, g) => s + g.accounts.length, 0);
    let unboxCount = 0;
    let rewardUnboxCount = 0;
    let crackedCount = 0;
    let emptyShellCount = 0;
    const crackedTiers: EggTier[] = [];
    for (const g of groups) {
      const meta = eggMetaById.get(g.provider.id);
      if (!meta) continue;
      if (meta.state === "unbox") {
        unboxCount++;
        if (meta.base === "done") rewardUnboxCount++;
      } else if (meta.state === "done") {
        crackedCount++;
        crackedTiers.push(meta.tier);
      } else if (meta.state === "emptyShell") {
        emptyShellCount++;
      }
    }
    const pct =
      progress.total > 0 ? progress.pct : loading ? 0 : 100;
    return {
      claimed: progress.claimed,
      total: progress.total,
      ready,
      autoReady,
      unboxCount,
      rewardUnboxCount,
      crackedCount,
      emptyShellCount,
      crackedTiers,
      accountCount,
      pct,
    };
  }, [allGroups, groups, eggMetaById, progress, loading]);

  const haulSummary = useMemo(
    () => (ritualEnabled ? formatTierHaulSummary(stats.crackedTiers) : ""),
    [ritualEnabled, stats.crackedTiers]
  );

  const todayPoints = overview?.todayPoints ?? 0;
  const { display: shownClaimed } = useCountUp(stats.claimed, 520);
  const { display: shownReady } = useCountUp(
    stats.ready > 0 ? stats.ready : stats.unboxCount,
    520
  );

  // 同步仪表盘目标值
  useEffect(() => {
    gaugeRef.current.target = stats.pct;
    if (!motionOkRef.current) {
      gaugeRef.current.x = stats.pct;
      gaugeRef.current.v = 0;
    }
  }, [stats.pct]);

  const triggerPointsPulse = useCallback(
    (pts: number, tierLabel?: string) => {
      const label = pts > 0 ? `+${fmtPoints(pts)}` : tierLabel ? `${tierLabel}！` : "";
      if (label) {
        const id = ++popNonceRef.current;
        setPointsDelta({ id, text: label });
        scheduleTimeout(() => {
          setPointsDelta((cur) => (cur && cur.id === id ? null : cur));
        }, 1200);
      }
      setPointsPulse(true);
      scheduleTimeout(() => setPointsPulse(false), 280);
    },
    [scheduleTimeout]
  );

  // 抛出蛋盖 + 9 块落地反弹碎壳（空壳不飞积分粒子、不脉冲积分表）
  const spawnCrackPhysics = useCallback((pid: string, tier: EggTier, pts: number, isEmpty = false) => {
    const rt = eggMapRef.current.get(pid);
    const meta = EGG_TIER_META[tier];
    if (!rt) return;

    // 1. 蛋盖抛物线飞出
    if (rt.capEl) {
      const capEl = rt.capEl;
      const a = {
        x: 0,
        y: 0,
        vx: 30 + Math.random() * 26,
        vy: -(150 + Math.random() * 40),
        r: 0,
        vr: 210 + Math.random() * 160,
        t: 0,
        dur: 0.9,
      };
      actorsRef.current.push((dt) => {
        a.vy += 560 * dt;
        a.x += a.vx * dt;
        a.y += a.vy * dt;
        a.r += a.vr * dt;
        a.t += dt;
        const p = a.t / a.dur;
        capEl.style.transform = `translate(${a.x.toFixed(2)}px,${a.y.toFixed(2)}px) rotate(${a.r.toFixed(1)}deg)`;
        capEl.style.opacity = (1 - smooth(0.62, 1, p)).toFixed(3);
        if (p >= 1) {
          capEl.style.transform = "";
          capEl.style.opacity = "";
          return false;
        }
        return true;
      });
    }

    // 2. 9 块弹跳碎壳
    if (rt.fragLayer) {
      const layer = rt.fragLayer;
      for (let i = 0; i < 9; i++) {
        const x = 34 + Math.random() * 52;
        const y = 69 + Math.random() * 9;
        const s = 2.1 + Math.random() * 2.6;
        const ptsArr: Array<[number, number]> = [
          [-s, -s * 0.5],
          [s * 0.9, -s * 0.7],
          [s * 0.5, s * 0.8],
          [-s * 0.7, s * 0.6],
        ];
        const dStr = ptsArr
          .map(([px, py]) => `${f1(px * (0.7 + Math.random() * 0.6))} ${f1(py * (0.7 + Math.random() * 0.6))}`)
          .join(" L");
        const path = document.createElementNS(SVG_NS, "path");
        path.setAttribute("d", `M${dStr} Z`);
        path.setAttribute("class", Math.random() < 0.3 ? "egg-frag inner" : "egg-frag");
        layer.appendChild(path);
        const a = {
          x,
          y,
          vx: (Math.random() - 0.5) * 110 + (x - 60) * 1.8,
          vy: -(90 + Math.random() * 130),
          r: Math.random() * 360,
          vr: (Math.random() - 0.5) * 1200,
          t: 0,
          life: 0.95 + Math.random() * 0.4,
          floor: 121 + Math.random() * 4,
        };
        actorsRef.current.push((dt) => {
          a.vy += 640 * dt;
          a.x += a.vx * dt;
          a.y += a.vy * dt;
          a.r += a.vr * dt;
          a.t += dt;
          if (a.y > a.floor && a.vy > 0) {
            a.y = a.floor;
            a.vy *= -0.36;
            a.vx *= 0.62;
            a.vr *= 0.5;
          }
          path.setAttribute("transform", `translate(${a.x.toFixed(2)} ${a.y.toFixed(2)}) rotate(${a.r.toFixed(1)})`);
          path.style.opacity = (1 - smooth(0.68, 1, a.t / a.life)).toFixed(3);
          if (a.t >= a.life) {
            path.remove();
            return false;
          }
          return true;
        });
      }
    }

    // 3. 前景 Canvas 能量粒子（按金/银/铜配色弧线飞入今日积分里程表）
    if (isEmpty) return;
    const anchor = pointsAnchorRef.current;
    if (rt.svg && anchor) {
      const sr = rt.svg.getBoundingClientRect();
      const tr = anchor.getBoundingClientRect();
      const from = { x: sr.left + (60 / 120) * sr.width, y: sr.top + (74 / 150) * sr.height };
      const to = { x: tr.left + tr.width / 2, y: tr.top + tr.height / 2 };
      const side = from.x < to.x ? -1 : 1;
      const count = tier === "gold" ? 6 : 4;
      for (let i = 0; i < count; i++) {
        sparksRef.current.push({
          x0: from.x + (Math.random() - 0.5) * 16,
          y0: from.y + (Math.random() - 0.5) * 10,
          cx: (from.x + to.x) / 2 + side * (30 + Math.random() * 90),
          cy: Math.min(from.y, to.y) - (60 + Math.random() * 110),
          x1: to.x + (Math.random() - 0.5) * 10,
          y1: to.y + (Math.random() - 0.5) * 6,
          t: -(0.08 + i * 0.045),
          dur: 0.46 + Math.random() * 0.1,
          size: tier === "gold" ? 2.6 + Math.random() * 1.4 : 2 + Math.random() * 1.2,
          rgb: meta.sparkRgb,
          ringRgb: meta.ringRgb,
          onArrive: i === 0 ? () => triggerPointsPulse(pts, meta.label) : null,
        });
      }
    } else {
      triggerPointsPulse(pts, meta.label);
    }
  }, [triggerPointsPulse]);

  const showFloatPop = useCallback(
    (pid: string, text: string, tier: EggTier | null) => {
      const popId = ++popNonceRef.current;
      setFloatPops((prev) => ({ ...prev, [pid]: { id: popId, text, tier } }));
      scheduleTimeout(() => {
        setFloatPops((prev) => (prev[pid]?.id === popId ? (() => {
          const copy = { ...prev };
          delete copy[pid];
          return copy;
        })() : prev));
      }, 1300);
    },
    [scheduleTimeout]
  );

  // 完成一颗蛋的破壳展示（显示品质/空壳气泡 + 写入已敲状态 + 物理特效）
  const finishCrack = useCallback(
    (pid: string, tier: EggTier, pts: number, isReplay: boolean, isEmpty = false, emptyLabel = "空蛋壳") => {
      playEggCrack(isEmpty ? null : tier);
      const meta = EGG_TIER_META[tier];
      if (isReplay) {
        setReplayCracked((prev) => {
          const next = new Set(prev);
          next.add(pid);
          return next;
        });
      } else {
        markUnboxedToday(pid);
      }

      showFloatPop(
        pid,
        isEmpty ? emptyLabel : pts > 0 ? `+${fmtPoints(pts)} · ${meta.label}` : `${meta.label}！`,
        isEmpty ? null : tier
      );

      if (motionOkRef.current) {
        setCrackingIds((prev) => {
          const next = new Set(prev);
          next.add(pid);
          return next;
        });
        spawnCrackPhysics(pid, tier, pts, isEmpty);
        scheduleTimeout(() => {
          setCrackingIds((prev) => {
            if (!prev.has(pid)) return prev;
            const next = new Set(prev);
            next.delete(pid);
            return next;
          });
        }, 760);
      } else if (!isEmpty) {
        triggerPointsPulse(pts, meta.label);
      }
    },
    [markUnboxedToday, scheduleTimeout, showFloatPop, spawnCrackPhysics, triggerPointsPulse]
  );

  // 对单颗「待敲开 (unbox)」的蛋执行完整 4 拍小木槌敲蛋
  const crackUnboxEgg = useCallback(
    (pid: string) => {
      const meta = eggMetaById.get(pid);
      if (!meta || meta.state !== "unbox") return;
      if (chargingIds.has(pid)) return;
      const isReplay = replayRound > 0;

      if (!motionOkRef.current) {
        finishCrack(
          pid,
          meta.tier,
          meta.pts,
          isReplay,
          meta.base !== "done",
          meta.mode === "manual" ? "漏领 · 空壳" : "空蛋壳"
        );
        return;
      }

      const rt = eggMapRef.current.get(pid);
      if (!rt || !rt.liftEl || !rt.crackEl) {
        finishCrack(
          pid,
          meta.tier,
          meta.pts,
          isReplay,
          meta.base !== "done",
          meta.mode === "manual" ? "漏领 · 空壳" : "空蛋壳"
        );
        return;
      }

      rt.charging = true;
      setChargingIds((prev) => {
        const next = new Set(prev);
        next.add(pid);
        return next;
      });

      const { hammer, star } = createHammerNodes();
      rt.liftEl.appendChild(hammer);
      rt.liftEl.appendChild(star);
      const crack = rt.crackEl;
      const easeIO = (x: number) => (x < 0.5 ? 2 * x * x : 1 - Math.pow(-2 * x + 2, 2) / 2);
      const seg = (a: number, b: number, x: number) => clamp((x - a) / (b - a));
      let t = 0;
      let tap = 0;
      let done = false;
      const swing = (a: number, b: number, a0: number, a1: number, ease: (x: number) => number) =>
        a0 + (a1 - a0) * ease(seg(a, b, t));
      let crackFrom = 160;
      let crackTo = 160;
      let crackT = 1;
      const crackDur = 0.11;
      let starT = 1;
      let starScale = 1;

      actorsRef.current.push((dt) => {
        if (!hammer.isConnected) {
          rt.charging = false;
          return false;
        }
        t += dt * 1000;
        while (tap < HAMMER.taps.length && t >= HAMMER.taps[tap]) {
          rt.liftV += tap ? 72 : 52;
          rt.leanV += tap ? 26 : 18;
          starT = 0;
          starScale = tap ? 1 : 0.8;
          crackFrom = crackTo;
          crackTo = tap ? 56 : 100;
          crackT = 0;
          tap++;
          playEggTap(tap === 1 ? 0.75 : 0.95);
        }
        let phi: number;
        if (t < 95) phi = -30;
        else if (t < 150) phi = swing(95, 150, -30, -37, easeIO);
        else if (t < 172) phi = swing(150, 172, -37, HAMMER.hit, (x) => x * x);
        else if (t < 250) phi = swing(172, 250, HAMMER.hit, -18, (x) => 1 - (1 - x) * (1 - x));
        else if (t < 330) phi = swing(250, 330, -18, -23, easeIO);
        else if (t < 352) phi = swing(330, 352, -23, HAMMER.hit, (x) => x * x);
        else if (t < 440) phi = swing(352, 440, HAMMER.hit, -27, (x) => 1 - (1 - x) * (1 - x));
        else if (t < 540) phi = swing(440, 540, -27, -52, easeIO);
        else if (t < CHARGE_MS) phi = swing(540, CHARGE_MS, -52, HAMMER.hit, (x) => x * x);
        else phi = swing(CHARGE_MS, CHARGE_MS + 110, HAMMER.hit, -44, (x) => 1 - (1 - x) * (1 - x));

        hammer.setAttribute(
          "opacity",
          (t < CHARGE_MS ? Math.min(1, t / 80) : 1 - seg(CHARGE_MS + 40, CHARGE_MS + HAMMER.out, t)).toFixed(3)
        );
        hammer.setAttribute(
          "transform",
          `translate(${HAMMER.px} ${HAMMER.py}) rotate(${phi.toFixed(2)}) scale(${HAMMER.scale})`
        );

        if (starT < 1) {
          starT += dt / 0.2;
          star.setAttribute("opacity", Math.max(0, 1 - starT).toFixed(3));
          star.setAttribute(
            "transform",
            `translate(${HAMMER.cx} ${HAMMER.cy}) scale(${(starScale * (0.8 + starT * 0.5)).toFixed(3)})`
          );
        } else {
          star.setAttribute("opacity", "0");
        }

        if (crackT < 1) {
          crackT = Math.min(1, crackT + dt / crackDur);
          crack.style.strokeDashoffset = (
            crackFrom +
            (crackTo - crackFrom) * (1 - Math.pow(1 - crackT, 2))
          ).toFixed(1);
        }

        if (t >= CHARGE_MS && !done) {
          done = true;
          rt.charging = false;
          crack.style.strokeDashoffset = "0";
          starT = 0;
          starScale = 1.25;
          rt.liftV += 90;
          setChargingIds((prev) => {
            if (!prev.has(pid)) return prev;
            const next = new Set(prev);
            next.delete(pid);
            return next;
          });
          finishCrack(
          pid,
          meta.tier,
          meta.pts,
          isReplay,
          meta.base !== "done",
          meta.mode === "manual" ? "漏领 · 空壳" : "空蛋壳"
        );
        }

        if (t >= CHARGE_MS + HAMMER.out) {
          hammer.remove();
          star.remove();
          crack.removeAttribute("style");
          return false;
        }
        return true;
      });
    },
    [eggMetaById, chargingIds, replayRound, finishCrack]
  );

  // 真实网络领取时：先挂上循环轻敲小木槌，等后端 ready → done 后立刻给最后一击；若失败则平滑收槌
  const startWaitingHammer = useCallback((pid: string) => {
    if (!motionOkRef.current) return;
    const rt = eggMapRef.current.get(pid);
    if (!rt || !rt.liftEl || waitHammerStopRef.current.has(pid)) return;
    rt.charging = true;
    const { hammer, star } = createHammerNodes();
    rt.liftEl.appendChild(hammer);
    rt.liftEl.appendChild(star);
    let active = true;
    let t = 0;
    let starT = 1;
    let lastCycle = -1;
    const period = 420;
    const stop = () => {
      active = false;
      rt.charging = false;
      hammer.remove();
      star.remove();
      waitHammerStopRef.current.delete(pid);
    };
    waitHammerStopRef.current.set(pid, stop);
    actorsRef.current.push((dt) => {
      if (!active || !hammer.isConnected) return false;
      t += dt * 1000;
      const cycle = Math.floor(t / period);
      const local = t % period;
      let phi = -26;
      if (local < 120) {
        phi = -26 + (-36 - -26) * (local / 120);
      } else if (local < 165) {
        const p = (local - 120) / 45;
        phi = -36 + (HAMMER.hit - -36) * (p * p);
      } else if (local < 270) {
        const p = (local - 165) / 105;
        phi = HAMMER.hit + (-24 - HAMMER.hit) * (1 - (1 - p) * (1 - p));
      } else {
        phi = -24 + (-26 - -24) * ((local - 270) / (period - 270));
      }
      if (local >= 165 && cycle !== lastCycle) {
        lastCycle = cycle;
        rt.liftV += 48;
        rt.leanV += 16;
        starT = 0;
        playEggTap(0.65);
      }
      hammer.setAttribute("opacity", Math.min(1, t / 90).toFixed(3));
      hammer.setAttribute(
        "transform",
        `translate(${HAMMER.px} ${HAMMER.py}) rotate(${phi.toFixed(2)}) scale(${HAMMER.scale})`
      );
      if (starT < 1) {
        starT += dt / 0.18;
        star.setAttribute("opacity", Math.max(0, 1 - starT).toFixed(3));
        star.setAttribute(
          "transform",
          `translate(${HAMMER.cx} ${HAMMER.cy}) scale(${(0.72 + starT * 0.42).toFixed(3)})`
        );
      } else {
        star.setAttribute("opacity", "0");
      }
      return true;
    });
  }, []);

  // 监测真实领取（ready → done）：立刻触发破壳并记入今日已敲，避免用户领完还要再敲一次
  const prevBaseStateRef = useRef<Map<string, BaseEggState>>(new Map());
  useEffect(() => {
    const prev = prevBaseStateRef.current;
    const next = new Map<string, BaseEggState>();
    for (const g of groups) {
      const pid = g.provider.id;
      const cur = baseStateOf(g);
      next.set(pid, cur);
      if (prev.get(pid) === "ready" && cur === "done") {
        waitHammerStopRef.current.get(pid)?.();
        const pts = groupTodayPoints(g);
        const tier = eggTierOf(pid, dateKey, pts, replayRound);
        finishCrack(pid, tier, pts, false);
      }
    }
    prevBaseStateRef.current = next;
  }, [groups, dateKey, replayRound, finishCrack]);

  // 若真实领取结束（busy 变回 false）但蛋仍停留在 ready（失败/取消），平滑收起小木槌
  useEffect(() => {
    if (!busy) {
      waitHammerStopRef.current.forEach((stop) => stop());
      waitHammerStopRef.current.clear();
    }
  }, [busy]);

  // 错峰连锁敲开所有待敲蛋
  const crackAllUnbox = useCallback(() => {
    const targets = groups
      .map((g) => g.provider.id)
      .filter((pid) => eggMetaById.get(pid)?.state === "unbox" && !chargingIds.has(pid));
    if (targets.length === 0) return;
    if (!motionOkRef.current) {
      for (const pid of targets) {
        const meta = eggMetaById.get(pid);
        if (meta) {
          finishCrack(
            pid,
            meta.tier,
            meta.pts,
            replayRound > 0,
            meta.base !== "done",
            meta.mode === "manual" ? "漏领 · 空壳" : "空蛋壳"
          );
        }
      }
      return;
    }
    setCrackingAll(true);
    const gap = 140;
    targets.forEach((pid, idx) => {
      scheduleTimeout(() => crackUnboxEgg(pid), idx * gap);
    });
    scheduleTimeout(() => setCrackingAll(false), (targets.length - 1) * gap + CHARGE_MS + 320);
  }, [groups, eggMetaById, chargingIds, replayRound, finishCrack, crackUnboxEgg, scheduleTimeout]);

  const handleClaimProvider = useCallback(
    (pid: string) => {
      startWaitingHammer(pid);
      onClaimProvider(pid);
    },
    [onClaimProvider, startWaitingHammer]
  );

  // 手动领取但当天还有福利没领：不敲成持久空壳，轻点提示「还没领哦」并引导去平台领取
  const nudgeManualEgg = useCallback(
    (pid: string) => {
      playEggTap(0.7);
      showFloatPop(pid, "还没领哦", null);
      onOpenProvider(pid);
    },
    [onOpenProvider, showFloatPop]
  );

  const handleMainCta = useCallback(() => {
    if (busy || crackingAll || loading) return;
    if (stats.autoReady > 0) {
      for (const g of groups) {
        if (eggMetaById.get(g.provider.id)?.state === "ready") {
          startWaitingHammer(g.provider.id);
        }
      }
      onClaimAll();
      if (stats.unboxCount > 0) {
        crackAllUnbox();
      }
      return;
    }
    if (stats.unboxCount > 0) {
      crackAllUnbox();
    }
  }, [busy, crackingAll, loading, stats.autoReady, stats.unboxCount, groups, eggMetaById, startWaitingHammer, onClaimAll, crackAllUnbox]);

  const handleReplay = useCallback(() => {
    if (busy || crackingAll) return;
    setReplayCracked(new Set());
    setReplayRound((r) => r + 1);
  }, [busy, crackingAll]);

  // 键盘快捷键：Esc 直接进入主界面（或返回原页面）
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") (onBack ?? onEnter)();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onEnter, onBack]);

  // 同步蛋体状态到 physics runtime map
  useEffect(() => {
    for (const [pid, rt] of eggMapRef.current.entries()) {
      const meta = eggMetaById.get(pid);
      if (meta) rt.state = meta.state;
    }
  }, [eggMetaById]);

  // 主题变化时重建粒子光斑贴图
  useEffect(() => {
    const moteRgb = theme === "dark" ? "255,214,160" : "255,250,238";
    spritesRef.current = {
      mote: makeSprite(moteRgb),
      [EGG_TIER_META.gold.sparkRgb]: makeSprite(EGG_TIER_META.gold.sparkRgb),
      [EGG_TIER_META.silver.sparkRgb]: makeSprite(EGG_TIER_META.silver.sparkRgb),
      [EGG_TIER_META.bronze.sparkRgb]: makeSprite(EGG_TIER_META.bronze.sparkRgb),
    };
    canvasFlagRef.current.motesStill = false;
  }, [theme]);

  // 测量容器与各蛋坐标，初始化浮尘与画布尺寸
  const measureScene = useCallback(() => {
    const W = window.innerWidth || 1200;
    const H = window.innerHeight || 800;
    const view = viewRef.current;
    view.W = W;
    view.H = H;
    view.restX = W * 0.3;
    view.restY = H * 0.2;
    if (stackRef.current) {
      const r = stackRef.current.getBoundingClientRect();
      view.cx = r.left + r.width / 2 || W / 2;
      view.cy = r.top + r.height / 2 || H * 0.45;
      view.w = r.width || 640;
      view.h = r.height || 180;
    }
    for (const rt of eggMapRef.current.values()) {
      // 直接以蛋体 SVG 的实际渲染盒计算中心，保证加了负 margin 后追光/磁吸仍精准对准蛋心
      if (rt.svg) {
        const sr = rt.svg.getBoundingClientRect();
        if (sr.width > 0 && sr.height > 0) {
          rt.cx = sr.left + sr.width / 2;
          rt.cy = sr.top + sr.height * (84 / 150);
          continue;
        }
      }
      const parent = rt.el.parentElement;
      if (!parent) continue;
      const tr = parent.getBoundingClientRect();
      const width = rt.el.offsetWidth || 120;
      rt.cx = tr.left + rt.el.offsetLeft + width / 2;
      rt.cy = tr.top + rt.el.offsetTop + 84 * (width / 120);
    }
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const dprBack = Math.min(dpr, 1.25);
    canvasFlagRef.current.dpr = dpr;
    canvasFlagRef.current.dprBack = dprBack;
    if (backCanvasRef.current) {
      backCanvasRef.current.width = Math.round(W * dprBack);
      backCanvasRef.current.height = Math.round(H * dprBack);
    }
    if (frontCanvasRef.current) {
      frontCanvasRef.current.width = Math.round(W * dpr);
      frontCanvasRef.current.height = Math.round(H * dpr);
    }
    canvasFlagRef.current.motesStill = false;
    canvasFlagRef.current.frontClean = false;

    if (motesRef.current.length === 0) {
      const rnd = mulberry32(7);
      const list: Mote[] = [];
      for (let i = 0; i < 44; i++) {
        const z = rnd();
        list.push({
          x: rnd() * W,
          y: rnd() * H,
          z,
          r: 1.2 + z * 4.2,
          a: 0.1 + rnd() * 0.3,
          bx: (rnd() - 0.5) * 9,
          by: -(2 + rnd() * 9) * (0.4 + z),
          vx: 0,
          vy: 0,
          ph: rnd() * TAU,
          sp: 0.3 + rnd() * 0.6,
        });
      }
      motesRef.current = list;
    }
  }, []);

  useEffect(() => {
    measureScene();
  }, [groups.length, isCompact, loading, measureScene]);

  // 单一 rAF 物理 / 光场 / 浮尘 / 粒子主循环
  useEffect(() => {
    measureScene();
    lightRef.current.x = viewRef.current.restX;
    lightRef.current.y = viewRef.current.restY;

    const onPointerMove = (ev: PointerEvent) => {
      pointerRef.current.x = ev.clientX;
      pointerRef.current.y = ev.clientY;
      pointerRef.current.active = true;
    };
    const onPointerLeave = () => {
      pointerRef.current.active = false;
    };
    const onResize = () => measureScene();

    window.addEventListener("pointermove", onPointerMove, { passive: true });
    document.addEventListener("pointerleave", onPointerLeave);
    window.addEventListener("resize", onResize);

    let rafId = 0;
    let lastTs = performance.now();

    const tick = (now: number) => {
      const raw = (now - lastTs) / 1000;
      lastTs = now;
      const dt = Math.min(0.05, Math.max(0.001, raw));

      // 1. 自适应画质监控（2 秒窗口平均帧耗时 > 34ms 自动停掉浮尘与 3D 倾斜）
      const q = qualityRef.current;
      if (q.motes && !document.hidden && raw > 0 && raw <= 0.8) {
        q.perfT += raw;
        q.perfN++;
        if (q.perfT >= 2) {
          const avg = q.perfT / q.perfN;
          q.perfT = 0;
          q.perfN = 0;
          if (avg > 0.034) {
            q.motes = false;
            q.tilt = false;
            canvasFlagRef.current.motesStill = false;
          }
        }
      }

      const ok = motionOkRef.current;
      const view = viewRef.current;
      const ptr = pointerRef.current;
      const light = lightRef.current;
      const tilt = tiltRef.current;

      // 2. 光场与蛋托 3D 倾斜（倾角收在 ±2.2° / ±3.0°，兼顾高分屏与 100% DPI 清晰度）
      const tx = ptr.active ? ptr.x : view.restX;
      const ty = ptr.active ? ptr.y : view.restY;
      const kl = 1 - Math.exp(-dt * (ok ? 5 : 40));
      light.x += (tx - light.x) * kl;
      light.y += (ty - light.y) * kl;

      const tiltOk = ok && q.tilt;
      const nx = tiltOk && ptr.active ? (ptr.x / view.W - 0.5) * 2 : 0;
      const ny = tiltOk && ptr.active ? (ptr.y / view.H - 0.5) * 2 : 0;
      const kt = 1 - Math.exp(-dt * 4.2);
      tilt.x += (ny * 2.2 - tilt.x) * kt;
      tilt.y += (-nx * 3.0 - tilt.y) * kt;

      setCssVar(keyLightRef.current, "--lx", `${light.x.toFixed(1)}px`);
      setCssVar(keyLightRef.current, "--ly", `${light.y.toFixed(1)}px`);
      setCssVar(coverRef.current, "--nx", nx.toFixed(3));
      setCssVar(coverRef.current, "--ny", ny.toFixed(3));
      setCssVar(tray3dRef.current, "--rx", `${tilt.x.toFixed(3)}deg`);
      setCssVar(tray3dRef.current, "--ry", `${tilt.y.toFixed(3)}deg`);
      setCssVar(tray3dRef.current, "--tx", `${(nx * 5).toFixed(2)}px`);
      setCssVar(tray3dRef.current, "--ty", `${(ny * 3).toFixed(2)}px`);
      setCssVar(
        tray3dRef.current,
        "--kx",
        `${clamp(50 + ((light.x - view.cx) / view.w) * 90, -30, 130).toFixed(1)}%`
      );
      setCssVar(
        tray3dRef.current,
        "--shx",
        `${clamp(-(light.x - view.cx) * 0.045, -24, 24).toFixed(1)}px`
      );
      setCssVar(
        tray3dRef.current,
        "--shy",
        `${clamp(10 - (light.y - view.cy) * 0.025, -6, 20).toFixed(1)}px`
      );

      // 3. 每颗蛋的动态重打光 + 磁吸抬升 / 倾角弹簧
      for (const rt of eggMapRef.current.values()) {
        const dx = light.x - rt.cx;
        const dy = light.y - rt.cy;
        const dd = Math.max(Math.hypot(dx, dy), 150);
        setCssVar(rt.el, "--hx", (dx / dd).toFixed(3));
        setCssVar(rt.el, "--hy", (dy / dd).toFixed(3));
        const prox = ptr.active ? smooth(190, 50, Math.hypot(ptr.x - rt.cx, ptr.y - rt.cy)) : 0;
        setCssVar(rt.el, "--prox", prox.toFixed(3));
        const hasEgg = rt.state !== "loading";
        const hot = rt.state === "ready" || rt.state === "unbox";
        const hoverLift = rt.state === "none" ? 2.5 : 3;
        const targetLift =
          (hot ? Math.max(rt.hover ? 6.5 : 0, prox * 4) : rt.hover && hasEgg ? hoverLift : 0) +
          (rt.charging ? 6 : 0);
        const targetLean = ok && ptr.active ? clamp((ptr.x - rt.cx) / 150, -1, 1) * 2.2 * prox : 0;
        if (ok) {
          rt.liftV += ((targetLift - rt.lift) * 190 - rt.liftV * 17) * dt;
          rt.lift += rt.liftV * dt;
          rt.leanV += ((targetLean - rt.lean) * 150 - rt.leanV * 15) * dt;
          rt.lean += rt.leanV * dt;
        } else {
          rt.lift = targetLift;
          rt.lean = 0;
          rt.liftV = 0;
          rt.leanV = 0;
        }
        setCssVar(rt.el, "--lift", rt.lift.toFixed(2));
        setCssVar(rt.el, "--lean", rt.lean.toFixed(3));
      }

      // 4. 270° 仪表盘弹簧扫针
      const g = gaugeRef.current;
      if (g.x !== g.target || g.v !== 0) {
        if (!ok) {
          g.x = g.target;
          g.v = 0;
        } else {
          g.v += ((g.target - g.x) * 120 - g.v * 12) * dt;
          g.x += g.v * dt;
          if (Math.abs(g.target - g.x) < 0.05 && Math.abs(g.v) < 0.5) {
            g.x = g.target;
            g.v = 0;
          }
        }
        const p = clamp(g.x / 100, 0, 1);
        if (gaugeFillRef.current) {
          gaugeFillRef.current.style.strokeDashoffset = (120 - 120 * p).toFixed(2);
        }
        if (gaugeHeadRef.current) {
          const th = ((135 + 270 * p) * Math.PI) / 180;
          gaugeHeadRef.current.setAttribute("cx", (28 + 20 * Math.cos(th)).toFixed(2));
          gaugeHeadRef.current.setAttribute("cy", (28 + 20 * Math.sin(th)).toFixed(2));
        }
        if (gaugePctRef.current) {
          gaugePctRef.current.textContent = `${Math.round(clamp(g.x, 0, 100))}%`;
        }
      }

      // 5. 物理演员（小木槌 / 弹盖 / 碎壳）
      const actors = actorsRef.current;
      for (let i = actors.length - 1; i >= 0; i--) {
        if (!actors[i](dt)) actors.splice(i, 1);
      }

      // 6. 背景浮尘 Canvas（限 30fps，DPR ≤ 1.25）
      const bctx = safeGet2dContext(backCanvasRef.current);
      const moteSprite = spritesRef.current.mote;
      if (bctx && moteSprite) {
        const flags = canvasFlagRef.current;
        const moteOk = ok && q.motes && !document.hidden;
        let shouldDraw = false;
        let mdt = dt;
        if (!moteOk) {
          if (!flags.motesStill) {
            flags.motesStill = true;
            flags.moteClock = 0;
            shouldDraw = true;
          }
        } else {
          flags.moteClock += dt;
          if (flags.moteClock >= 1 / 30) {
            mdt = flags.moteClock;
            flags.moteClock = 0;
            flags.motesStill = false;
            shouldDraw = true;
          }
        }
        if (shouldDraw) {
          bctx.setTransform(flags.dprBack, 0, 0, flags.dprBack, 0, 0);
          bctx.clearRect(0, 0, view.W, view.H);
          const sig = Math.max(view.W, view.H) * 0.34;
          for (const m of motesRef.current) {
            if (moteOk) {
              m.ph += mdt * m.sp;
              const mvx = m.bx + Math.sin(m.ph) * 7;
              const mvy = m.by + Math.cos(m.ph * 0.8) * 4;
              m.vx += (mvx - m.vx) * Math.min(1, mdt * 1.6);
              m.vy += (mvy - m.vy) * Math.min(1, mdt * 1.6);
              if (ptr.active) {
                const dx = m.x - ptr.x;
                const dy = m.y - ptr.y;
                const d = Math.hypot(dx, dy) || 1;
                if (d < 130) {
                  const f = (1 - d / 130) * 90 * mdt;
                  m.vx += (dx / d) * f;
                  m.vy += (dy / d) * f;
                }
              }
              m.x += m.vx * mdt;
              m.y += m.vy * mdt;
              if (m.y < -12) {
                m.y = view.H + 12;
                m.x = Math.random() * view.W;
              }
              if (m.y > view.H + 12) m.y = -12;
              if (m.x < -12) m.x = view.W + 12;
              if (m.x > view.W + 12) m.x = -12;
            }
            const dl = Math.hypot(m.x - light.x, m.y - light.y);
            bctx.globalAlpha = m.a * (0.28 + 0.72 * Math.exp(-(dl * dl) / (2 * sig * sig)));
            bctx.drawImage(moteSprite, m.x - m.r, m.y - m.r, m.r * 2, m.r * 2);
          }
          bctx.globalAlpha = 1;
        }
      }

      // 7. 前景能量粒子 & 涟漪 Canvas（无粒子时零绘制）
      const fctx = safeGet2dContext(frontCanvasRef.current);
      if (fctx && frontCanvasRef.current) {
        const sparks = sparksRef.current;
        const rings = ringsRef.current;
        const flags = canvasFlagRef.current;
        if (sparks.length === 0 && rings.length === 0) {
          if (!flags.frontClean) {
            fctx.setTransform(1, 0, 0, 1, 0, 0);
            fctx.clearRect(0, 0, frontCanvasRef.current.width, frontCanvasRef.current.height);
            flags.frontClean = true;
          }
        } else {
          flags.frontClean = false;
          fctx.setTransform(flags.dpr, 0, 0, flags.dpr, 0, 0);
          fctx.clearRect(0, 0, view.W, view.H);
          fctx.lineCap = "round";
          const k = themeRef.current === "dark" ? 0.65 : 1;
          const bez = (s: Spark, t: number) => {
            const u = 1 - t;
            return {
              x: u * u * s.x0 + 2 * u * t * s.cx + t * t * s.x1,
              y: u * u * s.y0 + 2 * u * t * s.cy + t * t * s.y1,
            };
          };
          for (let i = sparks.length - 1; i >= 0; i--) {
            const s = sparks[i];
            s.t += dt;
            if (s.t < 0) continue;
            const p = Math.min(1, s.t / s.dur);
            const e = easeInOutCubic(p);
            const fade = (p > 0.92 ? (1 - p) / 0.08 : 1) * Math.min(1, p * 8);
            const head = bez(s, e);
            const tail = bez(s, Math.max(0, e - 0.075));
            const grad = fctx.createLinearGradient(tail.x, tail.y, head.x, head.y);
            grad.addColorStop(0, `rgba(${s.rgb},0)`);
            grad.addColorStop(1, `rgba(${s.rgb},${(0.42 * fade * k).toFixed(3)})`);
            fctx.globalAlpha = 1;
            fctx.strokeStyle = grad;
            fctx.lineWidth = s.size * 1.15;
            fctx.beginPath();
            fctx.moveTo(tail.x, tail.y);
            fctx.lineTo(head.x, head.y);
            fctx.stroke();

            const sp = spritesRef.current[s.rgb];
            if (sp) {
              fctx.globalAlpha = fade * 0.36 * k;
              fctx.drawImage(sp, head.x - s.size * 1.3, head.y - s.size * 1.3, s.size * 2.6, s.size * 2.6);
            }
            if (p >= 1) {
              s.onArrive?.();
              rings.push({ x: s.x1, y: s.y1, t: 0, rgb: s.ringRgb });
              sparks.splice(i, 1);
            }
          }
          for (let i = rings.length - 1; i >= 0; i--) {
            const r = rings[i];
            r.t += dt;
            const p = r.t / 0.3;
            if (p >= 1) {
              rings.splice(i, 1);
              continue;
            }
            fctx.strokeStyle = `rgba(${r.rgb},1)`;
            fctx.globalAlpha = (1 - p) * 0.28 * k;
            fctx.lineWidth = 2 * (1 - p) + 0.4;
            fctx.beginPath();
            fctx.arc(r.x, r.y, 3 + p * 14, 0, TAU);
            fctx.stroke();
          }
          fctx.globalAlpha = 1;
        }
      }

      rafId = window.requestAnimationFrame(tick);
    };

    rafId = window.requestAnimationFrame(tick);
    return () => {
      window.cancelAnimationFrame(rafId);
      window.removeEventListener("pointermove", onPointerMove);
      document.removeEventListener("pointerleave", onPointerLeave);
      window.removeEventListener("resize", onResize);
    };
  }, [measureScene]);

  // 顶部状态短语
  const answer = useMemo(() => {
    if (loading) return "正在数蛋…";
    if (loadError) return "孵化舱信号不好，先重试或直接进入。";
    if (hiddenByUser) return "你把所有平台的封面蛋都藏起来了，去各平台设置里可以再摆出来。";
    if (stats.accountCount === 0) return "巢里还没蛋，先去各平台导入账号。";
    if (stats.total === 0) return "今天没有需要签到的蛋。";
    if (stats.ready === 0 && stats.unboxCount > 0) {
      return stats.rewardUnboxCount > 0
        ? `后台已帮你领好 ${stats.claimed} 枚蛋，亲手敲开今日金银铜盲盒吧！`
        : `今日无蛋可领，剩下 ${stats.unboxCount} 枚蛋也可以敲开解闷。`;
    }
    if (stats.ready === 0 && stats.unboxCount === 0 && stats.claimed > 0) {
      return haulSummary
        ? `领完了！今日孵化舱满员运转 · ${haulSummary}`
        : "领完了！今日孵化舱满员运转。";
    }
    if (stats.claimed === 0) {
      return stats.ready === 0
        ? "空壳也敲完啦，点空壳可以看各平台额度。"
        : `一枚都没领，${stats.ready} 枚蛋在等你下手。`;
    }
    if (stats.unboxCount > 0) {
      return `还有 ${stats.ready} 枚待领，另有 ${stats.unboxCount} 枚已代领等你敲开。`;
    }
    return `还有 ${stats.ready} 枚蛋没领，已入袋 ${stats.claimed} 枚。`;
  }, [loading, loadError, hiddenByUser, stats, haulSummary]);

  const ctaDisabled =
    busy || crackingAll || loading || (stats.autoReady === 0 && stats.unboxCount === 0);
  const ctaText = busy
    ? "孵化中…"
    : crackingAll
      ? "敲蛋中…"
      : loading
        ? "一键领蛋"
        : stats.autoReady > 0 && stats.unboxCount > 0
          ? `一键领并敲蛋（${stats.autoReady + stats.unboxCount}）`
          : stats.autoReady > 0
            ? `一键领蛋（${stats.autoReady}）`
            : stats.unboxCount > 0
              ? `一键敲开今日收获（${stats.unboxCount}）`
              : "今日蛋已领完";

  const canReplay =
    ritualEnabled &&
    !loading &&
    !loadError &&
    !busy &&
    !crackingAll &&
    stats.unboxCount === 0 &&
    stats.crackedCount + stats.emptyShellCount > 0;

  const dateLabel = coverDateLabel();

  const cupBackD = `M${60 - CUP.rx} ${CUP.cy} A${CUP.rx} ${CUP.ry} 0 0 1 ${60 + CUP.rx} ${CUP.cy}`;
  const cupFrontD = `M${60 - CUP.rx} ${CUP.cy} A${CUP.rx} ${CUP.ry} 0 0 0 ${60 + CUP.rx} ${CUP.cy}`;

  // 逐字拆标题，保留精确 textContent === "今日的赛博鸡蛋，领了嘛？"
  let charIndex = 0;

  return (
    <div
      ref={coverRef}
      className={`launch${introActive ? " is-intro" : ""}${dropDone ? " drop-done" : ""}`}
    >
      <div className="cv-light" aria-hidden="true" />
      <div ref={keyLightRef} className="cv-key" aria-hidden="true" />
      <div className="cv-window" aria-hidden="true">
        <i />
        <i />
        <i />
        <i />
      </div>
      <div className="cv-vignette" aria-hidden="true" />
      <canvas ref={backCanvasRef} className="fx-canvas fx-back" aria-hidden="true" />
      <div className="cv-grain" aria-hidden="true" />

      <div className="launch-drag-bar" data-tauri-drag-region />
      <EggSharedDefs shellUrl={shellUrl} />

      <span className="cover-esc-hint" aria-hidden="true">
        <kbd>ESC</kbd>
        {onBack ? "返回原页面" : "进入主界面"}
      </span>

      <div className={`launch-inner ${isCompact ? "is-compact" : ""}`}>
        <header className="launch-head">
          <p className="launch-eyebrow">
            <i aria-hidden="true" />
            <span>CHECKINBOX · {dateLabel}</span>
            <i aria-hidden="true" />
          </p>
          <h1 className="launch-title">
            {TITLE_PARTS.map((part, pi) => {
              const chars = [...part.text].map((ch) => {
                const idx = charIndex++;
                return (
                  <span
                    className="ch"
                    key={`${pi}-${idx}`}
                    style={{ "--ci": idx } as CSSProperties}
                  >
                    {ch}
                  </span>
                );
              });
              return part.highlight ? (
                <span className="launch-hl" key={`hl-${pi}`}>
                  {chars}
                </span>
              ) : (
                <span key={`tx-${pi}`}>{chars}</span>
              );
            })}
          </h1>
          <p className="launch-answer" role="status">
            {answer}
          </p>
        </header>

        {loadError && (
          <div className="launch-error" role="alert">
            <span>账号与积分加载失败：{loadError}</span>
            <button className="launch-retry" onClick={onRetry}>
              重试
            </button>
          </div>
        )}

        <div className="stage">
          <div ref={tray3dRef} className="tray-3d">
            <div
              ref={stackRef}
              className={`tray-stack egg-row ${isCompact ? "is-compact" : ""}`}
            >
              {allGroups.length === 0 && !loading && !loadError && (
                <p className="launch-empty">巢里还没蛋 —— 进入应用后从本机客户端导入账号。</p>
              )}
              {hiddenByUser && !loading && (
                <p className="launch-empty">
                  所有平台的蛋已在封面隐藏。点侧栏 Agents 旁的眼睛图标可恢复显示。
                </p>
              )}
              {loading ? (
                <div className="egg-tray">
                  <div className="tray-shadow" />
                  <div className="tray-slab" />
                  {[0, 1, 2, 3, 4].map((i) => (
                    <div
                      key={i}
                      className="egg-pod egg-slot is-loading"
                      style={{ "--i": i } as CSSProperties}
                    >
                      <div className="egg-visual">
                        <svg className="egg-svg" viewBox="0 0 120 150" aria-hidden="true">
                          <ellipse cx="60" cy={CUP.cy} rx={CUP.rx} ry={CUP.ry} fill="url(#eg-cup)" />
                          <path d={cupBackD} fill="none" stroke="var(--cup-back)" strokeWidth="1.6" />
                          <ellipse
                            className="cup-lamp lamp-warm"
                            cx="60"
                            cy={CUP.cy + 1}
                            rx="34"
                            ry="10"
                            fill="url(#eg-lamp)"
                          />
                          <path d={cupFrontD} fill="none" stroke="var(--cup-rim)" strokeWidth="1.3" />
                        </svg>
                      </div>
                      <div className="egg-label">
                        <span className="egg-status">待孵化</span>
                      </div>
                    </div>
                  ))}
                </div>
              ) : (
                (() => {
                  let slotIdx = 0;
                  return rows.map((row, rowIdx) => (
                    <div key={rowIdx} className="egg-tray">
                      <div className="tray-shadow" />
                      <div className="tray-slab" />
                      {row.map((g) => {
                        const i = slotIdx++;
                        const pid = g.provider.id;
                        const meta = eggMetaById.get(pid);
                        const state: EggState = meta?.state ?? "wait";
                        const tier: EggTier = meta?.tier ?? "bronze";
                        const tierMeta = EGG_TIER_META[tier];
                        const claimed = meta?.claimed ?? 0;
                        const claimable = meta?.claimable ?? 0;
                        const icon = agentIcon(pid);
                        const pad = iconNeedsPad(pid);
                        const medSize = pad ? 24.4 : 30.2;
                        const stamp = g.provider.name.slice(0, 2).toUpperCase();
                        const hasEgg = state !== "loading";
                        const isCharging = chargingIds.has(pid) || (busy && state === "ready");
                        const isCracking = crackingIds.has(pid);
                        const floatPop = floatPops[pid];

                        const statusText =
                          state === "emptyShell"
                            ? meta?.mode === "manual"
                              ? "漏领 · 空壳"
                              : "空蛋壳"
                            : state === "unbox" && meta?.base !== "done"
                              ? meta?.base === "none"
                                ? "无每日福利"
                                : meta?.mode === "manual"
                                  ? "今日未领"
                                  : "今日无可领"
                              : state === "done" || state === "unbox"
                                ? `已领 ${claimed}/${g.accounts.length}`
                                : state === "ready"
                                  ? `${claimable} 枚待领`
                                  : state === "manual"
                                    ? `${claimable} 枚待领取`
                                    : state === "none"
                                      ? "无每日福利"
                                      : state === "empty"
                                        ? "空巢"
                                        : state === "error"
                                          ? "读取失败"
                                          : "今日无可领";

                        const onEggClick = () => {
                          if (state === "unbox") {
                            crackUnboxEgg(pid);
                          } else if (state === "manual") {
                            nudgeManualEgg(pid);
                          } else if (state === "ready" && !busy) {
                            handleClaimProvider(pid);
                          } else if (state !== "loading") {
                            onOpenProvider(pid);
                          }
                        };

                        const medallion = (
                          <g className="shell-medallion">
                            <circle cx="60.5" cy="101.2" r="16.5" fill="var(--medallion-shadow)" />
                            <circle
                              cx="60"
                              cy="100"
                              r="16.2"
                              fill="var(--medallion-bg)"
                              stroke="var(--medallion-rim)"
                              strokeWidth="1.2"
                            />
                            {icon ? (
                              <image
                                href={icon}
                                x={60 - medSize / 2}
                                y={100 - medSize / 2}
                                width={medSize}
                                height={medSize}
                                clipPath={`url(#${pad ? "eg-med-pad-clip" : "eg-med-clip"})`}
                                preserveAspectRatio="xMidYMid meet"
                              />
                            ) : (
                              <text
                                x="60"
                                y="103.5"
                                textAnchor="middle"
                                fontFamily="ui-monospace, SF Mono, Menlo, monospace"
                                fontSize="10.2"
                                fontWeight="750"
                                fill={g.provider.accent}
                              >
                                {stamp}
                              </text>
                            )}
                            <circle cx="60" cy="100" r="15.5" fill="url(#eg-med-sheen)" />
                            <circle
                              cx="60"
                              cy="100"
                              r="16.2"
                              fill="none"
                              stroke="rgba(70,46,20,0.12)"
                              strokeWidth="0.5"
                            />
                          </g>
                        );

                        const podClasses = [
                          "egg-pod",
                          "egg-slot",
                          `is-${state}`,
                          `tier-${tier}`,
                          busy && state === "ready" ? "is-hatching" : "",
                          isCharging ? "phase-charge" : "",
                          isCracking ? "phase-crack" : "",
                        ]
                          .filter(Boolean)
                          .join(" ");

                        return (
                          <div
                            key={pid}
                            ref={(el) => {
                              if (!el) {
                                eggMapRef.current.delete(pid);
                                return;
                              }
                              const existing = eggMapRef.current.get(pid);
                              const svg = el.querySelector<SVGSVGElement>(".egg-svg");
                              const liftEl = el.querySelector<SVGGElement>(".egg-lift");
                              const capEl = el.querySelector<SVGGElement>(".shell-cap");
                              const fragLayer = el.querySelector<SVGGElement>(".frag-layer");
                              const crackEl = el.querySelector<SVGUseElement>(".egg-crack");
                              if (existing) {
                                existing.el = el;
                                existing.svg = svg;
                                existing.liftEl = liftEl;
                                existing.capEl = capEl;
                                existing.fragLayer = fragLayer;
                                existing.crackEl = crackEl;
                                existing.state = state;
                              } else {
                                eggMapRef.current.set(pid, {
                                  id: pid,
                                  el,
                                  svg,
                                  liftEl,
                                  capEl,
                                  fragLayer,
                                  crackEl,
                                  cx: 0,
                                  cy: 0,
                                  lift: 0,
                                  liftV: 0,
                                  lean: 0,
                                  leanV: 0,
                                  hover: false,
                                  charging: false,
                                  state,
                                });
                              }
                            }}
                            className={podClasses}
                            style={
                              {
                                "--egg-accent": g.provider.accent,
                                "--i": i,
                              } as CSSProperties
                            }
                            onMouseEnter={(e) => {
                              const rt = eggMapRef.current.get(pid);
                              if (rt) {
                                rt.hover = true;
                                e.currentTarget.classList.add("is-hover");
                                if (motionOk && hasEgg) {
                                  e.currentTarget.classList.remove("sheen-run");
                                  void e.currentTarget.offsetWidth;
                                  e.currentTarget.classList.add("sheen-run");
                                }
                              }
                            }}
                            onMouseLeave={(e) => {
                              const rt = eggMapRef.current.get(pid);
                              if (rt) {
                                rt.hover = false;
                                e.currentTarget.classList.remove("is-hover");
                              }
                            }}
                          >
                            <div
                              className={`egg-visual${state !== "loading" ? " clickable" : ""}`}
                              onClick={onEggClick}
                              title={
                                state === "unbox"
                                  ? meta?.base === "done"
                                    ? `${g.provider.name}（已代领，点击敲开今日盲盒）`
                                    : `${g.provider.name}（${
                                        meta?.base === "none"
                                          ? "无每日福利"
                                          : meta?.mode === "manual"
                                            ? "手动福利今日未领到"
                                            : "今日无可领"
                                      }，点击敲开看看）`
                                  : state === "emptyShell"
                                    ? meta?.mode === "manual"
                                      ? `${g.provider.name}（漏领 · 空壳，点击去平台查看/领取）`
                                      : `${g.provider.name}（空蛋壳 · 点击查看平台）`
                                    : state === "manual"
                                      ? `${g.provider.name}（手动福利还没领 · 点击前往领取，领到后可敲金蛋）`
                                      : state === "none"
                                        ? `${g.provider.name}（无每日福利 · 空壳，点击查看额度）`
                                        : g.provider.name
                              }
                            >
                              {floatPop && (
                                <span
                                  key={floatPop.id}
                                  className={`egg-float-pop ${floatPop.tier ? EGG_TIER_META[floatPop.tier].chipClass : "egg-pop-empty"}`}
                                  aria-hidden="true"
                                >
                                  {floatPop.text}
                                </span>
                              )}
                              <svg className="egg-svg" viewBox="0 0 120 150" aria-hidden="true">
                                <ellipse cx="60" cy={CUP.cy} rx={CUP.rx} ry={CUP.ry} fill="url(#eg-cup)" />
                                <ellipse
                                  className="cup-well"
                                  cx="60"
                                  cy={CUP.cy - 0.8}
                                  rx={CUP.rx - 4.5}
                                  ry={CUP.ry - 2.6}
                                  fill="url(#eg-cup-well)"
                                />
                                <path className="cup-back-lip" d={cupBackD} fill="none" stroke="url(#eg-cup-lip)" strokeWidth="1.6" />
                                <ellipse
                                  className="cup-lamp lamp-warm"
                                  cx="60"
                                  cy={CUP.cy + 1}
                                  rx="34"
                                  ry="10"
                                  fill="url(#eg-lamp)"
                                />
                                <ellipse
                                  className="cup-lamp lamp-err"
                                  cx="60"
                                  cy={CUP.cy + 1}
                                  rx="34"
                                  ry="10"
                                  fill="url(#eg-lamp-err)"
                                />
                                <ellipse
                                  className="cup-lamp lamp-cool"
                                  cx="60"
                                  cy={CUP.cy + 1}
                                  rx="34"
                                  ry="10"
                                  fill="url(#eg-lamp-cool)"
                                />

                                {hasEgg ? (
                                  state === "empty" ? (
                                    <>
                                      <ellipse
                                        className="egg-contact"
                                        cx="64"
                                        cy="123"
                                        rx="25"
                                        ry="6.5"
                                        fill="var(--egg-ao)"
                                        opacity="0.72"
                                      />
                                      <g clipPath="url(#eg-cupfront-clip)">
                                        <g className="egg-lift">
                                          <g className="egg-wobble">
                                            <g className="egg-ghost-shell">
                                              <use href="#eg-path" className="ghost-shell-fill" />
                                              <use href="#eg-path" className="ghost-shell-stroke" />
                                            </g>
                                            {medallion}
                                          </g>
                                        </g>
                                      </g>
                                    </>
                                  ) : (
                                    <>
                                    <ellipse
                                      className="cup-bloom"
                                      cx="60"
                                      cy={CUP.cy + 3}
                                      rx="56"
                                      ry="19"
                                      fill="url(#eg-bloom)"
                                    />
                                    <ellipse
                                      className="hatch-flash"
                                      cx="60"
                                      cy="84"
                                      rx="38"
                                      ry="46"
                                      fill={`url(#${tierMeta.flashGradId})`}
                                    />
                                    <ellipse
                                      className="egg-contact"
                                      cx="64"
                                      cy="123"
                                      rx="25"
                                      ry="6.5"
                                      fill="var(--egg-ao)"
                                      opacity="0.72"
                                    />
                                    <g clipPath="url(#eg-cupfront-clip)">
                                      <g className="egg-lift">
                                        <g className="egg-wobble">
                                          <g clipPath="url(#eg-clip)">
                                            <use
                                              href="#eg-inner-path"
                                              fill={state === "none" || state === "emptyShell" ? "url(#eg-inner-hollow)" : "url(#eg-inner)"}
                                            />
                                            {(state === "none" || state === "emptyShell") && (
                                              <ellipse
                                                className="hollow-depth"
                                                cx="60"
                                                cy="78"
                                                rx="24"
                                                ry="5.5"
                                                fill="var(--hollow-inner-b)"
                                                opacity="0.42"
                                              />
                                            )}
                                            <use
                                              className="inner-shell-rim"
                                              href="#eg-inner-path"
                                              fill="none"
                                              stroke="var(--egg-inner-rim)"
                                              strokeWidth="0.85"
                                            />
                                          </g>
                                          <g className="egg-yolk">
                                            <circle
                                              className="yolk-glow"
                                              cx="60"
                                              cy="76"
                                              r="27"
                                              fill={`url(#${tierMeta.glowGradId})`}
                                            />
                                            <ellipse className="yolk-seat" cx="60" cy="72.5" rx="23" ry="6.6" fill="#fff" opacity="0.4" />
                                            <circle
                                              className="yolk-body"
                                              cx="60"
                                              cy="76"
                                              r="14.5"
                                              fill={`url(#${ritualEnabled ? tierMeta.yolkGradId : "eg-yolk"})`}
                                            />
                                            <g clipPath="url(#eg-yolk-clip)">
                                              <ellipse className="yolk-band" cx="60" cy="82" rx="19" ry="7" fill="url(#eg-yolk-band)" />
                                              <ellipse
                                                className="yolk-softbox"
                                                cx="54"
                                                cy="68.5"
                                                rx="8"
                                                ry="5"
                                                fill="url(#eg-yolk-spec)"
                                                transform="rotate(-20 54 68.5)"
                                              />
                                              <circle className="yolk-pinlight" cx="52.5" cy="67.8" r="1.15" fill="#fff" opacity="0.82" />
                                            </g>
                                            <circle
                                              className="yolk-rim"
                                              cx="60"
                                              cy="76"
                                              r="14.15"
                                              fill="none"
                                              stroke="var(--tier-rim)"
                                              strokeWidth="0.7"
                                            />
                                            <ellipse
                                              className="yolk-seat-rim"
                                              cx="60"
                                              cy="72.5"
                                              rx="23"
                                              ry="6.6"
                                              fill="none"
                                              stroke="var(--egg-inner-rim)"
                                              strokeOpacity="0.64"
                                              strokeWidth="0.8"
                                            />
                                            {ritualEnabled && tier === "gold" && (
                                              <>
                                                <path
                                                  className="yolk-sparkle s1"
                                                  d="M45 60.8 L45.65 62.35 L47.2 63 L45.65 63.65 L45 65.2 L44.35 63.65 L42.8 63 L44.35 62.35 Z"
                                                />
                                                <path
                                                  className="yolk-sparkle s2"
                                                  d="M74.5 62.2 L75.05 63.45 L76.3 64 L75.05 64.55 L74.5 65.8 L73.95 64.55 L72.7 64 L73.95 63.45 Z"
                                                />
                                              </>
                                            )}
                                          </g>
                                          <g className="egg-whole">
                                            <use href="#eg-stack" />
                                            <EggLightOverlay />
                                          </g>
                                          <g className="egg-bottom" clipPath="url(#eg-bottom-clip)">
                                            <use href="#eg-stack" />
                                            <EggLightOverlay />
                                          </g>
                                          {medallion}
                                          <g className="shell-cap">
                                            <g clipPath="url(#eg-cap-clip)">
                                              <use href="#eg-stack" />
                                            </g>
                                          </g>
                                          <g clipPath="url(#eg-clip)">
                                            <use href="#eg-crack-path" className="egg-shell-edge" />
                                            <use href="#eg-crack-path" className="egg-crack" />
                                          </g>
                                        </g>
                                      </g>
                                    </g>
                                  </>
                                  )
                                ) : (
                                  <>
                                    <ellipse
                                      cx="60"
                                      cy={CUP.cy + 2}
                                      rx="20"
                                      ry="4.5"
                                      fill="none"
                                      stroke="var(--line-2)"
                                      strokeDasharray="2 3"
                                    />
                                    {icon && (
                                      <g className="cup-ghost-icon" opacity="0.48">
                                        <circle
                                          cx="60"
                                          cy={CUP.cy - 2}
                                          r="12.5"
                                          fill="var(--medallion-bg)"
                                          stroke="var(--line-2)"
                                          strokeWidth="0.8"
                                        />
                                        <image
                                          href={icon}
                                          x={60 - (pad ? 8.75 : 10.75)}
                                          y={CUP.cy - 2 - (pad ? 8.75 : 10.75)}
                                          width={pad ? 17.5 : 21.5}
                                          height={pad ? 17.5 : 21.5}
                                          preserveAspectRatio="xMidYMid meet"
                                        />
                                      </g>
                                    )}
                                  </>
                                )}

                                <path className="cup-front-depth" d={cupFrontD} fill="none" stroke="var(--cup-back)" strokeWidth="3.2" opacity="0.36" />
                                <path className="cup-front-lip" d={cupFrontD} fill="none" stroke="url(#eg-cup-lip)" strokeWidth="1.35" />
                                <ellipse className="tray-ripple" cx="60" cy={CUP.cy} rx={CUP.rx} ry={CUP.ry} />
                                <ellipse className="tray-ripple two" cx="60" cy={CUP.cy} rx={CUP.rx} ry={CUP.ry} />
                                <g className="frag-layer" />
                              </svg>
                            </div>

                            <div className="egg-label">
                              <strong className="egg-name" title={g.provider.name}>
                                {g.provider.name}
                              </strong>
                              <span className="egg-status">
                                {(state === "ready" || state === "unbox") && (
                                  <span className="dot" aria-hidden="true" />
                                )}
                                {statusText}
                              </span>
                              <div className="egg-action-slot">
                                {state === "unbox" && (
                                  <button
                                    type="button"
                                    className="egg-claim unbox"
                                    disabled={isCharging || crackingAll}
                                    onClick={() => crackUnboxEgg(pid)}
                                  >
                                    敲开
                                  </button>
                                )}
                                {state === "ready" && (
                                  <button
                                    type="button"
                                    className="egg-claim"
                                    disabled={busy}
                                    onClick={() => handleClaimProvider(pid)}
                                  >
                                    领
                                  </button>
                                )}
                                {state === "manual" && (
                                  <button
                                    type="button"
                                    className="egg-claim manual"
                                    onClick={() => onOpenProvider(pid)}
                                  >
                                    去领取
                                  </button>
                                )}
                                {state === "empty" && (
                                  <button
                                    type="button"
                                    className="egg-claim manual"
                                    onClick={() => onOpenProvider(pid)}
                                  >
                                    去导入
                                  </button>
                                )}
                                {state === "done" &&
                                  (ritualEnabled ? (
                                    <button
                                      type="button"
                                      className={`egg-chip egg-tier-chip ${tierMeta.chipClass}`}
                                      title={`今日开出${tierMeta.label} · 点击查看账号`}
                                      onClick={() => onOpenProvider(pid)}
                                    >
                                      <i aria-hidden="true" />
                                      {tierMeta.label}
                                    </button>
                                  ) : (
                                    <button
                                      type="button"
                                      className="egg-chip egg-chip-ok"
                                      onClick={() => onOpenProvider(pid)}
                                    >
                                      已入袋
                                    </button>
                                  ))}
                                {state === "emptyShell" &&
                                  (meta?.mode === "manual" ? (
                                    <button
                                      type="button"
                                      className="egg-claim manual"
                                      onClick={() => onOpenProvider(pid)}
                                    >
                                      去领取
                                    </button>
                                  ) : (
                                    <span className="egg-chip egg-chip-dim">
                                      {meta?.base === "none" ? "仅查看额度" : "明日再来"}
                                    </span>
                                  ))}
                                {state === "wait" && (
                                  <span className="egg-chip egg-chip-dim">明日再来</span>
                                )}
                                {state === "none" && (
                                  <span className="egg-chip egg-chip-dim">仅查看额度</span>
                                )}
                                {state === "error" && (
                                  <button
                                    type="button"
                                    className="egg-claim manual"
                                    onClick={onRetry}
                                  >
                                    重试
                                  </button>
                                )}
                              </div>
                            </div>
                          </div>
                        );
                      })}
                    </div>
                  ));
                })()
              )}
            </div>
          </div>
        </div>

        <div className="launch-stats">
          <div className="launch-stat launch-stat-gauge">
            <div className="gauge-wrap live" aria-hidden="true">
              <svg className="gauge-svg" viewBox="0 0 56 56">
                <path className="gauge-track" d="M 13.8 42.2 A 20 20 0 1 1 42.2 42.2" />
                <path
                  ref={gaugeFillRef}
                  className="gauge-fill"
                  d="M 13.8 42.2 A 20 20 0 1 1 42.2 42.2"
                  style={{ strokeDashoffset: (120 - 120 * (stats.pct / 100)).toFixed(2) }}
                />
                <circle
                  ref={gaugeHeadRef}
                  className="gauge-head"
                  r="2.5"
                  cx={(28 + 20 * Math.cos(((135 + 270 * (stats.pct / 100)) * Math.PI) / 180)).toFixed(2)}
                  cy={(28 + 20 * Math.sin(((135 + 270 * (stats.pct / 100)) * Math.PI) / 180)).toFixed(2)}
                />
              </svg>
              <span ref={gaugePctRef} className="gauge-center">
                {stats.pct}%
              </span>
            </div>
            <div className="launch-stat-copy">
              <b className="num">{shownClaimed}</b>
              <span className="stat-label">/ {stats.total} 枚已领</span>
            </div>
          </div>
          <div className="launch-stat points" ref={pointsAnchorRef}>
            <OdometerPoints
              value={todayPoints}
              pulse={pointsPulse}
              delta={pointsDelta}
              motionOk={motionOk}
            />
            <span className="stat-label">今日积分</span>
          </div>
          <div className="launch-stat ready">
            <b className="num">{shownReady}</b>
            <span className="stat-label">
              {stats.ready > 0 ? "枚待领" : stats.unboxCount > 0 ? "枚待敲开" : "枚待领"}
            </span>
          </div>
        </div>

        <div className="launch-actions">
          <button
            type="button"
            className={`launch-cta${busy || crackingAll ? " is-busy" : ""}`}
            disabled={ctaDisabled}
            onClick={handleMainCta}
          >
            <svg className="cta-egg" viewBox="0 0 24 30" aria-hidden="true">
              <path
                d="M12 1.5C17.5 1.5 22 10 22 17.4 22 24 17.6 28.5 12 28.5S2 24 2 17.4C2 10 6.5 1.5 12 1.5Z"
                fill="currentColor"
              />
            </svg>
            {ctaText}
          </button>
          {canReplay && (
            <button
              type="button"
              className="launch-replay"
              onClick={handleReplay}
              title="纯视觉重演敲蛋盲盒，不重复请求签到接口"
            >
              再敲一遍
            </button>
          )}
          <button type="button" className="launch-enter" onClick={onBack ?? onEnter}>
            {onBack ? "返回原页面" : "进入 CheckinBox"} →
          </button>
        </div>

        <p className="launch-foot">
          {ritualEnabled
            ? "点蛋即领 / 敲开盲盒与空壳蛋 · 后台自动签到照常进行 · Esc 直接进入"
            : "点蛋即领 · 进入主界面不影响后台自动签到与同步 · Esc 直接进入"}
        </p>
      </div>

      <canvas ref={frontCanvasRef} className="fx-canvas fx-front" aria-hidden="true" />
    </div>
  );
}
