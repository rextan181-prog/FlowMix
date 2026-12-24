/** Appearance is local UI preference only. No audio IPC/config/profile side effects. */
export const VIEW_MODE_KEY = "flowmix.viewMode";
export const THEME_KEY = "flowmix.theme";
export const APPEARANCE_EVENT = "flowmix:appearance";

export const THEME_IDS = ["midnight-violet", "graphite", "daylight", "amber"] as const;
export type ThemeId = (typeof THEME_IDS)[number];
export type ViewMode = "simple" | "studio";
export const DEFAULT_THEME: ThemeId = "midnight-violet";
export const APPEARANCE_THEME_NAMES: Record<ThemeId, string> = {
  "midnight-violet": "Midnight Violet",
  graphite: "Graphite",
  daylight: "Daylight",
  amber: "Amber",
};

export interface StoredAppearance {
  /** Null means the legacy layout choice is unset/invalid; resolve after config loads. */
  viewMode: ViewMode | null;
  theme: ThemeId;
}

export interface AppearancePreferences {
  viewMode: ViewMode;
  theme: ThemeId;
}

export interface AppearanceCommitResult {
  preferences: AppearancePreferences;
  /** False if storage was unavailable; the current window still receives the choice. */
  persisted: boolean;
}

export function normalizeViewMode(value: unknown): ViewMode | null {
  return value === "simple" || value === "studio" ? value : null;
}

export function normalizeTheme(value: unknown): ThemeId {
  return typeof value === "string" && THEME_IDS.includes(value as ThemeId)
    ? value as ThemeId : DEFAULT_THEME;
}

export function normalizeStoredAppearance(viewMode: unknown, theme: unknown): StoredAppearance {
  return { viewMode: normalizeViewMode(viewMode), theme: normalizeTheme(theme) };
}

/** Call when existing onboarding_completed is known. Missing legacy flags mean existing user. */
export function resolveAppearance(stored: StoredAppearance, onboardingCompleted: boolean | undefined): AppearancePreferences {
  return {
    viewMode: normalizeViewMode(stored.viewMode) ?? (onboardingCompleted === false ? "simple" : "studio"),
    theme: normalizeTheme(stored.theme),
  };
}

let memory: StoredAppearance = normalizeStoredAppearance(null, null);
let volatileChoice = false;

function browserStorage(): Storage | null {
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    return null;
  }
}

/** Reading never creates keys or silently overrides the onboarding migration. */
export function readStoredAppearance(): StoredAppearance {
  if (!volatileChoice) {
    try {
      const storage = browserStorage();
      if (storage) memory = normalizeStoredAppearance(storage.getItem(VIEW_MODE_KEY), storage.getItem(THEME_KEY));
    } catch { /* Private or disabled storage: retain the in-memory preference. */ }
  }
  return { ...memory };
}

export function applyAppearanceTheme(theme: ThemeId): void {
  if (typeof document !== "undefined") document.documentElement.dataset.theme = normalizeTheme(theme);
}

/** Use only when the person explicitly commits a draft (Start/Save or layout toggle).
 * Never call this just because a preview radio changed. */
export function commitAppearance(preferences: AppearancePreferences): AppearanceCommitResult {
  const next = {
    viewMode: normalizeViewMode(preferences.viewMode) ?? "simple",
    theme: normalizeTheme(preferences.theme),
  } satisfies AppearancePreferences;
  memory = next;
  let persisted = false;
  try {
    const storage = browserStorage();
    if (storage) {
      const previousView = storage.getItem(VIEW_MODE_KEY);
      const previousTheme = storage.getItem(THEME_KEY);
      try {
        storage.setItem(VIEW_MODE_KEY, next.viewMode);
        storage.setItem(THEME_KEY, next.theme);
        persisted = true;
      } catch {
        // Best effort: avoid leaving a half-committed pair in persistent storage.
        // This touches only our two local preference keys.
        try {
          if (previousView === null) storage.removeItem(VIEW_MODE_KEY);
          else storage.setItem(VIEW_MODE_KEY, previousView);
          if (previousTheme === null) storage.removeItem(THEME_KEY);
          else storage.setItem(THEME_KEY, previousTheme);
        } catch { /* The new choice remains available in this window only. */ }
      }
    }
  } catch { /* Keep this window usable even when persistence fails. */ }
  volatileChoice = !persisted;
  applyAppearanceTheme(next.theme);
  if (typeof window !== "undefined") {
    // The browser's storage event is sent to other same-origin windows, not the
    // document which wrote the key. Send a local event as well.
    window.dispatchEvent(new CustomEvent<StoredAppearance>(APPEARANCE_EVENT, { detail: { ...next } }));
  }
  return { preferences: next, persisted };
}

/** Subscribe to both the local commit and other same-origin FlowMix webviews.
 * The callback receives the two normalized preferences together. */
export function subscribeAppearance(listener: (appearance: StoredAppearance) => void): () => void {
  if (typeof window === "undefined") return () => {};
  const onStorage = (event: StorageEvent) => {
    if (event.key !== null && event.key !== VIEW_MODE_KEY && event.key !== THEME_KEY) return;
    const storage = browserStorage();
    if (!storage || (event.storageArea && event.storageArea !== storage)) return;
    volatileChoice = false;
    listener(readStoredAppearance());
  };
  const onLocal = (event: Event) => {
    const detail = (event as CustomEvent<StoredAppearance>).detail;
    if (!detail) return;
    memory = normalizeStoredAppearance(detail.viewMode, detail.theme);
    listener({ ...memory });
  };
  window.addEventListener("storage", onStorage);
  window.addEventListener(APPEARANCE_EVENT, onLocal);
  return () => {
    window.removeEventListener("storage", onStorage);
    window.removeEventListener(APPEARANCE_EVENT, onLocal);
  };
}

/** Install keyboard focus handling for an existing modal. The caller decides the
 * non-destructive Escape action; native radio Arrow navigation is untouched. */
export function installDialogFocus(dialog: HTMLElement, onEscape: () => void): () => void {
  const doc = dialog.ownerDocument;
  const previous = doc.activeElement instanceof HTMLElement ? doc.activeElement : null;
  const focusables = (): HTMLElement[] => {
    const candidates = Array.from(dialog.querySelectorAll<HTMLElement>(
      "button, input, select, textarea, a[href], [tabindex], [contenteditable=true]",
    )).filter((element) => element.tabIndex >= 0 && !element.matches(":disabled, [hidden]") &&
      !element.closest("[inert], [hidden], [aria-hidden=true]") &&
      element.getClientRects().length > 0 && getComputedStyle(element).visibility !== "hidden");
    // Match native radio tab stops: the selected radio (or first one) per named group.
    // Arrow keys remain entirely native.
    const groups = new Map<string, HTMLInputElement>();
    for (const element of candidates) {
      if (!(element instanceof HTMLInputElement) || element.type !== "radio" || !element.name) continue;
      if (!groups.has(element.name) || element.checked) groups.set(element.name, element);
    }
    return candidates.filter((element) => !(element instanceof HTMLInputElement) ||
      element.type !== "radio" || !element.name || groups.get(element.name) === element);
  };
  const focusInside = (reverse = false) => {
    const candidates = focusables();
    (candidates[reverse ? candidates.length - 1 : 0] ?? dialog).focus({ preventScroll: true });
  };
  // Announce the dialog itself before any action, particularly before Skip/Start.
  dialog.focus({ preventScroll: true });
  const key = (event: KeyboardEvent) => {
    if (!dialog.isConnected || event.defaultPrevented) return;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      onEscape();
    } else if (event.key === "Tab") {
      const current = doc.activeElement;
      const candidates = focusables();
      const position = candidates.indexOf(current as HTMLElement);
      if (!candidates.length || position < 0 ||
          (!event.shiftKey && position === candidates.length - 1) ||
          (event.shiftKey && position === 0)) {
        event.preventDefault();
        focusInside(event.shiftKey);
      }
    }
  };
  const focus = (event: FocusEvent) => {
    if (dialog.isConnected && event.target instanceof Node && !dialog.contains(event.target)) focusInside();
  };
  // Bubble from fields first so a native/select popup may consume Escape.
  doc.addEventListener("keydown", key);
  doc.addEventListener("focusin", focus);
  return () => {
    doc.removeEventListener("keydown", key);
    doc.removeEventListener("focusin", focus);
    if (previous?.isConnected && !previous.matches(":disabled") && !previous.closest("[inert]")) {
      previous.focus({ preventScroll: true });
    }
  };
}

/** Optional bootstrap for every webview (main, mini-HUD, tray, OSD). */
export function installAppearanceTheme(): () => void {
  applyAppearanceTheme(readStoredAppearance().theme);
  return subscribeAppearance((appearance) => applyAppearanceTheme(appearance.theme));
}
