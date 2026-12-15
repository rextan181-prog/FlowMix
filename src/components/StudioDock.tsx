import { useEffect, useRef, useState } from "react";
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
  AppLanguage,
  AudioDevice,
  AudioMirrorConfig,
  AudioProfile,
  AutoSceneConfig,
  DuckingConfig,
  EqApoActionResult,
  EqApoStatus,
  EqBandConfig,
  HoldDuckShortcut,
  HotkeyBinding,
  MidiConfig,
  ScheduleConfig,
  SidetoneConfig,
  ToggleDevicesConfig,
} from "../types/audio";
import { t } from "../lib/i18n";
import type { DockTab } from "../lib/helpGuide";
import { AutoDuckingPanel } from "./AutoDuckingPanel";
import { HotkeysPanel } from "./HotkeysPanel";
import { AutoScenesPanel } from "./AutoScenesPanel";
import { MidiPanel } from "./MidiPanel";
import { RoutingMatrixPanel } from "./RoutingMatrixPanel";
import { ParametricEqPanel } from "./ParametricEqPanel";

interface StudioDockProps {
  language: AppLanguage;
  deviceAliases: Record<string, string>;
  duckingConfig: DuckingConfig;
  holdDuck: HoldDuckShortcut;
  duckingActive: boolean;
  hotkeys: HotkeyBinding[];
  toggleDevices: ToggleDevicesConfig;
  autoScenes: AutoSceneConfig;
  schedule: ScheduleConfig;
  midiConfig: MidiConfig;
  outputs: AudioDevice[];
  inputs: AudioDevice[];
  defaultOutputId: string | null;
  groups: AppChannelGroup[];
  profiles: AudioProfile[];
  activeProfileId: string | null;
  eqApoEnabled: boolean;
  eqApoStatus: EqApoStatus | null;
  perAppRoutingSupported: boolean;
  mirrorConfig?: AudioMirrorConfig;
  sidetoneConfig?: SidetoneConfig;
  compactMode: boolean;
  /** Simple view: only Auto-Ducking and EQ; hotkeys, rules, MIDI and routing stay in Studio view. */
  simpleMode: boolean;
  onDuckingChange: (next: DuckingConfig) => void;
  onHoldDuckSave: (next: HoldDuckShortcut) => void;
  onManualHoldDuck: (hold: boolean) => void;
  onHotkeysSave: (next: HotkeyBinding[]) => void;
  onToggleDevicesSave: (next: ToggleDevicesConfig) => void;
  onAutoScenesSave: (next: AutoSceneConfig) => void;
  onScheduleSave: (next: ScheduleConfig) => void;
  onMidiSave: (next: MidiConfig) => void;
  onRouteAppOutput: (appKey: string, deviceId: string | null) => void;
  onSetEqApoEnabled: (enabled: boolean) => void;
  onSaveProfileEqBands: (
    profileId: string,
    bands: EqBandConfig[],
    autoPreamp: boolean
  ) => void;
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
  holdDuck,
  duckingActive,
  hotkeys,
  toggleDevices,
  autoScenes,
  schedule,
  midiConfig,
  outputs,
  inputs,
  defaultOutputId,
  groups,
  profiles,
  activeProfileId,
  eqApoEnabled,
  eqApoStatus,
  perAppRoutingSupported,
  mirrorConfig,
  sidetoneConfig,
  compactMode,
  simpleMode,
  onDuckingChange,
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
  const [chosenTab, setTab] = useState<DockTab>("ducking");
  const tab = simpleMode && chosenTab !== "ducking" && chosenTab !== "eq" ? "ducking" : chosenTab;
  const [collapsed, setCollapsed] = useState(false);
  const sectionRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    if (!focusTab) return;
    setTab(focusTab.tab);
    setCollapsed(false);
    // Wait a frame so a dock that was hidden (compact view) is laid out before scrolling to it.
    const id = requestAnimationFrame(() => sectionRef.current?.scrollIntoView({ block: "nearest", behavior: "smooth" }));
    return () => cancelAnimationFrame(id);
  }, [focusTab]);

  if (compactMode) {
    return null;
  }

  const activeHotkeyCount = hotkeys.filter((h) => h.enabled && h.vk !== 0).length;
  const activeRulesCount = autoScenes.rules.filter((r) => r.enabled).length;
  const activeMidiCount = midiConfig.bindings.filter((b) => b.enabled).length;

  return (
    <section ref={sectionRef} className="bg-studio-strip border-t border-studio-border shrink-0">
      {/* Tab Header */}
      <div className="px-3 py-1.5 flex items-center justify-between border-b border-studio-border/80">
        <div className="flex items-center gap-1.5 flex-wrap">
          <button
            type="button"
            onClick={() => {
              setTab("ducking");
              setCollapsed(false);
            }}
            className={`flex items-center gap-1.5 px-2.5 py-1 text-xs font-medium rounded border transition-colors ${
              tab === "ducking" && !collapsed
                ? "bg-studio-active border-studio-accent text-studio-text"
                : "bg-studio-bg border-studio-border text-studio-muted hover:text-studio-text"
            }`}
          >
            <MicOff className="w-3.5 h-3.5 text-studio-warn" />
            <span>{t(language, "dockDucking")}</span>
            <span
              className={`w-1.5 h-1.5 rounded-full ${
                duckingActive
                  ? "bg-studio-warn"
                  : duckingConfig.enabled
                    ? "bg-studio-green"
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
                autoScenes.active_rule_id
                  ? "border-studio-green text-studio-green"
                  : "border-studio-border text-studio-muted"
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
            onClick={() => {
              setTab("eq");
              setCollapsed(false);
            }}
            className={`flex items-center gap-1.5 px-2.5 py-1 text-xs font-medium rounded border transition-colors ${
              tab === "eq" && !collapsed
                ? "bg-studio-active border-studio-accent text-studio-text"
                : "bg-studio-bg border-studio-border text-studio-muted hover:text-studio-text"
            }`}
          >
            <SlidersHorizontal className="w-3.5 h-3.5 text-studio-accent" />
            <span>{t(language, "dockEq")}</span>
            {eqApoEnabled && (
              <span className="w-1.5 h-1.5 rounded-full bg-studio-green inline-block" />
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
          <button
            type="button"
            onClick={() => setCollapsed((c) => !c)}
            className="flex items-center gap-1 px-2 py-1 text-[11px] text-studio-muted hover:text-studio-text"
          >
            <span>{collapsed ? t(language, "dockExpand") : t(language, "dockCollapse")}</span>
            {collapsed ? <ChevronUp className="w-3.5 h-3.5" /> : <ChevronDown className="w-3.5 h-3.5" />}
          </button>
        </div>
      </div>

      {!collapsed && (
        <div className="p-3">
          {tab === "ducking" ? (
            <AutoDuckingPanel
              language={language}
              deviceAliases={deviceAliases}
              config={duckingConfig}
              holdDuck={holdDuck}
              duckingActive={duckingActive}
              groups={groups}
              outputs={outputs}
              inputs={inputs}
              onChange={onDuckingChange}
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
              onRouteAppOutput={onRouteAppOutput}
            />
          ) : (
            <ParametricEqPanel
              language={language}
              activeProfile={profiles.find((p) => p.id === activeProfileId) ?? null}
              eqApoEnabled={eqApoEnabled}
              eqApoStatus={eqApoStatus}
              onSetEqApoEnabled={onSetEqApoEnabled}
              onSaveProfileEqBands={onSaveProfileEqBands}
              onRefreshEqApo={onRefreshEqApo}
              onInstallEqApo={onInstallEqApo}
              onOpenEqApoConfigurator={onOpenEqApoConfigurator}
            />
          )}
        </div>
      )}
    </section>
  );
}
