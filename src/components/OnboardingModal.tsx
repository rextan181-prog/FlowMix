import { useEffect, useMemo, useRef, useState } from "react";
import type { ReactNode } from "react";
import {
  ArrowLeftRight,
  Check,
  ChevronLeft,
  ChevronRight,
  Command,
  Headphones,
  Keyboard,
  MicOff,
  MousePointerClick,
  Settings2,
  ShieldCheck,
  X,
} from "lucide-react";
import type {
  AppChannelGroup,
  AppLanguage,
  AudioDevice,
  DuckingConfig,
  HotkeyBinding,
  ToggleDevicesConfig,
} from "../types/audio";
import { getDeviceDisplayName, t } from "../lib/i18n";
import { useAppIcon } from "../lib/iconStore";
import { CHAT_OR_BROWSER_EXE, EAR_GUARD_CEILING } from "../lib/appClasses";
import { BrandLogo } from "./BrandLogo";
import { WindowsDuckingNotice } from "./WindowsDuckingNotice";
import { AppearancePicker } from "./AppearancePicker";
import { APPEARANCE_THEME_NAMES, installDialogFocus, type AppearancePreferences } from "../lib/appearance";
import { isApplicationTrigger } from "../lib/meterStore";

/** What the first-run wizard asks the app to apply. */
export interface OnboardingResult {
  /** Appearance is a draft until Start; Skip never passes this result. */
  appearance: AppearancePreferences;
  /** New A↔B output pair; null keeps the current one. */
  toggleDevices: ToggleDevicesConfig | null;
  ducking: DuckingConfig;
  /** Ear Guard = safe start level for new apps + peak limiter on chat/browser apps. */
  earGuard: { enabled: boolean; appKeys: string[] };
  /** Ctrl + volume keys / keyboard knob change the active window's volume. */
  knobHotkeys: boolean;
}

export { EAR_GUARD_CEILING };

const VK_VOLUME_DOWN = 0xae;
const VK_VOLUME_UP = 0xaf;
const MOD_CTRL = 2;

/** Ctrl + VolUp / VolDown → active window volume ±2% (the step Windows uses for its own keys). */
export function knobBindings(): HotkeyBinding[] {
  const stamp = Date.now();
  return [
    {
      id: `hk-knob-up-${stamp}`,
      modifiers: MOD_CTRL,
      vk: VK_VOLUME_UP,
      shortcut_label: "Ctrl + VolUp",
      action: { type: "active_window_volume_delta", delta: 2 },
      enabled: true,
    },
    {
      id: `hk-knob-down-${stamp}`,
      modifiers: MOD_CTRL,
      vk: VK_VOLUME_DOWN,
      shortcut_label: "Ctrl + VolDown",
      action: { type: "active_window_volume_delta", delta: -2 },
      enabled: true,
    },
  ];
}

export function isKnobBinding(b: HotkeyBinding): boolean {
  return (
    b.modifiers === MOD_CTRL &&
    (b.vk === VK_VOLUME_UP || b.vk === VK_VOLUME_DOWN) &&
    b.action.type === "active_window_volume_delta"
  );
}

const MUSIC_LIKE = /(opera|chrome|firefox|edge|spotify|yandex|яндекс|music|vlc|aimp|foobar)/i;

function pickHeadphoneCandidate(outputs: AudioDevice[]): string {
  const match = outputs.find((d) =>
    /(headset|headphone|g435|наушн|garnit|gaming|earphone)/i.test(d.name)
  );
  return match?.id ?? outputs[0]?.id ?? "";
}

function pickSpeakerCandidate(outputs: AudioDevice[], excludeId: string): string {
  const match = outputs.find(
    (d) =>
      d.id !== excludeId &&
      /(speaker|динамик|monitor|hdmi|display|realtek|studio|aux|media)/i.test(d.name)
  );
  if (match) return match.id;
  return outputs.find((d) => d.id !== excludeId)?.id ?? "";
}

interface OnboardingModalProps {
  open: boolean;
  /** True on the very first launch; false when re-run from Settings. */
  firstRun: boolean;
  language: AppLanguage;
  appearance: AppearancePreferences;
  deviceAliases: Record<string, string>;
  outputs: AudioDevice[];
  groups: AppChannelGroup[];
  toggleDevices: ToggleDevicesConfig;
  ducking: DuckingConfig;
  earGuardActive: boolean;
  knobActive: boolean;
  onLanguageChange: (language: AppLanguage) => void;
  onSkip: () => void;
  /** Escape on a rerun closes without completing or applying either draft. */
  onCancel: () => void;
  onComplete: (result: OnboardingResult) => void;
}

const STEP_COUNT = 4;
const APPEARANCE_STEP = 1;

export function OnboardingModal({
  open,
  firstRun,
  language,
  appearance,
  deviceAliases,
  outputs,
  groups,
  toggleDevices,
  ducking,
  earGuardActive,
  knobActive,
  onLanguageChange,
  onSkip,
  onCancel,
  onComplete,
}: OnboardingModalProps) {
  const [step, setStep] = useState(0);
  const [appearanceDraft, setAppearanceDraft] = useState<AppearancePreferences>(appearance);
  const [escapeHint, setEscapeHint] = useState(false);
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const escapeAction = useRef<() => void>(() => {});
  escapeAction.current = () => {
    if (firstRun) setEscapeHint(true);
    else onCancel();
  };
  useEffect(() => {
    if (!open || !dialogRef.current) return;
    return installDialogFocus(dialogRef.current, () => escapeAction.current());
  }, [open]);
  const [usePair, setUsePair] = useState(false);
  const [devA, setDevA] = useState("");
  const [devB, setDevB] = useState("");
  const [earGuard, setEarGuard] = useState(true);
  const [duckOn, setDuckOn] = useState(true);
  const [triggerKey, setTriggerKey] = useState("__mic__");
  const [targets, setTargets] = useState<string[]>([]);
  const [knob, setKnob] = useState(true);
  // Snapshots arrive several times a second: initialise once per opening so the user's
  // choices are not overwritten by the next audio update.
  const initializedRef = useRef(false);

  const userApps = useMemo(() => {
    const seen = new Set<string>();
    return groups.filter((g) => {
      if (g.app_key === "__system_sounds__" || g.is_system_service || seen.has(g.app_key)) {
        return false;
      }
      seen.add(g.app_key);
      return true;
    });
  }, [groups]);

  const guardApps = useMemo(
    () => userApps.filter((g) => CHAT_OR_BROWSER_EXE.test(g.app_key)),
    [userApps]
  );

  useEffect(() => {
    if (!open) {
      initializedRef.current = false;
      return;
    }
    if (initializedRef.current) return;
    initializedRef.current = true;

    setStep(0);
    setEscapeHint(false);
    setAppearanceDraft(appearance);
    const hasPair = Boolean(toggleDevices.device_a_id && toggleDevices.device_b_id);
    setUsePair(hasPair);
    const initA = toggleDevices.device_a_id || pickHeadphoneCandidate(outputs);
    setDevA(initA);
    setDevB(toggleDevices.device_b_id || pickSpeakerCandidate(outputs, initA));

    const discordApp = userApps.find((g) => /discord/i.test(g.app_name) || /discord/i.test(g.app_key));
    setTriggerKey(
      ducking.trigger_app_key && ducking.trigger_app_key !== "__mic__"
        ? ducking.trigger_app_key
        : discordApp?.app_key ?? "__mic__"
    );
    setTargets(
      ducking.target_app_keys.length > 0
        ? ducking.target_app_keys
        : userApps.filter((g) => MUSIC_LIKE.test(g.app_name)).map((g) => g.app_key)
    );
    setDuckOn(firstRun ? true : ducking.enabled);
    setEarGuard(firstRun ? true : earGuardActive);
    setKnob(firstRun ? true : knobActive);
  }, [open, firstRun, outputs, userApps, toggleDevices, ducking, earGuardActive, knobActive, appearance]);

  if (!open) return null;

  const defaultOutput = outputs.find((d) => d.is_default);
  const playing = [...userApps].sort((a, b) => Number(b.is_active) - Number(a.is_active)).slice(0, 6);
  const canPair = outputs.length >= 2;
  const triggerName =
    triggerKey === "__mic__"
      ? t(language, "duckDefaultMic")
      : userApps.find((g) => g.app_key === triggerKey)?.app_name ?? triggerKey;
  const targetChoices = userApps.filter((g) => g.app_key !== triggerKey);
  const effectiveTargets = targets.filter((k) => k !== triggerKey);

  const toggleTarget = (key: string) => {
    setTargets((prev) => (prev.includes(key) ? prev.filter((k) => k !== key) : [...prev, key]));
  };

  const handleFinish = () => {
    onComplete({
      appearance: appearanceDraft,
      toggleDevices: canPair && usePair ? { device_a_id: devA || null, device_b_id: devB || null } : null,
      ducking: duckOn
        ? {
            ...ducking,
            enabled: true,
            trigger_app_key: triggerKey,
            isolated_app_meter: !firstRun && triggerKey === ducking.trigger_app_key &&
              isApplicationTrigger(triggerKey) && ducking.isolated_app_meter === true,
            target_app_keys: effectiveTargets,
            // Nothing picked: duck everything except the voice source.
            duck_mode: effectiveTargets.length > 0 ? "targets" : "all_except",
          }
        : { ...ducking, enabled: false },
      earGuard: { enabled: earGuard, appKeys: guardApps.map((g) => g.app_key) },
      knobHotkeys: knob,
    });
  };

  const stepTitles = [t(language, "obStepSound"), t(language, "obStepAppearance"), t(language, "obStepComfort"), t(language, "obStepDone")];
  const selectClass =
    "w-full min-w-0 bg-studio-strip border border-studio-border rounded px-2 py-1.5 text-xs text-studio-text focus:outline-none focus:border-studio-accent";

  return (
    <div className="fixed inset-0 z-50 bg-studio-scrim/75 flex items-center justify-center p-4">
      <div
        ref={dialogRef}
        tabIndex={-1}
        role="dialog"
        aria-modal="true"
        aria-label={t(language, "obWelcome")}
        className={"w-full max-h-full bg-studio-strip border border-studio-border rounded flex flex-col overflow-hidden shadow-2xl text-xs " +
          (step === APPEARANCE_STEP ? "max-w-5xl" : "max-w-lg")}
      >
        <div className="px-4 py-3 bg-studio-bg border-b border-studio-border flex items-center gap-3 shrink-0">
          <BrandLogo size={22} />
          <div className="min-w-0 flex-1">
            <div className="text-sm font-semibold text-studio-text truncate">
              {t(language, "obWelcome")}
            </div>
            <div className="text-[11px] text-studio-dim truncate" aria-live="polite">{stepTitles[step]}</div>
          </div>
          <div className="flex items-center gap-1" aria-hidden="true">
            {Array.from({ length: STEP_COUNT }, (_, i) => (
              <span
                key={i}
                className={`h-1 rounded-full transition-all ${
                  i === step ? "w-5 bg-studio-accent" : i < step ? "w-2 bg-studio-accent/50" : "w-2 bg-studio-border"
                }`}
              />
            ))}
          </div>
          <button
            type="button"
            onClick={onSkip}
            title={t(language, "onboardSkip")}
            aria-label={t(language, "onboardSkip")}
            className="p-1 text-studio-muted hover:text-studio-text"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className={"p-4 flex flex-col gap-3 overflow-y-auto min-h-0 " + (step === APPEARANCE_STEP ? "" : "min-h-[min(320px,50vh)]")}>
          {step === 0 && (
            <>
              <Section label={t(language, "obLangLabel")}>
                <div className="grid grid-cols-2 gap-2">
                  {(["ru", "en"] as AppLanguage[]).map((lang) => (
                    <button
                      key={lang}
                      type="button"
                      onClick={() => lang !== language && onLanguageChange(lang)}
                      className={`px-3 py-2 rounded border text-xs font-medium ${
                        language === lang
                          ? "border-studio-accent bg-studio-accent/10 text-studio-text"
                          : "border-studio-border bg-studio-bg text-studio-muted hover:text-studio-text"
                      }`}
                    >
                      {lang === "ru" ? "Русский" : "English"}
                    </button>
                  ))}
                </div>
              </Section>

              <Section label={t(language, "obSeesApps")}>
                {playing.length > 0 ? (
                  <div className="flex flex-wrap gap-1.5">
                    {playing.map((g) => (
                      <AppChip key={g.app_key} group={g} />
                    ))}
                  </div>
                ) : (
                  <div className="text-[11px] text-studio-muted">{t(language, "obNoApps")}</div>
                )}
                {defaultOutput && (
                  <div className="text-[11px] text-studio-dim truncate" title={defaultOutput.name}>
                    {t(language, "obPlayingVia")}:{" "}
                    <span className="text-studio-muted">
                      {getDeviceDisplayName(defaultOutput, deviceAliases)}
                    </span>
                  </div>
                )}
              </Section>

              {canPair && (
                <Section label={t(language, "obHowListen")}>
                  <div className="grid grid-cols-2 gap-2">
                    <OptionCard
                      selected={!usePair}
                      icon={<Headphones className="w-4 h-4" />}
                      title={t(language, "obOneDevice")}
                      desc={t(language, "obOneDeviceDesc")}
                      onClick={() => setUsePair(false)}
                    />
                    <OptionCard
                      selected={usePair}
                      icon={<ArrowLeftRight className="w-4 h-4" />}
                      title={t(language, "obPair")}
                      desc={t(language, "obPairDesc")}
                      onClick={() => setUsePair(true)}
                    />
                  </div>
                  {usePair && (
                    <div className="grid grid-cols-2 gap-2 pt-1">
                      <label className="flex flex-col gap-1 min-w-0">
                        <span className="text-[11px] text-studio-muted">{t(language, "obDevA")}</span>
                        <select value={devA} onChange={(e) => setDevA(e.target.value)} className={selectClass}>
                          {outputs.map((d) => (
                            <option key={d.id} value={d.id}>
                              {getDeviceDisplayName(d, deviceAliases)}
                            </option>
                          ))}
                        </select>
                      </label>
                      <label className="flex flex-col gap-1 min-w-0">
                        <span className="text-[11px] text-studio-muted">{t(language, "obDevB")}</span>
                        <select value={devB} onChange={(e) => setDevB(e.target.value)} className={selectClass}>
                          {outputs.map((d) => (
                            <option key={d.id} value={d.id}>
                              {getDeviceDisplayName(d, deviceAliases)}
                            </option>
                          ))}
                        </select>
                      </label>
                    </div>
                  )}
                </Section>
              )}
            </>
          )}

          {step === APPEARANCE_STEP && (
            <AppearancePicker language={language} value={appearanceDraft} onChange={setAppearanceDraft} />
          )}

          {step === 2 && (
            <>
              <ToggleRow
                icon={<ShieldCheck className="w-4 h-4" />}
                title={t(language, "obEarGuard")}
                desc={t(language, "obEarGuardDesc")}
                on={earGuard}
                onChange={setEarGuard}
              >
                {earGuard && guardApps.length > 0 && (
                  <div className="text-[11px] text-studio-dim break-words">
                    {t(language, "obEarGuardApps")}: {guardApps.map((g) => g.app_name).join(", ")}
                  </div>
                )}
              </ToggleRow>

              <ToggleRow
                icon={<MicOff className="w-4 h-4" />}
                title={t(language, "obDuck")}
                desc={t(language, "obDuckDesc")}
                on={duckOn}
                onChange={setDuckOn}
              >
                {duckOn && (
                  <div className="flex flex-col gap-2">
                    <WindowsDuckingNotice language={language} />
                    <label className="flex items-center gap-2 min-w-0">
                      <span className="text-[11px] text-studio-muted shrink-0">{t(language, "obDuckWhen")}</span>
                      <select
                        value={triggerKey}
                        onChange={(e) => setTriggerKey(e.target.value)}
                        className={selectClass}
                      >
                        <option value="__mic__">{t(language, "duckDefaultMic")}</option>
                        {userApps.map((g) => (
                          <option key={g.app_key} value={g.app_key}>
                            {g.app_name}
                          </option>
                        ))}
                      </select>
                    </label>
                    {isApplicationTrigger(triggerKey) && (firstRun || triggerKey !== ducking.trigger_app_key || !ducking.isolated_app_meter) &&
                      <p className="text-[11px] text-studio-warn">{t(language, "duckConsentOnboarding")}</p>}
                    {targetChoices.length > 0 && (
                      <div className="flex flex-wrap gap-1.5">
                        {targetChoices.map((g) => {
                          const selected = targets.includes(g.app_key);
                          return (
                            <button
                              key={g.app_key}
                              type="button"
                              onClick={() => toggleTarget(g.app_key)}
                              className={`max-w-[160px] truncate px-2 py-1 rounded text-[11px] border ${
                                selected
                                  ? "bg-studio-warn/15 border-studio-warn text-studio-warn font-medium"
                                  : "bg-studio-strip border-studio-border text-studio-muted hover:text-studio-text"
                              }`}
                            >
                              {g.app_name}
                            </button>
                          );
                        })}
                      </div>
                    )}
                    <div className="text-[11px] text-studio-dim break-words">
                      {effectiveTargets.length > 0
                        ? `${t(language, "obDuckTargets")}: ${userApps
                            .filter((g) => effectiveTargets.includes(g.app_key))
                            .map((g) => g.app_name)
                            .join(", ")}`
                        : `${triggerName}: ${t(language, "obDuckAllExcept")}`}
                    </div>
                  </div>
                )}
              </ToggleRow>

              <ToggleRow
                icon={<Keyboard className="w-4 h-4" />}
                title={t(language, "obKnob")}
                desc={t(language, "obKnobDesc")}
                on={knob}
                onChange={setKnob}
              />
            </>
          )}

          {step === 3 && (
            <>
              <Section label={t(language, "appearanceSection")}>
                <span className="text-studio-text font-medium">
                  {t(language, appearanceDraft.viewMode === "simple" ? "viewSimple" : "viewStudio")}
                  {" · "}{APPEARANCE_THEME_NAMES[appearanceDraft.theme]}
                </span>
                <span className="text-[11px] text-studio-muted">{t(language, "appearanceFooter")}</span>
              </Section>
              <Section label={t(language, "obWillEnable")}>
                <div className="flex flex-col gap-1.5">
                  {[
                    canPair && usePair ? t(language, "obPairSummary") : null,
                    earGuard ? t(language, "obEarGuard") : null,
                    duckOn && (!isApplicationTrigger(triggerKey) ||
                      (!firstRun && triggerKey === ducking.trigger_app_key && ducking.isolated_app_meter === true))
                      ? t(language, "obDuck") : null,
                    knob ? t(language, "obKnob") : null,
                  ]
                    .filter((item): item is string => Boolean(item))
                    .map((item) => (
                      <div key={item} className="flex items-center gap-2 text-studio-text">
                        <Check className="w-3.5 h-3.5 text-studio-green shrink-0" />
                        <span>{item}</span>
                      </div>
                    ))}
                  {duckOn && isApplicationTrigger(triggerKey) &&
                    (firstRun || triggerKey !== ducking.trigger_app_key || !ducking.isolated_app_meter) &&
                    <p className="text-[11px] text-studio-warn">{t(language, "duckConsentOnboarding")}</p>}
                  {!(canPair && usePair) && !earGuard && !duckOn && !knob && (
                    <div className="text-[11px] text-studio-muted">{t(language, "obNothingEnabled")}</div>
                  )}
                </div>
              </Section>
              <Section label={t(language, "obTipsLabel")}>
                <Tip icon={<MousePointerClick className="w-3.5 h-3.5" />} text={t(language, "obTipTray")} />
                <Tip icon={<Command className="w-3.5 h-3.5" />} text={t(language, "obTipPalette")} />
                <Tip icon={<Settings2 className="w-3.5 h-3.5" />} text={t(language, "obTipSettings")} />
              </Section>
            </>
          )}
        </div>

        {escapeHint && <p role="status" className="px-4 pt-1.5 text-[11px] text-studio-muted">{t(language, "obEscapeFirstRun")}</p>}
        <div className="px-4 py-2.5 bg-studio-bg border-t border-studio-border flex items-center gap-2 shrink-0">
          {step < STEP_COUNT - 1 && (
            <button
              type="button"
              onClick={onSkip}
              className="px-2 py-1.5 text-studio-dim hover:text-studio-text"
            >
              {t(language, "onboardSkip")}
            </button>
          )}
          <div className="flex-1" />
          {step > 0 && (
            <button
              type="button"
              onClick={() => setStep((s) => s - 1)}
              className="px-3 py-1.5 rounded border border-studio-border bg-studio-strip text-studio-muted hover:text-studio-text flex items-center gap-1"
            >
              <ChevronLeft className="w-3.5 h-3.5" />
              {t(language, "obBack")}
            </button>
          )}
          {step < STEP_COUNT - 1 ? (
            <button
              type="button"
              onClick={() => setStep((s) => s + 1)}
              className="px-3.5 py-1.5 rounded bg-studio-accent text-on-accent font-semibold flex items-center gap-1"
            >
              {t(language, step === APPEARANCE_STEP ? "appearanceContinue" : "obNext")}
              <ChevronRight className="w-3.5 h-3.5" />
            </button>
          ) : (
            <button
              type="button"
              onClick={handleFinish}
              className="px-4 py-1.5 rounded bg-studio-accent text-on-accent font-semibold"
            >
              {t(language, "obStart")}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}

function Section({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="bg-studio-bg border border-studio-border rounded p-3 flex flex-col gap-2">
      <div className="text-[10px] font-semibold uppercase tracking-wider text-studio-muted">{label}</div>
      {children}
    </div>
  );
}

function OptionCard({
  selected,
  icon,
  title,
  desc,
  onClick,
}: {
  selected: boolean;
  icon: ReactNode;
  title: string;
  desc: string;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      aria-pressed={selected}
      className={`text-left p-2.5 rounded border flex flex-col gap-1 min-w-0 ${
        selected
          ? "border-studio-accent bg-studio-accent/10"
          : "border-studio-border bg-studio-strip hover:border-studio-muted"
      }`}
    >
      <span
        className={`flex items-start gap-1.5 font-semibold leading-tight ${
          selected ? "text-studio-accent" : "text-studio-text"
        }`}
      >
        <span className="shrink-0">{icon}</span>
        <span className="min-w-0 break-words">{title}</span>
      </span>
      <span className="text-[11px] text-studio-muted leading-snug">{desc}</span>
    </button>
  );
}

function ToggleRow({
  icon,
  title,
  desc,
  on,
  onChange,
  children,
}: {
  icon: ReactNode;
  title: string;
  desc: string;
  on: boolean;
  onChange: (next: boolean) => void;
  children?: ReactNode;
}) {
  return (
    <div
      className={`border rounded p-3 flex flex-col gap-2 ${
        on ? "border-studio-accent/40 bg-studio-bg" : "border-studio-border bg-studio-bg"
      }`}
    >
      <button
        type="button"
        role="switch"
        aria-checked={on}
        onClick={() => onChange(!on)}
        className="flex items-start gap-2.5 text-left"
      >
        <span className={`mt-0.5 shrink-0 ${on ? "text-studio-accent" : "text-studio-dim"}`}>{icon}</span>
        <span className="flex-1 min-w-0 flex flex-col gap-0.5">
          <span className="font-semibold text-studio-text">{title}</span>
          <span className="text-[11px] text-studio-muted leading-snug">{desc}</span>
        </span>
        <span
          aria-hidden="true"
          className={`mt-0.5 shrink-0 w-8 h-[18px] rounded-full p-0.5 transition-colors ${
            on ? "bg-studio-accent" : "bg-studio-border"
          }`}
        >
          <span
            className={`block w-3.5 h-3.5 rounded-full bg-studio-text transition-transform ${
              on ? "translate-x-3.5" : ""
            }`}
          />
        </span>
      </button>
      {children}
    </div>
  );
}

function Tip({ icon, text }: { icon: ReactNode; text: string }) {
  return (
    <div className="flex items-start gap-2 text-[11px] text-studio-muted leading-snug">
      <span className="mt-0.5 text-studio-accent shrink-0">{icon}</span>
      <span>{text}</span>
    </div>
  );
}

function AppChip({ group }: { group: AppChannelGroup }) {
  const icon = useAppIcon(group.app_key, group.icon_base64);
  return (
    <span
      title={group.app_name}
      className="inline-flex items-center gap-1.5 px-2 py-1 rounded border border-studio-border bg-studio-strip text-[11px] text-studio-text max-w-[150px]"
    >
      {icon ? (
        <img src={icon} alt="" className="w-3.5 h-3.5 shrink-0" />
      ) : (
        <span className="w-3.5 h-3.5 rounded-sm bg-studio-active shrink-0" />
      )}
      <span className="truncate">{group.app_name}</span>
      {group.is_active && <span className="w-1.5 h-1.5 rounded-full bg-studio-green shrink-0" />}
    </span>
  );
}
