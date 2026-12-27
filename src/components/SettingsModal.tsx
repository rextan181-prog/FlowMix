import React, { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  Check,
  Copy,
  Download,
  FileText,
  FolderOpen,
  Headphones,
  Monitor,
  RotateCcw,
  Settings2,
  ShieldCheck,
  Sliders,
  SlidersHorizontal,
  Speaker,
  Upload,
  Wifi,
  X,
} from "lucide-react";
import type {
  AppChannelGroup,
  AppConfig,
  AppLanguage,
  AudioDevice,
  AudioMirrorConfig,
  AudioMirrorStatus,
  AudioProfile,
  AudioSnapshot,
  EqApoActionResult,
  EqApoStatus,
  HudConfig,
  PeakGuardConfig,
  RemoteServerConfig,
  RemoteStatus,
  SidetoneConfig,
  SidetoneStatus,

} from "../types/audio";
import { HorizontalStudioFader } from "./StudioFader";
import { audioExtraContext, audioExtraContextEqual, audioExtraPhase, type AudioExtraPhase, type AudioExtraPatchWriter } from "../lib/audioExtraSettings";
import { EqApoActionButtons } from "./ParametricEqPanel";
import { UpdateSettingsSection } from "./Updates";
import { getDistinctDeviceDisplayLabels, t, tr } from "../lib/i18n";
import { CHAT_OR_BROWSER_EXE, EAR_GUARD_CEILING } from "../lib/appClasses";
import { commitReducedMotion, useMotionPreference } from "../lib/onboardingMotion";
import { AppearancePicker } from "./AppearancePicker";
import { MascotSettings } from "./MascotFloor";
import { installDialogFocus, type AppearanceCommitResult, type AppearancePreferences } from "../lib/appearance";

/** Bounded observation while Settings is visible. An old generation's status
 * can never claim activation after a newer write, and an unavailable readback
 * is distinct from an inactive worker. */
function useAudioExtraStatus<T extends AudioMirrorStatus | SidetoneStatus>(open: boolean, command: string, generation: string | null) {
  const latest = useRef(generation); latest.current = generation;
  const busy = useRef(false);
  const [result, setResult] = useState<{ status: T | null; readError: boolean }>({ status: null, readError: false });
  useEffect(() => {
    if (!open) return;
    let alive = true;
    setResult({ status: null, readError: false });
    const poll = async () => {
      if (!alive || busy.current || !latest.current) return;
      busy.current = true;
      try {
        const status = await invoke<T>(command);
        if (alive && status.config_generation === latest.current) setResult({ status, readError: false });
      } catch {
        if (alive) setResult({ status: null, readError: true });
      } finally { busy.current = false; }
    };
    void poll();
    const timer = window.setInterval(() => void poll(), 250);
    return () => { alive = false; window.clearInterval(timer); };
  }, [open, command]);
  return result;
}
function AudioExtraStatusBadge({ language, phase }: { language: AppLanguage; phase: AudioExtraPhase }) {
  const labels: Record<AudioExtraPhase,string> = {
    saving: tr(language, "Saving", "Сохранение"), checking: tr(language, "Checking", "Проверка"),
    unknown: tr(language, "Status unavailable", "Статус недоступен"), applying: tr(language, "Applying", "Применение"),
    error: tr(language, "Error", "Ошибка"), active: tr(language, "Active", "Активно"),
    off: tr(language, "Off", "Выкл."), inactive: tr(language, "Not active", "Не активно"),
  };
  return <span role="status" className={`text-[10px] mono-num px-1.5 py-0.5 rounded-sm border ${phase === "active" ? "bg-studio-green/15 border-studio-green text-studio-green" : phase === "error" ? "border-studio-danger text-studio-danger" : "bg-studio-strip border-studio-border text-studio-muted"}`}>{labels[phase]}</span>;
}

interface SettingsModalProps {
  open: boolean;
  language: AppLanguage;
  appearance: AppearancePreferences;
  onSaveAppearance: (next: AppearancePreferences) => AppearanceCommitResult;
  startMinimized: boolean;
  autoRestoreOutput: boolean;
  deviceAliases: Record<string, string>;
  peakGuard: PeakGuardConfig;
  remoteConfig: RemoteServerConfig;
  mirrorConfig: AudioMirrorConfig;
  mirrorGeneration: string | null;
  mirrorWriter: AudioExtraPatchWriter<"mirror">;
  sidetoneGeneration: string | null;
  sidetoneWriter: AudioExtraPatchWriter<"sidetone">;
  extraProfileId: string | null;
  sidetoneConfig: SidetoneConfig;
  hudConfig: HudConfig;
  independentEq: boolean;
  onOpenOutputEq: () => void;
  eqApoEnabled: boolean;
  eqApoStatus: EqApoStatus | null;
  eqMutationPending: boolean;
  safeNewAppCeiling: number | null;
  profiles: AudioProfile[];
  activeProfileId: string | null;
  outputs: AudioDevice[];
  inputs: AudioDevice[];
  groups: AppChannelGroup[];
  onClose: () => void;
  onRunWizard: () => void;
  onSavePreferences: (
    language: AppLanguage,
    startMinimized: boolean,
    deviceAliases: Record<string, string>
  ) => Promise<void>;
  onSaveAutoRestore: (enabled: boolean) => Promise<void>;
  onSavePeakGuard: (next: PeakGuardConfig) => Promise<void>;
  onSaveRemoteConfig: (next: RemoteServerConfig) => Promise<RemoteStatus>;
  onSaveHudConfig: (next: HudConfig) => Promise<void>;
  onSetEqApoEnabled: (enabled: boolean) => Promise<EqApoStatus>;
  onSetProfileEqPreset: (profileId: string, preset: string | null) => Promise<EqApoStatus>;
  onRefreshEqApo: () => Promise<EqApoStatus>;
  onInstallEqApo: () => Promise<EqApoActionResult>;
  onOpenEqApoConfigurator: () => Promise<EqApoActionResult>;
  onSaveSafeNewAppCeiling: (ceiling: number | null) => Promise<void>;
  onConfigImported: (snap: AudioSnapshot, cfg: AppConfig) => void;
  checkUpdates: boolean;
  onSetCheckUpdates: (enabled: boolean) => Promise<void>;
}

export function SettingsModal({
  open,
  language,
  appearance,
  onSaveAppearance,
  startMinimized,
  autoRestoreOutput,
  deviceAliases,
  peakGuard,
  remoteConfig,
  mirrorConfig: confirmedMirror,
  sidetoneConfig: confirmedSidetone,
  mirrorGeneration,
  sidetoneGeneration,
  mirrorWriter,
  sidetoneWriter,
  extraProfileId,
  hudConfig,
  independentEq,
  onOpenOutputEq,
  eqApoEnabled,
  eqApoStatus,
  eqMutationPending,
  safeNewAppCeiling,
  profiles,
  activeProfileId,
  outputs,
  inputs,
  groups,
  onClose,
  onRunWizard,
  onSavePreferences,
  onSaveAutoRestore,
  onSavePeakGuard,
  onSaveRemoteConfig,
  onSaveHudConfig,
  onSetEqApoEnabled,
  onSetProfileEqPreset,
  onRefreshEqApo,
  onInstallEqApo,
  onOpenEqApoConfigurator,
  onSaveSafeNewAppCeiling,
  onConfigImported,
  checkUpdates,
  onSetCheckUpdates,
}: SettingsModalProps) {
  const mirrorDraft = useSyncExternalStore(mirrorWriter.subscribe, mirrorWriter.getSnapshot, mirrorWriter.getSnapshot);
  const sidetoneDraft = useSyncExternalStore(sidetoneWriter.subscribe, sidetoneWriter.getSnapshot, sidetoneWriter.getSnapshot);
  const mirrorContext = audioExtraContext(mirrorGeneration, extraProfileId);
  const sidetoneContext = audioExtraContext(sidetoneGeneration, extraProfileId);
  const mirrorReady = mirrorContext !== null && audioExtraContextEqual(mirrorContext, mirrorDraft.context);
  const sidetoneReady = sidetoneContext !== null && audioExtraContextEqual(sidetoneContext, sidetoneDraft.context);
  const mirrorConfig = { ...confirmedMirror, ...(mirrorReady ? mirrorDraft.values : {}) };
  const sidetoneConfig = { ...confirmedSidetone, ...(sidetoneReady ? sidetoneDraft.values : {}) };
  const mirrorReadback = useAudioExtraStatus<AudioMirrorStatus>(open, "get_mirror_status", mirrorGeneration);
  const sidetoneReadback = useAudioExtraStatus<SidetoneStatus>(open, "get_sidetone_status", sidetoneGeneration);
  const mirrorStatus = mirrorReadback.status;
  const sidetoneStatus = sidetoneReadback.status;
  const mirrorPhase = audioExtraPhase(confirmedMirror.enabled, mirrorGeneration, mirrorReady && mirrorDraft.pending, mirrorStatus, mirrorReadback.readError);
  const sidetonePhase = audioExtraPhase(confirmedSidetone.enabled, sidetoneGeneration, sidetoneReady && sidetoneDraft.pending, sidetoneStatus, sidetoneReadback.readError);
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  const [autostart, setAutostart] = useState(false);
  const [autostartBusy, setAutostartBusy] = useState(false);
  const [localMin, setLocalMin] = useState(startMinimized);
  const [localAliases, setLocalAliases] = useState<Record<string, string>>(deviceAliases);
  const [appearanceDraft, setAppearanceDraft] = useState<AppearancePreferences>(appearance);
  const motionPreference = useMotionPreference();
  const [motionDraft, setMotionDraft] = useState(motionPreference);
  const appearanceEdited = useRef(false);
  const [appearanceResult, setAppearanceResult] = useState<"saved" | "not-persisted" | "error" | null>(null);
  const appearanceChanged = motionPreference !== motionDraft || appearanceDraft.design !== appearance.design || appearanceDraft.viewMode !== appearance.viewMode || appearanceDraft.theme !== appearance.theme;

  useEffect(() => {
    if (!open) {
      appearanceEdited.current = false;
      setAppearanceResult(null);
      return;
    }
    // A snapshot/config event or another webview cannot erase the user's unsaved draft.
    // If they have not edited it, adopt any newly committed preference.
    if (!appearanceEdited.current) {
      setAppearanceDraft(appearance);
      setMotionDraft(motionPreference);
    }
  }, [open, appearance.design, appearance.viewMode, appearance.theme, motionPreference]);

  const saveAppearance = () => {
    try {
      const result = onSaveAppearance(appearanceDraft);
      const motionSaved = motionDraft === motionPreference && appearanceResult !== "not-persisted"
        ? true : commitReducedMotion(motionDraft);
      appearanceEdited.current = false;
      setAppearanceDraft(result.preferences);
      setAppearanceResult(result.persisted && motionSaved ? "saved" : "not-persisted");
    } catch {
      setAppearanceResult("error");
    }
  };

  const cancelAppearance = () => {
    appearanceEdited.current = false;
    setAppearanceDraft(appearance);
    setMotionDraft(motionPreference);
    setAppearanceResult(null);
  };
  // Ear Guard is the two protections together; each can still be tuned on its own below.
  const earGuardOn = safeNewAppCeiling !== null && peakGuard.enabled;
  const userApps = groups.filter((g) => g.app_key !== "__system_sounds__" && !g.is_system_service);
  const appNameByKey = new Map(userApps.map((g) => [g.app_key, g.app_name]));
  const guardedNames = peakGuard.app_keys.map((k) => appNameByKey.get(k) ?? k);
  const missingChatApps = userApps.filter(
    (g, i, all) =>
      CHAT_OR_BROWSER_EXE.test(g.app_key) &&
      !peakGuard.app_keys.includes(g.app_key) &&
      all.findIndex((o) => o.app_key === g.app_key) === i
  );
  const setEarGuard = async (on: boolean) => {
    if (on) {
      if (safeNewAppCeiling === null) await onSaveSafeNewAppCeiling(EAR_GUARD_CEILING);
      await onSavePeakGuard({
        ...peakGuard,
        enabled: true,
        app_keys: [...peakGuard.app_keys, ...missingChatApps.map((g) => g.app_key)],
      });
    } else {
      if (safeNewAppCeiling !== null) await onSaveSafeNewAppCeiling(null);
      await onSavePeakGuard({ ...peakGuard, enabled: false });
    }
  };

  const [localPort, setLocalPort] = useState(String(remoteConfig.port || 7420));
  const [localPin, setLocalPin] = useState(remoteConfig.pin || "");
  const [remoteStatus, setRemoteStatus] = useState<RemoteStatus | null>(null);
  const [eqActionError, setEqActionError] = useState<string | null>(null);
  const [copiedUrl, setCopiedUrl] = useState<string | null>(null);
  const [statusMsg, setStatusMsgRaw] = useState<{ text: string; error: boolean } | null>(null);
  const setStatusMsg = (text: string | null) => setStatusMsgRaw(text === null ? null : { text, error: false });
  const setStatusError = (err: unknown) => setStatusMsgRaw({ text: String(err), error: true });
  const reportFailure = async (action: () => Promise<unknown>) => {
    try { await action(); } catch (error) { setStatusError(error); }
  };
  useEffect(() => { if (open) setStatusMsgRaw(null); }, [open]);

  useEffect(() => {
    if (!open) return;
    setLocalMin(startMinimized);
    setLocalAliases(deviceAliases);
    setLocalPort(String(remoteConfig.port || 7420));
    setLocalPin(remoteConfig.pin || "");
    void invoke<boolean>("get_autostart_status")
      .then(setAutostart)
      .catch(() => undefined);
    void invoke<RemoteStatus>("get_remote_status")
      .then(setRemoteStatus)
      .catch(() => undefined);
    setEqActionError(null);
  }, [open, startMinimized, deviceAliases, remoteConfig]);

  useEffect(() => {
    if (!open || !dialogRef.current) return;
    return installDialogFocus(dialogRef.current, () => closeRef.current());
  }, [open]);

  useEffect(() => { if (!open) { void mirrorWriter.flush(); void sidetoneWriter.flush(); } }, [open, mirrorWriter, sidetoneWriter]);

  if (!open) return null;

  const handleToggleAutostart = async (next: boolean) => {
    setAutostartBusy(true);
    try {
      const actual = await invoke<boolean>("set_autostart", { enabled: next });
      setAutostart(actual);
    } catch (err) {
      setStatusError(err);
    } finally {
      setAutostartBusy(false);
    }
  };

  const commitPrefs = async (
    nextLang: AppLanguage,
    nextMin: boolean,
    nextAliases: Record<string, string>
  ) => {
    await onSavePreferences(nextLang, nextMin, nextAliases);
    setStatusMsg(t(nextLang, "settingsSaved"));
  };

  const handleExport = async () => {
    try {
      const json = await invoke<string>("export_config_json");
      // WebView2 blocks <a download>, so the native "Save as" dialog writes the file.
      const path = await invoke<string | null>("save_text_file", {
        suggestedName: "flowmix-config.json",
        contents: json,
        kind: "json",
      });
      if (path) setStatusMsg(`${t(language, "shareSaved")} ${path}`);
    } catch (err) {
      setStatusError(err);
    }
  };

  const handleOpenLogs = async () => {
    try {
      await invoke("open_logs_folder");
    } catch (err) {
      setStatusError(err);
    }
  };

  const handleCopyDiagnostics = async () => {
    try {
      const report = await invoke<string>("get_diagnostics");
      await navigator.clipboard.writeText(report);
      setStatusMsg(t(language, "settingsDiagCopied"));
    } catch (err) {
      setStatusError(err);
    }
  };

  const handleImportFile = (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    if (!file) return;
    const reader = new FileReader();
    reader.onload = async () => {
      try {
        const rawJson = String(reader.result ?? "");
        const [snap, cfg] = await invoke<[AudioSnapshot, AppConfig]>("import_config_json", {
          rawJson,
        });
        onConfigImported(snap, cfg);
        setLocalMin(Boolean(cfg.start_minimized));
        setLocalAliases(cfg.device_aliases ?? {});
        setStatusMsg(t(language, "settingsSaved"));
      } catch (err) {
        setStatusError(err);
      }
    };
    reader.readAsText(file);
    e.target.value = "";
  };

  const outputLabels = getDistinctDeviceDisplayLabels(outputs, localAliases);
  const inputLabels = getDistinctDeviceDisplayLabels(inputs, localAliases);
  const allDevices = [
    ...outputs.map((d) => ({ ...d, tag: t(language, "out") })),
    ...inputs.map((d) => ({ ...d, tag: t(language, "in") })),
  ];

  return (
    <div
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
      className="fixed inset-0 z-50 bg-studio-scrim/70 flex items-center justify-center p-4"
    >
      <div ref={dialogRef} tabIndex={-1} role="dialog" aria-modal="true" aria-label={t(language, "settingsTitle")}
        className="w-full max-w-2xl max-h-[85vh] bg-studio-strip border border-studio-border rounded flex flex-col overflow-hidden shadow-2xl">
        {/* Header */}
        <div className="px-4 py-2.5 border-b border-studio-border flex items-center justify-between bg-studio-bg">
          <div className="flex items-center gap-2">
            <Settings2 className="w-4 h-4 text-studio-accent" />
            <span className="text-xs font-semibold uppercase tracking-wider text-studio-text">
              {t(language, "settingsTitle")}
            </span>
          </div>
          <div className="flex items-center gap-3 min-w-0">
            {statusMsg && (
              <span role={statusMsg.error ? "alert" : "status"} className={"min-w-0 break-all text-[11px] mono-num " + (statusMsg.error ? "text-studio-danger" : "text-studio-green")}>{statusMsg.text}</span>
            )}
            <button
              type="button"
              onClick={onClose}
              aria-label={tr(language, "Close settings", "Закрыть настройки")}
              className="shrink-0 p-1 text-studio-muted hover:text-studio-text rounded border border-transparent hover:border-studio-border"
            >
              <X className="w-4 h-4" />
            </button>
          </div>
        </div>

        {/* Body */}
        <div className="flex-1 min-h-0 overflow-y-auto p-4 flex flex-col gap-4 text-xs">
          <section className="bg-studio-bg border border-studio-border rounded p-3 flex flex-col gap-2.5">
            <div className="text-[10px] font-semibold uppercase tracking-wider text-studio-muted">
              {t(language, "appearanceSection")}
            </div>
            <AppearancePicker language={language} value={appearanceDraft} showTitle={false} compact
              reducedMotion={motionDraft} onMotionChange={(next) => {
                appearanceEdited.current = true;
                setMotionDraft(next);
                setAppearanceResult(null);
              }}
              onChange={(next) => {
                appearanceEdited.current = true;
                setAppearanceDraft(next);
                setAppearanceResult(null);
              }} />
            <p className="text-[11px] text-studio-muted">{t(language, "appearanceDraftHint")}</p>
            <div className="flex items-center justify-between gap-2 flex-wrap">
              {appearanceResult && <p role="status" className={"text-[11px] break-words min-w-0 flex-1 " +
                (appearanceResult === "saved" ? "text-studio-green" : "text-studio-warn")}>
                {t(language, appearanceResult === "saved" ? "appearanceSaved" :
                  appearanceResult === "not-persisted" ? "appearanceSaveFailed" : "appearanceSaveError")}
              </p>}
              <div className="ml-auto flex items-center gap-2">
                <button type="button" disabled={!appearanceChanged && appearanceResult !== "error"}
                  onClick={cancelAppearance}
                  className="px-3 py-1.5 rounded-sm border border-studio-border bg-studio-strip text-studio-text hover:border-studio-accent disabled:opacity-50">
                  {t(language, "appearanceCancel")}
                </button>
                <button type="button" disabled={!appearanceChanged && appearanceResult !== "not-persisted" && appearanceResult !== "error"}
                  onClick={saveAppearance}
                  className="px-3 py-1.5 rounded-sm border border-studio-accent bg-studio-accent text-on-accent font-semibold hover:bg-studio-accent/90 disabled:opacity-50">
                  {t(language, "appearanceSave")}
                </button>
              </div>
            </div>
            <MascotSettings language={language}/>
          </section>

          {/* System & Startup */}
          <section className="bg-studio-bg border border-studio-border rounded p-3 flex flex-col gap-2.5">
            <div className="text-[10px] font-semibold uppercase tracking-wider text-studio-muted">
              {t(language, "settingsGeneral")}
            </div>

            <div className="flex items-center justify-between gap-3 py-1 border-b border-studio-border/60">
              <div>
                <div className="font-medium text-studio-text">{t(language, "settingsLanguage")}</div>
              </div>
              <div className="inline-flex items-center bg-studio-strip border border-studio-border rounded p-0.5">
                <button
                  type="button"
                  onClick={() => void commitPrefs("en", localMin, localAliases)}
                  className={`px-2.5 py-1 text-[11px] font-medium rounded-sm border ${
                    language === "en"
                      ? "bg-studio-active border-studio-accent text-studio-accent"
                      : "border-transparent text-studio-muted hover:text-studio-text"
                  }`}
                >
                  English
                </button>
                <button
                  type="button"
                  onClick={() => void commitPrefs("ru", localMin, localAliases)}
                  className={`px-2.5 py-1 text-[11px] font-medium rounded-sm border ${
                    language === "ru"
                      ? "bg-studio-active border-studio-accent text-studio-accent"
                      : "border-transparent text-studio-muted hover:text-studio-text"
                  }`}
                >
                  Русский
                </button>
              </div>
            </div>

            <label className="flex items-center justify-between gap-3 py-1 border-b border-studio-border/60 cursor-pointer">
              <div>
                <div className="font-medium text-studio-text">{t(language, "settingsAutostart")}</div>
                <div className="text-[11px] text-studio-dim">{t(language, "settingsAutostartSub")}</div>
              </div>
              <input
                type="checkbox"
                checked={autostart}
                disabled={autostartBusy}
                onChange={(e) => void handleToggleAutostart(e.target.checked)}
                className="w-4 h-4 accent-studio-accent cursor-pointer"
              />
            </label>

            <label className="flex items-center justify-between gap-3 py-1 border-b border-studio-border/60 cursor-pointer">
              <div>
                <div className="font-medium text-studio-text">{t(language, "settingsStartMin")}</div>
                <div className="text-[11px] text-studio-dim">{t(language, "settingsStartMinSub")}</div>
              </div>
              <input
                type="checkbox"
                checked={localMin}
                onChange={(e) => {
                  const nextMin = e.target.checked;
                  setLocalMin(nextMin);
                  void commitPrefs(language, nextMin, localAliases);
                }}
                className="w-4 h-4 accent-studio-accent cursor-pointer"
              />
            </label>

            <label className="flex items-center justify-between gap-3 py-1 cursor-pointer">
              <div>
                <div className="font-medium text-studio-text">{t(language, "settingsAutoRestore")}</div>
                <div className="text-[11px] text-studio-dim">{t(language, "settingsAutoRestoreSub")}</div>
              </div>
              <input
                type="checkbox"
                checked={autoRestoreOutput}
                onChange={(e) => void reportFailure(() => onSaveAutoRestore(e.target.checked))}
                className="w-4 h-4 accent-studio-accent cursor-pointer"
              />
            </label>
          </section>

          <UpdateSettingsSection
            language={language}
            checkUpdates={checkUpdates}
            onSetCheckUpdates={(enabled) => reportFailure(() => onSetCheckUpdates(enabled))}
          />

          {/* Peak Guard (Anti-Scream Limiter) */}
          {/* Ear Guard = safe start for new apps + peak limiter */}
          <section className="bg-studio-bg border border-studio-border rounded p-3 flex flex-col gap-2.5">
            <div className="flex items-center gap-1.5">
              <ShieldCheck className="w-3.5 h-3.5 text-studio-green" />
              <span className="text-[10px] font-semibold uppercase tracking-wider text-studio-muted">
                {t(language, "obEarGuard")}
              </span>
            </div>

            <label className="flex items-center justify-between gap-3 cursor-pointer">
              <div className="min-w-0">
                <div className="font-medium text-studio-text">{t(language, "earGuardMaster")}</div>
                <div className="text-[11px] text-studio-dim">{t(language, "earGuardMasterSub")}</div>
              </div>
              <input
                type="checkbox"
                checked={earGuardOn}
                onChange={(e) => void setEarGuard(e.target.checked)}
                className="w-4 h-4 accent-studio-green cursor-pointer shrink-0"
              />
            </label>

            <div className="flex flex-col gap-2 pt-2 border-t border-studio-border/60">
              <label className="flex items-center justify-between gap-3 cursor-pointer">
                <div className="min-w-0">
                  <div className="text-xs text-studio-text">{t(language, "settingsSafeCeilingEnable")}</div>
                  <div className="text-[11px] text-studio-dim">{t(language, "settingsSafeCeilingSub")}</div>
                </div>
                <input
                  type="checkbox"
                  checked={safeNewAppCeiling !== null}
                  onChange={(e) =>
                    void onSaveSafeNewAppCeiling(e.target.checked ? EAR_GUARD_CEILING : null)
                  }
                  className="w-4 h-4 accent-studio-accent cursor-pointer shrink-0"
                />
              </label>
              {safeNewAppCeiling !== null && (
                <div className="flex items-center gap-3">
                  <span className="text-[11px] text-studio-muted shrink-0">
                    {t(language, "settingsSafeCeilingPct")}
                  </span>
                  <HorizontalStudioFader
                    value={Math.round(safeNewAppCeiling * 100)}
                    min={20}
                    max={90}
                    step={5}
                    resetValue={65}
                    ariaLabel="Safe Start Ceiling"
                    onChange={(v) => void onSaveSafeNewAppCeiling(v / 100)}
                    className="flex-1"
                  />
                  <span className="w-10 text-right mono-num font-semibold text-studio-accent">
                    {Math.round(safeNewAppCeiling * 100)}%
                  </span>
                </div>
              )}
            </div>

            <div className="flex flex-col gap-2 pt-2 border-t border-studio-border/60">
              <label className="flex items-center justify-between gap-3 cursor-pointer">
                <div className="min-w-0">
                  <div className="text-xs text-studio-text">{t(language, "settingsPeakGuardEnable")}</div>
                  <div className="text-[11px] text-studio-dim">{t(language, "settingsPeakGuardSub")}</div>
                </div>
                <input
                  type="checkbox"
                  checked={peakGuard.enabled}
                  onChange={(e) => void onSavePeakGuard({ ...peakGuard, enabled: e.target.checked })}
                  className="w-4 h-4 accent-studio-green cursor-pointer shrink-0"
                />
              </label>
              {peakGuard.enabled && (
                <>
                  <div className="flex items-center gap-3">
                    <span className="text-[11px] text-studio-muted shrink-0">
                      {t(language, "settingsPeakGuardCeiling")}
                    </span>
                    <HorizontalStudioFader
                      value={Math.round(peakGuard.ceiling * 100)}
                      min={45}
                      max={95}
                      step={1}
                      resetValue={82}
                      ariaLabel="Peak Guard Ceiling"
                      onChange={(v) => void onSavePeakGuard({ ...peakGuard, ceiling: v / 100 })}
                      className="flex-1"
                    />
                    <span className="w-10 text-right mono-num font-semibold text-studio-green">
                      {Math.round(peakGuard.ceiling * 100)}%
                    </span>
                  </div>
                  <div className="flex items-start justify-between gap-2">
                    <div className="text-[11px] text-studio-muted break-words min-w-0">
                      {t(language, "earGuardProtected")}:{" "}
                      <span className="text-studio-text">
                        {guardedNames.length > 0 ? guardedNames.join(", ") : t(language, "earGuardNone")}
                      </span>
                    </div>
                    {missingChatApps.length > 0 && (
                      <button
                        type="button"
                        onClick={() =>
                          void onSavePeakGuard({
                            ...peakGuard,
                            app_keys: [...peakGuard.app_keys, ...missingChatApps.map((g) => g.app_key)],
                          })
                        }
                        className="shrink-0 px-2 py-0.5 rounded border border-studio-green/60 text-[11px] text-studio-green hover:bg-studio-green/10"
                      >
                        {t(language, "earGuardAddChats")}
                      </button>
                    )}
                  </div>
                </>
              )}
            </div>
          </section>

          {/* FlowMix Remote LAN Web Mixer */}
          <section className="bg-studio-bg border border-studio-border rounded p-3 flex flex-col gap-2.5">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-1.5">
                <Wifi className={`w-3.5 h-3.5 ${remoteStatus?.running ? "text-studio-green" : "text-studio-accent"}`} />
                <span className="text-[10px] font-semibold uppercase tracking-wider text-studio-muted">
                  {t(language, "settingsRemoteTitle")}
                </span>
              </div>
              <span
                className={`text-[10px] mono-num px-1.5 py-0.5 rounded-sm border ${
                  remoteStatus?.running
                    ? "bg-studio-green/15 border-studio-green text-studio-green"
                    : "bg-studio-strip border-studio-border text-studio-dim"
                }`}
              >
                {remoteStatus?.running ? `:${remoteStatus.port} LIVE` : "OFF"}
              </span>
            </div>

            <div className="flex flex-wrap items-center justify-between gap-3">
              <label className="flex items-center gap-2 cursor-pointer">
                <input
                  type="checkbox"
                  checked={remoteConfig.enabled}
                  onChange={async (e) => {
                    const portNum = Math.max(1024, Math.min(65535, Number.parseInt(localPort, 10) || 7420));
                    const st = await onSaveRemoteConfig({
                      enabled: e.target.checked,
                      port: portNum,
                      pin: localPin.trim(),
                    });
                    setRemoteStatus(st);
                  }}
                  className="w-4 h-4 accent-studio-accent cursor-pointer"
                />
                <span className="font-medium text-studio-text">{t(language, "settingsRemoteEnable")}</span>
              </label>

              <div className="flex items-center gap-2">
                <label className="flex items-center gap-1.5 text-[11px] text-studio-muted">
                  <span>{t(language, "settingsRemotePort")}</span>
                  <input
                    type="number"
                    value={localPort}
                    min={1024}
                    max={65535}
                    onChange={(e) => setLocalPort(e.target.value)}
                    onBlur={async () => {
                      const portNum = Math.max(1024, Math.min(65535, Number.parseInt(localPort, 10) || 7420));
                      setLocalPort(String(portNum));
                      const st = await onSaveRemoteConfig({
                        enabled: remoteConfig.enabled,
                        port: portNum,
                        pin: localPin.trim(),
                      });
                      setRemoteStatus(st);
                    }}
                    className="w-16 bg-studio-strip border border-studio-border rounded-sm px-1.5 py-0.5 mono-num text-studio-text focus:outline-none focus:border-studio-accent"
                  />
                </label>

                <label className="flex items-center gap-1.5 text-[11px] text-studio-muted">
                  <span>{t(language, "settingsRemotePin")}</span>
                  <input
                    type="text"
                    value={localPin}
                    maxLength={8}
                    placeholder="—"
                    onChange={(e) => setLocalPin(e.target.value)}
                    onBlur={async () => {
                      const portNum = Math.max(1024, Math.min(65535, Number.parseInt(localPort, 10) || 7420));
                      const st = await onSaveRemoteConfig({
                        enabled: remoteConfig.enabled,
                        port: portNum,
                        pin: localPin.trim(),
                      });
                      setRemoteStatus(st);
                    }}
                    className="w-16 bg-studio-strip border border-studio-border rounded-sm px-1.5 py-0.5 mono-num text-studio-text focus:outline-none focus:border-studio-accent"
                  />
                </label>
              </div>
            </div>

            {remoteStatus?.error && (
              <div className="text-[11px] mono-num text-studio-danger">{remoteStatus.error}</div>
            )}

            {remoteConfig.enabled && (
              <div className="text-[11px] text-studio-warn break-words">
                {t(language, "settingsRemoteLanWarn")}
              </div>
            )}

            {remoteConfig.enabled && remoteStatus?.urls && remoteStatus.urls.length > 0 && (
              <div className="pt-2 border-t border-studio-border/60 flex items-center justify-between gap-3 flex-wrap">
                <div className="flex-1 min-w-0 flex flex-col gap-1.5">
                  <span className="text-[10px] text-studio-muted">
                    {t(language, "settingsRemoteQrHint")}
                  </span>
                  <div className="flex flex-wrap gap-1.5">
                    {remoteStatus.urls.map((url) => (
                      <button
                        key={url}
                        type="button"
                        onClick={() => {
                          void navigator.clipboard?.writeText(url);
                          setCopiedUrl(url);
                          window.setTimeout(() => setCopiedUrl((c) => (c === url ? null : c)), 1600);
                        }}
                        className="inline-flex items-center gap-1.5 px-2 py-1 rounded-sm bg-studio-strip border border-studio-border hover:border-studio-accent text-[11px] mono-num text-studio-accent"
                      >
                        <span>{url}</span>
                        {copiedUrl === url ? (
                          <Check className="w-3 h-3 text-studio-green" />
                        ) : (
                          <Copy className="w-3 h-3 text-studio-muted" />
                        )}
                      </button>
                    ))}
                  </div>
                </div>
                {(() => {
                  const primaryUrl = remoteStatus.urls[0];
                  const qrSvg = primaryUrl ? remoteStatus.qr_svgs?.[primaryUrl] : undefined;
                  if (!qrSvg) return null;
                  return (
                    <img
                      src={`data:image/svg+xml;utf8,${encodeURIComponent(qrSvg)}`}
                      alt={primaryUrl}
                      title={primaryUrl}
                      className="w-20 h-20 rounded-sm border border-studio-border bg-white p-0.5 shrink-0"
                    />
                  );
                })()}
              </div>
            )}
          </section>

          {/* Dual-Output Bus Mirror (WASAPI Loopback) */}
          <section className="bg-studio-bg border border-studio-border rounded p-3 flex flex-col gap-2.5">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-1.5">
                <Speaker className="w-3.5 h-3.5 text-studio-accent" />
                <span className="text-[10px] font-semibold uppercase tracking-wider text-studio-muted">
                  {t(language, "settingsMirrorTitle")}
                </span>
              </div>
              <AudioExtraStatusBadge language={language} phase={mirrorPhase} />
            </div>

            <label className="flex items-center justify-between gap-3 cursor-pointer">
              <div>
                <div className="font-medium text-studio-text">{t(language, "settingsMirrorEnable")}</div>
                <div className="text-[11px] text-studio-dim">{t(language, "settingsMirrorSub")}</div>
              </div>
              <input
                type="checkbox"
                checked={mirrorConfig.enabled} disabled={!mirrorReady}
                onChange={(e) => mirrorWriter.edit(mirrorContext, mirrorDraft.epoch, { enabled: e.target.checked })}
                className="w-4 h-4 accent-studio-accent cursor-pointer"
              />
            </label>

            <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
              <label className="flex flex-col gap-1">
                <span className="text-[10px] uppercase tracking-wider text-studio-muted">
                  {t(language, "settingsMirrorSource")}
                </span>
                <select
                  value={mirrorConfig.source_device_id ?? ""} disabled={!mirrorReady}
                  onChange={(e) => mirrorWriter.edit(mirrorContext, mirrorDraft.epoch, { source_device_id: e.target.value || null })}
                  className="bg-studio-strip border border-studio-border rounded-sm px-2 py-1 text-[11px] text-studio-text"
                >
                  <option value="">—</option>
                  {outputs.map((d) => (
                    <option key={d.id} value={d.id}>
                      {outputLabels.get(d.id) ?? d.name}
                    </option>
                  ))}
                </select>
              </label>

              <label className="flex flex-col gap-1">
                <span className="text-[10px] uppercase tracking-wider text-studio-muted">
                  {t(language, "settingsMirrorTarget")}
                </span>
                <select
                  value={mirrorConfig.target_device_id ?? ""} disabled={!mirrorReady}
                  onChange={(e) => mirrorWriter.edit(mirrorContext, mirrorDraft.epoch, { target_device_id: e.target.value || null })}
                  className="bg-studio-strip border border-studio-border rounded-sm px-2 py-1 text-[11px] text-studio-text"
                >
                  <option value="">—</option>
                  {outputs.map((d) => (
                    <option key={d.id} value={d.id}>
                      {outputLabels.get(d.id) ?? d.name}
                    </option>
                  ))}
                </select>
              </label>
            </div>

            <div className="flex items-center gap-3 pt-1 border-t border-studio-border/60">
              <span className="text-[11px] text-studio-muted shrink-0">
                {t(language, "settingsMirrorGain")}
              </span>
              <HorizontalStudioFader
                key={mirrorDraft.epoch}
                disabled={!mirrorReady}
                value={Math.round(Math.max(0, Math.min(1, mirrorConfig.gain ?? 1)) * 100)}
                min={0}
                max={100}
                step={1}
                resetValue={100}
                ariaLabel={t(language, "settingsMirrorGain")}
                onChange={(v) => mirrorWriter.edit(mirrorContext, mirrorDraft.epoch, { gain: v / 100 })}
                className="flex-1"
              />
              <span className="w-10 text-right mono-num font-semibold text-studio-accent">
                {Math.round(Math.max(0, Math.min(1, mirrorConfig.gain ?? 1)) * 100)}%
              </span>
            </div>

            {mirrorReady && mirrorDraft.error && <p role="alert" className="text-[11px] text-studio-danger break-words">{mirrorDraft.error}</p>}
            {mirrorPhase === "error" && mirrorStatus?.error && <p role="alert" className="text-[11px] text-studio-danger break-words">{mirrorStatus.error}</p>}
          </section>

          {/* Mic Sidetone + DSP Noise Gate */}
          <section className="bg-studio-bg border border-studio-border rounded p-3 flex flex-col gap-2.5">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-1.5">
                <Headphones className="w-3.5 h-3.5 text-studio-warn" />
                <span className="text-[10px] font-semibold uppercase tracking-wider text-studio-muted">
                  {t(language, "settingsSidetoneTitle")}
                </span>
              </div>
              <AudioExtraStatusBadge language={language} phase={sidetonePhase} />
              {sidetonePhase === "active" && sidetoneStatus && (
                <span
                  className={`text-[10px] mono-num px-1.5 py-0.5 rounded-sm border ${
                    sidetoneStatus.gate_open
                      ? "text-studio-green border-studio-green/60 bg-studio-green/10"
                      : "text-studio-muted border-studio-border bg-studio-strip"
                  }`}
                >
                  {sidetoneStatus.gate_open
                    ? t(language, "settingsSidetoneGateOpen")
                    : t(language, "settingsSidetoneGateClosed")}
                </span>
              )}
            </div>

            <label className="flex items-center justify-between gap-4 cursor-pointer">
              <div>
                <div className="text-xs font-medium text-studio-text">
                  {t(language, "settingsSidetoneEnable")}
                </div>
                <div className="text-[11px] text-studio-muted">
                  {t(language, "settingsSidetoneSub")}
                </div>
              </div>
              <input
                type="checkbox"
                checked={sidetoneConfig.enabled} disabled={!sidetoneReady}
                onChange={(e) => sidetoneWriter.edit(sidetoneContext, sidetoneDraft.epoch, { enabled: e.target.checked })}
                className="w-4 h-4 accent-studio-accent cursor-pointer"
              />
            </label>

            <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
              <label className="flex flex-col gap-1">
                <span className="text-[10px] uppercase tracking-wider text-studio-muted">
                  {t(language, "settingsSidetoneInput")}
                </span>
                <select
                  value={sidetoneConfig.input_device_id ?? ""} disabled={!sidetoneReady}
                  onChange={(e) => sidetoneWriter.edit(sidetoneContext, sidetoneDraft.epoch, { input_device_id: e.target.value || null })}
                  className="bg-studio-strip border border-studio-border rounded-sm px-2 py-1 text-[11px] text-studio-text"
                >
                  <option value="">{t(language, "duckDefaultMic")}</option>
                  {inputs.map((d) => (
                    <option key={d.id} value={d.id}>
                      {inputLabels.get(d.id) ?? d.name}
                    </option>
                  ))}
                </select>
              </label>

              <label className="flex flex-col gap-1">
                <span className="text-[10px] uppercase tracking-wider text-studio-muted">
                  {t(language, "settingsSidetoneOutput")}
                </span>
                <select
                  value={sidetoneConfig.output_device_id ?? ""} disabled={!sidetoneReady}
                  onChange={(e) => sidetoneWriter.edit(sidetoneContext, sidetoneDraft.epoch, { output_device_id: e.target.value || null })}
                  className="bg-studio-strip border border-studio-border rounded-sm px-2 py-1 text-[11px] text-studio-text"
                >
                  <option value="">{t(language, "busDefault")}</option>
                  {outputs.map((d) => (
                    <option key={d.id} value={d.id}>
                      {outputLabels.get(d.id) ?? d.name}
                    </option>
                  ))}
                </select>
              </label>
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-2 gap-3 pt-1 border-t border-studio-border/60">
              <div className="flex items-center gap-2">
                <span className="text-[11px] text-studio-muted shrink-0">
                  {t(language, "settingsSidetoneGain")}
                </span>
                <HorizontalStudioFader
                  key={`gain:${sidetoneDraft.epoch}`}
                  disabled={!sidetoneReady}
                  value={Math.round(Math.max(0, Math.min(1, sidetoneConfig.gain ?? 0.7)) * 100)}
                  min={0}
                  max={100}
                  step={5}
                  resetValue={70}
                  ariaLabel={t(language, "settingsSidetoneGain")}
                  onChange={(v) => sidetoneWriter.edit(sidetoneContext, sidetoneDraft.epoch, { gain: v / 100 })}
                  className="flex-1"
                />
                <span className="w-10 text-right mono-num font-semibold text-studio-accent">
                  {Math.round(Math.max(0, Math.min(1, sidetoneConfig.gain ?? 0.7)) * 100)}%
                </span>
              </div>

              <div className="flex items-center gap-2">
                <span className="text-[11px] text-studio-muted shrink-0">
                  {t(language, "settingsSidetoneGate")}
                </span>
                <HorizontalStudioFader
                  key={`gate:${sidetoneDraft.epoch}`}
                  disabled={!sidetoneReady}
                  value={Math.round(Math.max(0, Math.min(0.5, sidetoneConfig.gate_threshold ?? 0.04)) * 100)}
                  min={0}
                  max={50}
                  step={1}
                  resetValue={4}
                  ariaLabel={t(language, "settingsSidetoneGate")}
                  onChange={(v) => sidetoneWriter.edit(sidetoneContext, sidetoneDraft.epoch, { gate_threshold: v / 100 })}
                  className="flex-1"
                />
                <span className="w-10 text-right mono-num font-semibold text-studio-warn">
                  {Math.round(Math.max(0, Math.min(0.5, sidetoneConfig.gate_threshold ?? 0.04)) * 100)}%
                </span>
              </div>
            </div>

            {sidetoneReady && sidetoneDraft.error && <p role="alert" className="text-[11px] text-studio-danger break-words">{sidetoneDraft.error}</p>}
            {sidetonePhase === "error" && sidetoneStatus?.error && <p role="alert" className="text-[11px] text-studio-danger break-words">{sidetoneStatus.error}</p>}
          </section>

          {/* Sticky Mini-HUD Overlay */}
          <section className="bg-studio-bg border border-studio-border rounded p-3 flex flex-col gap-2.5">
            <div className="flex items-center gap-1.5">
              <Monitor className="w-3.5 h-3.5 text-studio-accent" />
              <span className="text-[10px] font-semibold uppercase tracking-wider text-studio-muted">
                {t(language, "settingsHudTitle")}
              </span>
            </div>

            <label className="flex items-center justify-between gap-4 cursor-pointer">
              <span className="text-xs font-medium text-studio-text">
                {t(language, "settingsHudEnable")}
              </span>
              <input
                type="checkbox"
                checked={hudConfig.enabled}
                onChange={(e) =>
                  void reportFailure(() => onSaveHudConfig({ ...hudConfig, enabled: e.target.checked }))
                }
                className="w-4 h-4 accent-studio-accent cursor-pointer"
              />
            </label>

            <label className="flex items-center justify-between gap-4 cursor-pointer">
              <span className="text-xs text-studio-muted">
                {t(language, "settingsHudClickThrough")}
              </span>
              <input
                type="checkbox"
                checked={hudConfig.click_through}
                onChange={(e) =>
                  void reportFailure(() => onSaveHudConfig({ ...hudConfig, click_through: e.target.checked }))
                }
                className="w-4 h-4 accent-studio-accent cursor-pointer"
              />
            </label>

            <div className="flex items-center gap-3 pt-1 border-t border-studio-border/60">
              <span className="text-[11px] text-studio-muted shrink-0">
                {t(language, "settingsHudOpacity")}
              </span>
              <HorizontalStudioFader
                value={Math.round((hudConfig.opacity ?? 0.94) * 100)}
                min={50}
                max={100}
                step={2}
                resetValue={94}
                ariaLabel="HUD Opacity"
                onChange={(v) => void reportFailure(() => onSaveHudConfig({ ...hudConfig, opacity: v / 100 }))}
                className="flex-1"
              />
              <span className="w-10 text-right mono-num font-semibold text-studio-accent">
                {Math.round((hudConfig.opacity ?? 0.94) * 100)}%
              </span>
            </div>
          </section>

          {/* Equalizer APO Preset Sync */}
          <section className="bg-studio-bg border border-studio-border rounded p-3 flex flex-col gap-2">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-1.5">
                <SlidersHorizontal className="w-3.5 h-3.5 text-studio-green" />
                <span className="text-[10px] font-semibold uppercase tracking-wider text-studio-muted">
                  {t(language, "settingsEqApoTitle")}
                </span>
              </div>
              {!independentEq && eqApoStatus && (
                <span
                  className={`text-[10px] mono-num px-1.5 py-0.5 rounded-sm border ${
                    !eqApoStatus.installed
                      ? "text-studio-dim border-studio-border bg-studio-strip"
                      : eqApoStatus.writable && !eqApoStatus.error && eqApoStatus.active_device_apo_enabled === true
                        ? "text-studio-green border-studio-green/50 bg-studio-green/10"
                        : "text-studio-warn border-studio-warn/50 bg-studio-warn/10"
                  }`}
                >
                  {eqApoStatus.installed ? `${eqApoStatus.presets.length} presets` : "NOT FOUND"}
                </span>
              )}
            </div>

            {eqActionError && <p role="alert" className="text-[11px] text-studio-warn break-words">{eqActionError}</p>}
            {independentEq ? (
              <div className="flex flex-col gap-2 text-[11px] text-studio-muted">
                <p>{tr(language, "Independent EQ is enabled. Change output-specific settings and the master EQ switch in the EQ panel.", "Включён отдельный EQ. Настройки выходов и общий переключатель находятся в панели EQ.")}</p>
                <button type="button" onClick={onOpenOutputEq} className="self-start px-2 py-1 rounded border border-studio-accent text-studio-text hover:bg-studio-accent/15">
                  {tr(language, "Open EQ panel", "Открыть панель EQ")}
                </button>
              </div>
            ) : !eqApoStatus ? (
              <div className="flex items-center justify-between gap-2 text-[11px] text-studio-muted">
                <span>{t(language, "aeChecking")}</span>
                <button type="button" className="underline hover:text-studio-accent"
                  onClick={() => void onRefreshEqApo().catch((error) => setEqActionError(String(error)))}>
                  {t(language, "eqRecheckBtn")}
                </button>
              </div>
            ) : !eqApoStatus.installed ? (
              <div className="flex flex-col gap-2">
                <div className="text-[11px] text-studio-muted">
                  {t(language, "settingsEqApoMissing")}
                </div>
                <EqApoActionButtons
                  language={language}
                  eqApoStatus={eqApoStatus ?? null}
                  onRefreshEqApo={onRefreshEqApo}
                  onInstallEqApo={onInstallEqApo}
                  onOpenEqApoConfigurator={onOpenEqApoConfigurator}
                />
              </div>
            ) : (
              <>
                <label className="flex items-center justify-between gap-4 cursor-pointer">
                  <span className="text-xs font-medium text-studio-text">
                    {t(language, "settingsEqApoEnable")}
                  </span>
                  <input
                    type="checkbox"
                    checked={eqApoEnabled}
                    disabled={eqMutationPending}
                    onChange={(e) => {
                      setEqActionError(null);
                      void onSetEqApoEnabled(e.target.checked).catch((error) => setEqActionError(String(error)));
                    }}
                    className="w-4 h-4 accent-studio-accent cursor-pointer"
                  />
                </label>

                {!eqApoStatus.writable && (
                  <div className="text-[11px] text-studio-warn">
                    {t(language, "settingsEqApoReadonly")}
                  </div>
                )}

                {eqApoStatus.error && <p className="text-[11px] text-studio-warn break-words" role="alert">{t(language, "eqErrWrite")}: {eqApoStatus.error}</p>}
                {eqApoEnabled && eqApoStatus.active_device_apo_enabled == null && (
                  <p className="text-[11px] text-studio-warn">{t(language, "aeUnknown")}</p>
                )}

                {eqApoEnabled && eqApoStatus.active_device_apo_enabled === false && (
                  <div className="text-[11px] text-studio-warn">
                    {t(language, "eqWarnDevice")}
                  </div>
                )}

                {(!eqApoStatus.writable || Boolean(eqApoStatus.error) ||
                  (eqApoEnabled && eqApoStatus.active_device_apo_enabled !== true)) && (
                  <EqApoActionButtons
                    language={language}
                    eqApoStatus={eqApoStatus}
                    onRefreshEqApo={onRefreshEqApo}
                    onInstallEqApo={onInstallEqApo}
                    onOpenEqApoConfigurator={onOpenEqApoConfigurator}
                  />
                )}

                {activeProfileId && (
                  <label className="flex items-center justify-between gap-3 pt-1 border-t border-studio-border/60">
                    <span className="text-[11px] text-studio-muted">
                      {t(language, "settingsEqApoActivePreset")}
                    </span>
                    <select
                      value={
                        profiles.find((p) => p.id === activeProfileId)?.eq_apo_preset ?? ""
                      }
                      disabled={eqMutationPending}
                      onChange={(e) => {
                        setEqActionError(null);
                        void onSetProfileEqPreset(activeProfileId, e.target.value || null)
                          .catch((error) => setEqActionError(String(error)));
                      }}
                      className="bg-studio-strip border border-studio-border rounded-sm px-2 py-1 text-[11px] text-studio-text max-w-[220px]"
                    >
                      <option value="">{t(language, "settingsEqApoNone")}</option>
                      {eqApoStatus.presets.map((p) => (
                        <option key={p} value={p}>
                          {p}
                        </option>
                      ))}
                    </select>
                  </label>
                )}
              </>
            )}
          </section>

          {/* Device Nicknames (Aliases) */}
          <section className="bg-studio-bg border border-studio-border rounded p-3 flex flex-col gap-2">
            <div>
              <div className="text-[10px] font-semibold uppercase tracking-wider text-studio-muted">
                {t(language, "settingsAliases")}
              </div>
              <div className="text-[11px] text-studio-dim mt-0.5">
                {t(language, "settingsAliasesSub")}
              </div>
            </div>

            <div className="flex flex-col gap-1.5 max-h-52 overflow-y-auto pr-1">
              {allDevices.map((dev) => {
                const aliasVal = localAliases[dev.id] ?? "";
                return (
                  <div
                    key={dev.id}
                    className="flex items-center gap-2 bg-studio-strip border border-studio-border rounded-sm px-2 py-1.5"
                  >
                    <span className="text-[9px] mono-num px-1 py-0.5 rounded-sm bg-studio-bg border border-studio-border text-studio-accent shrink-0">
                      {dev.tag}
                    </span>
                    <span
                      title={dev.name}
                      className="flex-1 min-w-0 text-[11px] text-studio-muted truncate"
                    >
                      {dev.name}
                    </span>
                    <input
                      type="text"
                      value={aliasVal}
                      onChange={(e) => {
                        setLocalAliases((prev) => ({ ...prev, [dev.id]: e.target.value }));
                      }}
                      onBlur={() => void commitPrefs(language, localMin, localAliases)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          void commitPrefs(language, localMin, localAliases);
                        }
                      }}
                      placeholder={tr(language, "Custom name...", "Своё имя...")}
                      className="w-36 bg-studio-bg border border-studio-border rounded-sm px-2 py-1 text-[11px] text-studio-text focus:outline-none focus:border-studio-accent"
                    />
                    {aliasVal && (
                      <button
                        type="button"
                        onClick={() => {
                          const next = { ...localAliases };
                          delete next[dev.id];
                          setLocalAliases(next);
                          void commitPrefs(language, localMin, next);
                        }}
                        title={tr(language, "Clear name", "Убрать имя")}
                        className="p-1 text-studio-dim hover:text-studio-text"
                      >
                        <RotateCcw className="w-3 h-3" />
                      </button>
                    )}
                  </div>
                );
              })}
            </div>
          </section>

          {/* Config Backup */}
          <section className="bg-studio-bg border border-studio-border rounded p-3 flex items-center justify-between gap-3 flex-wrap">
            <div className="text-[10px] font-semibold uppercase tracking-wider text-studio-muted">
              {t(language, "settingsBackup")}
            </div>
            <div className="flex items-center gap-2 flex-wrap">
              <button
                type="button"
                onClick={onRunWizard}
                className="inline-flex items-center gap-1.5 px-2.5 py-1 bg-studio-strip border border-studio-border rounded text-[11px] text-studio-accent hover:border-studio-accent"
              >
                <Sliders className="w-3.5 h-3.5" />
                <span>{t(language, "settingsRunWizard")}</span>
              </button>
              <button
                type="button"
                onClick={() => void handleExport()}
                className="inline-flex items-center gap-1.5 px-2.5 py-1 bg-studio-strip border border-studio-border rounded text-[11px] text-studio-text hover:border-studio-accent"
              >
                <Download className="w-3.5 h-3.5 text-studio-accent" />
                <span>{t(language, "settingsExport")}</span>
              </button>
              <label className="inline-flex items-center gap-1.5 px-2.5 py-1 bg-studio-strip border border-studio-border rounded text-[11px] text-studio-text hover:border-studio-accent cursor-pointer">
                <Upload className="w-3.5 h-3.5 text-studio-green" />
                <span>{t(language, "settingsImport")}</span>
                <input
                  type="file"
                  accept=".json,application/json"
                  onChange={handleImportFile}
                  className="hidden"
                />
              </label>
              <button
                type="button"
                onClick={() => void handleOpenLogs()}
                className="inline-flex items-center gap-1.5 px-2.5 py-1 bg-studio-strip border border-studio-border rounded text-[11px] text-studio-text hover:border-studio-accent"
              >
                <FolderOpen className="w-3.5 h-3.5 text-studio-accent" />
                <span>{t(language, "settingsOpenLogs")}</span>
              </button>
              <button
                type="button"
                onClick={() => void handleCopyDiagnostics()}
                className="inline-flex items-center gap-1.5 px-2.5 py-1 bg-studio-strip border border-studio-border rounded text-[11px] text-studio-text hover:border-studio-accent"
              >
                <FileText className="w-3.5 h-3.5 text-studio-accent" />
                <span>{t(language, "settingsCopyDiag")}</span>
              </button>
            </div>
          </section>
        </div>
      </div>
    </div>
  );
}
