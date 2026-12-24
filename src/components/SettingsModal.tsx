import React, { useEffect, useRef, useState } from "react";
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
  UpdateInfo,
} from "../types/audio";
import { HorizontalStudioFader } from "./StudioFader";
import { EqApoActionButtons } from "./ParametricEqPanel";
import { UpdateSettingsSection } from "./Updates";
import { getDeviceDisplayName, t, tr } from "../lib/i18n";
import { CHAT_OR_BROWSER_EXE, EAR_GUARD_CEILING } from "../lib/appClasses";
import { AppearancePicker } from "./AppearancePicker";
import { installDialogFocus, type AppearanceCommitResult, type AppearancePreferences } from "../lib/appearance";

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
  sidetoneConfig: SidetoneConfig;
  hudConfig: HudConfig;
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
  onSaveMirrorConfig: (next: AudioMirrorConfig) => Promise<AudioMirrorStatus>;
  onSaveSidetoneConfig: (next: SidetoneConfig) => Promise<SidetoneStatus>;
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
  onUpdateFound: (info: UpdateInfo) => void;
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
  mirrorConfig,
  sidetoneConfig,
  hudConfig,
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
  onSaveMirrorConfig,
  onSaveSidetoneConfig,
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
  onUpdateFound,
}: SettingsModalProps) {
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  const [autostart, setAutostart] = useState(false);
  const [autostartBusy, setAutostartBusy] = useState(false);
  const [localMin, setLocalMin] = useState(startMinimized);
  const [localAliases, setLocalAliases] = useState<Record<string, string>>(deviceAliases);
  const [appearanceDraft, setAppearanceDraft] = useState<AppearancePreferences>(appearance);
  const appearanceEdited = useRef(false);
  const [appearanceResult, setAppearanceResult] = useState<"saved" | "not-persisted" | "error" | null>(null);
  const appearanceChanged = appearanceDraft.viewMode !== appearance.viewMode || appearanceDraft.theme !== appearance.theme;

  useEffect(() => {
    if (!open) {
      appearanceEdited.current = false;
      setAppearanceResult(null);
      return;
    }
    // A snapshot/config event or another webview cannot erase the user's unsaved draft.
    // If they have not edited it, adopt any newly committed preference.
    if (!appearanceEdited.current) setAppearanceDraft(appearance);
  }, [open, appearance.viewMode, appearance.theme]);

  const saveAppearance = () => {
    try {
      const result = onSaveAppearance(appearanceDraft);
      appearanceEdited.current = false;
      setAppearanceDraft(result.preferences);
      setAppearanceResult(result.persisted ? "saved" : "not-persisted");
    } catch {
      setAppearanceResult("error");
    }
  };

  const cancelAppearance = () => {
    appearanceEdited.current = false;
    setAppearanceDraft(appearance);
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
  const [mirrorStatus, setMirrorStatus] = useState<AudioMirrorStatus | null>(null);
  const [sidetoneStatus, setSidetoneStatus] = useState<SidetoneStatus | null>(null);
  const [eqActionError, setEqActionError] = useState<string | null>(null);
  const [copiedUrl, setCopiedUrl] = useState<string | null>(null);
  const [statusMsg, setStatusMsg] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setLocalMin(startMinimized);
    setLocalAliases(deviceAliases);
    setLocalPort(String(remoteConfig.port || 7420));
    setLocalPin(remoteConfig.pin || "");
    setStatusMsg(null);
    void invoke<boolean>("get_autostart_status")
      .then(setAutostart)
      .catch(() => undefined);
    void invoke<RemoteStatus>("get_remote_status")
      .then(setRemoteStatus)
      .catch(() => undefined);
    void invoke<AudioMirrorStatus>("get_mirror_status")
      .then(setMirrorStatus)
      .catch(() => undefined);
    void invoke<SidetoneStatus>("get_sidetone_status")
      .then(setSidetoneStatus)
      .catch(() => undefined);
    setEqActionError(null);
  }, [open, startMinimized, deviceAliases, remoteConfig, mirrorConfig]);

  useEffect(() => {
    if (!open || !sidetoneConfig.enabled) return;
    const id = window.setInterval(() => {
      void invoke<SidetoneStatus>("get_sidetone_status")
        .then(setSidetoneStatus)
        .catch(() => undefined);
    }, 200);
    return () => window.clearInterval(id);
  }, [open, sidetoneConfig.enabled]);

  useEffect(() => {
    if (!open || !dialogRef.current) return;
    return installDialogFocus(dialogRef.current, () => closeRef.current());
  }, [open]);

  if (!open) return null;

  const handleToggleAutostart = async (next: boolean) => {
    setAutostartBusy(true);
    try {
      const actual = await invoke<boolean>("set_autostart", { enabled: next });
      setAutostart(actual);
    } catch (err) {
      setStatusMsg(String(err));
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
      setStatusMsg(String(err));
    }
  };

  const handleOpenLogs = async () => {
    try {
      await invoke("open_logs_folder");
    } catch (err) {
      setStatusMsg(String(err));
    }
  };

  const handleCopyDiagnostics = async () => {
    try {
      const report = await invoke<string>("get_diagnostics");
      await navigator.clipboard.writeText(report);
      setStatusMsg(t(language, "settingsDiagCopied"));
    } catch (err) {
      setStatusMsg(String(err));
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
        setStatusMsg(String(err));
      }
    };
    reader.readAsText(file);
    e.target.value = "";
  };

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
          <div className="flex items-center gap-3">
            {statusMsg && (
              <span className="text-[11px] mono-num text-studio-green">{statusMsg}</span>
            )}
            <button
              type="button"
              onClick={onClose}
              aria-label={tr(language, "Close settings", "Закрыть настройки")}
              className="p-1 text-studio-muted hover:text-studio-text rounded border border-transparent hover:border-studio-border"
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
                onChange={(e) => void onSaveAutoRestore(e.target.checked)}
                className="w-4 h-4 accent-studio-accent cursor-pointer"
              />
            </label>
          </section>

          <UpdateSettingsSection
            language={language}
            checkUpdates={checkUpdates}
            onSetCheckUpdates={onSetCheckUpdates}
            onUpdateFound={onUpdateFound}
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
              <span
                className={`text-[10px] mono-num px-1.5 py-0.5 rounded-sm border ${
                  mirrorStatus?.active
                    ? "bg-studio-green/15 border-studio-green text-studio-green"
                    : "bg-studio-strip border-studio-border text-studio-dim"
                }`}
              >
                {mirrorStatus?.active ? "ACTIVE" : "OFF"}
              </span>
            </div>

            <label className="flex items-center justify-between gap-3 cursor-pointer">
              <div>
                <div className="font-medium text-studio-text">{t(language, "settingsMirrorEnable")}</div>
                <div className="text-[11px] text-studio-dim">{t(language, "settingsMirrorSub")}</div>
              </div>
              <input
                type="checkbox"
                checked={mirrorConfig.enabled}
                onChange={async (e) => {
                  const st = await onSaveMirrorConfig({
                    ...mirrorConfig,
                    enabled: e.target.checked,
                  });
                  setMirrorStatus(st);
                }}
                className="w-4 h-4 accent-studio-accent cursor-pointer"
              />
            </label>

            <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
              <label className="flex flex-col gap-1">
                <span className="text-[10px] uppercase tracking-wider text-studio-muted">
                  {t(language, "settingsMirrorSource")}
                </span>
                <select
                  value={mirrorConfig.source_device_id ?? ""}
                  onChange={async (e) => {
                    const st = await onSaveMirrorConfig({
                      ...mirrorConfig,
                      source_device_id: e.target.value || null,
                    });
                    setMirrorStatus(st);
                  }}
                  className="bg-studio-strip border border-studio-border rounded-sm px-2 py-1 text-[11px] text-studio-text"
                >
                  <option value="">—</option>
                  {outputs.map((d) => (
                    <option key={d.id} value={d.id}>
                      {getDeviceDisplayName(d, localAliases)}
                    </option>
                  ))}
                </select>
              </label>

              <label className="flex flex-col gap-1">
                <span className="text-[10px] uppercase tracking-wider text-studio-muted">
                  {t(language, "settingsMirrorTarget")}
                </span>
                <select
                  value={mirrorConfig.target_device_id ?? ""}
                  onChange={async (e) => {
                    const st = await onSaveMirrorConfig({
                      ...mirrorConfig,
                      target_device_id: e.target.value || null,
                    });
                    setMirrorStatus(st);
                  }}
                  className="bg-studio-strip border border-studio-border rounded-sm px-2 py-1 text-[11px] text-studio-text"
                >
                  <option value="">—</option>
                  {outputs.map((d) => (
                    <option key={d.id} value={d.id}>
                      {getDeviceDisplayName(d, localAliases)}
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
                value={Math.round((mirrorConfig.gain ?? 1) * 100)}
                min={0}
                max={100}
                step={1}
                resetValue={100}
                ariaLabel="Mirror Volume"
                onChange={async (v) => {
                  const st = await onSaveMirrorConfig({
                    ...mirrorConfig,
                    gain: v / 100,
                  });
                  setMirrorStatus(st);
                }}
                className="flex-1"
              />
              <span className="w-10 text-right mono-num font-semibold text-studio-accent">
                {Math.round((mirrorConfig.gain ?? 1) * 100)}%
              </span>
            </div>

            {mirrorStatus?.error && (
              <div className="text-[11px] mono-num text-studio-danger">{mirrorStatus.error}</div>
            )}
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
              {sidetoneStatus?.active && (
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
                checked={sidetoneConfig.enabled}
                onChange={async (e) => {
                  const st = await onSaveSidetoneConfig({
                    ...sidetoneConfig,
                    enabled: e.target.checked,
                  });
                  setSidetoneStatus(st);
                }}
                className="w-4 h-4 accent-studio-accent cursor-pointer"
              />
            </label>

            <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
              <label className="flex flex-col gap-1">
                <span className="text-[10px] uppercase tracking-wider text-studio-muted">
                  {t(language, "settingsSidetoneInput")}
                </span>
                <select
                  value={sidetoneConfig.input_device_id ?? ""}
                  onChange={async (e) => {
                    const st = await onSaveSidetoneConfig({
                      ...sidetoneConfig,
                      input_device_id: e.target.value || null,
                    });
                    setSidetoneStatus(st);
                  }}
                  className="bg-studio-strip border border-studio-border rounded-sm px-2 py-1 text-[11px] text-studio-text"
                >
                  <option value="">{t(language, "duckDefaultMic")}</option>
                  {inputs.map((d) => (
                    <option key={d.id} value={d.id}>
                      {getDeviceDisplayName(d, localAliases)}
                    </option>
                  ))}
                </select>
              </label>

              <label className="flex flex-col gap-1">
                <span className="text-[10px] uppercase tracking-wider text-studio-muted">
                  {t(language, "settingsSidetoneOutput")}
                </span>
                <select
                  value={sidetoneConfig.output_device_id ?? ""}
                  onChange={async (e) => {
                    const st = await onSaveSidetoneConfig({
                      ...sidetoneConfig,
                      output_device_id: e.target.value || null,
                    });
                    setSidetoneStatus(st);
                  }}
                  className="bg-studio-strip border border-studio-border rounded-sm px-2 py-1 text-[11px] text-studio-text"
                >
                  <option value="">{t(language, "busDefault")}</option>
                  {outputs.map((d) => (
                    <option key={d.id} value={d.id}>
                      {getDeviceDisplayName(d, localAliases)}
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
                  value={Math.round((sidetoneConfig.gain ?? 0.7) * 100)}
                  min={10}
                  max={150}
                  step={5}
                  resetValue={70}
                  ariaLabel="Sidetone Gain"
                  onChange={async (v) => {
                    const st = await onSaveSidetoneConfig({
                      ...sidetoneConfig,
                      gain: v / 100,
                    });
                    setSidetoneStatus(st);
                  }}
                  className="flex-1"
                />
                <span className="w-10 text-right mono-num font-semibold text-studio-accent">
                  {Math.round((sidetoneConfig.gain ?? 0.7) * 100)}%
                </span>
              </div>

              <div className="flex items-center gap-2">
                <span className="text-[11px] text-studio-muted shrink-0">
                  {t(language, "settingsSidetoneGate")}
                </span>
                <HorizontalStudioFader
                  value={Math.round((sidetoneConfig.gate_threshold ?? 0.04) * 100)}
                  min={0}
                  max={25}
                  step={1}
                  resetValue={4}
                  ariaLabel="Sidetone Noise Gate"
                  onChange={async (v) => {
                    const st = await onSaveSidetoneConfig({
                      ...sidetoneConfig,
                      gate_threshold: v / 100,
                    });
                    setSidetoneStatus(st);
                  }}
                  className="flex-1"
                />
                <span className="w-10 text-right mono-num font-semibold text-studio-warn">
                  {Math.round((sidetoneConfig.gate_threshold ?? 0.04) * 100)}%
                </span>
              </div>
            </div>

            {sidetoneStatus?.error && (
              <div className="text-[11px] mono-num text-studio-danger">{sidetoneStatus.error}</div>
            )}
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
                  void onSaveHudConfig({ ...hudConfig, enabled: e.target.checked })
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
                  void onSaveHudConfig({ ...hudConfig, click_through: e.target.checked })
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
                onChange={(v) => void onSaveHudConfig({ ...hudConfig, opacity: v / 100 })}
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
              {eqApoStatus && (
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
            {!eqApoStatus ? (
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
