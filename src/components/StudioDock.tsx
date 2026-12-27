import { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  ChevronDown,
  ChevronUp,
  CircleHelp,
  Cpu,
  Keyboard,
  LayoutGrid,
  MicOff,
  Sliders,
  SlidersHorizontal,
} from "lucide-react";
import type {
  AppChannelGroup,
  AppConfig,
  AppLanguage,
  AudioDevice,
  AudioMirrorConfig,
  AudioProfile,
  AutoSceneConfig,
  DuckingConfig,
  EqApoActionResult,
  EqApoStatus,
  EqBandConfig,
  GameModeStatus,
  GameProcessStatus,
  ProfileRouteStatus,
  HeadphoneAction,
  HeadphoneCorrection,
  HeadphoneModel,
  HoldDuckShortcut,
  HotkeyBinding,
  MidiConfig,
  ScheduleConfig,
  SidetoneConfig,
  ToggleDevicesConfig,
} from "../types/audio";
import { t, tr } from "../lib/i18n";
import { appMeterStatusText, useAppMeterUiState } from "../lib/meterStore";
import type { DockTab } from "../lib/helpGuide";
import { AutoDuckingPanel } from "./AutoDuckingPanel";
import type { DuckingParameterWriter, DuckingParameterPatch } from "../lib/duckingParameters";
import { MascotFloor } from "./MascotFloor";
import { useReducedMotion } from "../lib/onboardingMotion";
import { useMascotPreference } from "../lib/mascotPreference";
import { HotkeysPanel } from "./HotkeysPanel";
import { AutoScenesPanel, gameStatusIsCurrent, gameStatusConfirmedActive } from "./AutoScenesPanel";
import { MidiPanel } from "./MidiPanel";
import { RoutingMatrixPanel } from "./RoutingMatrixPanel";
import { ParametricEqPanel } from "./ParametricEqPanel";
import { OutputEqWorkspace } from "./OutputEqWorkspace";
import { independentEqBadge, type OutputEqController } from "../lib/outputEq";

interface StudioDockProps {
  language: AppLanguage;
  deviceAliases: Record<string, string>;
  duckingConfig: DuckingConfig;
  appMeterConfigGeneration?: string;
  duckingSourcePending?: boolean;
  holdDuck: HoldDuckShortcut;
  duckingActive: boolean;
  hotkeys: HotkeyBinding[];
  toggleDevices: ToggleDevicesConfig;
  autoScenes: AutoSceneConfig;
  gameStatus: GameModeStatus | null;
  routeStatuses: ProfileRouteStatus[] | null;
  sceneMutationPending: boolean;
  onDismissGame: (process: GameProcessStatus) => Promise<void>;
  onSetProfileRoute: (profileId: string, appKey: string, outputDeviceId: string | null, remember: boolean) => Promise<void>;
  onSetProfileFallback: (profileId: string, outputDeviceId: string | null) => Promise<void>;
  schedule: ScheduleConfig;
  midiConfig: MidiConfig;
  outputs: AudioDevice[];
  inputs: AudioDevice[];
  defaultOutputId: string | null;
  groups: AppChannelGroup[];
  profiles: AudioProfile[];
  activeProfileId: string | null;
  eqConfig: AppConfig;
  outputEq: OutputEqController;
  eqAnyPending: boolean;
  eqApoEnabled: boolean;
  eqApoStatus: EqApoStatus | null;
  eqMutationPending: boolean;
  eqOutputGeneration: number;
  headphoneCorrection: HeadphoneCorrection | null;
  headphoneSuggestion: HeadphoneModel | null;
  onHeadphoneAction: (deviceId: string, action: HeadphoneAction) => Promise<EqApoStatus>;
  perAppRoutingSupported: boolean;
  mirrorConfig?: AudioMirrorConfig;
  sidetoneConfig?: SidetoneConfig;
  compactMode: boolean;
  /** Simple view: only Auto-Ducking and EQ; hotkeys, rules, MIDI and routing stay in Studio view. */
  simpleMode: boolean;
  onDuckingChange: (next: DuckingConfig) => void;
  onDuckingParameters?: (patch: DuckingParameterPatch, contextKey?:string) => void;
  duckingParameterWriter?: DuckingParameterWriter;
  duckingParameterContextKey?: string;
  onSetIsolatedAppMeter: (enabled: boolean) => void;
  onHoldDuckSave: (next: HoldDuckShortcut) => void;
  onManualHoldDuck: (hold: boolean) => void;
  onHotkeysSave: (next: HotkeyBinding[]) => Promise<void>;
  onToggleDevicesSave: (next: ToggleDevicesConfig) => Promise<void>;
  onAutoScenesSave: (next: AutoSceneConfig) => Promise<void>;
  onScheduleSave: (next: ScheduleConfig) => Promise<void>;
  onMidiSave: (next: MidiConfig) => void;
  onRouteAppOutput: (appKey: string, deviceId: string | null) => void;
  onSetEqApoEnabled: (enabled: boolean) => Promise<EqApoStatus>;
  onSaveProfileEqBands: (
    profileId: string,
    bands: EqBandConfig[],
    autoPreamp: boolean
  ) => Promise<EqApoStatus>;
  onRefreshEqApo: () => Promise<EqApoStatus>;
  onInstallEqApo: () => Promise<EqApoActionResult>;
  onOpenEqApoConfigurator: () => Promise<EqApoActionResult>;
  onTestOsd: () => void;
  /** Bumping `seq` opens `tab` and scrolls the dock into view (the guide's "Show me"). */
  focusTab?: { tab: DockTab; seq: number } | null;
  /** The "?" in the tab header: opens the guide article for the current tab. */
  onHelp?: (tab: DockTab) => void;
}

export function StudioDock({
  language,
  deviceAliases,
  duckingConfig,
  appMeterConfigGeneration,
  duckingSourcePending = false,
  holdDuck,
  duckingActive,
  hotkeys,
  toggleDevices,
  autoScenes,
  gameStatus,
  routeStatuses,
  sceneMutationPending,
  onDismissGame,
  onSetProfileRoute,
  onSetProfileFallback,
  schedule,
  midiConfig,
  outputs,
  inputs,
  defaultOutputId,
  groups,
  profiles,
  activeProfileId,
  eqConfig,
  outputEq,
  eqAnyPending,
  eqApoEnabled,
  eqApoStatus,
  eqMutationPending,
  eqOutputGeneration,
  headphoneCorrection,
  headphoneSuggestion,
  onHeadphoneAction,
  perAppRoutingSupported,
  mirrorConfig,
  sidetoneConfig,
  compactMode,
  simpleMode,
  onDuckingChange,
  onDuckingParameters,
  duckingParameterWriter,
  duckingParameterContextKey,
  onSetIsolatedAppMeter,
  onHoldDuckSave,
  onManualHoldDuck,
  onHotkeysSave,
  onToggleDevicesSave,
  onAutoScenesSave,
  onScheduleSave,
  onMidiSave,
  onRouteAppOutput,
  onSetEqApoEnabled,
  onSaveProfileEqBands,
  onRefreshEqApo,
  onInstallEqApo,
  onOpenEqApoConfigurator,
  onTestOsd,
  focusTab,
  onHelp,
}: StudioDockProps) {
  const mascotPreference = useMascotPreference();
  const mascotEnabled = !useReducedMotion() && mascotPreference;
  const [selectedOutputId, setSelectedOutputId] = useState<string | null>(null);
  const [studioTab, setStudioTab] = useState<DockTab>("ducking");
  const [simpleTab, setSimpleTab] = useState<"ducking" | "eq">("ducking");
  const [studioCollapsed, setStudioCollapsed] = useState(false);
  const [simpleCollapsed, setSimpleCollapsed] = useState(true);
  const tab = simpleMode ? simpleTab : studioTab;
  const collapsed = simpleMode ? simpleCollapsed : studioCollapsed;
  const setTab = (next: DockTab) => {
    if (simpleMode) {
      if (next === "ducking" || next === "eq") setSimpleTab(next);
    } else {
      setStudioTab(next);
    }
  };
  const setCollapsed = simpleMode ? setSimpleCollapsed : setStudioCollapsed;
  const openTab = (next: DockTab) => {
    setTab(next);
    setCollapsed(simpleMode && tab === next && !collapsed);
  };
  // Entering Simple always starts with the daily mixer in view. Do not lose the
  // open Studio tab or change any underlying feature settings.
  useLayoutEffect(() => {
    if (simpleMode) setSimpleCollapsed(true);
  }, [simpleMode]);
  const sectionRef = useRef<HTMLElement | null>(null);
  const dockBodyRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!focusTab) return;
    setTab(focusTab.tab);
    setCollapsed(false);
    // Wait a frame so a dock that was hidden (compact view) is laid out before scrolling to it.
    const id = requestAnimationFrame(() => sectionRef.current?.scrollIntoView({ block: "nearest", behavior: "smooth" }));
    return () => cancelAnimationFrame(id);
  }, [focusTab]);

  useEffect(() => {
    if (dockBodyRef.current) dockBodyRef.current.scrollTop = 0;
  }, [tab, collapsed]);

  const appMeterState = useAppMeterUiState({
    appKey: duckingConfig.trigger_app_key, enabled: duckingConfig.enabled,
    consented: duckingConfig.isolated_app_meter === true, pending: duckingSourcePending,
    configGeneration: appMeterConfigGeneration,
  });

  if (compactMode) {
    return null;
  }

  const activeHotkeyCount = hotkeys.filter((h) => h.enabled && h.vk !== 0).length;
  const activeRulesCount = autoScenes.rules.filter((r) => r.enabled).length;
  const gameCurrent = gameStatusIsCurrent(autoScenes, activeProfileId, gameStatus);
  const gameActive = gameStatusConfirmedActive(autoScenes, activeProfileId, gameStatus);
  const gamePending = gameCurrent && (gameStatus?.phase === "pending" || gameStatus?.phase === "entering" ||
    gameStatus?.phase === "restoring" || (gameStatus?.phase === "active" && !gameActive));
  const activeMidiCount = midiConfig.bindings.filter((b) => b.enabled).length;
  const simpleDuckStatus = !duckingConfig.enabled ? tr(language, "Off", "Выкл.") :
    duckingActive ? tr(language, "Ducking", "Приглушает") :
      appMeterState === "not_app" || appMeterState === "ready" ? tr(language, "On", "Вкл.") :
        appMeterState === "unavailable" || appMeterState === "ambiguous" || appMeterState === "consent_required" ?
          tr(language, "Check", "Проверить") : tr(language, "Waiting", "Ожидание");
  const independentEq = eqConfig.eq_scope === "per_output";
  const independentBadge = independentEq ? independentEqBadge(outputEq.status) : null;
  const eqConfigured = independentEq ? independentBadge === "verified" : Boolean(eqApoStatus?.installed && eqApoStatus.writable &&
    eqApoStatus.active_device_apo_enabled === true && !eqApoStatus.error &&
    defaultOutputId && eqApoStatus.output_id === defaultOutputId);
  const showingEqPending = independentEq ? eqAnyPending || outputEq.pending || !outputEq.status : eqMutationPending;
  const simpleEqStatus = !eqApoEnabled ? tr(language, "Off", "Выкл.") :
    showingEqPending ? tr(language, "Checking", "Проверка") :
      independentBadge === "verified" ? tr(language, "Filters verified", "Фильтры проверены") :
      independentBadge === "partial" ? tr(language, "Partially verified", "Частично проверено") :
      independentBadge === "unattached" ? tr(language, "Check outputs", "Проверить выходы") :
      independentBadge === "empty" ? tr(language, "No filters", "Нет фильтров") :
      eqConfigured ? tr(language, "On", "Вкл.") : tr(language, "Set up", "Настроить");

  return (
    <section ref={sectionRef} className={"bg-studio-strip border-t border-studio-border flex flex-col " +
      (collapsed ? "shrink-0" : "shrink min-h-[min(10rem,35vh)] max-h-[48vh]")}>
      {/* Tab Header */}
      <div className="px-3 py-1.5 flex items-center justify-between gap-2 flex-wrap border-b border-studio-border/80 shrink-0">
        <div className="flex items-center gap-1.5 flex-wrap min-w-0">
          <button
            type="button"
            onClick={() => openTab("ducking")}
            aria-expanded={tab === "ducking" && !collapsed}
            className={`flex items-center gap-1.5 px-2.5 ${simpleMode ? "py-2" : "py-1"} text-xs font-medium rounded border transition-colors ${
              tab === "ducking" && !collapsed
                ? "bg-studio-active border-studio-accent text-studio-text"
                : "bg-studio-bg border-studio-border text-studio-muted hover:text-studio-text"
            }`}
          >
            <MicOff className="w-3.5 h-3.5 text-studio-warn" />
            <span>{t(language, "dockDucking")}</span>
            {simpleMode && <span className="text-[11px] text-studio-muted">· {simpleDuckStatus}</span>}
            <span
              title={appMeterState === "not_app" ? undefined : appMeterStatusText(language, appMeterState)}
              aria-label={appMeterState === "not_app" ? undefined : appMeterStatusText(language, appMeterState)}
              className={`w-1.5 h-1.5 rounded-full ${
                duckingActive
                  ? "bg-studio-warn"
                  : duckingConfig.enabled
                    ? (appMeterState === "not_app" || appMeterState === "ready" ? "bg-studio-green" : "bg-studio-warn")
                    : "bg-studio-dim"
              }`}
            />
          </button>

          {!simpleMode && (
          <button
            type="button"
            onClick={() => {
              setTab("hotkeys");
              setCollapsed(false);
            }}
            className={`flex items-center gap-1.5 px-2.5 py-1 text-xs font-medium rounded border transition-colors ${
              tab === "hotkeys" && !collapsed
                ? "bg-studio-active border-studio-accent text-studio-text"
                : "bg-studio-bg border-studio-border text-studio-muted hover:text-studio-text"
            }`}
          >
            <Keyboard className="w-3.5 h-3.5 text-studio-accent" />
            <span>{t(language, "dockHotkeys")}</span>
            <span className="text-[10px] mono-num px-1 bg-studio-bg border border-studio-border rounded-sm text-studio-muted">
              {activeHotkeyCount}
            </span>
          </button>
          )}

          {!simpleMode && (
          <button
            type="button"
            onClick={() => {
              setTab("rules");
              setCollapsed(false);
            }}
            className={`flex items-center gap-1.5 px-2.5 py-1 text-xs font-medium rounded border transition-colors ${
              tab === "rules" && !collapsed
                ? "bg-studio-active border-studio-accent text-studio-text"
                : "bg-studio-bg border-studio-border text-studio-muted hover:text-studio-text"
            }`}
          >
            <Cpu className="w-3.5 h-3.5 text-studio-green" />
            <span>{t(language, "dockRules")}</span>
            <span
              className={`text-[10px] mono-num px-1 bg-studio-bg border rounded-sm ${
                autoScenes.active_rule_id || gameActive
                  ? "border-studio-green text-studio-green"
                  : gamePending ? "border-studio-warn text-studio-warn" : "border-studio-border text-studio-muted"
              }`}
            >
              {activeRulesCount}
            </span>
          </button>
          )}

          {!simpleMode && (
          <button
            type="button"
            onClick={() => {
              setTab("midi");
              setCollapsed(false);
            }}
            className={`flex items-center gap-1.5 px-2.5 py-1 text-xs font-medium rounded border transition-colors ${
              tab === "midi" && !collapsed
                ? "bg-studio-active border-studio-accent text-studio-text"
                : "bg-studio-bg border-studio-border text-studio-muted hover:text-studio-text"
            }`}
          >
            <Sliders className="w-3.5 h-3.5 text-studio-accent" />
            <span>{t(language, "dockMidi")}</span>
            <span className="text-[10px] mono-num px-1 bg-studio-bg border border-studio-border rounded-sm text-studio-muted">
              {activeMidiCount}
            </span>
          </button>
          )}

          {!simpleMode && (
          <button
            type="button"
            onClick={() => {
              setTab("matrix");
              setCollapsed(false);
            }}
            className={`flex items-center gap-1.5 px-2.5 py-1 text-xs font-medium rounded border transition-colors ${
              tab === "matrix" && !collapsed
                ? "bg-studio-active border-studio-accent text-studio-text"
                : "bg-studio-bg border-studio-border text-studio-muted hover:text-studio-text"
            }`}
          >
            <LayoutGrid className="w-3.5 h-3.5 text-studio-accent" />
            <span>{t(language, "dockMatrix")}</span>
            <span className="text-[10px] mono-num px-1 bg-studio-bg border border-studio-border rounded-sm text-studio-muted">
              {groups.filter((g) => g.is_active && !g.is_system_service).length}×{outputs.length}
            </span>
          </button>
          )}

          <button
            type="button"
            onClick={() => openTab("eq")}
            aria-expanded={tab === "eq" && !collapsed}
            className={`flex items-center gap-1.5 px-2.5 ${simpleMode ? "py-2" : "py-1"} text-xs font-medium rounded border transition-colors ${
              tab === "eq" && !collapsed
                ? "bg-studio-active border-studio-accent text-studio-text"
                : "bg-studio-bg border-studio-border text-studio-muted hover:text-studio-text"
            }`}
          >
            <SlidersHorizontal className="w-3.5 h-3.5 text-studio-accent" />
            <span>{t(language, "dockEq")}</span>
            {simpleMode && <span className="text-[11px] text-studio-muted">· {simpleEqStatus}</span>}
            {eqApoEnabled && (
              <span title={simpleEqStatus} aria-label={simpleEqStatus} className={`w-1.5 h-1.5 rounded-full inline-block ${eqConfigured && !showingEqPending ? "bg-studio-green" : "bg-studio-warn"}`} />
            )}
          </button>
        </div>

        <div className="flex items-center gap-1 shrink-0">
          {onHelp && (
            <button
              type="button"
              onClick={() => onHelp(tab)}
              title={t(language, "dockHelpTip")}
              aria-label={t(language, "dockHelpTip")}
              className="w-6 h-6 flex items-center justify-center rounded text-studio-muted hover:text-studio-accent hover:bg-studio-active"
            >
              <CircleHelp className="w-3.5 h-3.5" />
            </button>
          )}
          {(!simpleMode || !collapsed) && <button
            type="button"
            onClick={() => setCollapsed((c) => !c)}
            aria-expanded={!collapsed}
            aria-controls="flowmix-dock-controls"
            className="flex items-center gap-1 px-2 py-1 text-[11px] text-studio-muted hover:text-studio-text"
          >
            <span>{collapsed ? t(language, "dockExpand") : t(language, "dockCollapse")}</span>
            {collapsed ? <ChevronUp className="w-3.5 h-3.5" /> : <ChevronDown className="w-3.5 h-3.5" />}
          </button>}
        </div>
      </div>

      {!collapsed && (
        <div ref={dockBodyRef} id="flowmix-dock-controls" role="region" tabIndex={0}
          aria-label={language === "ru" ? "Настройки открытой вкладки" : "Open dock controls"}
          className="p-3 min-h-0 overflow-y-auto overscroll-contain focus-visible:outline focus-visible:outline-1 focus-visible:outline-studio-focus">
          {tab === "ducking" ? (
            <AutoDuckingPanel
              key={duckingParameterContextKey}
              mascotSlot={!simpleMode && mascotEnabled ? <MascotFloor language={language}/> : undefined}
              language={language}
              deviceAliases={deviceAliases}
              config={duckingConfig}
              appMeterConfigGeneration={appMeterConfigGeneration}
              configPending={duckingSourcePending}
              holdDuck={holdDuck}
              duckingActive={duckingActive}
              groups={groups}
              outputs={outputs}
              inputs={inputs}
              onChange={onDuckingChange}
              onChangeParameters={onDuckingParameters}
              parameterWriter={duckingParameterWriter}
              parameterContextKey={duckingParameterContextKey}
              onSetIsolatedAppMeter={onSetIsolatedAppMeter}
              onSaveHoldDuck={onHoldDuckSave}
              onManualHoldDuck={onManualHoldDuck}
            />
          ) : tab === "hotkeys" ? (
            <HotkeysPanel
              language={language}
              deviceAliases={deviceAliases}
              bindings={hotkeys}
              toggleDevices={toggleDevices}
              outputs={outputs}
              groups={groups}
              profiles={profiles}
              onSaveBindings={onHotkeysSave}
              onSaveToggleDevices={onToggleDevicesSave}
              onTestOsd={onTestOsd}
            />
          ) : tab === "rules" ? (
            <AutoScenesPanel
              language={language}
              config={autoScenes}
              schedule={schedule}
              profiles={profiles}
              groups={groups}
              activeProfileId={activeProfileId}
              outputs={outputs}
              deviceAliases={deviceAliases}
              gameStatus={gameStatus}
              sceneMutationPending={sceneMutationPending}
              onDismissGame={onDismissGame}
              onSetProfileFallback={onSetProfileFallback}
              onSave={onAutoScenesSave}
              onSaveSchedule={onScheduleSave}
            />
          ) : tab === "midi" ? (
            <MidiPanel
              language={language}
              config={midiConfig}
              groups={groups}
              profiles={profiles}
              onSave={onMidiSave}
            />
          ) : tab === "matrix" ? (
            <RoutingMatrixPanel
              language={language}
              deviceAliases={deviceAliases}
              outputs={outputs}
              defaultOutputId={defaultOutputId}
              groups={groups}
              perAppRoutingSupported={perAppRoutingSupported}
              mirrorConfig={mirrorConfig}
              sidetoneConfig={sidetoneConfig}
              profiles={profiles}
              activeProfileId={activeProfileId}
              routeStatuses={routeStatuses}
              sceneMutationPending={sceneMutationPending}
              onSetProfileRoute={onSetProfileRoute}
              onSetProfileFallback={onSetProfileFallback}
              onRouteAppOutput={onRouteAppOutput}
            />
          ) : (
            <OutputEqWorkspace
              language={language}
              config={eqConfig}
              activeProfileId={activeProfileId}
              outputs={outputs}
              defaultOutputId={defaultOutputId}
              selectedOutputId={selectedOutputId}
              setSelectedOutputId={setSelectedOutputId}
              aliases={deviceAliases}
              controller={outputEq}
              otherPending={eqAnyPending}
              onInstallEqApo={onInstallEqApo}
              onOpenEqApoConfigurator={onOpenEqApoConfigurator}
              legacyPanel={<ParametricEqPanel
              language={language}
              activeProfile={profiles.find((p) => p.id === activeProfileId) ?? null}
              eqApoEnabled={eqApoEnabled}
              eqApoStatus={eqApoStatus}
              eqMutationPending={eqMutationPending}
              outputGeneration={eqOutputGeneration}
              deviceId={defaultOutputId}
              deviceName={outputs.find((d) => d.id === defaultOutputId)?.name ?? null}
              correction={headphoneCorrection}
              suggestion={headphoneSuggestion}
              onHeadphoneAction={onHeadphoneAction}
              onSetEqApoEnabled={onSetEqApoEnabled}
              onSaveProfileEqBands={onSaveProfileEqBands}
              onRefreshEqApo={onRefreshEqApo}
              onInstallEqApo={onInstallEqApo}
              onOpenEqApoConfigurator={onOpenEqApoConfigurator}
              />}
            />
          )}
        </div>
      )}
    </section>
  );
}
