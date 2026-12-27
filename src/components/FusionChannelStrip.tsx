import React, { useEffect, useRef, useState } from "react";
import {
  Check,
  ChevronDown,
  EyeOff,
  VolumeX,
  ArrowUp,
  ArrowDown,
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
import { appMeterStatusText, formatPercent, useAppMeterView } from "../lib/meterStore";
import { createPortal } from "react-dom";
import "./fusionBalance.css";
import { beginMixerGesture } from "../lib/mixerGesture";
import { compactEndpoint, type ObservedRoute } from "../lib/mixerBanks";
import { MixerReadout } from "./mixerReadout";
import { t, tr } from "../lib/i18n";
import { useAppIcon } from "../lib/iconStore";
import type { ReactNode } from "react";

interface ChannelStripProps {
  language: AppLanguage;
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
  route: ObservedRoute;
  outputLabels: ReadonlyMap<string, string>;
  profileId?: string | null;
  onMoveEarlier?: () => void;
  onMoveLater?: () => void;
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
  route, outputLabels, profileId, onMoveEarlier, onMoveLater,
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
  const context = JSON.stringify([profileId, group.group_id]);
  const [popup, setPopup] = useState<{
    kind: "streams" | "route" | "actions";
    anchor: HTMLElement;
    x: number;
    y: number;
  } | null>(null);
  const panel = useRef<HTMLDivElement | null>(null);
  const peakReadoutRef = useRef<HTMLSpanElement | null>(null);
  const moreRef = useRef<HTMLButtonElement | null>(null);
  const volumeLabel = tr(language, "Volume", "Громкость") + " · " + group.app_name;
  const hasMultiple = group.sessions.length > 1;
  const canRoute = perAppRoutingSupported && group.is_active && group.app_key !== "__system_sounds__";
  const open = (kind: NonNullable<typeof popup>["kind"], anchor: HTMLElement, pointer?: React.MouseEvent) => {
    if (popup?.kind === kind) { setPopup(null); return; }
    const rect = anchor.getBoundingClientRect();
    const width = kind === "streams" ? 288 : kind === "route" ? 224 : 192;
    const height = kind === "route" ? 250 : 340;
    const x = Math.max(8, Math.min(pointer?.clientX ?? rect.left, window.innerWidth - width - 8));
    const y = Math.max(8, Math.min(pointer?.clientY ?? rect.bottom + 4, window.innerHeight - height - 8));
    setPopup({ kind, anchor, x, y });
  };
  const close = () => {
    setPopup(null);
    popup?.anchor.focus({ preventScroll: true });
  };

  useEffect(() => {
    if (!popup) return;
    const outside = (e: Event) => {
      if (e.target instanceof Node && (panel.current?.contains(e.target) || popup.anchor.contains(e.target))) return;
      setPopup(null);
    };
    const escape = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented || e.isComposing || document.querySelector('[aria-modal="true"]')) return;
      e.preventDefault();
      e.stopPropagation();
      close();
    };
    const first = panel.current?.querySelector<HTMLElement>("button:not(:disabled)");
    first?.focus({ preventScroll: true });
    window.addEventListener("scroll", outside, true);
    window.addEventListener("resize", outside);
    window.addEventListener("pointerdown", outside, true);
    window.addEventListener("focusin", outside, true);
    window.addEventListener("keydown", escape, true);
    return () => {
      window.removeEventListener("scroll", outside, true);
      window.removeEventListener("resize", outside);
      window.removeEventListener("pointerdown", outside, true);
      window.removeEventListener("focusin", outside, true);
      window.removeEventListener("keydown", escape, true);
    };
  }, [popup]);
  useEffect(() => setPopup(null), [simple, context]);
  useEffect(() => {
    if (popup?.kind === "streams" && !hasMultiple || popup?.kind === "route" && !canRoute) close();
  }, [popup, hasMultiple, canRoute]);
  const contextPos = popup?.kind === "actions" ? popup : null;
  const position = popup ? {
    left: popup.x, top: popup.y, maxHeight: Math.max(48, window.innerHeight - popup.y - 8),
  } : undefined;
  const meterSelection = {
    appKey: isDuckTrigger ? group.app_key : "__mic__",
    enabled: duckingEnabled, consented: duckingIsolatedAppMeter, pending: duckingSourcePending,
    configGeneration: appMeterConfigGeneration,
  };
  const { state: appMeterState, lease: appMeterLease } = useAppMeterView(meterSelection);
  const appMeterReady = isDuckTrigger && appMeterState === "ready" && appMeterLease !== null;
  const suppressUnverifiedPeak = isDuckTrigger && (duckingEnabled || duckingSourcePending) && !appMeterReady;
  const triggerStatusText = appMeterStatusText(language, appMeterState);

  const status = group.peak_guard_active ? t(language, "guardedTag")
    : group.is_ducked ? t(language, "duckedTag")
    : group.is_locked ? t(language, "lockedTag")
    : isDuckTrigger ? t(language, appMeterReady ? "duckMeterTagReady" : suppressUnverifiedPeak ? "duckMeterTagUnready" : "duckMeterTagSelected")
    : group.is_muted ? t(language, "muted")
    : isDuckTarget ? t(language, "duckTargetTag")
    : !group.is_active ? tr(language, "Inactive", "Неактивно") : "";
  const mute = tr(language, "Mute", "Выключить звук") + " · " + group.app_name;
  const routeTip = tr(language, "Observed output", "Наблюдаемый выход") + " · " + route.label + " · " + group.app_name;
  const setVolume = (v: number) => { if (!group.is_locked) onAppVolume(group.app_key, v); };
  const accentColor = group.is_ducked ? "rgb(var(--studio-warn))" : "var(--mx-tint)";
  const fader = {
    value: group.volume, disabled: group.is_locked, muted: group.is_muted, accentColor,
    gestureKey: context, onGesture: beginMixerGesture, ariaLabel: volumeLabel, onChange: setVolume,
  };

  return (
    <div
      onDragOver={onDragOver}
      onDrop={e => { e.preventDefault(); onDrop(); }}
      onContextMenu={e => {
        if ((e.target as HTMLElement).closest("input")) return;
        e.preventDefault(); e.stopPropagation();
        if (moreRef.current) open("actions", moreRef.current, e);
      }}
      className="mx-channel"
      data-state={isDropTarget ? "drop" : group.is_soloed ? "solo" : group.is_ducked ? "duck" : group.is_locked ? "locked" : undefined}
      data-muted={group.is_muted}
      data-dragging={isDragging}
    >
      <div className="mx-channel-tools">
            {(!simple || group.is_pinned) && (
            <button
              type="button"
              onClick={() => onTogglePin(group.app_key, !group.is_pinned)}
              aria-pressed={group.is_pinned}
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
                    ? "bg-studio-warn/10 border-studio-warn text-studio-warn"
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
        {hasMultiple && (
          <button type="button" className="mx-streams"
            onClick={e => open("streams", e.currentTarget)}
            aria-expanded={popup?.kind === "streams"}
            title={tr(language, "Streams", "Потоки") + " · " + group.app_name + " · " + group.sessions.length}>
            ×{group.sessions.length}
          </button>
        )}
        <button type="button" className="mx-more" ref={moreRef}
          onClick={e => open("actions", e.currentTarget)} aria-expanded={popup?.kind === "actions"}
          title={t(language, "channelOptsTip")} aria-label={t(language, "channelOptsTip") + " · " + group.app_name}>
          <MoreHorizontal size={16} />
        </button>
      </div>
      <div className="mx-identity" draggable={!popup} onDragEnd={onDragEnd}
        onDragStart={e => {
          e.dataTransfer.effectAllowed = "move";
          e.dataTransfer.setData("text/plain", group.group_id);
          onDragStart();
        }} title={group.app_name + (group.exe_path ? "\n" + group.exe_path : "") + "\n" + t(language, "dragHint")}>
        <AppIconImg appKey={group.app_key} inline={group.icon_base64} alt=""
          className="mx-icon" fallback={<Volume2 className="mx-icon text-studio-muted" />} />
        <div className="mx-name">
          <strong>{group.app_name}</strong>
          {status && <small title={isDuckTrigger ? triggerStatusText : status}
            aria-label={isDuckTrigger ? triggerStatusText : status}
            className={group.is_muted ? "text-studio-danger" : suppressUnverifiedPeak || group.is_ducked || group.is_locked || group.peak_guard_active
              ? "text-studio-warn" : "text-studio-muted"}>{status}</small>}
        </div>
      </div>
      {canRoute ? (
        <button type="button" className="mx-route" title={routeTip} aria-label={routeTip}
          aria-expanded={popup?.kind === "route"} onClick={e => open("route", e.currentTarget)}>
          <span>{compactEndpoint(route.label)}</span><ChevronDown size={13} />
        </button>
      ) : (
        <div className="mx-route" title={routeTip}><span>{compactEndpoint(route.label)}</span></div>
      )}

      <div className="mx-ms">
        <button type="button" className="mx-mute" aria-pressed={group.is_muted} title={mute} aria-label={mute}
          onClick={() => onAppMute(group.app_key, !group.is_muted)}>
          {simple ? (group.is_muted ? <VolumeX size={17} /> : <Volume2 size={17} />) : "M"}
        </button>
        {(!simple || group.is_soloed) && (
          <button type="button" className="mx-solo" aria-pressed={group.is_soloed}
            aria-label={"Solo · " + group.app_name} onClick={() => onAppSolo(group.app_key, !group.is_soloed)}>S</button>
        )}
      </div>
      <div className="mx-gain">
        {simple
          ? <HorizontalStudioFader {...fader} resetValue={1} wheelAdjust={false} />
          : <VerticalStudioFader {...fader} language={language} compactHeight scale="app" />}
        {suppressUnverifiedPeak ? (
          <div role="img" title={triggerStatusText} aria-label={triggerStatusText}
            className="mx-meter border border-studio-warn/50 rounded" />
        ) : (
          <PeakMeterCanvas key={appMeterLease ?? "windows"}
            isolatedMeter={appMeterReady && appMeterLease ? { selection: meterSelection, lease: appMeterLease } : undefined}
            source="group" sourceKey={group.group_id} orientation={simple ? "horizontal" : "vertical"}
            muted={group.is_muted || !group.is_active} clipTooltip={t(language, "clipTip")}
            peakReadoutRef={peakReadoutRef} className="mx-meter" />
        )}
      </div>
      <MixerReadout key={context + group.is_locked} label={volumeLabel} language={language} volume={group.volume}
        app muted={group.is_muted} disabled={group.is_locked} peak={simple ? undefined : peakReadoutRef}
        unverified={!simple && suppressUnverifiedPeak} onCommit={setVolume} />
      <StereoPanControl key={JSON.stringify([context, group.app_key, group.is_locked, group.is_active, simple])}
        language={language} simple={!!simple} appName={group.app_name} balance={group.balance ?? 0}
        disabled={group.is_locked || !group.is_active} onChange={b => onAppBalance(group.app_key, b)} />

      {popup?.kind === "streams" && hasMultiple && createPortal(
        <div ref={panel} style={position} onWheel={e => e.stopPropagation()} role="group"
          aria-label={group.app_name + " · " + t(language, "streamsLabel")}
          className="mx-popup fixed overflow-y-auto z-50 w-72 bg-studio-strip border border-studio-border rounded p-2 shadow-2xl">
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
            onClick={close} aria-label={tr(language, 'Close', 'Закрыть')}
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
                  title={outputLabels.get(sess.device_id) ?? sess.device_name}
                  className="text-[9px] mono-num px-1 py-0.5 bg-studio-active border border-studio-border rounded-sm text-studio-accent truncate max-w-[140px]"
                >
                  {compactEndpoint(outputLabels.get(sess.device_id) ?? sess.device_name)}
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
                    ariaLabel={volumeLabel + " · " + sess.display_name}
                     onGesture={beginMixerGesture} gestureKey={context + sess.session_id}
                     wheelAdjust={false}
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
                  aria-pressed={sess.muted}
                  aria-label={mute + " · " + sess.display_name}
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
      </div>, document.body
      )}

      {popup?.kind === "route" && canRoute && createPortal(
        <div ref={panel} style={position} onWheel={e => e.stopPropagation()} role="group"
          aria-label={routeTip} className="mx-popup fixed overflow-y-auto z-50 w-56 bg-studio-active border border-studio-border rounded p-1 shadow-xl">
          <div className="px-2 py-1 text-[9px] uppercase tracking-wider text-studio-dim border-b border-studio-border mb-1">
            {t(language, "routeOutputTitle")}: {group.app_name}
          </div>
          <p className="px-2 py-1 text-xs text-studio-muted break-words">{routeTip}</p>
          <div className="max-h-44 overflow-y-auto flex flex-col gap-0.5">
            {outputs.map((dev) => {
              const selected = dev.id === route.id;
              return (
                <button
                  key={dev.id}
                  type="button"
                  onClick={() => {
                    close();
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
              close();
              onRouteAppOutput(group.app_key, null);
            }}
            className="mt-1 pt-1 border-t border-studio-border w-full flex items-center gap-1.5 px-2 py-1 text-left text-[10px] text-studio-muted hover:text-studio-text hover:bg-studio-strip rounded-sm"
          >
            <RotateCcw className="w-3 h-3" />
            <span>{t(language, "resetDefaultOut")}</span>
          </button>
        </div>, document.body
      )}
      {contextPos && createPortal(
        <div
          ref={panel} role="group" aria-label={group.app_name}
          onWheel={e => e.stopPropagation()}
          style={{ left: contextPos.x, top: contextPos.y, maxHeight: Math.max(48, window.innerHeight - contextPos.y - 8) }}
          className="fixed z-50 overflow-y-auto overscroll-contain w-48 mx-popup bg-studio-active border border-studio-border rounded p-1 shadow-2xl text-xs"
        >
          <div className="px-2 py-1 text-[10px] mono-num text-studio-dim border-b border-studio-border mb-1 truncate">
            {group.app_name}
          </div>
          {([onMoveEarlier, onMoveLater] as const).map((move, i) => (
            <button key={i} type="button" disabled={!move}
              onClick={() => { close(); move?.(); }}
              className="w-full flex items-center gap-2 px-2 py-1.5 text-left rounded-sm hover:bg-studio-strip disabled:opacity-40">
              {i ? <ArrowDown size={14} /> : <ArrowUp size={14} />}
              {i ? tr(language, "Move later", "Сдвинуть вперёд") : tr(language, "Move earlier", "Сдвинуть назад")}
            </button>
          ))}
          <button
            type="button"
            disabled={group.is_locked}
            onClick={() => {
              close();
              if (!group.is_locked) onAppVolume(group.app_key, 1.0);
            }}
            className="w-full flex items-center gap-2 px-2 py-1.5 text-left rounded-sm text-studio-text hover:bg-studio-strip disabled:opacity-40 disabled:cursor-not-allowed"
          >
            <RotateCcw className="w-3.5 h-3.5 text-studio-accent" />
            <span>{t(language, "resetTo100")}</span>
          </button>

          {Math.round((group.balance ?? 0) * 100) !== 0 && (
            <button
              type="button"
              disabled={group.is_locked || !group.is_active}
              onClick={() => {
                close();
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
              close();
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
              close();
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
              close();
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
                      close();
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
              close();
              onHideApp(group.app_key, group.app_name);
            }}
            className="mt-0.5 pt-1 border-t border-studio-border w-full flex items-center gap-2 px-2 py-1.5 text-left rounded-sm text-studio-danger hover:bg-studio-strip"
          >
            <EyeOff className="w-3.5 h-3.5" />
            <span>{t(language, "hideApp")}</span>
          </button>
        </div>, document.body
      )}
    </div>
  );
}

function StereoPanControl({
  language, appName, balance, disabled, simple, onChange,
}: {
  language: AppLanguage;
  appName: string;
  balance: number;
  disabled: boolean;
  simple: boolean;
  onChange: (balance: number) => void;
}) {
  const bar = useRef<HTMLDivElement>(null);
  const drag = useRef<{
    id: number;
    node: HTMLDivElement;
    left: number;
    width: number;
    offset: number;
    lastX: number | null;
    unlock: () => void;
  } | null>(null);
  const timer = useRef<number | undefined>();
  const [focused, setFocused] = useState(false);
  const [draft, setDraft] = useState<number | null>(null);
  const reported = Math.round(Math.max(-1, Math.min(1, balance)) * 100);
  const value = draft ?? reported;
  // The Simple row normally hides a centered balance. Do not unmount its
  // captured control in the middle of a left-to-right move or keyboard edit.
  const visible = !simple || focused || value !== 0;
  const current = useRef(value);
  current.current = value;

  // The host sends optimistic updates immediately. Keep only a short visual
  // grace period for older snapshots in flight; no audio call uses this timer.
  const settle = () => {
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setDraft(null), 220);
  };
  const write = (percent: number) => {
    const next = Math.max(-100, Math.min(100, Math.round(percent)));
    if (next === current.current) return;
    current.current = next;
    setDraft(next);
    onChange(next / 100);
    if (!drag.current) settle();
  };

  const release = React.useCallback(() => {
    const session = drag.current;
    if (!session) return;
    drag.current = null;
    session.unlock();
    if (session.node.hasPointerCapture(session.id)) session.node.releasePointerCapture(session.id);
  }, []);
  React.useLayoutEffect(() => () => {
    window.clearTimeout(timer.current);
    release();
  }, [release]);

  const finish = () => {
    if (!drag.current) return;
    release();
    settle();
  };
  const move = (x: number) => {
    const session = drag.current;
    if (!session || x === session.lastX) return;
    session.lastX = x;
    const dx = x - session.left;
    const p = dx <= 0 ? -100 : dx >= session.width ? 100 : (dx - session.offset) / session.width * 200 - 100;
    write(Math.abs(p) < 2.5 ? 0 : p);
  };

  const wheelWrite = useRef(write);
  wheelWrite.current = write;
  useEffect(() => {
    const node = bar.current;
    if (!node || disabled) return;
    const wheel = (e: WheelEvent) => {
      if (!e.altKey || !e.deltaY || e.ctrlKey || e.metaKey || drag.current || document.activeElement !== node) return;
      e.preventDefault();
      e.stopPropagation();
      wheelWrite.current(current.current - Math.sign(e.deltaY) * (e.shiftKey ? 10 : 1));
    };
    node.addEventListener("wheel", wheel, { passive: false });
    return () => node.removeEventListener("wheel", wheel);
  }, [disabled, visible]);

  if (!visible) return null;
  const pos = 50 + value / 2;
  const label = value === 0 ? "C" : (value < 0 ? "L " : "R ") + Math.abs(value) + "%";
  const valueText = value === 0 ? tr(language, "Center", "Центр")
    : (value < 0 ? tr(language, "Left", "Влево") : tr(language, "Right", "Вправо")) + " " + Math.abs(value) + "%";
  return (
    <div className="mx-pan">
      <div
        ref={bar}
        className="mx-balance"
        role="slider"
        tabIndex={disabled ? -1 : 0}
        aria-label={tr(language, `Stereo balance: ${appName}`, `Стереобаланс: ${appName}`)}
        aria-orientation="horizontal"
        aria-valuemin={-100}
        aria-valuemax={100}
        aria-valuenow={value}
        aria-valuetext={valueText}
        aria-disabled={disabled}
        data-panned={value !== 0}
        title={tr(language, "Stereo balance · Arrows ±1% · Shift ±10% · Enter or double-click to center",
          "Стереобаланс · Стрелки ±1% · Shift ±10% · Enter или двойной щелчок для сброса")}
        onFocus={() => { if (simple) setFocused(true); }}
        onBlur={() => { finish(); setFocused(false); }}
        onKeyDown={e => {
          if (disabled || drag.current || e.ctrlKey || e.metaKey || e.altKey || e.nativeEvent.isComposing) return;
          const step = e.shiftKey ? 10 : 1;
          let next: number;
          switch (e.key) {
            case "ArrowLeft": case "ArrowDown": next = current.current - step; break;
            case "ArrowRight": case "ArrowUp": next = current.current + step; break;
            case "PageUp": next = current.current + 10; break;
            case "PageDown": next = current.current - 10; break;
            case "Home": next = -100; break;
            case "End": next = 100; break;
            case "Enter": case " ": next = 0; break;
            default: return;
          }
          e.preventDefault();
          e.stopPropagation();
          write(next);
        }}
        onPointerDown={e => {
          if (disabled || drag.current || e.button !== 0) return;
          e.preventDefault();
          const node = e.currentTarget;
          node.focus({ preventScroll: true });
          node.setPointerCapture(e.pointerId);
          // Measure the inner rail once. Changing C to L 100% cannot alter
          // gesture geometry. Grabbing the thumb preserves the grab offset.
          const rect = node.querySelector<HTMLElement>(".mx-balance-track")!.getBoundingClientRect();
          const width = Math.max(1, rect.width);
          const dx = e.clientX - (rect.left + width * pos / 100);
          const grabbed = Math.abs(dx) <= 5 && e.clientY >= rect.top - 5;
          const unlock = beginMixerGesture();
          window.clearTimeout(timer.current);
          setDraft(value);
          drag.current = {
            node, id: e.pointerId, left: rect.left, width, offset: grabbed ? dx : 0, lastX: grabbed ? e.clientX : null,
            unlock() {
              window.removeEventListener("blur", finish);
              unlock();
            },
          };
          window.addEventListener("blur", finish);
          if (!grabbed) move(e.clientX);
        }}
        onPointerMove={e => { if (drag.current?.id === e.pointerId) move(e.clientX); }}
        onPointerUp={e => {
          if (drag.current?.id !== e.pointerId) return;
          move(e.clientX);
          finish();
        }}
        onPointerCancel={e => { if (drag.current?.id === e.pointerId) finish(); }}
        onLostPointerCapture={e => { if (drag.current?.id === e.pointerId) finish(); }}
        onDoubleClick={e => {
          if (disabled) return;
          e.stopPropagation();
          write(0);
        }}
      >
        <span className="mx-balance-label" aria-hidden="true"><span>L</span><b>{label}</b><span>R</span></span>
        <span className="mx-balance-track" aria-hidden="true">
          <span className="mx-balance-fill" style={{ left: Math.min(50, pos) + "%", width: Math.abs(value) / 2 + "%" }} />
          <span className="mx-balance-thumb" style={{ left: pos + "%" }} />
        </span>
      </div>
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
