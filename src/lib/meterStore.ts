import { useCallback, useSyncExternalStore } from "react";
import type { AppLanguage, AppMeterState, AppMeterStatus, DuckingConfig, MeterFrame } from "../types/audio";
import { t, type TranslationKey } from "./i18n";

export type AppMeterUiState = AppMeterState | "not_app" | "disabled" | "checking";
export interface AppMeterSelection {
  appKey: string;
  enabled: boolean;
  consented: boolean;
  configGeneration?: string;
  pending?: boolean;
}

export function parseAppMeterGeneration(value: unknown): bigint | null {
  if (typeof value !== "string" || !/^(0|[1-9]\d{0,19})$/.test(value)) return null;
  const n = BigInt(value);
  return n <= 18446744073709551615n ? n : null;
}

export function isApplicationTrigger(key: string): boolean {
  return Boolean(key.trim()) && !key.startsWith("__") && !key.startsWith("input::") && !key.startsWith("output::");
}

/** Ordinary edits can preserve or revoke local permission, never grant it. Backend
 * independently applies the same boundary; the explicit checkbox uses a separate command. */
export function prepareGenericDuckingConfig(previous: DuckingConfig, next: DuckingConfig): DuckingConfig {
  return {
    ...next,
    isolated_app_meter: previous.trigger_app_key === next.trigger_app_key &&
      isApplicationTrigger(next.trigger_app_key) && previous.isolated_app_meter === true &&
      next.isolated_app_meter === true,
  };
}

/** A zero unverified measurement is not silence. Only matching, fresh Ready permits
 * app trigger waveform/calibration and the isolated group meter. */
export function appMeterUiState(selection: AppMeterSelection, status: AppMeterStatus | null, fresh: boolean): AppMeterUiState {
  if (!isApplicationTrigger(selection.appKey)) return "not_app";
  if (selection.pending) return "checking";
  if (!selection.enabled) return "disabled";
  if (!selection.consented) return "consent_required";
  if (!fresh || status?.app_key !== selection.appKey ||
      parseAppMeterGeneration(selection.configGeneration) === null ||
      status.config_generation !== selection.configGeneration ||
      parseAppMeterGeneration(status.generation) === null) return "checking";
  return status.state;
}

export const APP_METER_FRESH_MS = 750;

export function appMeterStatusText(language: AppLanguage, state: AppMeterUiState): string {
  const keys: Record<AppMeterUiState, TranslationKey> = {
    not_app: "duckIsolatedChecking", disabled: "duckIsolatedDisabled", checking: "duckIsolatedChecking",
    consent_required: "duckIsolatedConsent", waiting_for_app: "duckIsolatedWaiting",
    acquiring: "duckIsolatedAcquiring", ready: "duckIsolatedReady", ambiguous: "duckIsolatedAmbiguous",
    unavailable: "duckIsolatedUnavailable",
  };
  return t(language, keys[state] ?? "duckIsolatedChecking");
}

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
  private appMeterStatus: AppMeterStatus | null = null;
  private appMeterFrameAt = -Infinity;
  private appMeterConfigGeneration: bigint | null = null;
  private appMeterConfigConfirmed = false;
  private appMeterContinuity = 0;
  private highestMeterConfig: bigint | null = null;
  private highestMeterLease: bigint | null = null;
  private appMeterListeners = new Set<() => void>();

  /** Called on every authoritative full config, before React batches transitions.
   * Never let an older source/consent reply revive a prior meter context. */
  acceptAppMeterConfigGeneration(value: unknown): boolean {
    const generation = parseAppMeterGeneration(value);
    if (generation === null) {
      if (this.appMeterConfigGeneration !== null) {
        // An omitted context can mean the backend is between a saved config and its
        // engine acknowledgement. Fail closed, even before a new meter frame arrives.
        this.appMeterConfigConfirmed = false;
        this.invalidateAppMeter();
        return false;
      }
      return value == null; // Legacy backend; never Ready without a real epoch.
    }
    if (this.appMeterConfigGeneration !== null && generation < this.appMeterConfigGeneration) return false;
    if (generation !== this.appMeterConfigGeneration || !this.appMeterConfigConfirmed) {
      this.appMeterConfigGeneration = generation;
      this.appMeterConfigConfirmed = true;
      this.appMeterContinuity++;
      if (this.appMeterStatus?.config_generation !== value) {
        this.appMeterStatus = null;
        this.appMeterFrameAt = -Infinity;
      }
      for (const listener of this.appMeterListeners) listener();
    }
    return true;
  }

  getAppMeterState(selection: AppMeterSelection): AppMeterUiState {
    const current = parseAppMeterGeneration(selection.configGeneration);
    const fresh = this.appMeterConfigConfirmed && current !== null && current === this.appMeterConfigGeneration &&
      performance.now() - this.appMeterFrameAt <= APP_METER_FRESH_MS;
    return appMeterUiState(selection, this.appMeterStatus, fresh);
  }

  getAppMeterLease(selection: AppMeterSelection): string | null {
    if (this.getAppMeterState(selection) !== "ready" || !this.appMeterStatus) return null;
    // The local continuity suffix catches a Ready→unready→Ready gap between
    // calibration ticks even if it happens within the same backend lease.
    return this.appMeterStatus.config_generation + ":" + this.appMeterStatus.generation + ":" + this.appMeterContinuity;
  }

  getAppMeterSnapshot(selection: AppMeterSelection): string {
    const state = this.getAppMeterState(selection);
    if (state !== "ready") return state;
    const lease = this.getAppMeterLease(selection);
    return lease ? "ready|" + lease : "checking";
  }

  invalidateAppMeter() {
    this.appMeterContinuity++;
    this.appMeterStatus = null;
    this.appMeterFrameAt = -Infinity;
    for (const listener of this.appMeterListeners) listener();
  }

  subscribeAppMeter(listener: () => void): () => void {
    this.appMeterListeners.add(listener);
    // Expire a formerly Ready readback when meter events stop; no 60-Hz React updates.
    const expiry = window.setInterval(listener, 250);
    return () => { this.appMeterListeners.delete(listener); window.clearInterval(expiry); };
  }

  update(frame: MeterFrame) {
    let nextStatus = frame.app_meter_status ?? null;
    if (nextStatus) {
      const config = parseAppMeterGeneration(nextStatus.config_generation);
      const lease = parseAppMeterGeneration(nextStatus.generation);
      if (config === null || lease === null) nextStatus = null;
      else {
        // Ignore an older whole frame, including its scalar peak maps. A previous
        // A→B→A app lease cannot masquerade as the newly selected same app.
        if ((this.appMeterConfigGeneration !== null && config < this.appMeterConfigGeneration) ||
            (this.highestMeterConfig !== null && config < this.highestMeterConfig) ||
            (this.highestMeterLease !== null && lease < this.highestMeterLease)) return;
        this.highestMeterConfig = config;
        this.highestMeterLease = lease;
      }
    }
    const previousStatus = this.appMeterStatus;
    const statusChanged = previousStatus?.app_key !== nextStatus?.app_key ||
      previousStatus?.state !== nextStatus?.state || previousStatus?.config_generation !== nextStatus?.config_generation ||
      previousStatus?.generation !== nextStatus?.generation ||
      performance.now() - this.appMeterFrameAt > APP_METER_FRESH_MS;
    if (statusChanged) this.appMeterContinuity++;
    this.appMeterStatus = nextStatus;
    this.appMeterFrameAt = performance.now();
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
    if (statusChanged) for (const listener of this.appMeterListeners) listener();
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

/** Primitive snapshots change only when scoped status, lease or freshness changes. */
export function useAppMeterView(selection: AppMeterSelection): { state: AppMeterUiState; lease: string | null } {
  const { appKey, enabled, consented, pending, configGeneration } = selection;
  const subscribe = useCallback((listener: () => void) =>
    isApplicationTrigger(appKey) ? meterStore.subscribeAppMeter(listener) : () => {}, [appKey]);
  const read = useCallback(() => meterStore.getAppMeterSnapshot({ appKey, enabled, consented, pending, configGeneration }),
    [appKey, enabled, consented, pending, configGeneration]);
  const readServer = useCallback(() => appMeterUiState({ appKey, enabled, consented, pending, configGeneration }, null, false),
    [appKey, enabled, consented, pending, configGeneration]);
  const snapshot = useSyncExternalStore(subscribe, read, readServer);
  const [state, lease] = snapshot.split("|");
  return { state: state as AppMeterUiState, lease: lease ?? null };
}

export function useAppMeterUiState(selection: AppMeterSelection): AppMeterUiState {
  return useAppMeterView(selection).state;
}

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

/**
 * dB of an app channel. App volumes use a perceptual slider: Windows receives `ui²`
 * (`ui_to_linear` in audio_engine.rs), so the real gain is 20·log10(ui²) = 40·log10(ui).
 * 35% → −18.2 dB, i.e. "12" in the Windows volume mixer.
 */
export function appVolumeDbString(ui: number): string {
  if (ui <= 0.0005) {
    return "-INF";
  }
  const db = 40 * Math.log10(Math.min(1, ui));
  if (db >= -0.05) {
    return "0.0 dB";
  }
  return `${db.toFixed(1)} dB`;
}

export function formatPercent(vol: number): string {
  return `${Math.round(Math.max(0, Math.min(1, vol)) * 100)}%`;
}
