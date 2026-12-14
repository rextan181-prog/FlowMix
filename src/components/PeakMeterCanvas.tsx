import React, { useEffect, useRef, useState } from "react";
import { meterStore } from "../lib/meterStore";

interface PeakMeterCanvasProps {
  source: "master" | "mic" | "trigger" | "group" | "session" | "output" | "input";
  sourceKey?: string;
  orientation?: "vertical" | "horizontal";
  scale?: "db" | "linear";
  thresholdMarker?: number;
  muted?: boolean;
  clipTooltip?: string;
  peakReadoutRef?: React.RefObject<HTMLSpanElement | null>;
  className?: string;
}

function peakToNormalized(peak: number, scale: "db" | "linear"): number {
  if (peak <= 0.0002) return 0;
  if (scale === "linear") {
    return Math.max(0, Math.min(1, peak));
  }
  const db = 20 * Math.log10(peak);
  return Math.max(0, Math.min(1, (db + 48) / 48));
}

function segmentColor(norm: number, scale: "db" | "linear"): string {
  // -12 dB is 0.75 on -48..0 dB scale (or ~0.25 linear); -3 dB is 0.9375 on dB scale (or ~0.71 linear)
  const yellowStart = scale === "db" ? 0.75 : 0.25;
  const redStart = scale === "db" ? 0.9375 : 0.708;
  if (norm >= redStart) return "#EF4444";
  if (norm >= yellowStart) return "#EAB308";
  return "#22C55E";
}

export function PeakMeterCanvas({
  source,
  sourceKey,
  orientation = "vertical",
  scale = "db",
  thresholdMarker,
  muted = false,
  clipTooltip = "Signal hit 0 dBFS peak (CLIP). Click to clear",
  peakReadoutRef,
  className = "",
}: PeakMeterCanvasProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const clipLatchedRef = useRef(false);
  const [clipped, setClipped] = useState(false);

  useEffect(() => {
    clipLatchedRef.current = false;
    setClipped(false);
  }, [source, sourceKey]);

  useEffect(() => {
    const canvas = canvasRef.current;
    const ctx = canvas?.getContext("2d");
    if (!canvas || !ctx) return;

    let rafId = 0;
    let displayLevel = 0;
    let peakHold = 0;
    let peakHoldLinear = 0;
    let holdFrames = 0;
    let lastTextAt = 0;
    // What was drawn last frame; a silent or steady meter is not repainted.
    let drawnSig = "";
    // Layout size comes from a ResizeObserver instead of a per-frame getBoundingClientRect()
    // in every meter.
    let cssW = Math.max(1, Math.floor(canvas.clientWidth));
    let cssH = Math.max(1, Math.floor(canvas.clientHeight));
    const ro = new ResizeObserver((entries) => {
      const box = entries[entries.length - 1]?.contentRect;
      if (!box) return;
      cssW = Math.max(1, Math.floor(box.width));
      cssH = Math.max(1, Math.floor(box.height));
    });
    ro.observe(canvas);

    const pitch = 3; // 2px segment + 1px dark gap
    const clipThreshold = scale === "db" ? 0.9375 : 0.708;
    const vertical = orientation === "vertical";

    const render = (now: number) => {
      const dpr = window.devicePixelRatio || 1;
      const w = cssW;
      const h = cssH;

      const rawPeak = muted ? 0 : meterStore.getPeak(source, sourceKey);
      if (!muted && rawPeak >= 0.99 && !clipLatchedRef.current) {
        clipLatchedRef.current = true;
        setClipped(true);
      }
      const target = peakToNormalized(rawPeak, scale);

      // Fast attack, smooth studio release ballistics
      if (target >= displayLevel) {
        displayLevel = target;
      } else {
        displayLevel = Math.max(0, displayLevel - 0.032);
      }

      if (target >= peakHold) {
        peakHold = target;
        peakHoldLinear = rawPeak;
        holdFrames = 65;
      } else if (holdFrames > 0) {
        holdFrames -= 1;
      } else {
        peakHold = Math.max(0, peakHold - 0.012);
        peakHoldLinear = Math.max(0, peakHoldLinear * 0.94);
      }

      if (peakReadoutRef?.current && now - lastTextAt >= 140) {
        lastTextAt = now;
        const text =
          muted || peakHoldLinear <= 0.0005
            ? "-∞"
            : (() => {
                const db = 20 * Math.log10(peakHoldLinear);
                return db >= -0.05 ? "0.0" : `${db.toFixed(1)}`;
              })();
        if (peakReadoutRef.current.textContent !== text) {
          peakReadoutRef.current.textContent = text;
        }
      }

      const count = Math.max(1, Math.floor((vertical ? h : w) / pitch));
      const activeCount = Math.round(displayLevel * count);
      const holdPos =
        peakHold > 0.015
          ? vertical
            ? Math.max(0, Math.min(h - 2, Math.round((1 - peakHold) * h)))
            : Math.max(0, Math.min(w - 2, Math.round(peakHold * w)))
          : -1;
      const sig = `${w}x${h}@${dpr}|${activeCount}|${holdPos}|${
        peakHold >= clipThreshold ? 1 : 0
      }|${clipLatchedRef.current ? 1 : 0}`;

      if (sig !== drawnSig) {
        drawnSig = sig;
        if (canvas.width !== Math.floor(w * dpr) || canvas.height !== Math.floor(h * dpr)) {
          canvas.width = Math.floor(w * dpr);
          canvas.height = Math.floor(h * dpr);
        }
        ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
        ctx.clearRect(0, 0, w, h);

        // Recessed studio well background
        ctx.fillStyle = "#0B0D10";
        ctx.fillRect(0, 0, w, h);

        if (vertical) {
          for (let i = 0; i < count; i++) {
            const norm = (i + 0.5) / count;
            const y = h - (i + 1) * pitch + 1;
            ctx.fillStyle = i < activeCount ? segmentColor(norm, scale) : "#171C24";
            ctx.fillRect(1, y, Math.max(1, w - 2), 2);
          }
          if (holdPos >= 0) {
            ctx.fillStyle = peakHold >= clipThreshold ? "#EF4444" : "#E2E8F0";
            ctx.fillRect(0, holdPos, w, 1.5);
          }
          if (clipLatchedRef.current) {
            ctx.fillStyle = "#EF4444";
            ctx.fillRect(0, 0, w, 4);
            ctx.fillStyle = "#FEE2E2";
            ctx.fillRect(0, 0, w, 1);
          }
        } else {
          for (let i = 0; i < count; i++) {
            const norm = (i + 0.5) / count;
            const x = i * pitch;
            ctx.fillStyle = i < activeCount ? segmentColor(norm, scale) : "#171C24";
            ctx.fillRect(x, 1, 2, Math.max(1, h - 2));
          }
          if (holdPos >= 0) {
            ctx.fillStyle = peakHold >= clipThreshold ? "#EF4444" : "#E2E8F0";
            ctx.fillRect(holdPos, 0, 1.5, h);
          }
          if (typeof thresholdMarker === "number") {
            const tx = Math.max(1, Math.min(w - 2, Math.round(thresholdMarker * w)));
            ctx.fillStyle = "#38BDF8";
            ctx.fillRect(tx, 0, 2, h);
          }
          if (clipLatchedRef.current) {
            ctx.fillStyle = "#EF4444";
            ctx.fillRect(Math.max(0, w - 4), 0, 4, h);
            ctx.fillStyle = "#FEE2E2";
            ctx.fillRect(Math.max(0, w - 1), 0, 1, h);
          }
        }
      }

      rafId = window.requestAnimationFrame(render);
    };

    rafId = window.requestAnimationFrame(render);
    return () => {
      window.cancelAnimationFrame(rafId);
      ro.disconnect();
    };
  }, [source, sourceKey, orientation, scale, thresholdMarker, muted, peakReadoutRef]);

  const handleResetClip = () => {
    if (!clipLatchedRef.current) return;
    clipLatchedRef.current = false;
    setClipped(false);
  };

  return (
    <canvas
      ref={canvasRef}
      onClick={handleResetClip}
      title={clipped ? clipTooltip : undefined}
      className={`block ${clipped ? "cursor-pointer ring-1 ring-studio-danger/80" : ""} ${className}`}
    />
  );
}
