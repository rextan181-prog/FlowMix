import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Clock, Plus, RefreshCw, Trash2 } from "lucide-react";
import type {
  AppChannelGroup,
  AppLanguage,
  AudioProfile,
  AutoSceneConfig,
  AutoSceneRule,
  RunningProcessInfo,
  ScheduleConfig,
  ScheduleRule,
} from "../types/audio";
import { t, tr } from "../lib/i18n";

interface AutoScenesPanelProps {
  language: AppLanguage;
  config: AutoSceneConfig;
  schedule: ScheduleConfig;
  profiles: AudioProfile[];
  groups: AppChannelGroup[];
  onSave: (next: AutoSceneConfig) => void;
  onSaveSchedule: (next: ScheduleConfig) => void;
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
  onSave,
  onSaveSchedule,
}: AutoScenesPanelProps) {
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

  const refreshProcesses = async () => {
    setLoadingProcs(true);
    try {
      const list = await invoke<RunningProcessInfo[]>("list_running_processes");
      setProcesses(list);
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
    if (!exe) return;
    const rule: AutoSceneRule = {
      id: `rule-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
      exe_name: exe,
      profile_id: selectedProfileId || profiles[0]?.id || "gaming",
      enabled: true,
    };
    onSave({
      ...config,
      rules: [...config.rules, rule],
    });
    setCustomExe("");
    setSelectedExe("");
  };

  const toggleRule = (id: string, enabled: boolean) => {
    onSave({
      ...config,
      rules: config.rules.map((r) => (r.id === id ? { ...r, enabled } : r)),
    });
  };

  const updateRuleProfile = (id: string, profile_id: string) => {
    onSave({
      ...config,
      rules: config.rules.map((r) => (r.id === id ? { ...r, profile_id } : r)),
    });
  };

  const deleteRule = (id: string) => {
    onSave({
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
    if (!/^\d{2}:\d{2}$/.test(cleanTime)) return;
    const rule: ScheduleRule = {
      id: `sched-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
      time_hhmm: cleanTime,
      profile_id: schedProfileId || profiles[0]?.id || "gaming",
      enabled: true,
    };
    onSaveSchedule({
      ...schedule,
      enabled: true,
      rules: [...schedule.rules, rule],
    });
  };

  return (
    <div className="grid grid-cols-1 lg:grid-cols-12 gap-2.5 text-xs">
      <div className="lg:col-span-7 flex flex-col gap-2">
        {/* Top Controls: Master Switch + 2-Click Rule Adder */}
      <div className="flex flex-wrap items-center justify-between gap-2 bg-studio-bg border border-studio-border rounded px-2.5 py-2">
        <div className="flex items-center gap-2">
          <div className="inline-flex items-center bg-studio-strip border border-studio-border rounded p-0.5">
            <button
              type="button"
              onClick={() => onSave({ ...config, enabled: false })}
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
              onClick={() => onSave({ ...config, enabled: true })}
              className={`inline-flex items-center gap-1.5 px-2 py-0.5 rounded-sm text-[10px] mono-num font-semibold border ${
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
              <span>{t(language, "rulesOn")}</span>
            </button>
          </div>
          <span className="text-[11px] text-studio-dim hidden sm:inline">
            {t(language, "rulesPollHint")}
          </span>
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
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
            value={selectedProfileId}
            onChange={(e) => setSelectedProfileId(e.target.value)}
            className="bg-studio-strip border border-studio-border rounded px-2 py-1 text-xs text-studio-text"
          >
            {profiles.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </select>

          <button
            type="button"
            onClick={() => addRule()}
            disabled={!selectedExe && !customExe.trim()}
            className="inline-flex items-center gap-1 px-2.5 py-1 bg-studio-accent disabled:opacity-40 text-studio-bg font-semibold rounded text-[11px]"
          >
            <Plus className="w-3 h-3" />
            <span>{t(language, "rulesBindBtn")}</span>
          </button>
        </div>
      </div>

      {/* Rules Table */}
      <div className="bg-studio-bg border border-studio-border rounded overflow-x-auto max-h-36 overflow-y-auto">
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
                    <td className="py-1.5 px-2.5">
                      <input
                        type="checkbox"
                        checked={r.enabled}
                        onChange={(e) => toggleRule(r.id, e.target.checked)}
                        className="accent-[#38BDF8] cursor-pointer"
                      />
                    </td>
                    <td className="py-1.5 px-2.5 mono-num text-studio-text">
                      <span>{r.exe_name}</span>
                      {isRunning && (
                        <span className="ml-2 px-1 py-0.5 text-[9px] bg-studio-active border border-studio-border rounded-sm text-studio-accent">
                          {t(language, "rulesStateRunning")}
                        </span>
                      )}
                    </td>
                    <td className="py-1.5 px-2.5">
                      <select
                        value={r.profile_id}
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
                    <td className="py-1.5 px-2.5">
                      {isMatched ? (
                        <span className="px-1.5 py-0.5 text-[10px] mono-num font-semibold bg-studio-green/15 border border-studio-green text-studio-green rounded-sm">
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
      <div className="lg:col-span-5 bg-studio-bg border border-studio-border rounded p-2.5 flex flex-col gap-2">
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
              onChange={(e) => onSaveSchedule({ ...schedule, enabled: e.target.checked })}
              className="accent-[#38BDF8] cursor-pointer"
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
            onChange={(e) => setSchedTime(e.target.value)}
            aria-label={t(language, "schedTime")}
            className="bg-studio-strip border border-studio-border rounded px-2 py-1 text-xs mono-num text-studio-text focus:outline-none focus:border-studio-accent"
          />
          <span className="text-studio-dim">→</span>
          <select
            value={schedProfileId}
            onChange={(e) => setSchedProfileId(e.target.value)}
            className="flex-1 min-w-[90px] bg-studio-strip border border-studio-border rounded px-2 py-1 text-xs text-studio-text"
          >
            {profiles.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </select>
          <button
            type="button"
            onClick={addScheduleRule}
            className="inline-flex items-center gap-1 px-2 py-1 bg-studio-accent text-studio-bg font-semibold rounded text-[11px]"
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
                <div key={sr.id} className="px-2 py-1 flex items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <input
                      type="checkbox"
                      checked={sr.enabled}
                      onChange={(e) =>
                        onSaveSchedule({
                          ...schedule,
                          rules: schedule.rules.map((x) =>
                            x.id === sr.id ? { ...x, enabled: e.target.checked } : x
                          ),
                        })
                      }
                      className="accent-[#38BDF8] cursor-pointer"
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
                    onClick={() =>
                      onSaveSchedule({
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
