import { installDialogFocus } from "../lib/appearance";
import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { AlertTriangle, CircleCheck, EyeOff, Info, RefreshCw, Stethoscope, Wrench, X } from "lucide-react";
import type { AppLanguage, DoctorFinding, DoctorFix, DoctorReport } from "../types/audio";
import { t, type TranslationKey } from "../lib/i18n";

interface DoctorText {
  title: string;
  body: string;
  fixLabel: string | null;
  note: string | null;
}

function fill(text: string, f: DoctorFinding): string {
  return text.split("{subject}").join(f.subject).split("{target}").join(f.target ?? "");
}

/** Localized title, explanation and button label for one finding. */
export function doctorText(language: AppLanguage, f: DoctorFinding): DoctorText {
  const tr = (key: TranslationKey) => fill(t(language, key), f);
  switch (f.id) {
    case "master_silent":
      return { title: tr("doctorMasterTitle"), body: tr("doctorMasterBody"), fixLabel: tr("doctorMasterFix"), note: null };
    case "win_comms_ducking": {
      const amount =
        f.subject === "mute"
          ? t(language, "doctorDuckMute")
          : f.subject === "reduce50"
            ? t(language, "doctorDuck50")
            : t(language, "doctorDuck80");
      return {
        title: tr("doctorWinDuckTitle"),
        body: t(language, "doctorWinDuckBody").replace("{amount}", amount),
        fixLabel: t(language, "winDuckFix"),
        note: null,
      };
    }
    case "bt_hands_free":
      return {
        title: tr("doctorHfpTitle"),
        body: tr("doctorHfpBody"),
        fixLabel: f.fix ? tr("doctorHfpFix") : null,
        note: f.fix
          ? tr("doctorHfpNote")
          : f.hint === "pick_mic_in_app"
            ? tr("doctorHfpHintOther")
            : tr("doctorHfpHintNone"),
      };
    case "eq_apo_not_attached":
      return { title: tr("doctorEqTitle"), body: tr("doctorEqBody"), fixLabel: tr("doctorEqFix"), note: null };
    case "stuck_app_volume": {
      const muted = f.hint === "muted";
      return {
        title: tr(muted ? "doctorStuckMutedTitle" : "doctorStuckLowTitle"),
        body: tr(muted ? "doctorStuckMutedBody" : "doctorStuckLowBody"),
        fixLabel: tr(muted ? "doctorStuckFixMuted" : "doctorStuckFixLow"),
        note: null,
      };
    }
  }
}

interface AudioDoctorPanelProps {
  open: boolean;
  language: AppLanguage;
  report: DoctorReport | null;
  onReport: (report: DoctorReport) => void;
  onClose: () => void;
}

export function AudioDoctorPanel({ open, language, report, onReport, onClose }: AudioDoctorPanelProps) {
  const [checking, setChecking] = useState(false);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [errors, setErrors] = useState<Record<string, string>>({});
  // Findings fixed while the panel is open stay listed in green until it closes.
  const [fixed, setFixed] = useState<DoctorFinding[]>([]);
  const onReportRef = useRef(onReport);
  onReportRef.current = onReport;

  const recheck = async () => {
    setChecking(true);
    try {
      onReportRef.current(await invoke<DoctorReport>("run_audio_doctor"));
    } catch (err) {
      setErrors({ __run: String(err) });
    } finally {
      setChecking(false);
    }
  };

  useEffect(() => {
    if (!open) return;
    setErrors({});
    setFixed([]);
    void recheck();
  }, [open]);

  const dialogRef = useRef<HTMLDivElement | null>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  useEffect(() => {
    if (!open || !dialogRef.current) return;
    return installDialogFocus(dialogRef.current, () => closeRef.current());
  }, [open]);


  if (!open) return null;

  const findings = report?.findings ?? [];
  const shownFixed = fixed.filter((f) => !findings.some((x) => x.key === f.key));

  const applyFix = async (finding: DoctorFinding, fix: DoctorFix) => {
    setBusyKey(finding.key);
    setErrors((e) => ({ ...e, [finding.key]: "" }));
    try {
      const next = await invoke<DoctorReport>("apply_doctor_fix", { fix });
      onReport(next);
      if (!next.findings.some((x) => x.key === finding.key)) {
        setFixed((list) => [...list.filter((x) => x.key !== finding.key), finding]);
      }
    } catch (err) {
      setErrors((e) => ({ ...e, [finding.key]: String(err) }));
    } finally {
      setBusyKey(null);
    }
  };

  const ignoreApp = async (finding: DoctorFinding, appKey: string | null) => {
    setBusyKey(finding.key);
    try {
      onReport(await invoke<DoctorReport>("set_doctor_app_ignored", { appKey }));
    } catch (err) {
      setErrors((e) => ({ ...e, [finding.key]: String(err) }));
    } finally {
      setBusyKey(null);
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-studio-scrim/60 p-4" onClick={onClose}>
      <div
        ref={dialogRef}
        tabIndex={-1}
        role="dialog"
        aria-modal="true"
        aria-label={t(language, "doctorTitle")}
        className="w-full max-w-[560px] max-h-full overflow-y-auto bg-studio-strip border border-studio-border rounded-lg shadow-2xl flex flex-col"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-start justify-between gap-3 px-4 pt-3">
          <div className="flex flex-col gap-0.5 min-w-0">
            <div className="flex items-center gap-2">
              <Stethoscope className="w-4 h-4 text-studio-accent" />
              <span className="text-sm font-semibold text-studio-text">{t(language, "doctorTitle")}</span>
            </div>
            <span className="text-[11px] text-studio-muted">{t(language, "doctorSub")}</span>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label={language === "ru" ? "Закрыть" : "Close"}
            className="shrink-0 w-7 h-7 flex items-center justify-center rounded text-studio-muted hover:text-studio-text hover:bg-studio-active"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="flex flex-col gap-2 px-4 py-3">
          {shownFixed.map((f) => (
            <div
              key={`fixed-${f.key}`}
              className="flex items-start gap-2 rounded border border-studio-green/40 bg-studio-green/10 px-3 py-2 text-[12px]"
            >
              <CircleCheck className="w-4 h-4 text-studio-green shrink-0 mt-px" />
              <div className="flex flex-col gap-0.5 min-w-0">
                <span className="text-studio-text font-semibold break-words">{doctorText(language, f).title}</span>
                <span className="text-studio-green">{t(language, "doctorFixed")}</span>
                {f.id === "bt_hands_free" && <span className="text-studio-muted">{t(language, "doctorHfpNote")}</span>}
                {f.id === "win_comms_ducking" && <span className="text-studio-muted">{t(language, "winDuckFixed")}</span>}
              </div>
            </div>
          ))}

          {findings.map((f) => {
            const text = doctorText(language, f);
            const isProblem = f.severity === "problem";
            const busy = busyKey === f.key;
            const err = errors[f.key];
            return (
              <div
                key={f.key}
                className={`flex flex-col gap-1.5 rounded border px-3 py-2 text-[12px] ${
                  isProblem ? "border-studio-warn/50 bg-studio-warn/10" : "border-studio-border bg-studio-bg/40"
                }`}
              >
                <div className="flex items-start gap-2">
                  {isProblem ? (
                    <AlertTriangle className="w-4 h-4 text-studio-warn shrink-0 mt-px" />
                  ) : (
                    <Info className="w-4 h-4 text-studio-muted shrink-0 mt-px" />
                  )}
                  <div className="flex flex-col gap-0.5 min-w-0 flex-1">
                    <span className="text-studio-text font-semibold break-words">{text.title}</span>
                    {!isProblem && (
                      <span className="text-[10px] uppercase tracking-wide text-studio-dim">
                        {t(language, "doctorInfoLabel")}
                      </span>
                    )}
                    <span className="text-studio-muted break-words">{text.body}</span>
                    {text.note && (
                      <span className={`break-words ${f.fix ? "text-studio-dim" : "text-studio-text"}`}>{text.note}</span>
                    )}
                    {err && <span className="text-studio-danger break-words">{err}</span>}
                  </div>
                </div>
                {(f.fix || f.ignore_key) && (
                  <div className="flex flex-wrap items-center justify-end gap-1.5">
                    {f.ignore_key && (
                      <button
                        type="button"
                        disabled={busy}
                        onClick={() => void ignoreApp(f, f.ignore_key)}
                        className="inline-flex items-center gap-1 px-2 py-1 rounded border border-studio-border text-studio-muted hover:text-studio-text hover:border-studio-accent disabled:opacity-50"
                      >
                        <EyeOff className="w-3 h-3" />
                        {t(language, "doctorDontRemind")}
                      </button>
                    )}
                    {f.fix && text.fixLabel && (
                      <button
                        type="button"
                        disabled={busy}
                        onClick={() => void applyFix(f, f.fix!)}
                        className={`inline-flex items-center gap-1 px-2.5 py-1 rounded border font-semibold disabled:opacity-50 ${
                          isProblem
                            ? "border-studio-warn text-studio-warn hover:bg-studio-warn/10"
                            : "border-studio-accent text-studio-accent hover:bg-studio-accent/10"
                        }`}
                      >
                        {busy ? <RefreshCw className="w-3 h-3 animate-spin" /> : <Wrench className="w-3 h-3" />}
                        {text.fixLabel}
                      </button>
                    )}
                  </div>
                )}
              </div>
            );
          })}

          {report && findings.length === 0 && !checking && (
            <div className="flex items-center gap-2 rounded border border-studio-green/40 bg-studio-green/10 px-3 py-2.5 text-[12px] text-studio-text">
              <CircleCheck className="w-4 h-4 text-studio-green shrink-0" />
              <span>{t(language, "doctorAllGood")}</span>
            </div>
          )}
          {errors.__run && <span className="text-[11px] text-studio-danger break-words">{errors.__run}</span>}
        </div>

        <div className="flex items-center justify-between gap-2 px-4 pb-3 text-[11px]">
          <div className="text-studio-dim">
            {report && report.ignored_apps > 0 && (
              <>
                {t(language, "doctorIgnored").replace("{n}", String(report.ignored_apps))}{" "}
                <button
                  type="button"
                  onClick={() => void ignoreApp({ key: "__ignored" } as DoctorFinding, null)}
                  className="underline hover:text-studio-text"
                >
                  {t(language, "doctorShowAgain")}
                </button>
              </>
            )}
          </div>
          <button
            type="button"
            disabled={checking}
            onClick={() => void recheck()}
            className="inline-flex items-center gap-1 px-2.5 py-1 rounded border border-studio-border text-studio-muted hover:text-studio-text hover:border-studio-accent disabled:opacity-60"
          >
            <RefreshCw className={`w-3 h-3 ${checking ? "animate-spin" : ""}`} />
            {checking ? t(language, "doctorChecking") : t(language, "doctorRecheck")}
          </button>
        </div>
      </div>
    </div>
  );
}
