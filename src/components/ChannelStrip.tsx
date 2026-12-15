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
import { appVolumeDbString, formatPercent } from "../lib/meterStore";
import { getDeviceDisplayName, getShortDeviceDisplayName, t, tr } from "../lib/i18n";
import { useAppIcon } from "../lib/iconStore";
import type { ReactNode } from "react";

interface ChannelStripProps {
  language: AppLanguage;
  deviceAliases: Record<string, string>;
  group: AppChannelGroup;
  isDuckTarget?: boolean;
  isDuckTrigger?: boolean;
  outputs: AudioDevice[];
  perAppRoutingSupported: boolean;
  /** Simple view: fader, level and mute only; the rest stays in the ⋯ menu and Studio view. */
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
  const [contextPos, setContextPos] = useState<{ x: number; y: number } | null>(null);
  const [editingVol, setEditingVol] = useState(false);
  const [draftVol, setDraftVol] = useState("");

  const cardRef = useRef<HTMLDivElement | null>(null);
  const routeMenuRef = useRef<HTMLDivElement | null>(null);
  const sessionsRef = useRef<HTMLDivElement | null>(null);
  const contextRef = useRef<HTMLDivElement | null>(null);
  const peakReadoutRef = useRef<HTMLSpanElement | null>(null);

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

    window.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [routeMenuOpen, sessionsOpen, contextPos]);

  const handleHeaderWheel = (e: React.WheelEvent<HTMLDivElement>) => {
    if (routeMenuOpen || sessionsOpen || contextPos) return;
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
    const menuH = 148;
    const x = Math.min(e.clientX, Math.max(8, window.innerWidth - menuW - 8));
    const y = Math.min(e.clientY, Math.max(8, window.innerHeight - menuH - 8));
    setRouteMenuOpen(false);
    setSessionsOpen(false);
    setContextPos({ x, y });
  };

  const openSessionsPopover = () => {
    if (!sessionsOpen && cardRef.current) {
      const rect = cardRef.current.getBoundingClientRect();
      setSessionsAlignRight(rect.left + 292 > window.innerWidth);
    }
    setRouteMenuOpen(false);
    setContextPos(null);
    setSessionsOpen((o) => !o);
  };

  const shortBadge = getShortDeviceDisplayName(
    group.device_id,
    group.short_device_name,
    deviceAliases
  );
  const deviceBadgeText =
    group.device_count > 1 ? `${shortBadge} +${group.device_count - 1}` : shortBadge;

  const statusLedColor = group.is_muted
    ? "bg-studio-danger"
    : group.is_ducked
      ? "bg-studio-warn"
      : isDuckTrigger
        ? "bg-studio-green"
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
      className={`relative w-[124px] shrink-0 bg-studio-strip border rounded flex flex-col justify-between p-1.5 pt-2 transition-all select-none ${
        isDropTarget
          ? "border-studio-accent ring-1 ring-studio-accent/50"
          : group.is_soloed
            ? "border-studio-accent"
            : group.is_ducked
              ? "border-studio-warn"
              : group.is_locked
                ? "border-[#4A5568]"
                : "border-studio-border"
      } ${isDragging ? "opacity-45 scale-[0.98]" : group.is_active ? "opacity-100" : "opacity-55"}`}
    >
      {/* Top 2px Status LED Bar */}
      <div className={`absolute inset-x-0 top-0 h-[2px] rounded-t pointer-events-none ${statusLedColor}`} />

      {/* Header: Pin + Active Flags on left, Drag Grip + Badge + More on right */}
      <div
        onWheel={handleHeaderWheel}
        className="flex flex-col items-center gap-1"
      >
        <div className="w-full flex items-center justify-between gap-0.5">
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
                className="p-0.5 rounded border bg-studio-warn/15 border-studio-warn/70 text-studio-warn"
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
                    ? "bg-studio-warn/25 border-studio-warn text-studio-warn animate-pulse"
                    : "bg-studio-green/15 border-studio-green/70 text-studio-green"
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
                    ? "bg-studio-accent/20 border-studio-accent text-studio-accent"
                    : "bg-studio-warn/20 border-studio-warn text-studio-warn"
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
                    ? "bg-studio-accent/20 border-studio-accent text-studio-accent"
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
                const y = Math.min(rect.bottom + 4, Math.max(8, window.innerHeight - 180));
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
                className={`absolute ${
                  sessionsAlignRight ? "right-0" : "left-0"
                } top-full mt-1.5 z-50 w-72 bg-studio-strip border border-studio-border rounded p-2 shadow-2xl`}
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
                              ? "bg-studio-danger/20 border-studio-danger text-studio-danger"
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
          className="w-full flex flex-col items-center gap-1 cursor-grab active:cursor-grabbing"
        >
          <div className="w-8 h-8 rounded bg-studio-bg border border-studio-border flex items-center justify-center overflow-hidden">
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
            className="w-full text-center text-[11px] font-medium text-studio-text truncate leading-tight"
          >
            {group.app_name}
          </div>
        </div>

        {/* Output Device Badge / Per-App Router Popover */}
        <div ref={routeMenuRef} className="relative w-full flex justify-center">
          {canRoute ? (
            <button
              type="button"
              onClick={() => {
                setSessionsOpen(false);
                setRouteMenuOpen((o) => !o);
              }}
              title={tr(language, `Output: ${group.device_name}. Click to route ${group.app_name}`, `Вывод: ${group.device_name}. Нажмите, чтобы направить ${group.app_name} в другое устройство`)}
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
              title={group.device_name}
              className="max-w-full inline-flex items-center px-1.5 py-0.5 rounded-sm border border-studio-border bg-studio-bg text-[9px] mono-num text-studio-dim truncate"
            >
              {deviceBadgeText}
            </span>
          )}

          {routeMenuOpen && canRoute && (
            <div className="absolute left-0 top-full mt-1 z-50 w-56 bg-studio-active border border-studio-border rounded p-1 shadow-xl">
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
                      title={dev.name}
                      className={`w-full flex items-center justify-between gap-1.5 px-2 py-1 text-left text-[11px] rounded-sm ${
                        selected
                          ? "bg-studio-strip text-studio-accent border border-studio-accent/50"
                          : "text-studio-text hover:bg-studio-strip"
                      }`}
                    >
                      <span className="truncate">{getDeviceDisplayName(dev, deviceAliases)}</span>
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
        <div className="h-4 flex items-center justify-center gap-1">
          {group.peak_guard_active ? (
            <span className="px-1.5 py-0.5 text-[9px] mono-num font-semibold bg-studio-danger/20 border border-studio-danger text-studio-danger rounded-sm">
              {t(language, "guardedTag")}
            </span>
          ) : group.is_ducked ? (
            <span className="px-1.5 py-0.5 text-[9px] mono-num font-semibold bg-studio-warn/15 border border-studio-warn text-studio-warn rounded-sm">
              {t(language, "duckedTag")}
            </span>
          ) : group.is_locked ? (
            <span className="px-1.5 py-0.5 text-[9px] mono-num font-semibold bg-studio-bg border border-[#4A5568] text-studio-muted rounded-sm">
              {t(language, "lockedTag")}
            </span>
          ) : isDuckTrigger ? (
            <span className="px-1.5 py-0.5 text-[9px] mono-num font-semibold bg-studio-accent/10 border border-studio-accent/50 text-studio-accent rounded-sm">
              {t(language, "triggerTag")}
            </span>
          ) : isDuckTarget ? (
            <span className="px-1.5 py-0.5 text-[9px] mono-num font-semibold bg-studio-warn/10 border border-studio-warn/40 text-studio-warn/80 rounded-sm">
              {t(language, "duckTargetTag")}
            </span>
          ) : null}
        </div>
      </div>

      {/* Body (Scroll = fine adjust unless Locked): Fader + 60 FPS Meter + M/S */}
      <div onWheel={handleBodyWheel} className="flex flex-col justify-between flex-1 min-h-0">
        {/* The fader shrinks (116 → 64 px) when the window is short instead of clipping M/S. */}
        <div className="flex-1 min-h-0 max-h-[120px] flex items-center justify-center gap-2 my-0.5">
          <VerticalStudioFader
            language={language}
            value={group.volume}
            muted={group.is_muted}
            disabled={group.is_locked}
            accentColor={group.is_ducked ? "#F59E0B" : "#38BDF8"}
            compactHeight
            scale="app"
            onChange={(v) => onAppVolume(group.app_key, v)}
          />
          <PeakMeterCanvas
            source="group"
            sourceKey={group.group_id}
            orientation="vertical"
            muted={group.is_muted || !group.is_active}
            clipTooltip={t(language, "clipTip")}
            peakReadoutRef={peakReadoutRef}
            className="w-2.5 h-full min-h-[64px] max-h-[116px] border border-studio-border rounded-sm"
          />
        </div>

        {/* Footer: Readouts (clickable numeric input) + Pan + Mute / Solo */}
        <div className="flex flex-col gap-1">
          <div
            onClick={() => {
              if (group.is_locked) return;
              setDraftVol(String(Math.round(group.volume * 100)));
              setEditingVol(true);
            }}
            title={group.is_locked ? t(language, "lockedTag") : t(language, "clickToTypeVol")}
            className={`text-center leading-tight bg-studio-bg border border-studio-border rounded-sm py-0.5 ${
              group.is_locked ? "cursor-not-allowed" : "hover:border-studio-dim cursor-text"
            }`}
          >
            {editingVol ? (
              <input
                type="text"
                value={draftVol}
                onChange={(e) => setDraftVol(e.target.value)}
                onBlur={() => {
                  setEditingVol(false);
                  const parsed = Number.parseFloat(draftVol.replace("%", "").trim());
                  if (!Number.isNaN(parsed)) {
                    onAppVolume(group.app_key, Math.max(0, Math.min(100, parsed)) / 100);
                  }
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    setEditingVol(false);
                    const parsed = Number.parseFloat(draftVol.replace("%", "").trim());
                    if (!Number.isNaN(parsed)) {
                      onAppVolume(group.app_key, Math.max(0, Math.min(100, parsed)) / 100);
                    }
                  } else if (e.key === "Escape") {
                    setEditingVol(false);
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
                    ref={peakReadoutRef}
                    className="text-[9px] mono-num text-studio-muted"
                  >
                    -∞
                  </span>
                </div>
              </div>
            )}
          </div>

          {(!simple || Math.abs(group.balance ?? 0) > 0.005) && (
            <StereoPanControl
              language={language}
              balance={group.balance ?? 0}
              disabled={group.is_locked || !group.is_active}
              onChange={(b) => onAppBalance(group.app_key, b)}
            />
          )}

          <div className={`grid gap-1 ${simple && !group.is_soloed ? "grid-cols-1" : "grid-cols-2"}`}>
            <button
              type="button"
              onClick={() => onAppMute(group.app_key, !group.is_muted)}
              className={`py-1 text-[11px] mono-num font-semibold rounded-sm border transition-colors ${
                group.is_muted
                  ? "bg-studio-danger/20 border-studio-danger text-studio-danger"
                  : "bg-studio-active border-studio-border text-studio-muted hover:text-studio-text"
              }`}
            >
              {simple ? t(language, "mute") : "M"}
            </button>
            {(!simple || group.is_soloed) && (
            <button
              type="button"
              onClick={() => onAppSolo(group.app_key, !group.is_soloed)}
              className={`py-1 text-[11px] mono-num font-semibold rounded-sm border transition-colors ${
                group.is_soloed
                  ? "bg-studio-accent/20 border-studio-accent text-studio-accent"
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
          style={{ left: contextPos.x, top: contextPos.y }}
          className="fixed z-50 w-48 bg-studio-active border border-studio-border rounded p-1 shadow-2xl text-xs"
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
                          ? "bg-studio-warn/20 border-studio-warn text-studio-warn"
                          : "bg-studio-accent/20 border-studio-accent text-studio-accent"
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
  balance,
  disabled,
  onChange,
}: {
  language: AppLanguage;
  balance: number;
  disabled: boolean;
  onChange: (balance: number) => void;
}) {
  const barRef = useRef<HTMLDivElement | null>(null);
  const [dragging, setDragging] = useState(false);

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
      onWheel={handleWheel}
      onPointerDown={(e) => {
        if (disabled) return;
        e.preventDefault();
        e.currentTarget.setPointerCapture(e.pointerId);
        setDragging(true);
        updateFromClientX(e.clientX);
      }}
      onPointerMove={(e) => {
        if (!dragging || disabled) return;
        updateFromClientX(e.clientX);
      }}
      onPointerUp={(e) => {
        if (dragging) {
          e.currentTarget.releasePointerCapture(e.pointerId);
          setDragging(false);
        }
      }}
      onDoubleClick={(e) => {
        if (disabled) return;
        e.stopPropagation();
        onChange(0);
      }}
      title={t(language, "panCenter")}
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
