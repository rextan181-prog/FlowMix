import { useEffect, useRef, useState } from "react";
import { Keyboard, SlidersHorizontal, X } from "lucide-react";
import { WindowsDuckingNotice } from "./WindowsDuckingNotice";
import type {
  AppChannelGroup,
  AppLanguage,
  AudioDevice,
  DuckingConfig,
  HoldDuckShortcut,
} from "../types/audio";
import { HorizontalStudioFader } from "./StudioFader";
import { meterStore } from "../lib/meterStore";
import { captureKeyboardEvent } from "../lib/hotkeys";
import { getDeviceDisplayName, t, tr } from "../lib/i18n";

function percentile(values: number[], p: number): number {
  if (values.length === 0) return 0;
  const sorted = [...values].sort((a, b) => a - b);
  const idx = Math.min(sorted.length - 1, Math.max(0, Math.floor(p * (sorted.length - 1))));
  return sorted[idx];
}

function computeCalibratedThreshold(ambient: number[], speech: number[]): number {
  const floor = percentile(ambient, 0.9);
  const talk = Math.max(floor + 0.04, percentile(speech, 0.75));
  const raw = floor + Math.max(0.03, (talk - floor) * 0.34);
  const clamped = Math.max(0.02, Math.min(0.45, raw));
  return Math.round(clamped * 100) / 100;
}

function TriggerWaveformCanvas({
  threshold,
  active,
  hintTitle,
  onChangeThreshold,
}: {
  threshold: number;
  active: boolean;
  hintTitle: string;
  onChangeThreshold: (next: number) => void;
}) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const thresholdRef = useRef(threshold);
  const activeRef = useRef(active);
  const draggingRef = useRef(false);
  thresholdRef.current = threshold;
  activeRef.current = active;

  const mapY = (val: number) => {
    const clamped = Math.max(0, Math.min(0.65, val));
    return Math.pow(clamped / 0.65, 0.72);
  };

  const unmapY = (norm: number) => {
    const n = Math.max(0, Math.min(1, norm));
    const val = Math.pow(n, 1 / 0.72) * 0.65;
    return Math.max(0.01, Math.min(0.5, Math.round(val * 100) / 100));
  };

  const updateFromClientY = (clientY: number) => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const rect = canvas.getBoundingClientRect();
    const pad = 4;
    const usable = Math.max(4, rect.height - pad * 2);
    const rel = 1 - (clientY - (rect.top + pad)) / usable;
    onChangeThreshold(unmapY(rel));
  };

  useEffect(() => {
    const N = 180;
    const samples = new Float32Array(N);
    const activeFlags = new Uint8Array(N);
    let head = 0;
    let rafId = 0;

    const render = () => {
      const canvas = canvasRef.current;
      if (canvas) {
        const dpr = window.devicePixelRatio || 1;
        const rect = canvas.getBoundingClientRect();
        const w = Math.max(1, Math.floor(rect.width));
        const h = Math.max(1, Math.floor(rect.height));
        if (canvas.width !== Math.floor(w * dpr) || canvas.height !== Math.floor(h * dpr)) {
          canvas.width = Math.floor(w * dpr);
          canvas.height = Math.floor(h * dpr);
        }

        const raw = meterStore.triggerPeak;
        samples[head] = raw;
        activeFlags[head] = activeRef.current || raw >= thresholdRef.current ? 1 : 0;
        head = (head + 1) % N;

        const ctx = canvas.getContext("2d");
        if (ctx) {
          ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
          ctx.fillStyle = "#090B0E";
          ctx.fillRect(0, 0, w, h);

          // Studio graticule lines + subtle percentage scale
          ctx.strokeStyle = "rgba(35, 43, 54, 0.55)";
          ctx.lineWidth = 1;
          ctx.beginPath();
          for (const ratio of [0.25, 0.5, 0.75]) {
            const gy = Math.round(h * ratio) + 0.5;
            ctx.moveTo(0, gy);
            ctx.lineTo(w, gy);
          }
          ctx.stroke();

          // Amber active shaded zones + trace
          const pad = 4;
          const usableH = Math.max(4, h - pad * 2);
          ctx.fillStyle = "rgba(245, 158, 11, 0.16)";
          for (let i = 0; i < N; i++) {
            const idx = (head + i) % N;
            if (activeFlags[idx]) {
              const x0 = (i / (N - 1)) * w;
              const x1 = ((i + 1) / (N - 1)) * w;
              const sy = h - pad - mapY(samples[idx]) * usableH;
              ctx.fillRect(x0, sy, Math.max(1, x1 - x0), h - pad - sy);
            }
          }

          // Waveform area fill + trace
          ctx.beginPath();
          ctx.moveTo(0, h - pad);
          for (let i = 0; i < N; i++) {
            const idx = (head + i) % N;
            const x = (i / (N - 1)) * w;
            const y = h - pad - mapY(samples[idx]) * usableH;
            ctx.lineTo(x, y);
          }
          ctx.lineTo(w, h - pad);
          ctx.closePath();
          ctx.fillStyle = activeRef.current
            ? "rgba(245, 158, 11, 0.14)"
            : "rgba(56, 189, 248, 0.12)";
          ctx.fill();

          ctx.beginPath();
          for (let i = 0; i < N; i++) {
            const idx = (head + i) % N;
            const x = (i / (N - 1)) * w;
            const y = h - pad - mapY(samples[idx]) * usableH;
            if (i === 0) ctx.moveTo(x, y);
            else ctx.lineTo(x, y);
          }
          ctx.strokeStyle = activeRef.current ? "#F59E0B" : "#38BDF8";
          ctx.lineWidth = 1.5;
          ctx.stroke();

          // Draggable Dashed Threshold line + drag pill label
          const thrY = Math.max(
            pad,
            Math.min(h - pad, h - pad - mapY(thresholdRef.current) * usableH)
          );
          ctx.save();
          ctx.setLineDash([4, 3]);
          ctx.strokeStyle = activeRef.current ? "#F59E0B" : "#38BDF8";
          ctx.lineWidth = 1.25;
          ctx.beginPath();
          ctx.moveTo(0, thrY);
          ctx.lineTo(w, thrY);
          ctx.stroke();
          ctx.restore();

          // Live right-edge vertical signal LED bar integrated cleanly into scope
          const curBarH = mapY(raw) * usableH;
          ctx.fillStyle = "#171C24";
          ctx.fillRect(w - 5, pad, 3, usableH);
          ctx.fillStyle = raw >= thresholdRef.current ? "#F59E0B" : "#22C55E";
          ctx.fillRect(w - 5, h - pad - curBarH, 3, curBarH);
        }
      }
      rafId = window.requestAnimationFrame(render);
    };

    rafId = window.requestAnimationFrame(render);
    return () => window.cancelAnimationFrame(rafId);
  }, []);

  return (
    <canvas
      ref={canvasRef}
      title={hintTitle}
      onPointerDown={(e) => {
        draggingRef.current = true;
        e.currentTarget.setPointerCapture(e.pointerId);
        updateFromClientY(e.clientY);
      }}
      onPointerMove={(e) => {
        if (draggingRef.current) updateFromClientY(e.clientY);
      }}
      onPointerUp={(e) => {
        if (draggingRef.current) {
          draggingRef.current = false;
          e.currentTarget.releasePointerCapture(e.pointerId);
        }
      }}
      className="block w-full h-[66px] border border-studio-border rounded-sm cursor-ns-resize touch-none"
    />
  );
}

interface AutoDuckingPanelProps {
  language: AppLanguage;
  deviceAliases: Record<string, string>;
  config: DuckingConfig;
  holdDuck: HoldDuckShortcut;
  duckingActive: boolean;
  groups: AppChannelGroup[];
  outputs: AudioDevice[];
  inputs: AudioDevice[];
  onChange: (next: DuckingConfig) => void;
  onSaveHoldDuck: (next: HoldDuckShortcut) => void;
  onManualHoldDuck: (hold: boolean) => void;
}

export function AutoDuckingPanel({
  language,
  deviceAliases,
  config,
  holdDuck,
  duckingActive,
  groups,
  outputs,
  inputs,
  onChange,
  onSaveHoldDuck,
  onManualHoldDuck,
}: AutoDuckingPanelProps) {
  const [calState, setCalState] = useState<"idle" | "ambient" | "speak" | "done">("idle");
  const [calPct, setCalPct] = useState<number | null>(null);
  const [capturingHoldKey, setCapturingHoldKey] = useState(false);
  const [testingHold, setTestingHold] = useState(false);
  const calTimerRef = useRef<number | null>(null);

  useEffect(() => {
    if (!capturingHoldKey) return;
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.key === "Escape") {
        setCapturingHoldKey(false);
        return;
      }
      const cap = captureKeyboardEvent(e);
      if (cap) {
        setCapturingHoldKey(false);
        onSaveHoldDuck({
          enabled: true,
          modifiers: cap.modifiers,
          vk: cap.vk,
          shortcut_label: cap.shortcut_label,
        });
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [capturingHoldKey, holdDuck, onSaveHoldDuck]);

  useEffect(() => {
    return () => {
      if (calTimerRef.current !== null) {
        window.clearInterval(calTimerRef.current);
      }
    };
  }, []);

  const startCalibration = () => {
    if (calTimerRef.current !== null) {
      window.clearInterval(calTimerRef.current);
    }
    const ambient: number[] = [];
    const speech: number[] = [];
    const started = performance.now();
    setCalState("ambient");
    setCalPct(null);

    calTimerRef.current = window.setInterval(() => {
      const elapsed = performance.now() - started;
      const pk = meterStore.getPeak("trigger");
      if (elapsed < 1200) {
        ambient.push(pk);
      } else if (elapsed < 3000) {
        setCalState("speak");
        speech.push(pk);
      } else {
        if (calTimerRef.current !== null) {
          window.clearInterval(calTimerRef.current);
          calTimerRef.current = null;
        }
        const nextThr = computeCalibratedThreshold(ambient, speech);
        setCalPct(Math.round(nextThr * 100));
        setCalState("done");
        onChange({ ...config, threshold: nextThr });
        window.setTimeout(() => {
          setCalState((cur) => (cur === "done" ? "idle" : cur));
        }, 4000);
      }
    }, 35);
  };

  const knownApps = new Map<string, string>();
  for (const g of groups) {
    if (g.app_key === "__system_sounds__") continue;
    if (g.is_system_service && !config.target_app_keys.includes(g.app_key) && config.trigger_app_key !== g.app_key) {
      continue;
    }
    if (!knownApps.has(g.app_key)) {
      knownApps.set(g.app_key, g.app_name);
    }
  }
  for (const key of config.target_app_keys) {
    if (!knownApps.has(key)) {
      const name = key.split(/[\\/]/).pop() ?? key;
      knownApps.set(key, name);
    }
  }
  const isDeviceTrigger =
    config.trigger_app_key === "__mic__" ||
    config.trigger_app_key.startsWith("output::") ||
    config.trigger_app_key.startsWith("input::");
  if (!isDeviceTrigger && !knownApps.has(config.trigger_app_key)) {
    const name = config.trigger_app_key.split(/[\\/]/).pop() ?? config.trigger_app_key;
    knownApps.set(config.trigger_app_key, name);
  }

  const duckMode = config.duck_mode === "all_except" ? "all_except" : "targets";
  const whitelistKeys = config.whitelist_app_keys ?? [];

  const toggleTarget = (appKey: string) => {
    if (duckMode === "all_except") {
      const exists = whitelistKeys.includes(appKey);
      const nextWl = exists
        ? whitelistKeys.filter((k) => k !== appKey)
        : [...whitelistKeys, appKey];
      onChange({ ...config, whitelist_app_keys: nextWl });
    } else {
      const exists = config.target_app_keys.includes(appKey);
      const nextTargets = exists
        ? config.target_app_keys.filter((k) => k !== appKey)
        : [...config.target_app_keys, appKey];
      onChange({ ...config, target_app_keys: nextTargets });
    }
  };

  const appEntries = Array.from(knownApps.entries());

  return (
    <div className="grid grid-cols-1 lg:grid-cols-12 gap-3 text-xs">
      <WindowsDuckingNotice language={language} className="lg:col-span-12" />
      {/* Left: Explicit Two-Position Toggle + Trigger + Live Calibrator */}
      <div className="lg:col-span-4 bg-studio-bg border border-studio-border rounded p-2.5 flex flex-col gap-2.5">
        <div className="flex items-center justify-between gap-2">
          {/* Explicit 2-position studio switch: BYPASSED vs ACTIVE */}
          <div className="inline-flex items-center bg-studio-strip border border-studio-border rounded p-0.5">
            <button
              type="button"
              onClick={() => onChange({ ...config, enabled: false })}
              className={`px-2.5 py-1 rounded-sm text-[10px] mono-num font-semibold transition-colors border ${
                !config.enabled
                  ? "bg-studio-active border-studio-dim text-studio-muted"
                  : "border-transparent text-studio-dim hover:text-studio-muted"
              }`}
            >
              {t(language, "duckBypassed")}
            </button>
            <button
              type="button"
              onClick={() => onChange({ ...config, enabled: true })}
              className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-sm text-[10px] mono-num font-semibold transition-colors border ${
                config.enabled
                  ? "bg-studio-green/15 border-studio-green text-studio-green"
                  : "border-transparent text-studio-muted hover:text-studio-text"
              }`}
            >
              <span
                className={`w-1.5 h-1.5 rounded-full ${
                  config.enabled ? "bg-studio-green" : "bg-studio-dim"
                }`}
              />
              <span>{t(language, "duckActive")}</span>
            </button>
          </div>

          <span
            className={`text-[10px] mono-num font-semibold px-2 py-0.5 rounded-sm border ${
              duckingActive
                ? "bg-studio-warn/15 border-studio-warn text-studio-warn"
                : "bg-studio-strip border-studio-border text-studio-dim"
            }`}
          >
            {duckingActive ? t(language, "duckStateActive") : t(language, "duckStateStandby")}
          </span>
        </div>

        <div className="flex flex-col gap-1">
          <label className="text-[10px] uppercase tracking-wider text-studio-muted">
            {t(language, "duckTriggerSource")}
          </label>
          <select
            value={config.trigger_app_key}
            onChange={(e) => onChange({ ...config, trigger_app_key: e.target.value })}
            className="bg-studio-strip border border-studio-border rounded px-2 py-1 text-xs text-studio-text focus:outline-none focus:border-studio-accent"
          >
            <optgroup label={t(language, "duckInputGroup")}>
              <option value="__mic__">{t(language, "duckDefaultMic")}</option>
              {inputs.map((dev) => (
                <option key={`in-${dev.id}`} value={`input::${dev.id}`}>
                  {t(language, "in")}: {getDeviceDisplayName(dev, deviceAliases)}
                </option>
              ))}
            </optgroup>
            {outputs.length > 0 && (
              <optgroup label={t(language, "duckOutputGroup")}>
                {outputs.map((dev) => (
                  <option key={`out-${dev.id}`} value={`output::${dev.id}`}>
                    {t(language, "out")}: {getDeviceDisplayName(dev, deviceAliases)}
                  </option>
                ))}
              </optgroup>
            )}
            <optgroup label={t(language, "duckAppsGroup")}>
              {appEntries.map(([key, name]) => (
                <option key={key} value={key}>
                  {name}
                </option>
              ))}
            </optgroup>
          </select>
        </div>

        <div className="flex flex-col gap-1">
          <div className="flex items-center justify-between gap-2 text-[10px] text-studio-muted">
            <span className="uppercase tracking-wider truncate">{t(language, "duckOscilloscope")}</span>
            <div className="flex items-center gap-1.5 shrink-0">
              <button
                type="button"
                onClick={startCalibration}
                disabled={calState === "ambient" || calState === "speak"}
                className={`inline-flex items-center gap-1 px-1.5 py-0.5 rounded-sm border text-[9px] mono-num transition-colors ${
                  calState === "ambient"
                    ? "bg-studio-strip border-studio-dim text-studio-muted"
                    : calState === "speak"
                      ? "bg-studio-warn/15 border-studio-warn text-studio-warn"
                      : calState === "done"
                        ? "bg-studio-green/15 border-studio-green text-studio-green"
                        : "bg-studio-strip border-studio-border text-studio-muted hover:text-studio-text hover:border-studio-accent"
                }`}
              >
                <SlidersHorizontal className="w-2.5 h-2.5" />
                <span>
                  {calState === "ambient"
                    ? t(language, "calibrateAmbient")
                    : calState === "speak"
                      ? t(language, "calibrateSpeak")
                      : calState === "done" && calPct !== null
                        ? `${t(language, "calibrateDone")} ${calPct}%`
                        : t(language, "calibrateBtn")}
                </span>
              </button>
              <span className="mono-num text-studio-accent">
                THR {Math.round(config.threshold * 100)}%
              </span>
            </div>
          </div>
          <TriggerWaveformCanvas
            threshold={config.threshold}
            active={duckingActive}
            hintTitle={t(language, "duckScopeHint")}
            onChangeThreshold={(nextThr) => onChange({ ...config, threshold: nextThr })}
          />
        </div>
      </div>

      {/* Middle: Mode Switch (Targets vs All-Except) + Whitelist/Targets + Hold-to-Duck */}
      <div className="lg:col-span-4 bg-studio-bg border border-studio-border rounded p-2.5 flex flex-col justify-between gap-2">
        <div className="flex flex-col gap-2">
          <div className="flex items-center justify-between gap-1.5 flex-wrap">
            <span className="text-[10px] uppercase tracking-wider text-studio-muted">
              {duckMode === "all_except"
                ? t(language, "duckWhitelistTitle")
                : t(language, "duckTargetsTitle")}
            </span>
            <div className="inline-flex items-center bg-studio-strip border border-studio-border rounded p-0.5 text-[9px]">
              <button
                type="button"
                onClick={() => onChange({ ...config, duck_mode: "targets" })}
                className={`px-1.5 py-0.5 rounded-sm transition-colors ${
                  duckMode === "targets"
                    ? "bg-studio-active text-studio-warn font-semibold"
                    : "text-studio-muted hover:text-studio-text"
                }`}
              >
                {t(language, "duckModeTargets")}
              </button>
              <button
                type="button"
                onClick={() => onChange({ ...config, duck_mode: "all_except" })}
                className={`px-1.5 py-0.5 rounded-sm transition-colors ${
                  duckMode === "all_except"
                    ? "bg-studio-active text-studio-accent font-semibold"
                    : "text-studio-muted hover:text-studio-text"
                }`}
              >
                {t(language, "duckModeAllExcept")}
              </button>
            </div>
          </div>
          <div className="flex flex-wrap gap-1.5 overflow-y-auto max-h-20 pr-1">
            {appEntries.length === 0 ? (
              <span className="text-[11px] text-studio-dim">{t(language, "duckNoTargets")}</span>
            ) : (
              appEntries.map(([key, name]) => {
                const selected =
                  duckMode === "all_except"
                    ? whitelistKeys.includes(key)
                    : config.target_app_keys.includes(key);
                const isTrigger = config.trigger_app_key === key;
                return (
                  <button
                    key={key}
                    type="button"
                    disabled={isTrigger}
                    onClick={() => toggleTarget(key)}
                    className={`px-2 py-1 text-[11px] rounded border transition-colors ${
                      isTrigger
                        ? "bg-studio-strip border-studio-border text-studio-dim opacity-40 cursor-not-allowed"
                        : selected
                          ? duckMode === "all_except"
                            ? "bg-studio-accent/15 border-studio-accent text-studio-accent font-medium"
                            : "bg-studio-warn/15 border-studio-warn text-studio-warn font-medium"
                          : "bg-studio-strip border-studio-border text-studio-muted hover:text-studio-text"
                    }`}
                  >
                    {name}
                  </button>
                );
              })
            )}
          </div>
        </div>

        {/* Hold-to-Duck Keybind + Momentary Tactile Test */}
        <div className="pt-1.5 border-t border-studio-border/60 flex items-center justify-between gap-1.5 flex-wrap">
          <span className="text-[10px] text-studio-muted uppercase tracking-wider truncate">
            {t(language, "holdDuckLabel")}
          </span>
          <div className="flex items-center gap-1">
            <button
              type="button"
              onClick={() => setCapturingHoldKey(true)}
              title={t(language, "holdDuckHint")}
              className={`inline-flex items-center gap-1 px-1.5 py-0.5 rounded-sm border text-[10px] mono-num ${
                capturingHoldKey
                  ? "bg-studio-accent/15 border-studio-accent text-studio-accent"
                  : holdDuck.enabled && holdDuck.vk !== 0
                    ? "bg-studio-strip border-studio-border text-studio-text hover:border-studio-accent"
                    : "bg-studio-strip border-studio-border text-studio-dim hover:text-studio-text"
              }`}
            >
              <Keyboard className="w-2.5 h-2.5" />
              <span>
                {capturingHoldKey
                  ? t(language, "hkPressCombo")
                  : holdDuck.vk !== 0
                    ? holdDuck.shortcut_label
                    : t(language, "holdDuckUnbound")}
              </span>
            </button>
            {holdDuck.vk !== 0 && (
              <button
                type="button"
                onClick={() =>
                  onSaveHoldDuck({ enabled: false, modifiers: 0, vk: 0, shortcut_label: "" })
                }
                className="p-0.5 text-studio-dim hover:text-studio-danger"
                title={tr(language, "Clear Hold-to-Duck", "Сбросить клавишу удержания")}
              >
                <X className="w-3 h-3" />
              </button>
            )}
            <button
              type="button"
              onPointerDown={() => {
                setTestingHold(true);
                onManualHoldDuck(true);
              }}
              onPointerUp={() => {
                if (testingHold) {
                  setTestingHold(false);
                  onManualHoldDuck(false);
                }
              }}
              onPointerLeave={() => {
                if (testingHold) {
                  setTestingHold(false);
                  onManualHoldDuck(false);
                }
              }}
              className={`px-1.5 py-0.5 rounded-sm border text-[10px] mono-num select-none ${
                testingHold
                  ? "bg-studio-warn/20 border-studio-warn text-studio-warn font-semibold"
                  : "bg-studio-strip border-studio-border text-studio-muted hover:text-studio-text"
              }`}
            >
              {t(language, "holdDuckTestBtn")}
            </button>
          </div>
        </div>
      </div>

      {/* Right: Presets + Unified Rectangular Studio Fader Parameters */}
      <div className="lg:col-span-4 bg-studio-bg border border-studio-border rounded p-2.5 flex flex-col justify-between gap-2">
        <div className="flex items-center justify-between gap-1 pb-1 border-b border-studio-border/60">
          <span className="text-[10px] uppercase tracking-wider text-studio-dim">
            Curve Presets
          </span>
          <div className="flex items-center gap-1">
            {[
              { key: "duckPresetDiscord" as const, thr: 0.05, lvl: 0.2, hold: 1200, fade: 150 },
              { key: "duckPresetPodcast" as const, thr: 0.04, lvl: 0.15, hold: 2000, fade: 350 },
              { key: "duckPresetStream" as const, thr: 0.07, lvl: 0.25, hold: 1000, fade: 200 },
            ].map((p) => (
              <button
                key={p.key}
                type="button"
                onClick={() =>
                  onChange({
                    ...config,
                    threshold: p.thr,
                    duck_level: p.lvl,
                    release_hold_ms: p.hold,
                    fade_ms: p.fade,
                  })
                }
                className="px-1.5 py-0.5 rounded-sm bg-studio-strip border border-studio-border text-[9px] text-studio-muted hover:text-studio-accent hover:border-studio-accent"
              >
                {t(language, p.key)}
              </button>
            ))}
          </div>
        </div>
        <div className="grid grid-cols-2 gap-x-3 gap-y-2 flex-1 content-center">
        <SliderParam
          label={t(language, "duckThreshold")}
          valueLabel={`${Math.round(config.threshold * 100)}%`}
          min={1}
          max={50}
          step={1}
          resetValue={5}
          value={Math.round(config.threshold * 100)}
          onChange={(v) => onChange({ ...config, threshold: v / 100 })}
        />
        <SliderParam
          label={t(language, "duckLevel")}
          valueLabel={`${Math.round(config.duck_level * 100)}%`}
          min={0}
          max={80}
          step={1}
          resetValue={20}
          value={Math.round(config.duck_level * 100)}
          onChange={(v) => onChange({ ...config, duck_level: v / 100 })}
        />
        <SliderParam
          label={t(language, "duckReleaseHold")}
          valueLabel={`${(config.release_hold_ms / 1000).toFixed(1)}s`}
          min={200}
          max={5000}
          step={100}
          resetValue={1500}
          value={config.release_hold_ms}
          onChange={(v) => onChange({ ...config, release_hold_ms: v })}
        />
        <SliderParam
          label={t(language, "duckFadeSpeed")}
          valueLabel={`${config.fade_ms}ms`}
          min={50}
          max={1000}
          step={25}
          resetValue={250}
          value={config.fade_ms}
          onChange={(v) => onChange({ ...config, fade_ms: v })}
        />
        </div>
      </div>
    </div>
  );
}

interface SliderParamProps {
  label: string;
  valueLabel: string;
  min: number;
  max: number;
  step: number;
  resetValue: number;
  value: number;
  onChange: (val: number) => void;
}

function SliderParam({
  label,
  valueLabel,
  min,
  max,
  step,
  resetValue,
  value,
  onChange,
}: SliderParamProps) {
  return (
    <div className="flex flex-col justify-center gap-0.5">
      <div className="flex items-center justify-between text-[11px]">
        <span className="text-studio-muted">{label}</span>
        <span className="mono-num text-studio-text font-medium">{valueLabel}</span>
      </div>
      <HorizontalStudioFader
        value={value}
        min={min}
        max={max}
        step={step}
        resetValue={resetValue}
        ariaLabel={label}
        onChange={onChange}
        className="w-full"
      />
    </div>
  );
}
