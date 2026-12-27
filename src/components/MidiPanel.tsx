import { useEffect, useState } from "react";
import { MidiSurfacePanel } from "./MidiSurfacePanel";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Plus, Radio, RefreshCw, Sliders, Trash2 } from "lucide-react";
import type {
  AppChannelGroup,
  AppLanguage,
  AudioProfile,
  MidiAction,
  MidiActivityEvent,
  MidiBinding,
  MidiConfig,
  MidiDeviceInfo,
  MidiKind,
} from "../types/audio";
import { t, tr } from "../lib/i18n";

interface MidiPanelProps {
  active?: boolean;
  language: AppLanguage;
  config: MidiConfig;
  groups: AppChannelGroup[];
  profiles: AudioProfile[];
  onSave: (next: MidiConfig) => void;
}

export function MidiPanel({
  active = true,
  language,
  config,
  groups,
  profiles,
  onSave,
}: MidiPanelProps) {
  const [surfaceSelected,setSurfaceSelected]=useState(false);
  const [devices, setDevices] = useState<MidiDeviceInfo[]>([]);
  const [learningId, setLearningId] = useState<string | null>(null);
  const [lastActivity, setLastActivity] = useState<MidiActivityEvent | null>(null);

  const refreshDevices = async () => {
    try {
      const list = await invoke<MidiDeviceInfo[]>("get_midi_devices");
      setDevices(list);
    } catch {
      // Ignore transient lookup error
    }
  };

  useEffect(() => {
    if (!active) { setLearningId(null); return; }
    let disposed = false;
    void refreshDevices();

    const unlistenDevices = listen<MidiDeviceInfo[]>("midi://devices", (e) => {
      setDevices(e.payload);
    });
    const unlistenActivity = listen<MidiActivityEvent>("midi://activity", (e) => {
      setLastActivity(e.payload);
    });
    const unlistenLearned = listen<MidiActivityEvent>("midi://learned", (e) => {
      if (disposed) return;
      const ev = e.payload;
      setLastActivity(ev);
      if (learningId === "__new__") {
        const defaultApp = groups[0]?.app_key ?? "";
        const defaultAppName = groups[0]?.app_name ?? null;
        const nextAction: MidiAction =
          ev.kind === "note"
            ? { type: "toggle_mic_mute" }
            : defaultApp
              ? { type: "app_volume", app_key: defaultApp, app_name: defaultAppName }
              : { type: "master_volume" };

        const created: MidiBinding = {
          id: `midi-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
          device_name: ev.device_name === "Virtual MIDI Controller" ? null : ev.device_name,
          channel: ev.channel,
          kind: ev.kind,
          number: ev.number,
          action: nextAction,
          enabled: true,
        };
        onSave({ ...config, bindings: [...config.bindings, created] });
      } else if (learningId) {
        onSave({
          ...config,
          bindings: config.bindings.map((b) =>
            b.id === learningId
              ? {
                  ...b,
                  device_name: ev.device_name === "Virtual MIDI Controller" ? null : ev.device_name,
                  channel: ev.channel,
                  kind: ev.kind,
                  number: ev.number,
                }
              : b
          ),
        });
      }
      setLearningId(null);
    });

    return () => {
      disposed = true;
      void unlistenDevices.then((u) => u());
      void unlistenActivity.then((u) => u());
      void unlistenLearned.then((u) => u());
    };
  }, [active, learningId, config, groups, onSave]);

  useEffect(() => {
    if (!active || !learningId) return;
    void invoke("set_midi_learn", { active: true }).catch(() => undefined);
    return () => {
      void invoke("set_midi_learn", { active: false }).catch(() => undefined);
    };
  }, [active, learningId]);

  const knownApps = new Map<string, string>();
  for (const g of groups) {
    if (!g.is_system_service) {
      knownApps.set(g.app_key, g.app_name);
    }
  }
  for (const b of config.bindings) {
    if (
      (b.action.type === "app_volume" || b.action.type === "mute_app") &&
      b.action.app_key &&
      !knownApps.has(b.action.app_key)
    ) {
      knownApps.set(
        b.action.app_key,
        b.action.app_name || b.action.app_key.split(/[\\/]/).pop() || b.action.app_key
      );
    }
  }

  const addManualBinding = () => {
    const defaultApp = groups[0]?.app_key ?? "";
    const defaultAppName = groups[0]?.app_name ?? null;
    const binding: MidiBinding = {
      id: `midi-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
      device_name: null,
      channel: 1,
      kind: "cc",
      number: 7,
      action: defaultApp
        ? { type: "app_volume", app_key: defaultApp, app_name: defaultAppName }
        : { type: "master_volume" },
      enabled: true,
    };
    onSave({ ...config, bindings: [...config.bindings, binding] });
  };

  const updateBinding = (id: string, patch: Partial<MidiBinding>) => {
    onSave({
      ...config,
      bindings: config.bindings.map((b) => (b.id === id ? { ...b, ...patch } : b)),
    });
  };

  const updateActionType = (id: string, type: MidiAction["type"]) => {
    const defaultApp = groups[0]?.app_key ?? "";
    const defaultAppName = groups[0]?.app_name ?? null;
    const defaultProfile = profiles[0]?.id ?? "gaming";

    let action: MidiAction;
    switch (type) {
      case "app_volume":
        action = { type: "app_volume", app_key: defaultApp, app_name: defaultAppName };
        break;
      case "active_window_volume":
        action = { type: "active_window_volume" };
        break;
      case "master_volume":
        action = { type: "master_volume" };
        break;
      case "mute_app":
        action = { type: "mute_app", app_key: defaultApp, app_name: defaultAppName };
        break;
      case "toggle_mic_mute":
        action = { type: "toggle_mic_mute" };
        break;
      case "apply_profile":
        action = { type: "apply_profile", profile_id: defaultProfile };
        break;
    }
    updateBinding(id, { action });
  };

  const removeBinding = (id: string) => {
    onSave({
      ...config,
      bindings: config.bindings.filter((b) => b.id !== id),
    });
  };

  const simulateSignal = (kind: MidiKind, channel: number, number: number, value: number) => {
    void invoke("simulate_midi_message", { kind, channel, number, value });
  };

  return (
    <div className="fp-midi flex flex-col gap-2.5 text-xs">
      {active && <MidiSurfacePanel language={language} groups={groups} enabled={config.enabled} onExclusiveChange={setSurfaceSelected} />}
      <fieldset disabled={surfaceSelected} className="min-w-0 flex flex-col gap-2.5">
      {/* Top Bar: Toggle + Connected Devices + Live Signal + Learn */}
      <div className="flex flex-wrap items-center justify-between gap-2 bg-studio-bg border border-studio-border rounded px-2.5 py-2">
        <div className="fp-midi-stats flex flex-wrap items-center gap-2">
          <div className="inline-flex items-center bg-studio-strip border border-studio-border rounded p-0.5">
            <button
              type="button"
              onClick={() => onSave({ ...config, enabled: false })}
              className={`px-2 py-0.5 rounded-sm text-[10px] mono-num font-semibold border ${
                !config.enabled
                  ? "bg-studio-active border-studio-dim text-studio-muted"
                  : "border-transparent text-studio-dim hover:text-studio-muted"
              }`}
            >
              {t(language, "midiBypassed")}
            </button>
            <button
              type="button"
              onClick={() => onSave({ ...config, enabled: true })}
              className={`inline-flex items-center gap-1.5 px-2 py-0.5 rounded-sm text-[10px] mono-num font-semibold border ${
                config.enabled
                  ? "bg-studio-green/10 border-studio-green text-studio-green"
                  : "border-transparent text-studio-muted hover:text-studio-text"
              }`}
            >
              <span
                className={`w-1.5 h-1.5 rounded-full ${
                  config.enabled ? "bg-studio-green" : "bg-studio-dim"
                }`}
              />
              <span>{t(language, "midiEnabled")}</span>
            </button>
          </div>

          <div className="flex items-center gap-1.5 bg-studio-strip border border-studio-border rounded px-2 py-1">
            <Sliders className="w-3 h-3 text-studio-accent" />
            <span className="text-[11px] mono-num text-studio-text">
              {devices.length > 0
                ? devices.map((d) => d.name).join(" · ")
                : t(language, "midiZeroDevices")}
            </span>
            <button
              type="button"
              onClick={() => void refreshDevices()}
              title={tr(language, "Rescan MIDI devices", "Найти MIDI-устройства заново")}
              className="text-studio-muted hover:text-studio-text ml-1"
            >
              <RefreshCw className="w-3 h-3" />
            </button>
          </div>

          {lastActivity && (
            <div className="flex items-center gap-2 bg-studio-strip border border-studio-border rounded px-2 py-1">
              <span className="text-[10px] mono-num text-studio-accent">
                CH{lastActivity.channel} · {lastActivity.kind.toUpperCase()}
                {lastActivity.number} · {lastActivity.value}
              </span>
              <div className="w-12 h-1.5 bg-studio-bg border border-studio-border rounded-sm overflow-hidden">
                <div
                  className="h-full bg-studio-accent"
                  style={{ width: `${Math.round((lastActivity.value / 127) * 100)}%` }}
                />
              </div>
            </div>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          <button
            type="button"
            onClick={() => simulateSignal("cc", 1, 7, 90)}
            className="px-2 py-1 bg-studio-strip border border-studio-border rounded text-[11px] mono-num text-studio-muted hover:text-studio-text"
          >
            {t(language, "midiTestKnob")}
          </button>
          <button
            type="button"
            onClick={() => simulateSignal("note", 1, 36, 127)}
            className="px-2 py-1 bg-studio-strip border border-studio-border rounded text-[11px] mono-num text-studio-muted hover:text-studio-text"
          >
            {t(language, "midiTestPad")}
          </button>
          <button
            type="button"
            onClick={() => setLearningId(learningId === "__new__" ? null : "__new__")}
            className={`inline-flex items-center gap-1 px-2.5 py-1 rounded text-[11px] font-medium border transition-colors ${
              learningId === "__new__"
                ? "bg-studio-warn/10 border-studio-warn text-studio-warn"
                : "bg-studio-strip border-studio-border text-studio-accent hover:border-studio-accent"
            }`}
          >
            <Radio className="w-3 h-3" />
            <span>
              {learningId === "__new__" ? t(language, "midiLearning") : t(language, "midiLearn")}
            </span>
          </button>
          <button
            type="button"
            onClick={addManualBinding}
            className="inline-flex items-center gap-1 px-2.5 py-1 bg-studio-accent text-on-accent font-semibold rounded text-[11px]"
          >
            <Plus className="w-3 h-3" />
            <span>{t(language, "midiAddBinding")}</span>
          </button>
        </div>
      </div>

      {/* Bindings Table */}
      <div className="fp-bindings fp-midi-bindings bg-studio-bg border border-studio-border rounded overflow-x-auto max-h-36 overflow-y-auto">
        {config.bindings.length === 0 ? (
          <div className="px-3 py-4 text-center text-studio-dim text-[11px]">
            {t(language, "midiNoDevices")}
          </div>
        ) : (
          <table className="w-full text-left border-collapse">
            <thead>
              <tr className="border-b border-studio-border text-[10px] uppercase tracking-wider text-studio-dim bg-studio-strip">
                <th className="py-1.5 px-2.5 w-10">{t(language, "hkColOn")}</th>
                <th className="py-1.5 px-2.5 w-40">{t(language, "midiColControl")}</th>
                <th className="py-1.5 px-2.5 w-16">{t(language, "midiColCh")}</th>
                <th className="py-1.5 px-2.5 w-20">{t(language, "midiColKind")}</th>
                <th className="py-1.5 px-2.5 w-20">{t(language, "midiColNum")}</th>
                <th className="py-1.5 px-2.5 w-44">{t(language, "midiColAction")}</th>
                <th className="py-1.5 px-2.5">{t(language, "midiColTarget")}</th>
                <th className="py-1.5 px-2.5 w-10"></th>
              </tr>
            </thead>
            <tbody>
              {config.bindings.map((b) => {
                const isLearning = learningId === b.id;
                return (
                  <tr key={b.id} className="border-b border-studio-border/60 last:border-b-0">
                    <td data-col={t(language, "hkColOn")} className="py-1.5 px-2.5">
                      <input
                        type="checkbox"
                        checked={b.enabled}
                        onChange={(e) => updateBinding(b.id, { enabled: e.target.checked })}
                        className="accent-studio-accent cursor-pointer"
                      />
                    </td>
                    <td data-col={t(language, "midiColControl")} className="py-1.5 px-2.5">
                      <button
                        type="button"
                        onClick={() => setLearningId(isLearning ? null : b.id)}
                        className={`w-full text-left px-2 py-1 rounded border mono-num text-[11px] truncate ${
                          isLearning
                            ? "bg-studio-warn/10 border-studio-warn text-studio-warn"
                            : "bg-studio-strip border-studio-border text-studio-text hover:border-studio-accent"
                        }`}
                      >
                        {isLearning
                          ? t(language, "midiLearning")
                          : `${b.device_name || t(language, "midiAnyDevice")} · ${b.kind.toUpperCase()}${b.number}`}
                      </button>
                    </td>
                    <td data-col={t(language, "midiColCh")} className="py-1.5 px-2.5">
                      <input
                        type="number"
                        min={0}
                        max={16}
                        value={b.channel}
                        onChange={(e) =>
                          updateBinding(b.id, {
                            channel: Math.max(0, Math.min(16, Number(e.target.value) || 0)),
                          })
                        }
                        title="0 = Any channel, 1..16 = specific MIDI channel"
                        className="w-12 bg-studio-strip border border-studio-border rounded px-1.5 py-0.5 mono-num text-[11px] text-studio-text"
                      />
                    </td>
                    <td data-col={t(language, "midiColKind")} className="py-1.5 px-2.5">
                      <select
                        value={b.kind}
                        onChange={(e) =>
                          updateBinding(b.id, { kind: e.target.value as MidiKind })
                        }
                        className="bg-studio-strip border border-studio-border rounded px-1.5 py-0.5 text-[11px] mono-num text-studio-text"
                      >
                        <option value="cc">CC</option>
                        <option value="note">Note</option>
                      </select>
                    </td>
                    <td data-col={t(language, "midiColNum")} className="py-1.5 px-2.5">
                      <input
                        type="number"
                        min={0}
                        max={127}
                        value={b.number}
                        onChange={(e) =>
                          updateBinding(b.id, {
                            number: Math.max(0, Math.min(127, Number(e.target.value) || 0)),
                          })
                        }
                        className="w-14 bg-studio-strip border border-studio-border rounded px-1.5 py-0.5 mono-num text-[11px] text-studio-text"
                      />
                    </td>
                    <td data-col={t(language, "midiColAction")} className="py-1.5 px-2.5">
                      <select
                        value={b.action.type}
                        onChange={(e) =>
                          updateActionType(b.id, e.target.value as MidiAction["type"])
                        }
                        className="w-full bg-studio-strip border border-studio-border rounded px-2 py-1 text-xs text-studio-text"
                      >
                        <option value="app_volume">{t(language, "midiActAppVol")}</option>
                        <option value="active_window_volume">{t(language, "midiActFocusedVol")}</option>
                        <option value="master_volume">{t(language, "midiActMasterVol")}</option>
                        <option value="mute_app">{t(language, "midiActMuteApp")}</option>
                        <option value="toggle_mic_mute">{t(language, "midiActMicMute")}</option>
                        <option value="apply_profile">{t(language, "midiActProfile")}</option>
                      </select>
                    </td>
                    <td data-col={t(language, "midiColTarget")} className="py-1.5 px-2.5">
                      {(b.action.type === "app_volume" || b.action.type === "mute_app") && (
                        <select
                          value={b.action.app_key}
                          onChange={(e) => {
                            const key = e.target.value;
                            updateBinding(b.id, {
                              action: {
                                type: b.action.type as "app_volume" | "mute_app",
                                app_key: key,
                                app_name: knownApps.get(key) ?? null,
                              },
                            });
                          }}
                          className="w-full bg-studio-strip border border-studio-border rounded px-2 py-1 text-xs text-studio-text max-w-[180px]"
                        >
                          <option value="">{t(language, "hkSelectApp")}</option>
                          {Array.from(knownApps.entries()).map(([k, name]) => (
                            <option key={k} value={k}>
                              {name}
                            </option>
                          ))}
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
                      {(b.action.type === "master_volume" ||
                        b.action.type === "active_window_volume" ||
                        b.action.type === "toggle_mic_mute") && (
                        <span className="text-[11px] mono-num text-studio-dim">
                          {b.action.type === "master_volume"
                            ? t(language, "midiDescMaster")
                            : b.action.type === "active_window_volume"
                              ? t(language, "midiDescFocused")
                              : t(language, "midiDescMic")}
                        </span>
                      )}
                    </td>
                    <td className="py-1.5 px-2.5 text-right">
                      <button
                        type="button"
                        onClick={() => removeBinding(b.id)}
                        className="p-1 text-studio-dim hover:text-studio-danger"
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
      </fieldset>
    </div>
  );
}
