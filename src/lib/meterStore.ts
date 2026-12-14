import type { MeterFrame } from "../types/audio";

/**
 * Mutable high-frequency meter store updated by `audio://meters` (~60 Hz)
 * and read directly inside `requestAnimationFrame` Canvas loops without triggering React re-renders.
 */
class MeterStore {
  masterPeak = 0;
  micPeak = 0;
  triggerPeak = 0;
  duckingActive = false;
  groups = new Map<string, number>();
  appPeaks = new Map<string, number>();
  outputPeaks = new Map<string, number>();
  inputPeaks = new Map<string, number>();
  sessions = new Map<string, number>();

  update(frame: MeterFrame) {
    this.masterPeak = frame.master_peak;
    this.micPeak = frame.mic_peak;
    this.triggerPeak = frame.trigger_peak;
    this.duckingActive = frame.ducking_active;

    this.groups.clear();
    for (const [k, v] of Object.entries(frame.groups)) {
      this.groups.set(k, v);
    }

    this.appPeaks.clear();
    for (const [k, v] of Object.entries(frame.app_peaks ?? {})) {
      this.appPeaks.set(k, v);
    }

    this.outputPeaks.clear();
    for (const [k, v] of Object.entries(frame.output_peaks ?? {})) {
      this.outputPeaks.set(k, v);
    }

    this.inputPeaks.clear();
    for (const [k, v] of Object.entries(frame.input_peaks ?? {})) {
      this.inputPeaks.set(k, v);
    }

    this.sessions.clear();
    for (const [k, v] of Object.entries(frame.sessions)) {
      this.sessions.set(k, v);
    }
  }

  getPeak(
    source: "master" | "mic" | "trigger" | "group" | "session" | "output" | "input",
    key?: string
  ): number {
    switch (source) {
      case "master":
        return this.masterPeak;
      case "mic":
        return this.micPeak;
      case "trigger":
        return this.triggerPeak;
      case "group":
        return key ? (this.groups.get(key) ?? this.appPeaks.get(key) ?? 0) : 0;
      case "output":
        return key ? (this.outputPeaks.get(`output::${key}`) ?? this.outputPeaks.get(key) ?? 0) : 0;
      case "input":
        return key ? (this.inputPeaks.get(`input::${key}`) ?? this.inputPeaks.get(key) ?? 0) : 0;
      case "session":
        return key ? (this.sessions.get(key) ?? 0) : 0;
    }
  }
}

export const meterStore = new MeterStore();

export function linearToDbString(vol: number): string {
  if (vol <= 0.0005) {
    return "-INF";
  }
  const db = 20 * Math.log10(vol);
  if (db >= -0.05) {
    return "0.0 dB";
  }
  return `${db.toFixed(1)} dB`;
}

export function formatPercent(vol: number): string {
  return `${Math.round(Math.max(0, Math.min(1, vol)) * 100)}%`;
}
