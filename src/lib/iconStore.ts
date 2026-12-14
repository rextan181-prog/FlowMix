import { useEffect, useSyncExternalStore } from "react";
import { listen } from "@tauri-apps/api/event";

/**
 * App icons (base64 data URLs) keyed by app_key.
 *
 * Periodic `audio://sessions` events carry no icons (they used to resend every icon several
 * times a second). Icons arrive once through `audio://icons`, and with every snapshot returned
 * by a command (`get_audio_snapshot`, ...), which components feed in through `useAppIcon`.
 */
const icons = new Map<string, string>();
const listeners = new Set<() => void>();

function notify() {
  listeners.forEach((l) => l());
}

function subscribe(cb: () => void) {
  listeners.add(cb);
  return () => {
    listeners.delete(cb);
  };
}

export function rememberIcon(appKey: string, icon: string | null | undefined) {
  if (!icon || icons.get(appKey) === icon) return;
  icons.set(appKey, icon);
  notify();
}

void listen<Record<string, string>>("audio://icons", (e) => {
  let changed = false;
  for (const [key, icon] of Object.entries(e.payload)) {
    if (icon && icons.get(key) !== icon) {
      icons.set(key, icon);
      changed = true;
    }
  }
  if (changed) notify();
}).catch(() => undefined);

/** Icon for `appKey`: the inline one when the snapshot carried it, otherwise the cached one. */
export function useAppIcon(appKey: string, inline?: string | null): string | null {
  const cached = useSyncExternalStore(subscribe, () => icons.get(appKey) ?? null);
  useEffect(() => {
    if (inline) rememberIcon(appKey, inline);
  }, [appKey, inline]);
  return inline ?? cached;
}
