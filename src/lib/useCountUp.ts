import { useEffect, useRef, useState } from "react";
import { prefersReducedMotionNow } from "./theme";

/**
 * 数值增长时的轻量滚动累加 + 充能扫光触发器。
 * 仅在数值正向增长且未关闭动效时触发 requestAnimationFrame 补间。
 */
export function useCountUp(
  target: number | null | undefined,
  durationMs = 460
): { display: number | null | undefined; charging: boolean } {
  const [display, setDisplay] = useState<number | null | undefined>(target);
  const [charging, setCharging] = useState(false);
  const prevRef = useRef<number | null | undefined>(target);

  useEffect(() => {
    const prev = prevRef.current;
    prevRef.current = target;

    if (target === null || target === undefined) {
      setDisplay(target);
      return;
    }
    if (
      prev === null ||
      prev === undefined ||
      target <= prev ||
      prefersReducedMotionNow() ||
      typeof requestAnimationFrame !== "function"
    ) {
      setDisplay(target);
      return;
    }

    const from = prev;
    const to = target;
    const isInt = Number.isInteger(from) && Number.isInteger(to);
    const start = performance.now();
    let rafId = 0;

    setCharging(true);
    const chargeTimer = window.setTimeout(() => setCharging(false), 680);

    const step = (now: number) => {
      const p = Math.min(1, (now - start) / durationMs);
      const ease = 1 - Math.pow(1 - p, 3);
      const val = from + (to - from) * ease;
      setDisplay(isInt ? Math.round(val) : Math.round(val * 100) / 100);
      if (p < 1) {
        rafId = requestAnimationFrame(step);
      } else {
        setDisplay(to);
      }
    };
    rafId = requestAnimationFrame(step);

    return () => {
      cancelAnimationFrame(rafId);
      window.clearTimeout(chargeTimer);
    };
  }, [target, durationMs]);

  return { display, charging };
}
