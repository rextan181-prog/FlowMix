import type { AppConfig } from "../types/audio";

export function serviceFilterState(hide: boolean, pending: boolean) {
  return {
    pressed: hide,
    nextHide: !hide,
    disabled: pending,
    action: pending ? "pending" as const : hide ? "show" as const : "hide" as const,
  };
}

// A direct reply may only change its own preference. A newer event is authoritative.
export function mergeHideSystemReply(previous: AppConfig | null, reply: AppConfig,
  requestEpoch: number, currentEpoch: number): AppConfig | null {
  if (requestEpoch !== currentEpoch) return previous;
  return previous ? { ...previous, hide_system_apps: reply.hide_system_apps } : reply;
}

// A synchronous ref prevents a duplicate request before React renders the disabled button.
export async function runServiceFilterToggle<T>(hide: boolean, busy: { current: boolean },
  request: (hide: boolean) => Promise<T>, pending: (value: boolean) => void,
  publish: (reply: T) => void, fail: (err: unknown) => void): Promise<void> {
  if (busy.current) return;
  busy.current = true;
  pending(true);
  try { publish(await request(hide)); }
  catch (err) { fail(err); }
  finally { busy.current = false; pending(false); }
}
