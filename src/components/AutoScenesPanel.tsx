import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Clock, Gamepad2, Plus, RefreshCw, Trash2, X } from "lucide-react";
import type {
  AppChannelGroup,
  AppLanguage,
  AudioDevice,
  AudioProfile,
  AutoSceneConfig,
  AutoSceneRule,
  GameModeConfig,
  GameModePhase,
  GameModeReason,
  GameModeStatus,
  GameProcessStatus,
  RunningProcessInfo,
  ScheduleConfig,
  ScheduleRule,
} from "../types/audio";
import { getDistinctDeviceDisplayLabels, t, tr, type TranslationKey } from "../lib/i18n";

interface AutoScenesPanelProps {
  language: AppLanguage;
  config: AutoSceneConfig;
  schedule: ScheduleConfig;
  profiles: AudioProfile[];
  groups: AppChannelGroup[];
  activeProfileId: string | null;
  outputs: AudioDevice[];
  deviceAliases: Record<string, string>;
  gameStatus: GameModeStatus | null;
  sceneMutationPending: boolean;
  onDismissGame: (process: GameProcessStatus) => Promise<void>;
  onSetProfileFallback: (profileId: string, outputDeviceId: string | null) => Promise<void>;
  onSave: (next: AutoSceneConfig) => Promise<void>;
  onSaveSchedule: (next: ScheduleConfig) => Promise<void>;
}

const GAME_PHASE_LABELS: Record<GameModePhase, TranslationKey> = {
  idle: "gameIdle", pending: "gamePending", entering: "gameEntering",
  active: "gameActive", restoring: "gameRestoring", suppressed: "gameSuppressed",
};

const GAME_REASON_LABELS: Record<GameModeReason, TranslationKey> = {
  idle: "gameReasonIdle", disabled: "gameReasonDisabled", profile_missing: "gameReasonProfileMissing",
  no_candidate: "gameReasonNoCandidate", confirming: "gameReasonConfirming", detected: "gameReasonDetected",
  already_selected: "gameReasonAlreadySelected", process_exited: "gameReasonProcessExited",
  user_excluded: "gameReasonUserExcluded", preference_changed: "gameReasonPreferenceChanged",
  higher_priority: "gameReasonHigherPriority", manual_override: "gameReasonManualOverride",
  previous_profile_missing: "gameReasonPreviousMissing", apply_failed: "gameReasonApplyFailed",
  restore_failed: "gameReasonRestoreFailed", restored: "gameReasonRestored",
  recovery_pending: "gameReasonRecoveryPending",
};

/** A backend report from a former target cannot describe a newly selected/disabled mode. */
export function gameStatusIsCurrent(
  config: AutoSceneConfig, activeProfileId: string | null, status: GameModeStatus | null,
): boolean {
  if (!status) return false;
  if (status.phase !== "active" && status.phase !== "pending" && status.phase !== "entering") return true;
  return Boolean(config.enabled && config.game_mode?.enabled && config.game_mode.profile_id &&
    status.profile_id === config.game_mode.profile_id &&
    (status.phase !== "active" || status.profile_id === activeProfileId));
}

/** A backend Active+ApplyFailed can retain ownership only to restore later; never
 * present that internal state as successful profile application. */
export function gameStatusConfirmedActive(
  config: AutoSceneConfig, activeProfileId: string | null, status: GameModeStatus | null,
): boolean {
  return gameStatusIsCurrent(config, activeProfileId, status) && status?.phase === "active" &&
    (status.reason === "detected" || status.reason === "already_selected");
}

export function canDismissGame(status: GameModeStatus | null): boolean {
  return Boolean(status?.process && (status.phase === "pending" || status.phase === "entering" || status.phase === "active"));
}

export function canEnableGame(config: AutoSceneConfig, profiles: AudioProfile[]): boolean {
  return config.enabled && Boolean(config.game_mode?.profile_id &&
    profiles.some((profile) => profile.id === config.game_mode?.profile_id));
}

function normalizeExe(raw: string): string {
  const trimmed = raw.trim().replace(/^"+|"+$/g, "");
  if (!trimmed) return "";
  const base = trimmed.split(/[\\/]/).pop() ?? trimmed;
  const lower = base.toLowerCase();
  return lower.endsWith(".exe") ? lower : `${lower}.exe`;
}

export function AutoScenesPanel({
  language,
  config,
  schedule,
  profiles,
  groups,
  activeProfileId,
  outputs,
  deviceAliases,
  gameStatus,
  sceneMutationPending,
  onDismissGame,
  onSetProfileFallback,
  onSave,
  onSaveSchedule,
}: AutoScenesPanelProps) {
  const outputLabels = getDistinctDeviceDisplayLabels(outputs, deviceAliases);
  const [processes, setProcesses] = useState<RunningProcessInfo[]>([]);
  const [selectedExe, setSelectedExe] = useState("");
  const [customExe, setCustomExe] = useState("");
  const [selectedProfileId, setSelectedProfileId] = useState(
    profiles[0]?.id ?? "gaming"
  );
  const [schedTime, setSchedTime] = useState("23:00");
  const [schedProfileId, setSchedProfileId] = useState(
    profiles.find((p) => p.id === "focus")?.id ?? profiles[0]?.id ?? "gaming"
  );
  const [loadingProcs, setLoadingProcs] = useState(false);
  const [sceneError, setSceneError] = useState<string | null>(null);
  const [excludedExe, setExcludedExe] = useState("");
  const localBusy = useRef(false);
  const [localPending, setLocalPending] = useState(false);
  const busy = sceneMutationPending || localPending;
  // A deleted draft selection is not a request to switch to another profile.
  const ruleTarget = profiles.some((profile) => profile.id === selectedProfileId) ? selectedProfileId : "";
  const scheduleTarget = profiles.some((profile) => profile.id === schedProfileId) ? schedProfileId : "";
  const game: GameModeConfig = config.game_mode ?? { enabled: false, profile_id: null, excluded_exes: [] };
  const gameProfile = profiles.find((p) => p.id === game.profile_id);
  const primaryId = gameProfile?.output_device_id?.toLowerCase() ?? null;
  const gamePrimary = outputs.find((dev) => dev.id.toLowerCase() === primaryId);
  const gameFallback = gameProfile?.fallback_output_device_id?.toLowerCase() ?? "";
  const activeStatusStale = !gameStatusIsCurrent(config, activeProfileId, gameStatus);
  const gameConfirmedActive = gameStatusConfirmedActive(config, activeProfileId, gameStatus);
  const failedActive = gameStatus?.phase === "active" && gameStatus.reason === "apply_failed" &&
    config.enabled && game.enabled && gameStatus.profile_id === game.profile_id;
  const canEnable = canEnableGame(config, profiles);
  const withSceneAction = async (action: () => Promise<void>) => {
    if (busy || localBusy.current) return;
    localBusy.current = true;
    setLocalPending(true);
    setSceneError(null);
    try { await action(); }
    catch (error) { setSceneError(String(error)); }
    finally { localBusy.current = false; setLocalPending(false); }
  };
  const submitConfig = (next: AutoSceneConfig) => withSceneAction(() => onSave(next));
  const submitSchedule = (next: ScheduleConfig) => { void withSceneAction(() => onSaveSchedule(next)); };
  const updateGame = (next: GameModeConfig) => submitConfig({ ...config, game_mode: next });
  const addExclusion = async () => {
    const normalized = normalizeExe(excludedExe);
    if (!normalized || game.excluded_exes.includes(normalized)) return;
    await withSceneAction(async () => {
      await onSave({ ...config, game_mode: { ...game, excluded_exes: [...game.excluded_exes, normalized] } });
      setExcludedExe("");
    });
  };

  const refreshProcesses = async () => {
    setLoadingProcs(true);
    try {
      const list = await invoke<RunningProcessInfo[]>("list_running_processes");
      setProcesses(list);
    } catch (error) {
      setSceneError(String(error));
    } finally {
      setLoadingProcs(false);
    }
  };

  useEffect(() => {
    void refreshProcesses();
  }, []);

  const runningSet = new Set(processes.map((p) => p.exe_name.toLowerCase()));
  for (const g of groups) {
    if (g.is_active && g.exe_path) {
      const base = g.exe_path.split(/[\\/]/).pop()?.toLowerCase();
      if (base) runningSet.add(base);
    }
  }

  const addRule = (exeCandidate?: string) => {
    const exe = normalizeExe(exeCandidate ?? (customExe.trim() || selectedExe));
    if (!exe || !ruleTarget) return;
    const rule: AutoSceneRule = {
      id: `rule-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
      exe_name: exe,
      profile_id: ruleTarget,
      enabled: true,
    };
    void withSceneAction(async () => {
      await onSave({ ...config, rules: [...config.rules, rule] });
      setCustomExe("");
      setSelectedExe("");
    });
  };

  const toggleRule = (id: string, enabled: boolean) => {
    void submitConfig({
      ...config,
      rules: config.rules.map((r) => (r.id === id ? { ...r, enabled } : r)),
    });
  };

  const updateRuleProfile = (id: string, profile_id: string) => {
    void submitConfig({
      ...config,
      rules: config.rules.map((r) => (r.id === id ? { ...r, profile_id } : r)),
    });
  };

  const deleteRule = (id: string) => {
    void submitConfig({
      ...config,
      rules: config.rules.filter((r) => r.id !== id),
    });
  };

  // Merge active mixer audio apps at the top of the quick process list.
  const audioExeNames = Array.from(
    new Set(
      groups
        .filter((g) => g.is_active && g.exe_path)
        .map((g) => g.exe_path.split(/[\\/]/).pop()!.toLowerCase())
    )
  );

  const addScheduleRule = () => {
    const cleanTime = schedTime.trim();
    if (!scheduleTarget || !/^\d{2}:\d{2}$/.test(cleanTime)) return;
    const rule: ScheduleRule = {
      id: `sched-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
      time_hhmm: cleanTime,
      profile_id: scheduleTarget,
      enabled: true,
    };
    submitSchedule({
      ...schedule,
      enabled: true,
      rules: [...schedule.rules, rule],
    });
  };

  return (
    <div className="fp-scenes grid grid-cols-1 lg:grid-cols-12 gap-2.5 text-xs">
      <section className="fp-game lg:col-span-12 rounded border border-studio-border bg-studio-bg p-2.5 flex flex-col gap-2">
        <div className="flex items-start justify-between gap-2 flex-wrap">
          <div className="min-w-0 flex-1">
            <h3 className="flex gap-1.5 items-center font-semibold text-studio-text">
              <Gamepad2 className="w-4 h-4 text-studio-accent" aria-hidden="true" />
              {t(language, "gameTitle")}
            </h3>
            <p className="text-[11px] text-studio-muted mt-0.5">{t(language, "gameDescription")}</p>
          </div>
          <label className="flex items-center gap-2 cursor-pointer text-xs">
            <input type="checkbox" className="accent-studio-accent" checked={game.enabled}
              disabled={busy || (!game.enabled && !canEnable)}
              onChange={(event) => void updateGame({ ...game, enabled: event.target.checked })} />
            {game.enabled ? t(language, "gameOptedIn") : t(language, "gameOptIn")}
          </label>
        </div>

        <div className="grid grid-cols-1 md:grid-cols-2 gap-2">
          <label className="flex flex-col gap-1 text-[11px] text-studio-muted">
            {t(language, "gameProfile")}
            <select value={game.profile_id ?? ""} disabled={busy}
              onChange={(event) => void updateGame({ ...game, profile_id: event.target.value || null })}
              className="min-w-0 px-2 py-1 bg-studio-strip border border-studio-border rounded-sm text-studio-text">
              <option value="" disabled={game.enabled}>{t(language, "gameChooseProfile")}</option>
              {game.profile_id && !gameProfile && <option value={game.profile_id} disabled>{t(language, "gameReasonProfileMissing")}</option>}
              {profiles.map((profile) => <option key={profile.id} value={profile.id}>{profile.name}</option>)}
            </select>
          </label>
          <div className="flex flex-col gap-1 text-[11px] text-studio-muted">
            <label className="contents">
              {t(language, "gameFallback")}
              <select value={gameFallback}
                disabled={busy || !gameProfile?.output_device_id}
                onChange={(event) => {
                  const value = event.target.value || null;
                  if (gameProfile) void withSceneAction(() => onSetProfileFallback(gameProfile.id, value));
                }}
                className="min-w-0 px-2 py-1 bg-studio-strip border border-studio-border rounded-sm text-studio-text disabled:opacity-60">
                <option value="">{t(language, "gameNoFallback")}</option>
                {gameFallback && !outputs.some((dev) => dev.id.toLowerCase() === gameFallback) &&
                  <option value={gameFallback} disabled>{t(language, "routeSavedUnavailable")}</option>}
                {outputs.filter((dev) => dev.id.toLowerCase() !== primaryId).map((dev) =>
                  <option key={dev.id} value={dev.id.toLowerCase()}>{outputLabels.get(dev.id)}</option>
                )}
              </select>
            </label>
            <p className="text-[10px] text-studio-dim break-words">
              {gameProfile?.output_device_id
                ? t(language, "gameStoredPrimary") + ": " + (gamePrimary ? (outputLabels.get(gamePrimary.id) ?? gamePrimary.name) : t(language, "routeSavedUnavailable"))
                : t(language, "gameFallbackNeedsPrimary")}
            </p>
          </div>
        </div>

        {!config.enabled && <p className="text-[11px] text-studio-warn">{t(language, "gameMasterDisabled")}</p>}
        {!gameProfile && <p className="text-[11px] text-studio-warn">{t(language, "gameChooseFirst")}</p>}
        <div className="rounded border border-studio-border bg-studio-strip/50 px-2 py-1.5 flex items-center justify-between gap-2 flex-wrap">
          <div className="min-w-0 flex-1 text-[11px]" role="status" aria-live="polite">
            <span className={"font-semibold " + (!busy && gameConfirmedActive ? "text-studio-green" :
              busy || activeStatusStale || failedActive || ["pending", "entering", "restoring", "suppressed", "active"].includes(gameStatus?.phase ?? "") ? "text-studio-warn" : "text-studio-muted")}>
              {busy ? t(language, "gameSaving") : gameStatus && !activeStatusStale && (gameStatus.phase !== "active" || gameConfirmedActive)
                ? t(language, GAME_PHASE_LABELS[gameStatus.phase] ?? "gameUnknownStatus") : t(language, "gameUnknownStatus")}
            </span>
            {gameStatus && (!activeStatusStale || failedActive) && (
              <span className="ml-1.5 text-studio-muted break-words">
                {t(language, GAME_REASON_LABELS[gameStatus.reason] ?? "gameUnknownStatus")}
                {gameStatus.process ? " · " + gameStatus.process.exe_name : ""}
                {gameStatus.profile_id ? " → " + (profiles.find((p) => p.id === gameStatus.profile_id)?.name ?? t(language, "gameReasonProfileMissing")) : ""}
                {gameStatus.phase === "pending" && Number.isFinite(gameStatus.elapsed_ms)
                  ? " · " + (gameStatus.elapsed_ms / 1000).toFixed(1) + " s" : ""}
              </span>
            )}
          </div>
          {!activeStatusStale && canDismissGame(gameStatus) && gameStatus?.process && (
            <button type="button" disabled={busy} className="rounded-sm border border-studio-warn/60 bg-studio-warn/10 text-studio-warn px-2 py-1 text-[11px] disabled:opacity-50"
              onClick={() => { const process = gameStatus.process; if (process) void withSceneAction(() => onDismissGame(process)); }}>
              {t(language, "gameNotGame")}
            </button>
          )}
        </div>

        <div className="flex flex-col gap-1 text-[11px]">
          <p className="text-studio-muted">{t(language, "gameBuiltInExclusions")}</p>
          <label className="flex items-center gap-1.5 flex-wrap">
            <span className="text-studio-muted">{t(language, "gameUserExclusions")}</span>
            <input type="text" spellCheck={false} maxLength={200} disabled={busy}
              value={excludedExe} onChange={(event) => setExcludedExe(event.target.value)}
              onKeyDown={(event) => { if (event.key === "Enter") void addExclusion(); }}
              placeholder="example.exe"
              className="min-w-[130px] flex-1 max-w-[220px] rounded-sm bg-studio-strip border border-studio-border px-2 py-1 mono-num text-studio-text" />
            <button type="button" disabled={busy || !normalizeExe(excludedExe) || game.excluded_exes.includes(normalizeExe(excludedExe))}
              className="px-2 py-1 border border-studio-border bg-studio-strip rounded-sm text-studio-muted hover:text-studio-text disabled:opacity-50"
              onClick={() => void addExclusion()}>{t(language, "gameAddExclusion")}</button>
          </label>
          {!!game.excluded_exes.length && <ul className="flex flex-wrap gap-1 max-h-20 overflow-y-auto">
            {game.excluded_exes.map((exe) => <li key={exe} className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-sm border border-studio-border bg-studio-strip min-w-0">
              <span className="mono-num break-all">{exe}</span>
              <button type="button" disabled={busy} aria-label={t(language, "gameRemoveExclusion") + ": " + exe}
                title={t(language, "gameRemoveExclusion")} className="text-studio-muted hover:text-studio-danger disabled:opacity-50"
                onClick={() => void updateGame({ ...game, excluded_exes: game.excluded_exes.filter((entry) => entry !== exe) })}>
                <X className="w-3 h-3" aria-hidden="true" />
              </button>
            </li>)}
          </ul>}
        </div>
        {sceneError && <p role="alert" className="text-[11px] text-studio-warn break-words">{sceneError}</p>}
      </section>
      <div className="fp-auto lg:col-span-7 flex flex-col gap-2">
        {/* Top Controls: Master Switch + 2-Click Rule Adder */}
      <div className="flex flex-wrap items-center justify-between gap-2 bg-studio-bg border border-studio-border rounded px-2.5 py-2">
        <div className="fp-rule-toggle flex items-center gap-2">
          <div className="inline-flex items-center bg-studio-strip border border-studio-border rounded p-0.5">
            <button
              type="button"
              disabled={busy}
              onClick={() => void submitConfig({ ...config, enabled: false })}
              className={`px-2 py-0.5 rounded-sm text-[10px] mono-num font-semibold border ${
                !config.enabled
                  ? "bg-studio-active border-studio-dim text-studio-muted"
                  : "border-transparent text-studio-dim hover:text-studio-muted"
              }`}
            >
              {t(language, "rulesBypassed")}
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => void submitConfig({ ...config, enabled: true })}
              className={`inline-flex items-center gap-1.5 px-2 py-0.5 rounded-sm text-[10px] mono-num font-semibold border ${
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
              <span>{t(language, "rulesOn")}</span>
            </button>
          </div>
          <span className="text-[11px] text-studio-dim hidden sm:inline">
            {t(language, "rulesPollHint")}
          </span>
        </div>

        <div className="fp-rule-add flex flex-wrap items-center gap-1.5">
          <select
            value={selectedExe}
            onChange={(e) => {
              setSelectedExe(e.target.value);
              if (e.target.value) setCustomExe("");
            }}
            className="bg-studio-strip border border-studio-border rounded px-2 py-1 text-xs text-studio-text max-w-[190px]"
          >
            <option value="">{t(language, "rulesPickExe")}</option>
            {audioExeNames.length > 0 && (
              <optgroup label={t(language, "rulesActiveAudio")}>
                {audioExeNames.map((exe) => (
                  <option key={`aud-${exe}`} value={exe}>
                    {exe}
                  </option>
                ))}
              </optgroup>
            )}
            <optgroup label={t(language, "rulesRunningProcs")}>
              {processes.map((p) => (
                <option key={p.exe_name} value={p.exe_name}>
                  {p.exe_name}
                </option>
              ))}
            </optgroup>
          </select>

          <button
            type="button"
            onClick={() => void refreshProcesses()}
            title={tr(language, "Refresh running process list", "Обновить список процессов")}
            className="p-1 bg-studio-strip border border-studio-border rounded text-studio-muted hover:text-studio-text"
          >
            <RefreshCw className={`w-3.5 h-3.5 ${loadingProcs ? "animate-spin" : ""}`} />
          </button>

          <input
            type="text"
            value={customExe}
            onChange={(e) => {
              setCustomExe(e.target.value);
              if (e.target.value) setSelectedExe("");
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter") addRule();
            }}
            placeholder={t(language, "rulesPlaceholderExe")}
            className="w-56 bg-studio-strip border border-studio-border rounded px-2 py-1 text-xs mono-num text-studio-text focus:outline-none focus:border-studio-accent"
          />

          <span className="text-studio-dim text-[11px]">→</span>

          <select
            value={ruleTarget}
            disabled={busy}
            onChange={(e) => setSelectedProfileId(e.target.value)}
            className="bg-studio-strip border border-studio-border rounded px-2 py-1 text-xs text-studio-text"
          >
            <option value="" disabled>{t(language, "gameChooseProfile")}</option>
            {profiles.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </select>

          <button
            type="button"
            onClick={() => addRule()}
            disabled={busy || !ruleTarget || (!selectedExe && !customExe.trim())}
            className="inline-flex items-center gap-1 px-2.5 py-1 bg-studio-accent disabled:opacity-40 text-on-accent font-semibold rounded text-[11px]"
          >
            <Plus className="w-3 h-3" />
            <span>{t(language, "rulesBindBtn")}</span>
          </button>
        </div>
      </div>

      {/* Rules Table */}
      <div className="fp-bindings fp-rules bg-studio-bg border border-studio-border rounded overflow-x-auto max-h-36 overflow-y-auto">
        {config.rules.length === 0 ? (
          <div className="px-3 py-4 text-center text-studio-dim text-[11px]">
            {t(language, "rulesEmpty")}
          </div>
        ) : (
          <table className="w-full text-left border-collapse">
            <thead>
              <tr className="border-b border-studio-border text-[10px] uppercase tracking-wider text-studio-dim bg-studio-strip">
                <th className="py-1.5 px-2.5 w-12">{t(language, "rulesColOn")}</th>
                <th className="py-1.5 px-2.5">{t(language, "rulesColExe")}</th>
                <th className="py-1.5 px-2.5 w-48">{t(language, "rulesColScene")}</th>
                <th className="py-1.5 px-2.5 w-28">{t(language, "rulesColState")}</th>
                <th className="py-1.5 px-2.5 w-10"></th>
              </tr>
            </thead>
            <tbody>
              {config.rules.map((r) => {
                const isRunning = runningSet.has(normalizeExe(r.exe_name));
                const isMatched = config.active_rule_id === r.id;
                return (
                  <tr key={r.id} className="border-b border-studio-border/60 last:border-b-0">
                    <td data-col={t(language, "rulesColOn")} className="py-1.5 px-2.5">
                      <input
                        type="checkbox"
                        checked={r.enabled}
                        disabled={busy}
                        onChange={(e) => toggleRule(r.id, e.target.checked)}
                        className="accent-studio-accent cursor-pointer"
                      />
                    </td>
                    <td data-col={t(language, "rulesColExe")} className="py-1.5 px-2.5 mono-num text-studio-text">
                      <span>{r.exe_name}</span>
                      {isRunning && (
                        <span className="ml-2 px-1 py-0.5 text-[9px] bg-studio-active border border-studio-border rounded-sm text-studio-accent">
                          {t(language, "rulesStateRunning")}
                        </span>
                      )}
                    </td>
                    <td data-col={t(language, "rulesColScene")} className="py-1.5 px-2.5">
                      <select
                        value={r.profile_id}
                        disabled={busy}
                        onChange={(e) => updateRuleProfile(r.id, e.target.value)}
                        className="w-full bg-studio-strip border border-studio-border rounded px-2 py-1 text-xs text-studio-text"
                      >
                        {profiles.map((p) => (
                          <option key={p.id} value={p.id}>
                            {p.name}
                          </option>
                        ))}
                      </select>
                    </td>
                    <td data-col={t(language, "rulesColState")} className="py-1.5 px-2.5">
                      {isMatched ? (
                        <span className="px-1.5 py-0.5 text-[10px] mono-num font-semibold bg-studio-green/10 border border-studio-green text-studio-green rounded-sm">
                          {t(language, "rulesStateActive")}
                        </span>
                      ) : !r.enabled || !config.enabled ? (
                        <span className="text-[10px] mono-num text-studio-dim">
                          {t(language, "rulesBypassed")}
                        </span>
                      ) : (
                        <span className="text-[10px] mono-num text-studio-muted">
                          {t(language, "rulesStateIdle")}
                        </span>
                      )}
                    </td>
                    <td className="py-1.5 px-2.5 text-right">
                      <button
                        type="button"
                        disabled={busy}
                        onClick={() => deleteRule(r.id)}
                        className="p-1 text-studio-dim hover:text-studio-danger"
                        title={tr(language, "Delete rule", "Удалить правило")}
                      >
                        <Trash2 className="w-3.5 h-3.5" />
                      </button>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>
      </div>

      {/* Right: Day / Night Time Schedule */}
      <div className="fp-schedule lg:col-span-5 bg-studio-bg border border-studio-border rounded p-2.5 flex flex-col gap-2">
        <div className="flex items-center justify-between gap-2 flex-wrap">
          <div className="flex items-center gap-1.5">
            <Clock className="w-3.5 h-3.5 text-studio-accent" />
            <span className="text-[10px] font-semibold uppercase tracking-wider text-studio-muted">
              {t(language, "schedTitle")}
            </span>
          </div>
          <label className="inline-flex items-center gap-1.5 cursor-pointer text-[10px] mono-num">
            <input
              type="checkbox"
              checked={schedule.enabled}
              disabled={busy}
              onChange={(e) => submitSchedule({ ...schedule, enabled: e.target.checked })}
              className="accent-studio-accent cursor-pointer"
            />
            <span className={schedule.enabled ? "text-studio-green" : "text-studio-dim"}>
              {t(language, "schedOn")}
            </span>
          </label>
        </div>

        <div className="flex items-center gap-1.5 flex-wrap">
          <input
            type="time"
            value={schedTime}
            disabled={busy}
            onChange={(e) => setSchedTime(e.target.value)}
            aria-label={t(language, "schedTime")}
            className="bg-studio-strip border border-studio-border rounded px-2 py-1 text-xs mono-num text-studio-text focus:outline-none focus:border-studio-accent"
          />
          <span className="text-studio-dim">→</span>
          <select
            value={scheduleTarget}
            disabled={busy}
            onChange={(e) => setSchedProfileId(e.target.value)}
            className="flex-1 min-w-[90px] bg-studio-strip border border-studio-border rounded px-2 py-1 text-xs text-studio-text"
          >
            <option value="" disabled>{t(language, "gameChooseProfile")}</option>
            {profiles.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </select>
          <button
            type="button"
            onClick={addScheduleRule}
            disabled={busy || !scheduleTarget}
            className="inline-flex items-center gap-1 px-2 py-1 bg-studio-accent text-on-accent font-semibold rounded text-[11px]"
          >
            <Plus className="w-3 h-3" />
            <span>{t(language, "schedAdd")}</span>
          </button>
        </div>

        <div className="bg-studio-strip border border-studio-border rounded overflow-y-auto max-h-24">
          {schedule.rules.length === 0 ? (
            <div className="px-2.5 py-2.5 text-[11px] text-studio-dim text-center">
              {t(language, "schedEmpty")}
            </div>
          ) : (
            <div className="divide-y divide-studio-border/60">
              {schedule.rules.map((sr) => (
                <div key={sr.id} className="fp-scheduled-item px-2 py-1 flex items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <input
                      type="checkbox"
                      checked={sr.enabled}
                      disabled={busy}
                      onChange={(e) =>
                        submitSchedule({
                          ...schedule,
                          rules: schedule.rules.map((x) =>
                            x.id === sr.id ? { ...x, enabled: e.target.checked } : x
                          ),
                        })
                      }
                      className="accent-studio-accent cursor-pointer"
                    />
                    <span className="mono-num font-semibold text-studio-accent">
                      {sr.time_hhmm}
                    </span>
                    <span className="text-studio-dim">→</span>
                    <span className="text-studio-text">
                      {profiles.find((p) => p.id === sr.profile_id)?.name ?? sr.profile_id}
                    </span>
                  </div>
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() =>
                      submitSchedule({
                        ...schedule,
                        rules: schedule.rules.filter((x) => x.id !== sr.id),
                      })
                    }
                    className="p-0.5 text-studio-dim hover:text-studio-danger"
                  >
                    <Trash2 className="w-3 h-3" />
                  </button>
                </div>
              ))}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
