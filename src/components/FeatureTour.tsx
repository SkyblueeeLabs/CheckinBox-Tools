import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";

/** 首次启动引导已看过的本地标记 */
export const TOUR_SEEN_KEY = "checkinbox-feature-tour-v1";

export type TourRoute = "home" | "agent";

interface TourStep {
  id: string;
  /** 高亮目标选择器；不填 = 居中展示（欢迎 / 收尾） */
  target?: string;
  /** 进入该步骤前先切到的页面：首页或某个平台面板 */
  route?: TourRoute;
  title: string;
  body: string;
}

const STEPS: TourStep[] = [
  {
    id: "welcome",
    title: "欢迎使用 CheckinBox",
    body: "花半分钟快速看看主要功能。随时可以跳过，之后也可以在「设置 → 外观与动效 → 功能引导」里重新查看。",
  },
  {
    id: "stats",
    target: ".dash-hero",
    title: "首页总览",
    body: "这里汇总剩余积分、累计发放、账号总数和今日已签。今日已签只统计今天应签的账号，不可签或已关闭自动签到的账号不会计入。",
  },
  {
    id: "agents",
    target: ".dash-agents .dash-section:not(.web-perks-section) .dash-agent-wrap",
    title: "平台与签到卡片",
    body: "平台按「自动签到 / 需手动领取 / 仅查看额度」分区。点击任意平台卡片可进入平台面板，管理账号、额度和签到记录。",
  },
  {
    id: "account-add",
    route: "agent",
    target: ".agent-panel .panel-actions",
    title: "添加与管理账号",
    body: "平台面板顶部可以「从本机导入」已登录账号，或用「添加账号」走浏览器授权；右侧「设置」里可以配置自动签到时间窗、换号同步和客户端路径。",
  },
  {
    id: "account-actions",
    route: "agent",
    target: ".acct-grid .acct-footer",
    title: "切号、备注与更多操作",
    body: "账号卡片底部可以签到、切换并打开客户端，或点铅笔图标添加备注；「⋯」里可设为当前账号、查看积分明细或移除账号。",
  },
  {
    id: "sidebar",
    route: "home",
    target: ".sidebar-list",
    title: "侧栏导航",
    body: "点击平台切换面板；拖拽可以调整顺序或换分区。平台列表顶部的眼睛按钮可以管理平台在侧栏和首页的显示。",
  },
  {
    id: "scheduler",
    route: "home",
    target: ".sched-popover-wrap",
    title: "自动签到与同步",
    body: "顶栏胶囊是后台调度总闸，可切换自动签到和自动同步。各平台自己的签到时间窗在平台「设置 → 自动化」里调整。",
  },
  {
    id: "claim-all",
    route: "home",
    target: ".topbar-claim-btn",
    title: "一键全部签到",
    body: "想立刻处理所有可签平台，点这里即可。平时也可以交给后台按时间窗自动完成。",
  },
  {
    id: "web-perks",
    route: "home",
    target: ".web-perks-section",
    title: "网页福利",
    body: "除了账号签到，这里还整理了网页注册即可领取的免费 API 入口。点击卡片会打开官网，按需自行使用。",
  },
  {
    id: "settings",
    route: "home",
    target: ".side-settings",
    title: "设置与数据",
    body: "自动同步、轻量模式、账号迁移、使用说明都在设置里。引导结束后也可以随时在这里重新查看功能引导。",
  },
];

interface Rect {
  left: number;
  top: number;
  width: number;
  height: number;
}

function clampRect(r: DOMRect, vw: number, vh: number): Rect | null {
  if (r.width <= 0 || r.height <= 0) return null;
  const pad = 8;
  const left = Math.max(pad, Math.min(r.left, vw - pad - 24));
  const top = Math.max(pad, Math.min(r.top, vh - pad - 24));
  const right = Math.min(vw - pad, Math.max(left + 24, r.right));
  const bottom = Math.min(vh - pad, Math.max(top + 24, r.bottom));
  return { left, top, width: right - left, height: bottom - top };
}

interface Props {
  onClose: () => void;
  /** 步骤需要切换页面时通知外层（首页 / 平台面板） */
  onNavigate?: (route: TourRoute) => void;
}

/** 首次启动的分步高亮功能引导 */
export default function FeatureTour({ onClose, onNavigate }: Props) {
  const [index, setIndex] = useState(0);
  const [rect, setRect] = useState<Rect | null>(null);
  const tipRef = useRef<HTMLDivElement | null>(null);
  const [tipSize, setTipSize] = useState({ width: 340, height: 190 });
  const step = STEPS[index];
  const total = STEPS.length;
  const last = index === total - 1;
  const onNavigateRef = useRef(onNavigate);
  onNavigateRef.current = onNavigate;

  // 切到需要目标页面的步骤时，先通知外层切换（首页 / 平台面板）
  useEffect(() => {
    if (step.route) onNavigateRef.current?.(step.route);
  }, [index, step.route]);

  // 跟踪目标位置：目标出现后滚动到可视区域，并在滚动 / 尺寸变化时重算高亮框
  useEffect(() => {
    let raf = 0;
    let scrolled = false;
    const update = () => {
      const el = step.target ? document.querySelector(step.target) : null;
      if (el && !scrolled && typeof el.scrollIntoView === "function") {
        const r = el.getBoundingClientRect();
        if (r.top < 12 || r.bottom > window.innerHeight - 12) {
          el.scrollIntoView({ block: "center", inline: "nearest", behavior: "smooth" });
        }
        scrolled = true;
      }
      setRect(
        el
          ? clampRect(el.getBoundingClientRect(), window.innerWidth, window.innerHeight)
          : null
      );
    };
    update();
    const onScrollOrResize = () => {
      cancelAnimationFrame(raf);
      raf = requestAnimationFrame(update);
    };
    window.addEventListener("scroll", onScrollOrResize, true);
    window.addEventListener("resize", onScrollOrResize);
    const timer = window.setInterval(update, 200);
    return () => {
      cancelAnimationFrame(raf);
      window.removeEventListener("scroll", onScrollOrResize, true);
      window.removeEventListener("resize", onScrollOrResize);
      window.clearInterval(timer);
    };
  }, [index, step.target]);

  // 量提示框实际尺寸，避免定位时被裁切
  useLayoutEffect(() => {
    const el = tipRef.current;
    if (!el) return;
    const measure = () => {
      const r = el.getBoundingClientRect();
      if (r.width > 0 && r.height > 0) setTipSize({ width: r.width, height: r.height });
    };
    measure();
  }, [index, rect]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      } else if (e.key === "ArrowRight") {
        e.preventDefault();
        setIndex((i) => Math.min(total - 1, i + 1));
      } else if (e.key === "ArrowLeft") {
        e.preventDefault();
        setIndex((i) => Math.max(0, i - 1));
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose, total]);

  const tipStyle = useMemo(() => {
    if (!rect) return undefined;
    const gap = 14;
    const pad = 12;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const w = Math.min(tipSize.width || 340, vw - pad * 2);
    const h = tipSize.height || 190;
    const below = vh - (rect.top + rect.height);
    const above = rect.top;
    const topRaw =
      below >= h + gap || below >= above
        ? rect.top + rect.height + gap
        : rect.top - h - gap;
    const top = Math.max(pad, Math.min(topRaw, vh - h - pad));
    const left = Math.max(pad, Math.min(rect.left + rect.width / 2 - w / 2, vw - w - pad));
    return { top, left, width: w };
  }, [rect, tipSize]);

  return (
    <div className="tour-root" role="dialog" aria-modal="true" aria-label="功能引导">
      <div className="tour-blocker" />
      {rect ? (
        <div
          className="tour-spotlight"
          style={{ top: rect.top, left: rect.left, width: rect.width, height: rect.height }}
        />
      ) : (
        <div className="tour-backdrop" />
      )}
      <div
        ref={tipRef}
        className={`tour-tip ${rect ? "" : "centered"}`.trim()}
        style={tipStyle}
      >
        <div className="tour-tip-head">
          <span className="tour-step-count">
            {index + 1} / {total}
          </span>
          <button type="button" className="tour-skip" onClick={onClose}>
            跳过引导
          </button>
        </div>
        <strong className="tour-title">{step.title}</strong>
        <p className="tour-body">{step.body}</p>
        <div className="tour-foot">
          <div className="tour-dots" aria-hidden="true">
            {STEPS.map((s, i) => (
              <span
                key={s.id}
                className={`tour-dot ${i === index ? "active" : ""} ${i < index ? "done" : ""}`}
              />
            ))}
          </div>
          <div className="tour-actions">
            {index > 0 && (
              <button
                type="button"
                className="btn small"
                onClick={() => setIndex((i) => Math.max(0, i - 1))}
              >
                上一步
              </button>
            )}
            <button
              type="button"
              className="btn primary small"
              onClick={() => (last ? onClose() : setIndex((i) => Math.min(total - 1, i + 1)))}
            >
              {index === 0 ? "开始了解" : last ? "完成" : "下一步"}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
