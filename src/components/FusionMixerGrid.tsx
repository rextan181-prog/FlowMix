import React, { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  ChevronDown,
  Layers,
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
import { ChannelStrip } from "./FusionChannelStrip";
import { BusStrip } from "./FusionBusStrip";
import "./mixer.css";
import { beginMixerGesture, mixerGestureActive } from "../lib/mixerGesture";
import { busKey, compactEndpoint, mixerBanks, observedRoute, reorderKeys } from "../lib/mixerBanks";
import { getDistinctDeviceDisplayLabels, t, tr } from "../lib/i18n";
import { serviceFilterState } from "../lib/serviceFilter";

interface MixerGridProps {
  profileId?: string | null;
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
  onToggleSimpleMode?: () => void;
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
  profileId,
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
  const [grouped, setGrouped] = useState(true);
  const [collapsed, setCollapsed] = useState<Set<string>>(() => new Set());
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
  }, [syncScrollOverflow, grouped, collapsed, groups.length, outputs.length, showBuses, compactMode, simpleMode, outputFilter, searchQuery]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing || document.querySelector('[aria-modal="true"]')) return;
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "f") {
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

  const outputLabels = getDistinctDeviceDisplayLabels(outputs, deviceAliases);
  const inputLabels = getDistinctDeviceDisplayLabels(inputs, deviceAliases);
  const routes = new Map(groups.map(g => [g.group_id, observedRoute(g, outputLabels, language)]));
  const byId = new Map(groups.map(g => [g.group_id, g]));
  const defaultId = outputs.find(dev => dev.is_default)?.id;
  const q = searchQuery.trim().toLowerCase();
  const visibleGroups = groups.filter(g => {
    if (outputFilter === "default" && g.is_active && !g.sessions.some(s => s.device_id === defaultId)) return false;
    return !q || [g.app_name, g.app_key, g.short_device_name, routes.get(g.group_id)?.label]
      .some(text => text?.toLowerCase().includes(q));
  });
  const devices = [...outputs, ...inputs];
  const busByKey = new Map(devices.map(d => [busKey(d), d]));
  const layout = {
    banks: mixerBanks(visibleGroups, routes, grouped),
    buses: devices.map(busKey),
    collapsed, grouped,
  };
  // Only freeze the spatial order. Values, permissions, actual routing and
  // missing targets always come from the live snapshot. A removed target
  // unmounts its own control and releases capture; its neighbours keep a slot.
  const latest = useRef(layout);
  const [held, setHeld] = useState<typeof layout | null>(null);
  useLayoutEffect(() => { latest.current = layout; });
  useLayoutEffect(() => {
    const update = () => setHeld(mixerGestureActive() ? latest.current : null);
    window.addEventListener("flowmix:mixer-gesture", update);
    return () => window.removeEventListener("flowmix:mixer-gesture", update);
  }, []);
  const view = held ?? layout;
  // Switch the same device bank to rows when columns would require a second
  // horizontal scrollbar. Keep the orientation fixed until the last drag ends.
  const main = useRef<HTMLElement>(null);
  const [deviceRows, setDeviceRows] = useState(false);
  const busCount = view.buses.length;
  useLayoutEffect(() => {
    const parent = main.current;
    if (!parent || simpleMode || !showBuses || !busCount || compactMode) return;
    const measure = () => {
      if (mixerGestureActive()) return;
      const w = parent.clientWidth;
      setDeviceRows(busCount > 3 || w < 790 || (busCount === 3 && w < 1090));
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(parent);
    window.addEventListener("flowmix:mixer-gesture", measure);
    return () => {
      observer.disconnect();
      window.removeEventListener("flowmix:mixer-gesture", measure);
    };
  }, [simpleMode, showBuses, compactMode, busCount]);
  const dragUnlock = useRef<(() => void) | null>(null);
  const endDrag = useCallback(() => {
    dragUnlock.current?.();
    dragUnlock.current = null;
    setDragKey(null);
    setDropTargetKey(null);
  }, []);
  useEffect(() => {
    window.addEventListener("blur", endDrag);
    return () => {
      window.removeEventListener("blur", endDrag);
      dragUnlock.current?.();
      dragUnlock.current = null;
    };
  }, [endDrag]);
  useEffect(() => {
    if (dragKey && !groups.some(g => g.app_key === dragKey)) endDrag();
  }, [groups, dragKey, endDrag]);
  useEffect(endDrag, [profileId, endDrag]);
  const toggleBank = (key: string) => setCollapsed(old => {
    const next = new Set(old);
    if (next.has(key)) next.delete(key);
    else next.add(key);
    return next;
  });
  const tint = (id?: string) => {
    if (!id) return "rgb(var(--studio-muted))";
    const index = outputs.findIndex(d => d.id === id);
    return index % 2 === 0 ? "rgb(var(--studio-accent))" : "rgb(var(--studio-warn))";
  };
  const columns = view.banks.map(bank =>
    view.grouped && view.collapsed.has(bank.route.key) ? "42px"
      : `repeat(${bank.members.length}, minmax(var(--mx-channel), 1fr))`).join(" ");
  const reorder = (from: string, to: string) => {
    if (from === to) return;
    const keys = groups.map(g => g.app_key);
    const order = reorderKeys(keys, from, to);
    if (order !== keys) onReorderChannels(order);
  };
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
    // Native horizontal and vertical scrolling take priority.
    if (e.ctrlKey || Math.abs(e.deltaX) >= Math.abs(e.deltaY) || mixerGestureActive()) return;
    if (Math.abs(e.deltaY) > Math.abs(e.deltaX) &&
        e.currentTarget.scrollHeight > e.currentTarget.clientHeight + 1) return;
    scrollRibbonHorizontally(e.deltaY);
  };

  return (
    <main ref={main} className={`mx-main ${simpleMode ? "mx-simple" : "mx-studio"} ${compactMode ? "mx-compact" : ""}`}>
      <div className="mx-tools">
        <h2>{tr(language, "Apps", "Приложения")}</h2>
        <span className="mx-total">{visibleGroups.length}</span>
        <select value={outputFilter} className="mx-filter"
          aria-label={tr(language, "Filter by output", "Выбор выхода для фильтра")}
          onChange={e => onChangeOutputFilter(e.target.value === "default" ? "default" : "all")}>
          <option value="all">{tr(language, "All outputs", "Все выходы")}</option>
          <option value="default">{tr(language, "Default output", "Основной выход")}</option>
        </select>
        <button type="button" className="mx-tool" onClick={() => setGrouped(v => !v)}
          aria-pressed={grouped} aria-label={tr(language, "Group by output", "Группировать по выходам")}
          title={grouped ? tr(language, "Flat list", "Обычный список") : tr(language, "Group by output", "Группировать по выходам")}>
          <Layers size={15} />
        </button>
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
            className={`mx-tool inline-flex items-center gap-1 px-2 py-1 text-[10px] font-medium rounded border transition-colors disabled:opacity-60 disabled:cursor-wait ${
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
        <div className="mx-search">
          <Search size={15} />
          <input ref={searchInputRef} type="text" value={searchQuery} autoComplete="off"
            onChange={e => onChangeSearchQuery(e.target.value)}
            onKeyDown={e => {
              if (e.key === "Escape" && !e.nativeEvent.isComposing && searchQuery) {
                e.preventDefault(); e.stopPropagation(); onChangeSearchQuery("");
              }
            }}
            placeholder={tr(language, "Search apps", "Поиск приложений")}
            aria-label={t(language, "filterPlaceholder")} aria-keyshortcuts="Control+f" title="Ctrl+F" />
          {searchQuery ? <button type="button" onClick={() => onChangeSearchQuery("")}
            aria-label={tr(language, "Clear search", "Очистить поиск")}><X size={14} /></button> : <kbd>Ctrl F</kbd>}
        </div>
          {/* Quick Recovery: Clear Solo / Unmute All */}
          {(hasSolo || hasMuted) && (
            <button
              type="button"
              onClick={onUnmuteAllApps}
              title={hasSolo ? t(language, "clearSolo") : t(language, "unmuteAll")}
              className={`mx-tool inline-flex items-center gap-1 px-2 py-1 text-[10px] mono-num font-semibold rounded border transition-colors ${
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
            <div ref={hiddenMenuRef} className="relative" onKeyDown={e => {
              if (e.key === "Escape" && hiddenMenuOpen && !e.nativeEvent.isComposing) {
                e.preventDefault(); e.stopPropagation(); setHiddenMenuOpen(false);
                hiddenMenuRef.current?.querySelector("button")?.focus();
              }
            }}>
              <button
                type="button"
                onClick={() => setHiddenMenuOpen((o) => !o)}
                aria-expanded={hiddenMenuOpen}
                title={t(language, "hiddenChannels")}
                className="mx-tool inline-flex items-center gap-1 px-2 py-1 text-[10px] mono-num font-medium rounded border bg-studio-strip border-studio-border text-studio-warn hover:border-studio-warn"
              >
                <EyeOff className="w-3 h-3" />
                <span>
                  {t(language, "hiddenBtn")} ({hiddenApps.length})
                </span>
              </button>

              {hiddenMenuOpen && (
                <div className="mx-hidden absolute right-0 top-full mt-1 z-50 w-56 bg-studio-active border border-studio-border rounded p-1.5 shadow-2xl">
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

        {!simpleMode && !compactMode && (
          <button type="button" className="mx-tool" aria-pressed={showBuses} onClick={onToggleShowBuses}
            title={t(language, "busesTitle")} aria-label={t(language, "busesTitle")}>
            <Speaker size={15} /><span>{tr(language, "Buses", "Шины")}</span>
          </button>
        )}
        <button type="button" className="mx-tool" onClick={onToggleCompact}
          title={t(language, compactMode ? "expand" : "compact")}
          aria-label={t(language, compactMode ? "expand" : "compact")} aria-pressed={compactMode}>
          {compactMode ? <Maximize2 size={15} /> : <Minimize2 size={15} />}
        </button>
      </div>

      <div className="mx-area">
        {!view.banks.length ? (
          <div className="mx-empty">
            {outputFilter === "default" ? t(language, "emptyDefault") : t(language, "emptyAll")}
          </div>
        ) : (
          <div className="relative flex-1 min-h-0 min-w-0 flex items-stretch">
            <div ref={ribbonRef}
              onWheel={simpleMode ? undefined : handleRibbonWheel}
              onScroll={simpleMode ? undefined : syncScrollOverflow}
              tabIndex={0} role="region" aria-label={t(language, "channelsTitle")}
              className="mx-apps" data-grouped={view.grouped}
              style={simpleMode ? undefined : { gridTemplateColumns: columns }}
            >
              {view.banks.flatMap(bank => {
                const { members, route } = bank;
                const folded = view.grouped && view.collapsed.has(route.key);
                const label = compactEndpoint(route.label);
                const header = view.grouped ? (
                  <button key={"header:" + route.key} type="button" className="mx-heading"
                    style={{ color: tint(route.id), gridColumn: simpleMode ? undefined : "span " + (folded ? 1 : members.length) }}
                    title={route.label} aria-expanded={!folded} onClick={() => toggleBank(route.key)}>
                    <ChevronDown size={14} />
                    <span>{label}</span>
                    <small>{members.length}</small>
                  </button>
                ) : null;
                const strips = members.map((id, index) => {
                  const grp = byId.get(id);
                  const actual = routes.get(id);
                  const previous = byId.get(members[index - 1]);
                  const next = byId.get(members[index + 1]);
                  return (
                    <div key={"strip:" + id} className="mx-slot" hidden={folded}
                      data-last={members.length - 1 === index}
                      style={{ "--mx-tint": tint(actual?.id) } as React.CSSProperties}>
                      {grp && actual && (
                        <ChannelStrip
                          profileId={profileId}
                          route={actual}
                          outputLabels={outputLabels}
                          onMoveEarlier={previous ? () => reorder(grp.app_key, previous.app_key) : undefined}
                          onMoveLater={next ? () => reorder(grp.app_key, next.app_key) : undefined}
                          key={grp.group_id}
                          simple={simpleMode}
                          language={language}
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
                            dragUnlock.current?.();
                            dragUnlock.current = beginMixerGesture();
                            setDragKey(grp.app_key);
                            setDropTargetKey(null);
                          }}
                          onDragOver={e => {
                            if (!dragKey || !members.some(key => byId.get(key)?.app_key === dragKey)) return;
                            e.preventDefault();
                            setDropTargetKey(grp.app_key);
                          }}
                          onDrop={() => {
                            if (dragKey && members.some(key => byId.get(key)?.app_key === dragKey)) {
                              reorder(dragKey, grp.app_key);
                            }
                            endDrag();
                          }}
                          onDragEnd={endDrag}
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
                      )}
                    </div>
                  );
                });
                return [header, ...strips];
              })}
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
        {!compactMode && !simpleMode && showBuses && view.buses.length > 0 && (
          <aside className="mx-buses" data-rows={deviceRows} style={{ "--rows": view.buses.length, "--mx-device-count": Math.min(3, view.buses.length) } as React.CSSProperties}>
            <div className="mx-heading"><Speaker size={14} /><span>{t(language, "busesTitle")}</span><small>{view.buses.length}</small></div>
            <div ref={busRibbonRef} tabIndex={0} role="region" aria-label={t(language, "busesTitle")} className="mx-bus-list">
              {view.buses.map(key => {
                const dev = busByKey.get(key);
                if (!dev) return <div className="mx-bus" key={key} />;
                const input = dev.flow === "capture";
                return <BusStrip row={deviceRows} key={key} language={language} device={dev} profileId={profileId}
                  label={(input ? inputLabels : outputLabels).get(dev.id) ?? dev.name}
                  color={input ? "rgb(var(--studio-green))" : tint(dev.id)}
                  onSelectDefault={onSelectBusDefault} onVolume={onBusVolume} onMute={onBusMute} />;
              })}
            </div>
          </aside>
        )}
      </div>
    </main>
  );
}
