import { useSyncExternalStore } from "react";

const key = "flowmix.reducedMotion";
const eventName = "flowmix:motion";
let inMemory: boolean | undefined;

export function readReducedMotion(): boolean {
  if (inMemory !== undefined) return inMemory;
  try { return window.localStorage.getItem(key) === "true"; }
  catch { return false; }
}

function reflect() {
  if (readReducedMotion()) document.documentElement.dataset.reducedMotion = "true";
  else delete document.documentElement.dataset.reducedMotion;
}

export function commitReducedMotion(value: boolean): boolean {
  inMemory = value;
  try {
    window.localStorage.setItem(key, String(value));
    inMemory = undefined;
  } catch { /* This webview still honours a choice when storage is unavailable. */ }
  reflect();
  window.dispatchEvent(new Event(eventName));
  return inMemory === undefined;
}

export function installMotionPreference(): () => void {
  reflect();
  const onStorage = (event: StorageEvent) => {
    if (event.key !== null && event.key !== key) return;
    inMemory = undefined;
    reflect();
    window.dispatchEvent(new Event(eventName));
  };
  window.addEventListener("storage", onStorage);
  return () => window.removeEventListener("storage", onStorage);
}

const query = typeof window !== "undefined" && window.matchMedia?.("(prefers-reduced-motion: reduce)");
function subscribe(update: () => void) {
  window.addEventListener(eventName, update);
  if (query) query.addEventListener("change", update);
  return () => {
    window.removeEventListener(eventName, update);
    if (query) query.removeEventListener("change", update);
  };
}
export function useMotionPreference(): boolean {
  return useSyncExternalStore(subscribe, readReducedMotion, () => false);
}
export function useReducedMotion(): boolean {
  return useSyncExternalStore(subscribe, () => !!(query && query.matches) || readReducedMotion(), () => true);
}
