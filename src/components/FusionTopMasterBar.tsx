import { useEffect, useRef, useState } from "react";
import { beginMixerGesture } from "../lib/mixerGesture";
import { getVersion } from "@tauri-apps/api/app";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  AlertTriangle,
  ArrowLeftRight,
  CircleHelp,
  Ellipsis,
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

  const [profilesOpen, setProfilesOpen] = useState(false);
  const profileRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!profilesOpen && !sleepOpen) return;
    const outside = (event: Event) => {
      if (!(event.target instanceof Node)) return;
      if (!profileRef.current?.contains(event.target)) setProfilesOpen(false);
      if (!sleepRef.current?.contains(event.target)) setSleepOpen(false);
    };
    const close = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
      if (document.querySelector('[aria-modal="true"]:not([hidden])')) return;
      event.preventDefault();
      const host = profilesOpen ? profileRef : sleepRef;
      host.current?.querySelector("button")?.focus({ preventScroll: true });
      setProfilesOpen(false);
      setSleepOpen(false);
    };
    document.addEventListener("pointerdown", outside);
    document.addEventListener("focusin", outside);
    document.addEventListener("keydown", close);
    return () => {
      document.removeEventListener("pointerdown", outside);
      document.removeEventListener("focusin", outside);
      document.removeEventListener("keydown", close);
    };
  }, [profilesOpen, sleepOpen]);
  useEffect(() => {
    if (simpleMode || compactMode) {
      setProfilesOpen(false);
      setSleepOpen(false);
    }
  }, [simpleMode, compactMode]);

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
    <header className="fm-header shrink-0 select-none">
      {/* Integrated Frameless Window Titlebar */}
      <div
        onMouseDown={handleTitleMouseDown}
        className="fm-title"
      >
        <div className="fm-brand">
          <BrandLogo size={23} />
          <span className="fm-brand-name"
            title={appVersion ? `FlowMix ${appVersion}` : "FlowMix"}>
            FlowMix
          </span>
          <div data-no-window-drag="true" role="group" aria-label={tr(language, "Mixer view", "Вид микшера")}
            className="fusion-mode" data-mode={simpleMode ? "simple" : "studio"}>
            <button type="button" aria-pressed={simpleMode} onClick={() => { if (!simpleMode) onOpenStudio(); }}>
              {tr(language, "Simple", "Простой")}
            </button>
            <button type="button" aria-pressed={!simpleMode} onClick={() => { if (simpleMode) onOpenStudio(); }}>
              {tr(language, "Studio", "Студия")}
            </button>
          </div>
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

        <div data-no-window-drag="true" className="fm-actions">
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
            onClick={onOpenCommandPalette} aria-label={t(language,"cmdPaletteBtn")}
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
              aria-expanded={sleepOpen} aria-label={t(language,"sleepTimer")}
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
              <div className="fm-sleep absolute right-0 top-full mt-1 z-50 w-40 bg-studio-active border border-studio-border rounded p-1 shadow-2xl text-[11px]">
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
            onClick={onToggleHud} aria-label={t(language,"hudBtn")} aria-pressed={hudEnabled}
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
            aria-label={maximized ? tr(language,"Restore","Восстановить") : tr(language,"Maximize","Развернуть")}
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

      <div className="fm-master" data-compact={compactMode}>
        <div className="fm-output">
          <Speaker size={17} className="text-studio-accent shrink-0"/>
          <label title={outputTitle}>
            <span>{tr(language, "Sound output", "Вывод звука")}</span>
            <select aria-label={tr(language, "Default output device", "Устройство вывода")}
              value={activeOutputObj?.id ?? ""} disabled={!outputs.length}
              onChange={(event) => { if (event.target.value) onSelectDevice(event.target.value, "render"); }}>
              {!activeOutputObj && <option value="" disabled>{activeOutputName}</option>}
              {outputs.map((dev) => (
                <option key={dev.id} value={dev.id} className="bg-studio-strip text-studio-text">
                  {outputLabels.get(dev.id) ?? getDeviceDisplayName(dev, deviceAliases)}
                </option>
              ))}
            </select>
          </label>
          {outputs.length >= 2 &&
            <button type="button" title={t(language, "swapOutputsTip")} aria-label={t(language, "swapOutputsTip")}
              onClick={onToggleOutputPair}><ArrowLeftRight size={16}/></button>}
        </div>
        <div className="fm-level">
          <button type="button" className="fm-audio-toggle" disabled={!activeOutputObj}
            title={masterMuted ? tr(language, "Unmute output", "Включить звук") : tr(language, "Mute output", "Выключить звук")}
            aria-label={tr(language, "Mute output", "Выключить звук")} aria-pressed={masterMuted}
            onClick={() => onMasterMute(!masterMuted)}>
            {masterMuted ? <VolumeX size={17}/> : <Volume2 size={17}/>}
          </button>
          <div className="grow min-w-0">
            <span className="fm-level-title">{tr(language, "Master volume", "Общая громкость")}</span>
            <HorizontalStudioFader value={activeOutputObj ? masterVol : 0}
              min={0} max={1} step={0.01} muted={masterMuted} disabled={!activeOutputObj}
              resetValue={1} wheelAdjust={false} onGesture={beginMixerGesture} gestureKey={JSON.stringify([activeOutputObj?.id, activeProfileId])}
              ariaLabel={tr(language, "Master volume", "Общая громкость")} onChange={onMasterVolume}/>
            <PeakMeterCanvas source="master" orientation="horizontal" muted={masterMuted || !activeOutputObj}
              clipTooltip={t(language, "clipTip")} className="w-full h-[3px] rounded-sm"/>
          </div>
          <div className="fm-value">
            <strong>{activeOutputObj ? formatPercent(masterVol) : "—"}</strong>
            <span>{!activeOutputObj ? "—" : masterMuted ? t(language, "muted") : linearToDbString(masterVol)}</span>
          </div>
        </div>
        {(!compactMode || simpleMode) &&
          <div className="fm-input">
            <button type="button" className="fm-audio-toggle" disabled={!activeInputObj}
              title={inputMuted ? tr(language, "Unmute microphone", "Включить микрофон") : tr(language, "Mute microphone", "Выключить микрофон")}
              aria-label={tr(language, "Mute microphone", "Выключить микрофон")} aria-pressed={inputMuted}
              onClick={() => { playMicCue(!inputMuted); onInputMute(!inputMuted); }}>
              {inputMuted ? <MicOff size={16}/> : <Mic size={16}/>}
            </button>
            <label title={inputTitle}>
              <span>{inputMuted && activeInputObj ? t(language, "micOff") : tr(language, "Microphone", "Микрофон")}</span>
              <select aria-label={tr(language, "Default input device", "Устройство ввода")}
                value={activeInputObj?.id ?? ""} disabled={!inputs.length}
                onChange={(event) => { if (event.target.value) onSelectDevice(event.target.value, "capture"); }}>
                {!activeInputObj && <option value="" disabled>{activeInputName}</option>}
                  {inputs.map((dev) => (
                    <option key={dev.id} value={dev.id} className="bg-studio-strip text-studio-text">
                      {inputLabels.get(dev.id) ?? getDeviceDisplayName(dev, deviceAliases)}
                    </option>
                  ))}
              </select>
            </label>
          </div>}
        <div className="fm-profile">
          <label>
              <span>{tr(language, "Profile", "Профиль")}</span>
              <select
                value={profiles.some((profile) => profile.id === activeProfileId) ? activeProfileId ?? "" : ""}
                disabled={!profiles.length}
                onChange={(event) => {
                  if (event.target.value) onApplyProfile(event.target.value);
                }}
                title={profiles.find((p) => p.id === activeProfileId)?.name}
              >
                {!profiles.some((profile) => profile.id === activeProfileId) && (
                  <option value="" disabled>{tr(language, "Choose profile", "Выбрать профиль")}</option>
                )}
                {profiles.map((profile) => (
                  <option key={profile.id} value={profile.id} className="bg-studio-strip">{profile.name}</option>
                ))}
              </select>
            </label>
          {!simpleMode && !compactMode && <div ref={profileRef} className="relative shrink-0">
            <button type="button" aria-expanded={profilesOpen}
              aria-label={tr(language, "Manage profiles", "Управление профилями")}
              title={tr(language, "Manage profiles", "Управление профилями")}
              onClick={() => setProfilesOpen(!profilesOpen)}>
              <Ellipsis size={18}/>
            </button>
            {profilesOpen && <div role="group" aria-label={t(language, "scenes")} className="fm-profile-list">
              <h2>{t(language, "scenes")}</h2>
          {profiles.map((p) => {
            const isActive = p.id === activeProfileId;
            return (
              <div key={p.id} className="flex items-center min-w-0 max-w-full">
                <button
                  type="button"
                  onClick={() => { onApplyProfile(p.id); setProfilesOpen(false); profileRef.current?.querySelector("button")?.focus(); }}
                  title={p.name}
                  className={`flex-1 justify-start px-2.5 py-1 min-w-0 truncate text-xs font-medium rounded border transition-colors ${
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
              <div className="flex flex-wrap gap-1 pt-2 border-t border-studio-border">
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
                    if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                    if (e.key === "Enter") submitNewProfile();
                    if (e.key === "Escape") { e.preventDefault(); setCreatingProfile(false); }
                  }}
                  aria-label={t(language, "profilePlaceholder")}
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
              <Share2 className="w-3 h-3" /> {t(language, "shareTitle")}
            </button>
          )}
              </div>
            </div>}
          </div>}
        </div>
      </div>
      {simpleMode && (hfpWarning || activeAutoRuleExe || remotePort != null || sleepRemaining !== null || hudEnabled) && (
        <div className="flex flex-wrap items-center gap-3 px-4 pb-1 text-xs text-studio-muted">
              {hfpWarning && <button type="button" onClick={onOpenDoctor} title={t(language, "hfpWarningTip")} className="flex items-center gap-1 text-studio-warn underline">
                <AlertTriangle className="w-3.5 h-3.5 shrink-0" /> {t(language, "hfpWarningBadge")}
              </button>}
              {activeAutoRuleExe && <span className="min-w-0 break-words">{t(language, "autoPrefix")}: {activeAutoRuleExe}</span>}
              {remotePort != null && <button type="button" onClick={onOpenSettings} className="text-studio-accent underline">{t(language, "remoteLive")} :{remotePort}</button>}
              {sleepRemaining !== null && <button type="button" onClick={() => onSetSleepFade(null)} className="text-studio-warn underline">{t(language, "sleepTimer")}: {formatCountdown(sleepRemaining)} · {t(language, "sleepCancel")}</button>}
              {hudEnabled && <button type="button" onClick={onToggleHud} className="text-studio-accent underline">{tr(language, "Hide HUD", "Скрыть HUD")}</button>}
        </div>
      )}
    </header>
  );
}
