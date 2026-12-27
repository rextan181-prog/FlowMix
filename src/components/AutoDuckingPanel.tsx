import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { Keyboard, SlidersHorizontal, X } from "lucide-react";
import { WindowsDuckingNotice } from "./WindowsDuckingNotice";
import type {
  AppChannelGroup,
  AppLanguage,
  AudioDevice,
  DuckingConfig,
  HoldDuckShortcut,
} from "../types/audio";
import { beginMixerGesture } from "../lib/mixerGesture";
import { HorizontalStudioFader } from "./StudioFader";
import type { DuckingParameterPatch, DuckingParameterWriter } from "../lib/duckingParameters";
const noDraftSubscribe=(_cb:()=>void)=>()=>{};
const noDraft=()=>null;
import { appMeterStatusText, isApplicationTrigger, meterStore, useAppMeterUiState, type AppMeterSelection } from "../lib/meterStore";
import { watchCanvasTheme, type CanvasTheme } from "../lib/canvasTheme";
import { captureKeyboardEvent } from "../lib/hotkeys";
import { getDistinctDeviceDisplayLabels, t, tr } from "../lib/i18n";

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
  visible,
  active,
  appMeter,
  disabled,
  hintTitle,
  compactHeight = false,
  onChangeThreshold,
}: {
  threshold: number;
  visible: boolean;
  active: boolean;
  appMeter: AppMeterSelection | null;
  disabled: boolean;
  hintTitle: string;
  compactHeight?: boolean;
  onChangeThreshold: (next: number) => void;
}) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const thresholdRef = useRef(threshold);
  const activeRef = useRef(active);
  const appMeterRef = useRef(appMeter);
  const draggingRef = useRef<number|null>(null);
  thresholdRef.current = threshold;
  activeRef.current = active;
  appMeterRef.current = appMeter;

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
    if (!visible) return;
    const targetCanvas = canvasRef.current;
    if (!targetCanvas) return;
    let colors!: CanvasTheme;
    const stopTheme = watchCanvasTheme(targetCanvas, (palette) => { colors = palette; });
    const N = 180;
    const samples = new Float32Array(N);
    const activeFlags = new Uint8Array(N);
    let head = 0;
    let lastLease: string | null = null;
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

        const lease = appMeterRef.current ? meterStore.getAppMeterLease(appMeterRef.current) : null;
        const measurementReady = !appMeterRef.current || lease !== null;
        const raw = measurementReady ? meterStore.triggerPeak : 0;
        const sampleActive = measurementReady && activeRef.current;
        // Never render old lease samples as the currently selected app's signal.
        if (!measurementReady || lease !== lastLease) { samples.fill(0); activeFlags.fill(0); }
        lastLease = lease;
        samples[head] = raw;
        activeFlags[head] = measurementReady && (sampleActive || raw >= thresholdRef.current) ? 1 : 0;
        head = (head + 1) % N;

        const ctx = canvas.getContext("2d");
        if (ctx) {
          ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
          ctx.fillStyle = colors.canvas;
          ctx.fillRect(0, 0, w, h);

          // Studio graticule lines + subtle percentage scale
          ctx.strokeStyle = colors.grid;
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
          ctx.fillStyle = colors.warnWash;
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
          ctx.fillStyle = sampleActive
            ? colors.warnWash
            : colors.accentWash;
          ctx.fill();

          ctx.beginPath();
          for (let i = 0; i < N; i++) {
            const idx = (head + i) % N;
            const x = (i / (N - 1)) * w;
            const y = h - pad - mapY(samples[idx]) * usableH;
            if (i === 0) ctx.moveTo(x, y);
            else ctx.lineTo(x, y);
          }
          ctx.strokeStyle = sampleActive ? colors.warn : colors.accent;
          ctx.lineWidth = 1.5;
          ctx.stroke();

          // Draggable Dashed Threshold line + drag pill label
          const thrY = Math.max(
            pad,
            Math.min(h - pad, h - pad - mapY(thresholdRef.current) * usableH)
          );
          ctx.save();
          ctx.setLineDash([4, 3]);
          ctx.strokeStyle = sampleActive ? colors.warn : colors.accent;
          ctx.lineWidth = 1.25;
          ctx.beginPath();
          ctx.moveTo(0, thrY);
          ctx.lineTo(w, thrY);
          ctx.stroke();
          ctx.restore();

          // Live right-edge vertical signal LED bar integrated cleanly into scope
          const curBarH = mapY(raw) * usableH;
          ctx.fillStyle = colors.meterBg;
          ctx.fillRect(w - 5, pad, 3, usableH);
          ctx.fillStyle = raw >= thresholdRef.current ? colors.warn : colors.meterGreen;
          ctx.fillRect(w - 5, h - pad - curBarH, 3, curBarH);
        }
      }
      rafId = window.requestAnimationFrame(render);
    };

    rafId = window.requestAnimationFrame(render);
    const cancel = () => { draggingRef.current = null; };
    const visibility = () => {
      cancel();
      window.cancelAnimationFrame(rafId);
      if (!document.hidden) rafId = window.requestAnimationFrame(render);
    };
    window.addEventListener("blur", cancel);
    document.addEventListener("visibilitychange", visibility);
    if (document.hidden) visibility();
    return () => {
      cancel();
      window.removeEventListener("blur", cancel);
      document.removeEventListener("visibilitychange", visibility);
      window.cancelAnimationFrame(rafId);
      stopTheme();
    };
  }, [visible]);

  return (
    <canvas
      ref={canvasRef}
      title={hintTitle}
      onPointerDown={(e) => {
        if (disabled||e.button!==0||draggingRef.current!==null) return;
        draggingRef.current = e.pointerId;
        try{e.currentTarget.setPointerCapture(e.pointerId);}catch{/* leave/cancel still terminate the gesture */}
        updateFromClientY(e.clientY);
      }}
      onPointerMove={(e) => {
        if (!disabled && draggingRef.current===e.pointerId) updateFromClientY(e.clientY);
      }}
      onPointerUp={(e) => {
        if (draggingRef.current===e.pointerId) {
          draggingRef.current = null;
          if(e.currentTarget.hasPointerCapture(e.pointerId))e.currentTarget.releasePointerCapture(e.pointerId);
        }
      }}
      onPointerCancel={(e)=>{if(draggingRef.current===e.pointerId)draggingRef.current=null;}}
      onLostPointerCapture={(e)=>{if(draggingRef.current===e.pointerId)draggingRef.current=null;}}
      onPointerLeave={(e)=>{if(draggingRef.current===e.pointerId&&!e.currentTarget.hasPointerCapture(e.pointerId))draggingRef.current=null;}}
      className={`block w-full h-[66px] border border-studio-border rounded-sm cursor-ns-resize touch-none ${compactHeight ? "[@media(max-height:850px)]:h-[54px]" : ""}`}
    />
  );
}

interface AutoDuckingPanelProps {
  active?: boolean;
  language: AppLanguage;
  deviceAliases: Record<string, string>;
  config: DuckingConfig;
  appMeterConfigGeneration?: string;
  configPending?: boolean;
  holdDuck: HoldDuckShortcut;
  duckingActive: boolean;
  groups: AppChannelGroup[];
  outputs: AudioDevice[];
  inputs: AudioDevice[];
  onChange: (next: DuckingConfig) => void;
  onChangeParameters?: (patch: DuckingParameterPatch, contextKey?:string) => void;
  parameterWriter?: DuckingParameterWriter;
  parameterContextKey?: string;
  /** The sole explicit permission action; generic updates cannot grant consent. */
  onSetIsolatedAppMeter: (enabled: boolean) => void;
  onSaveHoldDuck: (next: HoldDuckShortcut) => void;
  onManualHoldDuck: (hold: boolean) => void;
  /** Optional arena; takes only the unused height of the existing right card. */
  mascotSlot?: ReactNode;
}

export function AutoDuckingPanel({
  active = true,
  language,
  deviceAliases,
  config:confirmedConfig,
  appMeterConfigGeneration,
  configPending = false,
  holdDuck,
  duckingActive,
  groups,
  outputs,
  inputs,
  onChange,
  onChangeParameters,
  parameterWriter,
  parameterContextKey,
  onSetIsolatedAppMeter,
  onSaveHoldDuck,
  onManualHoldDuck,
  mascotSlot,
}: AutoDuckingPanelProps) {
  const draft=useSyncExternalStore(parameterWriter?.subscribe??noDraftSubscribe,parameterWriter?.getSnapshot??noDraft);
  const config=draft&&draft.key===parameterContextKey?{...confirmedConfig,...draft.values}:confirmedConfig;
  const changeParameters=(patch:DuckingParameterPatch)=>{
    if(!configPending){if(onChangeParameters)onChangeParameters(patch,parameterContextKey);else onChange({...config,...patch});}
  };

  const inputLabels = getDistinctDeviceDisplayLabels(inputs, deviceAliases);
  const outputLabels = getDistinctDeviceDisplayLabels(outputs, deviceAliases);
  const [calState, setCalState] = useState<"idle" | "ambient" | "speak" | "done">("idle");
  const [calPct, setCalPct] = useState<number | null>(null);
  const [calInterrupted, setCalInterrupted] = useState(false);
  const appTrigger = isApplicationTrigger(config.trigger_app_key);
  const meterSelection: AppMeterSelection = {
    appKey: config.trigger_app_key,
    enabled: config.enabled,
    consented: config.isolated_app_meter === true,
    configGeneration: appMeterConfigGeneration,
    pending: configPending,
  };
  const appMeterState = useAppMeterUiState(meterSelection);
  const fullMeterStatus = configPending ? t(language, "duckIsolatedPending") : appMeterStatusText(language, appMeterState);
  // Brief status is always visible; the detailed localized status is in the
  // disclosure/tooltip, so compact windows do not hide actionable state.
  const compactMeterStatuses = {
    consent_required: tr(language, "Consent required; app detection paused.", "Нужно согласие; автообнаружение на паузе."),
    waiting_for_app: tr(language, "Waiting for app audio; detection paused.", "Ожидание звука приложения; автообнаружение на паузе."),
    acquiring: tr(language, "Verifying app meter; detection paused.", "Проверка измерения; автообнаружение на паузе."),
    ready: tr(language, "Ready: selected app only, not the output mix.", "Готово: только выбранное приложение, не общий звук."),
    ambiguous: tr(language, "App could not be isolated; detection paused.", "Не удалось изолировать приложение; автообнаружение на паузе."),
    unavailable: tr(language, "Meter unavailable; use a mic/device source.", "Измерение недоступно; выберите микрофон или устройство."),
    disabled: tr(language, "Ducking off; no app measurement.", "Auto-Ducking выключен; измерение остановлено."),
    checking: tr(language, "Waiting for app meter verification.", "Ожидание проверки измерения."),
    not_app: fullMeterStatus,
  };
  const compactMeterStatus = configPending ? fullMeterStatus : compactMeterStatuses[appMeterState];
  const latestMeterSelection = useRef(meterSelection);
  latestMeterSelection.current = meterSelection;
  const latestPending = useRef(configPending);
  latestPending.current = configPending;
  const [capturingHoldKey, setCapturingHoldKey] = useState(false);
  const [testingHold, setTestingHold] = useState(false);
  const testPointer=useRef<number|null>(null);
  const releaseTestHold=()=>{
    if(testPointer.current===null)return;
    testPointer.current=null;
    setTestingHold(false);
    onManualHoldDuck(false);
  };
  useEffect(()=>{
    const release=()=>{
      if(testPointer.current!==null){testPointer.current=null;setTestingHold(false);onManualHoldDuck(false);}
    };
    const visibility=()=>{if(document.visibilityState!=="visible")release();};
    window.addEventListener("blur",release);
    window.addEventListener("pagehide",release);
    document.addEventListener("visibilitychange",visibility);
    return()=>{window.removeEventListener("blur",release);window.removeEventListener("pagehide",release);document.removeEventListener("visibilitychange",visibility);release();};
  },[onManualHoldDuck]);
  const calTimerRef = useRef<number | null>(null);
  const calDoneRef = useRef<number | null>(null);


  useEffect(() => {
    if (!active) { setCapturingHoldKey(false); releaseTestHold(); return; }
    if (!capturingHoldKey) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.isComposing || e.keyCode === 229 || document.querySelector('[aria-modal="true"]')) return;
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
  }, [active, capturingHoldKey, holdDuck, onSaveHoldDuck]);

  // Calibration is tied to the source selection and non-ducked source set.
  const sourceSelection = JSON.stringify([config.trigger_app_key, config.enabled, config.isolated_app_meter === true,
    appTrigger ? appMeterConfigGeneration : null, configPending, config.duck_mode, config.target_app_keys, config.whitelist_app_keys]);
  const latestSourceSelection = useRef(sourceSelection);
  latestSourceSelection.current = sourceSelection;
  useLayoutEffect(() => {
    setCalState("idle");
    setCalPct(null);
    setCalInterrupted(false);
    return () => {
      if (calTimerRef.current !== null) window.clearInterval(calTimerRef.current);
      if (calDoneRef.current !== null) window.clearTimeout(calDoneRef.current);
      calTimerRef.current = null;
      calDoneRef.current = null;
    };
  }, [active, sourceSelection]);

  const startCalibration = () => {
    const expectedLease = appTrigger ? meterStore.getAppMeterLease(meterSelection) : null;
    if (disabledCalibration || (appTrigger && !expectedLease)) return;
    if (calDoneRef.current !== null) window.clearTimeout(calDoneRef.current);
    if (calTimerRef.current !== null) {
      window.clearInterval(calTimerRef.current);
    }
    const ambient: number[] = [];
    const speech: number[] = [];
    const started = performance.now();
    setCalState("ambient");
    setCalPct(null);
    setCalInterrupted(false);

    calTimerRef.current = window.setInterval(() => {
      if (latestPending.current || latestSourceSelection.current !== sourceSelection ||
          (appTrigger && meterStore.getAppMeterLease(latestMeterSelection.current) !== expectedLease)) {
        if (calTimerRef.current !== null) window.clearInterval(calTimerRef.current);
        calTimerRef.current = null;
        setCalState("idle");
        setCalPct(null);
        setCalInterrupted(true);
        return; // No calibration result or threshold write on unverified data.
      }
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
        changeParameters({threshold:nextThr});
        calDoneRef.current = window.setTimeout(() => {
          setCalState((cur) => (cur === "done" ? "idle" : cur));
        }, 4000);
      }
    }, 35);
  };

  const knownApps = new Map<string, string>();
  for (const g of groups) {
    if (g.app_key === "__system_sounds__") continue;
    if (g.is_system_service && !config.target_app_keys.includes(g.app_key) && !(config.whitelist_app_keys ?? []).includes(g.app_key) && config.trigger_app_key !== g.app_key) {
      continue;
    }
    if (!knownApps.has(g.app_key)) {
      knownApps.set(g.app_key, g.app_name);
    }
  }
  for (const key of [...config.target_app_keys, ...(config.whitelist_app_keys ?? [])]) {
    if (!key.trim() || key === "__system_sounds__" || key === "__mic__" || key.startsWith("input::") || key.startsWith("output::")) continue;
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
  const eligibleApp = (key: string) => Boolean(key.trim()) && key !== "__system_sounds__" && key !== "__mic__"
    && !key.startsWith("input::") && !key.startsWith("output::");
  const noSelectedTargets = duckMode === "targets" && !config.target_app_keys.some((key) => eligibleApp(key) && key !== config.trigger_app_key);
  const outputTrigger = config.trigger_app_key.startsWith("output::");
  const needsOutputSource = outputTrigger && duckMode === "all_except" && !whitelistKeys.some(eligibleApp);
  const disabledCalibration = configPending || noSelectedTargets || needsOutputSource || (appTrigger && appMeterState !== "ready");

  const toggleTarget = (appKey: string) => {
    if (configPending) return;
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
    <div className="grid grid-cols-1 lg:grid-cols-12 gap-3 text-xs min-w-0">
      <WindowsDuckingNotice language={language} className="lg:col-span-12" />
      {/* Left: Explicit Two-Position Toggle + Trigger + Live Calibrator */}
      <div className={`lg:col-span-4 min-w-0 bg-studio-bg border border-studio-border rounded p-2.5 flex flex-col gap-2.5 ${appTrigger ? "[@media(max-height:850px)]:gap-1 [@media(max-height:850px)]:p-2" : ""}`}>
        <div className="flex items-center justify-between gap-2">
          {/* Explicit 2-position studio switch: BYPASSED vs ACTIVE */}
          <div className="inline-flex items-center bg-studio-strip border border-studio-border rounded p-0.5">
            <button
              type="button"
              disabled={configPending}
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
              disabled={configPending}
              onClick={() => onChange({ ...config, enabled: true })}
              className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-sm text-[10px] mono-num font-semibold transition-colors border ${
                config.enabled
                  ? "bg-studio-green/10 border-studio-green text-studio-green"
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
                ? "bg-studio-warn/10 border-studio-warn text-studio-warn"
                : "bg-studio-strip border-studio-border text-studio-dim"
            }`}
          >
            {duckingActive ? t(language, "duckStateActive") : t(language, "duckStateStandby")}
          </span>
        </div>

        <div className={`min-w-0 flex flex-col gap-1 ${appTrigger ? "[@media(max-height:850px)]:flex-row [@media(max-height:850px)]:items-center [@media(max-height:850px)]:gap-2" : ""}`}>
          <label className="text-[10px] uppercase tracking-wider text-studio-muted">
            {t(language, "duckTriggerSource")}
          </label>
          <select
            aria-label={t(language, "duckTriggerSource")}
            title={appTrigger ? knownApps.get(config.trigger_app_key) : undefined}
            value={config.trigger_app_key}
            disabled={configPending}
            onChange={(e) => onChange({ ...config, trigger_app_key: e.target.value,
              isolated_app_meter: e.target.value === config.trigger_app_key && config.isolated_app_meter === true })}
            className="min-w-0 flex-1 bg-studio-strip border border-studio-border rounded px-2 py-1 text-xs text-studio-text focus:outline-none focus:border-studio-accent"
          >
            <optgroup label={t(language, "duckInputGroup")}>
              <option value="__mic__">{t(language, "duckDefaultMic")}</option>
              {inputs.map((dev) => (
                <option key={`in-${dev.id}`} value={`input::${dev.id}`}>
                  {t(language, "in")}: {inputLabels.get(dev.id) ?? dev.name}
                </option>
              ))}
            </optgroup>
            {outputs.length > 0 && (
              <optgroup label={t(language, "duckOutputGroup")}>
                {outputs.map((dev) => (
                  <option key={`out-${dev.id}`} value={`output::${dev.id}`}>
                    {t(language, "out")}: {outputLabels.get(dev.id) ?? dev.name}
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

        {appTrigger && (
          <div className="rounded border border-studio-border bg-studio-strip p-2 flex flex-col gap-1.5 [@media(max-height:850px)]:p-1 [@media(max-height:850px)]:gap-0.5">
            <label className="flex items-start gap-1.5 text-[11px] text-studio-text">
              <input type="checkbox" className="accent-studio-accent mt-0.5 shrink-0"
                checked={config.isolated_app_meter === true}
                disabled={configPending || !appMeterConfigGeneration || (!config.enabled && !config.isolated_app_meter)}
                onChange={(e) => onSetIsolatedAppMeter(e.target.checked)} />
              <span>{t(language, "duckIsolatedOptIn")}</span>
            </label>
            <details className="min-w-0 text-[10px] text-studio-muted break-words">
              <summary className="cursor-pointer">
                {tr(language, "Local app peaks only; no recording, storage or transfer.",
                  "Локальные пики приложения; без записи, хранения и передачи.")}
              </summary>
              <p className="mt-1">{t(language, "duckIsolatedPrivacy")}</p>
              <p className="mt-1">{fullMeterStatus}</p>
            </details>
            <p role="status" title={fullMeterStatus} className={"text-[11px] break-words " +
              (appMeterState === "ready" ? "text-studio-green" : appMeterState === "disabled" ? "text-studio-muted" : "text-studio-warn")}>
              {compactMeterStatus}
            </p>
          </div>
        )}
        {configPending && !appTrigger && <p role="status" className="text-[11px] text-studio-muted">{t(language, "duckIsolatedPending")}</p>}
        <div className={`flex flex-col gap-1 ${appTrigger ? "[@media(max-height:850px)]:gap-0.5" : ""}`}>
          <div className="flex items-center justify-between gap-2 text-[10px] text-studio-muted">
            <span className="uppercase tracking-wider truncate">{t(language, "duckOscilloscope")}</span>
            <div className="flex items-center gap-1.5 shrink-0">
              <button
                type="button"
                onClick={startCalibration}
                disabled={disabledCalibration || calState === "ambient" || calState === "speak"}
                className={`inline-flex items-center gap-1 px-1.5 py-0.5 rounded-sm border text-[9px] mono-num transition-colors ${
                  calState === "ambient"
                    ? "bg-studio-strip border-studio-dim text-studio-muted"
                    : calState === "speak"
                      ? "bg-studio-warn/10 border-studio-warn text-studio-warn"
                      : calState === "done"
                        ? "bg-studio-green/10 border-studio-green text-studio-green"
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
          {calInterrupted && <p role="status" className="text-[11px] text-studio-warn">{t(language, "duckIsolatedCalibration")}</p>}
          <TriggerWaveformCanvas
            visible={active}
            key={sourceSelection}
            threshold={config.threshold}
            active={duckingActive}
            appMeter={appTrigger ? meterSelection : null}
            disabled={configPending}
            hintTitle={appTrigger && appMeterState !== "ready" ? appMeterStatusText(language, appMeterState) : t(language, "duckScopeHint")}
            compactHeight={appTrigger}
            onChangeThreshold={(nextThr) => { if (!configPending) changeParameters({threshold:nextThr}); }}
          />
        </div>
      </div>

      {/* Middle: Mode Switch (Targets vs All-Except) + Whitelist/Targets + Hold-to-Duck */}
      <div className="lg:col-span-4 min-w-0 bg-studio-bg border border-studio-border rounded p-2.5 flex flex-col gap-2">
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
                disabled={configPending}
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
                disabled={configPending}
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
          {noSelectedTargets && <p role="status" className="text-[11px] text-studio-warn">{t(language, "duckChooseTargets")}</p>}
          {needsOutputSource && <p role="status" className="text-[11px] text-studio-warn">{t(language, "duckOutputNeedsSource")}</p>}
          {outputTrigger && !needsOutputSource && <p className="text-[11px] text-studio-muted">{t(language, "duckOutputSafeSource")}</p>}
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
                    disabled={isTrigger || configPending}
                    onClick={() => toggleTarget(key)}
                    className={`px-2 py-1 text-[11px] rounded border transition-colors ${
                      isTrigger
                        ? "bg-studio-strip border-studio-border text-studio-dim opacity-40 cursor-not-allowed"
                        : selected
                          ? duckMode === "all_except"
                            ? "bg-studio-accent/10 border-studio-accent text-studio-accent font-medium"
                            : "bg-studio-warn/10 border-studio-warn text-studio-warn font-medium"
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
                  ? "bg-studio-accent/10 border-studio-accent text-studio-accent"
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
              onPointerDown={(e) => {
                if(e.button!==0||testPointer.current!==null)return;
                testPointer.current=e.pointerId;
                try{e.currentTarget.setPointerCapture(e.pointerId);}catch{/* fallback to blur/leave/lease expiry */}
                setTestingHold(true);
                onManualHoldDuck(true);
              }}
              onPointerUp={(e)=>{if(e.pointerId===testPointer.current)releaseTestHold();}}
              onPointerCancel={(e)=>{if(e.pointerId===testPointer.current)releaseTestHold();}}
              onLostPointerCapture={(e)=>{if(e.pointerId===testPointer.current)releaseTestHold();}}
              onPointerLeave={(e)=>{if(e.pointerId===testPointer.current&&!e.currentTarget.hasPointerCapture(e.pointerId))releaseTestHold();}}
              className={`px-1.5 py-0.5 rounded-sm border text-[10px] mono-num select-none ${
                testingHold
                  ? "bg-studio-warn/10 border-studio-warn text-studio-warn font-semibold"
                  : "bg-studio-strip border-studio-border text-studio-muted hover:text-studio-text"
              }`}
            >
              {t(language, "holdDuckTestBtn")}
            </button>
          </div>
        </div>
      </div>

      {/* Right: compact controls first; optional mascot uses remaining row height only. */}
      <div data-flowmix-duck-preset-card className="lg:col-span-4 min-w-0 bg-studio-bg border border-studio-border rounded p-2.5 flex flex-col">
        <div data-flowmix-duck-preset-controls className="min-w-0 shrink-0 flex flex-col gap-1">
        <div className="flex flex-wrap items-center justify-between gap-x-2 gap-y-1 pb-1 border-b border-studio-border/60">
          <span className="text-[10px] uppercase tracking-wider text-studio-dim">
            Curve Presets
          </span>
          <div className="flex flex-wrap items-center gap-1">
            {[
              { key: "duckPresetDiscord" as const, thr: 0.05, lvl: 0.2, hold: 1200, fade: 150 },
              { key: "duckPresetPodcast" as const, thr: 0.04, lvl: 0.15, hold: 2000, fade: 350 },
              { key: "duckPresetStream" as const, thr: 0.07, lvl: 0.25, hold: 1000, fade: 200 },
            ].map((p) => (
              <button
                key={p.key}
                type="button"
                disabled={configPending}
                onClick={() =>
                  changeParameters({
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
        <div className="grid grid-cols-2 gap-x-3 gap-y-1 min-w-0">
        <SliderParam
          disabled={configPending}
          label={t(language, "duckThreshold")}
          valueLabel={`${Math.round(config.threshold * 100)}%`}
          min={1}
          max={50}
          step={1}
          resetValue={5}
          value={Math.round(config.threshold * 100)}
          onChange={(v) => changeParameters({ threshold: v / 100 })}
        />
        <SliderParam
          disabled={configPending}
          label={t(language, "duckLevel")}
          valueLabel={`${Math.round(config.duck_level * 100)}%`}
          min={0}
          max={80}
          step={1}
          resetValue={20}
          value={Math.round(config.duck_level * 100)}
          onChange={(v) => changeParameters({ duck_level: v / 100 })}
        />
        <SliderParam
          disabled={configPending}
          label={t(language, "duckReleaseHold")}
          valueLabel={`${(config.release_hold_ms / 1000).toFixed(1)}s`}
          min={200}
          max={5000}
          step={100}
          resetValue={1500}
          value={config.release_hold_ms}
          onChange={(v) => changeParameters({ release_hold_ms: v })}
        />
        <SliderParam
          disabled={configPending}
          label={t(language, "duckFadeSpeed")}
          valueLabel={`${config.fade_ms}ms`}
          min={50}
          max={1000}
          step={25}
          resetValue={250}
          value={config.fade_ms}
          onChange={(v) => changeParameters({ fade_ms: v })}
        />
        </div>
        </div>
        {mascotSlot != null && (
          <div data-flowmix-duck-mascot-slot className="relative min-w-0 min-h-0 flex-1 overflow-hidden">
            <div className="absolute inset-0">{mascotSlot}</div>
          </div>
        )}
      </div>
    </div>
  );
}

interface SliderParamProps {
  disabled?: boolean;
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
  disabled = false,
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
    <div className="min-w-0 flex flex-col gap-0.5">
      <div className="min-w-0 flex flex-wrap items-center justify-between gap-x-1 text-[11px]">
        <span className="min-w-0 break-words text-studio-muted">{label}</span>
        <span className="shrink-0 mono-num text-studio-text font-medium">{valueLabel}</span>
      </div>
      <HorizontalStudioFader
        value={value}
        disabled={disabled}
        min={min}
        max={max}
        step={step}
        resetValue={resetValue}
        ariaLabel={label}
        wheelAdjust={false}
        onGesture={beginMixerGesture}
        onChange={onChange}
        className="w-full"
      />
    </div>
  );
}
