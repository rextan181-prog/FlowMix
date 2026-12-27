import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type {
  AppConfig, AudioDevice, DeviceEqStatus, EqApoStatus, EqScope, HeadphoneAction,
  OutputEq, OutputEqMigration, OutputEqStatus,
} from "../types/audio";

/** Match the exact Windows render-endpoint shape; never resolve by name or bare GUID. */
export function canonicalRenderId(id?: string | null): string | null {
  return typeof id === "string" && /^\{0\.0\.0\.00000000\}\.\{[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\}$/i.test(id)
    ? id.toLowerCase() : null;
}

export function endpointValue<T>(map: Record<string, T> | undefined, id: string | null): T | undefined {
  if (!id || !map) return undefined;
  const matches = Object.entries(map).filter(([key]) => canonicalRenderId(key) === id);
  return matches.length === 1 ? matches[0][1] : undefined;
}

/**
 * A short suffix is a display hint, never a target. If two identically named
 * endpoints also share it, show the full GUID for both; do not number by order.
 */
export function eqOutputIdentityHint(id: string, peersWithSameName: readonly string[]): string {
  const key = canonicalRenderId(id);
  if (!key) return "";
  const others = peersWithSameName.map(canonicalRenderId).filter((peer): peer is string => peer !== null && peer !== key);
  if (!others.length) return "";
  const short = key.slice(-9, -1);
  return others.some((peer) => peer.slice(-9, -1) === short) ? key.slice(key.indexOf(".{") + 2, -1) : short;
}

/** Backend "pending" also covers known terminal conditions, e.g. APO not
 * attached. Show the actionable reason rather than indefinitely saying wait.
 * A verified file is not a measurement of output audio. */
export function eqTargetReadiness(status: OutputEqStatus | null, id: string | null, live: boolean) {
  if (!status || status.scope !== "per_output") return "checking";
  if (!id) return "choose";
  const candidate = endpointValue(status.outputs, id);
  const row = canonicalRenderId(candidate?.device_id) === id ? candidate : undefined;
  if (!live || row?.available === false) return "offline";
  if (!status.installed) return status.error ? "error" : "missing";
  if (!status.writable) return "readonly";
  if (status.error) return "error";
  if (!row) return "pending";
  if (row.error && row.error !== "eq_output_attachment_unconfirmed") return "error";
  if (row.apo_attached !== true || row.error === "eq_output_attachment_unconfirmed") return "attachment";
  if (!status.enabled) return "off";
  if (!status.file_verified) return "unverified";
  if (row.pending) return "pending";
  return row.manual_written || row.correction_written ? "written" : "empty";
}

/** A missing/ambiguous saved correction can leave its independent activation
 * retained. Clearing just that exact activation is allowed even offline.
 * This is not permission to Apply, edit filters, or bypass a different error. */
export function canDisableOrphanCorrection(
  config: Pick<AppConfig, "eq_scope" | "active_profile_id" | "output_eq_corrections" | "headphone_eq">,
  status: OutputEqStatus | null,
  id: string | null,
): boolean {
  if (!id || canonicalRenderId(id) !== id || config.eq_scope !== "per_output" ||
      !status || status.scope !== "per_output" || !config.active_profile_id ||
      status.profile_id !== config.active_profile_id ||
      !(config.output_eq_corrections ?? []).some((value) => canonicalRenderId(value) === id) ||
      endpointValue(config.headphone_eq, id) !== undefined) return false;
  const row = endpointValue(status.outputs, id);
  return Boolean(row && canonicalRenderId(row.device_id) === id &&
    row.correction_enabled === true && row.correction_saved === false &&
    (row.error === "correction_not_found" || row.error === "ambiguous_output_correction"));
}

/** Expose only deactivation of existing exact-device settings when an output is
 * unavailable/unattached. Never enable, change bands, or use another profile. */
export function offlineEqBypass(config: AppConfig, status: OutputEqStatus | null, id: string | null): {
  manual: OutputEq | null; correction: boolean;
} {
  const none = { manual: null, correction: false };
  if (!id || canonicalRenderId(id) !== id || config.eq_scope !== "per_output" ||
      !status || status.scope !== "per_output" || !config.active_profile_id ||
      status.profile_id !== config.active_profile_id || status.error ||
      status.enabled !== Boolean(config.eq_apo_enabled)) return none;
  const row = endpointValue(status.outputs, id);
  if (!row || canonicalRenderId(row.device_id) !== id ||
      (row.available && row.apo_attached === true)) return none;
  const profile = config.profiles.find((item) => item.id === status.profile_id);
  const saved = endpointValue(profile?.output_eq, id);
  const correction = Boolean(row.correction_saved && row.correction_enabled &&
    endpointValue(config.headphone_eq, id) &&
    (config.output_eq_corrections ?? []).some((value) => canonicalRenderId(value) === id));
  return { manual: row.manual_enabled && saved?.enabled ? { ...saved, enabled: false } : null, correction };
}

/** Report verified config/attachment only, never actual sound. Empty or
 * disconnected plans cannot show the same green badge as a live attached row. */
export function independentEqBadge(status: OutputEqStatus | null): "setup" | "empty" | "unattached" | "partial" | "verified" {
  if (!status || status.scope !== "per_output" || !status.enabled || !status.installed || !status.writable || !status.file_verified || status.error) return "setup";
  const rows = Object.entries(status.outputs).filter(([id, row]) => canonicalRenderId(id) === id && canonicalRenderId(row.device_id) === id)
    .map(([, row]) => row);
  const written = (row: DeviceEqStatus) => row.manual_written || row.correction_written;
  const attached = (row: DeviceEqStatus) => row.available && row.apo_attached === true && !row.pending && !row.error;
  const confirmed = rows.some((row) => written(row) && attached(row));
  const pending = rows.some((row) => (written(row) || row.manual_enabled || row.correction_enabled) && !attached(row));
  if (confirmed) return pending ? "partial" : "verified";
  return pending ? "unattached" : "empty";
}

export function outputEqStatusIsNewer(previous: OutputEqStatus | null, next: OutputEqStatus): boolean {
  return Number.isSafeInteger(next.revision) && next.revision >= (previous?.revision ?? 0) &&
    (!previous || next.revision !== previous.revision ||
      (previous.profile_id === next.profile_id && previous.scope === next.scope && previous.enabled === next.enabled));
}

/** Adapt one target's verified file status for the existing AutoEq and graph controls.
 * This deliberately never calls the old active-default API or represents actual audible output. */
export function selectedApoStatus(status: OutputEqStatus, id: string): EqApoStatus {
  const candidate = endpointValue<DeviceEqStatus>(status.outputs, id);
  const device = canonicalRenderId(candidate?.device_id) === id ? candidate : undefined;
  const localError = device?.error ?? status.error ?? null;
  return {
    output_id: id,
    revision: status.revision,
    installed: status.installed,
    writable: status.writable,
    config_path: "",
    presets: [],
    active_device_apo_enabled: device?.available ? device.apo_attached : false,
    before: device?.before ?? false,
    correction_written: Boolean(status.file_verified && device?.available && device.apo_attached === true && device.correction_written),
    preamp_db: status.file_verified ? device?.preamp_db ?? null : null,
    error: localError,
  };
}

export function mergeOutputEqConfig(prev: AppConfig, reply: AppConfig): AppConfig {
  return {
    ...prev,
    eq_scope: reply.eq_scope,
    eq_apo_enabled: reply.eq_apo_enabled,
    headphone_eq: reply.headphone_eq,
    autoeq_dismissed: reply.autoeq_dismissed,
    output_eq_corrections: reply.output_eq_corrections,
    profiles: prev.profiles.map((profile) => {
      const updated = reply.profiles.find((item) => item.id === profile.id);
      return updated ? { ...profile, output_eq: updated.output_eq } : profile;
    }),
  };
}

export interface OutputEqController {
  status: OutputEqStatus | null;
  pending: boolean;
  error: string | null;
  refresh: (resync?: boolean) => Promise<OutputEqStatus>;
  setScope: (scope: EqScope, migration: OutputEqMigration, expectedRevision: number) => Promise<OutputEqStatus>;
  setManual: (profileId: string, deviceId: string, value: OutputEq, expectedRevision: number) => Promise<OutputEqStatus>;
  setCorrection: (profileId: string, deviceId: string, action: HeadphoneAction, expectedRevision: number) => Promise<OutputEqStatus>;
  setMaster: (enabled: boolean, profileId: string, expectedRevision: number) => Promise<OutputEqStatus>;
}

/** All independent EQ mutations carry the target and observed revision from one UI state.
 * No stale operation is silently retried against a newer context. */
export function useOutputEq({
  config, profileId, outputs, getConfigEpoch, publishReply, otherBusy, begin, end,
}: {
  config: AppConfig | null;
  profileId: string | null;
  outputs: AudioDevice[];
  getConfigEpoch: () => number;
  publishReply: (reply: AppConfig, epoch: number) => void;
  otherBusy: () => boolean;
  begin: () => void;
  end: () => void;
 }): OutputEqController {
  const scope = config?.eq_scope ?? "legacy_global";
  const master = Boolean(config?.eq_apo_enabled);
  const connected = outputs.map((device) => canonicalRenderId(device.id)).filter(Boolean).sort().join("|");
  const contextKey = scope + "|" + (profileId ?? "") + "|" + String(master) + "|" + connected;
  const context = useRef({ key: contextKey, generation: 0, scope, profileId, master });
  if (context.current.key !== contextKey) {
    context.current = { key: contextKey, generation: context.current.generation + 1, scope, profileId, master };
  }
  const [observed, setObserved] = useState<OutputEqStatus | null>(null);
  const [reconciledKey, setReconciledKey] = useState<string | null>(null);
  const latest = useRef<OutputEqStatus | null>(null);
  const busy = useRef(false);
  const mounted = useRef(false);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const accept = useCallback((status: OutputEqStatus) => {
    if (!outputEqStatusIsNewer(latest.current, status)) return false;
    latest.current = status;
    if (mounted.current) {
      setObserved(status);
      setError(null);
    }
    return true;
  }, []);
  const refresh = useCallback(async (resync = false) => {
    if (resync && (busy.current || otherBusy())) throw "eq_busy:0";
    if (resync) { busy.current = true; setPending(true); begin(); }
    const requested = context.current;
    try {
      const status = await invoke<OutputEqStatus>("get_output_eq_status", { resync });
      accept(status);
      const newest = latest.current ?? status;
      if (mounted.current && requested.generation === context.current.generation &&
          newest.scope === requested.scope && newest.profile_id === requested.profileId && newest.enabled === requested.master) {
        setReconciledKey(String(requested.generation) + ":" + requested.key);
      }
      return newest;
    } finally {
      if (resync) { busy.current = false; end(); if (mounted.current) setPending(false); }
    }
  }, [accept, begin, end, otherBusy]);

  useEffect(() => {
    mounted.current = true;
    const unlisten = listen<OutputEqStatus>("eq://output-status", (event) => {
      if (mounted.current) accept(event.payload);
    });
    void unlisten.catch((err) => { if (mounted.current) setError(String(err)); });
    return () => {
      mounted.current = false;
      void unlisten.then((release) => release()).catch(() => undefined);
    };
  }, [accept]);

  useEffect(() => {
    if (!config) return;
    let cancelled = false;
    setReconciledKey(null);
    const probe = () => {
      void refresh(false).catch((err) => {
        if (!cancelled) setError(String(err));
      });
    };
    probe();
    window.addEventListener("focus", probe);
    return () => { cancelled = true; window.removeEventListener("focus", probe); };
  }, [contextKey, Boolean(config), refresh]);

  const status = reconciledKey === String(context.current.generation) + ":" + contextKey && observed?.scope === scope &&
    observed.profile_id === profileId && observed.enabled === master ? observed : null;

  const mutate = useCallback(async (
    command: string, args: Record<string, unknown>, expectedRevision: number,
  ) => {
    if (busy.current || otherBusy()) throw "eq_busy:0";
    if (!status || !latest.current || status.revision !== expectedRevision || latest.current.revision !== expectedRevision) {
      void refresh(false).catch(() => undefined);
      throw "eq_superseded:0";
    }
    busy.current = true;
    setPending(true);
    setError(null);
    begin();
    const epoch = getConfigEpoch();
    try {
      const [reply, next] = await invoke<[AppConfig, OutputEqStatus]>(command, { ...args, expectedRevision });
      if (!accept(next)) {
        void refresh(false).catch(() => undefined);
        throw "eq_superseded:0";
      }
      publishReply(reply, epoch);
      return next;
    } catch (err) {
      // Re-read the current device/profile/scope after any rejected or indeterminate operation.
      await refresh(false).catch(() => undefined);
      throw err;
    } finally {
      busy.current = false;
      end();
      if (mounted.current) setPending(false);
    }
  }, [otherBusy, begin, end, getConfigEpoch, accept, publishReply, refresh, status]);

  return {
    status,
    pending,
    error,
    refresh,
    setScope: (next, migration, rev) => mutate("set_output_eq_scope", { scope: next, migration }, rev),
    setManual: (profile, device, value, rev) => mutate("set_output_eq_manual", { profileId: profile, deviceId: device, value }, rev),
    setCorrection: (profile, device, action, rev) => mutate("set_output_eq_correction", { profileId: profile, deviceId: device, action }, rev),
    setMaster: (enabled, profile, rev) => mutate("set_output_eq_master", { enabled, profileId: profile }, rev),
  };
}
