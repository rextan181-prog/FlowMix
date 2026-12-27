import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { AlertTriangle, Check, Plus, Trash2, Eye } from "lucide-react";
import type {
  AppChannelGroup,
  AppLanguage,
  AudioDevice,
  AudioProfile,
  HotkeyAction,
  HotkeyBinding,
  ToggleDevicesConfig,
} from "../types/audio";
import { captureKeyboardEvent } from "../lib/hotkeys";
import { getDistinctDeviceDisplayLabels, t, tr } from "../lib/i18n";

export const REGISTRATION_PENDING = "Registration pending";

/** Ignore transient status/label text when matching actual registered bindings. */
export function hotkeyRegistrationSignature(bindings: HotkeyBinding[]): string {
  return JSON.stringify(bindings.map(({id, modifiers, vk, enabled, action}) => ({
    id, modifiers, vk, enabled, action,
  })));
}

/** The status may refer to a superseded config. Do not mark the current row
 * active from missing, stale or not-yet-confirmed readback. */
export function matchingRegistrationErrors(bindings: HotkeyBinding[], signature: string): Map<string, string | null> | null {
  if (hotkeyRegistrationSignature(bindings) !== signature) return null;
  return new Map(bindings.map((b) => [b.id, b.registration_error === undefined ? REGISTRATION_PENDING : b.registration_error]));
}

interface HotkeysPanelProps {
  active?: boolean;
  language: AppLanguage;
  deviceAliases: Record<string, string>;
  bindings: HotkeyBinding[];
  toggleDevices: ToggleDevicesConfig;
  outputs: AudioDevice[];
  groups: AppChannelGroup[];
  profiles: AudioProfile[];
  onSaveBindings: (next: HotkeyBinding[]) => Promise<void>;
  onSaveToggleDevices: (next: ToggleDevicesConfig) => Promise<void>;
  onTestOsd: () => void;
}

export function HotkeysPanel({
  active = true,
  language,
  deviceAliases,
  bindings,
  toggleDevices,
  outputs,
  groups,
  profiles,
  onSaveBindings,
  onSaveToggleDevices,
  onTestOsd,
}: HotkeysPanelProps) {
  const [recordingId, setRecordingId] = useState<string | null>(null);
  const outputLabels = getDistinctDeviceDisplayLabels(outputs, deviceAliases);
  const registrationSignature = hotkeyRegistrationSignature(bindings);
  const [registrationReadback, setRegistrationReadback] = useState<{
    signature: string;
    errors: Map<string, string | null>;
  } | null>(null);

  // The worker is asynchronous. Status is read back only while this panel is
  // mounted and visible, with finite retries for late acknowledgement.
  useEffect(() => {
    if (!active) { setRecordingId(null); return; }
    let disposed = false;
    let request = 0;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const clearTimer = () => { if (timer !== null) clearTimeout(timer); timer = null; };
    const refresh = async (remaining: number) => {
      clearTimer();
      const seq = ++request;
      if (disposed || document.hidden) return;
      try {
        const readback = await invoke<HotkeyBinding[]>("get_hotkey_registration");
        if (disposed || seq !== request) return;
        const errors = matchingRegistrationErrors(readback, registrationSignature);
        if (errors) {
          setRegistrationReadback({ signature: registrationSignature, errors });
          if (![...errors.values()].includes(REGISTRATION_PENDING)) return;
        }
      } catch {
        // Keep pending when status cannot be verified.
      }
      if (!disposed && seq === request && remaining > 0) timer = setTimeout(() => void refresh(remaining - 1), 250);
    };
    const onChanged = () => {
      setRegistrationReadback(null);
      void refresh(5);
    };
    const unlisten = listen("hotkeys://registered", () => { if (!disposed) onChanged(); });
    void unlisten.catch(() => undefined);
    document.addEventListener("visibilitychange", onChanged);
    onChanged();
    return () => {
      disposed = true;
      clearTimer();
      document.removeEventListener("visibilitychange", onChanged);
      void unlisten.then((fn) => fn()).catch(() => undefined);
    };
  }, [active, registrationSignature]);
  const saveBusy = useRef(false);
  const [savePending, setSavePending] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const saveChanges = useCallback(async (action: () => Promise<void>) => {
    if (saveBusy.current) return false;
    saveBusy.current = true;
    setSavePending(true);
    setSaveError(null);
    try { await action(); return true; }
    catch (error) { setSaveError(String(error)); return false; }
    finally { saveBusy.current = false; setSavePending(false); }
  }, []);
  const saveBindings = useCallback((next: HotkeyBinding[]) =>
    saveChanges(() => onSaveBindings(next)), [saveChanges, onSaveBindings]);
  const saveToggle = (next: ToggleDevicesConfig) => saveChanges(() => onSaveToggleDevices(next));

  useEffect(() => {
    if (!active || !recordingId || !bindings.some((b) => b.id === recordingId)) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229 || document.querySelector('[aria-modal="true"]') || saveBusy.current) return;
      e.preventDefault();
      e.stopPropagation();
      if (e.code === "Escape") {
        setRecordingId(null);
        return;
      }
      const combo = captureKeyboardEvent(e);
      if (!combo) return;
      const next = bindings.map((b) =>
        b.id === recordingId
          ? {
              ...b,
              modifiers: combo.modifiers,
              vk: combo.vk,
              shortcut_label: combo.shortcut_label,
              enabled: true,
            }
          : b
      );
      setRecordingId(null);
      void saveBindings(next);
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [active, recordingId, bindings, saveBindings]);

  const addBinding = async (partial?: Partial<HotkeyBinding>) => {
    const id = `hk-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
    const next: HotkeyBinding = {
      id,
      modifiers: partial?.modifiers ?? 0,
      vk: partial?.vk ?? 0,
      shortcut_label: partial?.shortcut_label ?? t(language, "hkClickToBind"),
      action: partial?.action ?? { type: "active_window_mute" },
      enabled: partial?.vk ? true : false,
    };
    const saved = await saveBindings([...bindings, next]);
    if (saved && !partial?.vk) {
      setRecordingId(id);
    }
  };

  const updateActionType = (id: string, type: HotkeyAction["type"]) => {
    const defaultApp = groups[0]?.app_key ?? "";
    const defaultAppName = groups[0]?.app_name ?? null;
    const defaultProfile = profiles[0]?.id ?? "gaming";

    let action: HotkeyAction;
    switch (type) {
      case "mute_app":
        action = { type: "mute_app", app_key: defaultApp, app_name: defaultAppName };
        break;
      case "active_window_mute":
        action = { type: "active_window_mute" };
        break;
      case "active_window_volume_delta":
        action = { type: "active_window_volume_delta", delta: 5 };
        break;
      case "toggle_output_device":
        action = { type: "toggle_output_device" };
        break;
      case "toggle_mic_mute":
        action = { type: "toggle_mic_mute" };
        break;
      case "apply_profile":
        action = { type: "apply_profile", profile_id: defaultProfile };
        break;
    }

    void saveBindings(bindings.map((b) => (b.id === id ? { ...b, action } : b)));
  };

  const updateBinding = (id: string, patch: Partial<HotkeyBinding>) => {
    void saveBindings(bindings.map((b) => (b.id === id ? { ...b, ...patch } : b)));
  };

  const removeBinding = (id: string) => {
    void saveBindings(bindings.filter((b) => b.id !== id));
  };

  const knownApps = new Map<string, string>();
  for (const g of groups) {
    knownApps.set(g.app_key, g.app_name);
  }
  for (const b of bindings) {
    if (b.action.type === "mute_app" && b.action.app_key && !knownApps.has(b.action.app_key)) {
      knownApps.set(
        b.action.app_key,
        b.action.app_name || b.action.app_key.split(/[\\/]/).pop() || b.action.app_key
      );
    }
  }

  return (
    <div className="fp-hotkeys flex flex-col gap-2.5 text-xs" aria-busy={savePending}>
      {saveError && <p role="alert" className="text-[11px] text-studio-warn break-words">{saveError}</p>}
      {/* Top Row: Toggle Output Pair + Quick Presets + Add */}
      <div className="fp-hotkeys-toolbar flex flex-wrap items-center justify-between gap-2 bg-studio-bg border border-studio-border rounded px-2.5 py-2">
        <div className="fp-output-pair flex flex-wrap items-center gap-2">
          <span className="text-[10px] uppercase tracking-wider text-studio-muted">
            {t(language, "hkPairLabel")}
          </span>
          <select
            disabled={savePending}
            value={toggleDevices.device_a_id ?? ""}
            onChange={(e) =>
              void saveToggle({
                ...toggleDevices,
                device_a_id: e.target.value || null,
              })
            }
            className="bg-studio-strip border border-studio-border rounded px-2 py-1 text-xs text-studio-text max-w-[190px]"
          >
            <option value="">{t(language, "hkDevA")}</option>
            {outputs.map((d) => (
              <option key={d.id} value={d.id}>
                {outputLabels.get(d.id)}
              </option>
            ))}
          </select>
          <span className="mono-num text-studio-dim">↔</span>
          <select
            disabled={savePending}
            value={toggleDevices.device_b_id ?? ""}
            onChange={(e) =>
              void saveToggle({
                ...toggleDevices,
                device_b_id: e.target.value || null,
              })
            }
            className="bg-studio-strip border border-studio-border rounded px-2 py-1 text-xs text-studio-text max-w-[190px]"
          >
            <option value="">{t(language, "hkDevB")}</option>
            {outputs.map((d) => (
              <option key={d.id} value={d.id}>
                {outputLabels.get(d.id)}
              </option>
            ))}
          </select>
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          <button
            disabled={savePending}
            type="button"
            onClick={onTestOsd}
            className="flex items-center gap-1 px-2 py-1 bg-studio-strip border border-studio-border rounded text-[11px] text-studio-muted hover:text-studio-text hover:border-studio-accent"
          >
            <Eye className="w-3 h-3" />
            <span>{t(language, "hkPreviewOsd")}</span>
          </button>
          <button
            disabled={savePending}
            type="button"
            onClick={() =>
              addBinding({
                modifiers: 1,
                vk: 0x4d,
                shortcut_label: "Alt + M",
                action: { type: "active_window_mute" },
              })
            }
            className="px-2 py-1 bg-studio-strip border border-studio-border rounded text-[11px] mono-num text-studio-muted hover:text-studio-text"
          >
            + Alt+M Active Mute
          </button>
          <button
            disabled={savePending}
            type="button"
            onClick={() =>
              addBinding({
                modifiers: 5,
                vk: 0x4d,
                shortcut_label: "Alt + Shift + M",
                action: { type: "toggle_mic_mute" },
              })
            }
            className="px-2 py-1 bg-studio-strip border border-studio-border rounded text-[11px] mono-num text-studio-muted hover:text-studio-text"
          >
            + Alt+Shift+M Mic Mute
          </button>
          <button
            disabled={savePending}
            type="button"
            onClick={() => addBinding()}
            className="flex items-center gap-1 px-2.5 py-1 bg-studio-accent text-on-accent font-semibold rounded text-[11px]"
          >
            <Plus className="w-3 h-3" />
            <span>{t(language, "hkAddHotkey")}</span>
          </button>
        </div>
      </div>

      {/* Bindings Table */}
      <div className="fp-bindings fp-shortcuts bg-studio-bg border border-studio-border rounded overflow-x-auto max-h-36 overflow-y-auto">
        {bindings.length === 0 ? (
          <div className="px-3 py-4 text-center text-studio-dim text-[11px]">
            {t(language, "hkNoBindings")}
          </div>
        ) : (
          <table className="w-full text-left border-collapse">
            <thead>
              <tr className="border-b border-studio-border text-[10px] uppercase tracking-wider text-studio-dim bg-studio-strip">
                <th className="py-1.5 px-2.5 w-12">{t(language, "hkColOn")}</th>
                <th className="py-1.5 px-2.5 w-44">{t(language, "hkColShortcut")}</th>
                <th className="py-1.5 px-2.5 w-48">{t(language, "hkColAction")}</th>
                <th className="py-1.5 px-2.5">{t(language, "hkColTarget")}</th>
                <th className="py-1.5 px-2.5 w-28">{t(language, "hkColStatus")}</th>
                <th className="py-1.5 px-2.5 w-10"></th>
              </tr>
            </thead>
            <tbody>
              {bindings.map((b) => {
                const isRec = recordingId === b.id;
                const registrationError = registrationReadback?.signature === registrationSignature &&
                  registrationReadback.errors.has(b.id)
                    ? registrationReadback.errors.get(b.id)
                    : REGISTRATION_PENDING;
                return (
                  <tr key={b.id} className="border-b border-studio-border/60 last:border-b-0">
                    <td data-col={t(language, "hkColOn")} className="py-1.5 px-2.5">
                      <input
                        disabled={savePending}
                        type="checkbox"
                        checked={b.enabled}
                        onChange={(e) => updateBinding(b.id, { enabled: e.target.checked })}
                        className="accent-studio-accent cursor-pointer"
                      />
                    </td>
                    <td data-col={t(language, "hkColShortcut")} className="py-1.5 px-2.5">
                      <button
                        disabled={savePending}
                        type="button"
                        onClick={() => setRecordingId(isRec ? null : b.id)}
                        className={`w-full text-left px-2 py-1 rounded border mono-num text-[11px] transition-colors ${
                          isRec
                            ? "bg-studio-accent/10 border-studio-accent text-studio-accent"
                            : "bg-studio-strip border-studio-border text-studio-text hover:border-studio-accent"
                        }`}
                      >
                        {isRec ? t(language, "hkPressCombo") : b.shortcut_label}
                      </button>
                    </td>
                    <td data-col={t(language, "hkColAction")} className="py-1.5 px-2.5">
                      <select
                        disabled={savePending}
                        value={b.action.type}
                        onChange={(e) =>
                          updateActionType(b.id, e.target.value as HotkeyAction["type"])
                        }
                        className="w-full bg-studio-strip border border-studio-border rounded px-2 py-1 text-xs text-studio-text"
                      >
                        <option value="active_window_mute">{t(language, "hkActActiveMute")}</option>
                        <option value="active_window_volume_delta">
                          {t(language, "hkActActiveVol")}
                        </option>
                        <option value="mute_app">{t(language, "hkActMuteApp")}</option>
                        <option value="toggle_output_device">{t(language, "hkActToggleOut")}</option>
                        <option value="toggle_mic_mute">{t(language, "hkActToggleMic")}</option>
                        <option value="apply_profile">{t(language, "hkActProfile")}</option>
                      </select>
                    </td>
                    <td data-col={t(language, "hkColTarget")} className="py-1.5 px-2.5">
                      {b.action.type === "mute_app" && (
                        <select
                          disabled={savePending}
                          value={b.action.app_key}
                          onChange={(e) => {
                            const key = e.target.value;
                            updateBinding(b.id, {
                              action: {
                                type: "mute_app",
                                app_key: key,
                                app_name: knownApps.get(key) ?? null,
                              },
                            });
                          }}
                          className="w-full bg-studio-strip border border-studio-border rounded px-2 py-1 text-xs text-studio-text max-w-[220px]"
                        >
                          <option value="">{t(language, "hkSelectApp")}</option>
                          {Array.from(knownApps.entries()).map(([k, name]) => (
                            <option key={k} value={k}>
                              {name}
                            </option>
                          ))}
                        </select>
                      )}
                      {b.action.type === "active_window_volume_delta" && (
                        <select
                          disabled={savePending}
                          value={b.action.delta}
                          onChange={(e) =>
                            updateBinding(b.id, {
                              action: {
                                type: "active_window_volume_delta",
                                delta: Number(e.target.value),
                              },
                            })
                          }
                          className="bg-studio-strip border border-studio-border rounded px-2 py-1 text-xs mono-num text-studio-text"
                        >
                          <option value={5}>+5%</option>
                          <option value={10}>+10%</option>
                          <option value={-5}>-5%</option>
                          <option value={-10}>-10%</option>
                        </select>
                      )}
                      {b.action.type === "apply_profile" && (
                        <select
                          disabled={savePending}
                          value={b.action.profile_id}
                          onChange={(e) =>
                            updateBinding(b.id, {
                              action: { type: "apply_profile", profile_id: e.target.value },
                            })
                          }
                          className="bg-studio-strip border border-studio-border rounded px-2 py-1 text-xs text-studio-text"
                        >
                          {profiles.map((p) => (
                            <option key={p.id} value={p.id}>
                              {p.name}
                            </option>
                          ))}
                        </select>
                      )}
                      {(b.action.type === "active_window_mute" ||
                        b.action.type === "toggle_output_device" ||
                        b.action.type === "toggle_mic_mute") && (
                        <span className="text-studio-dim mono-num text-[11px]">
                          {b.action.type === "active_window_mute"
                            ? t(language, "hkDescFocused")
                            : b.action.type === "toggle_mic_mute"
                              ? t(language, "hkDescMicChime")
                              : t(language, "hkDescDevPair")}
                        </span>
                      )}
                    </td>
                    <td data-col={t(language, "hkColStatus")} className="py-1.5 px-2.5">
                      {!b.enabled || b.vk === 0 ? (
                        <span className="text-[10px] mono-num text-studio-dim">
                          {t(language, "hkStatusDisabled")}
                        </span>
                      ) : registrationError === REGISTRATION_PENDING ? (
                        <span className="text-[10px] mono-num text-studio-dim">
                          {tr(language, "PENDING", "\u041e\u0416\u0418\u0414\u0410\u041d\u0418\u0415")}
                        </span>
                      ) : registrationError ? (
                        <span
                          title={registrationError}
                          className="inline-flex items-center gap-1 text-[10px] mono-num text-studio-danger"
                        >
                          <AlertTriangle className="w-3 h-3" />
                          <span>{t(language, "hkStatusConflict")}</span>
                        </span>
                      ) : (
                        <span className="inline-flex items-center gap-1 text-[10px] mono-num text-studio-green">
                          <Check className="w-3 h-3" />
                          <span>{t(language, "hkStatusActive")}</span>
                        </span>
                      )}
                    </td>
                    <td className="py-1.5 px-2.5 text-right">
                      <button
                        disabled={savePending}
                        type="button"
                        onClick={() => removeBinding(b.id)}
                        className="p-1 text-studio-dim hover:text-studio-danger"
                        title={tr(language, "Remove hotkey", "Удалить хоткей")}
                      >
                        <Trash2 className="w-3.5 h-3.5" />
                      </button>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>
    </div>
  );
}
