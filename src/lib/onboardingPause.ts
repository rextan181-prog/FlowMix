import { normalizeDesign, normalizeTheme, normalizeViewMode, type AppearancePreferences } from "./appearance";

interface PausePoint {
  step: number;
  appearance: AppearancePreferences;
  reducedMotion: boolean;
  mascot: boolean;
}

const key = "flowmix.setup.pause.v1";
let memory: PausePoint | null | undefined;

/** Explicit Later only. Never persist endpoint IDs, audio choices or consent. */
export function pauseSetup(point: PausePoint | null): boolean {
  memory = point ? { ...point, step: Math.min(3, point.step) } : null;
  try {
    if (memory) window.localStorage.setItem(key, JSON.stringify(memory));
    else window.localStorage.removeItem(key);
    memory = undefined;
    return true;
  } catch { return false; }
}

export function readPause(): PausePoint | null {
  if (memory !== undefined) return memory;
  try {
    const value = JSON.parse(window.localStorage.getItem(key) || "null");
    if (!value || !Number.isInteger(value.step) || value.step < 0 || value.step > 3 ||
        typeof value.reducedMotion !== "boolean" || typeof value.mascot !== "boolean") return null;
    const viewMode = normalizeViewMode(value.appearance?.viewMode);
    const theme = normalizeTheme(value.appearance?.theme);
    if (!viewMode || theme !== value.appearance.theme) return null;
    return { step: value.step, appearance: { theme, viewMode, design: normalizeDesign(value.appearance.design) }, reducedMotion: value.reducedMotion, mascot: value.mascot };
  } catch { return null; }
}
