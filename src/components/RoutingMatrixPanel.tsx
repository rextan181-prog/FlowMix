import { ArrowRightLeft, Headphones, Layers, RotateCcw, Speaker, Save, Trash2 } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import type {
  AppChannelGroup,
  AppLanguage,
  AudioDevice,
  AudioMirrorConfig,
  AudioProfile,
  ProfileRouteMode,
  ProfileRouteState,
  ProfileRouteStatus,
  SidetoneConfig,
} from "../types/audio";
import { getDeviceDisplayName, getDistinctDeviceDisplayLabels, getShortDeviceDisplayName, t, type TranslationKey } from "../lib/i18n";
import { PeakMeterCanvas } from "./PeakMeterCanvas";
import { useAppIcon } from "../lib/iconStore";
import type { ReactNode } from "react";

interface RoutingMatrixPanelProps {
  language: AppLanguage;
  deviceAliases: Record<string, string>;
  outputs: AudioDevice[];
  defaultOutputId: string | null;
  groups: AppChannelGroup[];
  perAppRoutingSupported: boolean;
  mirrorConfig?: AudioMirrorConfig;
  sidetoneConfig?: SidetoneConfig;
  profiles: AudioProfile[];
  activeProfileId: string | null;
  routeStatuses: ProfileRouteStatus[] | null;
  sceneMutationPending: boolean;
  onSetProfileRoute: (profileId: string, appKey: string, outputDeviceId: string | null, remember: boolean) => Promise<void>;
  onSetProfileFallback: (profileId: string, outputDeviceId: string | null) => Promise<void>;
  onRouteAppOutput: (appKey: string, deviceId: string | null) => void;
}

const DEFAULT_ROUTE = "@system-default";
const ROUTE_STATE_LABELS: Record<ProfileRouteState, TranslationKey> = {
  pending: "routePending", already_set: "routeAlreadySet", applied: "routeApplied",
  restore_pending: "routeRestorePending", suppressed: "routeSuppressed", apply_failed: "routeApplyFailed",
  restore_failed: "routeRestoreFailed", indeterminate: "routeIndeterminate", unsupported: "matrixUnsupported",
};
const ROUTE_MODE_LABELS: Record<ProfileRouteMode, TranslationKey> = {
  permanent: "routePermanent", temporary: "routeTemporary", restore: "routeRestore",
};

export function rememberableAppKey(key: string): boolean {
  const clean = key.trim();
  return Boolean(clean) && !/^(?:__|input::|output::|pid:|\{)/i.test(clean) &&
    !/[\x00-\x1f]/.test(clean) && clean.length <= 512;
}

export function normalizeRememberedExe(raw: string): string {
  const clean = raw.trim().replace(/^"+|"+$/g, "");
  if (!rememberableAppKey(clean)) return "";
  const base = clean.split(/[\\/]/).pop()?.trim().toLowerCase() ?? "";
  if (!rememberableAppKey(base) || /[<>:"|?*]/.test(base)) return "";
  return base.endsWith(".exe") ? base : base + ".exe";
}

/** Empty is no selection. Explicit SystemDefault is represented by null, not by no route. */
export function chosenRouteOutput(value: string): string | null | undefined {
  return value === "" ? undefined : value === DEFAULT_ROUTE ? null : value.toLowerCase();
}

export function sameRouteOutput(a: string | null, b: string | null): boolean {
  return a === null || b === null ? a === b : a.toLowerCase() === b.toLowerCase();
}

export function routeReadbackConfirmed(status: ProfileRouteStatus): boolean {
  return (status.state === "applied" || status.state === "already_set") &&
    status.effective_known && status.observed_known &&
    sameRouteOutput(status.effective_output_id, status.observed_output_id);
}

export function RoutingMatrixPanel({
  language,
  deviceAliases,
  outputs,
  defaultOutputId,
  groups,
  perAppRoutingSupported,
  mirrorConfig,
  sidetoneConfig,
  profiles,
  activeProfileId,
  routeStatuses,
  sceneMutationPending,
  onSetProfileRoute,
  onSetProfileFallback,
  onRouteAppOutput,
}: RoutingMatrixPanelProps) {
  const outputLabels = getDistinctDeviceDisplayLabels(outputs, deviceAliases);
  const activeApps = groups.filter((g) => g.is_active && !g.is_system_service);
  const [profileId, setProfileId] = useState(activeProfileId ?? profiles[0]?.id ?? "");
  const [appKey, setAppKey] = useState("");
  const [customExe, setCustomExe] = useState("");
  const [outputChoice, setOutputChoice] = useState("");
  const [routeError, setRouteError] = useState<string | null>(null);
  const [localPending, setLocalPending] = useState(false);
  const localBusy = useRef(false);
  const busy = sceneMutationPending || localPending;
  const profile = profiles.find((item) => item.id === profileId);
  const savedRoutes = profile?.app_output_routes ?? [];
  const activeProfile = profiles.find((item) => item.id === activeProfileId);
  const chosenApp = customExe.trim() ? normalizeRememberedExe(customExe) : appKey;
  const savedEntry = savedRoutes.find((route) => route.app_key === chosenApp);
  const target = chosenRouteOutput(outputChoice);

  const routeApps = useMemo(() => {
    const known = new Map<string, string>();
    for (const app of profile?.app_settings ?? []) {
      if (rememberableAppKey(app.app_key)) known.set(app.app_key, app.app_name || app.app_key);
    }
    for (const route of profile?.app_output_routes ?? []) {
      if (!known.has(route.app_key) && rememberableAppKey(route.app_key)) known.set(route.app_key, route.app_key);
    }
    for (const app of groups) {
      if (!app.is_system_service && rememberableAppKey(app.app_key)) known.set(app.app_key, app.app_name || app.app_key);
    }
    return Array.from(known, ([key, label]) => ({ key, label })).sort((a, b) => a.label.localeCompare(b.label));
  }, [profile?.app_settings, profile?.app_output_routes, groups]);

  useEffect(() => {
    if (!profile && profiles.length) {
      setProfileId(profiles.find((item) => item.id === activeProfileId)?.id ?? profiles[0].id);
    }
  }, [profile, profiles, activeProfileId]);

  useEffect(() => {
    setOutputChoice(savedEntry ? savedEntry.output_device_id?.toLowerCase() ?? DEFAULT_ROUTE : "");
  }, [profileId, chosenApp, savedEntry?.output_device_id, Boolean(savedEntry)]);

  const performSave = async (action: () => Promise<void>) => {
    if (busy || localBusy.current) return;
    localBusy.current = true;
    setLocalPending(true);
    setRouteError(null);
    try { await action(); }
    catch (error) { setRouteError(String(error)); }
    finally { localBusy.current = false; setLocalPending(false); }
  };

  const outputName = (id: string | null): string => {
    if (id === null) return t(language, "routeSystemDefault");
    const device = outputs.find((dev) => sameRouteOutput(dev.id, id));
    return device ? (outputLabels.get(device.id) ?? device.name) : t(language, "routeSavedUnavailable");
  };
  const appName = (key: string) => routeApps.find((item) => item.key === key)?.label ?? key;
  const currentPrimary = profile?.output_device_id?.toLowerCase() ?? null;
  const currentFallback = profile?.fallback_output_device_id?.toLowerCase() ?? null;
  const validTarget = target !== undefined && (target === null || outputs.some((dev) => sameRouteOutput(dev.id, target)));

  return (
    <div className="fp-routes bg-studio-bg border border-studio-border rounded p-2.5 flex flex-col gap-2">
      <div className="flex items-center justify-between gap-2 flex-wrap">
        <div className="fp-routes-title flex items-center gap-2">
          <span className="text-[11px] font-semibold uppercase tracking-wider text-studio-text">
            {t(language, "matrixTitle")}
          </span>
          <span className="text-[10px] text-studio-muted">{t(language, "routeManualHint")}</span>
        </div>
        {!perAppRoutingSupported && (
          <span className="text-[10px] mono-num text-studio-warn border border-studio-warn/50 bg-studio-warn/10 px-1.5 py-0.5 rounded-sm">
            {t(language, "matrixUnsupported")}
          </span>
        )}
      </div>

      <div className="fp-route-scroll overflow-auto max-h-[190px] border border-studio-border rounded-sm bg-studio-bg">
        <table className="w-full border-collapse text-left text-[11px]">
          <thead className="sticky top-0 z-10 bg-studio-strip border-b border-studio-border">
            <tr>
              <th className="py-1.5 px-2.5 text-[10px] font-semibold uppercase tracking-wider text-studio-muted border-r border-studio-border min-w-[170px]">
                {t(language, "matrixAppCol")}
              </th>
              {outputs.map((dev) => {
                const baseName = getDeviceDisplayName(dev, deviceAliases);
                const fullName = outputLabels.get(dev.id) ?? baseName;
                const collision = fullName !== baseName;
                const shortName = collision ? fullName : getShortDeviceDisplayName(dev.id, dev.name, deviceAliases);
                return (
                  <th
                    key={dev.id}
                    title={fullName}
                    className={`py-1.5 px-2 text-center border-r border-studio-border/60 last:border-r-0 min-w-[96px] ${
                      dev.is_default ? "bg-studio-accent/5" : ""
                    }`}
                  >
                    <div className="flex items-center justify-center gap-1">
                      <Speaker
                        className={`w-3 h-3 shrink-0 ${
                          dev.is_default ? "text-studio-accent" : "text-studio-muted"
                        }`}
                      />
                      <span className={`mono-num text-[10px] font-semibold text-studio-text max-w-[110px] ${collision ? "whitespace-normal break-words" : "truncate"}`}>
                        {shortName}
                      </span>
                    </div>
                    {dev.is_default && (
                      <div className="text-[9px] mono-num uppercase tracking-wider text-studio-accent">
                        {t(language, "matrixDefaultTag")}
                      </div>
                    )}
                  </th>
                );
              })}
            </tr>
          </thead>

          <tbody className="divide-y divide-studio-border/60">
            {activeApps.map((group) => (
              <tr
                key={group.app_key}
                className="hover:bg-studio-strip/60 transition-colors"
              >
                <td className="py-1.5 px-2.5 border-r border-studio-border">
                  <div className="fp-route-source flex items-center justify-between gap-2">
                    <div className="flex items-center gap-1.5 min-w-0">
                      <AppIconImg
                        appKey={group.app_key}
                        inline={group.icon_base64}
                        alt=""
                        className="w-3.5 h-3.5 rounded-sm object-contain shrink-0"
                        fallback={
                          <div className="w-3.5 h-3.5 rounded-sm bg-studio-strip border border-studio-border shrink-0" />
                        }
                      />
                      <span
                        title={group.app_name}
                        className="text-[11px] font-medium text-studio-text truncate max-w-[110px]"
                      >
                        {group.app_name}
                      </span>
                      {activeProfile?.app_output_routes?.some((route) => route.app_key === group.app_key) && (
                        <span className="text-[9px] px-1 border border-studio-border bg-studio-strip rounded-sm text-studio-muted"
                          title={t(language, "routeRememberHint")}>{t(language, "routeRemembered")}</span>
                      )}
                    </div>

                    <div className="flex items-center gap-1 shrink-0">
                      <PeakMeterCanvas
                        source="group"
                        sourceKey={group.app_key}
                        orientation="horizontal"
                        muted={group.is_muted}
                        clipTooltip={t(language, "clipTip")}
                        className="w-10 h-2.5 border border-studio-border rounded-sm"
                      />
                      {perAppRoutingSupported && (
                        <button
                          type="button"
                          onClick={() => onRouteAppOutput(group.app_key, null)}
                          title={t(language, "resetDefaultOut")}
                          aria-label={t(language, "resetDefaultOut") + ": " + group.app_name}
                          className="p-0.5 text-studio-muted hover:text-studio-accent"
                        >
                          <RotateCcw className="w-2.5 h-2.5" />
                        </button>
                      )}
                    </div>
                  </div>
                </td>

                {outputs.map((dev) => {
                  const routedHere = group.device_id === dev.id;
                  return (
                    <td
                      key={dev.id}
                      className={`py-1 px-2 text-center border-r border-studio-border/40 last:border-r-0 ${
                        dev.is_default ? "bg-studio-accent/[0.03]" : ""
                      }`}
                    >
                      <button
                        type="button"
                        disabled={!perAppRoutingSupported}
                        onClick={() => {
                          if (!perAppRoutingSupported) return;
                          const target =
                            routedHere && !dev.is_default
                              ? null
                              : dev.is_default
                                ? null
                                : dev.id;
                          onRouteAppOutput(group.app_key, target);
                        }}
                        title={group.app_name + " → " + (outputLabels.get(dev.id) ?? dev.name) + (routedHere ? " (" + t(language, "routeObservedAudio") + ")" : "")}
                        aria-label={group.app_name + " → " + (outputLabels.get(dev.id) ?? dev.name)}
                        aria-pressed={routedHere}
                        className={`w-6 h-5 mx-auto inline-flex items-center justify-center rounded-sm border transition-colors ${
                          routedHere
                            ? "bg-studio-accent/10 border-studio-accent text-studio-accent"
                            : perAppRoutingSupported
                              ? "bg-studio-bg border-studio-border/70 text-transparent hover:border-studio-accent/60 hover:text-studio-dim"
                              : "bg-studio-bg border-studio-border/40 text-transparent cursor-default"
                        }`}
                      >
                        <span
                          className={`w-2 h-2 rounded-sm ${
                            routedHere ? "bg-studio-accent" : "bg-current"
                          }`}
                        />
                      </button>
                    </td>
                  );
                })}
              </tr>
            ))}

            {mirrorConfig?.enabled && (
              <tr className="bg-studio-strip/30">
                <td className="py-1.5 px-2.5 border-r border-studio-border">
                  <div className="flex items-center gap-1.5">
                    <Layers className="w-3.5 h-3.5 text-studio-green shrink-0" />
                    <span className="text-[11px] font-medium text-studio-text">
                      {t(language, "matrixMirrorRow")}
                    </span>
                  </div>
                </td>
                {outputs.map((dev) => {
                  const isSrc =
                    (mirrorConfig.source_device_id ?? defaultOutputId) === dev.id;
                  const isDst = mirrorConfig.target_device_id === dev.id;
                  return (
                    <td
                      key={dev.id}
                      className="py-1 px-2 text-center border-r border-studio-border/40 last:border-r-0"
                    >
                      {isSrc && (
                        <span className="inline-block px-1.5 py-0.5 text-[9px] mono-num font-semibold rounded-sm bg-studio-accent/10 border border-studio-accent text-studio-accent">
                          SRC
                        </span>
                      )}
                      {isDst && (
                        <span className="inline-block px-1.5 py-0.5 text-[9px] mono-num font-semibold rounded-sm bg-studio-green/10 border border-studio-green text-studio-green ml-0.5">
                          MIR
                        </span>
                      )}
                    </td>
                  );
                })}
              </tr>
            )}

            {sidetoneConfig?.enabled && (
              <tr className="bg-studio-strip/30">
                <td className="py-1.5 px-2.5 border-r border-studio-border">
                  <div className="flex items-center gap-1.5">
                    <Headphones className="w-3.5 h-3.5 text-studio-warn shrink-0" />
                    <span className="text-[11px] font-medium text-studio-text">
                      {t(language, "matrixSidetoneRow")}
                    </span>
                  </div>
                </td>
                {outputs.map((dev) => {
                  const isMon =
                    (sidetoneConfig.output_device_id ?? defaultOutputId) === dev.id;
                  return (
                    <td
                      key={dev.id}
                      className="py-1 px-2 text-center border-r border-studio-border/40 last:border-r-0"
                    >
                      {isMon && (
                        <span className="inline-flex items-center gap-0.5 px-1.5 py-0.5 text-[9px] mono-num font-semibold rounded-sm bg-studio-warn/10 border border-studio-warn text-studio-warn">
                          <ArrowRightLeft className="w-2.5 h-2.5" />
                          MON
                        </span>
                      )}
                    </td>
                  );
                })}
              </tr>
            )}
          </tbody>
        </table>
      </div>

      <section className="fp-route-memory rounded border border-studio-border bg-studio-strip/40 p-2.5 flex flex-col gap-2">
        <h3 className="flex items-center gap-1.5 font-semibold text-xs text-studio-text">
          <Save className="w-3.5 h-3.5 text-studio-accent" aria-hidden="true" />
          {t(language, "routeMemoryTitle")}
        </h3>
        <p className="text-[11px] text-studio-muted">{t(language, "routeRememberHint")}</p>
        <div className="fp-route-fields grid gap-2 sm:grid-cols-2 lg:grid-cols-3 text-[11px] text-studio-muted">
          <label className="flex flex-col gap-1 min-w-0">
            {t(language, "gameProfile")}
            <select value={profileId} disabled={busy}
              onChange={(event) => {
                setProfileId(event.target.value);
                setAppKey(""); setCustomExe(""); setOutputChoice("");
              }}
              className="min-w-0 px-2 py-1 bg-studio-bg border border-studio-border rounded-sm text-studio-text">
              <option value="" disabled>{t(language, "gameChooseProfile")}</option>
              {profiles.map((item) => <option key={item.id} value={item.id}>{item.name}{item.id === activeProfileId ? " · " + t(language, "routeCurrentProfile") : ""}</option>)}
            </select>
          </label>
          <label className="flex flex-col gap-1 min-w-0">
            {t(language, "routeChooseApp")}
            <select value={appKey} disabled={busy || !profile}
              onChange={(event) => { setAppKey(event.target.value); setCustomExe(""); }}
              className="min-w-0 px-2 py-1 bg-studio-bg border border-studio-border rounded-sm text-studio-text">
              <option value="">{t(language, "routeChooseApp")}</option>
              {routeApps.map((item) => <option key={item.key} value={item.key}>{item.label} · {item.key}</option>)}
            </select>
          </label>
          <label className="flex flex-col gap-1 min-w-0">
            {t(language, "routeCustomExe")}
            <input type="text" spellCheck={false} maxLength={200} disabled={busy || !profile}
              value={customExe} onChange={(event) => { setCustomExe(event.target.value); setAppKey(""); }}
              placeholder="discord.exe"
              className="min-w-0 px-2 py-1 bg-studio-bg border border-studio-border rounded-sm text-studio-text mono-num" />
          </label>
          <label className="flex flex-col gap-1 min-w-0">
            {t(language, "routeRememberOutput")}
            <select value={outputChoice} disabled={busy || !chosenApp || !profile}
              onChange={(event) => setOutputChoice(event.target.value)}
              className="min-w-0 px-2 py-1 bg-studio-bg border border-studio-border rounded-sm text-studio-text">
              <option value="">{t(language, "routeChooseOutput")}</option>
              <option value={DEFAULT_ROUTE}>{t(language, "routeSystemDefault")}</option>
              {savedEntry?.output_device_id && !outputs.some((dev) => sameRouteOutput(dev.id, savedEntry.output_device_id)) &&
                <option value={savedEntry.output_device_id.toLowerCase()} disabled>{t(language, "routeSavedUnavailable")}</option>}
              {outputs.map((dev) => <option key={dev.id} value={dev.id.toLowerCase()}>{(outputLabels.get(dev.id) ?? dev.name)}</option>)}
            </select>
          </label>
          <div className="flex items-end gap-1.5 flex-wrap">
            <button type="button" disabled={busy || !profile || !rememberableAppKey(chosenApp) || !validTarget}
              onClick={() => {
                if (profile && target !== undefined) void performSave(() => onSetProfileRoute(profile.id, chosenApp, target, true));
              }}
              className="px-2 py-1 rounded-sm border border-studio-accent bg-studio-accent/15 text-studio-text font-semibold disabled:opacity-50">
              {t(language, "routeRemember")}
            </button>
            <button type="button" disabled={busy || !profile || !savedEntry}
              onClick={() => { if (profile) void performSave(() => onSetProfileRoute(profile.id, chosenApp, null, false)); }}
              className="px-2 py-1 rounded-sm border border-studio-border bg-studio-bg text-studio-muted hover:text-studio-danger disabled:opacity-50">
              {t(language, "routeForget")}
            </button>
          </div>
          <label className="flex flex-col gap-1 min-w-0">
            {t(language, "gameFallback")}
            <select value={currentFallback ?? ""} disabled={busy || !profile || !currentPrimary}
              onChange={(event) => {
                const next = event.target.value || null;
                if (profile) void performSave(() => onSetProfileFallback(profile.id, next));
              }}
              className="min-w-0 px-2 py-1 bg-studio-bg border border-studio-border rounded-sm text-studio-text disabled:opacity-60">
              <option value="">{t(language, "gameNoFallback")}</option>
              {currentFallback && !outputs.some((dev) => sameRouteOutput(dev.id, currentFallback)) &&
                <option value={currentFallback} disabled>{t(language, "routeSavedUnavailable")}</option>}
              {outputs.filter((dev) => !sameRouteOutput(dev.id, currentPrimary)).map((dev) =>
                <option key={dev.id} value={dev.id.toLowerCase()}>{(outputLabels.get(dev.id) ?? dev.name)}</option>)}
            </select>
            <span className="text-[10px] text-studio-dim break-words">
              {currentPrimary ? t(language, "gameStoredPrimary") + ": " + outputName(currentPrimary) : t(language, "gameFallbackNeedsPrimary")}
            </span>
          </label>
        </div>

        <div className="rounded border border-studio-border bg-studio-bg max-h-32 overflow-auto divide-y divide-studio-border/60">
          {savedRoutes.length === 0 ? <p className="p-2 text-[11px] text-studio-muted">{t(language, "routeNoSaved")}</p> :
            savedRoutes.map((entry) => (
              <div key={entry.app_key} className="fp-saved-route flex items-center justify-between gap-2 px-2 py-1.5 flex-wrap">
                <div className="min-w-0 flex-1 text-[11px] text-studio-text break-words">
                  {appName(entry.app_key)} → {outputName(entry.output_device_id)}
                  <span className="ml-1.5 text-[10px] text-studio-muted">
                    {activeApps.some((item) => item.app_key === entry.app_key) ? t(language, "routeAudioSessionSeen") : t(language, "routeDormant")}
                  </span>
                </div>
                <div className="flex items-center gap-2 text-[11px]">
                  <button type="button" disabled={busy || !profile} className="text-studio-muted hover:text-studio-accent disabled:opacity-50"
                    onClick={() => { setAppKey(entry.app_key); setCustomExe(""); }}>{t(language, "routeEdit")}</button>
                  <button type="button" disabled={busy || !profile} className="text-studio-muted hover:text-studio-danger disabled:opacity-50"
                    title={t(language, "routeForget")} aria-label={t(language, "routeForget") + ": " + appName(entry.app_key)}
                    onClick={() => { if (profile) void performSave(() => onSetProfileRoute(profile.id, entry.app_key, null, false)); }}>
                    <Trash2 className="w-3.5 h-3.5" aria-hidden="true" />
                  </button>
                </div>
              </div>
            ))}
        </div>
        {busy && <p role="status" className="text-[11px] text-studio-muted">{t(language, "gameSaving")}</p>}
        {routeError && <p role="alert" className="text-[11px] text-studio-warn break-words">{routeError}</p>}
      </section>

      <section className="rounded border border-studio-border bg-studio-bg p-2.5 flex flex-col gap-1.5">
        <h3 className="text-xs font-semibold text-studio-text">{t(language, "routeEngineTitle")}</h3>
        <p className="text-[10px] text-studio-muted">{t(language, "routePolicyHint")}</p>
        {routeStatuses === null ? <p className="text-[11px] text-studio-muted">{t(language, "gameUnknownStatus")}</p> :
          !routeStatuses.length ? <p className="text-[11px] text-studio-muted">{t(language, "routeNoStatus")}</p> :
            <div className="max-h-40 overflow-auto rounded-sm border border-studio-border divide-y divide-studio-border/60">
              {routeStatuses.map((status, index) => (
                <div key={status.mode + ":" + status.app_key + ":" + index} className="px-2 py-1.5 text-[11px] text-studio-muted">
                  <div className="flex flex-wrap gap-2 items-center">
                    <span className="text-studio-text font-semibold break-words">{appName(status.app_key)}</span>
                    <span>{t(language, ROUTE_MODE_LABELS[status.mode] ?? "gameUnknownStatus")}</span>
                    <span className={routeReadbackConfirmed(status) ? "text-studio-green" : "text-studio-warn"}>
                      {t(language, (status.state === "applied" || status.state === "already_set") && !routeReadbackConfirmed(status)
                        ? "routeIndeterminate" : ROUTE_STATE_LABELS[status.state] ?? "gameUnknownStatus")}
                    </span>
                  </div>
                  <p className="mt-0.5 break-words">
                    {t(language, "routeRequested")}: {outputName(status.requested_output_id)}
                    {" · "}{t(language, "routeEffective")}: {!status.effective_known ? t(language, "routeUnknown") :
                      status.requested_output_id !== null && status.effective_output_id === null
                        ? t(language, "routeFallbackDefault") : outputName(status.effective_output_id)}
                    {" · "}{t(language, "routeObserved")}: {status.observed_known
                      ? outputName(status.observed_output_id) : t(language, "routeUnknown")}
                  </p>
                </div>
              ))}
            </div>}
      </section>
    </div>
  );
}

/** App icon from the snapshot or the shared icon cache (events no longer carry icons). */
function AppIconImg({
  appKey,
  inline,
  alt,
  className,
  fallback,
}: {
  appKey: string;
  inline?: string | null;
  alt: string;
  className: string;
  fallback: ReactNode;
}) {
  const icon = useAppIcon(appKey, inline);
  return icon ? (
    <img src={icon} alt={alt} className={className} draggable={false} />
  ) : (
    <>{fallback}</>
  );
}
