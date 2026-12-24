import { useEffect, useState } from "react";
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
import { getDeviceDisplayName, t, tr } from "../lib/i18n";

interface HotkeysPanelProps {
  language: AppLanguage;
  deviceAliases: Record<string, string>;
  bindings: HotkeyBinding[];
  toggleDevices: ToggleDevicesConfig;
  outputs: AudioDevice[];
  groups: AppChannelGroup[];
  profiles: AudioProfile[];
  onSaveBindings: (next: HotkeyBinding[]) => void;
  onSaveToggleDevices: (next: ToggleDevicesConfig) => void;
  onTestOsd: () => void;
}

export function HotkeysPanel({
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

  useEffect(() => {
    if (!recordingId) return;
    const onKeyDown = (e: KeyboardEvent) => {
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
      onSaveBindings(next);
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [recordingId, bindings, onSaveBindings]);

  const addBinding = (partial?: Partial<HotkeyBinding>) => {
    const id = `hk-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
    const next: HotkeyBinding = {
      id,
      modifiers: partial?.modifiers ?? 0,
      vk: partial?.vk ?? 0,
      shortcut_label: partial?.shortcut_label ?? t(language, "hkClickToBind"),
      action: partial?.action ?? { type: "active_window_mute" },
      enabled: partial?.vk ? true : false,
    };
    onSaveBindings([...bindings, next]);
    if (!partial?.vk) {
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

    onSaveBindings(bindings.map((b) => (b.id === id ? { ...b, action } : b)));
  };

  const updateBinding = (id: string, patch: Partial<HotkeyBinding>) => {
    onSaveBindings(bindings.map((b) => (b.id === id ? { ...b, ...patch } : b)));
  };

  const removeBinding = (id: string) => {
    onSaveBindings(bindings.filter((b) => b.id !== id));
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
    <div className="flex flex-col gap-2.5 text-xs">
      {/* Top Row: Toggle Output Pair + Quick Presets + Add */}
      <div className="flex flex-wrap items-center justify-between gap-2 bg-studio-bg border border-studio-border rounded px-2.5 py-2">
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-[10px] uppercase tracking-wider text-studio-muted">
            {t(language, "hkPairLabel")}
          </span>
          <select
            value={toggleDevices.device_a_id ?? ""}
            onChange={(e) =>
              onSaveToggleDevices({
                ...toggleDevices,
                device_a_id: e.target.value || null,
              })
            }
            className="bg-studio-strip border border-studio-border rounded px-2 py-1 text-xs text-studio-text max-w-[190px]"
          >
            <option value="">{t(language, "hkDevA")}</option>
            {outputs.map((d) => (
              <option key={d.id} value={d.id}>
                {getDeviceDisplayName(d, deviceAliases)}
              </option>
            ))}
          </select>
          <span className="mono-num text-studio-dim">↔</span>
          <select
            value={toggleDevices.device_b_id ?? ""}
            onChange={(e) =>
              onSaveToggleDevices({
                ...toggleDevices,
                device_b_id: e.target.value || null,
              })
            }
            className="bg-studio-strip border border-studio-border rounded px-2 py-1 text-xs text-studio-text max-w-[190px]"
          >
            <option value="">{t(language, "hkDevB")}</option>
            {outputs.map((d) => (
              <option key={d.id} value={d.id}>
                {getDeviceDisplayName(d, deviceAliases)}
              </option>
            ))}
          </select>
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          <button
            type="button"
            onClick={onTestOsd}
            className="flex items-center gap-1 px-2 py-1 bg-studio-strip border border-studio-border rounded text-[11px] text-studio-muted hover:text-studio-text hover:border-studio-accent"
          >
            <Eye className="w-3 h-3" />
            <span>{t(language, "hkPreviewOsd")}</span>
          </button>
          <button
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
      <div className="bg-studio-bg border border-studio-border rounded overflow-x-auto max-h-36 overflow-y-auto">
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
                return (
                  <tr key={b.id} className="border-b border-studio-border/60 last:border-b-0">
                    <td className="py-1.5 px-2.5">
                      <input
                        type="checkbox"
                        checked={b.enabled}
                        onChange={(e) => updateBinding(b.id, { enabled: e.target.checked })}
                        className="accent-studio-accent cursor-pointer"
                      />
                    </td>
                    <td className="py-1.5 px-2.5">
                      <button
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
                    <td className="py-1.5 px-2.5">
                      <select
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
                    <td className="py-1.5 px-2.5">
                      {b.action.type === "mute_app" && (
                        <select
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
                    <td className="py-1.5 px-2.5">
                      {!b.enabled || b.vk === 0 ? (
                        <span className="text-[10px] mono-num text-studio-dim">
                          {t(language, "hkStatusDisabled")}
                        </span>
                      ) : b.registration_error ? (
                        <span
                          title={b.registration_error}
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
