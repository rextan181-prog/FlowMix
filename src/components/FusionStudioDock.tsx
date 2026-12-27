import { DockDivider } from "./DockDivider";
import { useState, useEffect } from "react";
import { InspectorPage, useInspectorNavigation } from "./InspectorNavigation";
import { useReducedMotion } from "../lib/onboardingMotion";
import {
  ChevronRight, ChevronDown, Maximize2, Minimize2,
  CircleHelp,
  Cpu,
  Keyboard,
  LayoutGrid,
  AudioLines,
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
  const nav = useInspectorNavigation(simpleMode, compactMode, focusTab);
  const { tab, open } = nav;
  const [maximized, setMaximized] = useState(false);
  useEffect(() => { if (!open) setMaximized(false); }, [open]);
  const enlarge = maximized && open;
  const sizeLabel = enlarge ? tr(language, "Show mixer", "Показать микшер") : tr(language, "Expand panel", "Развернуть панель");
  const mascotPreferred = useMascotPreference();
  const reduced = useReducedMotion();
  const mascotEnabled = open && mascotPreferred && !reduced;
  const [selectedOutputId, setSelectedOutputId] = useState<string | null>(null);

  const appMeterState = useAppMeterUiState({
    appKey: duckingConfig.trigger_app_key, enabled: duckingConfig.enabled,
    consented: duckingConfig.isolated_app_meter === true, pending: duckingSourcePending,
    configGeneration: appMeterConfigGeneration,
  });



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

  const labels: Record<DockTab, string> = {
    ducking: t(language, "dockDucking"), eq: t(language, "dockEq"), matrix: t(language, "dockMatrix"),
    hotkeys: t(language, "dockHotkeys"), rules: t(language, "dockRules"), midi: t(language, "dockMidi"),
  };
  const icons = { ducking: AudioLines, eq: SlidersHorizontal, matrix: LayoutGrid, hotkeys: Keyboard, rules: Cpu, midi: Sliders };
  const tools: DockTab[] = simpleMode ? ["ducking", "eq"] : ["ducking", "eq", "hotkeys", "rules", "midi", "matrix"];
  const badges: Record<DockTab, string | number> = {
    ducking: simpleDuckStatus, eq: simpleMode || eqApoEnabled ? simpleEqStatus : "",
    hotkeys: activeHotkeyCount, rules: activeRulesCount, midi: activeMidiCount,
    matrix: groups.filter((g) => g.is_active && !g.is_system_service).length + "×" + outputs.length,
  };
  const tones = {
    ducking: duckingActive ? "live" : duckingConfig.enabled && appMeterState !== "ready" && appMeterState !== "not_app"
      ? "attention" : duckingConfig.enabled ? "live" : "",
    eq: !eqApoEnabled ? "" : eqConfigured && !showingEqPending ? "live" : "attention",
    rules: autoScenes.active_rule_id || gameActive ? "live" : gamePending ? "attention" : "",
    hotkeys: "", midi: "", matrix: "",
  };
  return (
    <section className="fm-dock" ref={nav.section} hidden={compactMode}>
      <nav className="fm-tools" aria-label={tr(language, "Mixer tools", "Инструменты микшера")}>
        {tools.map((item) => {
          const Icon = icons[item];
          const hint = item === "ducking" && appMeterState !== "not_app"
            ? appMeterStatusText(language, appMeterState) : labels[item];
          return (
            <button key={item} type="button" title={hint} aria-expanded={open && tab === item}
              aria-label={labels[item]} data-tool={item} aria-controls="flowmix-dock-controls"
              onClick={(event) => nav.navigate(item, undefined, event.currentTarget)}>
              <Icon size={16}/>
              <span>{labels[item]}</span>
              {badges[item] !== "" && <small data-tone={tones[item]}>{badges[item]}</small>}
              {simpleMode && <ChevronRight className="fm-tip" size={15}/>}
            </button>
          );
        })}
      </nav>
      <div className="fm-drawer" data-open={open} data-max={enlarge} data-tool={tab}>
        <aside ref={nav.panel} className="fm-inspector" aria-label={labels[tab]} tabIndex={-1}>
          <div className="fm-inspector-top">
            <strong>{labels[tab]}</strong>
            <button type="button" aria-label={sizeLabel} title={sizeLabel} aria-pressed={enlarge}
              className="fm-maximize" onClick={() => setMaximized(!maximized)}>
              {enlarge ? <Minimize2 size={16}/> : <Maximize2 size={16}/>}
              <span>{enlarge ? tr(language, "Mixer", "К микшеру") : tr(language, "Expand", "Развернуть")}</span>
            </button>
            {onHelp && <button type="button" title={t(language, "dockHelpTip")} aria-label={t(language, "dockHelpTip")}
              onClick={() => onHelp(tab)}><CircleHelp size={16}/></button>}
            <button type="button" aria-label={t(language, "dockCollapse")} title={t(language, "dockCollapse")}
              onClick={() => nav.navigate(tab, false)}><ChevronDown className="fm-collapse" size={18}/></button>
          </div>
          <div ref={nav.body} onScroll={nav.remember} id="flowmix-dock-controls" role="region" tabIndex={0}
            aria-label={tr(language, "Tool settings", "Параметры инструмента")}>
            <InspectorPage active={open && tab === "ducking"} current={tab === "ducking"}>
              <AutoDuckingPanel
                active={open}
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
            </InspectorPage>
            <InspectorPage active={open && tab === "hotkeys"} current={tab === "hotkeys"}>
              <HotkeysPanel
                active={open}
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
            </InspectorPage>
            <InspectorPage active={open && tab === "rules"} current={tab === "rules"} keep>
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
            </InspectorPage>
            <InspectorPage active={open && tab === "midi"} current={tab === "midi"}>
              <MidiPanel
                active={open}
                language={language}
                config={midiConfig}
                groups={groups}
                profiles={profiles}
                onSave={onMidiSave}
              />
            </InspectorPage>
            <InspectorPage active={open && tab === "matrix"} current={tab === "matrix"} keep>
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
            </InspectorPage>
            <InspectorPage active={open && tab === "eq"} current={tab === "eq"} keep>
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
            </InspectorPage>
          </div>
        </aside>
        <DockDivider language={language} />
      </div>
    </section>
  );
}
