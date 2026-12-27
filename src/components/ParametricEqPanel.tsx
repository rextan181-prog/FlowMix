import { watchCanvasTheme, type CanvasTheme } from "../lib/canvasTheme";
import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  Download,
  Loader2,
  RefreshCw,
  RotateCcw,
  SlidersHorizontal,
  Wrench,
} from "lucide-react";
import type {
  AppLanguage,
  AudioProfile,
  EqApoActionResult,
  EqApoStatus,
  EqBandConfig,
  HeadphoneAction,
  HeadphoneCorrection,
  HeadphoneModel,
  OutputEq,
} from "../types/audio";
import { t, tr } from "../lib/i18n";
import { HeadphoneCorrectionPanel, correctionWriteConfirmed, headphoneErrorText } from "./HeadphoneCorrectionPanel";

export const DEFAULT_6_BANDS: EqBandConfig[] = [
  { kind: "LSC", freq_hz: 65, gain_db: 0, q: 0.71, enabled: true },
  { kind: "PK", freq_hz: 180, gain_db: 0, q: 1.1, enabled: true },
  { kind: "PK", freq_hz: 500, gain_db: 0, q: 1.2, enabled: true },
  { kind: "PK", freq_hz: 1600, gain_db: 0, q: 1.2, enabled: true },
  { kind: "PK", freq_hz: 4500, gain_db: 0, q: 1.2, enabled: true },
  { kind: "HSC", freq_hz: 10500, gain_db: 0, q: 0.71, enabled: true },
];

export function normalizeSixBands(bands?: EqBandConfig[]): EqBandConfig[] {
  if (!bands || bands.length === 0) {
    return DEFAULT_6_BANDS.map((b) => ({ ...b }));
  }
  const out = bands.slice(0, 6).map((b) => ({ ...b }));
  while (out.length < 6) {
    out.push({ ...DEFAULT_6_BANDS[out.length] });
  }
  return out;
}

const F_MIN = 20;
const F_MAX = 20000;
const GAIN_RANGE = 15;
const FS = 48000;

function freqToX(freq: number, width: number, min = F_MIN, max = F_MAX): number {
  const f = Math.max(min, Math.min(max, freq));
  return (Math.log10(f / min) / Math.log10(max / min)) * width;
}

function xToFreq(x: number, width: number, min = F_MIN, max = F_MAX): number {
  const ratio = Math.max(0, Math.min(1, x / Math.max(1, width)));
  return min * Math.pow(max / min, ratio);
}

function gainToY(db: number, height: number, range = GAIN_RANGE): number {
  const clamped = Math.max(-range, Math.min(range, db));
  return ((range - clamped) / (range * 2)) * height;
}

function yToGain(y: number, height: number, range = GAIN_RANGE): number {
  const ratio = Math.max(0, Math.min(1, y / Math.max(1, height)));
  return Number(Math.max(-GAIN_RANGE, Math.min(GAIN_RANGE, range - ratio * range * 2)).toFixed(1));
}

/** The band exactly as the backend writes it to config.txt (mirror of `eq_apo::written_band`). */
function writtenBand(band: EqBandConfig): EqBandConfig | null {
  if (!band.enabled || !Number.isFinite(band.gain_db) || Math.abs(band.gain_db) < 0.05) {
    return null;
  }
  const kind = band.kind === "LSC" || band.kind === "HSC" ? band.kind : "PK";
  const freq = Number.isFinite(band.freq_hz) ? band.freq_hz : 1000;
  const q = Number.isFinite(band.q) ? band.q : 1;
  return {
    kind,
    freq_hz: Math.round(Math.max(20, Math.min(20000, freq))),
    gain_db: Math.round(Math.max(-15, Math.min(15, band.gain_db)) * 100) / 100,
    q: Math.round(Math.max(0.3, Math.min(12, q)) * 100) / 100,
    enabled: true,
  };
}

function evalBandDbAt(band: EqBandConfig, fHz: number): number {
  if (!band.enabled || Math.abs(band.gain_db) < 0.01) return 0;
  const fc = Math.max(15, Math.min(FS * 0.48, band.freq_hz));
  const gain = band.gain_db;
  const q = Math.max(0.05, band.q);
  const w0 = (2 * Math.PI * fc) / FS;
  const cosW0 = Math.cos(w0);
  const sinW0 = Math.sin(w0);
  const alpha = sinW0 / (2 * q);
  const a = Math.pow(10, gain / 40);

  let b0 = 1,
    b1 = 0,
    b2 = 0,
    a0 = 1,
    a1 = 0,
    a2 = 0;
  if (band.kind === "LSC") {
    const tsa = 2 * Math.sqrt(a) * alpha;
    b0 = a * (a + 1 - (a - 1) * cosW0 + tsa);
    b1 = 2 * a * (a - 1 - (a + 1) * cosW0);
    b2 = a * (a + 1 - (a - 1) * cosW0 - tsa);
    a0 = a + 1 + (a - 1) * cosW0 + tsa;
    a1 = -2 * (a - 1 + (a + 1) * cosW0);
    a2 = a + 1 + (a - 1) * cosW0 - tsa;
  } else if (band.kind === "HSC") {
    const tsa = 2 * Math.sqrt(a) * alpha;
    b0 = a * (a + 1 + (a - 1) * cosW0 + tsa);
    b1 = -2 * a * (a - 1 + (a + 1) * cosW0);
    b2 = a * (a + 1 + (a - 1) * cosW0 - tsa);
    a0 = a + 1 - (a - 1) * cosW0 + tsa;
    a1 = 2 * (a - 1 - (a + 1) * cosW0);
    a2 = a + 1 - (a - 1) * cosW0 - tsa;
  } else {
    b0 = 1 + alpha * a;
    b1 = -2 * cosW0;
    b2 = 1 - alpha * a;
    a0 = 1 + alpha / a;
    a1 = -2 * cosW0;
    a2 = 1 - alpha / a;
  }

  const w = (2 * Math.PI * fHz) / FS;
  const cw = Math.cos(w);
  const sw = Math.sin(w);
  const c2w = Math.cos(2 * w);
  const s2w = Math.sin(2 * w);

  const numRe = b0 + b1 * cw + b2 * c2w;
  const numIm = -(b1 * sw + b2 * s2w);
  const denRe = a0 + a1 * cw + a2 * c2w;
  const denIm = -(a1 * sw + a2 * s2w);

  const numSq = numRe * numRe + numIm * numIm;
  const denSq = Math.max(1e-18, denRe * denRe + denIm * denIm);
  return 10 * Math.log10(Math.max(1e-12, numSq / denSq));
}

/** Unrounded correction filters use the same bilinear-coordinate magnitude as
 * eq_apo::Response. Do not apply the manual six-band limits to imported/catalog filters. */
export function evalCorrectionBandDbAt(band: EqBandConfig, fHz: number): number {
  if (!band.enabled || band.gain_db === 0) return 0;
  const center = Math.tan(Math.PI * band.freq_hz / FS);
  const t = Math.tan(Math.PI * fHz / FS);
  const a = Math.pow(10, band.gain_db / 40);
  const x = band.kind === "HSC" ? center / t : t / center;
  if (!Number.isFinite(x)) return 0;
  const x2 = x * x;
  const d = (x / band.q) ** 2;
  const power = band.kind === "PK"
    ? ((1 - x2) ** 2 + d * a * a) / ((1 - x2) ** 2 + d / (a * a))
    : a * a * ((a - x2) ** 2 + a * d) / ((1 - a * x2) ** 2 + a * d);
  return 10 * Math.log10(power);
}

/** Mirror of `eq_apo::compute_summed_auto_preamp_db`: grid + band centres + local refinement. */
export function computeSummedCurveAutoPreampDb(bands: EqBandConfig[]): number {
  const bins = 160;
  const written = bands.map(writtenBand).filter((b): b is EqBandConfig => b !== null);
  if (written.length === 0) return 0;
  const sumAt = (f: number) => written.reduce((acc, b) => acc + evalBandDbAt(b, f), 0);

  const candidates: number[] = [];
  for (let i = 0; i < bins; i++) candidates.push(F_MIN * Math.pow(F_MAX / F_MIN, i / (bins - 1)));
  for (const b of written) candidates.push(b.freq_hz);
  let bestF = F_MIN;
  let best = -Infinity;
  for (const f of candidates) {
    const db = sumAt(f);
    if (db > best) {
      best = db;
      bestF = f;
    }
  }
  const step = Math.pow(F_MAX / F_MIN, 1 / (bins - 1));
  const lo = Math.max(F_MIN, bestF / step);
  const hi = Math.min(F_MAX, bestF * step);
  for (let i = 0; i <= 64; i++) best = Math.max(best, sumAt(lo * Math.pow(hi / lo, i / 64)));
  return best <= 0.05 ? 0 : -(best + 0.1);
}

function sameBands(a: EqBandConfig[], b: EqBandConfig[]): boolean {
  return (
    a.length === b.length &&
    a.every(
      (x, i) =>
        x.kind === b[i].kind &&
        x.freq_hz === b[i].freq_hz &&
        x.gain_db === b[i].gain_db &&
        x.q === b[i].q &&
        x.enabled === b[i].enabled
    )
  );
}

interface EqApoActionButtonsProps {
  language: AppLanguage;
  eqApoStatus: EqApoStatus | null;
  onRefreshEqApo: () => Promise<EqApoStatus>;
  onInstallEqApo: () => Promise<EqApoActionResult>;
  onOpenEqApoConfigurator: () => Promise<EqApoActionResult>;
}

/** Shared inline install / configurator / recheck actions for missing or unconfigured Equalizer APO. */
export function EqApoActionButtons({
  language,
  eqApoStatus,
  onRefreshEqApo,
  onInstallEqApo,
  onOpenEqApoConfigurator,
}: EqApoActionButtonsProps) {
  const [busy, setBusy] = useState<"install" | "config" | "refresh" | null>(null);
  const [hint, setHint] = useState<string | null>(null);

  const handleInstall = async () => {
    setBusy("install");
    setHint(null);
    try {
      const res = await onInstallEqApo();
      setHint(
        res.action === "installer_launched"
          ? t(language, "eqInstallLaunched")
          : t(language, "eqInstallBrowser")
      );
    } catch (err) {
      setHint(String(err));
    } finally {
      setBusy(null);
    }
  };

  const handleConfigurator = async () => {
    setBusy("config");
    setHint(null);
    try {
      await onOpenEqApoConfigurator();
    } catch (err) {
      setHint(String(err));
    } finally {
      setBusy(null);
    }
  };

  const handleRefresh = async () => {
    setBusy("refresh");
    try {
      const next = await onRefreshEqApo();
      setHint(next.error ? next.error : null);
    } catch (error) {
      setHint(headphoneErrorText(language, error));
    } finally {
      setBusy(null);
    }
  };

  const showInstall = eqApoStatus?.installed === false;
  const showConfigurator =
    Boolean(eqApoStatus?.installed) &&
    (eqApoStatus?.active_device_apo_enabled !== true ||
      !eqApoStatus?.writable ||
      Boolean(eqApoStatus?.error));

  return (
    <div className="fp-apo-actions inline-flex items-center gap-1.5 flex-wrap shrink-0">
      {showInstall && (
        <button
          type="button"
          disabled={busy !== null}
          onClick={() => void handleInstall()}
          className="inline-flex items-center gap-1 px-2 py-0.5 rounded-sm bg-studio-accent/20 border border-studio-accent text-[10px] font-semibold text-studio-text hover:bg-studio-accent/30 disabled:opacity-60 transition-colors"
        >
          {busy === "install" ? (
            <Loader2 className="w-3 h-3 animate-spin text-studio-accent" />
          ) : (
            <Download className="w-3 h-3 text-studio-accent" />
          )}
          <span>{busy === "install" ? t(language, "eqInstallingBtn") : t(language, "eqInstallBtn")}</span>
        </button>
      )}

      {showConfigurator && (
        <button
          type="button"
          disabled={busy !== null}
          onClick={() => void handleConfigurator()}
          className="inline-flex items-center gap-1 px-2 py-0.5 rounded-sm bg-studio-warn/20 border border-studio-warn text-[10px] font-semibold text-studio-text hover:bg-studio-warn/30 disabled:opacity-60 transition-colors"
        >
          <Wrench className="w-3 h-3 text-studio-warn" />
          <span>{t(language, "eqConfiguratorBtn")}</span>
        </button>
      )}

      {(
        <button
          type="button"
          disabled={busy !== null}
          onClick={() => void handleRefresh()}
          title={t(language, "eqRecheckBtn")}
          className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-sm bg-studio-strip border border-studio-border text-[10px] text-studio-muted hover:text-studio-text hover:border-studio-accent disabled:opacity-60 transition-colors"
        >
          <RefreshCw className={`w-3 h-3 ${busy === "refresh" ? "animate-spin" : ""}`} />
          <span>{t(language, "eqRecheckBtn")}</span>
        </button>
      )}

      {hint && <span role="status" className="text-[10px] text-studio-muted break-words">{hint}</span>}
    </div>
  );
}

interface ParametricEqPanelProps {
  language: AppLanguage;
  activeProfile: AudioProfile | null;
  eqApoEnabled: boolean;
  eqApoStatus: EqApoStatus | null;
  eqMutationPending: boolean;
  outputGeneration: number;
  deviceId: string | null;
  deviceName: string | null;
  correction: HeadphoneCorrection | null;
  suggestion: HeadphoneModel | null;
  onHeadphoneAction: (deviceId: string, action: HeadphoneAction) => Promise<EqApoStatus>;
  /** Independent mode edits a scoped draft. No delayed write can target a different endpoint. */
  explicitManual?: {
    enabled: boolean;
    revision: number;
    editable: boolean;
    extraBands: EqBandConfig[];
    onSave: (value: OutputEq, expectedRevision: number) => Promise<EqApoStatus>;
    onDirtyChange: (dirty: boolean) => void;
  };
  onSetEqApoEnabled: (enabled: boolean) => Promise<EqApoStatus>;
  onSaveProfileEqBands: (
    profileId: string,
    bands: EqBandConfig[],
    autoPreamp: boolean
  ) => Promise<EqApoStatus>;
  onRefreshEqApo: () => Promise<EqApoStatus>;
  onInstallEqApo: () => Promise<EqApoActionResult>;
  onOpenEqApoConfigurator: () => Promise<EqApoActionResult>;
}

export function ParametricEqPanel({
  language,
  activeProfile,
  eqApoEnabled,
  eqApoStatus,
  eqMutationPending,
  outputGeneration,
  deviceId,
  deviceName,
  correction,
  suggestion,
  onHeadphoneAction,
  explicitManual,
  onSetEqApoEnabled,
  onSaveProfileEqBands,
  onRefreshEqApo,
  onInstallEqApo,
  onOpenEqApoConfigurator,
}: ParametricEqPanelProps) {
  const [localBands, setLocalBands] = useState<EqBandConfig[]>(() =>
    normalizeSixBands(activeProfile?.eq_bands)
  );
  const [autoPreamp, setAutoPreamp] = useState<boolean>(
    activeProfile?.eq_auto_preamp ?? true
  );
  const [selectedBand, setSelectedBand] = useState<number>(0);
  const [previewState, setPreviewState] = useState<{ generation: number; correction: HeadphoneCorrection } | null>(null);
  const preview = previewState?.generation === outputGeneration ? previewState.correction : null;
  const onPreviewChange = useCallback((value: HeadphoneCorrection | null) => {
    setPreviewState((prev) => value ? { generation: outputGeneration, correction: value } :
      prev?.generation === outputGeneration ? null : prev);
  }, [outputGeneration]);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [manualPending, setManualPending] = useState(false);
  const [draftRevision, setDraftRevision] = useState<number | null>(null);
  const [manualEnabled, setManualEnabled] = useState(explicitManual?.enabled ?? true);
  const explicitDirty = draftRevision !== null;
  const manualCanEdit = !explicitManual || (explicitManual.editable && !manualPending && !eqMutationPending);
  const dirtyCallback = explicitManual?.onDirtyChange;
  useEffect(() => { dirtyCallback?.(explicitDirty); }, [explicitDirty, dirtyCallback]);
  const manualPendingRef = useRef(false);
  const saveSequence = useRef(0);
  const saveTail = useRef<Promise<void>>(Promise.resolve());
  const queuedSubmit = useRef<(() => void) | null>(null);
  const mounted = useRef(true);
  const activeProfileRef = useRef(activeProfile);
  activeProfileRef.current = activeProfile;
  const [sizeRevision, setSizeRevision] = useState(0);
  const [colors, setColors] = useState<CanvasTheme | null>(null);
  const draggingRangeRef = useRef<number | null>(null);
  const draggingIdxRef = useRef<number | null>(null);
  const debounceTimerRef = useRef<number | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);

  const lastProfileIdRef = useRef<string | undefined>(activeProfile?.id);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      // Preserve the last intended edit if the user switches away before debounce fires.
      if (debounceTimerRef.current !== null) window.clearTimeout(debounceTimerRef.current);
      queuedSubmit.current?.();
    };
  }, []);

  useEffect(() => {
    const profileChanged = lastProfileIdRef.current !== activeProfile?.id;
    lastProfileIdRef.current = activeProfile?.id;
    if (profileChanged) {
      saveSequence.current++;
      if (debounceTimerRef.current !== null) window.clearTimeout(debounceTimerRef.current);
      queuedSubmit.current?.();
      manualPendingRef.current = false;
      setManualPending(false);
      setSaveError(null);
      draggingIdxRef.current = null;
      draggingRangeRef.current = null;
    }
    // Older backend echoes must not snap the curve back under the cursor.
    if (!profileChanged && (draggingIdxRef.current !== null || manualPendingRef.current || explicitDirty)) return;
    const incoming = normalizeSixBands(activeProfile?.eq_bands);
    setLocalBands((prev) => (sameBands(prev, incoming) ? prev : incoming));
    setAutoPreamp(activeProfile?.eq_auto_preamp ?? true);
    if (explicitManual) setManualEnabled(explicitManual.enabled);
  }, [activeProfile?.id, activeProfile?.eq_bands, activeProfile?.eq_auto_preamp, explicitDirty, explicitManual?.enabled]);

  const commitDebounced = useCallback(
    (nextBands: EqBandConfig[], nextPreamp: boolean, immediate = false) => {
      if (!activeProfile) return;
      if (explicitManual) {
        setDraftRevision((old) => old ?? explicitManual.revision);
        setSaveError(null);
        return;
      }
      const profileId = activeProfile.id;
      const seq = ++saveSequence.current;
      manualPendingRef.current = true;
      setManualPending(true);
      setSaveError(null);
      if (debounceTimerRef.current !== null) window.clearTimeout(debounceTimerRef.current);
      const submit = () => {
        queuedSubmit.current = null;
        debounceTimerRef.current = null;
        const request = saveTail.current.then(() => onSaveProfileEqBands(profileId, nextBands, nextPreamp));
        saveTail.current = request.then(() => undefined, () => undefined);
        const stillCurrent = () => mounted.current && seq === saveSequence.current &&
          activeProfileRef.current?.id === profileId;
        void request.then((status) => {
          if (stillCurrent() && status.error) setSaveError(status.error);
        }).catch((error) => {
          if (!stillCurrent()) return;
          setSaveError(String(error));
          setLocalBands(normalizeSixBands(activeProfileRef.current?.eq_bands));
          setAutoPreamp(activeProfileRef.current?.eq_auto_preamp ?? true);
        }).finally(() => {
          if (!stillCurrent()) return;
          manualPendingRef.current = false;
          setManualPending(false);
        });
      };
      queuedSubmit.current = submit;
      if (immediate) submit();
      else debounceTimerRef.current = window.setTimeout(submit, 110);
    },
    [activeProfile, onSaveProfileEqBands, explicitManual]
  );

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const stopTheme = watchCanvasTheme(canvas, setColors);
    const observer = new ResizeObserver(() => setSizeRevision((rev) => rev + 1));
    observer.observe(canvas);
    return () => { observer.disconnect(); stopTheme(); };
  }, []);

  const allManualBands = useMemo(() => explicitManual ? [...localBands, ...explicitManual.extraBands] : localBands,
    [localBands, explicitManual?.extraBands]);
  const preampDb = useMemo(
    () => (autoPreamp ? computeSummedCurveAutoPreampDb(allManualBands) : 0),
    [allManualBands, autoPreamp]
  );
  const actualCorrection = correction?.enabled && correctionWriteConfirmed(deviceId, eqApoStatus, eqApoEnabled) ? correction : null;
  const graphCorrection = preview ?? actualCorrection;
  const manualCurve = useMemo(() => allManualBands.map(writtenBand).filter((b): b is EqBandConfig => b !== null), [allManualBands]);
  const correctionCurve = graphCorrection?.bands ?? null;
  const graphFreqMin = correctionCurve ? 10 : F_MIN;
  const graphFreqMax = correctionCurve ? 22000 : F_MAX;
  const writtenPreamp = eqApoStatus?.installed && eqApoStatus.writable && !eqApoStatus.error &&
    eqApoStatus.active_device_apo_enabled === true && !manualPending && !eqMutationPending
      ? eqApoStatus.preamp_db ?? null : null;
  const proposedRange = useMemo(() => {
    if (!correctionCurve) return GAIN_RANGE;
    const frequencies = Array.from({ length: 180 }, (_, i) => 10 * Math.pow(22000 / 10, i / 179));
    for (const b of [...manualCurve, ...correctionCurve]) frequencies.push(b.freq_hz);
    let extent = GAIN_RANGE;
    for (const f of frequencies) {
      const manual = manualCurve.reduce((sum, b) => sum + evalBandDbAt(b, f), 0);
      const corr = correctionCurve.reduce((sum, b) => sum + evalCorrectionBandDbAt(b, f), 0);
      extent = Math.max(extent, Math.abs(manual), Math.abs(corr), Math.abs(manual + corr));
    }
    return extent <= GAIN_RANGE ? GAIN_RANGE : Math.ceil(extent / 6) * 6;
  }, [manualCurve, correctionCurve]);
  const graphRange = draggingRangeRef.current ?? proposedRange;

  // Render interactive frequency response curve on Canvas
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || !colors) return;
    const dpr = window.devicePixelRatio || 1;
    const rect = canvas.getBoundingClientRect();
    const w = Math.max(100, Math.floor(rect.width));
    const h = Math.max(60, Math.floor(rect.height));
    if (canvas.width !== Math.floor(w * dpr) || canvas.height !== Math.floor(h * dpr)) {
      canvas.width = Math.floor(w * dpr);
      canvas.height = Math.floor(h * dpr);
    }

    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.fillStyle = colors.canvas;
    ctx.fillRect(0, 0, w, h);

    // Frequency vertical grid lines
    const freqMarks = correctionCurve ? [10, 20, 32, 63, 125, 250, 500, 1000, 2000, 4000, 8000, 16000] :
      [32, 63, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
    ctx.lineWidth = 1;
    ctx.font = '9px "JetBrains Mono", monospace';
    ctx.textBaseline = "bottom";
    for (const f of freqMarks) {
      const x = Math.round(freqToX(f, w, graphFreqMin, graphFreqMax)) + 0.5;
      ctx.strokeStyle = colors.grid;
      ctx.beginPath();
      ctx.moveTo(x, 0);
      ctx.lineTo(x, h);
      ctx.stroke();
      ctx.fillStyle = colors.dim;
      const label = f >= 1000 ? `${f / 1000}k` : `${f}`;
      ctx.fillText(label, x + 2, h - 2);
    }

    // dB horizontal lines
    for (const db of [-graphRange * 0.8, -graphRange * 0.4, 0, graphRange * 0.4, graphRange * 0.8]) {
      const y = Math.round(gainToY(db, h, graphRange)) + 0.5;
      ctx.strokeStyle = db === 0 ? colors.control : colors.grid;
      ctx.beginPath();
      ctx.moveTo(0, y);
      ctx.lineTo(w, y);
      ctx.stroke();
    }

    // Backend readback reports the written preamp for the current output only.
    if (!preview && writtenPreamp !== null && writtenPreamp < -0.1) {
      const py = gainToY(writtenPreamp, h, graphRange);
      ctx.save();
      ctx.setLineDash([4, 3]);
      ctx.strokeStyle = colors.warn;
      ctx.beginPath();
      ctx.moveTo(0, py);
      ctx.lineTo(w, py);
      ctx.stroke();
      ctx.restore();
    }

    // Keep the six manual controls independent. Draw the selected correction without
    // a preamp offset; the solid line sums the manual and correction filters.
    const zeroY = gainToY(0, h, graphRange);
    const steps = Math.max(160, Math.floor(w / 2));
    const manualPts: Array<[number, number]> = [];
    const correctionPts: Array<[number, number]> = [];
    const combinedPts: Array<[number, number]> = [];
    const sampledFrequencies = Array.from({ length: steps + 1 }, (_, i) =>
      xToFreq((i / steps) * w, w, graphFreqMin, graphFreqMax));
    for (const band of [...manualCurve, ...(correctionCurve ?? [])]) {
      if (band.freq_hz >= graphFreqMin && band.freq_hz <= graphFreqMax) sampledFrequencies.push(band.freq_hz);
    }
    sampledFrequencies.sort((a, b) => a - b);
    for (const f of sampledFrequencies) {
      const x = freqToX(f, w, graphFreqMin, graphFreqMax);
      const manual = manualCurve.reduce((sum, b) => sum + evalBandDbAt(b, f), 0);
      const corr = correctionCurve?.reduce((sum, b) => sum + evalCorrectionBandDbAt(b, f), 0) ?? 0;
      manualPts.push([x, gainToY(manual, h, graphRange)]);
      correctionPts.push([x, gainToY(corr, h, graphRange)]);
      combinedPts.push([x, gainToY(manual + corr, h, graphRange)]);
    }

    ctx.beginPath();
    ctx.moveTo(0, zeroY);
    combinedPts.forEach(([x, y]) => ctx.lineTo(x, y));
    ctx.lineTo(w, zeroY);
    ctx.closePath();
    ctx.fillStyle = eqApoEnabled || preview ? colors.accentWash : colors.secondaryWash;
    ctx.fill();

    const stroke = (points: Array<[number, number]>, color: string, width: number, dash: number[] = []) => {
      ctx.save();
      ctx.beginPath();
      points.forEach(([x, y], idx) => idx === 0 ? ctx.moveTo(x, y) : ctx.lineTo(x, y));
      ctx.strokeStyle = color;
      ctx.lineWidth = width;
      ctx.setLineDash(dash);
      ctx.stroke();
      ctx.restore();
    };
    if (correctionCurve) {
      stroke(manualPts, colors.secondary, 1.2);
      stroke(correctionPts, colors.correction, 1.7, [5, 3]);
    }
    stroke(combinedPts, eqApoEnabled || preview ? colors.accent : colors.secondary, 2);

    // 6 control nodes
    localBands.forEach((b, idx) => {
      const nx = freqToX(b.freq_hz, w, graphFreqMin, graphFreqMax);
      const ny = gainToY(b.gain_db, h, graphRange);
      const isSel = idx === selectedBand;
      ctx.beginPath();
      ctx.arc(nx, ny, isSel ? 6 : 4.5, 0, Math.PI * 2);
      ctx.fillStyle = !b.enabled
        ? colors.canvas
        : isSel
          ? colors.warn
          : eqApoEnabled
            ? colors.accent
            : colors.secondary;
      ctx.fill();
      ctx.strokeStyle = !b.enabled ? colors.control : colors.canvas;
      ctx.lineWidth = 1.5;
      ctx.stroke();

      ctx.fillStyle = !b.enabled ? colors.text : isSel ? colors.onWarn : colors.onAccent;
      ctx.font = 'bold 9px "JetBrains Mono", monospace';
      ctx.textBaseline = "middle";
      ctx.fillText(String(idx + 1), nx - 2.5, ny);
    });
  }, [localBands, selectedBand, eqApoEnabled, manualCurve, correctionCurve, preview, writtenPreamp, graphRange, graphFreqMin, graphFreqMax, sizeRevision, colors]);

  const handlePointerDown = (e: React.PointerEvent<HTMLCanvasElement>) => {
    if (!manualCanEdit) return;
    const canvas = canvasRef.current;
    if (!canvas) return;
    const rect = canvas.getBoundingClientRect();
    const px = e.clientX - rect.left;
    const py = e.clientY - rect.top;

    let bestIdx = 0;
    let bestDist = Infinity;
    localBands.forEach((b, idx) => {
      const dx = freqToX(b.freq_hz, rect.width, graphFreqMin, graphFreqMax) - px;
      const dy = gainToY(b.gain_db, rect.height, graphRange) - py;
      const d = Math.hypot(dx, dy);
      if (d < bestDist) {
        bestDist = d;
        bestIdx = idx;
      }
    });

    draggingIdxRef.current = bestIdx;
    draggingRangeRef.current = graphRange;
    setSelectedBand(bestIdx);
    e.currentTarget.setPointerCapture(e.pointerId);

    const nextFreq = Math.round(Math.max(F_MIN, Math.min(F_MAX, xToFreq(px, rect.width, graphFreqMin, graphFreqMax))));
    const nextGain = yToGain(py, rect.height, graphRange);
    const next = localBands.map((b, i) =>
      i === bestIdx ? { ...b, freq_hz: nextFreq, gain_db: nextGain, enabled: true } : b
    );
    setLocalBands(next);
    commitDebounced(next, autoPreamp, false);
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLCanvasElement>) => {
    if (!manualCanEdit) return;
    const idx = draggingIdxRef.current;
    if (idx === null) return;
    const canvas = canvasRef.current;
    if (!canvas) return;
    const rect = canvas.getBoundingClientRect();
    const nextFreq = Math.round(Math.max(F_MIN, Math.min(F_MAX, xToFreq(e.clientX - rect.left, rect.width, graphFreqMin, graphFreqMax))));
    const nextGain = yToGain(e.clientY - rect.top, rect.height, graphRange);
    const next = localBands.map((b, i) =>
      i === idx ? { ...b, freq_hz: nextFreq, gain_db: nextGain } : b
    );
    setLocalBands(next);
    commitDebounced(next, autoPreamp, false);
  };

  const handlePointerUp = (e: React.PointerEvent<HTMLCanvasElement>) => {
    if (draggingIdxRef.current !== null) {
      draggingIdxRef.current = null;
      draggingRangeRef.current = null;
      if (e.currentTarget.hasPointerCapture(e.pointerId)) {
        e.currentTarget.releasePointerCapture(e.pointerId);
      }
      if (manualCanEdit) commitDebounced(localBands, autoPreamp, true);
    }
  };

  const handleWheelOnCanvas = (e: React.WheelEvent<HTMLCanvasElement>) => {
    if (!manualCanEdit) return;
    e.preventDefault();
    const deltaQ = e.deltaY < 0 ? 0.15 : -0.15;
    const next = localBands.map((b, i) =>
      i === selectedBand
        ? { ...b, q: Number(Math.max(0.3, Math.min(10, b.q + deltaQ)).toFixed(2)) }
        : b
    );
    setLocalBands(next);
    commitDebounced(next, autoPreamp, false);
  };

  const applyEqPreset = (preset: "flat" | "footsteps" | "vocal" | "music" | "night") => {
    if (!manualCanEdit) return;
    let next: EqBandConfig[];
    if (preset === "flat") {
      next = DEFAULT_6_BANDS.map((b) => ({ ...b, gain_db: 0 }));
    } else if (preset === "footsteps") {
      next = [
        { kind: "LSC", freq_hz: 80, gain_db: -4.0, q: 0.71, enabled: true },
        { kind: "PK", freq_hz: 220, gain_db: -2.0, q: 1.2, enabled: true },
        { kind: "PK", freq_hz: 700, gain_db: 0.0, q: 1.2, enabled: true },
        { kind: "PK", freq_hz: 2200, gain_db: 4.5, q: 1.3, enabled: true },
        { kind: "PK", freq_hz: 4500, gain_db: 5.0, q: 1.4, enabled: true },
        { kind: "HSC", freq_hz: 11000, gain_db: 1.5, q: 0.71, enabled: true },
      ];
    } else if (preset === "vocal") {
      next = [
        { kind: "LSC", freq_hz: 85, gain_db: -3.0, q: 0.71, enabled: true },
        { kind: "PK", freq_hz: 250, gain_db: 2.0, q: 1.0, enabled: true },
        { kind: "PK", freq_hz: 800, gain_db: -1.5, q: 1.2, enabled: true },
        { kind: "PK", freq_hz: 2800, gain_db: 3.5, q: 1.3, enabled: true },
        { kind: "PK", freq_hz: 6000, gain_db: 2.0, q: 1.2, enabled: true },
        { kind: "HSC", freq_hz: 12000, gain_db: 1.5, q: 0.71, enabled: true },
      ];
    } else if (preset === "music") {
      next = [
        { kind: "LSC", freq_hz: 70, gain_db: 3.5, q: 0.71, enabled: true },
        { kind: "PK", freq_hz: 200, gain_db: -1.5, q: 1.1, enabled: true },
        { kind: "PK", freq_hz: 600, gain_db: 0.0, q: 1.0, enabled: true },
        { kind: "PK", freq_hz: 2000, gain_db: 1.5, q: 1.1, enabled: true },
        { kind: "PK", freq_hz: 6500, gain_db: 3.0, q: 1.2, enabled: true },
        { kind: "HSC", freq_hz: 12000, gain_db: 2.5, q: 0.71, enabled: true },
      ];
    } else {
      next = [
        { kind: "LSC", freq_hz: 110, gain_db: -6.0, q: 0.71, enabled: true },
        { kind: "PK", freq_hz: 300, gain_db: -2.0, q: 1.1, enabled: true },
        { kind: "PK", freq_hz: 1200, gain_db: 1.5, q: 1.0, enabled: true },
        { kind: "PK", freq_hz: 3000, gain_db: 1.0, q: 1.1, enabled: true },
        { kind: "PK", freq_hz: 6500, gain_db: -2.0, q: 1.1, enabled: true },
        { kind: "HSC", freq_hz: 10000, gain_db: -3.5, q: 0.71, enabled: true },
      ];
    }
    setLocalBands(next);
    commitDebounced(next, autoPreamp, true);
  };

  const statusIssue = !eqApoStatus
    ? t(language, "aeChecking")
    : !eqApoStatus.installed
      ? t(language, "eqErrNotInstalled")
      : eqApoStatus.error
        ? t(language, "eqErrWrite") + ": " + eqApoStatus.error
        : !eqApoStatus.writable
          ? t(language, "eqErrReadOnly")
          : (!eqApoEnabled || !correction?.enabled || eqApoStatus.before) && eqApoStatus.correction_written
            ? t(language, "aeUnexpectedWritten")
            : !eqApoEnabled
              ? t(language, "eqErrDisabled")
              : eqApoStatus.active_device_apo_enabled == null
                ? t(language, "aeUnknown")
                : eqApoStatus.active_device_apo_enabled === false
                  ? t(language, "eqWarnDevice")
                  : correction?.enabled && !eqApoStatus.before && !eqApoStatus.correction_written
                    ? t(language, "aeNotWritten")
                    : eqMutationPending || manualPending
                      ? t(language, "aeChecking")
                      : null;

  const sel = localBands[selectedBand] ?? localBands[0];
  const editSelectedBand = (patch: Partial<EqBandConfig>) => {
    if (!manualCanEdit) return;
    const next = localBands.map((band, index) => index === selectedBand ? { ...band, ...patch } : band);
    setLocalBands(next);
    commitDebounced(next, autoPreamp, true);
  };
  const saveDraft = async () => {
    if (!explicitManual || draftRevision === null || draftRevision !== explicitManual.revision ||
        !manualCanEdit || manualPendingRef.current) return;
    manualPendingRef.current = true;
    setManualPending(true);
    setSaveError(null);
    try {
      const confirmed = await explicitManual.onSave({
        enabled: manualEnabled, bands: allManualBands, auto_preamp: autoPreamp,
      }, draftRevision);
      if (!mounted.current) return;
      if (confirmed.error) setSaveError(confirmed.error);
      else setDraftRevision(null);
    } catch (error) {
      if (mounted.current) setSaveError(headphoneErrorText(language, error));
    } finally {
      manualPendingRef.current = false;
      if (mounted.current) setManualPending(false);
    }
  };
  const discardDraft = () => {
    if (!explicitManual) return;
    setLocalBands(normalizeSixBands(activeProfile?.eq_bands));
    setAutoPreamp(activeProfile?.eq_auto_preamp ?? true);
    setManualEnabled(explicitManual.enabled);
    setDraftRevision(null);
    setSaveError(null);
  };
  return (
    <div className="fp-equalizer bg-studio-bg border border-studio-border rounded p-2.5 flex flex-col gap-2 text-xs">
      <HeadphoneCorrectionPanel
        key={outputGeneration}
        language={language}
        deviceId={deviceId}
        deviceName={deviceName}
        correction={correction}
        suggestion={suggestion}
        status={eqApoStatus}
        eqApoEnabled={eqApoEnabled}
        mutationPending={eqMutationPending || manualPending || explicitDirty}
        independent={Boolean(explicitManual)}
        readOnly={Boolean(explicitManual && !explicitManual.editable)}
        onAction={onHeadphoneAction}
        onPreviewChange={onPreviewChange}
      />
      {explicitManual && <section className="flex flex-col gap-2 rounded border border-studio-border p-2 text-[11px]">
        <span className="font-semibold text-studio-text">{tr(language, "Manual EQ for this output and profile", "Ручной EQ для этого выхода и профиля")}</span>
        <label className="flex items-center gap-2">
          <input type="checkbox" className="accent-studio-accent w-4 h-4"
            checked={manualEnabled} disabled={!manualCanEdit}
            onChange={(event) => {
              setManualEnabled(event.target.checked);
              setDraftRevision((old) => old ?? explicitManual.revision);
            }} />
          {tr(language, "Enable the manual EQ for this output", "Включить ручной EQ для этого выхода")}
        </label>
        <p className="text-studio-muted">{tr(language,
          "The graph is a preview until you apply. Unapplied changes are discarded when closing the panel or switching profiles.",
          "График — предпросмотр до применения. Неприменённые изменения сбрасываются при закрытии панели или смене профиля.")}</p>
        {!manualEnabled && <p className="text-studio-muted">{tr(language, "Manual EQ is disabled in this draft; the graph shows the saved/edited filters only.", "Ручной EQ отключён в черновике; график показывает сохранённые или редактируемые фильтры.")}</p>}
        {explicitManual.extraBands.length > 0 && <p className="text-studio-warn">{tr(language, "Extra migrated bands (beyond the six editor controls) remain in the graph and are preserved on every save. Presets edit only the first six.", "Дополнительные перенесённые полосы (сверх шести редактируемых) остаются на графике и сохраняются при каждом применении. Пресеты меняют только первые шесть.")} ({explicitManual.extraBands.length})</p>}
        {explicitDirty && <div className="flex items-center gap-2 flex-wrap">
          <span className="text-studio-warn">{draftRevision !== explicitManual.revision
            ? tr(language, "Settings changed since this draft; discard and review.", "Настройки изменились после создания черновика; сбросьте и проверьте.")
            : tr(language, "Unsaved changes", "Несохранённые изменения")}</span>
          <button type="button" disabled={!manualCanEdit || draftRevision !== explicitManual.revision}
            onClick={() => void saveDraft()}
            className="px-3 py-1.5 rounded border border-studio-accent text-studio-text bg-studio-accent/15 disabled:opacity-40">
            {tr(language, "Apply to selected output", "Применить к выбранному выходу")}
          </button>
          <button type="button" disabled={manualPending} onClick={discardDraft}
            className="px-3 py-1.5 rounded border border-studio-border text-studio-muted hover:text-studio-text">
            {tr(language, "Discard draft", "Сбросить черновик")}
          </button>
        </div>}
      </section>}
      {/* Top Controls & APO Status */}
      <div className="flex items-center justify-between gap-2 flex-wrap">
        <div className="flex items-center gap-2 flex-wrap">
          {explicitManual && <span className="text-[11px] text-studio-muted">{tr(language, "EQ for all outputs", "EQ для всех выходов")}</span>}
          <div className="inline-flex items-center bg-studio-strip border border-studio-border rounded p-0.5">
            <button
              type="button"
              disabled={eqMutationPending || manualPending || explicitDirty}
              onClick={() => {
                setSaveError(null);
                void onSetEqApoEnabled(false).catch((error) => setSaveError(String(error)));
              }}
              className={`px-2 py-0.5 rounded-sm text-[10px] mono-num font-semibold border ${
                !eqApoEnabled
                  ? "bg-studio-active border-studio-dim text-studio-muted"
                  : "border-transparent text-studio-dim hover:text-studio-muted"
              }`}
            >
              {t(language, "duckBypassed")}
            </button>
            <button
              type="button"
              disabled={eqMutationPending || manualPending || explicitDirty}
              onClick={() => {
                setSaveError(null);
                void onSetEqApoEnabled(true).catch((error) => setSaveError(String(error)));
              }}
              className={`px-2 py-0.5 rounded-sm text-[10px] mono-num font-semibold border ${
                eqApoEnabled
                  ? "bg-studio-green/10 border-studio-green text-studio-green"
                  : "border-transparent text-studio-muted hover:text-studio-text"
              }`}
            >
              {t(language, "duckActive")}
            </button>
          </div>

          <span className="text-[11px] font-semibold text-studio-text flex items-center gap-1">
            <SlidersHorizontal className="w-3.5 h-3.5 text-studio-accent" />
            <span>{t(language, "eqTitle")}</span>
            {activeProfile && (
              <span className="text-[10px] mono-num px-1.5 py-0.5 rounded-sm bg-studio-strip border border-studio-border text-studio-accent">
                {activeProfile.name}
              </span>
            )}
          </span>
        </div>

        <div className="flex items-center gap-1.5 flex-wrap">
          {(
            [
              ["flat", "eqPresetFlat"],
              ["footsteps", "eqPresetFootsteps"],
              ["vocal", "eqPresetVocal"],
              ["music", "eqPresetMusic"],
              ["night", "eqPresetNight"],
            ] as const
          ).map(([id, key]) => (
            <button
              key={id}
              type="button"
              disabled={!manualCanEdit}
              onClick={() => applyEqPreset(id)}
              className="px-2 py-0.5 rounded-sm bg-studio-strip border border-studio-border text-[10px] text-studio-muted hover:text-studio-text hover:border-studio-accent"
            >
              {t(language, key)}
            </button>
          ))}

          <button
            type="button"
            disabled={!manualCanEdit}
            onClick={() => {
              const next = !autoPreamp;
              setAutoPreamp(next);
              commitDebounced(localBands, next, true);
            }}
            className={`px-2 py-0.5 rounded-sm border text-[10px] mono-num transition-colors ${
              autoPreamp
                ? "bg-studio-warn/10 border-studio-warn/70 text-studio-warn"
                : "bg-studio-strip border-studio-border text-studio-dim hover:text-studio-text"
            }`}
          >
            {t(language, "eqAutoPreamp")} ({tr(language, "preview 48 kHz", "предпросмотр 48 кГц")}): {preampDb < -0.05 ? `${preampDb.toFixed(1)} dB` : "0.0 dB"}
          </button>
        </div>
      </div>

      {saveError && <p role="alert" className="text-[11px] text-studio-warn break-words">{saveError}</p>}
      <div className="flex items-center gap-3 flex-wrap text-[10px] text-studio-muted">
        {preview && <span className="font-semibold text-studio-warn">{t(language, "aePreviewOnly")}</span>}
        {correctionCurve && <>
          <span className="inline-flex items-center gap-1"><span className="w-4 border-t border-studio-secondary" />{t(language, "aeManual")}</span>
          <span className="inline-flex items-center gap-1"><span className="w-4 border-t-2 border-dashed border-studio-correction" />{t(language, "aeCurve")}</span>
          <span className="inline-flex items-center gap-1"><span className="w-4 border-t-2 border-studio-accent" />{t(language, "aeTotal")}</span>
        </>}
        <span>{graphFreqMin}–{graphFreqMax} Hz · ±{graphRange.toFixed(0)} dB · {t(language, "aeGraphTip")}</span>
        {writtenPreamp !== null && <span>{t(language, "aeWrittenPreamp")}: {writtenPreamp.toFixed(2)} dB</span>}
      </div>
      {/* Interactive Frequency Response Curve Canvas */}
      <canvas
        ref={canvasRef}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerUp}
        onPointerCancel={handlePointerUp}
        onWheel={handleWheelOnCanvas}
        onDoubleClick={() => {
          if (!manualCanEdit) return;
          const next = localBands.map((b, i) =>
            i === selectedBand ? { ...b, gain_db: 0 } : b
          );
          setLocalBands(next);
          commitDebounced(next, autoPreamp, true);
        }}
        title={tr(language, "Drag a point: frequency and gain · Wheel over a point: Q · Double-click: reset band", "Тяните точку: частота и усиление · Колесо над точкой: добротность Q · Двойной клик: сброс полосы")}
        role="img"
        aria-label={t(language, "aeGraphTip")}
        className="w-full h-[126px] border border-studio-border rounded-sm cursor-crosshair touch-none"
      />

      {explicitManual && sel && <div className="flex gap-2 items-end flex-wrap text-[11px]">
        <span className="font-semibold text-studio-text">B{selectedBand + 1}</span>
        {([
          ["freq_hz", tr(language, "Frequency (Hz)", "Частота (Гц)"), 20, 20000, 1],
          ["gain_db", tr(language, "Gain (dB)", "Усиление (дБ)"), -15, 15, 0.1],
          ["q", "Q", 0.3, 12, 0.1],
        ] as const).map(([field, label, min, max, step]) => (
          <label key={field} className="flex flex-col gap-1 min-w-0 text-studio-muted">
            {label}
            <input type="number" min={min} max={max} step={step} disabled={!manualCanEdit}
              value={sel[field]} onChange={(event) => {
                const value = Number(event.target.value);
                if (event.target.value !== "" && Number.isFinite(value)) editSelectedBand({ [field]: Math.max(min, Math.min(max, value)) });
              }}
              className="w-24 min-w-0 px-1.5 py-1 border border-studio-border rounded bg-studio-strip text-studio-text" />
          </label>
        ))}
        <label className="flex flex-col gap-1 text-studio-muted">
          {tr(language, "Filter", "Фильтр")}
          <select value={sel.kind} disabled={!manualCanEdit}
            onChange={(event) => editSelectedBand({ kind: event.target.value as EqBandConfig["kind"] })}
            className="px-1.5 py-1 border border-studio-border rounded bg-studio-strip text-studio-text">
            <option value="PK">PK</option><option value="LSC">LSC</option><option value="HSC">HSC</option>
          </select>
        </label>
        <label className="flex items-center gap-1 pb-1 text-studio-muted">
          <input type="checkbox" checked={sel.enabled} disabled={!manualCanEdit}
            onChange={(event) => editSelectedBand({ enabled: event.target.checked })} />
          {tr(language, "Band enabled", "Полоса включена")}
        </label>
      </div>}
      {/* Footer: 6 Band Pills + Selected Readout + Explicit Status Hint */}
      <div className="flex items-center justify-between gap-2 flex-wrap">
        <div className="flex items-center gap-1 flex-wrap">
          {localBands.map((b, idx) => (
            <button
              key={idx}
              type="button"
              onClick={() => setSelectedBand(idx)}
              className={`px-1.5 py-0.5 rounded-sm border text-[10px] mono-num transition-colors ${
                idx === selectedBand
                  ? "bg-studio-active border-studio-accent text-studio-accent font-semibold"
                  : "bg-studio-strip border-studio-border text-studio-muted hover:text-studio-text"
              }`}
            >
              B{idx + 1} {b.freq_hz >= 1000 ? `${(b.freq_hz / 1000).toFixed(1)}k` : `${Math.round(b.freq_hz)}`}{" "}
              ({b.gain_db >= 0 ? "+" : ""}
              {b.gain_db.toFixed(1)})
            </button>
          ))}
          {sel && (
            <span className="text-[10px] mono-num text-studio-dim ml-1">
              {sel.kind} Q={sel.q.toFixed(2)}
            </span>
          )}
          <button
            type="button"
            disabled={!manualCanEdit}
            onClick={() => applyEqPreset("flat")}
            title={t(language, "eqPresetFlat")}
            className="p-1 text-studio-muted hover:text-studio-accent"
          >
            <RotateCcw className="w-3 h-3" />
          </button>
        </div>

        {statusIssue ? (
          <div className="inline-flex items-center gap-2 flex-wrap px-2 py-1 rounded-sm bg-studio-warn/10 border border-studio-warn/50 text-[10px] text-studio-warn">
            <span
              className="inline-flex items-center gap-1.5 min-w-0"
              title={eqApoStatus?.error ?? undefined}
            >
              <AlertTriangle className="w-3 h-3 shrink-0" />
              <span className="break-words">{statusIssue}</span>
            </span>
            <EqApoActionButtons
              language={language}
              eqApoStatus={eqApoStatus}
              onRefreshEqApo={onRefreshEqApo}
              onInstallEqApo={onInstallEqApo}
              onOpenEqApoConfigurator={onOpenEqApoConfigurator}
            />
          </div>
        ) : (
          <div className="fp-apo-status inline-flex items-center gap-1 text-[10px] mono-num text-studio-green">
            <CheckCircle2 className="w-3 h-3" />
            <span>{t(language, "aeApoVerified")}</span>
            <EqApoActionButtons
              language={language}
              eqApoStatus={eqApoStatus}
              onRefreshEqApo={onRefreshEqApo}
              onInstallEqApo={onInstallEqApo}
              onOpenEqApoConfigurator={onOpenEqApoConfigurator}
            />
          </div>
        )}
      </div>
    </div>
  );
}
