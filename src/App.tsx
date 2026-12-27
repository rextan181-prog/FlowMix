import { useCallback, useEffect, useRef, useState, type SetStateAction } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { RecoveryJournalReadOnly } from "./components/recovery/RecoveryJournalReadOnly";
import { buildReadOnlyRecoveryView } from "./components/recovery/recoveryReviewView";
import type { RecoveryActionApi } from "./components/recovery/recoveryActionFlow";
import type {
  AppConfig,
  AppLanguage,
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
  GameModeStatus,
  GameProcessStatus,
  HeadphoneAction,
  HeadphoneModel,
  HoldDuckShortcut,
  HotkeyBinding,
  HudConfig,
  MeterFrame,
  MidiConfig,
  PeakGuardConfig,
  ProfileRouteStatus,
  RemoteServerConfig,
  RemoteStatus,
  ScheduleConfig,
  SidetoneStatus,
  ToggleDevicesConfig,
} from "./types/audio";
import { isApplicationTrigger, meterStore, prepareGenericDuckingConfig } from "./lib/meterStore";
import { DuckingParameterWriter, parameterContext, parameterContextKey, type DuckingParameterPatch } from "./lib/duckingParameters";
import { ConfigRevisionGate } from "./lib/configRevision";
import { AudioSnapshotRevisionGate } from "./lib/audioSnapshotRevision";
import { AudioExtraPatchWriter } from "./lib/audioExtraSettings";
import { MomentaryDuckHoldWriter } from "./lib/momentaryDuckHold";
import { playMicCue } from "./lib/audioCue";
import { mergeOutputEqConfig, useOutputEq } from "./lib/outputEq";
import { normalizeLang, t } from "./lib/i18n";
import { mergeHideSystemReply, runServiceFilterToggle } from "./lib/serviceFilter";
import { createMixerDataReporter } from "./lib/webviewStartup";
import {
  commitAppearance,
  readStoredAppearance,
  resolveAppearance,
  subscribeAppearance,
  type AppearancePreferences,
  type StoredAppearance,
} from "./lib/appearance";
import { gameStatusIsCurrent, gameStatusConfirmedActive, canDismissGame } from "./components/AutoScenesPanel";
import { headphoneApplyReady, headphoneCompareReady, headphoneErrorText } from "./components/HeadphoneCorrectionPanel";
import { TopMasterBar as ClassicTopMasterBar } from "./components/TopMasterBar";
import { TopMasterBar as FusionTopMasterBar } from "./components/FusionTopMasterBar";
import { MixerGrid as ClassicMixerGrid } from "./components/MixerGrid";
import { MixerGrid as FusionMixerGrid } from "./components/FusionMixerGrid";
import { StudioDock as ClassicStudioDock } from "./components/StudioDock";
import { StudioDock as FusionStudioDock } from "./components/FusionStudioDock";
import { SettingsModal } from "./components/SettingsModal";
import { CommandPaletteModal } from "./components/CommandPaletteModal";
import { OnboardingModal } from "./components/OnboardingModal";
import { applySoundChoices, type OnboardingResult } from "./lib/onboardingApply";
import { commitReducedMotion } from "./lib/onboardingMotion";
import { pauseSetup } from "./lib/onboardingPause";
import { setMascotPreference } from "./lib/mascotPreference";
import { OsdOverlay } from "./components/OsdOverlay";
import { TrayFlyout } from "./components/TrayFlyout";
import { TrayMenu } from "./components/TrayMenu";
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
  | { kind: "master_volume"; outputId: string; value: number }
  | { kind: "master_mute"; outputId: string; value: boolean };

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

interface EqOutputTarget {
  id: string | null;
  generation: number;
  minRevision: number;
}

/** Pure helpers make endpoint transitions and revision ordering testable without Tauri. */
export function advanceEqTarget(target: EqOutputTarget, id: string | null, lastRevision: number): EqOutputTarget {
  return target.id === id ? target : { id, generation: target.generation + 1, minRevision: lastRevision + 1 };
}

export function acceptsEqStatus(previous: EqApoStatus | null, next: EqApoStatus): boolean {
  const revision = next.revision;
  return revision != null && Number.isSafeInteger(revision) &&
    revision >= (previous?.revision ?? 0) &&
    !(previous && revision === previous.revision && next.output_id !== previous.output_id);
}

export function freshEqProbeMatches(
  requested: EqOutputTarget, current: EqOutputTarget, response: EqApoStatus,
): boolean {
  return requested.generation === current.generation && requested.id === current.id &&
    (response.output_id ?? null) === current.id && Number.isSafeInteger(response.revision) &&
    (response.revision ?? -1) >= current.minRevision;
}

export function eqStatusForOutput(
  target: EqOutputTarget, reconciledGeneration: number, renderedId: string | null,
  status: EqApoStatus | null, newestRevision: number,
): EqApoStatus | null {
  return status && reconciledGeneration === target.generation &&
    target.id === renderedId && (status.output_id ?? null) === renderedId &&
    (status.revision ?? -1) >= target.minRevision && (status.revision ?? -1) >= newestRevision ? status : null;
}

function MainMixerApp() {
  const [snapshot, setRawSnapshot] = useState<AudioSnapshot | null>(null);
  const [config, setRawConfig] = useState<AppConfig | null>(null);
  const latestConfigRef=useRef(config);
  const configRevision=useRef(new ConfigRevisionGate());
  const audioSnapshotRevision=useRef(new AudioSnapshotRevisionGate());
  const prevMicMutedRef = useRef<boolean | null>(null);
  const parameterWriterRef=useRef<DuckingParameterWriter|null>(null);
  const mirrorWriterRef=useRef<AudioExtraPatchWriter<"mirror">|null>(null);
  const sidetoneWriterRef=useRef<AudioExtraPatchWriter<"sidetone">|null>(null);
  const setConfig = useCallback((next: SetStateAction<AppConfig | null>) => {
    // Order full snapshots even when the ducking/meter context is unchanged.
    // Reject obsolete revisions BEFORE the meter gate has any side effect.
    const current=latestConfigRef.current;
    const value=typeof next === "function" ? next(current) : next;
    if ((typeof next !== "function" || current === null) && value &&
        (!configRevision.current.accept(value.runtime_config_revision) ||
         !meterStore.acceptAppMeterConfigGeneration(value.app_meter_config_generation))) return;
    // The ref is updated synchronously: React can batch A→B→A and a delayed
    // render must not revive the initial context or its slider draft.
    latestConfigRef.current=value;
    parameterWriterRef.current?.observe(value);
    mirrorWriterRef.current?.observe(value);
    sidetoneWriterRef.current?.observe(value);
    setRawConfig(value);
  }, []);
  const [reportMixerData] = useState(() => createMixerDataReporter(() => {
    if (isTauri()) void invoke("report_main_mixer_data_ready").catch(() => undefined);
  }));
  const hasInitialConfig = config !== null;
  const hasInitialSnapshot = snapshot !== null;
  useEffect(() => {
    reportMixerData(hasInitialConfig, hasInitialSnapshot);
  }, [reportMixerData, hasInitialConfig, hasInitialSnapshot]);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  if(!parameterWriterRef.current)parameterWriterRef.current=new DuckingParameterWriter(
    (expected,patch)=>invoke<AppConfig>("set_ducking_parameters",{expected,patch}),
    cfg=>setConfig(cfg),
    error=>{
      setErrorMsg(t(normalizeLang(latestConfigRef.current?.language),"duckSaveError")+" "+String(error));
      // A failure may follow a concurrent config publication or rollback;
      // reconcile through the same revision gate, never fabricate a commit.
      void invoke<AppConfig>("get_app_config").then(setConfig).catch(()=>undefined);
    },
  );
  const parameterWriter=parameterWriterRef.current;
  if (!mirrorWriterRef.current) mirrorWriterRef.current = new AudioExtraPatchWriter("mirror",
    (context, patch) => invoke<[AppConfig, AudioMirrorStatus]>("patch_mirror_config", { patch, expectedGeneration: context.generation, expectedProfileId: context.profileId }),
    cfg => setConfig(cfg),
  );
  if (!sidetoneWriterRef.current) sidetoneWriterRef.current = new AudioExtraPatchWriter("sidetone",
    (context, patch) => invoke<[AppConfig, SidetoneStatus]>("patch_sidetone_config", { patch, expectedGeneration: context.generation, expectedProfileId: context.profileId }),
    cfg => setConfig(cfg),
  );
  const mirrorWriter = mirrorWriterRef.current;
  const sidetoneWriter = sidetoneWriterRef.current;

  useEffect(()=>{
    const flush=()=>{void parameterWriter.flush(); void mirrorWriter.flush(); void sidetoneWriter.flush();};
    document.addEventListener("visibilitychange",flush);
    window.addEventListener("pagehide",flush);
    return()=>{document.removeEventListener("visibilitychange",flush);window.removeEventListener("pagehide",flush);flush()};
  },[parameterWriter,mirrorWriter,sidetoneWriter]);
  const [noticeMsg, setNoticeMsg] = useState<string | null>(null);
  const [recoveryRaw,setRecoveryRaw]=useState<unknown>(undefined);
  const [recoveryFreshness,setRecoveryFreshness]=useState<"ready"|"loading"|"stale">("loading");
  const recoveryRefreshRef=useRef<(explicit?:boolean)=>void>(()=>{});
  const [recoveryProofExpiresAt,setRecoveryProofExpiresAt]=useState(0);
  const [recoveryOpen,setRecoveryOpen]=useState(false);
  const [recoveryVisited,setRecoveryVisited]=useState(false);
  const [hideSystemPending, setHideSystemPending] = useState(false);
  const hideSystemBusy = useRef(false);
  const initErrorRef = useRef(false);
  const [outputFilter, setOutputFilter] = useState<"all" | "default">("all");
  const [searchQuery, setSearchQuery] = useState("");
  const [compactMode, setCompactMode] = useState(false);
  const [showBuses, setShowBuses] = useState(true);
  const [storedAppearance, setStoredAppearance] = useState<StoredAppearance>(readStoredAppearance);
  const latestAppearance = useRef(storedAppearance);
  // Keep the legacy rule: unset layout + new install is Simple, an existing install is Studio.
  // Merely opening the wizard/preview does not persist the draft.
  const appearance = resolveAppearance(storedAppearance, config?.onboarding_completed);
  const simpleMode = appearance.viewMode === "simple";
  const fusion = appearance.design === "fusion";
  const TopMasterBar = fusion ? FusionTopMasterBar : ClassicTopMasterBar;
  const StudioDock = fusion ? FusionStudioDock : ClassicStudioDock;
  const MixerGrid = fusion ? FusionMixerGrid : ClassicMixerGrid;
  const acceptAppearance = useCallback((next: StoredAppearance) => {
    latestAppearance.current = next;
    setStoredAppearance(next);
  }, []);
  useEffect(() => {
    const unsubscribe = subscribeAppearance(acceptAppearance);
    acceptAppearance(readStoredAppearance());
    return unsubscribe;
  }, [acceptAppearance]);
  const commitAppearanceChoice = useCallback((next: AppearancePreferences) => {
    const result = commitAppearance(next);
    acceptAppearance(result.preferences);
    return result;
  }, [acceptAppearance]);
  const toggleSimpleMode = () => {
    const current = resolveAppearance(latestAppearance.current, config?.onboarding_completed);
    const result = commitAppearanceChoice({ ...current, viewMode: current.viewMode === "simple" ? "studio" : "simple" });
    if (!result.persisted) setNoticeMsg(t(normalizeLang(config?.language), "appearanceSaveFailed"));
  };
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [share, setShare] = useState<{ tab: SceneShareTab; text: string | null } | null>(null);
  const openShare = (tab: SceneShareTab, text: string | null = null) => setShare({ tab, text });
  const [wizardOpen, setWizardOpen] = useState(false);
  const onboardingHandledThisSession = useRef(false);
  const [doctorOpen, setDoctorOpen] = useState(false);
  const [doctorReport, setDoctorReport] = useState<DoctorReport | null>(null);
  const [doctorSeen, setDoctorSeen] = useState<string[]>(readDoctorSeen);
  const [gameStatus, setGameStatus] = useState<GameModeStatus | null>(null);
  const latestGameStatus = useRef<GameModeStatus | null>(null);
  const gameStatusEvents = useRef(0);
  const [routeReport, setRouteReport] = useState<{ generation: number; context: string; statuses: ProfileRouteStatus[] } | null>(null);
  const routeRequest = useRef(0);
  const routeMutationDepth = useRef(0);
  const [routePending, setRoutePending] = useState(0);
  const routeGameTransition = useRef(false);
  const lastRouteSnapshotProfile = useRef<string | null>(null);
  const routeProfile = config?.profiles.find((item) => item.id === config.active_profile_id);
  const routeContext = JSON.stringify([
    config?.active_profile_id ?? null, snapshot?.active_profile_id ?? null,
    routeProfile?.output_device_id ?? null, routeProfile?.fallback_output_device_id ?? null,
    routeProfile?.app_output_routes ?? [],
    gameStatus?.phase ?? null, gameStatus?.profile_id ?? null,
  ]);
  const routeContextRef = useRef(routeContext);
  routeContextRef.current = routeContext;
  const routeStatuses = routeReport?.context === routeContext &&
    routeReport.generation === routeRequest.current && routePending === 0 && !routeGameTransition.current
    ? routeReport.statuses : null;

  const invalidateRouteStatus = useCallback(() => {
    routeRequest.current++;
    setRouteReport(null);
  }, []);

  const refreshRouteStatus = useCallback(async () => {
    const generation = ++routeRequest.current;
    const context = routeContextRef.current;
    setRouteReport(null);
    if (routeMutationDepth.current > 0 || routeGameTransition.current) return;
    try {
      const statuses = await invoke<ProfileRouteStatus[]>("get_profile_route_status");
      if (routeRequest.current === generation && routeContextRef.current === context &&
          routeMutationDepth.current === 0 && !routeGameTransition.current) {
        setRouteReport({ generation, context, statuses });
      }
    } catch { /* No current readback: leave the checking/unknown state visible. */ }
  }, []);

  useEffect(() => { void refreshRouteStatus(); }, [routeContext, refreshRouteStatus]);

  const beginRouteMutation = useCallback(() => {
    routeMutationDepth.current++;
    setRoutePending(routeMutationDepth.current);
    invalidateRouteStatus();
  }, [invalidateRouteStatus]);
  const endRouteMutation = useCallback(() => {
    routeMutationDepth.current--;
    setRoutePending(routeMutationDepth.current);
    if (routeMutationDepth.current === 0) void refreshRouteStatus();
  }, [refreshRouteStatus]);
  const [sceneMutationPending, setSceneMutationPending] = useState(false);
  const sceneMutationRef = useRef(false);

  const runSceneMutation = useCallback(async (action: () => Promise<void>): Promise<void> => {
    if (sceneMutationRef.current) throw new Error("Scene change already in progress");
    sceneMutationRef.current = true;
    setSceneMutationPending(true);
    beginRouteMutation();
    try { await action(); }
    finally {
      sceneMutationRef.current = false;
      setSceneMutationPending(false);
      endRouteMutation();
    }
  }, [beginRouteMutation, endRouteMutation]);

  const acceptGameStatus = useCallback((status: GameModeStatus) => {
    const wasTransitioning = routeGameTransition.current;
    routeGameTransition.current = status.phase === "entering" || status.phase === "restoring";
    if (routeGameTransition.current) invalidateRouteStatus();
    else if (wasTransitioning) void refreshRouteStatus();
    latestGameStatus.current = status;
    setGameStatus(status);
  }, [invalidateRouteStatus, refreshRouteStatus]);
  // Help panel: null = closed; `article` is the one to open on (null = the first).
  const [help, setHelp] = useState<{ article: string | null } | null>(null);
  const [dockFocus, setDockFocus] = useState<{ tab: DockTab; seq: number } | null>(null);
  // A newer release found on GitHub; "Later" hides it until the next check finds it again.
  const [updateInfo, setUpdateInfo] = useState<UpdateInfo | null>(null);
  const [eqApoStatus, setEqApoStatus] = useState<EqApoStatus | null>(null);
  const latestEqStatus = useRef<EqApoStatus | null>(null);
  const eqOutput = useRef<EqOutputTarget>({ id: null, generation: 0, minRevision: 0 });
  const reconciledEqGeneration = useRef(-1);
  const [eqReconciled, setEqReconciled] = useState(-1);
  const eqPendingRef = useRef(0);
  const [eqPending, setEqPending] = useState(0);
  const configEvents = useRef(0);
  const sessionEvents = useRef(0);
  const duckingWriteSequence = useRef(0);
  const duckingWrites = useRef(new Set<Promise<AppConfig>>());
  const duckingSourceBusy = useRef(false);
  const [duckingSourcePending, setDuckingSourcePending] = useState(false);
  const setSnapshot = useCallback((next: SetStateAction<AudioSnapshot | null>) => {
    // Track every received output transition, even if React batches A→B→A events
    // into one render. Functional local updates only change volume/mute/group metadata.
    if (typeof next !== "function") {
      // Reject stale events and delayed command replies before any target or state side effect.
      if (next && !audioSnapshotRevision.current.accept(next.runtime_audio_revision)) return;
      if (next && prevMicMutedRef.current === null) prevMicMutedRef.current = next.default_input_muted;
      const id = next?.default_output_id ?? null;
      eqOutput.current = advanceEqTarget(eqOutput.current, id, latestEqStatus.current?.revision ?? 0);
      const profileId = next?.active_profile_id ?? null;
      if (lastRouteSnapshotProfile.current !== profileId) {
        lastRouteSnapshotProfile.current = profileId;
        void refreshRouteStatus();
      }
    }
    setRawSnapshot(next);
  }, [refreshRouteStatus]);
  const defaultOutputId = snapshot?.default_output_id ?? null;
  const defaultOutputName = snapshot?.outputs.find((d) => d.id === defaultOutputId)?.name ?? null;
  const eqOutputGeneration = eqOutput.current.generation;
  const currentEqStatus = eqStatusForOutput(eqOutput.current, eqReconciled, defaultOutputId, eqApoStatus, latestEqStatus.current?.revision ?? 0);
  const currentCorrection = defaultOutputId ? config?.headphone_eq?.[defaultOutputId] ?? null : null;
  const suggestionDismissed = Boolean(defaultOutputId && config?.autoeq_dismissed?.includes(defaultOutputId));
  const [headphoneSuggestion, setHeadphoneSuggestion] = useState<{ generation: number; model: HeadphoneModel } | null>(null);
  const [showHeadphoneBanner, setShowHeadphoneBanner] = useState(false);
  const announcedHeadphones = useRef(new Set<string>());
  const independentEq = config?.eq_scope === "per_output";
  const currentSuggestion = !independentEq && !currentCorrection && !suggestionDismissed &&
    headphoneSuggestion?.generation === eqOutputGeneration ? headphoneSuggestion.model : null;

  const acceptEqStatus = useCallback((status: EqApoStatus): boolean => {
    if (!acceptsEqStatus(latestEqStatus.current, status)) return false;
    latestEqStatus.current = status;
    setEqApoStatus(status);
    return true;
  }, []);

  const beginEq = useCallback(() => {
    eqPendingRef.current++;
    setEqPending(eqPendingRef.current);
  }, []);
  const endEq = useCallback(() => {
    eqPendingRef.current--;
    setEqPending(eqPendingRef.current);
  }, []);

  const runEqMutation = useCallback(async (
    command: string,
    args: Record<string, unknown>,
    merge: (previous: AppConfig, reply: AppConfig) => AppConfig,
  ): Promise<EqApoStatus> => {
    beginEq();
    const seenConfigEvents = configEvents.current;
    try {
      const [cfg, status] = await invoke<[AppConfig, EqApoStatus]>(command, args);
      const accepted = acceptEqStatus(status);
      // The backend emits config://updated after every edit. Only use the direct reply as
      // fallback if no event arrived, and merge just the affected fields, never an old full config.
      if (accepted && configEvents.current === seenConfigEvents) {
        setConfig((prev) => prev ? merge(prev, cfg) : cfg);
      }
      return status;
    } finally {
      endEq();
    }
  }, [acceptEqStatus, beginEq, endEq]);

  const outputEqEpoch = useCallback(() => configEvents.current, []);
  const outputEqOtherBusy = useCallback(() => eqPendingRef.current > 0, []);
  const publishOutputEqReply = useCallback((reply: AppConfig, seen: number) => {
    if (configEvents.current === seen) setConfig((prev) => prev ? mergeOutputEqConfig(prev, reply) : reply);
  }, [setConfig]);
  const outputEq = useOutputEq({
    config,
    profileId: config?.active_profile_id ?? snapshot?.active_profile_id ?? null,
    outputs: snapshot?.outputs ?? [],
    getConfigEpoch: outputEqEpoch,
    publishReply: publishOutputEqReply,
    otherBusy: outputEqOtherBusy,
    begin: beginEq,
    end: endEq,
  });

  useEffect(() => {
    let cancelled = false;
    const generation = eqOutputGeneration;
    setHeadphoneSuggestion(null);
    setShowHeadphoneBanner(false);
    if (independentEq || !defaultOutputId || !defaultOutputName || !config || currentCorrection || suggestionDismissed) return;
    void invoke<HeadphoneModel | null>("autoeq_suggest", { deviceName: defaultOutputName })
      .then((model) => {
        if (cancelled || !model?.presets.length || eqOutput.current.generation !== generation) return;
        setHeadphoneSuggestion({ generation, model });
        if (!announcedHeadphones.current.has(defaultOutputId)) {
          announcedHeadphones.current.add(defaultOutputId);
          setShowHeadphoneBanner(true);
        }
      })
      .catch(() => undefined); // Always-visible manual search remains available.
    return () => { cancelled = true; };
  }, [independentEq, defaultOutputId, defaultOutputName, eqOutputGeneration, Boolean(config), Boolean(currentCorrection), suggestionDismissed]);
  const [undoDepth, setUndoDepth] = useState(0);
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
      setSnapshot(snap);
      setConfig(cfg);
      if (cfg.onboarding_completed === false && !onboardingHandledThisSession.current) {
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
      sessionEvents.current++;
      setSnapshot(e.payload);
      // Only auto-clear the "backend not ready" startup error; real action errors stay until dismissed.
      if (initErrorRef.current) {
        initErrorRef.current = false;
        setErrorMsg(null);
      }
    });
    const unlistenConfig = listen<AppConfig>("config://updated", (e) => {
      configEvents.current++;
      setConfig(e.payload);
    });
    const unlistenDuckingError=listen<string>("ducking://save_error",e=>
      setErrorMsg(t(normalizeLang(latestConfigRef.current?.language),"duckSaveError")+" "+e.payload));
    const unlistenEq = listen<EqApoStatus>("eq://status", (e) => { acceptEqStatus(e.payload); });
    let gameListenerAlive = true;
    const unlistenGame = listen<GameModeStatus>("game://status", (e) => {
      gameStatusEvents.current++;
      acceptGameStatus(e.payload);
    });
    // Subscribe before querying. An event received during the query is newer than its reply.
    void unlistenGame.then(async () => {
      const generation = gameStatusEvents.current;
      const status = await invoke<GameModeStatus>("get_game_mode_status");
      if (gameListenerAlive && gameStatusEvents.current === generation) acceptGameStatus(status);
    }).catch(() => undefined);
    // An event may have queued under a previous profile. It is an invalidation
    // signal, not readback for the current plan; only the fresh getter can update UI.
    const unlistenProfileRoutes = listen<ProfileRouteStatus[]>("profile_routes://status", () => {
      if (gameListenerAlive) void refreshRouteStatus();
    });
    void unlistenProfileRoutes.then(() => {
      if (gameListenerAlive) void refreshRouteStatus();
    }).catch(() => undefined);
    const unlistenDoctor = listen<DoctorReport>("doctor://findings", (e) => {
      setDoctorReport(e.payload);
    });
    const unlistenDoctorOpen = listen("doctor://open", () => setDoctorOpen(true));
    const unlistenUpdate = listen<UpdateInfo | null>("update://available", (e) => setUpdateInfo(e.payload));
    void invoke<DoctorReport>("run_audio_doctor")
      .then(setDoctorReport)
      .catch(() => {});
    const unlistenMic = listen<boolean>("audio://mic-mute", (e) => {
      if (prevMicMutedRef.current !== null && prevMicMutedRef.current !== e.payload) {
        playMicCue(e.payload);
      }
      prevMicMutedRef.current = e.payload;
      // This legacy boolean event is cue-only. Full revisioned snapshots carry mic state.
    });

    return () => {
      void unlistenUpdate.then((u) => u());
      void unlistenMeters.then((u) => u());
      void unlistenSessions.then((u) => u());
      void unlistenConfig.then((u) => u());
      void unlistenDuckingError.then(u=>u());
      void unlistenEq.then((u) => u());
      gameListenerAlive = false;
      routeRequest.current++;
      void unlistenGame.then((u) => u()).catch(() => undefined);
      void unlistenProfileRoutes.then((u) => u()).catch(() => undefined);
      void unlistenDoctor.then((u) => u());
      void unlistenDoctorOpen.then((u) => u());
      void unlistenMic.then((u) => u());
    };
  }, [loadInitial, acceptEqStatus, acceptGameStatus, setSnapshot, refreshRouteStatus]);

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
    beginRouteMutation();
    try {
      const snap = await invoke<AudioSnapshot>("set_app_output_device", { appKey, deviceId });
      setSnapshot(snap);
    } catch (err) {
      setErrorMsg(String(err));
    } finally { endRouteMutation(); }
  };

  // Master UI adjustments and their undo belong to the endpoint the user
  // actually saw. Resolve the exact ID even if the default changes before IPC.
  const applyMasterVolumeDirect = (volume: number, outputId: string) => {
    setSnapshot((prev) => (prev?.default_output_id === outputId ? { ...prev, master_volume: volume } : prev));
    void invoke("set_device_volume", { deviceId: outputId, flow: "render", volume }).catch(error => {
      setErrorMsg(String(error));
      void invoke<AudioSnapshot>("get_audio_snapshot").then(setSnapshot).catch(() => undefined);
    });
  };

  const handleMasterVolume = (volume: number) => {
    const outputId = snapshot?.default_output_id;
    if (!snapshot || !outputId) return;
    recordUndo(`master_vol:${outputId}`, {
      kind: "master_volume",
      outputId,
      value: snapshot.master_volume,
    });
    applyMasterVolumeDirect(volume, outputId);
  };

  const applyMasterMuteDirect = (muted: boolean, outputId: string) => {
    setSnapshot((prev) => (prev?.default_output_id === outputId ? { ...prev, master_muted: muted } : prev));
    void invoke<AudioSnapshot>("set_device_mute", { deviceId: outputId, flow: "render", muted })
      .then(setSnapshot).catch(error => {
        setErrorMsg(String(error));
        void invoke<AudioSnapshot>("get_audio_snapshot").then(setSnapshot).catch(() => undefined);
      });
  };

  const handleMasterMute = (muted: boolean) => {
    const outputId = snapshot?.default_output_id;
    if (!snapshot || !outputId) return;
    recordUndo(
      `master_mute:${outputId}:${Date.now()}`,
      { kind: "master_mute", outputId, value: snapshot.master_muted },
      false
    );
    applyMasterMuteDirect(muted, outputId);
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
      case "master_mute": {
        // The latest accepted capture may be newer than the rendered state.
        // Never undo a master level/mute on another or unknown output.
        if (eqOutput.current.id !== item.outputId) {
          setNoticeMsg(normalizeLang(latestConfigRef.current?.language) === "ru"
            ? "Выход изменился — отмена настройки громкости пропущена."
            : "Output changed. Master audio undo was skipped.");
          break;
        }
        if (item.kind === "master_volume") applyMasterVolumeDirect(item.value, item.outputId);
        else applyMasterMuteDirect(item.value, item.outputId);
        break;
      }
    }
  }, []);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return;
      const blockingDialog = wizardOpen || settingsOpen || doctorOpen || share !== null;
      const anyDialog = blockingDialog || paletteOpen || help !== null;
      if (e.key === "F1") {
        e.preventDefault();
        if (!blockingDialog && !paletteOpen) setHelp((h) => (h ? null : { article: null }));
        return;
      }
      if ((e.ctrlKey || e.metaKey) && !e.shiftKey && e.key.toLowerCase() === "k") {
        e.preventDefault();
        if (!blockingDialog && help === null) setPaletteOpen((o) => !o);
        return;
      }
      if ((e.ctrlKey || e.metaKey) && !e.shiftKey && e.key.toLowerCase() === "z") {
        const focused = document.activeElement;
        const tag = (focused?.tagName ?? "").toUpperCase();
        // Keep native text editing, but never undo real audio behind a modal.
        if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" ||
            (focused instanceof HTMLElement && focused.isContentEditable)) return;
        e.preventDefault();
        if (!anyDialog) handleUndo();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [handleUndo, wizardOpen, settingsOpen, doctorOpen, share, paletteOpen, help]);

  // Probes never overwrite bands captured from an earlier profile. Explicit Recheck
  // asks the backend to resync the *current* config (which also includes headphone correction).
  const readEqStatus = useCallback(async (resync: boolean): Promise<EqApoStatus> => {
    const requested = eqOutput.current;
    const next = await invoke<EqApoStatus>("get_eq_apo_status", { resync });
    acceptEqStatus(next);
    // Events update the global revision, but may be delayed from a former A→B→A
    // cycle. Only a response to a probe issued for this generation unlocks mutations.
    if (freshEqProbeMatches(requested, eqOutput.current, next)) {
      reconciledEqGeneration.current = requested.generation;
      setEqReconciled(requested.generation);
    }
    return latestEqStatus.current ?? next;
  }, [acceptEqStatus]);

  const refreshEqApoStatus = useCallback(async (): Promise<EqApoStatus> => {
    const generation = eqOutput.current.generation;
    beginEq();
    try {
      const status = await readEqStatus(true);
      if (eqOutput.current.generation !== generation || reconciledEqGeneration.current !== generation ||
          (status.output_id ?? null) !== eqOutput.current.id ||
          (status.revision ?? -1) < eqOutput.current.minRevision) throw "output_changed:0";
      return status;
    } finally {
      endEq();
    }
  }, [readEqStatus, beginEq, endEq]);

  useEffect(() => {
    if (independentEq) return;
    let cancelled = false;
    let timer: number | undefined;
    const requestedGeneration = eqOutputGeneration;
    const probe = async (attempt: number) => {
      try { await readEqStatus(false); } catch { /* Retry a transient probe failure. */ }
      if (!cancelled && eqOutput.current.generation === requestedGeneration &&
          reconciledEqGeneration.current !== requestedGeneration && attempt < 3) {
        timer = window.setTimeout(() => { void probe(attempt + 1); }, 200 * (attempt + 1));
      }
    };
    void probe(0);
    return () => { cancelled = true; if (timer !== undefined) window.clearTimeout(timer); };
  }, [independentEq, defaultOutputId, eqOutputGeneration, readEqStatus]);

  useEffect(() => {
    if (independentEq) return;
    const needsSetup = !currentEqStatus?.installed || !currentEqStatus?.writable ||
      currentEqStatus.active_device_apo_enabled !== true || Boolean(currentEqStatus.error);
    if (!needsSetup) return;
    const onFocus = () => { void readEqStatus(false).catch(() => undefined); };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [independentEq, currentEqStatus?.installed, currentEqStatus?.writable,
      currentEqStatus?.active_device_apo_enabled, currentEqStatus?.error, readEqStatus]);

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
    const seenConfigEvents = configEvents.current;
    const seenSessionEvents = sessionEvents.current;
    await runServiceFilterToggle(hide, hideSystemBusy,
      (next) => invoke<[AudioSnapshot, AppConfig]>("set_hide_system_apps", { hide: next }),
      setHideSystemPending,
      ([snap, cfg]) => {
        if (snap.runtime_audio_revision != null || sessionEvents.current === seenSessionEvents) setSnapshot(snap);
        setConfig((prev) => mergeHideSystemReply(prev, cfg, seenConfigEvents, configEvents.current));
      },
      (error) => setErrorMsg((normalizeLang(config?.language) === "ru"
        ? "Не удалось применить фильтр служб"
        : "Could not apply the service filter") + ": " + String(error)),
    );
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

  // Confirm only the latest local request for a field. Full backend snapshots
  // must pass the shared publication-revision gate, even if a newer direct
  // numeric ducking ACK arrived without an intervening config event.
  const settingsWrites = useRef<Record<string, number>>({});
  const beginSettingsWrite = (key: string) => {
    const seq = (settingsWrites.current[key] ?? 0) + 1;
    settingsWrites.current[key] = seq;
    return seq;
  };
  const commitSettingsWrite = (key: keyof AppConfig, reply: AppConfig, seq: number) => {
    if (settingsWrites.current[key] !== seq) return;
    setConfig(reply);
  };
  const handleSetCheckUpdates = async (enabled: boolean) => {
    const seen = beginSettingsWrite("check_updates");
    const cfg = await invoke<AppConfig>("set_check_updates", { enabled });
    commitSettingsWrite("check_updates", cfg, seen);
  };

  const handleSaveAutoRestore = async (enabled: boolean) => {
    const seen = beginSettingsWrite("auto_restore_output");
    const cfg = await invoke<AppConfig>("set_auto_restore_output", { enabled });
    commitSettingsWrite("auto_restore_output", cfg, seen);
  };

  const handleSaveHudConfig = async (hud: HudConfig) => {
    const seen = beginSettingsWrite("hud");
    const cfg = await invoke<AppConfig>("set_hud_config", { hud });
    commitSettingsWrite("hud", cfg, seen);
  };

  const handleToggleHud = async () => {
    try {
      const cfg = await invoke<AppConfig>("toggle_hud_window");
      setConfig(cfg);
    } catch (err) {
      setErrorMsg(String(err));
    }
  };

  const handleSetEqApoEnabled = (enabled: boolean) =>
    runEqMutation("set_eq_apo_enabled", { enabled }, (prev, cfg) => ({
      ...prev, eq_apo_enabled: cfg.eq_apo_enabled,
    }));

  const handleSetProfileEqPreset = (profileId: string, preset: string | null) =>
    runEqMutation("set_profile_eq_preset", { profileId, preset }, (prev, cfg) => ({
      ...prev,
      profiles: prev.profiles.map((p) => p.id === profileId ? {
        ...p, eq_apo_preset: cfg.profiles.find((item) => item.id === profileId)?.eq_apo_preset,
      } : p),
    }));

  const handleSaveProfileEqBands = (
    profileId: string,
    eqBands: EqBandConfig[],
    eqAutoPreamp: boolean
  ) => runEqMutation("set_profile_eq_bands", { profileId, eqBands, eqAutoPreamp }, (prev, cfg) => ({
    ...prev,
    profiles: prev.profiles.map((p) => {
      const saved = cfg.profiles.find((item) => item.id === profileId);
      return p.id === profileId && saved ? { ...p, eq_bands: saved.eq_bands, eq_auto_preamp: saved.eq_auto_preamp } : p;
    }),
  }));

  const handleHeadphoneAction = async (deviceId: string, action: HeadphoneAction): Promise<EqApoStatus> => {
    const target = eqOutput.current;
    const observed = latestEqStatus.current;
    if (target.id !== deviceId || reconciledEqGeneration.current !== target.generation ||
        observed?.output_id !== deviceId || (observed.revision ?? -1) < target.minRevision) throw "output_changed:0";
    if (eqPendingRef.current > 0) throw "eq_busy:0";
    if ((action.kind === "apply" || action.kind === "compare" ||
        (action.kind === "enable" && action.enabled)) &&
        !headphoneApplyReady(deviceId, observed, Boolean(config?.eq_apo_enabled))) throw "correction_not_ready:0";
    if (action.kind === "compare" &&
        !headphoneCompareReady(deviceId, observed, Boolean(config?.eq_apo_enabled),
          Boolean(config?.headphone_eq?.[deviceId]?.enabled))) throw "correction_not_ready:0";
    const status = await runEqMutation("set_headphone_eq", { deviceId, action }, (prev, cfg) => ({
      ...prev, headphone_eq: cfg.headphone_eq, autoeq_dismissed: cfg.autoeq_dismissed,
    }));
    if (eqOutput.current.generation !== target.generation || status.output_id !== deviceId ||
        latestEqStatus.current?.output_id !== deviceId) throw "output_changed:0";
    // A newer operation may have completed before this Promise resolved. Its revision
    // governs the UI; never clear a later candidate on the basis of an old confirmation.
    if ((latestEqStatus.current?.revision ?? 0) > (status.revision ?? -1)) throw "eq_superseded:0";
    return status;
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
    beginRouteMutation();
    try {
      const [created, cfg] = await invoke<[AudioProfile, AppConfig]>("import_single_profile", { rawJson });
      setConfig(cfg);
      const [snap, nextCfg] = await invoke<[AudioSnapshot, AppConfig]>("apply_profile", { profileId: created.id });
      setSnapshot(snap);
      setConfig(nextCfg);
    } finally { endRouteMutation(); }
  };

  const handleHoldDuckSave = async (holdDuck: HoldDuckShortcut) => {
    setConfig((prev) => (prev ? { ...prev, hold_duck: holdDuck } : prev));
    const cfg = await invoke<AppConfig>("set_hold_duck", { holdDuck });
    setConfig(cfg);
  };

  const manualHoldWriter=useRef<MomentaryDuckHoldWriter|null>(null);
  if (!manualHoldWriter.current) manualHoldWriter.current=new MomentaryDuckHoldWriter(hold=>invoke("set_manual_duck_hold",{hold}));
  const handleManualHoldDuck = useCallback((hold: boolean) => {
    manualHoldWriter.current?.set(hold);
  }, []);
  useEffect(()=>()=>manualHoldWriter.current?.set(false),[]);

  const handleScheduleSave = (schedule: ScheduleConfig) => runSceneMutation(async () => {
    const generation = configEvents.current;
    const cfg = await invoke<AppConfig>("set_schedule_config", { schedule });
    if (configEvents.current === generation) {
      setConfig((prev) => prev ? { ...prev, schedule: cfg.schedule } : cfg);
    }
  });

  const finishFirstRun = async () => {
    if (latestConfigRef.current?.onboarding_completed === false) {
      const cfg = await invoke<AppConfig>("complete_onboarding", { completed: true });
      if (cfg.onboarding_completed !== true) throw Error(normalizeLang(cfg.language) === "ru"
        ? "Завершение настройки не подтверждено." : "Setup completion was not confirmed.");
      setConfig(cfg);
    }
    onboardingHandledThisSession.current = true;
    pauseSetup(null);
    setWizardOpen(false);
  };

  const handleSkipOnboarding = async () => {
    // Skip pins only the fresh-install fallback. An unset layout otherwise
    // resolves to Studio after completing onboarding, and would surprise a new user.
    if (config?.onboarding_completed === false && latestAppearance.current.viewMode === null) {
      const result = commitAppearanceChoice(resolveAppearance(latestAppearance.current, false));
      if (!result.persisted) setNoticeMsg(t(normalizeLang(config.language), "appearanceSaveFailed"));
    }
    await finishFirstRun();
  };

  const handleCompleteOnboarding = async (result: OnboardingResult) => {
    const base = latestConfigRef.current;
    if (!base) return;
    const touched = result.ducking || result.toggleDevices || result.earGuard ||
      result.knobHotkeys !== null || result.defaults.length > 0;
    if (touched) {
      if (result.ducking) {
        await parameterWriter.flush();
        await Promise.allSettled([...duckingWrites.current]);
      }
      const fresh = await invoke<AppConfig>("get_app_config");
      setConfig(fresh);
      await applySoundChoices(result, latestConfigRef.current ?? fresh, invoke, setConfig, setSnapshot);
    }
    const savedAppearance = result.appearance === null || commitAppearanceChoice(result.appearance).persisted;
    const savedMotion = result.reducedMotion === null || commitReducedMotion(result.reducedMotion);
    const savedMascot = result.mascot === null || setMascotPreference(result.mascot);
    if (!(savedAppearance && savedMotion && savedMascot)) {
      throw Error(t(normalizeLang(base.language), "appearanceSaveFailed"));
    }
    await finishFirstRun();
  };

  const handleApplyProfile = async (profileId: string) => {
    beginRouteMutation();
    try {
      const [snap, cfg] = await invoke<[AudioSnapshot, AppConfig]>("apply_profile", { profileId });
      setSnapshot(snap);
      setConfig(cfg);
    } catch (error) {
      setErrorMsg(String(error));
    } finally { endRouteMutation(); }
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
    try {
      const cfg = await invoke<AppConfig>("delete_profile", { profileId });
      setConfig(cfg);
    } catch (error) {
      setErrorMsg(String(error));
    }
  };

  const handleDuckingParameters = (patch:DuckingParameterPatch, contextKey?:string) => {
    const current=latestConfigRef.current;
    if(current&&!duckingSourceBusy.current&&contextKey===parameterContextKey(current))parameterWriter.edit(current,patch);
  };

  const handleDuckingChange = async (next: DuckingConfig) => {
    if (!config || duckingSourceBusy.current) return;
    const expected=parameterContextKey(config);
    const sequence=++duckingWriteSequence.current;
    duckingSourceBusy.current=true;
    setDuckingSourcePending(true);
    meterStore.invalidateAppMeter();
    let operation: Promise<AppConfig>|null=null;
    try {
      // All nonnumeric edits wait for the newest numeric draft, not just
      // source/consent changes. Rebase only the nonnumeric fields.
      await parameterWriter.flush();
      await Promise.allSettled([...duckingWrites.current]);
      const fresh=await invoke<AppConfig>("get_app_config");
      if(parameterContextKey(fresh)!==expected)throw Error("Ducking context changed; reselect and try again");
      const requested=prepareGenericDuckingConfig(fresh.ducking,{
        ...fresh.ducking,enabled:next.enabled,trigger_app_key:next.trigger_app_key,
        isolated_app_meter:next.isolated_app_meter,duck_mode:next.duck_mode,
        target_app_keys:next.target_app_keys,whitelist_app_keys:next.whitelist_app_keys,
      });
      operation=invoke<AppConfig>("set_ducking_config",{config:requested,expected:parameterContext(fresh)});
      duckingWrites.current.add(operation);
      const cfg=await operation;
      if(sequence===duckingWriteSequence.current) setConfig(cfg);
    } catch(error) {
      setErrorMsg(t(normalizeLang(config.language),"duckSaveError")+" "+String(error));
      void invoke<AppConfig>("get_app_config").then(setConfig).catch(()=>undefined);
    } finally {
      if(operation)duckingWrites.current.delete(operation);
      meterStore.invalidateAppMeter();
      duckingSourceBusy.current=false;setDuckingSourcePending(false);
    }
  };

  const handleSetIsolatedAppMeter = async (enabled: boolean) => {
    if (!config || duckingSourceBusy.current || !config.app_meter_config_generation ||
        !isApplicationTrigger(config.ducking.trigger_app_key) || (enabled && !config.ducking.enabled)) return;
    // Capture the exact visible source/context the user explicitly consented to.
    // A profile/source change while older slider requests finish must not grant a different lease.
    const expectedAppKey = config.ducking.trigger_app_key;
    const expectedConfigGeneration = config.app_meter_config_generation;
    const sequence = ++duckingWriteSequence.current;
    duckingSourceBusy.current = true;
    setDuckingSourcePending(true);
    meterStore.invalidateAppMeter();
    try {
      await parameterWriter.flush();
      await Promise.allSettled([...duckingWrites.current]);
      const cfg = await invoke<AppConfig>("set_isolated_app_meter", { expectedAppKey, expectedConfigGeneration, enabled });
      if (sequence === duckingWriteSequence.current) setConfig(cfg);
    } catch (error) {
      setErrorMsg(t(normalizeLang(config.language), "duckSaveError") + " " + String(error));
      void invoke<AppConfig>("get_app_config").then(setConfig).catch(()=>undefined);
    } finally {
      meterStore.invalidateAppMeter();
      duckingSourceBusy.current = false;
      setDuckingSourcePending(false);
    }
  };

  const handleHotkeysSave = async (bindings: HotkeyBinding[]) => {
    const cfg = await invoke<AppConfig>("set_hotkeys", { bindings });
    setConfig((prev) => prev ? { ...prev, hotkeys: cfg.hotkeys } : cfg);
  };

  const handleToggleDevicesSave = async (devices: ToggleDevicesConfig) => {
    const cfg = await invoke<AppConfig>("set_toggle_devices", { devices });
    setConfig((prev) => prev ? { ...prev, toggle_devices: cfg.toggle_devices } : cfg);
  };

  const handleAutoScenesSave = (autoScenes: AutoSceneConfig) => runSceneMutation(async () => {
    const generation = configEvents.current;
    const cfg = await invoke<AppConfig>("set_auto_scenes", { autoScenes });
    if (configEvents.current === generation) {
      setConfig((prev) => prev ? { ...prev, auto_scenes: cfg.auto_scenes } : cfg);
    }
  });

  const handleDismissGame = (process: GameProcessStatus) => runSceneMutation(async () => {
    const latest = latestGameStatus.current;
    const current = latest?.process;
    if (!config || !gameStatusIsCurrent(config.auto_scenes, config.active_profile_id, latest) || !canDismissGame(latest) ||
        !current || current.pid !== process.pid || current.started_at !== process.started_at ||
        current.exe_name !== process.exe_name) throw new Error(t(normalizeLang(config?.language), "gameCandidateChanged"));
    const generation = gameStatusEvents.current;
    const status = await invoke<GameModeStatus>("dismiss_game_candidate", { process });
    if (gameStatusEvents.current === generation) acceptGameStatus(status);
  });

  const handleSetProfileRoute = (
    profileId: string, appKey: string, outputDeviceId: string | null, remember: boolean,
  ) => runSceneMutation(async () => {
    const generation = configEvents.current;
    const cfg = await invoke<AppConfig>("set_profile_app_route", { profileId, appKey, outputDeviceId, remember });
    if (configEvents.current === generation) {
      setConfig((prev) => prev ? {
        ...prev,
        profiles: prev.profiles.map((profile) => profile.id === profileId ? {
          ...profile, app_output_routes: cfg.profiles.find((item) => item.id === profileId)?.app_output_routes,
        } : profile),
      } : cfg);
    }
  });

  const handleSetProfileFallback = (profileId: string, outputDeviceId: string | null) => runSceneMutation(async () => {
    const generation = configEvents.current;
    const cfg = await invoke<AppConfig>("set_profile_fallback_output", { profileId, outputDeviceId });
    if (configEvents.current === generation) {
      setConfig((prev) => prev ? {
        ...prev,
        profiles: prev.profiles.map((profile) => profile.id === profileId ? {
          ...profile, fallback_output_device_id: cfg.profiles.find((item) => item.id === profileId)?.fallback_output_device_id,
        } : profile),
      } : cfg);
    }
  });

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
  useEffect(() => { document.documentElement.lang = language; }, [language]);
  useEffect(() => {
    if (!isTauri()) return;
    let live=true;
    let sequence=0;
    const refresh=(explicit=false)=>{
      const request=++sequence;
      const started=performance.now();
      setRecoveryFreshness("loading");setRecoveryProofExpiresAt(0);
      void invoke<unknown>(explicit?"refresh_recovery_review":"get_recovery_review").then(raw=>{
        if(live&&request===sequence){setRecoveryRaw(raw);setRecoveryProofExpiresAt(explicit?started+8000:0);setRecoveryFreshness("ready");}
      }).catch(()=>{
        if(live&&request===sequence){setRecoveryFreshness("stale");}
      });
    };
    recoveryRefreshRef.current=refresh;
    const invalidate=()=>refresh(false);
    const unlisten=listen("recovery://changed",invalidate);
    void unlisten.then(invalidate).catch(invalidate);
    window.addEventListener("focus",invalidate);
    return()=>{
      live=false;
      window.removeEventListener("focus",invalidate);
      recoveryRefreshRef.current=()=>{};
      void unlisten.then(remove=>remove()).catch(()=>{});
    };
  },[]);
  // A successful null reply explicitly means the native recovery feature is disabled.
  const recoveryView=isTauri()&&recoveryRaw!==null?buildReadOnlyRecoveryView(recoveryRaw,language,recoveryFreshness):null;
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
      ?.exe_name ?? (config && gameStatusConfirmedActive(config.auto_scenes, config.active_profile_id, gameStatus)
        ? gameStatus?.process?.exe_name ?? null : null);

  return (
    <div data-design={appearance.design} className={(fusion ? "fusion-app " : "") + "h-screen w-screen bg-studio-bg text-studio-text flex flex-col overflow-x-hidden overflow-y-auto"} data-view={simpleMode ? "simple" : "studio"} lang={language}>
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
        simpleMode={simpleMode}
        onOpenStudio={toggleSimpleMode}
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

      {updateInfo && <UpdateBanner key={updateInfo.version} language={language} info={updateInfo} onDismiss={() => setUpdateInfo(null)} />}

      {doctorBannerFinding && !doctorOpen && (
        <div className="shrink-0 bg-studio-warn/15 border-b border-studio-warn px-3 py-1 text-[11px] text-studio-warn flex items-center justify-between gap-3">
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

      {showHeadphoneBanner && currentSuggestion && defaultOutputId && (
        <div className="shrink-0 bg-studio-accent/10 border-b border-studio-accent/60 px-3 py-1 text-[11px] text-studio-text flex items-center justify-between gap-2 flex-wrap">
          <span className="min-w-0 break-words">
            {t(language, "aeFound").replace("{model}", currentSuggestion.name)}
          </span>
          <span className="flex items-center gap-3 flex-wrap">
            <button type="button" className="font-semibold underline" onClick={() => {
              setShowHeadphoneBanner(false);
              handleHelpNavigate("dock:eq");
            }}>{t(language, "aeReview")}</button>
            <button type="button" className="underline disabled:opacity-50"
              disabled={eqPending > 0 || !currentEqStatus}
              onClick={() => void handleHeadphoneAction(defaultOutputId, { kind: "dismiss" })
                .then((status) => {
                  if (!status.error) setShowHeadphoneBanner(false);
                })
                .catch((error) => setErrorMsg(headphoneErrorText(language, error)))}>
              {t(language, "aeDismiss")}
            </button>
          </span>
        </div>
      )}

      {recoveryView&&(recoveryView.warning||recoveryVisited) && (
        <details className="shrink-0 border-b border-studio-warn bg-studio-warn/10 px-3 py-1 text-[11px] text-studio-warn" onToggle={e=>{const open=e.currentTarget.open;setRecoveryOpen(open);if(open)setRecoveryVisited(true);}}>
          <summary className="cursor-pointer" role="status">{language==="ru"?"Проверка восстановления звука":"Audio recovery review"}</summary>
          <div className="max-h-60 overflow-auto py-2">
            <p className="mb-2">{language==="ru"?"Если приложение осталось тихим или без звука, проверьте его в микшере Windows и вручную измените именно нужный регулятор. Старые значения могут быть неактуальны; не применяйте их вслепую. Для точных записей сначала обновите журнал и проверьте конкретную сессию.":"If an application remains quiet or muted, check it in Windows Mixer and manually adjust only the intended control. Historic hints may be stale; do not apply them blindly. For exact records, refresh the journal and review the specific session first."}</p>
            <RecoveryJournalReadOnly raw={recoveryRaw} lang={language} freshness={recoveryFreshness} onRefresh={()=>recoveryRefreshRef.current(true)} actions={recoveryActions} proofExpiresAt={recoveryProofExpiresAt} active={recoveryOpen}/>
          </div>
        </details>
      )}

      {noticeMsg && (
        <div role="status" className="shrink-0 bg-studio-warn/15 border-b border-studio-warn px-3 py-1 text-[11px] text-studio-warn flex items-center justify-between gap-3">
          <span className="min-w-0 break-words">{noticeMsg}</span>
          <button type="button" onClick={() => setNoticeMsg(null)} className="underline shrink-0">
            {language === "ru" ? "Скрыть" : "Dismiss"}
          </button>
        </div>
      )}

      {errorMsg && (
        <div role="alert" className="shrink-0 bg-studio-danger/15 border-b border-studio-danger px-3 py-1 text-[11px] mono-num text-studio-danger flex items-center justify-between gap-3">
          <span className="min-w-0 break-words">{errorMsg}</span>
          <button type="button" onClick={() => setErrorMsg(null)} className="underline shrink-0">
            {language === "ru" ? "Скрыть" : "Dismiss"}
          </button>
        </div>
      )}

      <div className={fusion ? "fusion-workspace" : "contents"}>
      <MixerGrid
        profileId={snapshot?.active_profile_id ?? null}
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
        hideSystemPending={hideSystemPending}
        hiddenApps={config?.hidden_apps ?? []}
        duckingTargetKeys={config?.ducking?.target_app_keys ?? []}
        duckingTriggerKey={config?.ducking?.trigger_app_key ?? "__mic__"}
        duckingEnabled={config?.ducking?.enabled === true}
        duckingIsolatedAppMeter={config?.ducking?.isolated_app_meter === true}
        appMeterConfigGeneration={config?.app_meter_config_generation}
        duckingSourcePending={duckingSourcePending}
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
          appMeterConfigGeneration={config.app_meter_config_generation}
          duckingSourcePending={duckingSourcePending}
          holdDuck={config.hold_duck ?? { enabled: false, modifiers: 0, vk: 0, shortcut_label: "" }}
          duckingActive={snapshot?.ducking_active ?? false}
          hotkeys={config.hotkeys}
          toggleDevices={config.toggle_devices}
          autoScenes={config.auto_scenes ?? { enabled: true, rules: [], active_rule_id: null }}
          gameStatus={gameStatus}
          sceneMutationPending={sceneMutationPending}
          routeStatuses={routeStatuses}
          onDismissGame={handleDismissGame}
          onSetProfileRoute={handleSetProfileRoute}
          onSetProfileFallback={handleSetProfileFallback}
          schedule={config.schedule ?? { enabled: true, rules: [] }}
          midiConfig={config.midi ?? { enabled: true, bindings: [] }}
          outputs={snapshot?.outputs ?? []}
          inputs={snapshot?.inputs ?? []}
          defaultOutputId={snapshot?.default_output_id ?? null}
          groups={snapshot?.groups ?? []}
          profiles={config.profiles}
          activeProfileId={config.active_profile_id ?? snapshot?.active_profile_id ?? null}
          eqConfig={config}
          outputEq={outputEq}
          eqAnyPending={eqPending > 0}
          eqApoEnabled={Boolean(config.eq_apo_enabled)}
          eqApoStatus={currentEqStatus}
          eqMutationPending={eqPending > 0 || !currentEqStatus}
          eqOutputGeneration={eqOutputGeneration}
          headphoneCorrection={currentCorrection}
          headphoneSuggestion={currentSuggestion}
          onHeadphoneAction={handleHeadphoneAction}
          perAppRoutingSupported={snapshot?.per_app_routing_supported ?? false}
          mirrorConfig={config.mirror}
          sidetoneConfig={config.sidetone}
          compactMode={compactMode}
          simpleMode={simpleMode === true}
          onDuckingChange={handleDuckingChange}
          onDuckingParameters={handleDuckingParameters}
          duckingParameterWriter={parameterWriter}
          duckingParameterContextKey={parameterContextKey(config)}
          onSetIsolatedAppMeter={handleSetIsolatedAppMeter}
          onHoldDuckSave={handleHoldDuckSave}
          onManualHoldDuck={handleManualHoldDuck}
          onHotkeysSave={handleHotkeysSave}
          onToggleDevicesSave={handleToggleDevicesSave}
          onAutoScenesSave={handleAutoScenesSave}
          onScheduleSave={handleScheduleSave}
          onMidiSave={handleMidiSave}
          onRouteAppOutput={handleRouteAppOutput}
          onSetEqApoEnabled={handleSetEqApoEnabled}
          onSaveProfileEqBands={handleSaveProfileEqBands}
          onRefreshEqApo={refreshEqApoStatus}
          onInstallEqApo={handleInstallEqApo}
          onOpenEqApoConfigurator={handleOpenEqApoConfigurator}
          onTestOsd={handleTestOsd}
          focusTab={dockFocus}
          onHelp={(tab) => setHelp({ article: DOCK_TAB_ARTICLE[tab] })}
        />
      )}

      </div>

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
        appearance={appearance}
        onSaveAppearance={commitAppearanceChoice}
        startMinimized={Boolean(config?.start_minimized)}
        autoRestoreOutput={config?.auto_restore_output ?? true}
        deviceAliases={deviceAliases}
        peakGuard={config?.peak_guard ?? { enabled: true, ceiling: 0.82, app_keys: [] }}
        remoteConfig={config?.remote ?? { enabled: false, port: 7420, pin: "" }}
        mirrorGeneration={config?.mirror_config_generation ?? null}
        sidetoneGeneration={config?.sidetone_config_generation ?? null}
        mirrorWriter={mirrorWriter}
        sidetoneWriter={sidetoneWriter}
        extraProfileId={config?.active_profile_id ?? null}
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
        independentEq={independentEq}
        onOpenOutputEq={() => {
          setSettingsOpen(false);
          if (compactMode) void handleToggleCompact();
          setDockFocus((prev) => ({ tab: "eq", seq: (prev?.seq ?? 0) + 1 }));
        }}
        eqApoEnabled={Boolean(config?.eq_apo_enabled)}
        eqApoStatus={currentEqStatus}
        eqMutationPending={eqPending > 0 || !currentEqStatus}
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
          appearance={appearance}
          config={config}
          snapshot={snapshot}
          onLanguageChange={async (lang) => {
            // The preference command also accepts aliases/startup. Preserve both
            // and do not show an unconfirmed language after a failed write.
            const current = latestConfigRef.current ?? config;
            const next = await invoke<AppConfig>("set_preferences", {
              language: lang, startMinimized: current.start_minimized ?? false,
              deviceAliases: current.device_aliases ?? {},
            });
            setConfig(next);
            if (next.language !== lang) throw Error(lang === "ru"
              ? "Не удалось сохранить язык." : "Could not save the language.");
          }}
          onSkip={handleSkipOnboarding}
          onCancel={() => {
            onboardingHandledThisSession.current = true;
            setWizardOpen(false);
          }}
          onComplete={handleCompleteOnboarding}
        />
      )}
    </div>
  );
}

const recoveryActions:RecoveryActionApi={
  prepare:args=>invoke<unknown>("prepare_recovery_review",args),
  confirm:args=>invoke<unknown>("confirm_recovery_review",args),
};

export default function App() {
  const mode = new URLSearchParams(window.location.search).get("window");
  if (mode === "osd") return <OsdOverlay />;
  if (mode === "flyout") return <TrayFlyout />;
  if (mode === "traymenu") return <TrayMenu />;
  if (mode === "hud") return <MiniHud />;
  return <MainMixerApp />;
}
