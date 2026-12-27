import React, { useCallback, useEffect, useRef, useState } from "react";
import {
  ChevronLeft,
  ChevronRight,
  Eye,
  EyeOff,
  Filter,
  Maximize2,
  Minimize2,
  RotateCcw,
  Search,
  Speaker,
  Volume2,
  X,
} from "lucide-react";
import type {
  AppChannelGroup,
  AppLanguage,
  AudioDevice,
  DeviceFlow,
  HiddenAppConfig,
} from "../types/audio";
import { ChannelStrip } from "./ChannelStrip";
import { BusStrip } from "./BusStrip";
import { t, tr } from "../lib/i18n";
import { serviceFilterState } from "../lib/serviceFilter";

interface MixerGridProps {
  language: AppLanguage;
  deviceAliases: Record<string, string>;
  groups: AppChannelGroup[];
  outputs: AudioDevice[];
  inputs: AudioDevice[];
  perAppRoutingSupported: boolean;
  outputFilter: "all" | "default";
  searchQuery: string;
  compactMode: boolean;
  simpleMode: boolean;
  showBuses: boolean;
  hideSystemApps: boolean;
  hideSystemPending?: boolean;
  hiddenApps: HiddenAppConfig[];
  duckingTargetKeys: string[];
  duckingTriggerKey: string;
  duckingEnabled: boolean;
  duckingIsolatedAppMeter: boolean;
  appMeterConfigGeneration?: string;
  duckingSourcePending?: boolean;
  onChangeOutputFilter: (filter: "all" | "default") => void;
  onChangeSearchQuery: (q: string) => void;
  onToggleCompact: () => void;
  onToggleShowBuses: () => void;
  onToggleSimpleMode: () => void;
  onToggleHideSystem: (hide: boolean) => void;
  onUnhideApp: (appKey: string) => void;
  onUnhideAll: () => void;
  onUnmuteAllApps: () => void;
  onReorderChannels: (order: string[]) => void;
  onAppVolume: (appKey: string, volume: number) => void;
  onAppBalance: (appKey: string, balance: number) => void;
  onSessionVolume: (sessionId: string, volume: number) => void;
  onAppMute: (appKey: string, muted: boolean) => void;
  onSessionMute: (sessionId: string, muted: boolean) => void;
  onAppSolo: (appKey: string, solo: boolean) => void;
  onTogglePin: (appKey: string, pinned: boolean) => void;
  onToggleLock: (appKey: string, locked: boolean) => void;
  onToggleDcaGroup: (appKey: string, group: string | null) => void;
  onTogglePeakGuard: (appKey: string, guarded: boolean) => void;
  onHideApp: (appKey: string, appName: string) => void;
  onRouteAppOutput: (appKey: string, deviceId: string | null) => void;
  onSelectBusDefault: (deviceId: string, flow: DeviceFlow) => void;
  onBusVolume: (deviceId: string, flow: DeviceFlow, volume: number) => void;
  onBusMute: (deviceId: string, flow: DeviceFlow, muted: boolean) => void;
}

function reorderKeys(allKeys: string[], fromKey: string, toKey: string): string[] {
  const fromIdx = allKeys.indexOf(fromKey);
  const toIdx = allKeys.indexOf(toKey);
  if (fromIdx === -1 || toIdx === -1 || fromIdx === toIdx) {
    return allKeys;
  }
  const next = [...allKeys];
  const [moved] = next.splice(fromIdx, 1);
  next.splice(toIdx, 0, moved);
  return next;
}

export function MixerGrid({
  language,
  deviceAliases,
  groups,
  outputs,
  inputs,
  perAppRoutingSupported,
  outputFilter,
  searchQuery,
  compactMode,
  simpleMode,
  showBuses,
  hideSystemApps,
  hideSystemPending = false,
  hiddenApps,
  duckingTargetKeys,
  duckingTriggerKey,
  duckingEnabled,
  duckingIsolatedAppMeter,
  appMeterConfigGeneration,
  duckingSourcePending = false,
  onChangeOutputFilter,
  onChangeSearchQuery,
  onToggleCompact,
  onToggleShowBuses,
  onToggleSimpleMode,
  onToggleHideSystem,
  onUnhideApp,
  onUnhideAll,
  onUnmuteAllApps,
  onReorderChannels,
  onAppVolume,
  onAppBalance,
  onSessionVolume,
  onAppMute,
  onSessionMute,
  onAppSolo,
  onTogglePin,
  onToggleLock,
  onToggleDcaGroup,
  onTogglePeakGuard,
  onHideApp,
  onRouteAppOutput,
  onSelectBusDefault,
  onBusVolume,
  onBusMute,
}: MixerGridProps) {
  const [hiddenMenuOpen, setHiddenMenuOpen] = useState(false);
  const [dragKey, setDragKey] = useState<string | null>(null);
  const [dropTargetKey, setDropTargetKey] = useState<string | null>(null);
  const [canScrollLeft, setCanScrollLeft] = useState(false);
  const [canScrollRight, setCanScrollRight] = useState(false);

  const ribbonRef = useRef<HTMLDivElement | null>(null);
  const busRibbonRef = useRef<HTMLDivElement | null>(null);
  const hiddenMenuRef = useRef<HTMLDivElement | null>(null);
  const searchInputRef = useRef<HTMLInputElement | null>(null);

  const syncScrollOverflow = useCallback(() => {
    const el = ribbonRef.current;
    if (!el) {
      setCanScrollLeft(false);
      setCanScrollRight(false);
      return;
    }
    const left = el.scrollLeft > 4;
    const right = el.scrollLeft + el.clientWidth < el.scrollWidth - 4;
    setCanScrollLeft((prev) => (prev === left ? prev : left));
    setCanScrollRight((prev) => (prev === right ? prev : right));
  }, []);

  useEffect(() => {
    syncScrollOverflow();
    const el = ribbonRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(syncScrollOverflow);
    ro.observe(el);
    return () => ro.disconnect();
  }, [syncScrollOverflow, groups.length, showBuses, compactMode, simpleMode, outputFilter, searchQuery]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented || document.querySelector('[aria-modal="true"]')) return;
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "f" && !compactMode) {
        e.preventDefault();
        searchInputRef.current?.focus();
        searchInputRef.current?.select();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [compactMode]);

  useEffect(() => {
    if (!hiddenMenuOpen) return;
    const onDown = (e: MouseEvent) => {
      if (hiddenMenuRef.current && !hiddenMenuRef.current.contains(e.target as Node)) {
        setHiddenMenuOpen(false);
      }
    };
    window.addEventListener("mousedown", onDown);
    return () => window.removeEventListener("mousedown", onDown);
  }, [hiddenMenuOpen]);

  const q = searchQuery.trim().toLowerCase();
  const byOutput =
    outputFilter === "default"
      ? groups.filter((g) => g.is_default_device || !g.is_active)
      : groups;
  const visibleGroups = q
    ? byOutput.filter(
        (g) =>
          g.app_name.toLowerCase().includes(q) ||
          g.app_key.toLowerCase().includes(q) ||
          g.short_device_name.toLowerCase().includes(q)
      )
    : byOutput;
  const serviceFilter = serviceFilterState(hideSystemApps, hideSystemPending);

  const hasSolo = groups.some((g) => g.is_soloed);
  const hasMuted = groups.some((g) => g.is_muted);
  const duckTargetSet = new Set(duckingTargetKeys);

  const scrollRibbonHorizontally = (deltaY: number) => {
    const el = ribbonRef.current;
    if (!el || Math.abs(deltaY) < 0.1) return;
    el.scrollLeft += deltaY;
  };

  const handleRibbonWheel = (e: React.WheelEvent<HTMLDivElement>) => {
    // At very small sizes the ribbon may also scroll vertically; leave vertical
    // wheel input native in that case. Existing per-fader wheel handlers still win.
    if (Math.abs(e.deltaY) > Math.abs(e.deltaX) &&
        e.currentTarget.scrollHeight > e.currentTarget.clientHeight + 1) return;
    const dominant = Math.abs(e.deltaY) >= Math.abs(e.deltaX) ? e.deltaY : e.deltaX;
    scrollRibbonHorizontally(dominant);
  };

  // Prioritize default & active capture device alongside all render outputs in I/O Buses
  const defaultInputDev = inputs.find((d) => d.is_default) ?? inputs[0];
  const busDevices: AudioDevice[] = defaultInputDev ? [...outputs, defaultInputDev] : outputs;

  return (
    <main className="w-full min-w-0 min-h-min flex-1 bg-studio-bg p-3 overflow-hidden flex flex-col">
      {/* Header Bar */}
      <div className="w-full min-w-0 flex items-center justify-between gap-2 mb-2 shrink-0 flex-wrap">
        <div className="flex items-center gap-2 min-w-0 flex-wrap">
          <span className="text-[11px] font-semibold uppercase tracking-wider text-studio-muted">
            {t(language, "channelsTitle")}
          </span>
          <span className="text-[11px] mono-num px-1.5 py-0.5 bg-studio-strip border border-studio-border rounded text-studio-text">
            {visibleGroups.length}
          </span>

          {/* Multi-output vs Current OUT Filter */}
          <div className="inline-flex items-center bg-studio-strip border border-studio-border rounded p-0.5 ml-1">
            <button
              type="button"
              onClick={() => onChangeOutputFilter("all")}
              className={`px-2 py-0.5 text-[10px] font-medium rounded-sm transition-colors ${
                outputFilter === "all"
                  ? "bg-studio-active text-studio-accent border border-studio-border"
                  : "text-studio-muted hover:text-studio-text border border-transparent"
              }`}
            >
              {t(language, "allOutputs")}
            </button>
            <button
              type="button"
              onClick={() => onChangeOutputFilter("default")}
              className={`px-2 py-0.5 text-[10px] font-medium rounded-sm transition-colors ${
                outputFilter === "default"
                  ? "bg-studio-active text-studio-accent border border-studio-border"
                  : "text-studio-muted hover:text-studio-text border border-transparent"
              }`}
            >
              {t(language, "currentOutOnly")}
            </button>
          </div>

          {/* Background Service Filter */}
          <button
            type="button"
            onClick={() => onToggleHideSystem(serviceFilter.nextHide)}
            disabled={serviceFilter.disabled}
            aria-busy={hideSystemPending}
            aria-pressed={serviceFilter.pressed}
            aria-label={tr(language, "Hide background services", "Скрывать фоновые службы")}
            title={tr(language,
              "Only background system/driver services. Windows System Sounds stays visible.",
              "Только фоновые службы системы и драйверов. Системные звуки Windows останутся видимыми.") + (!hideSystemApps && !visibleGroups.some((g) => g.is_system_service)
              ? tr(language, " No matching service channels in the current view.", " В текущем списке нет таких каналов.") : "")}
            className={`inline-flex items-center gap-1 px-2 py-1 text-[10px] font-medium rounded border transition-colors disabled:opacity-60 disabled:cursor-wait ${
              hideSystemApps
                ? "bg-studio-active border-studio-accent/60 text-studio-accent"
                : "bg-studio-strip border-studio-border text-studio-muted hover:text-studio-text"
            }`}
          >
            <Filter className="w-3 h-3" />
            <span>{serviceFilter.action === "pending" ? tr(language, "Applying…", "Применение…") :
              serviceFilter.action === "show" ? tr(language, "Show services", "Показать службы") :
                tr(language, "Hide services", "Скрыть службы")}</span>
          </button>

          {/* Search Channels */}
          {!compactMode && (
            <div className="relative flex items-center bg-studio-strip border border-studio-border focus-within:border-studio-accent rounded px-2 py-0.5">
              <Search className="w-3 h-3 text-studio-dim shrink-0 mr-1.5" />
              <input
                ref={searchInputRef}
                type="text"
                value={searchQuery}
                onChange={(e) => onChangeSearchQuery(e.target.value)}
                placeholder={t(language, "filterPlaceholder")}
                title="Ctrl+F"
                className="w-24 focus:w-36 transition-[width] bg-transparent text-[11px] text-studio-text placeholder:text-studio-dim focus:outline-none"
              />
              {searchQuery && (
                <button
                  type="button"
                  onClick={() => onChangeSearchQuery("")}
                  className="ml-1 text-studio-dim hover:text-studio-text"
                >
                  <X className="w-3 h-3" />
                </button>
              )}
            </div>
          )}

          {/* Quick Recovery: Clear Solo / Unmute All */}
          {(hasSolo || hasMuted) && (
            <button
              type="button"
              onClick={onUnmuteAllApps}
              className={`inline-flex items-center gap-1 px-2 py-1 text-[10px] mono-num font-semibold rounded border transition-colors ${
                hasSolo
                  ? "bg-studio-accent/10 border-studio-accent text-studio-accent hover:bg-studio-accent/10"
                  : "bg-studio-danger/10 border-studio-danger/60 text-studio-danger hover:border-studio-danger"
              }`}
            >
              <Volume2 className="w-3 h-3" />
              <span>{hasSolo ? t(language, "clearSolo") : t(language, "unmuteAll")}</span>
            </button>
          )}

          {/* Hidden Apps Restore Menu */}
          {hiddenApps.length > 0 && (
            <div ref={hiddenMenuRef} className="relative">
              <button
                type="button"
                onClick={() => setHiddenMenuOpen((o) => !o)}
                className="inline-flex items-center gap-1 px-2 py-1 text-[10px] mono-num font-medium rounded border bg-studio-strip border-studio-border text-studio-warn hover:border-studio-warn"
              >
                <EyeOff className="w-3 h-3" />
                <span>
                  {t(language, "hiddenBtn")} ({hiddenApps.length})
                </span>
              </button>

              {hiddenMenuOpen && (
                <div className="absolute left-0 top-full mt-1 z-50 w-56 bg-studio-active border border-studio-border rounded p-1.5 shadow-2xl">
                  <div className="flex items-center justify-between px-1.5 pb-1 mb-1 border-b border-studio-border">
                    <span className="text-[10px] uppercase tracking-wider text-studio-muted">
                      {t(language, "hiddenChannels")}
                    </span>
                    <button
                      type="button"
                      onClick={() => {
                        setHiddenMenuOpen(false);
                        onUnhideAll();
                      }}
                      className="text-[10px] text-studio-accent hover:underline inline-flex items-center gap-0.5"
                    >
                      <RotateCcw className="w-2.5 h-2.5" />
                      <span>{t(language, "showAll")}</span>
                    </button>
                  </div>
                  <div className="max-h-48 overflow-y-auto flex flex-col gap-0.5">
                    {hiddenApps.map((item) => (
                      <div
                        key={item.app_key}
                        className="flex items-center justify-between gap-2 px-1.5 py-1 rounded-sm hover:bg-studio-strip"
                      >
                        <span className="text-[11px] text-studio-text truncate">
                          {item.app_name}
                        </span>
                        <button
                          type="button"
                          onClick={() => {
                            onUnhideApp(item.app_key);
                            if (hiddenApps.length <= 1) setHiddenMenuOpen(false);
                          }}
                          className="inline-flex items-center gap-1 px-1.5 py-0.5 text-[10px] bg-studio-bg border border-studio-border rounded-sm text-studio-accent hover:border-studio-accent shrink-0"
                        >
                          <Eye className="w-2.5 h-2.5" />
                          <span>{t(language, "restore")}</span>
                        </button>
                      </div>
                    ))}
                  </div>
                </div>
              )}
            </div>
          )}
        </div>

        <div className="flex items-center gap-2 ml-auto shrink-0 min-w-0 max-w-full flex-wrap justify-end">
          {!compactMode && !simpleMode && (
            <span className="hidden 2xl:inline text-[11px] text-studio-dim mono-num">
              {t(language, "dragHint")}
            </span>
          )}

          {!compactMode && (
            <div
              role="radiogroup"
              aria-label={t(language, "viewModeLabel")}
              className="inline-flex rounded border border-studio-border overflow-hidden text-[11px] font-medium"
            >
              {([false, true] as const).map((studio) => {
                const active = simpleMode !== studio;
                return (
                  <button
                    key={String(studio)}
                    type="button"
                    role="radio"
                    aria-checked={active}
                    onClick={() => {
                      if (!active) onToggleSimpleMode();
                    }}
                    title={t(language, studio ? "viewStudioTip" : "viewSimpleTip")}
                    className={`px-2.5 py-1 transition-colors ${
                      active
                        ? "bg-studio-active text-studio-accent"
                        : "bg-studio-strip text-studio-muted hover:text-studio-text"
                    }`}
                  >
                    {t(language, studio ? "viewStudio" : "viewSimple")}
                  </button>
                );
              })}
            </div>
          )}

          {!compactMode && !simpleMode && (
            <button
              type="button"
              onClick={onToggleShowBuses}
              className={`inline-flex items-center gap-1.5 px-2.5 py-1 text-[11px] font-medium rounded border transition-colors ${
                showBuses
                  ? "bg-studio-active border-studio-accent/70 text-studio-accent"
                  : "bg-studio-strip border-studio-border text-studio-muted hover:text-studio-text hover:border-studio-dim"
              }`}
            >
              <Speaker className="w-3 h-3" />
              <span>{t(language, "busesBtn")}</span>
            </button>
          )}

          <button
            type="button"
            onClick={onToggleCompact}
            className={`inline-flex items-center gap-1.5 px-2.5 py-1 text-[11px] font-medium rounded border transition-colors ${
              compactMode
                ? "bg-studio-active border-studio-accent text-studio-accent"
                : "bg-studio-strip border-studio-border text-studio-muted hover:text-studio-text hover:border-studio-dim"
            }`}
          >
            {compactMode ? (
              <>
                <Maximize2 className="w-3 h-3" />
                <span>{t(language, "expand")}</span>
              </>
            ) : (
              <>
                <Minimize2 className="w-3 h-3" />
                <span>{t(language, "compact")}</span>
              </>
            )}
          </button>
        </div>
      </div>

      {/* Main Studio Area: Software App Channels (Left) + Hardware I/O Buses (Right) */}
      {/* Give Simple a usable floor below its wrapping header. Size containment
          prevents the intrinsic height of all rows from expanding the main;
          the actual list remains an independently scrolling flex child. */}
      <div
        style={simpleMode ? { contain: "size" } : undefined}
        className={"flex-1 w-full min-w-0 flex items-stretch gap-3 overflow-hidden " +
          (simpleMode ? "min-h-[180px]" : "min-h-[366px]")}
      >
        {visibleGroups.length === 0 ? (
          <div className="flex-1 min-w-0 border border-dashed border-studio-border rounded flex items-center justify-center text-xs text-studio-muted px-4 text-center">
            {outputFilter === "default" ? t(language, "emptyDefault") : t(language, "emptyAll")}
          </div>
        ) : (
          <div className="relative flex-1 min-h-0 min-w-0 flex items-stretch overflow-hidden">
            <div
              ref={ribbonRef}
              onWheel={simpleMode ? undefined : handleRibbonWheel}
              onScroll={simpleMode ? undefined : syncScrollOverflow}
              tabIndex={0} role="region" aria-label={t(language, "channelsTitle")}
              className={`flex-1 min-h-0 min-w-0 flex items-stretch gap-2 pb-1.5 ${simpleMode ? "flex-col overflow-y-auto overflow-x-hidden pr-1" : "overflow-auto"}`}
            >
              {visibleGroups.map((grp) => (
                <ChannelStrip
                  key={grp.group_id}
                  simple={simpleMode}
                  language={language}
                  deviceAliases={deviceAliases}
                  group={grp}
                  isDuckTarget={duckTargetSet.has(grp.app_key)}
                  isDuckTrigger={duckingTriggerKey === grp.app_key}
                  duckingEnabled={duckingEnabled}
                  duckingIsolatedAppMeter={duckingIsolatedAppMeter}
                  appMeterConfigGeneration={appMeterConfigGeneration}
                  duckingSourcePending={duckingSourcePending}
                  outputs={outputs}
                  perAppRoutingSupported={perAppRoutingSupported}
                  isDragging={dragKey === grp.app_key}
                  isDropTarget={dropTargetKey === grp.app_key && dragKey !== grp.app_key}
                  onDragStart={() => {
                    setDragKey(grp.app_key);
                    setDropTargetKey(null);
                  }}
                  onDragOver={(e) => {
                    e.preventDefault();
                    if (dragKey && dragKey !== grp.app_key) {
                      setDropTargetKey(grp.app_key);
                    }
                  }}
                  onDrop={() => {
                    if (dragKey && dragKey !== grp.app_key) {
                      const fullKeys = groups.map((g) => g.app_key);
                      const nextOrder = reorderKeys(fullKeys, dragKey, grp.app_key);
                      onReorderChannels(nextOrder);
                    }
                    setDragKey(null);
                    setDropTargetKey(null);
                  }}
                  onDragEnd={() => {
                    setDragKey(null);
                    setDropTargetKey(null);
                  }}
                  onScrollRibbon={scrollRibbonHorizontally}
                  onAppVolume={onAppVolume}
                  onAppBalance={onAppBalance}
                  onSessionVolume={onSessionVolume}
                  onAppMute={onAppMute}
                  onSessionMute={onSessionMute}
                  onAppSolo={onAppSolo}
                  onTogglePin={onTogglePin}
                  onToggleLock={onToggleLock}
                  onToggleDcaGroup={onToggleDcaGroup}
                  onTogglePeakGuard={onTogglePeakGuard}
                  onHideApp={onHideApp}
                  onRouteAppOutput={onRouteAppOutput}
                />
              ))}
            </div>

            {!simpleMode && canScrollLeft && (
              <div className="pointer-events-none absolute inset-y-0 left-0 w-7 bg-gradient-to-r from-studio-bg to-transparent flex items-center justify-start">
                <button
                  type="button"
                  onClick={() => scrollRibbonHorizontally(-260)}
                  aria-label={tr(language, "Scroll left", "Прокрутить влево")}
                  className="pointer-events-auto ml-0.5 w-5 h-10 rounded-sm bg-studio-strip/95 border border-studio-border text-studio-muted hover:text-studio-accent hover:border-studio-accent flex items-center justify-center shadow-lg"
                >
                  <ChevronLeft className="w-3.5 h-3.5" />
                </button>
              </div>
            )}

            {!simpleMode && canScrollRight && (
              <div className="pointer-events-none absolute inset-y-0 right-0 w-8 bg-gradient-to-l from-studio-bg via-studio-bg/80 to-transparent flex items-center justify-end">
                <button
                  type="button"
                  onClick={() => scrollRibbonHorizontally(260)}
                  aria-label={tr(language, "Scroll right", "Прокрутить вправо")}
                  className="pointer-events-auto mr-0.5 w-5 h-10 rounded-sm bg-studio-strip/95 border border-studio-border text-studio-muted hover:text-studio-accent hover:border-studio-accent flex items-center justify-center shadow-lg"
                >
                  <ChevronRight className="w-3.5 h-3.5" />
                </button>
              </div>
            )}
          </div>
        )}

        {/* Right Side: Hardware / Virtual I/O Buses (TotalMix Matrix Feel) */}
        {!compactMode && !simpleMode && showBuses && busDevices.length > 0 && (
          // Preserve the usual 384px desktop cap, but never let a densely
          // populated bus ribbon consume the entire app-channel area.
          <aside className="shrink-0 min-w-0 max-w-[min(384px,45%)] min-h-0 overflow-hidden border-l-2 border-studio-border pl-3 flex flex-col">
            <div className="text-[10px] font-semibold uppercase tracking-wider text-studio-muted mb-1.5 pr-2 flex items-center justify-between gap-1 shrink-0 min-w-0">
              <span className="min-w-0 truncate" title={t(language, "busesTitle")}>{t(language, "busesTitle")}</span>
              <span className="mono-num px-1 bg-studio-bg border border-studio-border rounded-sm text-studio-dim shrink-0">
                {busDevices.length}
              </span>
            </div>
            <div
              ref={busRibbonRef}
              tabIndex={0} role="region" aria-label={t(language, "busesTitle")}
              className="flex-1 min-w-0 min-h-0 flex items-stretch gap-2 overflow-auto pb-1.5"
            >
              {busDevices.map((dev) => (
                <BusStrip
                  key={dev.id}
                  language={language}
                  deviceAliases={deviceAliases}
                  device={dev}
                  onSelectDefault={onSelectBusDefault}
                  onVolume={onBusVolume}
                  onMute={onBusMute}
                />
              ))}
            </div>
          </aside>
        )}
      </div>
    </main>
  );
}
