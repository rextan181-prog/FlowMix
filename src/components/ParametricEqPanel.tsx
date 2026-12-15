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
} from "../types/audio";
import { t, tr } from "../lib/i18n";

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

function freqToX(freq: number, width: number): number {
  const f = Math.max(F_MIN, Math.min(F_MAX, freq));
  return (Math.log10(f / F_MIN) / Math.log10(F_MAX / F_MIN)) * width;
}

function xToFreq(x: number, width: number): number {
  const ratio = Math.max(0, Math.min(1, x / Math.max(1, width)));
  return F_MIN * Math.pow(F_MAX / F_MIN, ratio);
}

function gainToY(db: number, height: number): number {
  const clamped = Math.max(-GAIN_RANGE, Math.min(GAIN_RANGE, db));
  return ((GAIN_RANGE - clamped) / (GAIN_RANGE * 2)) * height;
}

function yToGain(y: number, height: number): number {
  const ratio = Math.max(0, Math.min(1, y / Math.max(1, height)));
  return Number((GAIN_RANGE - ratio * GAIN_RANGE * 2).toFixed(1));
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
  return best <= 0.05 ? 0 : -Math.min(24, best + 0.1);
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
      if (next.installed) setHint(null);
    } finally {
      setBusy(null);
    }
  };

  const showInstall = !eqApoStatus?.installed;
  const showConfigurator =
    Boolean(eqApoStatus?.installed) &&
    (eqApoStatus?.active_device_apo_enabled === false ||
      !eqApoStatus?.writable ||
      Boolean(eqApoStatus?.error));

  return (
    <div className="inline-flex items-center gap-1.5 flex-wrap shrink-0">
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

      {(showInstall || showConfigurator || hint) && (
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

      {hint && <span className="text-[10px] text-studio-accent">{hint}</span>}
    </div>
  );
}

interface ParametricEqPanelProps {
  language: AppLanguage;
  activeProfile: AudioProfile | null;
  eqApoEnabled: boolean;
  eqApoStatus: EqApoStatus | null;
  onSetEqApoEnabled: (enabled: boolean) => void;
  onSaveProfileEqBands: (
    profileId: string,
    bands: EqBandConfig[],
    autoPreamp: boolean
  ) => void;
  onRefreshEqApo: () => Promise<EqApoStatus>;
  onInstallEqApo: () => Promise<EqApoActionResult>;
  onOpenEqApoConfigurator: () => Promise<EqApoActionResult>;
}

export function ParametricEqPanel({
  language,
  activeProfile,
  eqApoEnabled,
  eqApoStatus,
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
  const draggingIdxRef = useRef<number | null>(null);
  const debounceTimerRef = useRef<number | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);

  const lastProfileIdRef = useRef<string | undefined>(activeProfile?.id);

  useEffect(() => {
    const profileChanged = lastProfileIdRef.current !== activeProfile?.id;
    lastProfileIdRef.current = activeProfile?.id;
    // While a point is dragged (or a debounced save is pending) the backend echo of an older
    // save must not snap the curve back under the cursor.
    const editing = draggingIdxRef.current !== null || debounceTimerRef.current !== null;
    if (editing && !profileChanged) return;
    const incoming = normalizeSixBands(activeProfile?.eq_bands);
    setLocalBands((prev) => (sameBands(prev, incoming) ? prev : incoming));
    setAutoPreamp(activeProfile?.eq_auto_preamp ?? true);
  }, [activeProfile?.id, activeProfile?.eq_bands, activeProfile?.eq_auto_preamp]);

  const commitDebounced = useCallback(
    (nextBands: EqBandConfig[], nextPreamp: boolean, immediate = false) => {
      if (!activeProfile) return;
      if (debounceTimerRef.current !== null) {
        window.clearTimeout(debounceTimerRef.current);
      }
      if (immediate) {
        debounceTimerRef.current = null;
        onSaveProfileEqBands(activeProfile.id, nextBands, nextPreamp);
      } else {
        debounceTimerRef.current = window.setTimeout(() => {
          debounceTimerRef.current = null;
          onSaveProfileEqBands(activeProfile.id, nextBands, nextPreamp);
        }, 110);
      }
    },
    [activeProfile, onSaveProfileEqBands]
  );

  const preampDb = useMemo(
    () => (autoPreamp ? computeSummedCurveAutoPreampDb(localBands) : 0),
    [localBands, autoPreamp]
  );

  // Render interactive frequency response curve on Canvas
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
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
    ctx.fillStyle = "#090B0E";
    ctx.fillRect(0, 0, w, h);

    // Frequency vertical grid lines
    const freqMarks = [32, 63, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
    ctx.lineWidth = 1;
    ctx.font = '9px "JetBrains Mono", monospace';
    ctx.textBaseline = "bottom";
    for (const f of freqMarks) {
      const x = Math.round(freqToX(f, w)) + 0.5;
      ctx.strokeStyle = "rgba(35, 43, 54, 0.55)";
      ctx.beginPath();
      ctx.moveTo(x, 0);
      ctx.lineTo(x, h);
      ctx.stroke();
      ctx.fillStyle = "rgba(148, 163, 184, 0.55)";
      const label = f >= 1000 ? `${f / 1000}k` : `${f}`;
      ctx.fillText(label, x + 2, h - 2);
    }

    // dB horizontal lines
    for (const db of [-12, -6, 0, 6, 12]) {
      const y = Math.round(gainToY(db, h)) + 0.5;
      ctx.strokeStyle = db === 0 ? "rgba(148, 163, 184, 0.45)" : "rgba(35, 43, 54, 0.55)";
      ctx.beginPath();
      ctx.moveTo(0, y);
      ctx.lineTo(w, y);
      ctx.stroke();
    }

    // Auto-preamp effective ceiling indicator
    if (autoPreamp && preampDb < -0.1) {
      const py = gainToY(preampDb, h);
      ctx.save();
      ctx.setLineDash([4, 3]);
      ctx.strokeStyle = "rgba(245, 158, 11, 0.7)";
      ctx.beginPath();
      ctx.moveTo(0, py);
      ctx.lineTo(w, py);
      ctx.stroke();
      ctx.restore();
    }

    // Summed RBJ curve fill + stroke
    const zeroY = gainToY(0, h);
    const steps = Math.max(120, Math.floor(w / 2));
    ctx.beginPath();
    ctx.moveTo(0, zeroY);
    const pts: Array<[number, number]> = [];
    for (let i = 0; i <= steps; i++) {
      const x = (i / steps) * w;
      const f = xToFreq(x, w);
      let db = 0;
      for (const b of localBands) db += evalBandDbAt(b, f);
      const y = gainToY(db, h);
      pts.push([x, y]);
      ctx.lineTo(x, y);
    }
    ctx.lineTo(w, zeroY);
    ctx.closePath();
    ctx.fillStyle = eqApoEnabled
      ? "rgba(56, 189, 248, 0.16)"
      : "rgba(148, 163, 184, 0.08)";
    ctx.fill();

    ctx.beginPath();
    pts.forEach(([x, y], idx) => {
      if (idx === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    });
    ctx.strokeStyle = eqApoEnabled ? "#38BDF8" : "#64748B";
    ctx.lineWidth = 2;
    ctx.stroke();

    // 6 control nodes
    localBands.forEach((b, idx) => {
      const nx = freqToX(b.freq_hz, w);
      const ny = gainToY(b.gain_db, h);
      const isSel = idx === selectedBand;
      ctx.beginPath();
      ctx.arc(nx, ny, isSel ? 6 : 4.5, 0, Math.PI * 2);
      ctx.fillStyle = !b.enabled
        ? "#334155"
        : isSel
          ? "#F59E0B"
          : eqApoEnabled
            ? "#38BDF8"
            : "#94A3B8";
      ctx.fill();
      ctx.strokeStyle = "#090B0E";
      ctx.lineWidth = 1.5;
      ctx.stroke();

      ctx.fillStyle = "#E2E8F0";
      ctx.font = 'bold 9px "JetBrains Mono", monospace';
      ctx.textBaseline = "middle";
      ctx.fillText(String(idx + 1), nx - 2.5, ny);
    });
  }, [localBands, selectedBand, eqApoEnabled, autoPreamp, preampDb]);

  const handlePointerDown = (e: React.PointerEvent<HTMLCanvasElement>) => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const rect = canvas.getBoundingClientRect();
    const px = e.clientX - rect.left;
    const py = e.clientY - rect.top;

    let bestIdx = 0;
    let bestDist = Infinity;
    localBands.forEach((b, idx) => {
      const dx = freqToX(b.freq_hz, rect.width) - px;
      const dy = gainToY(b.gain_db, rect.height) - py;
      const d = Math.hypot(dx, dy);
      if (d < bestDist) {
        bestDist = d;
        bestIdx = idx;
      }
    });

    draggingIdxRef.current = bestIdx;
    setSelectedBand(bestIdx);
    e.currentTarget.setPointerCapture(e.pointerId);

    const nextFreq = Math.round(xToFreq(px, rect.width));
    const nextGain = yToGain(py, rect.height);
    const next = localBands.map((b, i) =>
      i === bestIdx ? { ...b, freq_hz: nextFreq, gain_db: nextGain, enabled: true } : b
    );
    setLocalBands(next);
    commitDebounced(next, autoPreamp, false);
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLCanvasElement>) => {
    const idx = draggingIdxRef.current;
    if (idx === null) return;
    const canvas = canvasRef.current;
    if (!canvas) return;
    const rect = canvas.getBoundingClientRect();
    const nextFreq = Math.round(xToFreq(e.clientX - rect.left, rect.width));
    const nextGain = yToGain(e.clientY - rect.top, rect.height);
    const next = localBands.map((b, i) =>
      i === idx ? { ...b, freq_hz: nextFreq, gain_db: nextGain } : b
    );
    setLocalBands(next);
    commitDebounced(next, autoPreamp, false);
  };

  const handlePointerUp = (e: React.PointerEvent<HTMLCanvasElement>) => {
    if (draggingIdxRef.current !== null) {
      draggingIdxRef.current = null;
      if (e.currentTarget.hasPointerCapture(e.pointerId)) {
        e.currentTarget.releasePointerCapture(e.pointerId);
      }
      commitDebounced(localBands, autoPreamp, true);
    }
  };

  const handleWheelOnCanvas = (e: React.WheelEvent<HTMLCanvasElement>) => {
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

  const statusIssue = !eqApoStatus?.installed
    ? t(language, "eqErrNotInstalled")
    : !eqApoStatus?.writable
      ? t(language, "eqErrReadOnly")
      : !eqApoEnabled
        ? t(language, "eqErrDisabled")
        : eqApoStatus.error
          ? t(language, "eqErrWrite")
          : eqApoStatus.active_device_apo_enabled === false
            ? t(language, "eqWarnDevice")
            : null;

  const sel = localBands[selectedBand] ?? localBands[0];

  return (
    <div className="bg-studio-bg border border-studio-border rounded p-2.5 flex flex-col gap-2 text-xs">
      {/* Top Controls & APO Status */}
      <div className="flex items-center justify-between gap-2 flex-wrap">
        <div className="flex items-center gap-2 flex-wrap">
          <div className="inline-flex items-center bg-studio-strip border border-studio-border rounded p-0.5">
            <button
              type="button"
              onClick={() => onSetEqApoEnabled(false)}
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
              onClick={() => onSetEqApoEnabled(true)}
              className={`px-2 py-0.5 rounded-sm text-[10px] mono-num font-semibold border ${
                eqApoEnabled
                  ? "bg-studio-green/15 border-studio-green text-studio-green"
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
              onClick={() => applyEqPreset(id)}
              className="px-2 py-0.5 rounded-sm bg-studio-strip border border-studio-border text-[10px] text-studio-muted hover:text-studio-text hover:border-studio-accent"
            >
              {t(language, key)}
            </button>
          ))}

          <button
            type="button"
            onClick={() => {
              const next = !autoPreamp;
              setAutoPreamp(next);
              commitDebounced(localBands, next, true);
            }}
            className={`px-2 py-0.5 rounded-sm border text-[10px] mono-num transition-colors ${
              autoPreamp
                ? "bg-studio-warn/15 border-studio-warn/70 text-studio-warn"
                : "bg-studio-strip border-studio-border text-studio-dim hover:text-studio-text"
            }`}
          >
            {t(language, "eqAutoPreamp")}: {preampDb < -0.05 ? `${preampDb.toFixed(1)} dB` : "0.0 dB"}
          </button>
        </div>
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
          const next = localBands.map((b, i) =>
            i === selectedBand ? { ...b, gain_db: 0 } : b
          );
          setLocalBands(next);
          commitDebounced(next, autoPreamp, true);
        }}
        title={tr(language, "Drag a point: frequency and gain · Wheel over a point: Q · Double-click: reset band", "Тяните точку: частота и усиление · Колесо над точкой: добротность Q · Двойной клик: сброс полосы")}
        className="w-full h-[126px] border border-studio-border rounded-sm cursor-crosshair touch-none"
      />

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
          <div className="inline-flex items-center gap-1 text-[10px] mono-num text-studio-green">
            <CheckCircle2 className="w-3 h-3" />
            <span>Equalizer APO Ready</span>
          </div>
        )}
      </div>
    </div>
  );
}
