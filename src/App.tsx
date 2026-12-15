import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type {
  AppConfig,
  AppLanguage,
  AudioMirrorConfig,
  AudioMirrorStatus,
  AudioProfile,
  AudioSnapshot,
  AutoSceneConfig,
  DeviceFlow,
  DoctorReport,
  UpdateInfo,
  DuckingConfig,
  EqApoActionResult,
  EqApoStatus,
  EqBandConfig,
  HoldDuckShortcut,
  HotkeyBinding,
  HudConfig,
  MeterFrame,
  MidiConfig,
  PeakGuardConfig,
  RemoteServerConfig,
  RemoteStatus,
  ScheduleConfig,
  SidetoneConfig,
  SidetoneStatus,
  ToggleDevicesConfig,
} from "./types/audio";
import { meterStore } from "./lib/meterStore";
import { playMicCue } from "./lib/audioCue";
import { normalizeLang, t } from "./lib/i18n";
import { TopMasterBar } from "./components/TopMasterBar";
import { MixerGrid } from "./components/MixerGrid";
import { StudioDock } from "./components/StudioDock";
import { SettingsModal } from "./components/SettingsModal";
import { CommandPaletteModal } from "./components/CommandPaletteModal";
import {
  EAR_GUARD_CEILING,
  OnboardingModal,
  isKnobBinding,
  knobBindings,
  type OnboardingResult,
} from "./components/OnboardingModal";
import { OsdOverlay } from "./components/OsdOverlay";
import { TrayFlyout } from "./components/TrayFlyout";
import { SceneShareModal, type SceneShareTab } from "./components/SceneShareModal";
import { AudioDoctorPanel, doctorText } from "./components/AudioDoctorPanel";
import { HelpPanel } from "./components/HelpPanel";
import { UpdateBanner } from "./components/Updates";
import { DOCK_TAB_ARTICLE, type DockTab, type HelpTarget } from "./lib/helpGuide";
import { MiniHud } from "./components/MiniHud";

type UndoEntry =
  | { kind: "app_volume"; appKey: string; value: number }
  | { kind: "app_mute"; appKey: string; value: boolean }
  | { kind: "app_balance"; appKey: string; value: number }
  | { kind: "master_volume"; value: number }
  | { kind: "master_mute"; value: boolean };

const VIEW_MODE_KEY = "flowmix.viewMode";
/** Problem keys Audio Doctor already announced with the banner; the badge still counts them. */
const DOCTOR_SEEN_KEY = "flowmix.doctor.seen";

function readDoctorSeen(): string[] {
  try {
    const raw = JSON.parse(localStorage.getItem(DOCTOR_SEEN_KEY) ?? "[]");
    return Array.isArray(raw) ? raw.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return [];
  }
}

function MainMixerApp() {
  const [snapshot, setSnapshot] = useState<AudioSnapshot | null>(null);
  const [config, setConfig] = useState<AppConfig | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [noticeMsg, setNoticeMsg] = useState<string | null>(null);
  const initErrorRef = useRef(false);
  const [outputFilter, setOutputFilter] = useState<"all" | "default">("all");
  const [searchQuery, setSearchQuery] = useState("");
  const [compactMode, setCompactMode] = useState(false);
  const [showBuses, setShowBuses] = useState(true);
  // null until the config is known: new installs start in Simple view, existing users keep Studio.
  const [simpleMode, setSimpleMode] = useState<boolean | null>(() => {
    const saved = localStorage.getItem(VIEW_MODE_KEY);
    return saved === "simple" ? true : saved === "studio" ? false : null;
  });
  const toggleSimpleMode = () =>
    setSimpleMode((prev) => {
      const next = !prev;
      localStorage.setItem(VIEW_MODE_KEY, next ? "simple" : "studio");
      return next;
    });
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [share, setShare] = useState<{ tab: SceneShareTab; text: string | null } | null>(null);
  const openShare = (tab: SceneShareTab, text: string | null = null) => setShare({ tab, text });
  const [wizardOpen, setWizardOpen] = useState(false);
  const [doctorOpen, setDoctorOpen] = useState(false);
  const [doctorReport, setDoctorReport] = useState<DoctorReport | null>(null);
  const [doctorSeen, setDoctorSeen] = useState<string[]>(readDoctorSeen);
  // Help panel: null = closed; `article` is the one to open on (null = the first).
  const [help, setHelp] = useState<{ article: string | null } | null>(null);
  const [dockFocus, setDockFocus] = useState<{ tab: DockTab; seq: number } | null>(null);
  // A newer release found on GitHub; "Later" hides it until the next check finds it again.
  const [updateInfo, setUpdateInfo] = useState<UpdateInfo | null>(null);
  const [eqApoStatus, setEqApoStatus] = useState<EqApoStatus | null>(null);
  const [undoDepth, setUndoDepth] = useState(0);
  const prevMicMutedRef = useRef<boolean | null>(null);
  const snapshotRef = useRef<AudioSnapshot | null>(null);
  const undoStackRef = useRef<UndoEntry[]>([]);
  const lastUndoBurstRef = useRef<{ sig: string; at: number } | null>(null);

  useEffect(() => {
    snapshotRef.current = snapshot;
  }, [snapshot]);

  const recordUndo = useCallback((sig: string, entry: UndoEntry, coalesce = true) => {
    const now = performance.now();
    if (
      coalesce &&
      lastUndoBurstRef.current &&
      lastUndoBurstRef.current.sig === sig &&
      now - lastUndoBurstRef.current.at < 750
    ) {
      lastUndoBurstRef.current.at = now;
      return;
    }
    lastUndoBurstRef.current = { sig, at: now };
    const next = [...undoStackRef.current.slice(-23), entry];
    undoStackRef.current = next;
    setUndoDepth(next.length);
  }, []);

  const loadInitial = useCallback(async (attempt = 0) => {
    try {
      const [snap, cfg] = await Promise.all([
        invoke<AudioSnapshot>("get_audio_snapshot"),
        invoke<AppConfig>("get_app_config"),
      ]);
      prevMicMutedRef.current = snap.default_input_muted;
      setSnapshot(snap);
      setConfig(cfg);
      if (cfg.onboarding_completed === false) {
        setWizardOpen(true);
      }
      setErrorMsg(null);
      initErrorRef.current = false;
      invoke<string | null>("take_config_notice")
        .then((notice) => {
          if (notice) setNoticeMsg(notice);
        })
        .catch(() => {});
    } catch (err) {
      if (attempt < 5) {
        window.setTimeout(() => {
          void loadInitial(attempt + 1);
        }, 120);
      } else {
        initErrorRef.current = true;
        setErrorMsg(String(err));
      }
    }
  }, []);

  useEffect(() => {
    void loadInitial(0);

    const unlistenMeters = listen<MeterFrame>("audio://meters", (e) => {
      meterStore.update(e.payload);
    });
    const unlistenSessions = listen<AudioSnapshot>("audio://sessions", (e) => {
      if (prevMicMutedRef.current === null) {
        prevMicMutedRef.current = e.payload.default_input_muted;
      }
      setSnapshot(e.payload);
      // Only auto-clear the "backend not ready" startup error; real action errors stay until dismissed.
      if (initErrorRef.current) {
        initErrorRef.current = false;
        setErrorMsg(null);
      }
    });
    const unlistenConfig = listen<AppConfig>("config://updated", (e) => {
      setConfig(e.payload);
    });
    const unlistenDoctor = listen<DoctorReport>("doctor://findings", (e) => {
      setDoctorReport(e.payload);
    });
    const unlistenDoctorOpen = listen("doctor://open", () => setDoctorOpen(true));
    const unlistenUpdate = listen<UpdateInfo>("update://available", (e) => setUpdateInfo(e.payload));
    void invoke<DoctorReport>("run_audio_doctor")
      .then(setDoctorReport)
      .catch(() => {});
    const unlistenMic = listen<boolean>("audio://mic-mute", (e) => {
      if (prevMicMutedRef.current !== null && prevMicMutedRef.current !== e.payload) {
        playMicCue(e.payload);
      }
      prevMicMutedRef.current = e.payload;
      setSnapshot((prev) =>
        prev ? { ...prev, default_input_muted: e.payload } : prev
      );
    });

    return () => {
      void unlistenUpdate.then((u) => u());
      void unlistenMeters.then((u) => u());
      void unlistenSessions.then((u) => u());
      void unlistenConfig.then((u) => u());
      void unlistenDoctor.then((u) => u());
      void unlistenDoctorOpen.then((u) => u());
      void unlistenMic.then((u) => u());
    };
  }, [loadInitial]);

  // First run decides the view once: fresh installs get Simple, existing setups keep Studio.
  useEffect(() => {
    if (simpleMode !== null || !config) return;
    const simple = config.onboarding_completed === false;
    localStorage.setItem(VIEW_MODE_KEY, simple ? "simple" : "studio");
    setSimpleMode(simple);
  }, [config, simpleMode]);

  // A .flowmix file opened from Explorer (at launch or while running) lands in the import tab.
  useEffect(() => {
    const takeIncoming = () => {
      void invoke<string | null>("take_incoming_scene")
        .then((text) => {
          if (text) setShare({ tab: "import", text });
        })
        .catch(() => {});
    };
    takeIncoming();
    const unlisten = listen("scene://incoming", takeIncoming);
    return () => {
      void unlisten.then((u) => u());
    };
  }, []);

  const handleSelectDevice = async (deviceId: string, flow: DeviceFlow) => {
    if (!deviceId) return;
    try {
      const snap = await invoke<AudioSnapshot>("set_default_device", { deviceId, flow });
      setSnapshot(snap);
    } catch (err) {
      setErrorMsg(String(err));
    }
  };

  const handleRouteAppOutput = async (appKey: string, deviceId: string | null) => {
    try {
      const snap = await invoke<AudioSnapshot>("set_app_output_device", { appKey, deviceId });
      setSnapshot(snap);
    } catch (err) {
      setErrorMsg(String(err));
    }
  };

  const applyMasterVolumeDirect = (volume: number) => {
    setSnapshot((prev) => (prev ? { ...prev, master_volume: volume } : prev));
    void invoke("set_master_volume", { volume });
  };

  const handleMasterVolume = (volume: number) => {
    if (snapshotRef.current) {
      recordUndo("master_vol", {
        kind: "master_volume",
        value: snapshotRef.current.master_volume,
      });
    }
    applyMasterVolumeDirect(volume);
  };

  const applyMasterMuteDirect = (muted: boolean) => {
    setSnapshot((prev) => (prev ? { ...prev, master_muted: muted } : prev));
    void invoke("set_master_mute", { muted });
  };

  const handleMasterMute = (muted: boolean) => {
    if (snapshotRef.current) {
      recordUndo(
        `master_mute:${Date.now()}`,
        { kind: "master_mute", value: snapshotRef.current.master_muted },
        false
      );
    }
    applyMasterMuteDirect(muted);
  };

  const handleToggleOutputPair = async () => {
    try {
      const snap = await invoke<AudioSnapshot>("toggle_output_pair_now");
      setSnapshot(snap);
    } catch (err) {
      setErrorMsg(String(err));
    }
  };

  const handleSetSleepFade = async (delaySeconds: number | null) => {
    try {
      const snap = await invoke<AudioSnapshot>("set_sleep_fade", { delaySeconds });
      setSnapshot(snap);
    } catch (err) {
      setErrorMsg(String(err));
    }
  };

  const handleInputMute = async (muted: boolean) => {
    setSnapshot((prev) => (prev ? { ...prev, default_input_muted: muted } : prev));
    try {
      const snap = await invoke<AudioSnapshot>("set_input_mute", { muted });
      setSnapshot(snap);
    } catch (err) {
      setErrorMsg(String(err));
    }
  };

  const applyAppVolumeDirect = (appKey: string, volume: number) => {
    setSnapshot((prev) =>
      prev
        ? {
            ...prev,
            groups: prev.groups.map((g) =>
              g.app_key === appKey
                ? {
                    ...g,
                    volume,
                    sessions: g.sessions.map((s) => ({ ...s, volume })),
                  }
                : g
            ),
          }
        : prev
    );
    void invoke("set_app_volume", { appKey, volume });
  };

  const handleAppVolume = (appKey: string, volume: number) => {
    const prevGrp = snapshotRef.current?.groups.find((g) => g.app_key === appKey);
    if (prevGrp) {
      recordUndo(`app_vol:${appKey}`, {
        kind: "app_volume",
        appKey,
        value: prevGrp.volume,
      });
    }
    applyAppVolumeDirect(appKey, volume);
  };

  const applyAppBalanceDirect = (appKey: string, balance: number) => {
    setSnapshot((prev) =>
      prev
        ? {
            ...prev,
            groups: prev.groups.map((g) =>
              g.app_key === appKey ? { ...g, balance } : g
            ),
          }
        : prev
    );
    void invoke("set_app_balance", { appKey, balance });
  };

  const handleAppBalance = (appKey: string, balance: number) => {
    const prevGrp = snapshotRef.current?.groups.find((g) => g.app_key === appKey);
    if (prevGrp) {
      recordUndo(`app_bal:${appKey}`, {
        kind: "app_balance",
        appKey,
        value: prevGrp.balance ?? 0,
      });
    }
    applyAppBalanceDirect(appKey, balance);
  };

  const handleSessionVolume = (sessionId: string, volume: number) => {
    setSnapshot((prev) =>
      prev
        ? {
            ...prev,
            groups: prev.groups.map((g) => ({
              ...g,
              sessions: g.sessions.map((s) =>
                s.session_id === sessionId ? { ...s, volume } : s
              ),
            })),
          }
        : prev
    );
    void invoke("set_session_volume", { sessionId, volume });
  };

  const applyAppMuteDirect = (appKey: string, muted: boolean) => {
    setSnapshot((prev) =>
      prev
        ? {
            ...prev,
            groups: prev.groups.map((g) =>
              g.app_key === appKey
                ? {
                    ...g,
                    is_muted: muted,
                    sessions: g.sessions.map((s) => ({ ...s, muted })),
                  }
                : g
            ),
          }
        : prev
    );
    void invoke("set_app_mute", { appKey, muted });
  };

  const handleAppMute = (appKey: string, muted: boolean) => {
    const prevGrp = snapshotRef.current?.groups.find((g) => g.app_key === appKey);
    if (prevGrp) {
      recordUndo(
        `app_mute:${appKey}:${Date.now()}`,
        { kind: "app_mute", appKey, value: prevGrp.is_muted },
        false
      );
    }
    applyAppMuteDirect(appKey, muted);
  };

  const handleUndo = useCallback(() => {
    const stack = undoStackRef.current;
    if (stack.length === 0) return;
    const item = stack[stack.length - 1];
    undoStackRef.current = stack.slice(0, -1);
    setUndoDepth(undoStackRef.current.length);
    lastUndoBurstRef.current = null;

    switch (item.kind) {
      case "app_volume":
        applyAppVolumeDirect(item.appKey, item.value);
        break;
      case "app_mute":
        applyAppMuteDirect(item.appKey, item.value);
        break;
      case "app_balance":
        applyAppBalanceDirect(item.appKey, item.value);
        break;
      case "master_volume":
        applyMasterVolumeDirect(item.value);
        break;
      case "master_mute":
        applyMasterMuteDirect(item.value);
        break;
    }
  }, []);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "F1") {
        e.preventDefault();
        setHelp((h) => (h ? null : { article: null }));
        return;
      }
      if ((e.ctrlKey || e.metaKey) && !e.shiftKey && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setPaletteOpen((o) => !o);
        return;
      }
      if ((e.ctrlKey || e.metaKey) && !e.shiftKey && e.key.toLowerCase() === "z") {
        const tag = (document.activeElement?.tagName ?? "").toUpperCase();
        if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
        e.preventDefault();
        handleUndo();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [handleUndo]);

  const eqInstalledRef = useRef<boolean>(false);
  useEffect(() => {
    eqInstalledRef.current = Boolean(eqApoStatus?.installed);
  }, [eqApoStatus?.installed]);

  const refreshEqApoStatus = useCallback(async (): Promise<EqApoStatus> => {
    const status = await invoke<EqApoStatus>("get_eq_apo_status");
    const newlyInstalled = !eqInstalledRef.current && status.installed && status.writable;
    setEqApoStatus(status);
    if (newlyInstalled && config?.eq_apo_enabled) {
      const aid = config.active_profile_id ?? snapshot?.active_profile_id;
      const prof = aid ? config.profiles.find((p) => p.id === aid) : undefined;
      if (prof?.eq_bands && prof.eq_bands.length > 0) {
        const [cfg, synced] = await invoke<[AppConfig, EqApoStatus]>("set_profile_eq_bands", {
          profileId: prof.id,
          eqBands: prof.eq_bands,
          eqAutoPreamp: prof.eq_auto_preamp ?? true,
        });
        setConfig(cfg);
        setEqApoStatus(synced);
        return synced;
      }
    }
    return status;
  }, [config?.eq_apo_enabled, config?.active_profile_id, config?.profiles, snapshot?.active_profile_id]);

  useEffect(() => {
    void refreshEqApoStatus().catch(() => undefined);
  }, [snapshot?.default_output_id, config?.eq_apo_enabled, refreshEqApoStatus]);

  useEffect(() => {
    const needsSetup =
      !eqApoStatus?.installed ||
      !eqApoStatus?.writable ||
      eqApoStatus?.active_device_apo_enabled === false;
    if (!needsSetup) return;
    const onFocus = () => {
      void refreshEqApoStatus().catch(() => undefined);
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [eqApoStatus?.installed, eqApoStatus?.writable, eqApoStatus?.active_device_apo_enabled, refreshEqApoStatus]);

  const handleSessionMute = (sessionId: string, muted: boolean) => {
    setSnapshot((prev) =>
      prev
        ? {
            ...prev,
            groups: prev.groups.map((g) => ({
              ...g,
              sessions: g.sessions.map((s) =>
                s.session_id === sessionId ? { ...s, muted } : s
              ),
            })),
          }
        : prev
    );
    void invoke("set_session_mute", { sessionId, muted });
  };

  const handleAppSolo = async (appKey: string, solo: boolean) => {
    const snap = await invoke<AudioSnapshot>("set_app_solo", { appKey, solo });
    setSnapshot(snap);
  };

  const handleTogglePin = async (appKey: string, pinned: boolean) => {
    const snap = await invoke<AudioSnapshot>("toggle_pin_app", { appKey, pinned });
    setSnapshot(snap);
  };

  const handleBusVolume = (deviceId: string, flow: DeviceFlow, volume: number) => {
    setSnapshot((prev) => {
      if (!prev) return prev;
      const updateList = (list: typeof prev.outputs) =>
        list.map((d) => (d.id === deviceId ? { ...d, volume } : d));
      return {
        ...prev,
        master_volume:
          flow === "render" && prev.default_output_id === deviceId ? volume : prev.master_volume,
        outputs: flow === "render" ? updateList(prev.outputs) : prev.outputs,
        inputs: flow === "capture" ? updateList(prev.inputs) : prev.inputs,
      };
    });
    void invoke("set_device_volume", { deviceId, flow, volume });
  };

  const handleBusMute = async (deviceId: string, flow: DeviceFlow, muted: boolean) => {
    const snap = await invoke<AudioSnapshot>("set_device_mute", { deviceId, flow, muted });
    setSnapshot(snap);
  };

  const handleUnmuteAllApps = async () => {
    const snap = await invoke<AudioSnapshot>("unmute_all_apps");
    setSnapshot(snap);
  };

  const handleToggleLock = async (appKey: string, locked: boolean) => {
    const [snap, cfg] = await invoke<[AudioSnapshot, AppConfig]>("toggle_lock_app", {
      appKey,
      locked,
    });
    setSnapshot(snap);
    setConfig(cfg);
  };

  const handleToggleHideSystem = async (hide: boolean) => {
    const [snap, cfg] = await invoke<[AudioSnapshot, AppConfig]>("set_hide_system_apps", {
      hide,
    });
    setSnapshot(snap);
    setConfig(cfg);
  };

  const handleHideApp = async (appKey: string, appName: string) => {
    const [snap, cfg] = await invoke<[AudioSnapshot, AppConfig]>("hide_app", {
      appKey,
      displayName: appName,
    });
    setSnapshot(snap);
    setConfig(cfg);
  };

  const handleUnhideApp = async (appKey: string) => {
    const [snap, cfg] = await invoke<[AudioSnapshot, AppConfig]>("unhide_app", {
      appKey,
    });
    setSnapshot(snap);
    setConfig(cfg);
  };

  const handleUnhideAll = async () => {
    const list = config?.hidden_apps ?? [];
    for (const item of list) {
      const [snap, cfg] = await invoke<[AudioSnapshot, AppConfig]>("unhide_app", {
        appKey: item.app_key,
      });
      setSnapshot(snap);
      setConfig(cfg);
    }
  };

  const handleReorderChannels = async (order: string[]) => {
    const [snap, cfg] = await invoke<[AudioSnapshot, AppConfig]>("set_channel_order", {
      order,
    });
    setSnapshot(snap);
    setConfig(cfg);
  };

  const handleToggleDcaGroup = async (appKey: string, group: string | null) => {
    const [snap, cfg] = await invoke<[AudioSnapshot, AppConfig]>("set_app_dca_group", {
      appKey,
      group,
    });
    setSnapshot(snap);
    setConfig(cfg);
  };

  const handleTogglePeakGuard = async (appKey: string, guarded: boolean) => {
    const [snap, cfg] = await invoke<[AudioSnapshot, AppConfig]>("toggle_peak_guard_app", {
      appKey,
      guarded,
    });
    setSnapshot(snap);
    setConfig(cfg);
  };

  const handleSavePeakGuard = async (peakGuard: PeakGuardConfig) => {
    setConfig((prev) => (prev ? { ...prev, peak_guard: peakGuard } : prev));
    const [snap, cfg] = await invoke<[AudioSnapshot, AppConfig]>("set_peak_guard_config", {
      peakGuard,
    });
    setSnapshot(snap);
    setConfig(cfg);
  };

  const handleSaveRemoteConfig = async (remote: RemoteServerConfig) => {
    setConfig((prev) => (prev ? { ...prev, remote } : prev));
    const [cfg, status] = await invoke<[AppConfig, RemoteStatus]>("set_remote_config", {
      remote,
    });
    setConfig(cfg);
    return status;
  };

  const handleSetCheckUpdates = async (enabled: boolean) => {
    setConfig((prev) => (prev ? { ...prev, check_updates: enabled } : prev));
    const cfg = await invoke<AppConfig>("set_check_updates", { enabled });
    setConfig(cfg);
  };

  const handleSaveAutoRestore = async (enabled: boolean) => {
    setConfig((prev) => (prev ? { ...prev, auto_restore_output: enabled } : prev));
    const cfg = await invoke<AppConfig>("set_auto_restore_output", { enabled });
    setConfig(cfg);
  };

  const handleSaveMirrorConfig = async (mirror: AudioMirrorConfig) => {
    setConfig((prev) => (prev ? { ...prev, mirror } : prev));
    const [cfg, status] = await invoke<[AppConfig, AudioMirrorStatus]>("set_mirror_config", {
      mirror,
    });
    setConfig(cfg);
    return status;
  };

  const handleSaveSidetoneConfig = async (sidetone: SidetoneConfig) => {
    setConfig((prev) => (prev ? { ...prev, sidetone } : prev));
    const [cfg, status] = await invoke<[AppConfig, SidetoneStatus]>("set_sidetone_config", {
      sidetone,
    });
    setConfig(cfg);
    return status;
  };

  const handleSaveHudConfig = async (hud: HudConfig) => {
    setConfig((prev) => (prev ? { ...prev, hud } : prev));
    const cfg = await invoke<AppConfig>("set_hud_config", { hud });
    setConfig(cfg);
  };

  const handleToggleHud = async () => {
    try {
      const cfg = await invoke<AppConfig>("toggle_hud_window");
      setConfig(cfg);
    } catch (err) {
      setErrorMsg(String(err));
    }
  };

  const handleSetEqApoEnabled = async (enabled: boolean) => {
    setConfig((prev) => (prev ? { ...prev, eq_apo_enabled: enabled } : prev));
    const [cfg, status] = await invoke<[AppConfig, EqApoStatus]>("set_eq_apo_enabled", {
      enabled,
    });
    setConfig(cfg);
    setEqApoStatus(status);
    return status;
  };

  const handleSetProfileEqPreset = async (profileId: string, preset: string | null) => {
    const [cfg, status] = await invoke<[AppConfig, EqApoStatus]>("set_profile_eq_preset", {
      profileId,
      preset,
    });
    setConfig(cfg);
    setEqApoStatus(status);
    return status;
  };

  const handleSaveProfileEqBands = async (
    profileId: string,
    eqBands: EqBandConfig[],
    eqAutoPreamp: boolean
  ) => {
    setConfig((prev) =>
      prev
        ? {
            ...prev,
            profiles: prev.profiles.map((p) =>
              p.id === profileId
                ? { ...p, eq_bands: eqBands, eq_auto_preamp: eqAutoPreamp }
                : p
            ),
          }
        : prev
    );
    const [cfg, status] = await invoke<[AppConfig, EqApoStatus]>("set_profile_eq_bands", {
      profileId,
      eqBands,
      eqAutoPreamp,
    });
    setConfig(cfg);
    setEqApoStatus(status);
  };

  const handleInstallEqApo = useCallback(async () => {
    return invoke<EqApoActionResult>("install_eq_apo");
  }, []);

  const handleOpenEqApoConfigurator = useCallback(async () => {
    return invoke<EqApoActionResult>("open_eq_apo_configurator");
  }, []);

  const handleSaveSafeNewAppCeiling = async (ceiling: number | null) => {
    setConfig((prev) => (prev ? { ...prev, safe_new_app_ceiling: ceiling } : prev));
    const cfg = await invoke<AppConfig>("set_safe_new_app_ceiling", { ceiling });
    setConfig(cfg);
  };

  const exportActiveScene = async (): Promise<string> => {
    const activeId = config?.active_profile_id ?? snapshot?.active_profile_id;
    if (!activeId) throw new Error("No active scene");
    return invoke<string>("export_single_profile", { profileId: activeId });
  };

  /** Errors propagate so the share dialog can show them next to the import button. */
  const handleImportSingleProfile = async (rawJson: string) => {
    const [created, cfg] = await invoke<[AudioProfile, AppConfig]>("import_single_profile", {
      rawJson,
    });
    setConfig(cfg);
    const [snap, nextCfg] = await invoke<[AudioSnapshot, AppConfig]>("apply_profile", {
      profileId: created.id,
    });
    setSnapshot(snap);
    setConfig(nextCfg);
  };

  const handleHoldDuckSave = async (holdDuck: HoldDuckShortcut) => {
    setConfig((prev) => (prev ? { ...prev, hold_duck: holdDuck } : prev));
    const cfg = await invoke<AppConfig>("set_hold_duck", { holdDuck });
    setConfig(cfg);
  };

  const handleManualHoldDuck = (hold: boolean) => {
    void invoke("set_manual_duck_hold", { hold });
  };

  const handleScheduleSave = async (schedule: ScheduleConfig) => {
    setConfig((prev) => (prev ? { ...prev, schedule } : prev));
    const cfg = await invoke<AppConfig>("set_schedule_config", { schedule });
    setConfig(cfg);
  };

  const handleSkipOnboarding = async () => {
    setWizardOpen(false);
    const cfg = await invoke<AppConfig>("complete_onboarding", { completed: true });
    setConfig(cfg);
  };

  const handleCompleteOnboarding = async (result: OnboardingResult) => {
    setWizardOpen(false);
    const base = config;
    const errors: string[] = [];
    // Each choice is applied on its own: one failure must not drop the rest.
    const attempt = async (step: () => Promise<unknown>) => {
      try {
        await step();
      } catch (err) {
        errors.push(String(err));
      }
    };

    if (result.toggleDevices) {
      const devices = result.toggleDevices;
      await attempt(() => invoke<AppConfig>("set_toggle_devices", { devices }));
    }
    await attempt(() => invoke<AppConfig>("set_ducking_config", { config: result.ducking }));

    if (result.earGuard.enabled) {
      const ceiling = base?.safe_new_app_ceiling ?? EAR_GUARD_CEILING;
      await attempt(() => invoke<AppConfig>("set_safe_new_app_ceiling", { ceiling }));
      const current = base?.peak_guard;
      const appKeys = Array.from(new Set([...(current?.app_keys ?? []), ...result.earGuard.appKeys]));
      await attempt(() =>
        invoke("set_peak_guard_config", {
          peakGuard: { enabled: true, ceiling: current?.ceiling ?? 0.82, app_keys: appKeys },
        })
      );
    } else if (base?.safe_new_app_ceiling != null) {
      await attempt(() => invoke<AppConfig>("set_safe_new_app_ceiling", { ceiling: null }));
    }

    const existingHotkeys = base?.hotkeys ?? [];
    const hasKnob = existingHotkeys.some(isKnobBinding);
    if (result.knobHotkeys && !hasKnob) {
      const taken = (vk: number, modifiers: number) =>
        existingHotkeys.some((b) => b.vk === vk && b.modifiers === modifiers);
      const additions = knobBindings().filter((b) => !taken(b.vk, b.modifiers));
      if (additions.length > 0) {
        const bindings = [...existingHotkeys, ...additions];
        await attempt(() => invoke<AppConfig>("set_hotkeys", { bindings }));
      }
    } else if (!result.knobHotkeys && hasKnob) {
      const bindings = existingHotkeys.filter((b) => !isKnobBinding(b));
      await attempt(() => invoke<AppConfig>("set_hotkeys", { bindings }));
    }

    await attempt(async () => {
      const cfg = await invoke<AppConfig>("complete_onboarding", { completed: true });
      setConfig(cfg);
    });
    await attempt(async () => setSnapshot(await invoke<AudioSnapshot>("get_audio_snapshot")));
    if (errors.length > 0) setErrorMsg(errors.join("; "));
  };

  const handleApplyProfile = async (profileId: string) => {
    const [snap, cfg] = await invoke<[AudioSnapshot, AppConfig]>("apply_profile", {
      profileId,
    });
    setSnapshot(snap);
    setConfig(cfg);
  };

  const handleCreateProfile = async (name: string) => {
    const cfg = await invoke<AppConfig>("create_profile", { name });
    setConfig(cfg);
    const snap = await invoke<AudioSnapshot>("get_audio_snapshot");
    setSnapshot(snap);
  };

  const handleSaveActiveProfile = async () => {
    const cfg = await invoke<AppConfig>("save_active_profile");
    setConfig(cfg);
  };

  const handleDeleteProfile = async (profileId: string) => {
    const cfg = await invoke<AppConfig>("delete_profile", { profileId });
    setConfig(cfg);
  };

  const handleDuckingChange = async (next: DuckingConfig) => {
    setConfig((prev) => (prev ? { ...prev, ducking: next } : prev));
    const cfg = await invoke<AppConfig>("set_ducking_config", { config: next });
    setConfig(cfg);
  };

  const handleHotkeysSave = async (bindings: HotkeyBinding[]) => {
    const cfg = await invoke<AppConfig>("set_hotkeys", { bindings });
    setConfig(cfg);
  };

  const handleToggleDevicesSave = async (devices: ToggleDevicesConfig) => {
    const cfg = await invoke<AppConfig>("set_toggle_devices", { devices });
    setConfig(cfg);
  };

  const handleAutoScenesSave = async (autoScenes: AutoSceneConfig) => {
    setConfig((prev) => (prev ? { ...prev, auto_scenes: autoScenes } : prev));
    const cfg = await invoke<AppConfig>("set_auto_scenes", { autoScenes });
    setConfig(cfg);
  };

  const handleMidiSave = async (midi: MidiConfig) => {
    setConfig((prev) => (prev ? { ...prev, midi } : prev));
    const cfg = await invoke<AppConfig>("set_midi_config", { midi });
    setConfig(cfg);
  };

  const handleSavePreferences = async (
    language: AppLanguage,
    startMinimized: boolean,
    deviceAliases: Record<string, string>
  ) => {
    setConfig((prev) =>
      prev
        ? {
            ...prev,
            language,
            start_minimized: startMinimized,
            device_aliases: deviceAliases,
          }
        : prev
    );
    const cfg = await invoke<AppConfig>("set_preferences", {
      language,
      startMinimized,
      deviceAliases,
    });
    setConfig(cfg);
  };

  const handleToggleCompact = async () => {
    const nextCompact = !compactMode;
    const allGroups = snapshot?.groups ?? [];
    const visibleCount =
      outputFilter === "default"
        ? allGroups.filter((g) => g.is_default_device || !g.is_active).length
        : allGroups.length;
    setCompactMode(nextCompact);
    try {
      await invoke("set_compact_mode", {
        compact: nextCompact,
        channelCount: Math.max(1, visibleCount),
      });
    } catch (err) {
      setErrorMsg(String(err));
    }
  };

  const handleTestOsd = () => {
    void invoke("test_osd", {
      title: "FlowMix OSD Active",
      subtitle: `${Math.round((snapshot?.master_volume ?? 1) * 100)}%`,
      volume: snapshot?.master_volume ?? 1,
    });
  };

  const language = normalizeLang(config?.language);
  const deviceAliases = config?.device_aliases ?? {};
  const doctorProblemFindings = (doctorReport?.findings ?? []).filter((f) => f.severity === "problem");
  const doctorBannerFinding = doctorProblemFindings.find((f) => !doctorSeen.includes(f.key)) ?? null;
  const markDoctorSeen = () => {
    const next = Array.from(new Set([...doctorSeen, ...doctorProblemFindings.map((f) => f.key)])).slice(-50);
    localStorage.setItem(DOCTOR_SEEN_KEY, JSON.stringify(next));
    setDoctorSeen(next);
  };
  const openDoctor = () => {
    markDoctorSeen();
    setDoctorOpen(true);
  };
  /** The guide's "Show me": close help and bring up the part of the window the article is about. */
  const handleHelpNavigate = (target: HelpTarget) => {
    setHelp(null);
    if (target === "settings") {
      setSettingsOpen(true);
    } else if (target === "doctor") {
      openDoctor();
    } else if (target === "share") {
      openShare("share");
    } else {
      const tab = target.slice("dock:".length) as DockTab;
      // Hotkeys, rules, MIDI and the matrix exist only in Studio view, and compact view hides the dock.
      if (simpleMode && tab !== "ducking" && tab !== "eq") toggleSimpleMode();
      if (compactMode) void handleToggleCompact();
      setDockFocus((prev) => ({ tab, seq: (prev?.seq ?? 0) + 1 }));
    }
  };
  const activeAutoRuleExe =
    config?.auto_scenes?.rules.find((r) => r.id === config?.auto_scenes?.active_rule_id)
      ?.exe_name ?? null;

  return (
    <div className="h-screen w-screen bg-studio-bg text-studio-text flex flex-col overflow-hidden">
      <TopMasterBar
        language={language}
        deviceAliases={deviceAliases}
        snapshot={snapshot}
        profiles={config?.profiles ?? []}
        activeProfileId={config?.active_profile_id ?? snapshot?.active_profile_id ?? null}
        activeAutoRuleExe={activeAutoRuleExe}
        remotePort={config?.remote?.enabled ? (config.remote.port || 7420) : null}
        hudEnabled={Boolean(config?.hud?.enabled)}
        compactMode={compactMode}
        canUndo={undoDepth > 0}
        onUndo={handleUndo}
        onSelectDevice={handleSelectDevice}
        onToggleOutputPair={() => void handleToggleOutputPair()}
        onSetSleepFade={(secs) => void handleSetSleepFade(secs)}
        onMasterVolume={handleMasterVolume}
        onMasterMute={handleMasterMute}
        onInputMute={handleInputMute}
        onApplyProfile={handleApplyProfile}
        onCreateProfile={handleCreateProfile}
        onSaveActiveProfile={handleSaveActiveProfile}
        onDeleteProfile={handleDeleteProfile}
        onOpenShare={() => openShare("share")}
        onToggleHud={() => void handleToggleHud()}
        onOpenCommandPalette={() => setPaletteOpen(true)}
        onOpenSettings={() => setSettingsOpen(true)}
        doctorProblems={doctorReport?.problems ?? 0}
        onOpenDoctor={openDoctor}
        onOpenHelp={() => setHelp({ article: null })}
      />

      {updateInfo && <UpdateBanner language={language} info={updateInfo} onDismiss={() => setUpdateInfo(null)} />}

      {doctorBannerFinding && !doctorOpen && (
        <div className="bg-studio-warn/15 border-b border-studio-warn px-3 py-1 text-[11px] text-studio-warn flex items-center justify-between gap-3">
          <span className="min-w-0 break-words">
            {t(language, "doctorBanner").replace("{title}", doctorText(language, doctorBannerFinding).title)}
          </span>
          <span className="flex items-center gap-3 shrink-0">
            <button type="button" onClick={openDoctor} className="font-semibold underline">
              {t(language, "doctorOpen")}
            </button>
            <button type="button" onClick={markDoctorSeen} className="underline">
              {language === "ru" ? "Скрыть" : "Dismiss"}
            </button>
          </span>
        </div>
      )}

      {noticeMsg && (
        <div className="bg-studio-warn/15 border-b border-studio-warn px-3 py-1 text-[11px] text-studio-warn flex items-center justify-between gap-3">
          <span className="min-w-0 break-words">{noticeMsg}</span>
          <button type="button" onClick={() => setNoticeMsg(null)} className="underline shrink-0">
            {language === "ru" ? "Скрыть" : "Dismiss"}
          </button>
        </div>
      )}

      {errorMsg && (
        <div className="bg-studio-danger/15 border-b border-studio-danger px-3 py-1 text-[11px] mono-num text-studio-danger flex items-center justify-between gap-3">
          <span className="min-w-0 break-words">{errorMsg}</span>
          <button type="button" onClick={() => setErrorMsg(null)} className="underline shrink-0">
            {language === "ru" ? "Скрыть" : "Dismiss"}
          </button>
        </div>
      )}

      <MixerGrid
        language={language}
        deviceAliases={deviceAliases}
        groups={snapshot?.groups ?? []}
        outputs={snapshot?.outputs ?? []}
        inputs={snapshot?.inputs ?? []}
        perAppRoutingSupported={snapshot?.per_app_routing_supported ?? false}
        outputFilter={outputFilter}
        searchQuery={searchQuery}
        compactMode={compactMode}
        simpleMode={simpleMode === true}
        showBuses={showBuses}
        hideSystemApps={config?.hide_system_apps ?? true}
        hiddenApps={config?.hidden_apps ?? []}
        duckingTargetKeys={config?.ducking?.target_app_keys ?? []}
        duckingTriggerKey={config?.ducking?.trigger_app_key ?? "__mic__"}
        onChangeOutputFilter={setOutputFilter}
        onChangeSearchQuery={setSearchQuery}
        onToggleCompact={handleToggleCompact}
        onToggleShowBuses={() => setShowBuses((b) => !b)}
        onToggleSimpleMode={toggleSimpleMode}
        onToggleHideSystem={handleToggleHideSystem}
        onUnhideApp={handleUnhideApp}
        onUnhideAll={handleUnhideAll}
        onUnmuteAllApps={handleUnmuteAllApps}
        onReorderChannels={handleReorderChannels}
        onAppVolume={handleAppVolume}
        onAppBalance={handleAppBalance}
        onSessionVolume={handleSessionVolume}
        onAppMute={handleAppMute}
        onSessionMute={handleSessionMute}
        onAppSolo={handleAppSolo}
        onTogglePin={handleTogglePin}
        onToggleLock={handleToggleLock}
        onToggleDcaGroup={handleToggleDcaGroup}
        onTogglePeakGuard={handleTogglePeakGuard}
        onHideApp={handleHideApp}
        onRouteAppOutput={handleRouteAppOutput}
        onSelectBusDefault={handleSelectDevice}
        onBusVolume={handleBusVolume}
        onBusMute={handleBusMute}
      />

      {config && (
        <StudioDock
          language={language}
          deviceAliases={deviceAliases}
          duckingConfig={config.ducking}
          holdDuck={config.hold_duck ?? { enabled: false, modifiers: 0, vk: 0, shortcut_label: "" }}
          duckingActive={snapshot?.ducking_active ?? false}
          hotkeys={config.hotkeys}
          toggleDevices={config.toggle_devices}
          autoScenes={config.auto_scenes ?? { enabled: true, rules: [], active_rule_id: null }}
          schedule={config.schedule ?? { enabled: true, rules: [] }}
          midiConfig={config.midi ?? { enabled: true, bindings: [] }}
          outputs={snapshot?.outputs ?? []}
          inputs={snapshot?.inputs ?? []}
          defaultOutputId={snapshot?.default_output_id ?? null}
          groups={snapshot?.groups ?? []}
          profiles={config.profiles}
          activeProfileId={config.active_profile_id ?? snapshot?.active_profile_id ?? null}
          eqApoEnabled={Boolean(config.eq_apo_enabled)}
          eqApoStatus={eqApoStatus}
          perAppRoutingSupported={snapshot?.per_app_routing_supported ?? false}
          mirrorConfig={config.mirror}
          sidetoneConfig={config.sidetone}
          compactMode={compactMode}
          simpleMode={simpleMode === true}
          onDuckingChange={handleDuckingChange}
          onHoldDuckSave={handleHoldDuckSave}
          onManualHoldDuck={handleManualHoldDuck}
          onHotkeysSave={handleHotkeysSave}
          onToggleDevicesSave={handleToggleDevicesSave}
          onAutoScenesSave={handleAutoScenesSave}
          onScheduleSave={handleScheduleSave}
          onMidiSave={handleMidiSave}
          onRouteAppOutput={handleRouteAppOutput}
          onSetEqApoEnabled={(en) => void handleSetEqApoEnabled(en)}
          onSaveProfileEqBands={(pid, bands, pre) => void handleSaveProfileEqBands(pid, bands, pre)}
          onRefreshEqApo={refreshEqApoStatus}
          onInstallEqApo={handleInstallEqApo}
          onOpenEqApoConfigurator={handleOpenEqApoConfigurator}
          onTestOsd={handleTestOsd}
          focusTab={dockFocus}
          onHelp={(tab) => setHelp({ article: DOCK_TAB_ARTICLE[tab] })}
        />
      )}

      <AudioDoctorPanel
        open={doctorOpen}
        language={language}
        report={doctorReport}
        onReport={setDoctorReport}
        onClose={() => setDoctorOpen(false)}
      />

      <HelpPanel
        open={help !== null}
        language={language}
        articleId={help?.article ?? null}
        onNavigate={handleHelpNavigate}
        onClose={() => setHelp(null)}
      />

      <SceneShareModal
        open={share !== null}
        language={language}
        initialTab={share?.tab ?? "share"}
        initialImportText={share?.text ?? null}
        activeSceneName={
          config?.profiles.find((p) => p.id === (config.active_profile_id ?? snapshot?.active_profile_id))?.name ??
          null
        }
        onExport={exportActiveScene}
        onImport={handleImportSingleProfile}
        onClose={() => setShare(null)}
      />

      <SettingsModal
        open={settingsOpen}
        language={language}
        startMinimized={Boolean(config?.start_minimized)}
        autoRestoreOutput={config?.auto_restore_output ?? true}
        deviceAliases={deviceAliases}
        peakGuard={config?.peak_guard ?? { enabled: true, ceiling: 0.82, app_keys: [] }}
        remoteConfig={config?.remote ?? { enabled: false, port: 7420, pin: "" }}
        mirrorConfig={config?.mirror ?? { enabled: false, source_device_id: null, target_device_id: null, gain: 1.0 }}
        sidetoneConfig={
          config?.sidetone ?? {
            enabled: false,
            input_device_id: null,
            output_device_id: null,
            gain: 0.7,
            gate_threshold: 0.04,
          }
        }
        hudConfig={
          config?.hud ?? {
            enabled: false,
            x: null,
            y: null,
            opacity: 0.94,
            click_through: false,
          }
        }
        eqApoEnabled={Boolean(config?.eq_apo_enabled)}
        safeNewAppCeiling={config?.safe_new_app_ceiling ?? null}
        profiles={config?.profiles ?? []}
        activeProfileId={config?.active_profile_id ?? snapshot?.active_profile_id ?? null}
        outputs={snapshot?.outputs ?? []}
        inputs={snapshot?.inputs ?? []}
        groups={snapshot?.groups ?? []}
        onClose={() => setSettingsOpen(false)}
        onRunWizard={() => {
          setSettingsOpen(false);
          setWizardOpen(true);
        }}
        onSavePreferences={handleSavePreferences}
        onSaveAutoRestore={handleSaveAutoRestore}
        onSavePeakGuard={handleSavePeakGuard}
        onSaveRemoteConfig={handleSaveRemoteConfig}
        onSaveMirrorConfig={handleSaveMirrorConfig}
        onSaveSidetoneConfig={handleSaveSidetoneConfig}
        onSaveHudConfig={handleSaveHudConfig}
        onSetEqApoEnabled={handleSetEqApoEnabled}
        onSetProfileEqPreset={handleSetProfileEqPreset}
        onRefreshEqApo={refreshEqApoStatus}
        onInstallEqApo={handleInstallEqApo}
        onOpenEqApoConfigurator={handleOpenEqApoConfigurator}
        onSaveSafeNewAppCeiling={handleSaveSafeNewAppCeiling}
        onConfigImported={(snap, cfg) => {
          setSnapshot(snap);
          setConfig(cfg);
        }}
        checkUpdates={config?.check_updates ?? true}
        onSetCheckUpdates={handleSetCheckUpdates}
        onUpdateFound={setUpdateInfo}
      />

      <CommandPaletteModal
        open={paletteOpen}
        language={language}
        deviceAliases={deviceAliases}
        profiles={config?.profiles ?? []}
        outputs={snapshot?.outputs ?? []}
        inputs={snapshot?.inputs ?? []}
        groups={snapshot?.groups ?? []}
        inputMuted={Boolean(snapshot?.default_input_muted)}
        masterMuted={Boolean(snapshot?.master_muted)}
        duckingEnabled={Boolean(config?.ducking?.enabled)}
        hudEnabled={Boolean(config?.hud?.enabled)}
        onClose={() => setPaletteOpen(false)}
        onApplyProfile={(id) => void handleApplyProfile(id)}
        onSelectDevice={(id, flow) => void handleSelectDevice(id, flow)}
        onToggleAppMute={handleAppMute}
        onToggleInputMute={() => void handleInputMute(!snapshot?.default_input_muted)}
        onToggleMasterMute={() => handleMasterMute(!snapshot?.master_muted)}
        onToggleDucking={() => {
          if (config) void handleDuckingChange({ ...config.ducking, enabled: !config.ducking.enabled });
        }}
        onToggleHud={() => void handleToggleHud()}
        onOpenSettings={() => setSettingsOpen(true)}
        onOpenHelp={(article) => setHelp({ article })}
      />

      {config && (
        <OnboardingModal
          open={wizardOpen}
          firstRun={config.onboarding_completed === false}
          language={language}
          deviceAliases={deviceAliases}
          outputs={snapshot?.outputs ?? []}
          groups={snapshot?.groups ?? []}
          toggleDevices={config.toggle_devices}
          ducking={config.ducking}
          earGuardActive={config.safe_new_app_ceiling != null}
          knobActive={config.hotkeys.some(isKnobBinding)}
          onLanguageChange={(lang) =>
            void handleSavePreferences(lang, config.start_minimized ?? false, config.device_aliases ?? {})
          }
          onSkip={() => void handleSkipOnboarding()}
          onComplete={(result) => void handleCompleteOnboarding(result)}
        />
      )}
    </div>
  );
}

export default function App() {
  const mode = new URLSearchParams(window.location.search).get("window");
  if (mode === "osd") return <OsdOverlay />;
  if (mode === "flyout") return <TrayFlyout />;
  if (mode === "hud") return <MiniHud />;
  return <MainMixerApp />;
}
