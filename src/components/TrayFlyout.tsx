import { parameterContext } from "../lib/duckingParameters";
import { useCallback, useEffect, useRef, useState, type SetStateAction } from "react";
import { AudioSnapshotRevisionGate } from "../lib/audioSnapshotRevision";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { ConfigRevisionGate } from "../lib/configRevision";
import {
  ArrowLeftRight,
  Lock,
  Maximize2,
  Mic,
  MicOff,
  Speaker,
  Unlock,
  Volume2,
  VolumeX,
} from "lucide-react";
import type { AppConfig, AudioSnapshot, MeterFrame } from "../types/audio";
import { BrandLogo } from "./BrandLogo";
import { formatPercent, meterStore } from "../lib/meterStore";
import { playMicCue } from "../lib/audioCue";
import {
  getDistinctDeviceDisplayLabels,
  getShortDeviceDisplayName,
  normalizeLang,
  t,
  tr,
} from "../lib/i18n";
import { HorizontalStudioFader } from "./StudioFader";
import { PeakMeterCanvas } from "./PeakMeterCanvas";
import { useAppIcon } from "../lib/iconStore";
import type { ReactNode } from "react";

export function TrayFlyout() {
  const [snapshot, setRawSnapshot] = useState<AudioSnapshot | null>(null);
  const audioSnapshotRevision = useRef(new AudioSnapshotRevisionGate());
  const setSnapshot = useCallback((next: SetStateAction<AudioSnapshot | null>) => {
    if (typeof next !== "function" && next && !audioSnapshotRevision.current.accept(next.runtime_audio_revision)) return;
    setRawSnapshot(next);
  }, []);
  const [config, setConfig] = useState<AppConfig | null>(null);
  const configRevision=useRef(new ConfigRevisionGate());
  const acceptConfig=useCallback((cfg:AppConfig)=>{
    if(configRevision.current.accept(cfg.runtime_config_revision)) setConfig(cfg);
  },[]);
  const language = normalizeLang(config?.language);
  useEffect(() => { document.documentElement.lang = language; }, [language]);
  const deviceAliases = config?.device_aliases ?? {};

  const loadState = useCallback(async () => {
    try {
      const [snap, cfg] = await Promise.all([
        invoke<AudioSnapshot>("get_audio_snapshot"),
        invoke<AppConfig>("get_app_config"),
      ]);
      setSnapshot(snap);
      acceptConfig(cfg);
    } catch {
      // Transient IPC retry on focus
    }
  }, [acceptConfig]);

  useEffect(() => {
    void loadState();

    const unlistenMeters = listen<MeterFrame>("audio://meters", (e) => {
      meterStore.update(e.payload);
    });
    const unlistenSessions = listen<AudioSnapshot>("audio://sessions", (e) => {
      setSnapshot(e.payload);
    });
    const unlistenConfig = listen<AppConfig>("config://updated", (e) => {
      acceptConfig(e.payload);
    });
    const unlistenDuckingParameters = listen<AppConfig>("ducking://parameters_updated", (e) => {
      acceptConfig(e.payload);
    });
    // Mic state is reconciled by revisioned audio://sessions snapshots.

    const onFocus = () => void loadState();
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        void invoke("hide_flyout");
      }
    };

    window.addEventListener("focus", onFocus);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      void unlistenMeters.then((u) => u());
      void unlistenSessions.then((u) => u());
      void unlistenConfig.then((u) => u());
      void unlistenDuckingParameters.then((u) => u());
      window.removeEventListener("focus", onFocus);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [loadState,acceptConfig]);

  const outputs = snapshot?.outputs ?? [];
  const outputLabels = getDistinctDeviceDisplayLabels(outputs, deviceAliases);
  const masterVol = snapshot?.master_volume ?? 1;
  const masterMuted = snapshot?.master_muted ?? false;
  const micMuted = snapshot?.default_input_muted ?? false;
  const profiles = config?.profiles ?? [];
  const activeProfileId = config?.active_profile_id ?? snapshot?.active_profile_id ?? null;

  const allGroups = snapshot?.groups ?? [];
  const activeGroups = allGroups.filter((g) => g.is_active);
  const displayGroups = activeGroups.length > 0 ? activeGroups : allGroups;

  const duckEnabled = config?.ducking?.enabled ?? false;
  const activeRule = config?.auto_scenes?.rules.find(
    (r) => r.id === config?.auto_scenes?.active_rule_id
  );

  const handleToggleDucking = async () => {
    if (!config) return;
    const nextDuck = { ...config.ducking, enabled: !config.ducking.enabled };
    setConfig({ ...config, ducking: nextDuck });
    try {
      const cfg = await invoke<AppConfig>("set_ducking_config", { config: nextDuck, expected: parameterContext(config) });
      acceptConfig(cfg);
    } catch { await loadState(); }
  };

  const handleToggleLock = async (appKey: string, locked: boolean) => {
    const [snap, cfg] = await invoke<[AudioSnapshot, AppConfig]>("toggle_lock_app", {
      appKey,
      locked,
    });
    setSnapshot(snap);
    acceptConfig(cfg);
  };

  const handleRouteApp = async (appKey: string, deviceId: string) => {
    const snap = await invoke<AudioSnapshot>("set_app_output_device", {
      appKey,
      deviceId: deviceId || null,
    });
    setSnapshot(snap);
  };

  const handleMasterVolume = (volume: number) => {
    setSnapshot((prev) => (prev ? { ...prev, master_volume: volume } : prev));
    void invoke("set_master_volume", { volume });
  };

  const handleMasterMute = (muted: boolean) => {
    setSnapshot((prev) => (prev ? { ...prev, master_muted: muted } : prev));
    void invoke("set_master_mute", { muted });
  };

  const handleInputMute = () => {
    const next = !micMuted;
    playMicCue(next);
    setSnapshot((prev) => (prev ? { ...prev, default_input_muted: next } : prev));
    void invoke<AudioSnapshot>("set_input_mute", { muted: next }).then(setSnapshot);
  };

  const handleSelectOutput = async (deviceId: string) => {
    if (!deviceId) return;
    const snap = await invoke<AudioSnapshot>("set_default_device", {
      deviceId,
      flow: "render",
    });
    setSnapshot(snap);
  };

  const handleAppVolume = (appKey: string, volume: number) => {
    setSnapshot((prev) =>
      prev
        ? {
            ...prev,
            groups: prev.groups.map((g) =>
              g.app_key === appKey ? { ...g, volume } : g
            ),
          }
        : prev
    );
    void invoke("set_app_volume", { appKey, volume });
  };

  const handleAppMute = (appKey: string, muted: boolean) => {
    setSnapshot((prev) =>
      prev
        ? {
            ...prev,
            groups: prev.groups.map((g) =>
              g.app_key === appKey ? { ...g, is_muted: muted } : g
            ),
          }
        : prev
    );
    void invoke("set_app_mute", { appKey, muted });
  };

  const handleApplyProfile = async (profileId: string) => {
    const [snap, cfg] = await invoke<[AudioSnapshot, AppConfig]>("apply_profile", {
      profileId,
    });
    setSnapshot(snap);
    acceptConfig(cfg);
  };

  return (
    <div className="h-screen w-screen bg-studio-bg text-studio-text border border-studio-border flex flex-col overflow-hidden select-none">
      {/* Header */}
      <header className="bg-studio-strip border-b border-studio-border px-2.5 py-2 flex items-center justify-between gap-2 shrink-0">
        <div className="flex items-center gap-2">
          <BrandLogo size={19} />
          <div className="leading-tight">
            <div className="text-[11px] font-semibold uppercase tracking-wider text-studio-text">
              FlowMix
            </div>
            <div className="flex items-center gap-1 text-[9px] mono-num text-studio-muted">
              <span
                className={`w-1.5 h-1.5 rounded-full ${
                  micMuted ? "bg-studio-danger" : "bg-studio-green"
                }`}
              />
              <span>{t(language, "flyoutQuick")}</span>
            </div>
          </div>
        </div>

        <div className="flex items-center gap-1">
          <button
            type="button"
            onClick={() => void handleToggleDucking()}
            title={tr(language, "Toggle Auto-Ducking", "Вкл/выкл Auto-Ducking")}
            className={`px-1.5 py-1 rounded text-[9px] mono-num font-semibold border transition-colors ${
              duckEnabled
                ? "bg-studio-green/10 border-studio-green text-studio-green"
                : "bg-studio-bg border-studio-border text-studio-dim hover:text-studio-text"
            }`}
          >
            {duckEnabled ? t(language, "flyoutDuckOn") : t(language, "flyoutDuckOff")}
          </button>

          <button
            type="button"
            onClick={handleInputMute}
            disabled={!snapshot?.default_input_id}
            title={micMuted ? "Unmute microphone" : "Mute microphone"}
            className={`inline-flex items-center gap-1 px-1.5 py-1 rounded text-[10px] mono-num font-semibold border transition-colors ${
              micMuted
                ? "bg-studio-danger/10 border-studio-danger text-studio-danger"
                : "bg-studio-bg border-studio-border text-studio-muted hover:text-studio-text hover:border-studio-accent"
            }`}
          >
            {micMuted ? <MicOff className="w-3 h-3" /> : <Mic className="w-3 h-3" />}
            <span>{micMuted ? t(language, "micOff") : t(language, "mic")}</span>
          </button>

          <button
            type="button"
            onClick={() => void invoke("show_full_view")}
            className="inline-flex items-center gap-1 px-2 py-1 rounded text-[11px] font-medium bg-studio-active border border-studio-accent/70 text-studio-accent hover:border-studio-accent"
          >
            <Maximize2 className="w-3 h-3" />
            <span>{t(language, "flyoutFullView")}</span>
          </button>
        </div>
      </header>

      {/* Quick Output Selector + Master + Scenes */}
      <div className="bg-studio-strip/60 border-b border-studio-border px-2.5 py-2 flex flex-col gap-2 shrink-0">
        <div className="flex items-center gap-1.5">
          <div className="flex-1 min-w-0 flex items-center gap-1.5 bg-studio-bg border border-studio-border rounded px-2 py-1">
            <Speaker className="w-3.5 h-3.5 text-studio-accent shrink-0" />
            <span className="text-[9px] mono-num uppercase text-studio-muted shrink-0">
              {t(language, "out")}
            </span>
            <select
              value={snapshot?.default_output_id ?? ""}
              onChange={(e) => void handleSelectOutput(e.target.value)}
              aria-label={tr(language, "Output device", "Устройство вывода")}
              className="bg-transparent text-xs text-studio-text focus:outline-none w-full truncate cursor-pointer"
            >
              {outputs.length === 0 && <option value="">No outputs</option>}
              {outputs.map((dev) => (
                <option key={dev.id} value={dev.id} className="bg-studio-strip text-studio-text">
                  {outputLabels.get(dev.id)}
                </option>
              ))}
            </select>
          </div>
          {outputs.length >= 2 && (
            <button
              type="button"
              onClick={async () => {
                const snap = await invoke<AudioSnapshot>("toggle_output_pair_now");
                setSnapshot(snap);
              }}
              title={t(language, "swapOutputsTip")}
              className="px-2 py-1 rounded border border-studio-border bg-studio-bg text-[10px] mono-num text-studio-muted hover:text-studio-accent hover:border-studio-accent shrink-0 flex items-center gap-1"
            >
              <ArrowLeftRight className="w-3 h-3" />
              <span>A↔B</span>
            </button>
          )}
        </div>

        <div className="flex items-center gap-2 bg-studio-bg border border-studio-border rounded px-2 py-1.5">
          <span className="text-[9px] mono-num uppercase tracking-wider text-studio-muted shrink-0">
            {t(language, "master")}
          </span>
          <button
            type="button"
            onClick={() => handleMasterMute(!masterMuted)}
            className={`p-1 rounded-sm border shrink-0 ${
              masterMuted
                ? "bg-studio-danger/10 border-studio-danger text-studio-danger"
                : "bg-studio-active border-studio-border text-studio-text"
            }`}
          >
            {masterMuted ? <VolumeX className="w-3 h-3" /> : <Volume2 className="w-3 h-3" />}
          </button>
          <div className="flex-1 min-w-0 flex flex-col gap-0.5">
            <HorizontalStudioFader
              value={masterVol}
              muted={masterMuted}
              resetValue={1}
              ariaLabel="Flyout Master Volume"
              onChange={handleMasterVolume}
            />
            <PeakMeterCanvas
              source="master"
              orientation="horizontal"
              muted={masterMuted}
              className="w-full h-1.5 border border-studio-border rounded-sm"
            />
          </div>
          <span className="w-9 text-right text-[11px] mono-num font-semibold text-studio-text shrink-0">
            {formatPercent(masterVol)}
          </span>
        </div>

        {(profiles.length > 0 || activeRule) && (
          <div className="flex items-center gap-1 overflow-x-auto pb-0.5">
            {activeRule && (
              <span className="px-1.5 py-0.5 text-[9px] mono-num bg-studio-green/10 border border-studio-green/60 text-studio-green rounded shrink-0">
                {t(language, "autoPrefix")}: {activeRule.exe_name}
              </span>
            )}
            {profiles.map((p) => {
              const active = p.id === activeProfileId;
              return (
                <button
                  key={p.id}
                  type="button"
                  onClick={() => void handleApplyProfile(p.id)}
                  className={`px-2 py-0.5 text-[10px] font-medium rounded border shrink-0 transition-colors ${
                    active
                      ? "bg-studio-active border-studio-accent text-studio-accent"
                      : "bg-studio-bg border-studio-border text-studio-muted hover:text-studio-text"
                  }`}
                >
                  {p.name}
                </button>
              );
            })}
          </div>
        )}
      </div>

      {/* Active App Channels List */}
      <div className="flex-1 min-h-0 overflow-y-auto p-2.5 flex flex-col gap-1.5">
        {displayGroups.length === 0 ? (
          <div className="flex-1 flex items-center justify-center text-[11px] text-studio-dim text-center px-4">
            {t(language, "flyoutEmpty")}
          </div>
        ) : (
          displayGroups.map((grp) => (
            <div
              key={grp.group_id}
              className={`bg-studio-strip border rounded px-2 py-1.5 flex items-center gap-2 ${
                grp.is_ducked ? "border-studio-warn/70" : "border-studio-border"
              }`}
            >
              <div className="w-6 h-6 rounded-sm bg-studio-bg border border-studio-border flex items-center justify-center shrink-0 overflow-hidden">
                <AppIconImg
                  appKey={grp.app_key}
                  inline={grp.icon_base64}
                  alt={grp.app_name}
                  className="w-4 h-4 object-contain"
                  fallback={<Volume2 className="w-3.5 h-3.5 text-studio-muted" />}
                />
              </div>

              <div className="flex-1 min-w-0 flex flex-col gap-1">
                <div className="flex items-center justify-between gap-1.5">
                  <div className="flex items-center gap-1 min-w-0">
                    <span className="text-[11px] font-medium text-studio-text truncate">
                      {grp.app_name}
                    </span>
                    <button
                      type="button"
                      onClick={() => void handleToggleLock(grp.app_key, !grp.is_locked)}
                      title={grp.is_locked ? t(language, "unlockVol") : t(language, "lockVol")}
                      className={`p-0.5 rounded-sm ${
                        grp.is_locked
                          ? "text-studio-warn"
                          : "text-studio-dim hover:text-studio-muted"
                      }`}
                    >
                      {grp.is_locked ? (
                        <Lock className="w-2.5 h-2.5" />
                      ) : (
                        <Unlock className="w-2.5 h-2.5" />
                      )}
                    </button>
                    {grp.is_ducked && (
                      <span className="text-[8px] mono-num px-1 rounded-sm bg-studio-warn/10 border border-studio-warn text-studio-warn shrink-0">
                        {t(language, "duckedTag")}
                      </span>
                    )}
                  </div>
                  {snapshot?.per_app_routing_supported &&
                  grp.is_active &&
                  grp.app_key !== "__system_sounds__" ? (
                    <select
                      value={grp.device_id}
                      onChange={(e) => void handleRouteApp(grp.app_key, e.target.value)}
                      title={outputLabels.get(grp.device_id) ?? grp.device_name}
                      className="bg-studio-bg border border-studio-border rounded-sm px-1 py-0.5 text-[9px] mono-num text-studio-accent max-w-[106px] truncate cursor-pointer focus:outline-none"
                    >
                      {outputs.map((dev) => (
                        <option key={dev.id} value={dev.id} className="bg-studio-strip text-studio-text">
                          {outputLabels.get(dev.id)}
                        </option>
                      ))}
                    </select>
                  ) : (
                    <span title={outputLabels.get(grp.device_id) ?? grp.device_name} className="text-[9px] mono-num text-studio-dim truncate max-w-[100px] shrink-0">
                      {getShortDeviceDisplayName(
                        grp.device_id,
                        grp.short_device_name,
                        deviceAliases
                      )}
                    </span>
                  )}
                </div>

                <div className="flex items-center gap-2">
                  <div className="flex-1 min-w-0 flex flex-col gap-0.5">
                    <HorizontalStudioFader
                      value={grp.volume}
                      muted={grp.is_muted}
                      disabled={grp.is_locked}
                      accentColor={grp.is_ducked ? "rgb(var(--studio-warn))" : "rgb(var(--studio-accent))"}
                      resetValue={1}
                      ariaLabel={`${grp.app_name} Flyout Volume`}
                      onChange={(v) => {
                        if (!grp.is_locked) handleAppVolume(grp.app_key, v);
                      }}
                    />
                    <PeakMeterCanvas
                      source="group"
                      sourceKey={grp.group_id}
                      orientation="horizontal"
                      muted={grp.is_muted || !grp.is_active}
                      className="w-full h-1.5 border border-studio-border rounded-sm"
                    />
                  </div>

                  <span className="w-9 text-right text-[10px] mono-num font-semibold text-studio-text shrink-0">
                    {formatPercent(grp.volume)}
                  </span>

                  <button
                    type="button"
                    onClick={() => handleAppMute(grp.app_key, !grp.is_muted)}
                    className={`px-1.5 py-0.5 text-[10px] mono-num font-semibold rounded-sm border shrink-0 ${
                      grp.is_muted
                        ? "bg-studio-danger/10 border-studio-danger text-studio-danger"
                        : "bg-studio-active border-studio-border text-studio-muted hover:text-studio-text"
                    }`}
                  >
                    M
                  </button>
                </div>
              </div>
            </div>
          ))
        )}
      </div>
    </div>
  );
}

/** App icon from the snapshot or the shared icon cache (events no longer carry icons). */
function AppIconImg({
  appKey,
  inline,
  alt,
  className,
  fallback,
}: {
  appKey: string;
  inline?: string | null;
  alt: string;
  className: string;
  fallback: ReactNode;
}) {
  const icon = useAppIcon(appKey, inline);
  return icon ? (
    <img src={icon} alt={alt} className={className} draggable={false} />
  ) : (
    <>{fallback}</>
  );
}
