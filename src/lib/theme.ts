import { useEffect, useState } from "react";

export type ThemePref = "system" | "light" | "dark";
export type ResolvedTheme = "light" | "dark";

const STORAGE_KEY = "checkinbox-theme";
const MOTION_KEY = "checkinbox-motion";
const listeners = new Set<() => void>();
const motionListeners = new Set<() => void>();
let initialized = false;

export function isMacDesktop(): boolean {
  if (typeof window === "undefined" || typeof navigator === "undefined") return false;
  const inTauri = "__TAURI_INTERNALS__" in window;
  const isMac = /Mac/i.test(navigator.platform || navigator.userAgent);
  return inTauri && isMac;
}

export function getMotionEnabled(): boolean {
  try {
    const raw = localStorage.getItem(MOTION_KEY);
    if (raw === "0") return false;
    if (raw === "1") return true;
  } catch {
    // ignore
  }
  return true;
}

export function prefersReducedMotionNow(): boolean {
  if (!getMotionEnabled()) return true;
  if (typeof window !== "undefined" && typeof window.matchMedia === "function") {
    return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  }
  return false;
}

export function applyMotion(enabled: boolean = getMotionEnabled()): void {
  if (typeof document !== "undefined") {
    document.documentElement.dataset.motion = enabled ? "full" : "reduced";
  }
}

export function setMotionEnabled(enabled: boolean): void {
  try {
    localStorage.setItem(MOTION_KEY, enabled ? "1" : "0");
  } catch {
    // ignore
  }
  applyMotion(enabled);
  motionListeners.forEach((fn) => fn());
}

export function useMotion(): { enabled: boolean; setEnabled: (next: boolean) => void } {
  const [enabled, setEnabledState] = useState<boolean>(() => getMotionEnabled());
  useEffect(() => {
    applyMotion();
    const sync = () => setEnabledState(getMotionEnabled());
    motionListeners.add(sync);
    return () => {
      motionListeners.delete(sync);
    };
  }, []);
  return { enabled, setEnabled: setMotionEnabled };
}

function readSystemDark(): boolean {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return false;
  }
  return window.matchMedia("(prefers-color-scheme: dark)").matches;
}

export function getThemePref(): ThemePref {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (raw === "light" || raw === "dark" || raw === "system") return raw;
  } catch {
    // ignore storage errors in restricted environments
  }
  return "system";
}

export function resolveTheme(pref: ThemePref): ResolvedTheme {
  if (pref === "light" || pref === "dark") return pref;
  return readSystemDark() ? "dark" : "light";
}

export function getResolvedTheme(): ResolvedTheme {
  return resolveTheme(getThemePref());
}

export function applyTheme(pref: ThemePref = getThemePref()): ResolvedTheme {
  const resolved = resolveTheme(pref);
  if (typeof document !== "undefined") {
    document.documentElement.dataset.theme = resolved;
    document.documentElement.style.colorScheme = resolved;
  }
  return resolved;
}

export function setThemePref(pref: ThemePref): void {
  try {
    localStorage.setItem(STORAGE_KEY, pref);
  } catch {
    // ignore
  }
  applyTheme(pref);
  listeners.forEach((fn) => fn());
}

export function initTheme(): void {
  applyTheme();
  applyMotion();
  if (typeof document !== "undefined") {
    document.documentElement.dataset.platform = isMacDesktop() ? "macos" : "default";
  }
  if (initialized || typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return;
  }
  initialized = true;
  const mq = window.matchMedia("(prefers-color-scheme: dark)");
  const onChange = () => {
    if (getThemePref() === "system") {
      applyTheme("system");
      listeners.forEach((fn) => fn());
    }
  };
  if (typeof mq.addEventListener === "function") {
    mq.addEventListener("change", onChange);
  } else if (typeof mq.addListener === "function") {
    mq.addListener(onChange);
  }
}

export function useTheme(): {
  pref: ThemePref;
  resolved: ResolvedTheme;
  setPref: (next: ThemePref) => void;
} {
  const [pref, setPrefState] = useState<ThemePref>(() => getThemePref());
  const [resolved, setResolved] = useState<ResolvedTheme>(() => resolveTheme(getThemePref()));

  useEffect(() => {
    initTheme();
    const sync = () => {
      const next = getThemePref();
      setPrefState(next);
      setResolved(resolveTheme(next));
    };
    listeners.add(sync);
    return () => {
      listeners.delete(sync);
    };
  }, []);

  return { pref, resolved, setPref: setThemePref };
}
