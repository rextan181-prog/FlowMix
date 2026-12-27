import React, { useRef, useState } from "react";
import { Mic, Speaker } from "lucide-react";
import type { AppLanguage, AudioDevice, DeviceFlow } from "../types/audio";
import { PeakMeterCanvas } from "./PeakMeterCanvas";
import { VerticalStudioFader } from "./StudioFader";
import { formatPercent, linearToDbString } from "../lib/meterStore";
import {
  formatDeviceTelemetry,
  getDeviceDisplayName,
  getShortDeviceDisplayName,
  isBluetoothHfpDevice,
  t,
  tr,
} from "../lib/i18n";

interface BusStripProps {
  language: AppLanguage;
  deviceAliases: Record<string, string>;
  device: AudioDevice;
  onSelectDefault: (deviceId: string, flow: DeviceFlow) => void;
  onVolume: (deviceId: string, flow: DeviceFlow, volume: number) => void;
  onMute: (deviceId: string, flow: DeviceFlow, muted: boolean) => void;
}

export function BusStrip({
  language,
  deviceAliases,
  device,
  onSelectDefault,
  onVolume,
  onMute,
}: BusStripProps) {
  const [editingVol, setEditingVol] = useState(false);
  const [draftVol, setDraftVol] = useState("");
  const editingVolRef = useRef(false);
  const volumeReadoutRef = useRef<HTMLDivElement | null>(null);
  const peakReadoutRef = useRef<HTMLSpanElement | null>(null);

  const isCapture = device.flow === "capture";
  const isHfp = isBluetoothHfpDevice(device);
  const telemetry = formatDeviceTelemetry(device);
  const accentColor = isCapture ? "rgb(var(--studio-green))" : "rgb(var(--studio-accent))";
  const displayName = getDeviceDisplayName(device, deviceAliases);
  const compactBadge = getShortDeviceDisplayName(
    device.id,
    displayName,
    deviceAliases
  );

  const volumeLabel = tr(language, `Volume: ${displayName}`, `\u0413\u0440\u043e\u043c\u043a\u043e\u0441\u0442\u044c: ${displayName}`);
  const beginVolumeEdit = () => {
    if (editingVolRef.current) return;
    editingVolRef.current = true;
    setDraftVol(String(Math.round(device.volume * 100)));
    setEditingVol(true);
  };
  const finishVolumeEdit = (commit: boolean, returnFocus = false) => {
    if (!editingVolRef.current) return;
    editingVolRef.current = false;
    setEditingVol(false);
    if (commit) {
      const parsed = Number.parseFloat(draftVol.replace("%", "").trim());
      if (!Number.isNaN(parsed)) {
        onVolume(device.id, device.flow, Math.max(0, Math.min(100, parsed)) / 100);
      }
    }
    if (returnFocus) requestAnimationFrame(() => volumeReadoutRef.current?.focus({ preventScroll: true }));
  };

  const handleWheel = (e: React.WheelEvent<HTMLDivElement>) => {
    e.stopPropagation();
    const step = e.shiftKey ? 0.05 : 0.02;
    const next = Math.max(0, Math.min(1, device.volume + (e.deltaY < 0 ? step : -step)));
    onVolume(device.id, device.flow, next);
  };

  return (
    <div
      onWheel={handleWheel}
      className={`relative w-[114px] min-h-[300px] shrink-0 bg-studio-strip border rounded flex flex-col justify-between gap-1 p-1.5 pt-2 select-none transition-colors overflow-hidden ${
        device.is_default
          ? isCapture
            ? "border-studio-green/70"
            : "border-studio-accent/80"
          : "border-studio-border"
      }`}
    >
      {/* Top 2px Status LED */}
      <div
        className={`absolute inset-x-0 top-0 h-[2px] ${
          device.muted
            ? "bg-studio-danger"
            : isHfp
              ? "bg-studio-warn"
              : isCapture
                ? device.is_default
                  ? "bg-studio-green"
                  : "bg-studio-green/40"
                : device.is_default
                  ? "bg-studio-accent"
                  : "bg-studio-border"
        }`}
      />
      {/* Header */}
      <div className="shrink-0 flex flex-col items-center gap-1">
        <div className="w-full flex items-center justify-between gap-1">
          <span
            className={`text-[9px] mono-num font-semibold px-1 py-0.5 rounded-sm border ${
              isCapture
                ? "bg-studio-green/10 border-studio-green/50 text-studio-green"
                : "bg-studio-accent/10 border-studio-accent/50 text-studio-accent"
            }`}
          >
            {isCapture ? t(language, "in") : t(language, "out")}
          </span>

          {device.is_default ? (
            <span className="text-[8px] mono-num font-semibold px-1 py-0.5 rounded-sm bg-studio-active border border-studio-border text-studio-text">
              {t(language, "busDefault")}
            </span>
          ) : (
            <button
              type="button"
              onClick={() => onSelectDefault(device.id, device.flow)}
              title={t(language, "busSetDefault")}
              className="text-[8px] mono-num px-1 py-0.5 rounded-sm border border-studio-border text-studio-dim hover:text-studio-accent hover:border-studio-accent"
            >
              SET
            </button>
          )}
        </div>

        <button
          type="button"
          onClick={() => {
            if (!device.is_default) onSelectDefault(device.id, device.flow);
          }}
          title={`${device.name}\n${device.is_default ? "" : t(language, "busSetDefault")}`}
          className="w-full flex flex-col items-center gap-1 group cursor-pointer"
        >
          <div
            className={`w-7 h-7 rounded bg-studio-bg border flex items-center justify-center ${
              device.is_default
                ? isCapture
                  ? "border-studio-green/70"
                  : "border-studio-accent/70"
                : "border-studio-border group-hover:border-studio-dim"
            }`}
          >
            {isCapture ? (
              <Mic className={`w-3.5 h-3.5 ${device.muted ? "text-studio-danger" : "text-studio-green"}`} />
            ) : (
              <Speaker className={`w-3.5 h-3.5 ${device.muted ? "text-studio-danger" : "text-studio-accent"}`} />
            )}
          </div>
          <div className="w-full text-center text-[10px] font-medium text-studio-text truncate leading-tight">
            {compactBadge}
          </div>
          {telemetry && (
            <span
              title={isHfp ? t(language, "hfpWarningTip") : undefined}
              className={`px-1 py-0.5 text-[8px] mono-num rounded-sm border leading-none ${
                isHfp
                  ? "bg-studio-warn/10 border-studio-warn text-studio-warn font-semibold"
                  : "bg-studio-bg border-studio-border/80 text-studio-dim"
              }`}
            >
              {telemetry}
            </span>
          )}
        </button>
      </div>

      {/* Fader + 60 FPS Device Meter */}
      <div className="flex-1 min-h-[96px] max-h-[116px] flex items-center justify-center gap-1.5 my-0.5">
        <VerticalStudioFader
          language={language}
          value={device.volume}
          muted={device.muted}
          accentColor={accentColor}
          compactHeight
          ariaLabel={volumeLabel}
          onChange={(v) => onVolume(device.id, device.flow, v)}
        />
        <PeakMeterCanvas
          source={isCapture ? "input" : "output"}
          sourceKey={device.id}
          orientation="vertical"
          muted={device.muted}
          peakReadoutRef={peakReadoutRef}
          className="w-2.5 h-full min-h-[96px] max-h-[116px] border border-studio-border rounded-sm"
        />
      </div>

      {/* Footer */}
      <div className="shrink-0 flex flex-col gap-1">
        <div
          ref={volumeReadoutRef}
          role={editingVol ? undefined : "button"}
          tabIndex={editingVol ? undefined : 0}
          aria-label={editingVol ? undefined : `${volumeLabel}, ${formatPercent(device.volume)}. ${t(language, "clickToTypeVol")}`}
          onClick={beginVolumeEdit}
          onKeyDown={(e) => {
            if (editingVol || e.ctrlKey || e.altKey || e.metaKey ||
                (e.key !== "Enter" && e.key !== " ")) return;
            e.preventDefault();
            e.stopPropagation();
            beginVolumeEdit();
          }}
          title={t(language, "clickToTypeVol")}
          className="text-center leading-tight bg-studio-bg border border-studio-border hover:border-studio-dim rounded-sm py-0.5 cursor-text focus-visible:outline focus-visible:outline-1 focus-visible:outline-studio-focus"
        >
          {editingVol ? (
            <input
              type="text"
              value={draftVol}
              aria-label={volumeLabel}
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
                  {formatPercent(device.volume)}
                </div>
                <div className="text-[9px] mono-num text-studio-muted">
                  {device.muted ? t(language, "muted") : linearToDbString(device.volume)}
                </div>
              </div>
              <div className="text-right leading-none">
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

        <button
          type="button"
          onClick={() => onMute(device.id, device.flow, !device.muted)}
          className={`w-full py-1 text-[11px] mono-num font-semibold rounded-sm border transition-colors ${
            device.muted
              ? "bg-studio-danger/10 border-studio-danger text-studio-danger"
              : "bg-studio-active border-studio-border text-studio-muted hover:text-studio-text"
          }`}
        >
          M
        </button>
      </div>
    </div>
  );
}
