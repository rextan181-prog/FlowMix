import { useEffect, useRef, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  AlertTriangle,
  ArrowLeftRight,
  CircleHelp,
  Command,
  Cpu,
  Mic,
  MicOff,
  Minus,
  Monitor,
  Moon,
  Plus,
  Save,
  Settings,
  Share2,
  Speaker,
  Square,
  Stethoscope,
  Trash2,
  Undo2,
  Volume2,
  VolumeX,
  Wifi,
  X,
} from "lucide-react";
import type { AppLanguage, AudioProfile, AudioSnapshot, DeviceFlow } from "../types/audio";
import { BrandLogo } from "./BrandLogo";
import { PeakMeterCanvas } from "./PeakMeterCanvas";
import { HorizontalStudioFader } from "./StudioFader";
import { formatPercent, linearToDbString } from "../lib/meterStore";
import { playMicCue } from "../lib/audioCue";
import {
  formatDeviceTelemetry,
  getDeviceDisplayName,
  getDistinctDeviceDisplayLabels,
  isBluetoothHfpDevice,
  t,
  tr,
} from "../lib/i18n";

function formatCountdown(sec: number): string {
  const m = Math.floor(sec / 60);
  const s = sec % 60;
  return `${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
}

interface TopMasterBarProps {
  language: AppLanguage;
  deviceAliases: Record<string, string>;
  snapshot: AudioSnapshot | null;
  profiles: AudioProfile[];
  activeProfileId: string | null;
  activeAutoRuleExe: string | null;
  remotePort?: number | null;
  hudEnabled?: boolean;
  compactMode: boolean;
  simpleMode: boolean;
  onOpenStudio: () => void;
  canUndo: boolean;
  onUndo: () => void;
  onSelectDevice: (deviceId: string, flow: DeviceFlow) => void;
  onToggleOutputPair: () => void;
  onSetSleepFade: (delaySeconds: number | null) => void;
  onMasterVolume: (volume: number) => void;
  onMasterMute: (muted: boolean) => void;
  onInputMute: (muted: boolean) => void;
  onApplyProfile: (profileId: string) => void;
  onCreateProfile: (name: string) => void;
  onSaveActiveProfile: () => void;
  onDeleteProfile: (profileId: string) => void;
  onOpenShare: () => void;
  onToggleHud: () => void;
  onOpenCommandPalette: () => void;
  onOpenSettings: () => void;
  doctorProblems: number;
  onOpenDoctor: () => void;
  onOpenHelp: () => void;
}

export function TopMasterBar({
  language,
  deviceAliases,
  snapshot,
  profiles,
  activeProfileId,
  activeAutoRuleExe,
  remotePort,
  hudEnabled,
  compactMode,
  simpleMode,
  onOpenStudio,
  canUndo,
  onUndo,
  onSelectDevice,
  onToggleOutputPair,
  onSetSleepFade,
  onMasterVolume,
  onMasterMute,
  onInputMute,
  onApplyProfile,
  onCreateProfile,
  onSaveActiveProfile,
  onDeleteProfile,
  onOpenShare,
  onToggleHud,
  onOpenCommandPalette,
  onOpenSettings,
  doctorProblems,
  onOpenDoctor,
  onOpenHelp,
}: TopMasterBarProps) {
  // The actual version stays available on the brand tooltip, not as a permanent status badge.
  const [appVersion, setAppVersion] = useState<string | null>(null);
  useEffect(() => {
    void getVersion()
      .then(setAppVersion)
      .catch(() => {});
  }, []);
  const [creatingProfile, setCreatingProfile] = useState(false);
  const [newProfileName, setNewProfileName] = useState("");
  const [maximized, setMaximized] = useState(false);
  const [sleepOpen, setSleepOpen] = useState(false);
  const sleepRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!sleepOpen) return;
    const onDown = (e: MouseEvent) => {
      if (sleepRef.current && !sleepRef.current.contains(e.target as Node)) {
        setSleepOpen(false);
      }
    };
    window.addEventListener("mousedown", onDown);
    return () => window.removeEventListener("mousedown", onDown);
  }, [sleepOpen]);

  const sleepRemaining = snapshot?.sleep_fade_remaining_sec ?? null;

  useEffect(() => {
    const win = getCurrentWindow();
    void win.isMaximized().then(setMaximized).catch(() => undefined);
    const unlisten = win.onResized(() => {
      void win.isMaximized().then(setMaximized).catch(() => undefined);
    });
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, []);

  const outputs = snapshot?.outputs ?? [];
  const inputs = snapshot?.inputs ?? [];
  const masterVol = snapshot?.master_volume ?? 1;
  const masterMuted = snapshot?.master_muted ?? false;
  const inputMuted = snapshot?.default_input_muted ?? false;

  const activeOutputObj = outputs.find((d) => d.id === snapshot?.default_output_id);
  const activeInputObj = inputs.find((d) => d.id === snapshot?.default_input_id);
  const outTelemetry = formatDeviceTelemetry(activeOutputObj);
  const hfpWarning = isBluetoothHfpDevice(activeOutputObj);
  const outputLabels = getDistinctDeviceDisplayLabels(outputs, deviceAliases);
  const inputLabels = getDistinctDeviceDisplayLabels(inputs, deviceAliases);
  const activeOutputName = activeOutputObj
    ? outputLabels.get(activeOutputObj.id) ?? getDeviceDisplayName(activeOutputObj, deviceAliases)
    : tr(language, "No output device", "Нет устройства вывода");
  const activeInputName = activeInputObj
    ? inputLabels.get(activeInputObj.id) ?? getDeviceDisplayName(activeInputObj, deviceAliases)
    : tr(language, "No input device", "Нет устройства ввода");
  const outputTitle = activeOutputObj && activeOutputName === getDeviceDisplayName(activeOutputObj, deviceAliases)
    ? activeOutputObj.name : activeOutputObj && activeOutputName !== activeOutputObj.name
      ? activeOutputName + " · " + activeOutputObj.name : activeOutputName;
  const inputTitle = activeInputObj && activeInputName === getDeviceDisplayName(activeInputObj, deviceAliases)
    ? activeInputObj.name : activeInputObj && activeInputName !== activeInputObj.name
      ? activeInputName + " · " + activeInputObj.name : activeInputName;

  const submitNewProfile = () => {
    const trimmed = newProfileName.trim();
    if (!trimmed) return;
    onCreateProfile(trimmed);
    setNewProfileName("");
    setCreatingProfile(false);
  };

  const handleTitleMouseDown = (e: React.MouseEvent<HTMLDivElement>) => {
    if (e.buttons !== 1) return;
    if ((e.target as HTMLElement).closest("[data-no-window-drag]")) return;
    if (e.detail === 2) {
      void getCurrentWindow().toggleMaximize();
    } else {
      void getCurrentWindow().startDragging();
    }
  };

  return (
    <header className="bg-studio-strip border-b border-studio-border flex flex-col shrink-0 select-none">
      {/* Integrated Frameless Window Titlebar */}
      <div
        onMouseDown={handleTitleMouseDown}
        className="min-h-8 py-1 bg-studio-bg border-b border-studio-border/80 px-3 flex flex-wrap items-center justify-between gap-1.5 cursor-default"
      >
        <div className="flex items-center flex-wrap gap-1.5 min-w-0 max-w-full">
          <BrandLogo size={17} />
          <span className="text-[11px] font-semibold tracking-wider uppercase text-studio-text truncate"
            title={appVersion ? `FlowMix ${appVersion}` : "FlowMix"}>
            FlowMix
          </span>

          {!simpleMode && outTelemetry && hfpWarning && (
            <button
              type="button"
              data-no-window-drag="true"
              onClick={onOpenDoctor}
              title={`${t(language, "hfpWarningTip")} → ${t(language, "doctorTitle")}`}
              className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-sm border text-[10px] mono-num bg-studio-warn/10 border-studio-warn text-studio-warn font-semibold hover:bg-studio-warn/10"
            >
              <AlertTriangle className="w-2.5 h-2.5 shrink-0" />
              <span>{`${t(language, "hfpWarningBadge")} ${outTelemetry}`}</span>
            </button>
          )}
          {!simpleMode && outTelemetry && !hfpWarning && (
            <div
              title={`${activeOutputName} (${outTelemetry})`}
              className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-sm border text-[10px] mono-num bg-studio-strip border-studio-border text-studio-dim"
            >
              <span>{outTelemetry}</span>
            </div>
          )}

          {!simpleMode && activeAutoRuleExe && (
            <div className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-sm bg-studio-green/10 border border-studio-green/60 text-[10px] mono-num text-studio-green">
              <Cpu className="w-2.5 h-2.5" />
              <span>
                {t(language, "autoPrefix")}: {activeAutoRuleExe}
              </span>
            </div>
          )}

          {!simpleMode && remotePort != null && (
            <button
              type="button"
              data-no-window-drag="true"
              onClick={onOpenSettings}
              className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-sm bg-studio-accent/10 border border-studio-accent/60 text-[10px] mono-num text-studio-accent hover:border-studio-accent"
            >
              <Wifi className="w-2.5 h-2.5" />
              <span>
                {t(language, "remoteLive")} :{remotePort}
              </span>
            </button>
          )}
        </div>

        <div data-no-window-drag="true" className="ml-auto flex flex-wrap justify-end items-center gap-1 max-w-full">
          <button
            type="button"
            onClick={onOpenDoctor}
            title={t(language, "doctorBtnTip")}
            aria-label={t(language, "doctorBtn")}
            className={`relative inline-flex items-center gap-1 px-2 py-0.5 rounded-sm border text-[10px] transition-colors ${
              doctorProblems > 0
                ? "border-studio-warn bg-studio-warn/10 text-studio-warn hover:bg-studio-warn/10"
                : "border-studio-border bg-studio-strip text-studio-muted hover:text-studio-text hover:border-studio-accent"
            }`}
          >
            <Stethoscope className="w-3 h-3" />
            <span className="hidden lg:inline">{t(language, "doctorBtn")}</span>
            {doctorProblems > 0 && (
              <span className="min-w-[14px] h-[14px] px-1 rounded-full bg-studio-danger text-on-danger text-[9px] font-bold leading-[14px] text-center mono-num">
                {doctorProblems}
              </span>
            )}
          </button>

          {!simpleMode && <button
            type="button"
            onClick={onOpenCommandPalette}
            title={`${t(language, "cmdPaletteBtn")} (Ctrl+K)`}
            className="inline-flex items-center gap-1 px-2 py-0.5 rounded-sm border border-studio-border bg-studio-strip text-[10px] mono-num text-studio-muted hover:text-studio-accent hover:border-studio-accent"
          >
            <Command className="w-2.5 h-2.5" />
            <span className="hidden md:inline">Ctrl+K</span>
          </button>}

          <button
            type="button"
            onClick={onOpenHelp}
            title={t(language, "helpBtnTip")}
            aria-label={t(language, "helpBtn")}
            className="inline-flex items-center gap-1 px-2 py-0.5 rounded-sm border border-studio-border bg-studio-strip text-[10px] text-studio-muted hover:text-studio-accent hover:border-studio-accent"
          >
            <CircleHelp className="w-3 h-3" />
            <span className="hidden xl:inline">{t(language, "helpBtn")}</span>
          </button>

          <button
            type="button"
            onClick={onUndo}
            disabled={!canUndo}
            aria-label={t(language, "undoAction")}
            title={t(language, "undoAction")}
            className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-sm border text-[10px] mono-num transition-colors ${
              canUndo
                ? "border-studio-border bg-studio-strip text-studio-text hover:border-studio-accent hover:text-studio-accent"
                : "border-studio-border/50 bg-studio-bg text-studio-dim opacity-45 cursor-not-allowed"
            }`}
          >
            <Undo2 className="w-3 h-3" />
          </button>

          {!simpleMode && <div ref={sleepRef} className="relative">
            <button
              type="button"
              onClick={() => setSleepOpen((o) => !o)}
              title={t(language, "sleepTimer")}
              className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-sm border text-[10px] mono-num transition-colors ${
                sleepRemaining !== null
                  ? "bg-studio-warn/10 border-studio-warn text-studio-warn font-semibold"
                  : "bg-studio-strip border-studio-border text-studio-muted hover:text-studio-text hover:border-studio-accent"
              }`}
            >
              <Moon className="w-3 h-3" />
              <span>
                {sleepRemaining !== null
                  ? formatCountdown(sleepRemaining)
                  : t(language, "sleepTimer")}
              </span>
            </button>

            {sleepOpen && (
              <div className="absolute right-0 top-full mt-1 z-50 w-40 bg-studio-active border border-studio-border rounded p-1 shadow-2xl text-[11px]">
                {[
                  { label: "15m", sec: 15 * 60 },
                  { label: "30m", sec: 30 * 60 },
                  { label: "60m", sec: 60 * 60 },
                ].map((opt) => (
                  <button
                    key={opt.label}
                    type="button"
                    onClick={() => {
                      setSleepOpen(false);
                      onSetSleepFade(opt.sec);
                    }}
                    className="w-full flex items-center justify-between px-2 py-1 rounded-sm text-studio-text hover:bg-studio-strip mono-num"
                  >
                    <span>{t(language, "sleepTimer")}</span>
                    <span className="text-studio-accent">{opt.label}</span>
                  </button>
                ))}
                <button
                  type="button"
                  onClick={() => {
                    setSleepOpen(false);
                    onSetSleepFade(0);
                  }}
                  className="mt-0.5 pt-1 border-t border-studio-border w-full text-left px-2 py-1 rounded-sm text-studio-warn hover:bg-studio-strip"
                >
                  {t(language, "sleepFadeNow")}
                </button>
                {sleepRemaining !== null && (
                  <button
                    type="button"
                    onClick={() => {
                      setSleepOpen(false);
                      onSetSleepFade(null);
                    }}
                    className="mt-0.5 w-full text-left px-2 py-1 rounded-sm text-studio-danger hover:bg-studio-strip"
                  >
                    {t(language, "sleepCancel")}
                  </button>
                )}
              </div>
            )}
          </div>}

          {!simpleMode && <button
            type="button"
            onClick={onToggleHud}
            title={t(language, "hudToggleTip")}
            className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-sm border text-[10px] transition-colors ${
              hudEnabled
                ? "border-studio-accent bg-studio-accent/10 text-studio-accent"
                : "border-studio-border bg-studio-strip text-studio-muted hover:text-studio-text hover:border-studio-accent"
            }`}
          >
            <Monitor className="w-3 h-3" />
            <span className="hidden sm:inline">{t(language, "hudBtn")}</span>
          </button>}

          <button
            type="button"
            onClick={onOpenSettings}
            aria-label={t(language, "settings")}
            title={t(language, "settings")}
            className="inline-flex items-center gap-1 px-2 py-0.5 rounded-sm border border-studio-border bg-studio-strip text-[10px] text-studio-muted hover:text-studio-text hover:border-studio-accent mr-1"
          >
            <Settings className="w-3 h-3" />
            <span className="hidden sm:inline">{t(language, "settings")}</span>
          </button>

          <button
            type="button"
            onClick={() => void getCurrentWindow().minimize()}
            aria-label={tr(language, "Minimize", "Свернуть")}
            className="w-7 h-6 flex items-center justify-center rounded-sm text-studio-muted hover:text-studio-text hover:bg-studio-active"
          >
            <Minus className="w-3.5 h-3.5" />
          </button>
          <button
            type="button"
            onClick={() => void getCurrentWindow().toggleMaximize()}
            aria-label={maximized ? "Restore" : "Maximize"}
            className="w-7 h-6 flex items-center justify-center rounded-sm text-studio-muted hover:text-studio-text hover:bg-studio-active"
          >
            <Square className="w-3 h-3" />
          </button>
          <button
            type="button"
            onClick={() => void getCurrentWindow().close()}
            aria-label={tr(language, "Minimize to tray", "Свернуть в трей")}
            title={tr(language, "Minimize to tray", "Свернуть в трей")}
            className="w-7 h-6 flex items-center justify-center rounded-sm text-studio-muted hover:text-on-danger hover:bg-studio-danger"
          >
            <X className="w-3.5 h-3.5" />
          </button>
        </div>
      </div>

      {simpleMode ? (
        <div className="px-3 py-3 flex flex-col gap-2.5">
          {/* Deliberately show daily controls first, without the Studio console chrome. */}
          <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-[minmax(0,1.3fr)_minmax(0,1.4fr)_minmax(0,1fr)] items-end gap-3">
            <label className="flex flex-col gap-1 min-w-0 text-[11px] font-medium text-studio-muted">
              <span className="flex items-center gap-1.5">
                <Speaker className="w-3.5 h-3.5 text-studio-accent" />
                {tr(language, "Sound output", "Устройство вывода")}
              </span>
              <select
                value={activeOutputObj ? activeOutputObj.id : ""}
                disabled={!outputs.length}
                onChange={(event) => {
                  if (event.target.value) onSelectDevice(event.target.value, "render");
                }}
                title={outputTitle}
                className="w-full min-w-0 h-9 px-2 rounded border border-studio-border bg-studio-bg text-sm text-studio-text focus-visible:outline focus-visible:outline-studio-focus"
              >
                {!activeOutputObj && <option value="" disabled>{activeOutputName}</option>}
                {outputs.map((device) => (
                  <option key={device.id} value={device.id} className="bg-studio-strip">
                    {outputLabels.get(device.id) ?? getDeviceDisplayName(device, deviceAliases)}
                  </option>
                ))}
              </select>
            </label>
            <div className="flex flex-col gap-1 min-w-0">
              <div className="flex items-center justify-between gap-1 text-[11px] font-medium text-studio-muted">
                <span>{tr(language, "Master volume", "Общая громкость")}</span>
                <span className="mono-num font-semibold text-studio-text">
                  {masterMuted ? t(language, "muted") : activeOutputObj ? formatPercent(masterVol) : "—"}
                </span>
              </div>
              <div className="flex items-center gap-2 min-w-0 h-9 px-2 border border-studio-border rounded bg-studio-bg">
                <button
                  type="button"
                  disabled={!activeOutputObj}
                  aria-pressed={masterMuted}
                  aria-label={tr(language, "Mute master output", "Выключить общий звук")}
                  title={masterMuted ? tr(language, "Unmute", "Включить звук") : tr(language, "Mute", "Выключить звук")}
                  onClick={() => onMasterMute(!masterMuted)}
                  className={"p-1.5 border rounded shrink-0 " + (masterMuted ? "border-studio-danger text-studio-danger bg-studio-danger/10" : "border-studio-border text-studio-text hover:border-studio-accent")}
                >
                  {masterMuted ? <VolumeX className="w-4 h-4" /> : <Volume2 className="w-4 h-4" />}
                </button>
                <div className="flex-1 min-w-0">
                  <HorizontalStudioFader
                    value={masterVol}
                    min={0}
                    max={1}
                    step={0.01}
                    muted={masterMuted}
                    disabled={!activeOutputObj}
                    resetValue={1}
                    ariaLabel={tr(language, "Master output volume", "Общая громкость")}
                    onChange={onMasterVolume}
                  />
                </div>
              </div>
            </div>
            <label className="flex flex-col gap-1 min-w-0 text-[11px] font-medium text-studio-muted">
              {tr(language, "Profile", "Профиль")}
              <select
                value={profiles.some((profile) => profile.id === activeProfileId) ? activeProfileId ?? "" : ""}
                disabled={!profiles.length}
                onChange={(event) => {
                  if (event.target.value) onApplyProfile(event.target.value);
                }}
                className="w-full min-w-0 h-9 px-2 rounded border border-studio-border bg-studio-bg text-sm text-studio-text focus-visible:outline focus-visible:outline-studio-focus"
              >
                {!profiles.some((profile) => profile.id === activeProfileId) && (
                  <option value="" disabled>{tr(language, "Choose profile", "Выбрать профиль")}</option>
                )}
                {profiles.map((profile) => (
                  <option key={profile.id} value={profile.id} className="bg-studio-strip">{profile.name}</option>
                ))}
              </select>
            </label>
          </div>
          {!compactMode && <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5 text-[11px]">
            <button
              type="button"
              disabled={!activeInputObj}
              aria-pressed={inputMuted}
              aria-label={tr(language, "Mute microphone", "Выключить микрофон")}
              title={inputTitle}
              onClick={() => {
                const next = !inputMuted;
                playMicCue(next);
                onInputMute(next);
              }}
              className={"inline-flex gap-1.5 items-center px-2 py-1.5 rounded border " + (inputMuted ? "border-studio-danger text-studio-danger" : "border-studio-border text-studio-muted hover:text-studio-text")}
            >
              {inputMuted ? <MicOff className="w-3.5 h-3.5" /> : <Mic className="w-3.5 h-3.5" />}
              {inputMuted ? tr(language, "Microphone off", "Микрофон выключен") : tr(language, "Microphone", "Микрофон")}
            </button>
            <button type="button" onClick={onOpenStudio} className="min-h-7 text-studio-muted hover:text-studio-accent underline underline-offset-2">
              {tr(language, "More controls in Studio", "Расширенные настройки в Студии")}
            </button>
          </div>}
          {(hfpWarning || activeAutoRuleExe || remotePort != null || sleepRemaining !== null || hudEnabled) && (
            <div className="flex flex-wrap items-center gap-2 text-[11px] text-studio-muted">
              {hfpWarning && <button type="button" onClick={onOpenDoctor} title={t(language, "hfpWarningTip")} className="flex items-center gap-1 text-studio-warn underline">
                <AlertTriangle className="w-3.5 h-3.5 shrink-0" /> {t(language, "hfpWarningBadge")}
              </button>}
              {activeAutoRuleExe && <span className="min-w-0 break-words">{t(language, "autoPrefix")}: {activeAutoRuleExe}</span>}
              {remotePort != null && <button type="button" onClick={onOpenSettings} className="text-studio-accent underline">{t(language, "remoteLive")} :{remotePort}</button>}
              {sleepRemaining !== null && <button type="button" onClick={() => onSetSleepFade(null)} className="text-studio-warn underline">{t(language, "sleepTimer")}: {formatCountdown(sleepRemaining)} · {t(language, "sleepCancel")}</button>}
              {hudEnabled && <button type="button" onClick={onToggleHud} className="text-studio-accent underline">{tr(language, "Hide HUD", "Скрыть HUD")}</button>}
            </div>
          )}
        </div>
      ) : (
      /* Output & Input Routing + Master Bus + Scenes Strip */
      <div className="px-3 py-1.5 flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-1.5 min-w-0 max-w-full">
          <div
            title={outputTitle}
            className="relative group flex items-center gap-1 bg-studio-bg border border-studio-border hover:border-studio-dim rounded px-2 py-1 min-w-[140px] max-w-[190px]"
          >
            <Speaker className="w-3.5 h-3.5 text-studio-accent shrink-0" />
            <span className="text-[10px] uppercase tracking-wider text-studio-muted shrink-0">
              {t(language, "out")}
            </span>
            <select
              value={snapshot?.default_output_id ?? ""}
              onChange={(e) => onSelectDevice(e.target.value, "render")}
              title={outputTitle}
              aria-label={tr(language, "Default output device", "Устройство вывода")}
              className="bg-transparent text-xs text-studio-text focus:outline-none w-full truncate cursor-pointer"
            >
              {outputs.length === 0 && <option value="">No outputs</option>}
              {outputs.map((dev) => (
                <option key={dev.id} value={dev.id} className="bg-studio-strip text-studio-text">
                  {outputLabels.get(dev.id) ?? getDeviceDisplayName(dev, deviceAliases)}
                </option>
              ))}
            </select>
            <div className="pointer-events-none opacity-0 group-hover:opacity-100 transition-opacity duration-75 absolute left-0 top-full mt-1 z-40 px-2 py-1 bg-studio-active border border-studio-border rounded text-[11px] text-studio-text w-max max-w-full whitespace-normal break-words">
              {outputTitle}
            </div>
          </div>

          {outputs.length >= 2 && (
            <button
              type="button"
              onClick={onToggleOutputPair}
              title={t(language, "swapOutputsTip")}
              aria-label={t(language, "swapOutputsTip")}
              className="inline-flex items-center gap-1 px-1.5 py-1 rounded border border-studio-border bg-studio-bg text-[10px] mono-num text-studio-muted hover:text-studio-accent hover:border-studio-accent transition-colors shrink-0"
            >
              <ArrowLeftRight className="w-3 h-3" />
              <span>A↔B</span>
            </button>
          )}

          {!compactMode && (
            <div className="flex items-center gap-1 min-w-0">
              <div
                title={inputTitle}
                className="relative group flex items-center gap-1 bg-studio-bg border border-studio-border hover:border-studio-dim rounded px-2 py-1 min-w-[120px] max-w-[165px]"
              >
                <Mic
                  className={`w-3.5 h-3.5 shrink-0 ${
                    inputMuted ? "text-studio-danger" : "text-studio-green"
                  }`}
                />
                <span className="text-[10px] uppercase tracking-wider text-studio-muted shrink-0">
                  {t(language, "in")}
                </span>
                <select
                  value={snapshot?.default_input_id ?? ""}
                  onChange={(e) => onSelectDevice(e.target.value, "capture")}
                  title={inputTitle}
                  aria-label={tr(language, "Default input device", "Устройство ввода")}
                  className="bg-transparent text-xs text-studio-text focus:outline-none w-full truncate cursor-pointer"
                >
                  {inputs.length === 0 && <option value="">No inputs</option>}
                  {inputs.map((dev) => (
                    <option key={dev.id} value={dev.id} className="bg-studio-strip text-studio-text">
                      {inputLabels.get(dev.id) ?? getDeviceDisplayName(dev, deviceAliases)}
                    </option>
                  ))}
                </select>
                <div className="pointer-events-none opacity-0 group-hover:opacity-100 transition-opacity duration-75 absolute left-0 top-full mt-1 z-40 px-2 py-1 bg-studio-active border border-studio-border rounded text-[11px] text-studio-text w-max max-w-full whitespace-normal break-words">
                  {inputTitle}
                </div>
              </div>

              <button
                type="button"
                onClick={() => {
                  const next = !inputMuted;
                  playMicCue(next);
                  onInputMute(next);
                }}
                disabled={!snapshot?.default_input_id}
                title={inputMuted ? "Unmute default microphone" : "Mute default microphone"}
                className={`inline-flex items-center gap-1 px-2 py-1 rounded text-[10px] mono-num font-semibold border transition-colors shrink-0 ${
                  inputMuted
                    ? "bg-studio-danger/10 border-studio-danger text-studio-danger"
                    : "bg-studio-bg border-studio-border text-studio-muted hover:text-studio-text hover:border-studio-accent"
                }`}
              >
                {inputMuted ? <MicOff className="w-3 h-3" /> : <Mic className="w-3 h-3" />}
                <span>{inputMuted ? t(language, "micOff") : t(language, "mic")}</span>
              </button>
            </div>
          )}
        </div>

        {/* Master Bus Rectangular Studio Fader & Live Meter */}
        <div className="flex items-center gap-2 bg-studio-bg border border-studio-border rounded px-2 py-1 shrink-0">
          <span className="text-[10px] font-semibold uppercase tracking-wider text-studio-muted hidden sm:inline">
            {t(language, "master")}
          </span>

          <button
            type="button"
            onClick={() => onMasterMute(!masterMuted)}
            title={tr(language, "Mute master output", "Выключить общий звук")}
            className={`flex items-center gap-1 px-1.5 py-0.5 rounded text-[10px] font-medium border transition-colors ${
              masterMuted
                ? "bg-studio-danger/10 border-studio-danger text-studio-danger"
                : "bg-studio-active border-studio-border text-studio-text hover:border-studio-accent"
            }`}
          >
            {masterMuted ? <VolumeX className="w-3 h-3" /> : <Volume2 className="w-3 h-3" />}
            <span>{t(language, "mute")}</span>
          </button>

          <div className="flex flex-col gap-0.5 w-28">
            <HorizontalStudioFader
              value={masterVol}
              min={0}
              max={1}
              step={0.01}
              muted={masterMuted}
              resetValue={1.0}
              ariaLabel="Master Output Volume"
              onChange={onMasterVolume}
            />
            <PeakMeterCanvas
              source="master"
              orientation="horizontal"
              muted={masterMuted}
              clipTooltip={t(language, "clipTip")}
              className="w-full h-2 border border-studio-border rounded-sm"
            />
          </div>

          <div className="w-14 text-right leading-tight">
            <div className="text-xs mono-num font-semibold text-studio-text">
              {formatPercent(masterVol)}
            </div>
            <div className="text-[10px] mono-num text-studio-muted">
              {masterMuted ? t(language, "muted") : linearToDbString(masterVol)}
            </div>
          </div>
        </div>

        {/* Scenes / Profiles Switcher */}
        <div className="flex items-center gap-1 flex-wrap min-w-0 max-w-full">
          <span className="text-[10px] uppercase tracking-wider text-studio-dim mr-0.5 hidden 2xl:inline">
            {t(language, "scenes")}
          </span>
          {profiles.map((p) => {
            const isActive = p.id === activeProfileId;
            return (
              <div key={p.id} className="flex items-center min-w-0 max-w-full">
                <button
                  type="button"
                  onClick={() => onApplyProfile(p.id)}
                  title={p.name}
                  className={`px-2.5 py-1 max-w-[12rem] min-w-0 truncate text-xs font-medium rounded border transition-colors ${
                    isActive
                      ? "bg-studio-active border-studio-accent text-studio-accent"
                      : "bg-studio-bg border-studio-border text-studio-muted hover:text-studio-text hover:border-studio-dim"
                  }`}
                >
                  {p.name}
                </button>
                {!p.is_builtin && !compactMode && (
                  <button
                    type="button"
                    disabled={isActive}
                    onClick={() => onDeleteProfile(p.id)}
                    title={isActive ? tr(language, "Switch profiles before deleting this one", "Выберите другой профиль перед удалением") : tr(language, `Delete ${p.name}`, `Удалить ${p.name}`)}
                    aria-label={isActive ? tr(language, "Cannot delete the active profile; switch profiles first", "Активный профиль нельзя удалить; выберите другой") : tr(language, `Delete ${p.name}`, `Удалить ${p.name}`)}
                    className="ml-0.5 p-1 text-studio-dim hover:text-studio-danger border border-studio-border rounded bg-studio-bg disabled:opacity-40 disabled:cursor-not-allowed shrink-0"
                  >
                    <Trash2 className="w-3 h-3" />
                  </button>
                )}
              </div>
            );
          })}

          {!compactMode && activeProfileId && (
            <button
              type="button"
              onClick={onSaveActiveProfile}
              title={tr(language, "Update the active profile with the current devices, volumes and ducking", "Обновить активный профиль: текущие устройства, громкости и приглушение")}
              className="flex items-center gap-1 px-2 py-1 text-xs bg-studio-bg border border-studio-border rounded text-studio-muted hover:text-studio-text hover:border-studio-accent"
            >
              <Save className="w-3 h-3" />
              <span>{t(language, "save")}</span>
            </button>
          )}

          {!compactMode &&
            (creatingProfile ? (
              <div className="flex items-center gap-1">
                <input
                  type="text"
                  value={newProfileName}
                  onChange={(e) => setNewProfileName(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") submitNewProfile();
                    if (e.key === "Escape") setCreatingProfile(false);
                  }}
                  placeholder={t(language, "profilePlaceholder")}
                  autoFocus
                  className="w-28 px-2 py-1 text-xs bg-studio-bg border border-studio-accent rounded text-studio-text focus:outline-none"
                />
                <button
                  type="button"
                  onClick={submitNewProfile}
                  className="px-2 py-1 text-xs bg-studio-accent text-on-accent font-semibold rounded"
                >
                  OK
                </button>
              </div>
            ) : (
              <button
                type="button"
                onClick={() => setCreatingProfile(true)}
                className="flex items-center gap-1 px-2 py-1 text-xs bg-studio-bg border border-studio-border rounded text-studio-muted hover:text-studio-text hover:border-studio-accent"
              >
                <Plus className="w-3 h-3" />
                <span>{t(language, "newProfile")}</span>
              </button>
            ))}

          {!compactMode && (
            <button
              type="button"
              onClick={onOpenShare}
              title={t(language, "shareTitle")}
              className="flex items-center gap-1 px-1.5 py-1 text-xs bg-studio-bg border border-studio-border rounded text-studio-muted hover:text-studio-accent hover:border-studio-accent"
            >
              <Share2 className="w-3 h-3" />
            </button>
          )}
        </div>
      </div>
      )}
    </header>
  );
}
