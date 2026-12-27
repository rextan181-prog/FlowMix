import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  ArrowLeftRight, Check, ChevronLeft, ChevronRight, Command, Headphones, Keyboard,
  Mic, MicOff, MousePointerClick, Settings2, ShieldCheck, X,
} from "lucide-react";
import type { AppChannelGroup, AppConfig, AppLanguage, AudioSnapshot } from "../types/audio";
import { getDistinctDeviceDisplayLabels, t, tr } from "../lib/i18n";
import { useAppIcon } from "../lib/iconStore";
import { CHAT_OR_BROWSER_EXE } from "../lib/appClasses";
import { BrandLogo } from "./BrandLogo";
import { AppearancePicker, MotionChoice } from "./AppearancePicker";
import { APPEARANCE_THEME_NAMES, installDialogFocus, type AppearancePreferences } from "../lib/appearance";
import { isApplicationTrigger } from "../lib/meterStore";
import { useMascotPreference } from "../lib/mascotPreference";
import { useMotionPreference } from "../lib/onboardingMotion";
import { readPause, pauseSetup } from "../lib/onboardingPause";
import { isKnobBinding, validChoices, type EndpointChoice, type OnboardingResult } from "../lib/onboardingApply";

interface OnboardingModalProps {
  open: boolean;
  firstRun: boolean;
  language: AppLanguage;
  appearance: AppearancePreferences;
  config: AppConfig;
  snapshot: AudioSnapshot | null;
  onLanguageChange: (language: AppLanguage) => Promise<void>;
  onSkip: () => Promise<void>;
  onCancel: () => void;
  onComplete: (result: OnboardingResult) => Promise<void>;
}

// A fresh draft per opening, not per snapshot or config publication.
export function OnboardingModal(props: OnboardingModalProps) {
  return props.open ? <Setup {...props} /> : null;
}

function Setup({ firstRun, language, appearance, config, snapshot, onLanguageChange,
  onSkip, onCancel, onComplete }: OnboardingModalProps) {
  const l = (en: string, ru: string) => tr(language, en, ru);
  const [baseline] = useState(config);
  const [resume] = useState(() => firstRun ? readPause() : null);
  const [step, setStep] = useState(resume?.step ?? 0);
  const [backwards, setBackwards] = useState(false);
  const [draft, setDraft] = useState<AppearancePreferences>(resume?.appearance ?? appearance);
  const preference = useMotionPreference();
  const mascotPreference = useMascotPreference();
  const [reduce, setReduce] = useState(resume?.reducedMotion ?? preference);
  const [mascot, setMascot] = useState(resume?.mascot ?? mascotPreference);
  const [consent, setConsent] = useState(false);
  const [output, setOutput] = useState<EndpointChoice | null>(null);
  const [input, setInput] = useState<EndpointChoice | null>(null);
  const [confirmPause, setConfirmPause] = useState(false);
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const [partial, setPartial] = useState(false);
  const busy = useRef(false);
  const dialogRef = useRef<HTMLDivElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const pauseRef = useRef<HTMLButtonElement>(null);
  const lastStep = useRef(step);
  const escapeAction = useRef<() => void>(() => {});
  escapeAction.current = () => {
    if (busy.current) return;
    if (firstRun) setConfirmPause(prev => !prev);
    else onCancel();
  };
  useLayoutEffect(() => installDialogFocus(dialogRef.current!, () => escapeAction.current()), []);
  useLayoutEffect(() => {
    if (lastStep.current !== step) {
      lastStep.current = step;
      if (scrollRef.current) scrollRef.current.scrollTop = 0;
      dialogRef.current?.focus({ preventScroll: true });
    }
    if (confirmPause) pauseRef.current?.focus();
  }, [step, confirmPause]);

  const outputs = snapshot?.outputs ?? [];
  const inputs = snapshot?.inputs ?? [];
  const groups = snapshot?.groups ?? [];
  const aliases = config.device_aliases ?? {};
  const outputLabels = getDistinctDeviceDisplayLabels(outputs, aliases);
  const inputLabels = getDistinctDeviceDisplayLabels(inputs, aliases);
  const defaultOutput = snapshot?.default_output_id ?? null;
  const defaultInput = snapshot?.default_input_id ?? null;
  const none = l("Not available", "Недоступно");
  const currentOutput = defaultOutput && outputLabels.get(defaultOutput) || none;
  const currentInput = defaultInput && inputLabels.get(defaultInput) || none;
  const choices = [output, input].filter((item): item is EndpointChoice => !!item);
  const valid = !choices.length || (!!snapshot && validChoices(snapshot, choices));
  useEffect(() => { if (!valid) setConsent(false); }, [valid]);

  const { toggle_devices: pair, ducking } = baseline;
  const paired = Boolean(pair.device_a_id && pair.device_b_id);
  const [usePair, setUsePair] = useState(paired);
  const [devA, setDevA] = useState(pair.device_a_id ?? "");
  const [devB, setDevB] = useState(pair.device_b_id ?? "");
  const pairEdited = paired !== usePair || (usePair && (pair.device_a_id !== devA || pair.device_b_id !== devB));
  const invalidPair = pairEdited && usePair && (devA === devB || !outputLabels.has(devA) || !outputLabels.has(devB));
  const guardActive = baseline.safe_new_app_ceiling != null && baseline.peak_guard?.enabled === true;
  const knobActive = baseline.hotkeys.some(b => b.enabled && isKnobBinding(b));
  const [earGuard, setEarGuard] = useState(guardActive);
  const [knob, setKnob] = useState(knobActive);
  const [duckOn, setDuckOn] = useState(ducking.enabled);
  const [triggerKey, setTriggerKey] = useState(ducking.trigger_app_key || "__mic__");
  const [targets, setTargets] = useState(ducking.target_app_keys);
  const userApps = useMemo(() => {
    const seen = new Set<string>();
    return groups.filter(g => {
      if (g.app_key === "__system_sounds__" || g.is_system_service || seen.has(g.app_key)) return false;
      seen.add(g.app_key);
      return true;
    });
  }, [groups]);
  const guardApps = userApps.filter(g => CHAT_OR_BROWSER_EXE.test(g.app_key));
  const appName = (key: string) => userApps.find(g => g.app_key === key)?.app_name ?? key;
  const triggerName = triggerKey === "__mic__" ? t(language, "duckDefaultMic")
    : triggerKey.startsWith("input::") ? inputLabels.get(triggerKey.slice(7)) ?? none
    : triggerKey.startsWith("output::") ? outputLabels.get(triggerKey.slice(8)) ?? none
    : appName(triggerKey);
  const targetChoices = userApps.filter(g => g.app_key !== triggerKey);
  const effectiveTargets = targets.filter(k => k !== triggerKey);
  const targetsChanged = JSON.stringify(targets) !== JSON.stringify(ducking.target_app_keys);
  const duckChanged = duckOn !== ducking.enabled || (duckOn && (triggerKey !== ducking.trigger_app_key || targetsChanged));
  const mode = targetsChanged || !ducking.enabled && duckOn && !effectiveTargets.length
    ? effectiveTargets.length ? "targets" : "all_except" : ducking.duck_mode ?? "targets";
  const consentRequired = isApplicationTrigger(triggerKey) &&
    (triggerKey !== ducking.trigger_app_key || ducking.isolated_app_meter !== true);
  const toggleTarget = (key: string) => setTargets(prev => prev.includes(key) ? prev.filter(k => k !== key) : [...prev, key]);

  const run = async (operation: () => Promise<void>, applying = false) => {
    if (busy.current) return;
    busy.current = true;
    setSaving(true);
    setError("");
    try { await operation(); }
    catch (err) {
      if (applying) { setPartial(true); setConsent(false); }
      setError(String(err));
      dialogRef.current?.focus({ preventScroll: true });
    } finally {
      busy.current = false;
      setSaving(false);
    }
  };

  const canApply = valid && !invalidPair && (!choices.length || consent);
  const finish = () => {
    if (!canApply) return;
    void run(() => onComplete({
      baseline,
      appearance: firstRun || draft.design !== appearance.design || draft.theme !== appearance.theme || draft.viewMode !== appearance.viewMode || partial ? draft : null,
      reducedMotion: reduce !== preference || partial ? reduce : null,
      mascot: mascot !== mascotPreference || partial ? mascot : null,
      defaults: choices, windowsConsent: consent,
      toggleDevices: pairEdited ? { device_a_id: usePair ? devA : null, device_b_id: usePair ? devB : null } : null,
      ducking: duckChanged ? duckOn ? { ...ducking, enabled: true, trigger_app_key: triggerKey,
        target_app_keys: effectiveTargets, duck_mode: mode } : { ...ducking, enabled: false } : null,
      earGuard: earGuard !== guardActive ? { enabled: earGuard, appKeys: guardApps.map(g => g.app_key) } : null,
      knobHotkeys: knob !== knobActive ? knob : null,
    }), true);
  };
  const go = (next: number) => {
    if (busy.current) return;
    setError("");
    setConfirmPause(false);
    setConsent(false);
    setBackwards(next < step);
    setStep(next);
  };
  const later = () => {
    if (!pauseSetup({ step, appearance: draft, reducedMotion: reduce, mascot })) {
      setError(l("The draft is only available in this window. You can close setup now.",
        "Черновик сохранён только в этом окне. Можно закрыть мастер."));
      return;
    }
    onCancel();
  };
  const titles = [
    firstRun ? t(language, "obWelcome") : t(language, "settingsRunWizard"),
    l("Which mixer suits you?", "Какой микшер вам подходит?"),
    l("Make it yours", "Оформление"), l("Your sound", "Ваш звук"),
    l("Review your choices", "Проверьте настройки"),
  ];
  const descriptions = [
    l("Adjust each app separately. Start with a few choices you can change later in Settings.",
      "Управляйте громкостью каждого приложения отдельно. Все параметры можно изменить позже в настройках."),
    l("Choose a view and try its sliders. Both examples are silent. Switch views at any time.",
      "Выберите вид и попробуйте регуляторы. Оба примера без звука. Режим можно сменить в любой момент."),
    l("Try a theme with the mixer you chose.", "Посмотрите, как выбранный микшер выглядит в разных темах."),
    l("Keep Windows defaults or choose new ones. App routing is managed separately.",
      "Оставьте устройства Windows или выберите другие. Маршруты приложений настраиваются отдельно."),
    l("Only the changes shown here will be applied.", "Применятся только выбранные изменения."),
  ];
  const devicesChanged = l("Devices changed. Review your choices or keep the current defaults.",
    "Состав устройств изменился. Проверьте выбор или оставьте текущие устройства.");
  const selectClass = "ob-select";
  const unavailable = (id: string, labels: Map<string, string>) => id && !labels.has(id)
    ? <option value={id} disabled>{aliases[id] ?? none} · {l("Offline", "Отключено")}</option> : null;
  const keepDevices = () => { setInput(null); setOutput(null); setConsent(false); };
  const roleHint = l("A new default affects all three Windows roles — Console, Multimedia and Communications, including calls.",
    "Новый выбор изменит все три роли Windows — Console, Multimedia и Communications, включая звонки.");
  const invalidPairText = l("Choose two different available outputs or turn off A/B.",
    "Укажите два разных доступных выхода или отключите A/B.");
  const enabledText = (enabled: boolean) => enabled ? l("On", "Вкл.") : l("Off", "Выкл.");
  return (
    <div className="ob-overlay">
      <div role="dialog" aria-modal="true" aria-labelledby="ob-title" aria-describedby="ob-desc"
        tabIndex={-1} ref={dialogRef} className="fm-onboarding" data-step={step + 1}
        data-theme={draft.theme} data-ob-reduced={reduce || undefined} lang={language} aria-busy={saving}>
        <div className="ob-header">
          <BrandLogo size={25} /><strong>FlowMix</strong>
          <span className="ob-step mono-num" aria-live="polite">{step + 1} / {titles.length}</span>
          <button type="button" data-ob="close" onClick={() => escapeAction.current()} disabled={saving}
            aria-label={firstRun ? l("Pause setup", "Прервать настройку") : l("Close", "Закрыть")}><X size={18}/></button>
        </div>
        <div className="ob-progress" aria-hidden="true"><span style={{transform: "scaleX(" + (step + 1) / titles.length + ")"}} /></div>
        <div className="ob-scroll" ref={scrollRef}>
          <fieldset disabled={saving} key={step} className="ob-page" data-back={backwards}>
            <div className="ob-heading" aria-live="polite">
              <h1 id="ob-title">{titles[step]}</h1>
              <p id="ob-desc">{descriptions[step]}</p>
            </div>
            {step === 0 && <>
              <div className="ob-languages" role="group" aria-label={t(language, "obLangLabel")}>
                {(["ru", "en"] as const).map(lang => (
                  <button type="button" key={lang} lang={lang} aria-pressed={lang === language}
                    onClick={() => lang !== language && void run(() => onLanguageChange(lang))}>
                    {lang === "ru" ? "Русский" : "English"}
                    {lang === language && <Check size={16}/>}
                  </button>
                ))}
              </div>
              <p className="ob-hint">{l("Language is saved immediately.", "Язык сохраняется сразу.")}</p>
              <MotionChoice language={language} value={reduce} onChange={setReduce}/>
              {userApps.length > 0 && <Section label={l("Apps in the mixer", "Приложения в микшере")}>
                <div className="flex flex-wrap gap-1.5">
                  {userApps.slice(0, 6).map(g => <AppChip key={g.app_key} group={g}/>)}
                  {userApps.length > 6 && <span>+{userApps.length - 6}</span>}
                </div>
              </Section>}
            </>}
            {step === 1 && <AppearancePicker page="layout" language={language} value={draft}
              onChange={setDraft} showTitle={false} showFooter={false}/>}
            {step === 2 && <>
              <AppearancePicker page="theme" language={language} value={draft}
                onChange={setDraft} showTitle={false} showFooter={false}
                reducedMotion={reduce} onMotionChange={setReduce}/>
              <label className="ob-choice">
                <input type="checkbox" checked={mascot} onChange={e => setMascot(e.currentTarget.checked)} />
                <span>{l("Show the mixer cat", "Показывать котика в микшере")}
                  <small>{l("Only when space allows. Reduced motion stops animation.",
                    "Только когда есть место. При уменьшении движения анимация отключается.")}</small>
                </span>
              </label>
            </>}
            {step === 3 && <>
              <div className="ob-devices">
                <label>
                  <span><Headphones size={16}/>{l("Output", "Выход")}</span>
                  <select className="ob-select" data-ob="render" value={output?.id ?? ""}
                    onChange={e => setOutput(e.currentTarget.value
                      ? { flow: "render", id: e.currentTarget.value, from: defaultOutput } : null)}>
                    <option value="">{l("Keep current", "Оставить текущий")}</option>
                    {unavailable(output?.id ?? "", outputLabels)}
                    {outputs.map(d => <option key={d.id} value={d.id} disabled={d.id === defaultOutput}>
                      {outputLabels.get(d.id) ?? d.name}{d.id === defaultOutput && " · Console"}
                    </option>)}
                  </select>
                  <small>{l("Current", "Сейчас")} (Console) · {currentOutput}</small>
                  {!outputs.length && <small>{l("No outputs. Set up later.", "Нет выходов. Настройте позже.")}</small>}
                </label>
                <label>
                  <span><Mic size={16}/>{l("Input", "Вход")}</span>
                  <select className="ob-select" data-ob="capture" value={input?.id ?? ""}
                    onChange={e => setInput(e.currentTarget.value
                      ? { flow: "capture", id: e.currentTarget.value, from: defaultInput } : null)}>
                    <option value="">{l("Keep current", "Оставить текущий")}</option>
                    {unavailable(input?.id ?? "", inputLabels)}
                    {inputs.map(d => <option key={d.id} value={d.id} disabled={d.id === defaultInput}>
                      {inputLabels.get(d.id) ?? d.name}{d.id === defaultInput && " · Console"}
                    </option>)}
                  </select>
                  <small>{l("Current", "Сейчас")} (Console) · {currentInput}</small>
                  {!inputs.length && <small>{l("No inputs. Set up later.", "Нет входов. Настройте позже.")}</small>}
                </label>
              </div>
              <p className="ob-hint">{roleHint} {l("You will confirm this on the next step.",
                "На следующем шаге потребуется подтверждение.")}</p>
              {!valid && <div className="ob-alert" role="alert">{devicesChanged}
                <button type="button" onClick={keepDevices}>{l("Keep current devices", "Оставить текущие устройства")}</button>
              </div>}
              <details className="ob-options">
                <summary>{l("Optional controls", "Дополнительные возможности")}</summary>
                <div>
                  {(outputs.length >= 2 || usePair || paired) && <ToggleRow
                    icon={<ArrowLeftRight size={16}/>} on={usePair} onChange={setUsePair}
                    title={l("A/B output switch", "Переключение выходов A/B")}
                    desc={l("Manual switching only. No automatic fallback.", "Только ручное переключение без автоматической замены.")}>
                    {usePair && <div className="ob-devices">
                      {[devA, devB].map((value, index) => <label key={index}>
                        <span>{l("Output", "Выход")} {index ? "B" : "A"}</span>
                        <select value={value} className="ob-select"
                          onChange={e => (index ? setDevB : setDevA)(e.currentTarget.value)}>
                          <option value="">{l("Choose an output", "Выберите выход")}</option>
                          {unavailable(value, outputLabels)}
                          {outputs.map(d => <option key={d.id} value={d.id}>
                            {outputLabels.get(d.id) ?? d.name}
                          </option>)}
                        </select>
                      </label>)}
                    </div>}
                  </ToggleRow>}
              <ToggleRow
                icon={<ShieldCheck className="w-4 h-4" />}
                title={t(language, "obEarGuard")}
                desc={l("Limit new apps and soften peaks in selected chats and browsers.",
                  "Ограничить громкость новых приложений и сгладить пики в выбранных чатах и браузерах.")}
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
                    <p className="ob-hint">{l("Windows call attenuation can also reduce volume. Review it later under Auto-Ducking.",
                      "Windows может дополнительно снижать громкость при звонке. Проверьте это позже в Auto-Ducking.")}</p>
                    <label className="flex items-center gap-2 min-w-0">
                      <span className="text-[11px] text-studio-muted shrink-0">{t(language, "obDuckWhen")}</span>
                      <select
                        value={triggerKey}
                        onChange={(e) => setTriggerKey(e.target.value)}
                        className={selectClass}
                      >
                        {triggerKey !== "__mic__" && !userApps.some(g => g.app_key === triggerKey) &&
                          <option value={triggerKey}>{triggerName}</option>}
                        <option value="__mic__">{t(language, "duckDefaultMic")}</option>
                        {userApps.map((g) => (
                          <option key={g.app_key} value={g.app_key}>
                            {g.app_name}
                          </option>
                        ))}
                      </select>
                    </label>
                    {consentRequired &&
                      <p className="text-[11px] text-studio-warn">{t(language, "duckConsentOnboarding")}</p>}
                    {targetChoices.length > 0 && (
                      <div className="flex flex-wrap gap-1.5">
                        {targetChoices.map((g) => {
                          const selected = targets.includes(g.app_key);
                          return (
                            <button
                              key={g.app_key}
                              type="button"
                              aria-pressed={selected} title={g.app_name} onClick={() => toggleTarget(g.app_key)}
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
                      {mode === "targets"
                        ? `${t(language, "obDuckTargets")} · ${effectiveTargets.map(appName).join(", ") || "—"}`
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
                </div>
              </details>
              {invalidPair && <p className="ob-alert" role="alert">{invalidPairText}</p>}
            </>}
            {step === 4 && <>
              <dl className="ob-review">
                <dt>{t(language, "obLangLabel")}</dt><dd>{language === "ru" ? "Русский" : "English"}</dd>
                <dt>{t(language, "appearanceSection")}</dt>
                <dd>{draft.design === "fusion" ? "Fusion" : "Classic"}{" · "}{t(language, draft.viewMode === "simple" ? "viewSimple" : "viewStudio")}
                  {" · "}{APPEARANCE_THEME_NAMES[draft.theme]}</dd>
                <dt>{l("Reduce motion", "Уменьшить движение")}</dt><dd>{enabledText(reduce)}</dd>
                <dt>{l("Mixer cat", "Котик")}</dt><dd>{enabledText(mascot)}</dd>
                <dt>{l("Output", "Выход")}</dt>
                <dd>{output ? currentOutput + " → " + (outputLabels.get(output.id) ?? none) : currentOutput}</dd>
                <dt>{l("Input", "Вход")}</dt>
                <dd>{input ? currentInput + " → " + (inputLabels.get(input.id) ?? none) : currentInput}</dd>
                {pairEdited && <><dt>A/B</dt><dd>{usePair
                  ? (outputLabels.get(devA) ?? none) + " ↔ " + (outputLabels.get(devB) ?? none) : enabledText(false)}</dd></>}
                {guardActive !== earGuard && <><dt>{t(language, "obEarGuard")}</dt><dd>{enabledText(earGuard)}</dd></>}
                {knobActive !== knob && <><dt>{t(language, "obKnob")}</dt><dd>{enabledText(knob)}</dd></>}
                {duckChanged && <><dt>Auto-Ducking</dt><dd>{enabledText(duckOn)}
                  {duckOn && <span>{" · "}{triggerName} → {mode === "targets" ? effectiveTargets.map(appName).join(", ") || "—"
                    : t(language, "obDuckAllExcept")}</span>}</dd></>}
              </dl>
              {duckChanged && duckOn && consentRequired && <p className="ob-alert">{t(language, "duckConsentOnboarding")}</p>}
              {!valid && <p role="alert" className="ob-alert">{devicesChanged}</p>}
              {invalidPair && <p role="alert" className="ob-alert">{invalidPairText}</p>}
              {!!choices.length && valid &&
                <label className="ob-choice ob-consent">
                  <input type="checkbox" data-ob="consent" checked={consent} onChange={e => setConsent(e.currentTarget.checked)}/>
                  <span>{l("Set the selected Windows defaults", "Изменить выбранные устройства Windows по умолчанию")}
                    <small>{roleHint}</small>
                  </span>
                </label>}
              <div className="flex flex-col gap-1">
                <Tip icon={<MousePointerClick size={15}/>} text={t(language, "obTipTray")}/>
                <Tip icon={<Command size={15}/>} text={t(language, "obTipPalette")}/>
                <Tip icon={<Settings2 size={15}/>} text={t(language, "obTipSettings")}/>
              </div>
            </>}
          </fieldset>
        </div>

        {error && <div role="alert" className="ob-alert ob-error">
          {partial && <p>{l("Some changes may already be saved. Check them before retrying.",
            "Часть изменений могла сохраниться. Проверьте их перед повторной попыткой.")}</p>}
          {error}
        </div>}

        {confirmPause ? <div className="ob-pause">
          <p>{l("Resume from Settings or on your next launch. Only the visual draft will be saved.",
            "Продолжите в настройках или при следующем запуске. В черновике останется только оформление.")}</p>
          <div className="ob-actions">
            <button type="button" onClick={() => setConfirmPause(false)}>{l("Continue", "Продолжить")}</button>
            <button type="button" ref={pauseRef} data-ob="later" className="ob-primary" onClick={error ? onCancel : later}>
              {error ? l("Close", "Закрыть") : l("Set up later", "Настроить позже")}
            </button>
          </div>
        </div> : <div className="ob-actions">
          <button type="button" data-ob="skip" disabled={saving}
            onClick={() => firstRun ? void run(onSkip) : onCancel()}>
            {firstRun ? t(language, "onboardSkip") : l("Cancel", "Отмена")}
          </button>
          <div className="flex-1"/>
          {step > 0 && <button type="button" disabled={saving} onClick={() => go(step - 1)} data-ob="back">
            <ChevronLeft size={14}/>{t(language, "obBack")}
          </button>}
          {step < 4 ? <button type="button" data-ob="next" className="ob-primary"
            disabled={saving || step === 3 && (!valid || invalidPair)}
            onClick={() => go(step + 1)}>
            {t(language, "obNext")}<ChevronRight size={14}/>
          </button> : <button type="button" data-ob="finish" className="ob-primary"
            disabled={saving || !canApply} onClick={finish}>
            {saving ? l("Saving…", "Сохранение…") : firstRun ? t(language, "obStart") : l("Apply", "Применить")}
          </button>}
        </div>}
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
            className={`block w-3.5 h-3.5 rounded-full bg-studio-thumb border border-studio-border transition-transform ${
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
