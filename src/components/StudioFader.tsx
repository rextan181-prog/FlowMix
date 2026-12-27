import React, { useEffect, useRef, useState } from "react";
import type { AppLanguage } from "../types/audio";
import { tr } from "../lib/i18n";

interface GestureProps {
  /** Stable identity of the endpoint or editing context. */
  gestureKey?: string;
  onGesture?: () => () => void;
}

interface VerticalStudioFaderProps extends GestureProps {
  value: number;
  muted?: boolean;
  disabled?: boolean;
  accentColor?: string;
  compactHeight?: boolean;
  onChange: (vol: number) => void;
  resetValue?: number;
  ariaLabel: string;
  scale?: "app" | "device";
  language?: AppLanguage;
}

interface HorizontalStudioFaderProps extends GestureProps {
  value: number;
  min?: number;
  max?: number;
  step?: number;
  muted?: boolean;
  disabled?: boolean;
  accentColor?: string;
  resetValue?: number;
  ariaLabel?: string;
  /** Opt out of explicit Alt + wheel on the focused slider. Plain wheel always scrolls. */
  wheelAdjust?: boolean;
  onChange: (val: number) => void;
  className?: string;
}

interface Gesture {
  id: number;
  key?: string;
  node: HTMLDivElement;
  start: number;
  length: number;
  last?: number;
  release: () => void;
}

/** Measure once per gesture. The visible cap and the pointer share the same
 * insets, including at 0 and 100%. No animation or IPC round-trip in this path. */
function useSlider({
  vertical, value, min, max, step, disabled, gestureKey, onGesture, onChange, wheelAdjust,
}: HorizontalStudioFaderProps & {
  vertical: boolean; min: number; max: number; step: number;
}) {
  const track = useRef<HTMLDivElement | null>(null);
  const active = useRef<Gesture | null>(null);
  const [draft, setDraft] = useState<number | null>(null);
  const adjust = useRef<(direction: number) => void>(() => undefined);
  const clamp = (x: number) => Math.max(min, Math.min(max, x));
  const snap = (x: number) => step <= 0 || x <= min || x >= max ? clamp(x)
    : clamp(+((Math.round((x - min) / step) * step) + min).toFixed(6));

  const finish = () => {
    const g = active.current;
    if (!g) return;
    active.current = null;
    setDraft(null);
    if (g.node.hasPointerCapture(g.id)) g.node.releasePointerCapture(g.id);
    g.release();
  };

  useEffect(() => finish, [gestureKey, disabled, min, max, step]);
  adjust.current = direction => {
    if (!disabled && !active.current) onChange(snap(value + direction * (vertical ? 0.02 : step)));
  };
  useEffect(() => {
    const node = track.current;
    if (!node || disabled || !wheelAdjust) return;
    function wheel(e: WheelEvent) {
      if (!e.altKey || !e.deltaY || e.ctrlKey || e.metaKey || node !== document.activeElement) return;
      e.preventDefault();
      e.stopPropagation();
      adjust.current((e.deltaY < 0 ? 1 : -1) * (e.shiftKey ? 5 : 1));
    }
    node.addEventListener("wheel", wheel, { passive: false });
    return () => node.removeEventListener("wheel", wheel);
  }, [wheelAdjust, disabled]);

  const update = (e: React.PointerEvent<HTMLDivElement>) => {
    const g = active.current;
    if (!g || e.pointerId !== g.id || disabled || g.key !== gestureKey) return;
    const position = ((vertical ? e.clientY : e.clientX) - g.start) / g.length;
    const next = snap(min + (vertical ? 1 - position : position) * (max - min));
    if (next === g.last) return;
    g.last = next;
    setDraft(next);
    onChange(next);
  };

  const props = {
    ref: track,
    role: "slider",
    tabIndex: disabled ? -1 : 0,
    "aria-disabled": disabled,
    "data-dragging": draft !== null || undefined,
    onPointerDown(e: React.PointerEvent<HTMLDivElement>) {
      if (active.current || disabled || e.button !== 0) return;
      e.preventDefault();
      const node = e.currentTarget;
      node.focus({ preventScroll: true });
      node.setPointerCapture(e.pointerId);
      const bounds = node.getBoundingClientRect();
      const view = node.ownerDocument?.defaultView;
      const unlock = onGesture?.();
      const inset = vertical ? 9 : 7;
      active.current = {
        id: e.pointerId, key: gestureKey, node,
        start: (vertical ? bounds.top : bounds.left) + inset,
        length: Math.max(1, (vertical ? bounds.height : bounds.width) - 2 * inset),
        release() {
          view?.removeEventListener("blur", finish);
          unlock?.();
        },
      };
      view?.addEventListener("blur", finish);
      update(e);
    },
    onPointerMove: update,
    onPointerUp(e: React.PointerEvent<HTMLDivElement>) {
      if (active.current?.id !== e.pointerId) return;
      update(e);
      finish();
    },
    onPointerCancel(e: React.PointerEvent<HTMLDivElement>) {
      if (active.current?.id === e.pointerId) finish();
    },
    onLostPointerCapture(e: React.PointerEvent<HTMLDivElement>) {
      if (active.current?.id === e.pointerId) finish();
    },
    onBlur: finish,
    onKeyDown(e: React.KeyboardEvent<HTMLDivElement>) {
      if (disabled || active.current || e.nativeEvent?.isComposing || e.ctrlKey || e.metaKey || e.altKey) return;
      const delta = vertical ? (e.shiftKey ? 0.05 : 0.02) : step;
      const page = Math.max((max - min) / 10, delta);
      let next: number;
      switch (e.key) {
        case "ArrowRight": case "ArrowUp": next = value + delta; break;
        case "ArrowLeft": case "ArrowDown": next = value - delta; break;
        case "PageUp": next = value + page; break;
        case "PageDown": next = value - page; break;
        case "Home": next = min; break;
        case "End": next = max; break;
        default: return;
      }
      e.preventDefault();
      e.stopPropagation();
      onChange(snap(next));
    },
  };
  const current = draft ?? value;
  const pct = Math.max(0, Math.min(1, (current - min) / Math.max(0.000001, max - min))) * 100;
  return { props, current, pct };
}

// Match appVolumeDbString (perceptual app gain) and linearToDbString (endpoint).
const ticks = (scale: 20 | 40) => [0, -6, -12, -24, -Infinity].map(db => ({
  label: Number.isFinite(db) ? String(db) : "−∞", norm: 10 ** (db / scale),
}));
const APP_TICKS = ticks(40);
const DEVICE_TICKS = ticks(20);

export function VerticalStudioFader({
  value, muted = false, disabled = false, accentColor = "rgb(var(--studio-accent))",
  compactHeight, onChange, resetValue = 1, ariaLabel, scale = "device", language = "en",
  gestureKey, onGesture,
}: VerticalStudioFaderProps) {
  const { props, pct } = useSlider({
    value, min: 0, max: 1, step: 0, disabled, gestureKey, onGesture, onChange, vertical: true, wheelAdjust: true,
  });
  return (
    <div
      {...props}
      aria-label={ariaLabel}
      aria-orientation="vertical"
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(pct)}
      aria-valuetext={`${Math.round(pct)}%`}
      onDoubleClick={e => {
        if (disabled) return;
        e.stopPropagation();
        onChange(resetValue);
      }}
      title={disabled
        ? tr(language, "Unlock to change volume", "Разблокируйте канал для регулировки")
        : tr(language, "Drag · Alt + wheel when focused · Double-click to reset", "Тяните · Alt + колесо в фокусе · Двойной щелчок для сброса")}
      className={`mx-slider mx-v ${compactHeight ? "h-full" : "h-44"}`}
      style={{ color: muted ? "rgb(var(--studio-control))" : accentColor }}
    >
      <div className="mx-scale" aria-hidden="true">
        {(scale === "app" ? APP_TICKS : DEVICE_TICKS).map(tick => (
          <span key={tick.label} style={{ bottom: `${tick.norm * 100}%` }}>{tick.label}</span>
        ))}
        <div className="mx-track"><div style={{ height: `${pct}%` }} /></div>
        <div className="mx-cap" style={{ bottom: `${pct}%` }} />
      </div>
    </div>
  );
}

export function HorizontalStudioFader({
  value, min = 0, max = 1, step = 0.01, muted = false, disabled = false,
  accentColor = "rgb(var(--studio-accent))", resetValue, ariaLabel, wheelAdjust = true,
  onChange, className = "", gestureKey, onGesture,
}: HorizontalStudioFaderProps) {
  const { props, current, pct } = useSlider({
    value, min, max, step, disabled, gestureKey, onGesture, onChange, vertical: false, wheelAdjust,
  });
  return (
    <div
      {...props}
      aria-label={ariaLabel}
      aria-valuemin={min}
      aria-valuemax={max}
      aria-valuenow={current}
      aria-valuetext={min === 0 && max === 1 ? `${Math.round(pct)}%` : undefined}
      onDoubleClick={e => {
        if (disabled || typeof resetValue !== "number") return;
        e.stopPropagation();
        onChange(resetValue);
      }}
      className={`mx-slider mx-h ${className}`}
      style={{ color: muted ? "rgb(var(--studio-control))" : accentColor }}
    >
      <div className="mx-scale" aria-hidden="true">
        <div className="mx-track"><div style={{ width: `${pct}%` }} /></div>
        <div className="mx-cap" style={{ left: `${pct}%` }} />
      </div>
    </div>
  );
}
