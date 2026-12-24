import React, { useRef, useState } from "react";
import type { AppLanguage } from "../types/audio";
import { tr } from "../lib/i18n";

interface VerticalStudioFaderProps {
  value: number;
  muted?: boolean;
  disabled?: boolean;
  accentColor?: string;
  compactHeight?: boolean;
  onChange: (vol: number) => void;
  resetValue?: number;
  /** "app": perceptual app slider (gain = value², see `appVolumeDbString`); "device": endpoint. */
  scale?: "app" | "device";
  language?: AppLanguage;
}

/** dB marks at the slider position where the app's real gain (value²) has that level. */
const APP_TICKS = [
  { label: "0", norm: 1.0 },
  { label: "-6", norm: 10 ** (-6 / 40) },
  { label: "-12", norm: 10 ** (-12 / 40) },
  { label: "-24", norm: 10 ** (-24 / 40) },
  { label: "-∞", norm: 0.0 },
];

const DEVICE_TICKS = [
  { label: "0", norm: 1.0 },
  { label: "-6", norm: 0.875 },
  { label: "-12", norm: 0.75 },
  { label: "-24", norm: 0.5 },
  { label: "-∞", norm: 0.0 },
];

export function VerticalStudioFader({
  value,
  muted = false,
  disabled = false,
  accentColor = "rgb(var(--studio-accent))",
  compactHeight = false,
  onChange,
  resetValue = 1.0,
  scale = "device",
  language = "en",
}: VerticalStudioFaderProps) {
  const trackRef = useRef<HTMLDivElement | null>(null);
  const [dragging, setDragging] = useState(false);

  const updateFromClientY = (clientY: number) => {
    if (disabled) return;
    const el = trackRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const usable = Math.max(1, rect.height - 16);
    const rel = 1 - (clientY - (rect.top + 8)) / usable;
    onChange(Math.max(0, Math.min(1, rel)));
  };

  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (disabled) return;
    e.preventDefault();
    e.currentTarget.setPointerCapture(e.pointerId);
    setDragging(true);
    updateFromClientY(e.clientY);
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!dragging || disabled) return;
    updateFromClientY(e.clientY);
  };

  const handlePointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    if (dragging) {
      e.currentTarget.releasePointerCapture(e.pointerId);
      setDragging(false);
    }
  };

  const pct = Math.max(0, Math.min(1, value)) * 100;

  return (
    <div
      ref={trackRef}
      onPointerDown={handlePointerDown}
      onPointerMove={handlePointerMove}
      onPointerUp={handlePointerUp}
      onDoubleClick={(e) => {
        if (disabled) return;
        e.stopPropagation();
        onChange(resetValue);
      }}
      title={
        disabled
          ? tr(language, "Channel locked: unlock it to change the volume", "Канал заблокирован: разблокируйте, чтобы менять громкость")
          : tr(language, "Drag or turn the wheel · Double-click: reset", "Тяните или крутите колесо · Двойной клик: сброс")
      }
      className={`relative w-9 ${compactHeight ? "h-full min-h-[96px] max-h-[116px]" : "h-44"} flex items-center justify-center touch-none ${
        disabled ? "cursor-not-allowed opacity-85" : "cursor-ns-resize"
      }`}
    >
      <div className="absolute inset-y-2 left-0 w-4 pointer-events-none">
        {(scale === "app" ? APP_TICKS : DEVICE_TICKS).map((tick) => (
          <div
            key={tick.label}
            style={{ bottom: `${tick.norm * 100}%` }}
            className="absolute left-0 translate-y-1/2 flex items-center gap-0.5 leading-none"
          >
            <span className="text-[7px] mono-num text-studio-dim w-3 text-right">
              {tick.label}
            </span>
            <div className="w-1 h-px bg-studio-control" />
          </div>
        ))}
      </div>

      <div className="relative ml-2.5 w-1.5 h-full py-2 flex flex-col justify-end bg-studio-canvas border border-studio-track rounded-sm overflow-hidden shadow-inner">
        <div
          className="w-full transition-[background-color]"
          style={{
            height: `${pct}%`,
            backgroundColor: muted ? "rgb(var(--studio-control))" : accentColor,
          }}
        />
      </div>

      <div
        className="absolute left-1/2 ml-1.5 -translate-x-1/2 w-6 h-3.5 rounded-sm border pointer-events-none flex flex-col items-center justify-center bg-studio-thumb border-studio-thumb-edge"
        style={{
          bottom: `calc(${pct}% * ${compactHeight ? 0.85 : 0.88} + 1px)`,
          borderColor: dragging ? "rgb(var(--studio-focus))" : "rgb(var(--studio-thumb-edge))",
          boxShadow: "0 2px 4px rgb(var(--studio-shadow) / 0.35)",
        }}
      >
        <div className="w-4 h-[1px] bg-studio-thumb-mark/40 mb-[1px]" />
        <div className="w-4 h-[1.5px] bg-studio-thumb-mark" />
        <div className="w-4 h-[1px] bg-studio-thumb-mark/40 mt-[1px]" />
      </div>
    </div>
  );
}

interface HorizontalStudioFaderProps {
  value: number;
  min?: number;
  max?: number;
  step?: number;
  muted?: boolean;
  disabled?: boolean;
  accentColor?: string;
  resetValue?: number;
  ariaLabel?: string;
  /** Simple rows leave plain wheel gestures to the scrolling list. */
  wheelAdjust?: boolean;
  onChange: (val: number) => void;
  className?: string;
}

export function HorizontalStudioFader({
  value,
  min = 0,
  max = 1,
  step = 0.01,
  muted = false,
  disabled = false,
  accentColor = "rgb(var(--studio-accent))",
  resetValue,
  ariaLabel,
  wheelAdjust = true,
  onChange,
  className = "",
}: HorizontalStudioFaderProps) {
  const trackRef = useRef<HTMLDivElement | null>(null);
  const [dragging, setDragging] = useState(false);

  const clampAndSnap = (raw: number) => {
    const clamped = Math.max(min, Math.min(max, raw));
    if (step <= 0) return clamped;
    const snapped = Math.round((clamped - min) / step) * step + min;
    return Math.max(min, Math.min(max, Number(snapped.toFixed(6))));
  };

  const updateFromClientX = (clientX: number) => {
    if (disabled) return;
    const el = trackRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const usable = Math.max(1, rect.width - 12);
    const ratio = Math.max(0, Math.min(1, (clientX - (rect.left + 6)) / usable));
    onChange(clampAndSnap(min + ratio * (max - min)));
  };

  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (disabled) return;
    e.preventDefault();
    e.currentTarget.setPointerCapture(e.pointerId);
    setDragging(true);
    updateFromClientX(e.clientX);
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!dragging || disabled) return;
    updateFromClientX(e.clientX);
  };

  const handlePointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    if (dragging) {
      e.currentTarget.releasePointerCapture(e.pointerId);
      setDragging(false);
    }
  };

  const handleWheel = (e: React.WheelEvent<HTMLDivElement>) => {
    if (disabled || !wheelAdjust) return;
    e.preventDefault();
    e.stopPropagation();
    const mult = e.shiftKey ? 5 : 1;
    const delta = (e.deltaY < 0 ? 1 : -1) * step * mult;
    onChange(clampAndSnap(value + delta));
  };

  const span = Math.max(0.0001, max - min);
  const ratio = Math.max(0, Math.min(1, (value - min) / span));
  const pct = ratio * 100;

  return (
    <div
      ref={trackRef}
      role="slider"
      tabIndex={0}
      aria-label={ariaLabel}
      aria-valuemin={min}
      aria-valuemax={max}
      aria-valuenow={value}
      aria-disabled={disabled}
      onPointerDown={handlePointerDown}
      onPointerMove={handlePointerMove}
      onPointerUp={handlePointerUp}
      onWheel={wheelAdjust ? handleWheel : undefined}
      onDoubleClick={(e) => {
        if (disabled) return;
        if (typeof resetValue === "number") {
          e.stopPropagation();
          onChange(resetValue);
        }
      }}
      onKeyDown={(e) => {
        if (disabled) return;
        if (e.key === "ArrowRight" || e.key === "ArrowUp") {
          e.preventDefault();
          onChange(clampAndSnap(value + step));
        } else if (e.key === "ArrowLeft" || e.key === "ArrowDown") {
          e.preventDefault();
          onChange(clampAndSnap(value - step));
        }
      }}
      className={`relative h-5 flex items-center touch-none select-none focus:outline-none ${
        disabled ? "cursor-not-allowed opacity-80" : "cursor-ew-resize"
      } ${className}`}
    >
      {/* Recessed horizontal track */}
      <div className="relative w-full h-1.5 bg-studio-canvas border border-studio-track rounded-sm overflow-hidden">
        <div
          className="h-full transition-[background-color]"
          style={{
            width: `${pct}%`,
            backgroundColor: muted ? "rgb(var(--studio-control))" : accentColor,
          }}
        />
      </div>

      {/* High-contrast horizontal fader cap */}
      <div
        className="absolute top-1/2 -translate-y-1/2 -translate-x-1/2 w-3 h-3 rounded-full border pointer-events-none flex items-center justify-center bg-studio-thumb border-studio-thumb-edge"
        style={{
          left: `calc(${pct}% * 0.92 + 4%)`,
          borderColor: dragging ? "rgb(var(--studio-focus))" : "rgb(var(--studio-thumb-edge))",
        }}
      >
        <div className="w-px h-1.5 bg-studio-thumb-mark" />
      </div>
    </div>
  );
}
