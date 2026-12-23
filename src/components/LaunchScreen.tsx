import { useEffect, useMemo, useRef, useState } from "react";
import { agentVisibilityOf, type AgentGroup, type AgentVisibility, type Overview } from "../lib/types";
import { buildGroups, checkinProgress } from "../lib/groups";
import { fmtPoints } from "../lib/api";
import { agentIcon, iconNeedsPad } from "../lib/agentIcons";
import { prefersReducedMotionNow, useTheme, type ResolvedTheme } from "../lib/theme";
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
}

type EggState = "loading" | "done" | "ready" | "manual" | "wait" | "none" | "empty" | "error";

const EGG = { cx: 60, cy: 86, a: 31, b: 45, k: 0.12, crackY: 72, ryC: 7.2 };
const CUP = { cy: 116, rx: 40, ry: 12.5 };

const FRAGS = [
  { x: 38, y: 74, dx: -16, up: -14, dy: 34, r: -160 },
  { x: 47, y: 79, dx: -8, up: -20, dy: 40, r: 120 },
  { x: 58, y: 80, dx: 3, up: -24, dy: 44, r: -90 },
  { x: 68, y: 79, dx: 12, up: -18, dy: 40, r: 140 },
  { x: 78, y: 76, dx: 20, up: -12, dy: 34, r: -130 },
  { x: 84, y: 72, dx: 26, up: -8, dy: 28, r: 100 },
];

const f1 = (n: number) => Math.round(n * 100) / 100;

function eggHalfWidth(y: number): number {
  const c = (EGG.cy - y) / EGG.b;
  if (Math.abs(c) >= 1) return 0;
  return EGG.a * Math.sqrt(1 - c * c) * (1 - EGG.k * c);
}

/** 确定性伪随机，保证蛋壳细斑位置稳定不闪烁 */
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
    const t = (i / 144) * Math.PI * 2;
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
    const ctx = cv.getContext("2d");
    if (!ctx) return null;
    ctx.scale(scale, scale);

    const isDark = theme === "dark";
    const pal = isDark
      ? {
          hi: "#f7efe2",
          mid: "#dccab0",
          lo: "#8c7558",
          shade: "rgba(28,16,4,0.48)",
          ao: "rgba(0,0,0,0.68)",
          rim: "rgba(255,214,160,0.34)",
          speck: "rgba(72,44,18,",
        }
      : {
          hi: "#fffdf9",
          mid: "#f6ecdd",
          lo: "#d9c2a1",
          shade: "rgba(118,78,36,0.22)",
          ao: "rgba(74,48,20,0.46)",
          rim: "rgba(255,255,255,0.75)",
          speck: "rgba(108,72,40,",
        };

    ctx.save();
    ctx.beginPath();
    for (let i = 0; i <= 144; i++) {
      const t = (i / 144) * Math.PI * 2;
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
    for (let i = 0; i < 18; i++) {
      const mx = 30 + rand() * 60;
      const my = 42 + rand() * 88;
      const mr = 8 + rand() * 16;
      const mg = ctx.createRadialGradient(mx, my, 0, mx, my, mr);
      mg.addColorStop(0, `${pal.speck}${(0.035 + rand() * 0.035).toFixed(3)})`);
      mg.addColorStop(1, `${pal.speck}0)`);
      ctx.fillStyle = mg;
      ctx.beginPath();
      ctx.arc(mx, my, mr, 0, Math.PI * 2);
      ctx.fill();
    }

    for (let i = 0; i < 95; i++) {
      const sx = 28 + rand() * 64;
      const sy = 42 + rand() * 88;
      const sr = 0.35 + rand() * 0.65;
      ctx.fillStyle = `${pal.speck}${(0.06 + rand() * 0.14).toFixed(3)})`;
      ctx.beginPath();
      ctx.arc(sx, sy, sr, 0, Math.PI * 2);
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

    ctx.strokeStyle = pal.rim;
    ctx.lineWidth = 4;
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
    ctx.arc(0, 0, 17, 0, Math.PI * 2);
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
    ctx.arc(0, 0, 6, 0, Math.PI * 2);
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

/** 每日福利获取方式；缺省按 supportsClaim 兜底（老数据 / 测试桩） */
function claimModeOf(group: AgentGroup) {
  return group.provider.claimMode ?? (group.provider.supportsClaim ? "auto" : "manual");
}

function eggStateOf(group: AgentGroup, loading: boolean): EggState {
  if (loading) return "loading";
  if (group.accounts.length === 0) return "empty";
  if (group.accounts.every((a) => !!a.error)) return "error";
  if (claimModeOf(group) === "none") return "none";
  if (group.claimableCount > 0) return group.provider.supportsClaim ? "ready" : "manual";
  if (group.claimedToday > 0) return "done";
  return "wait";
}

function eggStatusText(group: AgentGroup, state: EggState): string {
  switch (state) {
    case "loading":
      return "待孵化";
    case "done":
      return `已领 ${group.claimedToday}/${group.accounts.length}`;
    case "ready":
      return `${group.claimableCount} 枚待领`;
    case "manual":
      return `${group.claimableCount} 枚待领取`;
    case "none":
      return "无每日福利";
    case "empty":
      return "空巢";
    case "error":
      return "读取失败";
    default:
      return "今日无可领";
  }
}

function coverDateLabel(): string {
  const d = new Date();
  const wk = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"][d.getDay()];
  return `${String(d.getMonth() + 1).padStart(2, "0")}/${String(d.getDate()).padStart(2, "0")} ${wk}`;
}

/**
 * 启动页「今日的赛博鸡蛋，领了嘛？」（v0.3 晨光蛋托 · 蛋壳嵌章版）。
 *
 * 每个平台一枚坐进蛋托杯坑的真实质感蛋，下蛋壳嵌入官方 Agent 瓷釉圆章：
 * - 已领：裂壳金蛋黄 + 绿色状态
 * - 可领：暖光杯坑呼吸 + 轻摇 + 点击领蛋（状态翻转时自动触发破壳飞盖与能量弧线）
 * - 需手动 / 空巢 / 异常：对应清晰状态与快捷入口
 */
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
}: Props) {
  const { resolved: theme } = useTheme();
  const shellBitmap = useMemo(() => getEggShellBitmap(theme), [theme]);

  const loading = !overview;
  const groups = overview ? buildGroups(overview) : [];
  const visibleGroups = groups.filter(
    (g) => agentVisibilityOf(visibility, g.provider.id).launch
  );
  const autoReady = groups
    .filter((g) => g.provider.supportsClaim)
    .reduce((s, g) => s + g.claimableCount, 0);
  const claimableTotal = groups.reduce((s, g) => s + g.claimableCount, 0);
  // 与首页 / 顶栏同一口径：只统计应签账号
  const progress = checkinProgress(groups);
  const claimedCount = progress.claimed;
  const totalCount = progress.total;
  const pct = totalCount > 0 ? progress.pct : loading ? 0 : 100;
  const gaugeOffset = Math.round(120 - (120 * pct) / 100);

  const launchRef = useRef<HTMLDivElement>(null);
  const ptsRef = useRef<HTMLElement>(null);
  const prevStatesRef = useRef<Record<string, EggState>>({});
  const [crackingIds, setCrackingIds] = useState<Record<string, boolean>>({});
  const [pointsPulse, setPointsPulse] = useState(false);
  const { display: animatedTodayPoints, charging: todayPointsCharging } = useCountUp(
    overview?.todayPoints ?? 0
  );

  // 监测真实数据从 ready -> done 翻转，触发破壳飞盖 + 能量光点弧线飞入今日积分
  useEffect(() => {
    if (loading) return;
    const prev = prevStatesRef.current;
    const newlyDone: string[] = [];
    const nextMap: Record<string, EggState> = {};
    for (const g of visibleGroups) {
      const st = eggStateOf(g, false);
      nextMap[g.provider.id] = st;
      if (prev[g.provider.id] === "ready" && st === "done") {
        newlyDone.push(g.provider.id);
      }
    }
    prevStatesRef.current = nextMap;
    if (newlyDone.length === 0) return;

    setCrackingIds((cur) => {
      const copy = { ...cur };
      newlyDone.forEach((id) => {
        copy[id] = true;
      });
      return copy;
    });

    const reduceMotion = prefersReducedMotionNow();

    if (!reduceMotion && launchRef.current && ptsRef.current) {
      const ov = launchRef.current.getBoundingClientRect();
      const target = ptsRef.current.getBoundingClientRect();
      newlyDone.forEach((id, idx) => {
        const el = launchRef.current?.querySelector(`[data-egg-id="${id}"] .egg-svg`);
        if (!el || typeof el.getBoundingClientRect !== "function") return;
        const a = el.getBoundingClientRect();
        const x0 = a.left + a.width / 2 - ov.left;
        const y0 = a.top + a.height * 0.5 - ov.top;
        const x1 = target.left + target.width / 2 - ov.left;
        const y1 = target.top + target.height / 2 - ov.top;
        const cx = (x0 + x1) / 2 + (x0 < x1 ? -40 : 40);
        const cy = Math.min(y0, y1) - 70;
        const dot = document.createElement("span");
        dot.className = "cv-spark";
        launchRef.current?.appendChild(dot);
        const frames: Keyframe[] = [];
        for (let i = 0; i <= 16; i++) {
          const lt = i / 16;
          const t = lt < 0.5 ? 2 * lt * lt : 1 - Math.pow(-2 * lt + 2, 2) / 2;
          const x = (1 - t) * (1 - t) * x0 + 2 * (1 - t) * t * cx + t * t * x1;
          const y = (1 - t) * (1 - t) * y0 + 2 * (1 - t) * t * cy + t * t * y1;
          const s = i === 0 ? 0.4 : i === 16 ? 0.5 : 1;
          frames.push({
            transform: `translate(${x}px, ${y}px) scale(${s})`,
            opacity: i === 0 ? 0 : i === 16 ? 0.3 : 1,
          });
        }
        if (typeof dot.animate === "function") {
          const anim = dot.animate(frames, {
            duration: 540,
            delay: 160 + idx * 100,
            easing: "linear",
            fill: "forwards",
          });
          anim.onfinish = () => {
            dot.remove();
            setPointsPulse(true);
            window.setTimeout(() => setPointsPulse(false), 680);
          };
        } else {
          dot.remove();
        }
      });
    }

    const timer = window.setTimeout(() => {
      setCrackingIds((cur) => {
        const copy = { ...cur };
        newlyDone.forEach((id) => delete copy[id]);
        return copy;
      });
    }, 1150);
    return () => window.clearTimeout(timer);
  }, [loading, visibleGroups]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") (onBack ?? onEnter)();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onEnter, onBack]);

  const answer = loading
    ? "正在数蛋…"
    : loadError
      ? "孵化舱信号不好，先重试或直接进入。"
      : (overview?.accounts.length ?? 0) === 0
        ? "巢里还没蛋，先去各平台导入账号。"
        : totalCount === 0
          ? "今天没有需要签到的蛋。"
          : claimableTotal === 0 && claimedCount > 0
            ? "领完了！今日孵化舱满员运转。"
            : claimedCount === 0
              ? `一枚都没领，${claimableTotal} 枚蛋在等你下手。`
              : `还有 ${claimableTotal} 枚蛋没领，已入袋 ${claimedCount} 枚。`;

  // 1–6 枚单排常规蛋托；7–16 枚自动均衡拆成双排紧凑蛋托（如 13 枚 = 7 + 6），
  // 避免 13 枚被拆成 3 排把启动页上下文字挤压出视口；17 枚及以上按每排最多 8 枚分行。
  const trayRows = useMemo(() => {
    if (loading) return [];
    const n = visibleGroups.length;
    if (n === 0) return [];
    const rowCount = n <= 6 ? 1 : Math.ceil(n / 8);
    const perRow = Math.ceil(n / rowCount);
    const out: AgentGroup[][] = [];
    for (let r = 0; r < rowCount; r++) {
      out.push(visibleGroups.slice(r * perRow, r * perRow + perRow));
    }
    return out;
  }, [loading, visibleGroups]);

  const isCompact = trayRows.length > 1;
  const rowOffsets = useMemo(() => {
    const offsets: number[] = [];
    let acc = 0;
    for (const row of trayRows) {
      offsets.push(acc);
      acc += row.length;
    }
    return offsets;
  }, [trayRows]);

  return (
    <div className="launch" ref={launchRef}>
      <div className="launch-drag-bar" data-tauri-drag-region aria-hidden="true" />
      <span className="cover-esc-hint" aria-hidden="true">
        <kbd>ESC</kbd> {onBack ? "返回原页面" : "进入主界面"}
      </span>
      <div className="cv-light" aria-hidden="true" />
      <div className="cv-grain" aria-hidden="true" />

      {/* 共享几何与离屏 Canvas 蛋壳纹理 */}
      <svg width="0" height="0" style={{ position: "absolute" }} aria-hidden="true" focusable="false">
        <defs>
          <radialGradient id="eg-fallback-base" cx="0.36" cy="0.3" r="0.78">
            <stop offset="0" style={{ stopColor: "var(--egg-hi)" }} />
            <stop offset="0.52" style={{ stopColor: "var(--egg-mid)" }} />
            <stop offset="1" style={{ stopColor: "var(--egg-lo)" }} />
          </radialGradient>
          <linearGradient id="eg-inner" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0" style={{ stopColor: "var(--egg-inner-a)" }} />
            <stop offset="1" style={{ stopColor: "var(--egg-inner-b)" }} />
          </linearGradient>
          <radialGradient id="eg-yolk" cx="0.38" cy="0.32" r="0.7">
            <stop offset="0" style={{ stopColor: "var(--yolk-a)" }} />
            <stop offset="0.55" style={{ stopColor: "var(--yolk-b)" }} />
            <stop offset="1" style={{ stopColor: "var(--yolk-c)" }} />
          </radialGradient>
          <linearGradient id="eg-cup" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0" style={{ stopColor: "var(--cup-a)" }} />
            <stop offset="1" style={{ stopColor: "var(--cup-b)" }} />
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
          <linearGradient id="eg-med-sheen" x1="0" y1="0" x2="1" y2="1">
            <stop offset="0" stopColor="#ffffff" stopOpacity="0.58" />
            <stop offset="0.45" stopColor="#ffffff" stopOpacity="0.06" />
            <stop offset="1" stopColor="#000000" stopOpacity="0.08" />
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
            <circle cx="60" cy="99" r="10.2" />
          </clipPath>
          <clipPath id="eg-med-pad-clip">
            <circle cx="60" cy="99" r="9.4" />
          </clipPath>
          <path id="eg-inner-path" d={EGG_GEOM.innerD} />
          <path id="eg-crack-path" d={EGG_GEOM.crackD} />
          <g id="eg-stack">
            {shellBitmap ? (
              <image href={shellBitmap} x="0" y="0" width="120" height="150" />
            ) : (
              <use href="#eg-path" fill="url(#eg-fallback-base)" />
            )}
            <use href="#eg-path" fill="none" stroke="rgba(70,46,20,0.14)" strokeWidth="0.6" />
          </g>
        </defs>
      </svg>

      <div className={`launch-inner ${isCompact ? "is-compact" : ""}`}>
        <header className="launch-head">
          <p className="launch-eyebrow">
            <i aria-hidden="true" />
            <span>CHECKINBOX · {coverDateLabel()}</span>
            <i aria-hidden="true" />
          </p>
          <h1 className="launch-title">
            今日的<span className="launch-hl">赛博鸡蛋</span>，领了嘛？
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

        <div className={`tray-stack egg-row ${isCompact ? "is-compact" : ""}`}>
          {groups.length === 0 && !loading && (
            <p className="launch-empty">巢里还没蛋 —— 进入应用后从本机客户端导入账号。</p>
          )}
          {visibleGroups.length === 0 && groups.length > 0 && !loading && (
            <p className="launch-empty">
              所有平台的蛋已在封面隐藏。点侧栏 Agents 旁的眼睛图标可恢复显示。
            </p>
          )}

          {loading && (
            <div className="egg-tray">
              {[0, 1, 2, 3, 4].map((i) => (
                <div
                  key={`sk-${i}`}
                  className="egg-pod egg-slot is-loading"
                  style={{ ["--i" as string]: i }}
                >
                  <svg className="egg-svg" viewBox="0 0 120 150" aria-hidden="true">
                    <ellipse cx="60" cy={CUP.cy} rx={CUP.rx} ry={CUP.ry} fill="url(#eg-cup)" />
                    <path
                      d={`M${60 - CUP.rx} ${CUP.cy} A${CUP.rx} ${CUP.ry} 0 0 1 ${60 + CUP.rx} ${CUP.cy}`}
                      fill="none"
                      stroke="var(--cup-back)"
                      strokeWidth="1.6"
                    />
                    <ellipse className="cup-lamp lamp-warm" cx="60" cy={CUP.cy + 1} rx="34" ry="10" fill="url(#eg-lamp)" />
                    <path
                      d={`M${60 - CUP.rx} ${CUP.cy} A${CUP.rx} ${CUP.ry} 0 0 0 ${60 + CUP.rx} ${CUP.cy}`}
                      fill="none"
                      stroke="var(--cup-rim)"
                      strokeWidth="1.3"
                    />
                  </svg>
                  <span className="egg-label">
                    <span className="egg-status">待孵化</span>
                  </span>
                </div>
              ))}
            </div>
          )}

          {!loading &&
            trayRows.map((row, rIdx) => (
              <div
                key={`tray-${rIdx}`}
                className="egg-tray"
                style={{ animationDelay: `${rIdx * 80}ms` }}
              >
                {row.map((group, j) => {
                  const state = eggStateOf(group, false);
                  const pid = group.provider.id;
                  const icon = agentIcon(pid);
                  const pad = iconNeedsPad(pid);
                  const hasEgg = state !== "none" && state !== "empty";
                  const isHatching = busy && state === "ready";
                  const isCracking = !!crackingIds[pid];
                  const medSize = pad ? 15.6 : 19.6;
                  const medX = 60 - medSize / 2;
                  const medY = 99 - medSize / 2;
                  const stampTxt = group.provider.name.slice(0, 2).toUpperCase();

                  const onVisualClick = () => {
                    if (state === "ready" && !busy) onClaimProvider(pid);
                    else if (state === "manual" || state === "empty" || state === "done" || state === "wait") {
                      onOpenProvider(pid);
                    } else if (state === "error") {
                      onRetry();
                    }
                  };

                  return (
                    <div
                      key={pid}
                      data-egg-id={pid}
                      className={`egg-pod egg-slot is-${state} ${isHatching ? "is-hatching phase-charge" : ""} ${isCracking ? "phase-crack" : ""}`}
                      style={{
                        ["--egg-accent" as string]: group.provider.accent,
                        ["--i" as string]: (rowOffsets[rIdx] ?? 0) + j,
                      }}
                    >
                      <div
                        className={`egg-visual ${state !== "none" ? "clickable" : ""}`}
                        onClick={state !== "none" ? onVisualClick : undefined}
                        title={group.provider.name}
                      >
                        <svg className="egg-svg" viewBox="0 0 120 150" aria-hidden="true">
                          <ellipse cx="60" cy={CUP.cy} rx={CUP.rx} ry={CUP.ry} fill="url(#eg-cup)" />
                          <path
                            d={`M${60 - CUP.rx} ${CUP.cy} A${CUP.rx} ${CUP.ry} 0 0 1 ${60 + CUP.rx} ${CUP.cy}`}
                            fill="none"
                            stroke="var(--cup-back)"
                            strokeWidth="1.6"
                          />
                          <ellipse className="cup-lamp lamp-warm" cx="60" cy={CUP.cy + 1} rx="34" ry="10" fill="url(#eg-lamp)" />
                          <ellipse className="cup-lamp lamp-err" cx="60" cy={CUP.cy + 1} rx="34" ry="10" fill="url(#eg-lamp-err)" />
                          <ellipse className="cup-lamp lamp-cool" cx="60" cy={CUP.cy + 1} rx="34" ry="10" fill="url(#eg-lamp-cool)" />

                          {hasEgg ? (
                            <>
                              <ellipse
                                className="egg-contact"
                                cx="64"
                                cy="123"
                                rx="25"
                                ry="6.5"
                                style={{ fill: "var(--egg-ao)" }}
                                opacity="0.72"
                              />
                              <g clipPath="url(#eg-cupfront-clip)">
                                <g className="egg-lift">
                                  <g className="egg-wobble">
                                    <g clipPath="url(#eg-clip)">
                                      <use href="#eg-inner-path" fill="url(#eg-inner)" />
                                    </g>
                                    <g className="egg-yolk">
                                      <ellipse cx="60" cy="72.5" rx="23" ry="6.6" fill="#fff" opacity="0.55" />
                                      <circle cx="60" cy="76" r="14.5" fill="url(#eg-yolk)" />
                                      <ellipse
                                        cx="54.5"
                                        cy="69.5"
                                        rx="4.2"
                                        ry="2.6"
                                        fill="#fff"
                                        opacity="0.82"
                                        transform="rotate(-18 54.5 69.5)"
                                      />
                                      <ellipse
                                        cx="60"
                                        cy="72.5"
                                        rx="23"
                                        ry="6.6"
                                        fill="none"
                                        stroke="#fff"
                                        strokeOpacity="0.45"
                                        strokeWidth="0.8"
                                      />
                                    </g>
                                    <use href="#eg-stack" className="egg-whole" />
                                    <g clipPath="url(#eg-bottom-clip)">
                                      <use href="#eg-stack" />
                                    </g>
                                    {/* 蛋壳瓷釉嵌章：位于裂纹下方，破壳飞盖不切图标 */}
                                    <g className="shell-medallion">
                                      <circle cx="60.4" cy="100.1" r="11.4" fill="var(--medallion-shadow)" />
                                      <circle
                                        cx="60"
                                        cy="99"
                                        r="11.3"
                                        fill="var(--medallion-bg)"
                                        stroke="var(--medallion-rim)"
                                        strokeWidth="1.2"
                                      />
                                      {icon ? (
                                        <image
                                          href={icon}
                                          x={medX}
                                          y={medY}
                                          width={medSize}
                                          height={medSize}
                                          clipPath={`url(#${pad ? "eg-med-pad-clip" : "eg-med-clip"})`}
                                          preserveAspectRatio="xMidYMid meet"
                                        />
                                      ) : (
                                        <text
                                          x="60"
                                          y="102"
                                          textAnchor="middle"
                                          fontFamily="ui-monospace, SF Mono, Menlo, monospace"
                                          fontSize="7.5"
                                          fontWeight="750"
                                          fill={group.provider.accent}
                                        >
                                          {stampTxt}
                                        </text>
                                      )}
                                      <circle cx="60" cy="99" r="10.7" fill="url(#eg-med-sheen)" pointerEvents="none" />
                                      <circle
                                        cx="60"
                                        cy="99"
                                        r="11.3"
                                        fill="none"
                                        stroke="rgba(70,46,20,0.12)"
                                        strokeWidth="0.5"
                                      />
                                    </g>
                                    <g className="shell-cap">
                                      <g clipPath="url(#eg-cap-clip)">
                                        <use href="#eg-stack" />
                                      </g>
                                    </g>
                                    <g clipPath="url(#eg-clip)">
                                      <use href="#eg-crack-path" className="egg-crack" />
                                    </g>
                                  </g>
                                </g>
                              </g>
                            </>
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
                                    r="9.5"
                                    fill="var(--medallion-bg)"
                                    stroke="var(--line-2)"
                                    strokeWidth="0.8"
                                  />
                                  <image
                                    href={icon}
                                    x={60 - (pad ? 6.5 : 8)}
                                    y={CUP.cy - 2 - (pad ? 6.5 : 8)}
                                    width={pad ? 13 : 16}
                                    height={pad ? 13 : 16}
                                    preserveAspectRatio="xMidYMid meet"
                                  />
                                </g>
                              )}
                            </>
                          )}

                          <path
                            d={`M${60 - CUP.rx} ${CUP.cy} A${CUP.rx} ${CUP.ry} 0 0 0 ${60 + CUP.rx} ${CUP.cy}`}
                            fill="none"
                            stroke="var(--cup-rim)"
                            strokeWidth="1.3"
                          />
                          <ellipse className="tray-ripple" cx="60" cy={CUP.cy} rx={CUP.rx} ry={CUP.ry} />
                          {hasEgg &&
                            FRAGS.map((f, fi) => (
                              <path
                                key={fi}
                                className="egg-frag"
                                d={`M${f.x} ${f.y} l3.2 -1.4 l1.4 3 l-3.4 1.2 Z`}
                                style={{
                                  ["--dx" as string]: `${f.dx}px`,
                                  ["--up" as string]: `${f.up}px`,
                                  ["--dy" as string]: `${f.dy}px`,
                                  ["--r" as string]: `${f.r}deg`,
                                }}
                              />
                            ))}
                        </svg>
                      </div>

                      <div className="egg-label">
                        <strong className="egg-name" title={group.provider.name}>
                          {group.provider.name}
                        </strong>
                        <span className="egg-status">
                          {state === "ready" && <span className="dot" aria-hidden="true" />}
                          {eggStatusText(group, state)}
                        </span>
                        <div className="egg-action-slot">
                          {state === "ready" && (
                            <button
                              className="egg-claim"
                              onClick={() => onClaimProvider(pid)}
                              disabled={busy}
                            >
                              领
                            </button>
                          )}
                          {state === "manual" && (
                            <button className="egg-claim manual" onClick={() => onOpenProvider(pid)}>
                              去领取
                            </button>
                          )}
                          {state === "empty" && (
                            <button className="egg-claim manual" onClick={() => onOpenProvider(pid)}>
                              去导入
                            </button>
                          )}
                          {state === "done" && (
                            <button
                              type="button"
                              className="egg-chip egg-chip-ok"
                              onClick={() => onOpenProvider(pid)}
                            >
                              已入袋
                            </button>
                          )}
                          {state === "wait" && <span className="egg-chip egg-chip-dim">明日再来</span>}
                          {state === "none" && <span className="egg-chip egg-chip-dim">仅查看额度</span>}
                          {state === "error" && (
                            <button className="egg-claim manual" onClick={onRetry}>
                              重试
                            </button>
                          )}
                        </div>
                      </div>
                    </div>
                  );
                })}
              </div>
            ))}
        </div>

        <div className="launch-stats">
          <div className="launch-stat launch-stat-gauge">
            <div
              className="gauge-wrap sweeping"
              style={{
                ["--target-offset" as string]: String(gaugeOffset),
                ["--gauge-color" as string]: "var(--green)",
                ["--delay" as string]: "160ms",
              }}
              aria-hidden="true"
            >
              <svg className="gauge-svg" viewBox="0 0 56 56">
                <path className="gauge-track" d="M 13.8 42.2 A 20 20 0 1 1 42.2 42.2" />
                <path className="gauge-fill" d="M 13.8 42.2 A 20 20 0 1 1 42.2 42.2" />
              </svg>
              <span className="gauge-center">{pct}%</span>
            </div>
            <div className="launch-stat-copy">
              <b className="num">{claimedCount}</b>
              <span>/ {totalCount} 枚已领</span>
            </div>
          </div>
          <div className="launch-stat points">
            <b
              ref={ptsRef}
              className={`num charge-text ${pointsPulse || todayPointsCharging ? "charging" : ""}`}
            >
              +{fmtPoints(animatedTodayPoints ?? 0)}
            </b>
            <span>今日积分</span>
          </div>
          <div className="launch-stat ready">
            <b className="num">{claimableTotal}</b>
            <span>枚待领</span>
          </div>
        </div>

        <div className="launch-actions">
          <button
            className="launch-cta"
            onClick={onClaimAll}
            disabled={busy || loading || autoReady === 0}
          >
            <svg className="cta-egg" viewBox="0 0 24 30" aria-hidden="true">
              <path
                d="M12 1.5C17.5 1.5 22 10 22 17.4 22 24 17.6 28.5 12 28.5S2 24 2 17.4C2 10 6.5 1.5 12 1.5Z"
                fill="currentColor"
              />
            </svg>
            <span>
              {busy
                ? "孵化中…"
                : autoReady === 0 && !loading
                  ? "今日蛋已领完"
                  : autoReady > 0
                    ? `一键领蛋（${autoReady}）`
                    : "一键领蛋"}
            </span>
          </button>
          {onBack ? (
            <button className="launch-enter" onClick={onBack}>
              <span aria-hidden="true">←</span> 返回原页面
            </button>
          ) : (
            <button className="launch-enter" onClick={onEnter}>
              进入 CheckinBox <span aria-hidden="true">→</span>
            </button>
          )}
        </div>

        <p className="launch-foot">
          {onBack
            ? "浮层盖在当前页之上 · Esc 或「返回」回到原页面，导航状态不丢"
            : "点蛋即领 · 进入主界面不影响后台自动签到与同步 · Esc 直接进入"}
        </p>
      </div>
    </div>
  );
}
