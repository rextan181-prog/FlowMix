import type { AppChannelGroup, AppLanguage, AudioDevice } from "../types/audio";

export type RouteKind = "output" | "multiple" | "offline" | "unknown" | "inactive";
export interface ObservedRoute {
  key: string;
  kind: RouteKind;
  /** Present only when every observed stream agrees on a connected output. */
  id?: string;
  label: string;
}

/** Inactive pins in the native snapshot may carry the current default as a
 * placeholder. Only actual sessions provide evidence for a route. The primary
 * session alone is not evidence for all streams. */
export function observedRoute(
  group: AppChannelGroup,
  outputs: ReadonlyMap<string, string>,
  language: AppLanguage,
): ObservedRoute {
  const ru = language === "ru";
  if (!group.is_active) return { kind: "inactive", key: "inactive", label: ru ? "Неактивные" : "Inactive" };
  const ids = new Set(group.sessions.map(s => s.device_id));
  if (group.device_count > 1 || ids.size > 1 && !ids.has("")) {
    return { kind: "multiple", key: "multiple", label: ru ? "Несколько выходов" : "Multiple outputs" };
  }
  const id = group.sessions[0]?.device_id;
  if (!id || ids.size !== 1 || (group.device_id && group.device_id !== id)) {
    return { kind: "unknown", key: "unknown", label: ru ? "Выход неизвестен" : "Unknown output" };
  }
  const label = outputs.get(id);
  if (!label) return {
    kind: "offline", key: "offline:" + id,
    label: [ru ? "Отключено" : "Offline", group.device_name || group.sessions[0].device_name].filter(Boolean).join(" · "),
  };
  return { kind: "output", key: "render:" + id, label, id };
}

export interface MixerBank {
  route: ObservedRoute;
  members: string[];
}

export function mixerBanks(groups: AppChannelGroup[], routes: ReadonlyMap<string, ObservedRoute>, grouped: boolean) {
  const banks = new Map<string, MixerBank>();
  for (const group of groups) {
    const route = routes.get(group.group_id);
    if (!route) continue;
    const key = grouped ? route.key : "flat";
    let bank = banks.get(key);
    if (!bank) {
      bank = { route, members: [] };
      banks.set(key, bank);
    }
    bank.members.push(group.group_id);
  }
  return [...banks.values()];
}

export const busKey = (dev: AudioDevice) => dev.flow + ":" + dev.id;

/** Keep the distinct-label suffix visible even when the name is ellipsized. */
export function compactEndpoint(label: string) {
  return label.replace(/^(.+) · ([0-9A-Z]{7}(?:-\d+)?)$/, "$2 · $1");
}

export function reorderKeys(allKeys: string[], fromKey: string, toKey: string): string[] {
  const fromIdx = allKeys.indexOf(fromKey);
  const toIdx = allKeys.indexOf(toKey);
  if (fromIdx === -1 || toIdx === -1 || fromIdx === toIdx) return allKeys;
  const next = [...allKeys];
  const [moved] = next.splice(fromIdx, 1);
  next.splice(toIdx, 0, moved);
  return next;
}
