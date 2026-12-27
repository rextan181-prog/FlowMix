import { useSyncExternalStore } from "react";
/** Local visual preference only. No configuration or audio commands. */
export const MASCOT_KEY = "flowmix.mascot.enabled";
let memory = true, volatileChoice = false;
const listeners = new Set<() => void>();
function read(): boolean {
  if (!volatileChoice) {
    try { memory = window.localStorage.getItem(MASCOT_KEY) !== "false"; }
    catch { /* retain session preference */ }
  }
  return memory;
}
function subscribe(listener: () => void) {
  listeners.add(listener);
  function storage(event: StorageEvent) {
    if (event.key !== null && event.key !== MASCOT_KEY) return;
    volatileChoice = false; listener();
  }
  window.addEventListener("storage", storage);
  return () => { listeners.delete(listener); window.removeEventListener("storage", storage); };
}
export function useMascotPreference(): boolean { return useSyncExternalStore(subscribe, read, () => false); }
export function setMascotPreference(enabled: boolean): boolean {
  memory = enabled;
  let persisted = false;
  try { window.localStorage.setItem(MASCOT_KEY, String(enabled)); persisted = true; }
  catch { /* current session still respects the choice */ }
  volatileChoice = !persisted;
  for (const listener of listeners) listener();
  return persisted;
}
