import React, { useEffect, useRef, useState } from "react";
import {
  Check,
  ChevronDown,
  EyeOff,
  GripHorizontal,
  Link2,
  Lock,
  MoreHorizontal,
  Pin,
  RotateCcw,
  Shield,
  Unlock,
  Volume2,
  X,
} from "lucide-react";
import type { AppChannelGroup, AppLanguage, AudioDevice } from "../types/audio";
import { PeakMeterCanvas } from "./PeakMeterCanvas";
import { HorizontalStudioFader, VerticalStudioFader } from "./StudioFader";
import { appMeterStatusText, appVolumeDbString, formatPercent, useAppMeterView } from "../lib/meterStore";
import { getDeviceDisplayName, getDistinctDeviceDisplayLabels, getShortDeviceDisplayName, t, tr } from "../lib/i18n";
import { useAppIcon } from "../lib/iconStore";
import type { ReactNode } from "react";

interface ChannelStripProps {
  language: AppLanguage;
  deviceAliases: Record<string, string>;
  group: AppChannelGroup;
  isDuckTarget?: boolean;
  isDuckTrigger?: boolean;
  duckingEnabled?: boolean;
  duckingIsolatedAppMeter?: boolean;
  appMeterConfigGeneration?: string;
  duckingSourcePending?: boolean;
  outputs: AudioDevice[];
  perAppRoutingSupported: boolean;
  /** Simple rows: fader, level and mute only; the rest stays in the ⋯ menu and Studio view. */
  simple?: boolean;
  isDragging: boolean;
  isDropTarget: boolean;
  onDragStart: () => void;
  onDragOver: (e: React.DragEvent<HTMLDivElement>) => void;
  onDrop: () => void;
  onDragEnd: () => void;
  onScrollRibbon: (deltaY: number) => void;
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
}

export function ChannelStrip({
  language,
  deviceAliases,
  group,
  isDuckTarget = false,
  isDuckTrigger = false,
  duckingEnabled = false,
  duckingIsolatedAppMeter = false,
  appMeterConfigGeneration,
  duckingSourcePending = false,
  outputs,
  perAppRoutingSupported,
  simple = false,
  isDragging,
  isDropTarget,
  onDragStart,
  onDragOver,
  onDrop,
  onDragEnd,
  onScrollRibbon,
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
}: ChannelStripProps) {
  const [routeMenuOpen, setRouteMenuOpen] = useState(false);
  const [sessionsOpen, setSessionsOpen] = useState(false);
  const [sessionsAlignRight, setSessionsAlignRight] = useState(false);
  const [simplePopupPos, setSimplePopupPos] = useState<{ left: number; top: number; maxHeight: number } | null>(null);
  const [contextPos, setContextPos] = useState<{ x: number; y: number } | null>(null);
  const [editingVol, setEditingVol] = useState(false);
  const [draftVol, setDraftVol] = useState("");
  const editingVolRef = useRef(false);
  const volumeReadoutRef = useRef<HTMLDivElement | null>(null);

  const cardRef = useRef<HTMLDivElement | null>(null);
  const routeMenuRef = useRef<HTMLDivElement | null>(null);
  const sessionsRef = useRef<HTMLDivElement | null>(null);
  const contextRef = useRef<HTMLDivElement | null>(null);
  const peakReadoutRef = useRef<HTMLSpanElement | null>(null);

  const volumeLabel = tr(language, `Volume: ${group.app_name}`, `\u0413\u0440\u043e\u043c\u043a\u043e\u0441\u0442\u044c: ${group.app_name}`);
  const beginVolumeEdit = () => {
    if (group.is_locked || editingVolRef.current) return;
    editingVolRef.current = true;
    setDraftVol(String(Math.round(group.volume * 100)));
    setEditingVol(true);
  };
  const finishVolumeEdit = (commit: boolean, returnFocus = false) => {
    if (!editingVolRef.current) return;
    editingVolRef.current = false;
    setEditingVol(false);
    if (commit && !group.is_locked) {
      const parsed = Number.parseFloat(draftVol.replace("%", "").trim());
      if (!Number.isNaN(parsed)) {
        onAppVolume(group.app_key, Math.max(0, Math.min(100, parsed)) / 100);
      }
    }
    if (returnFocus) requestAnimationFrame(() => volumeReadoutRef.current?.focus({ preventScroll: true }));
  };

  const hasMultiple = group.sessions.length > 1;
  const canRoute =
    perAppRoutingSupported && group.is_active && group.app_key !== "__system_sounds__";

  useEffect(() => {
    if (!routeMenuOpen && !sessionsOpen && !contextPos) return;

    const onDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (routeMenuOpen && routeMenuRef.current && !routeMenuRef.current.contains(target)) {
        setRouteMenuOpen(false);
      }
      if (sessionsOpen && sessionsRef.current && !sessionsRef.current.contains(target)) {
        setSessionsOpen(false);
      }
      if (contextPos && contextRef.current && !contextRef.current.contains(target)) {
        setContextPos(null);
      }
    };

    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setRouteMenuOpen(false);
        setSessionsOpen(false);
        setContextPos(null);
      }
    };

    const onScroll = (e: Event) => {
      if (!simple && !contextPos) return;
      const target = e.target;
      if (target instanceof Node && (routeMenuRef.current?.contains(target) ||
        sessionsRef.current?.contains(target) || contextRef.current?.contains(target))) return;
      setRouteMenuOpen(false);
      setSessionsOpen(false);
      setContextPos(null);
    };
    window.addEventListener("scroll", onScroll, true);
    window.addEventListener("resize", onScroll);
    window.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("scroll", onScroll, true);
      window.removeEventListener("resize", onScroll);
      window.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [routeMenuOpen, sessionsOpen, contextPos, simple]);

  useEffect(() => {
    setRouteMenuOpen(false);
    setSessionsOpen(false);
    setContextPos(null);
  }, [simple]);

  const handleHeaderWheel = (e: React.WheelEvent<HTMLDivElement>) => {
    if (simple || routeMenuOpen || sessionsOpen || contextPos) return;
    const dominant = Math.abs(e.deltaY) >= Math.abs(e.deltaX) ? e.deltaY : e.deltaX;
    if (Math.abs(dominant) > 0) {
      e.stopPropagation();
      onScrollRibbon(dominant);
    }
  };

  const handleBodyWheel = (e: React.WheelEvent<HTMLDivElement>) => {
    if (routeMenuOpen || sessionsOpen || contextPos) return;
    e.stopPropagation();
    if (group.is_locked) {
      return;
    }
    const step = e.shiftKey ? 0.05 : 0.02;
    const next = Math.max(0, Math.min(1, group.volume + (e.deltaY < 0 ? step : -step)));
    onAppVolume(group.app_key, next);
  };

  const handleContextMenu = (e: React.MouseEvent<HTMLDivElement>) => {
    e.preventDefault();
    e.stopPropagation();
    const menuW = 196;
    const menuH = 260;
    const x = Math.min(e.clientX, Math.max(8, window.innerWidth - menuW - 8));
    const y = Math.min(e.clientY, Math.max(8, window.innerHeight - menuH - 8));
    setRouteMenuOpen(false);
    setSessionsOpen(false);
    setContextPos({ x, y });
  };

  // Simple rows scroll vertically. A viewport-positioned menu avoids clipping
  // the existing route and session controls at the last visible row.
  const positionSimplePopup = (anchor: HTMLElement, width: number, height: number) => {
    const rect = anchor.getBoundingClientRect();
    const below = window.innerHeight - rect.bottom - 12;
    const above = rect.top - 12;
    const openBelow = below >= height || below >= above;
    const maxHeight = Math.max(48, Math.min(height, openBelow ? below : above));
    setSimplePopupPos({
      left: Math.max(8, Math.min(rect.left, window.innerWidth - width - 8)),
      top: openBelow ? rect.bottom + 4 : Math.max(8, rect.top - maxHeight - 4),
      maxHeight,
    });
  };
  const openSessionsPopover = (e: React.MouseEvent<HTMLButtonElement>) => {
    if (simple && !sessionsOpen) positionSimplePopup(e.currentTarget, 288, 340);
    if (!sessionsOpen && cardRef.current) {
      const rect = cardRef.current.getBoundingClientRect();
      setSessionsAlignRight(rect.left + 292 > window.innerWidth);
    }
    setRouteMenuOpen(false);
    setContextPos(null);
    setSessionsOpen((o) => !o);
  };

  const outputLabels = getDistinctDeviceDisplayLabels(outputs, deviceAliases);
  const outputLabel = outputLabels.get(group.device_id);
  const outputBase = outputs.find(dev => dev.id === group.device_id);
  const duplicateOutput = outputBase && outputLabel !== getDeviceDisplayName(outputBase, deviceAliases);
  const shortBadge = getShortDeviceDisplayName(
    group.device_id,
    group.short_device_name,
    deviceAliases
  );
  const deviceBadgeText =
    group.device_count > 1 ? `${shortBadge} +${group.device_count - 1}` : (duplicateOutput ? outputLabel ?? shortBadge : shortBadge);

  const meterSelection = {
    appKey: isDuckTrigger ? group.app_key : "__mic__",
    enabled: duckingEnabled, consented: duckingIsolatedAppMeter, pending: duckingSourcePending,
    configGeneration: appMeterConfigGeneration,
  };
  const { state: appMeterState, lease: appMeterLease } = useAppMeterView(meterSelection);
  const appMeterReady = isDuckTrigger && appMeterState === "ready" && appMeterLease !== null;
  const suppressUnverifiedPeak = isDuckTrigger && (duckingEnabled || duckingSourcePending) && !appMeterReady;
  const triggerStatusText = appMeterStatusText(language, appMeterState);
  const statusLedColor = group.is_muted
    ? "bg-studio-danger"
    : group.is_ducked
      ? "bg-studio-warn"
      : appMeterReady
        ? "bg-studio-green"
        : suppressUnverifiedPeak
          ? "bg-studio-warn"
          : group.is_active
          ? "bg-studio-accent"
          : "bg-studio-border";

  return (
    <div
      ref={cardRef}
      onDragOver={onDragOver}
      onDrop={(e) => {
        e.preventDefault();
        onDrop();
      }}
      onContextMenu={handleContextMenu}
      className={`relative shrink-0 bg-studio-strip border rounded transition-colors select-none ${simple ? "w-full min-w-0 flex flex-wrap items-center gap-x-3 gap-y-1.5 px-2.5 py-2" : "w-[124px] min-h-[336px] flex flex-col gap-1 p-1.5 pt-2"} ${
        isDropTarget
          ? "border-studio-accent ring-1 ring-studio-accent/50"
          : group.is_soloed
            ? "border-studio-accent"
            : group.is_ducked
              ? "border-studio-warn"
              : group.is_locked
                ? "border-studio-control"
                : "border-studio-border"
      } ${isDragging ? "opacity-65" : "opacity-100"}`}
    >
      {/* Top 2px Status LED Bar */}
      <div className={`absolute inset-x-0 top-0 h-[2px] rounded-t pointer-events-none ${statusLedColor}`} />

      {/* Header: Pin + Active Flags on left, Drag Grip + Badge + More on right */}
      <div
        onWheel={handleHeaderWheel}
        className={simple ? "flex flex-1 basis-[172px] min-w-0 flex-wrap items-center gap-1.5" : "shrink-0 flex flex-col items-center gap-1"}
      >
        <div className={simple ? "order-3 flex items-center gap-1 shrink-0" : "w-full flex items-center justify-between gap-0.5"}>
          <div className="flex items-center gap-0.5">
            {(!simple || group.is_pinned) && (
            <button
              type="button"
              onClick={() => onTogglePin(group.app_key, !group.is_pinned)}
              title={group.is_pinned ? t(language, "unpinApp") : t(language, "pinToAll")}
              className={`p-0.5 rounded border transition-colors ${
                group.is_pinned
                  ? "bg-studio-active border-studio-accent text-studio-accent"
                  : "border-transparent text-studio-dim hover:text-studio-text"
              }`}
            >
              <Pin className="w-3 h-3" />
            </button>
            )}

            {group.is_locked && (
              <button
                type="button"
                onClick={() => onToggleLock(group.app_key, false)}
                title={t(language, "unlockVol")}
                className="p-0.5 rounded border bg-studio-warn/10 border-studio-warn/70 text-studio-warn"
              >
                <Lock className="w-2.5 h-2.5" />
              </button>
            )}

            {group.is_peak_guarded && (
              <button
                type="button"
                onClick={() => onTogglePeakGuard(group.app_key, false)}
                title={t(language, "peakGuardOn")}
                className={`p-0.5 rounded border ${
                  group.peak_guard_active
                    ? "bg-studio-warn/10 border-studio-warn text-studio-warn animate-pulse"
                    : "bg-studio-green/10 border-studio-green/70 text-studio-green"
                }`}
              >
                <Shield className="w-2.5 h-2.5" />
              </button>
            )}

            {!simple && group.dca_group && (
              <button
                type="button"
                onClick={() =>
                  onToggleDcaGroup(group.app_key, group.dca_group === "A" ? "B" : null)
                }
                title={
                  group.dca_group === "A" ? t(language, "dcaGroupA") : t(language, "dcaGroupB")
                }
                className={`px-1 py-0.5 rounded border text-[8px] mono-num font-bold leading-none ${
                  group.dca_group === "A"
                    ? "bg-studio-accent/10 border-studio-accent text-studio-accent"
                    : "bg-studio-warn/10 border-studio-warn text-studio-warn"
                }`}
              >
                {group.dca_group}
              </button>
            )}
          </div>

          <div ref={sessionsRef} className="relative flex items-center gap-0.5">
            {!simple && (
            <div
              draggable={!routeMenuOpen && !sessionsOpen && !contextPos}
              onDragStart={(e) => {
                e.dataTransfer.effectAllowed = "move";
                e.dataTransfer.setData("text/plain", group.group_id);
                onDragStart();
              }}
              onDragEnd={onDragEnd}
              title={tr(language, "Drag to reorder channel", "Перетащите, чтобы поменять порядок")}
              className="p-0.5 text-studio-dim hover:text-studio-muted cursor-grab active:cursor-grabbing"
            >
              <GripHorizontal className="w-3 h-3" />
            </div>
            )}

            {hasMultiple && (
              <button
                type="button"
                onClick={openSessionsPopover}
                title={tr(language, `Show ${group.sessions.length} streams of ${group.app_name}`, `Показать потоки ${group.app_name}: ${group.sessions.length}`)}
                className={`flex items-center gap-0.5 px-1 py-0.5 text-[9px] mono-num border rounded transition-colors ${
                  sessionsOpen
                    ? "bg-studio-accent/10 border-studio-accent text-studio-accent"
                    : "bg-studio-active border-studio-border text-studio-accent hover:border-studio-accent"
                }`}
              >
                <span>×{group.sessions.length}</span>
              </button>
            )}

            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                const rect = e.currentTarget.getBoundingClientRect();
                const x = Math.min(rect.left, Math.max(8, window.innerWidth - 204));
                const y = Math.min(rect.bottom + 4, Math.max(8, window.innerHeight - 268));
                setRouteMenuOpen(false);
                setSessionsOpen(false);
                setContextPos((prev) => (prev ? null : { x, y }));
              }}
              title={t(language, "channelOptsTip")}
              className="p-0.5 rounded text-studio-dim hover:text-studio-text hover:bg-studio-active"
            >
              <MoreHorizontal className="w-3 h-3" />
            </button>

            {/* Sub-sessions Popover */}
            {sessionsOpen && hasMultiple && (
              <div
                onWheel={(e) => e.stopPropagation()}
                style={simple ? simplePopupPos ?? undefined : undefined}
                className={`${simple ? "fixed overflow-y-auto" : `absolute ${sessionsAlignRight ? "right-0" : "left-0"} top-full mt-1.5`} z-50 w-72 bg-studio-strip border border-studio-border rounded p-2 shadow-2xl`}
              >
                <div className="flex items-center justify-between gap-2 pb-1.5 mb-1.5 border-b border-studio-border">
                  <div className="min-w-0">
                    <div className="text-[11px] font-semibold text-studio-text truncate">
                      {group.app_name} · {t(language, "streamsLabel")}
                    </div>
                    <div className="text-[9px] mono-num text-studio-dim">
                      {group.sessions.length} · {group.device_count}
                    </div>
                  </div>
                  <button
                    type="button"
                    onClick={() => setSessionsOpen(false)}
                    className="p-0.5 text-studio-dim hover:text-studio-text"
                  >
                    <X className="w-3.5 h-3.5" />
                  </button>
                </div>

                {isDuckTrigger && <p className="mb-1.5 text-[10px] text-studio-muted">{t(language, "duckRawSessionPeaks")}</p>}
                <div className="max-h-64 overflow-y-auto flex flex-col gap-1.5 pr-0.5">
                  {group.sessions.map((sess) => (
                    <div
                      key={sess.session_id}
                      className="bg-studio-bg border border-studio-border rounded-sm p-1.5 flex flex-col gap-1"
                    >
                      <div className="flex items-center justify-between gap-1.5">
                        <span
                          title={sess.device_name}
                          className="text-[9px] mono-num px-1 py-0.5 bg-studio-active border border-studio-border rounded-sm text-studio-accent truncate max-w-[140px]"
                        >
                          {getShortDeviceDisplayName(
                            sess.device_id,
                            sess.short_device_name,
                            deviceAliases
                          )}
                        </span>
                        <span className="text-[9px] mono-num text-studio-dim shrink-0">
                          PID {sess.pid || "SYS"}
                        </span>
                      </div>

                      <div className="flex items-center gap-1.5">
                        <div className="flex-1 min-w-0 flex flex-col gap-0.5">
                          <HorizontalStudioFader
                            value={sess.volume}
                            min={0}
                            max={1}
                            step={0.01}
                            muted={sess.muted}
                            disabled={group.is_locked}
                            resetValue={1}
                            ariaLabel={`${sess.display_name} Volume`}
                            onChange={(v) => {
                              if (!group.is_locked) {
                                onSessionVolume(sess.session_id, v);
                              }
                            }}
                          />
                          <PeakMeterCanvas
                            source="session"
                            sourceKey={sess.session_id}
                            orientation="horizontal"
                            muted={sess.muted}
                            className="w-full h-1.5 border border-studio-border rounded-sm"
                          />
                        </div>

                        <span className="w-9 text-right text-[10px] mono-num text-studio-text shrink-0">
                          {formatPercent(sess.volume)}
                        </span>

                        <button
                          type="button"
                          onClick={() => onSessionMute(sess.session_id, !sess.muted)}
                          className={`px-1.5 py-0.5 text-[10px] mono-num font-semibold rounded-sm border shrink-0 ${
                            sess.muted
                              ? "bg-studio-danger/10 border-studio-danger text-studio-danger"
                              : "bg-studio-active border-studio-border text-studio-muted hover:text-studio-text"
                          }`}
                        >
                          M
                        </button>
                      </div>
                    </div>
                  ))}
                </div>
              </div>
            )}
          </div>
        </div>

        {/* Draggable Icon & Title Area */}
        <div
          draggable={!routeMenuOpen && !sessionsOpen && !contextPos}
          onDragStart={(e) => {
            e.dataTransfer.effectAllowed = "move";
            e.dataTransfer.setData("text/plain", group.group_id);
            onDragStart();
          }}
          onDragEnd={onDragEnd}
          className={`${simple ? "order-1 flex flex-1 basis-[104px] min-w-0 items-center gap-2" : "w-full flex flex-col items-center gap-1"} cursor-grab active:cursor-grabbing`}
        >
          <div className={`w-8 h-8 shrink-0 rounded bg-studio-bg border border-studio-border flex items-center justify-center overflow-hidden ${group.is_active ? "" : "opacity-60"}`}>
            <AppIconImg
              appKey={group.app_key}
              inline={group.icon_base64}
              alt={group.app_name}
              className="w-6 h-6 object-contain pointer-events-none"
              fallback={<Volume2 className="w-4 h-4 text-studio-muted" />}
            />
          </div>

          <div
            title={group.exe_path || group.app_name}
            className={`${simple ? "flex-1 min-w-0 text-left text-xs" : "w-full text-center text-[11px]"} font-medium text-studio-text truncate leading-tight`}
          >
            {group.app_name}
            {simple && !group.is_active && <span className="block text-[9px] text-studio-muted">{tr(language, "Inactive", "\u041d\u0435\u0430\u043a\u0442\u0438\u0432\u0435\u043d")}</span>}
          </div>
        </div>

        {/* Output Device Badge / Per-App Router Popover */}
        <div ref={routeMenuRef} className={simple ? "relative order-2 flex max-w-[116px] min-w-0" : "relative w-full flex justify-center"}>
          {canRoute ? (
            <button
              type="button"
              onClick={(e) => {
                if (simple && !routeMenuOpen) positionSimplePopup(e.currentTarget, 224, 240);
                setSessionsOpen(false);
                setRouteMenuOpen((o) => !o);
              }}
              title={tr(language, `Output: ${outputLabel ?? group.device_name}. Click to route ${group.app_name}`, `Вывод: ${outputLabel ?? group.device_name}. Нажмите, чтобы направить ${group.app_name} в другое устройство`)}
              className={`max-w-full inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded-sm border text-[9px] mono-num truncate transition-colors ${
                group.is_default_device && group.device_count <= 1
                  ? "bg-studio-bg border-studio-border text-studio-muted hover:border-studio-accent hover:text-studio-text"
                  : "bg-studio-active border-studio-accent/60 text-studio-accent hover:border-studio-accent"
              }`}
            >
              <span className="truncate">{deviceBadgeText}</span>
              <ChevronDown className="w-2.5 h-2.5 shrink-0" />
            </button>
          ) : (
            <span
              title={outputLabel ?? group.device_name}
              className="max-w-full inline-flex items-center px-1.5 py-0.5 rounded-sm border border-studio-border bg-studio-bg text-[9px] mono-num text-studio-dim truncate"
            >
              {deviceBadgeText}
            </span>
          )}

          {routeMenuOpen && canRoute && (
            <div style={simple ? simplePopupPos ?? undefined : undefined} className={`${simple ? "fixed overflow-y-auto" : "absolute left-0 top-full mt-1"} z-50 w-56 bg-studio-active border border-studio-border rounded p-1 shadow-xl`}>
              <div className="px-2 py-1 text-[9px] uppercase tracking-wider text-studio-dim border-b border-studio-border mb-1">
                {t(language, "routeOutputTitle")}: {group.app_name}
              </div>
              <div className="max-h-44 overflow-y-auto flex flex-col gap-0.5">
                {outputs.map((dev) => {
                  const selected = dev.id === group.device_id;
                  return (
                    <button
                      key={dev.id}
                      type="button"
                      onClick={() => {
                        setRouteMenuOpen(false);
                        onRouteAppOutput(group.app_key, dev.id);
                      }}
                      title={outputLabels.get(dev.id) ?? dev.name}
                      aria-pressed={selected}
                      className={`w-full flex items-center justify-between gap-1.5 px-2 py-1 text-left text-[11px] rounded-sm ${
                        selected
                          ? "bg-studio-strip text-studio-accent border border-studio-accent/50"
                          : "text-studio-text hover:bg-studio-strip"
                      }`}
                    >
                      <span className="min-w-0 break-words whitespace-normal">{outputLabels.get(dev.id) ?? dev.name}</span>
                      {selected && <Check className="w-3 h-3 shrink-0" />}
                    </button>
                  );
                })}
              </div>
              <button
                type="button"
                onClick={() => {
                  setRouteMenuOpen(false);
                  onRouteAppOutput(group.app_key, null);
                }}
                className="mt-1 pt-1 border-t border-studio-border w-full flex items-center gap-1.5 px-2 py-1 text-left text-[10px] text-studio-muted hover:text-studio-text hover:bg-studio-strip rounded-sm"
              >
                <RotateCcw className="w-3 h-3" />
                <span>{t(language, "resetDefaultOut")}</span>
              </button>
            </div>
          )}
        </div>

        {/* Status Indicator: GUARD / DUCKED / LOCKED / DUCK TARGET / TRIGGER */}
        <div className={simple ? "order-4 flex items-center gap-1" : "min-h-5 shrink-0 flex items-center justify-center gap-1"}>
          {group.peak_guard_active ? (
            <span className="px-1.5 py-0.5 text-[9px] mono-num font-semibold bg-studio-danger/10 border border-studio-danger text-studio-danger rounded-sm">
              {t(language, "guardedTag")}
            </span>
          ) : group.is_ducked ? (
            <span className="px-1.5 py-0.5 text-[9px] mono-num font-semibold bg-studio-warn/10 border border-studio-warn text-studio-warn rounded-sm">
              {t(language, "duckedTag")}
            </span>
          ) : group.is_locked ? (
            <span className="px-1.5 py-0.5 text-[9px] mono-num font-semibold bg-studio-bg border border-studio-control text-studio-muted rounded-sm">
              {t(language, "lockedTag")}
            </span>
          ) : isDuckTrigger ? (
            <span title={triggerStatusText} aria-label={triggerStatusText}
              className={"px-1.5 py-0.5 text-[9px] mono-num font-semibold rounded-sm border " +
                (appMeterReady ? "bg-studio-green/10 border-studio-green text-studio-green" :
                  suppressUnverifiedPeak ? "bg-studio-warn/10 border-studio-warn text-studio-warn" : "bg-studio-strip border-studio-border text-studio-muted")}>
              {t(language, appMeterReady ? "duckMeterTagReady" : suppressUnverifiedPeak ? "duckMeterTagUnready" : "duckMeterTagSelected")}
            </span>
          ) : isDuckTarget ? (
            <span className="px-1.5 py-0.5 text-[9px] mono-num font-semibold bg-studio-warn/10 border border-studio-warn/40 text-studio-warn rounded-sm">
              {t(language, "duckTargetTag")}
            </span>
          ) : !simple && !group.is_active ? (
            <span className="text-[9px] text-studio-muted">{tr(language, "Inactive", "\u041d\u0435\u0430\u043a\u0442\u0438\u0432\u0435\u043d")}</span>
          ) : null}
        </div>
      </div>

      {/* Body (Scroll = fine adjust unless Locked): Fader + 60 FPS Meter + M/S */}
      <div onWheel={simple ? undefined : handleBodyWheel} className={simple ? "flex flex-[2] basis-[240px] min-w-0 items-center gap-2" : "flex flex-col justify-between flex-1 min-h-[188px] gap-1"}>
        {/* Reserve usable fader height; the pane scrolls before controls can overlap. */}
        <div className={simple ? "flex-1 min-w-[60px] flex flex-col gap-0.5" : "flex-1 min-h-[96px] max-h-[116px] flex items-center justify-center gap-2 my-0.5"}>
          {simple ? (
            <HorizontalStudioFader
              value={group.volume}
              step={0.01}
              wheelAdjust={false}
              muted={group.is_muted}
              disabled={group.is_locked}
              accentColor={group.is_ducked ? "rgb(var(--studio-warn))" : "rgb(var(--studio-accent))"}
              resetValue={1}
              ariaLabel={volumeLabel}
              onChange={(v) => onAppVolume(group.app_key, v)}
              className="w-full"
            />
          ) : (
          <VerticalStudioFader
            language={language}
            value={group.volume}
            muted={group.is_muted}
            disabled={group.is_locked}
            accentColor={group.is_ducked ? "rgb(var(--studio-warn))" : "rgb(var(--studio-accent))"}
            compactHeight
            scale="app"
            ariaLabel={volumeLabel}
            onChange={(v) => onAppVolume(group.app_key, v)}
          />
          )}
          {suppressUnverifiedPeak ? (
            <div role="img" aria-label={triggerStatusText} title={triggerStatusText}
              className={`${simple ? "w-full h-2" : "w-2.5 h-full min-h-[96px] max-h-[116px]"} border border-studio-warn/50 bg-studio-strip rounded-sm`} />
          ) : (
            <PeakMeterCanvas
              key={appMeterLease ?? "windows"}
              isolatedMeter={appMeterReady && appMeterLease ? { selection: meterSelection, lease: appMeterLease } : undefined}
              source="group"
              sourceKey={group.group_id}
              orientation={simple ? "horizontal" : "vertical"}
              muted={group.is_muted || !group.is_active}
              clipTooltip={t(language, "clipTip")}
              peakReadoutRef={peakReadoutRef}
              className={`${simple ? "w-full h-2" : "w-2.5 h-full min-h-[96px] max-h-[116px]"} border border-studio-border rounded-sm`}
            />
          )}
        </div>

        {/* Footer: Readouts (clickable numeric input) + Pan + Mute / Solo */}
        <div className={simple ? "flex flex-wrap items-center justify-end gap-1 shrink-0 max-w-[56%]" : "shrink-0 flex flex-col gap-1"}>
          <div
            ref={volumeReadoutRef}
            role={editingVol ? undefined : "button"}
            tabIndex={editingVol ? undefined : 0}
            aria-label={editingVol ? undefined : `${volumeLabel}, ${formatPercent(group.volume)}. ${t(language, "clickToTypeVol")}`}
            aria-disabled={editingVol ? undefined : group.is_locked}
            onClick={beginVolumeEdit}
            onKeyDown={(e) => {
              if (editingVol || group.is_locked || e.ctrlKey || e.altKey || e.metaKey ||
                  (e.key !== "Enter" && e.key !== " ")) return;
              e.preventDefault();
              e.stopPropagation();
              beginVolumeEdit();
            }}
            title={group.is_locked ? t(language, "lockedTag") : t(language, "clickToTypeVol")}
            className={`text-center leading-tight bg-studio-bg border border-studio-border rounded-sm py-0.5 focus-visible:outline focus-visible:outline-1 focus-visible:outline-studio-focus ${simple ? "min-w-[58px]" : ""} ${
              group.is_locked ? "cursor-not-allowed" : "hover:border-studio-dim cursor-text"
            }`}
          >
            {editingVol ? (
              <input
                type="text"
                value={draftVol}
                aria-label={volumeLabel}
                disabled={group.is_locked}
                onChange={(e) => setDraftVol(e.target.value)}
                onBlur={() => finishVolumeEdit(true)}
                onKeyDown={(e) => {
                  if ((e.key === "Enter" || e.key === "Escape") && !e.ctrlKey && !e.metaKey && !e.altKey) {
                    e.preventDefault();
                    e.stopPropagation();
                    finishVolumeEdit(e.key === "Enter", true);
                  }
                }}
                autoFocus
                className="w-12 text-center text-xs mono-num font-semibold bg-studio-strip border border-studio-accent rounded-sm text-studio-text focus:outline-none"
              />
            ) : (
              <div className="flex items-center justify-between px-1.5">
                <div className="text-left">
                  <div className="text-xs mono-num font-semibold text-studio-text">
                    {formatPercent(group.volume)}
                  </div>
                  <div className="text-[9px] mono-num text-studio-muted">
                    {group.is_muted ? t(language, "muted") : appVolumeDbString(group.volume)}
                  </div>
                </div>
                <div className={`text-right leading-none ${simple ? "hidden" : ""}`}>
                  <div className="text-[7px] mono-num uppercase text-studio-dim">PK</div>
                  <span
                    ref={suppressUnverifiedPeak ? undefined : peakReadoutRef}
                    className="text-[9px] mono-num text-studio-muted"
                  >
                    {suppressUnverifiedPeak ? "—" : "-∞"}
                  </span>
                </div>
              </div>
            )}
          </div>

          {(!simple || Math.abs(group.balance ?? 0) > 0.005) && (
            <div className={simple ? "w-16 shrink-0" : ""}>
            <StereoPanControl
              language={language}
              appName={group.app_name}
              balance={group.balance ?? 0}
              disabled={group.is_locked || !group.is_active}
              onChange={(b) => onAppBalance(group.app_key, b)}
            />
            </div>
          )}

          <div className={`grid gap-1 ${simple ? "shrink-0" : ""} ${simple && !group.is_soloed ? "grid-cols-1" : "grid-cols-2"}`}>
            <button
              type="button"
              onClick={() => onAppMute(group.app_key, !group.is_muted)}
              aria-pressed={group.is_muted}
              className={`${simple ? "px-2" : ""} py-1 text-[11px] mono-num font-semibold rounded-sm border transition-colors ${
                group.is_muted
                  ? "bg-studio-danger/10 border-studio-danger text-studio-danger"
                  : "bg-studio-active border-studio-border text-studio-muted hover:text-studio-text"
              }`}
            >
              {simple ? t(language, "mute") : "M"}
            </button>
            {(!simple || group.is_soloed) && (
            <button
              type="button"
              onClick={() => onAppSolo(group.app_key, !group.is_soloed)}
              aria-pressed={group.is_soloed}
              className={`${simple ? "px-2" : ""} py-1 text-[11px] mono-num font-semibold rounded-sm border transition-colors ${
                group.is_soloed
                  ? "bg-studio-accent/10 border-studio-accent text-studio-accent"
                  : "bg-studio-active border-studio-border text-studio-muted hover:text-studio-text"
              }`}
            >
              S
            </button>
            )}
          </div>
        </div>
      </div>

      {/* Right-Click Context Menu */}
      {contextPos && (
        <div
          ref={contextRef}
          onWheel={e => e.stopPropagation()}
          style={{ left: contextPos.x, top: contextPos.y, maxHeight: Math.max(48, window.innerHeight - contextPos.y - 8) }}
          className="fixed z-50 overflow-y-auto overscroll-contain w-48 bg-studio-active border border-studio-border rounded p-1 shadow-2xl text-xs"
        >
          <div className="px-2 py-1 text-[10px] mono-num text-studio-dim border-b border-studio-border mb-1 truncate">
            {group.app_name}
          </div>
          <button
            type="button"
            disabled={group.is_locked}
            onClick={() => {
              setContextPos(null);
              if (!group.is_locked) onAppVolume(group.app_key, 1.0);
            }}
            className="w-full flex items-center gap-2 px-2 py-1.5 text-left rounded-sm text-studio-text hover:bg-studio-strip disabled:opacity-40 disabled:cursor-not-allowed"
          >
            <RotateCcw className="w-3.5 h-3.5 text-studio-accent" />
            <span>{t(language, "resetTo100")}</span>
          </button>

          {Math.abs(group.balance ?? 0) >= 0.035 && (
            <button
              type="button"
              disabled={group.is_locked || !group.is_active}
              onClick={() => {
                setContextPos(null);
                onAppBalance(group.app_key, 0);
              }}
              className="w-full flex items-center gap-2 px-2 py-1.5 text-left rounded-sm text-studio-text hover:bg-studio-strip disabled:opacity-40 disabled:cursor-not-allowed"
            >
              <RotateCcw className="w-3.5 h-3.5 text-studio-warn" />
              <span>{t(language, "panCenter")}</span>
            </button>
          )}

          <button
            type="button"
            onClick={() => {
              setContextPos(null);
              onTogglePin(group.app_key, !group.is_pinned);
            }}
            className="w-full flex items-center gap-2 px-2 py-1.5 text-left rounded-sm text-studio-text hover:bg-studio-strip"
          >
            <Pin className="w-3.5 h-3.5 text-studio-accent" />
            <span>{group.is_pinned ? t(language, "unpinApp") : t(language, "pinToAll")}</span>
          </button>

          <button
            type="button"
            onClick={() => {
              setContextPos(null);
              onToggleLock(group.app_key, !group.is_locked);
            }}
            className="w-full flex items-center gap-2 px-2 py-1.5 text-left rounded-sm text-studio-text hover:bg-studio-strip"
          >
            {group.is_locked ? (
              <Unlock className="w-3.5 h-3.5 text-studio-warn" />
            ) : (
              <Lock className="w-3.5 h-3.5 text-studio-muted" />
            )}
            <span>{group.is_locked ? t(language, "unlockVol") : t(language, "lockVol")}</span>
          </button>

          <button
            type="button"
            onClick={() => {
              setContextPos(null);
              onTogglePeakGuard(group.app_key, !group.is_peak_guarded);
            }}
            className="w-full flex items-center gap-2 px-2 py-1.5 text-left rounded-sm text-studio-text hover:bg-studio-strip"
          >
            <Shield
              className={`w-3.5 h-3.5 ${
                group.is_peak_guarded ? "text-studio-green" : "text-studio-muted"
              }`}
            />
            <span>
              {group.is_peak_guarded ? t(language, "peakGuardOn") : t(language, "peakGuardOff")}
            </span>
          </button>

          <div className="my-0.5 px-2 py-1 border-t border-studio-border flex items-center justify-between gap-1">
            <span className="inline-flex items-center gap-1 text-[10px] text-studio-muted">
              <Link2 className="w-3 h-3" />
              <span>DCA</span>
            </span>
            <div className="inline-flex items-center gap-0.5">
              {([null, "A", "B"] as const).map((opt) => {
                const active = (group.dca_group ?? null) === opt;
                return (
                  <button
                    key={opt ?? "none"}
                    type="button"
                    onClick={() => {
                      setContextPos(null);
                      onToggleDcaGroup(group.app_key, opt);
                    }}
                    className={`px-1.5 py-0.5 text-[10px] mono-num font-semibold rounded-sm border ${
                      active
                        ? opt === "B"
                          ? "bg-studio-warn/10 border-studio-warn text-studio-warn"
                          : "bg-studio-accent/10 border-studio-accent text-studio-accent"
                        : "bg-studio-bg border-studio-border text-studio-dim hover:text-studio-text"
                    }`}
                  >
                    {opt ?? "—"}
                  </button>
                );
              })}
            </div>
          </div>

          <button
            type="button"
            onClick={() => {
              setContextPos(null);
              onHideApp(group.app_key, group.app_name);
            }}
            className="mt-0.5 pt-1 border-t border-studio-border w-full flex items-center gap-2 px-2 py-1.5 text-left rounded-sm text-studio-danger hover:bg-studio-strip"
          >
            <EyeOff className="w-3.5 h-3.5" />
            <span>{t(language, "hideApp")}</span>
          </button>
        </div>
      )}
    </div>
  );
}

function StereoPanControl({
  language,
  appName,
  balance,
  disabled,
  onChange,
}: {
  language: AppLanguage;
  appName: string;
  balance: number;
  disabled: boolean;
  onChange: (balance: number) => void;
}) {
  const barRef = useRef<HTMLDivElement | null>(null);
  const activePointer = useRef<number | null>(null);

  const clamped = Math.max(-1, Math.min(1, balance));
  const panned = Math.abs(clamped) >= 0.035;
  const label = !panned
    ? "C"
    : clamped < 0
      ? `L${Math.round(-clamped * 100)}`
      : `R${Math.round(clamped * 100)}`;

  const updateFromClientX = (clientX: number) => {
    if (disabled || !barRef.current) return;
    const rect = barRef.current.getBoundingClientRect();
    const norm = ((clientX - rect.left) / Math.max(1, rect.width)) * 2 - 1;
    const bounded = Math.max(-1, Math.min(1, norm));
    onChange(Math.abs(bounded) < 0.045 ? 0 : Math.round(bounded * 100) / 100);
  };

  const handleWheel = (e: React.WheelEvent<HTMLDivElement>) => {
    e.stopPropagation();
    if (disabled) return;
    const step = e.deltaY < 0 ? 0.06 : -0.06;
    const next = Math.max(-1, Math.min(1, clamped + step));
    onChange(Math.abs(next) < 0.035 ? 0 : Math.round(next * 100) / 100);
  };

  const fillLeftPct = clamped < 0 ? 50 + clamped * 50 : 50;
  const fillWidthPct = Math.abs(clamped) * 50;
  const thumbPct = 50 + clamped * 50;

  return (
    <div
      ref={barRef}
      role="slider"
      tabIndex={disabled ? -1 : 0}
      aria-label={tr(language, `Stereo balance: ${appName}`, `Стереобаланс: ${appName}`)}
      aria-valuemin={-100}
      aria-valuemax={100}
      aria-valuenow={Math.round(clamped * 100)}
      aria-valuetext={!panned ? tr(language, "Center", "Центр") : `${clamped < 0 ? tr(language, "Left", "Влево") : tr(language, "Right", "Вправо")} ${Math.round(Math.abs(clamped) * 100)}%`}
      aria-disabled={disabled}
      onKeyDown={(e) => {
        if (disabled || e.ctrlKey || e.metaKey || e.altKey || e.nativeEvent.isComposing) return;
        let next: number;
        switch (e.key) {
          case "ArrowLeft": case "ArrowDown": next = clamped - (e.shiftKey ? 0.2 : 0.06); break;
          case "ArrowRight": case "ArrowUp": next = clamped + (e.shiftKey ? 0.2 : 0.06); break;
          case "Home": next = -1; break;
          case "End": next = 1; break;
          case "Enter": case " ": next = 0; break;
          default: return;
        }
        e.preventDefault(); e.stopPropagation();
        const bounded = Math.max(-1, Math.min(1, next));
        onChange(Math.abs(bounded) < 0.035 ? 0 : Math.round(bounded * 100) / 100);
      }}
      onWheel={handleWheel}
      onPointerDown={(e) => {
        if (disabled || activePointer.current !== null || e.button !== 0) return;
        e.preventDefault();
        activePointer.current = e.pointerId;
        e.currentTarget.focus({ preventScroll: true });
        e.currentTarget.setPointerCapture(e.pointerId);
        updateFromClientX(e.clientX);
      }}
      onPointerMove={(e) => {
        if (activePointer.current !== e.pointerId || disabled) return;
        updateFromClientX(e.clientX);
      }}
      onPointerUp={(e) => {
        if (activePointer.current !== e.pointerId) return;
        activePointer.current = null;
        if (!disabled) updateFromClientX(e.clientX);
        if (e.currentTarget.hasPointerCapture(e.pointerId)) e.currentTarget.releasePointerCapture(e.pointerId);
      }}
      onPointerCancel={(e) => {
        if (activePointer.current !== e.pointerId) return;
        activePointer.current = null;
        if (e.currentTarget.hasPointerCapture(e.pointerId)) e.currentTarget.releasePointerCapture(e.pointerId);
      }}
      onLostPointerCapture={(e) => {
        if (activePointer.current === e.pointerId) activePointer.current = null;
      }}
      onDoubleClick={(e) => {
        if (disabled) return;
        e.stopPropagation();
        onChange(0);
      }}
      title={tr(language, "Stereo balance; double-click or Enter to center", "Стереобаланс; двойной щелчок или Enter — в центр")}
      className={`relative h-4 px-1 bg-studio-bg border rounded-sm flex items-center justify-between text-[8px] mono-num select-none touch-none ${
        disabled
          ? "opacity-60 cursor-not-allowed border-studio-border"
          : panned
            ? "border-studio-accent/70 cursor-ew-resize"
            : "border-studio-border hover:border-studio-dim cursor-ew-resize"
      }`}
    >
      {/* Active balance fill from center */}
      {panned && (
        <div
          className="absolute top-0 bottom-0 bg-studio-accent/25 pointer-events-none"
          style={{ left: `${fillLeftPct}%`, width: `${fillWidthPct}%` }}
        />
      )}
      {/* Center detent line */}
      <div className="absolute left-1/2 top-0 bottom-0 w-px bg-studio-dim/60 pointer-events-none" />
      {/* Position thumb */}
      <div
        className={`absolute top-0.5 bottom-0.5 w-1 -translate-x-1/2 rounded-[1px] pointer-events-none ${
          panned ? "bg-studio-accent" : "bg-studio-muted/70"
        }`}
        style={{ left: `${thumbPct}%` }}
      />
      <span className="relative z-10 text-studio-dim">L</span>
      <span
        className={`relative z-10 font-semibold px-1 rounded-[2px] bg-studio-bg/85 ${
          panned ? "text-studio-accent" : "text-studio-muted"
        }`}
      >
        {label}
      </span>
      <span className="relative z-10 text-studio-dim">R</span>
    </div>
  );
}

/** App icon from the snapshot or the shared icon cache (events no longer carry icons). */
function AppIconImg({
  appKey,
  inline,
  alt,
  className,
  fallback,
}: {
  appKey: string;
  inline?: string | null;
  alt: string;
  className: string;
  fallback: ReactNode;
}) {
  const icon = useAppIcon(appKey, inline);
  return icon ? (
    <img src={icon} alt={alt} className={className} draggable={false} />
  ) : (
    <>{fallback}</>
  );
}
