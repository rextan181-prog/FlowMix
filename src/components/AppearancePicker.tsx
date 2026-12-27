import { useId, useState, type ReactNode } from "react";
import {
  AudioLines,
  Gamepad2,
  Globe,
  Headphones,
  MessageCircle,
  MonitorPlay,
  Music2,
  Settings,
  Speaker,
  SlidersHorizontal,
} from "lucide-react";
import type { AppLanguage } from "../types/audio";
import "./onboarding.css";
import { t, tr } from "../lib/i18n";
import { THEME_IDS, APPEARANCE_THEME_NAMES, type AppearancePreferences, type ThemeId, type ViewMode } from "../lib/appearance";

/** Native previews share the very same CSS theme token definitions as the app.
 * They are illustrations only: no user audio, device names, meter readings or IPC. */
export interface AppearancePickerProps {
  language: AppLanguage;
  value: AppearancePreferences;
  onChange: (draft: AppearancePreferences) => void;
  disabled?: boolean;
  /** Parent wizard/settings owns Continue, Start, Save and Cancel. */
  showTitle?: boolean;
  showFooter?: boolean;
  /** Settings' smaller dialog uses two theme cards per row, regardless of viewport width. */
  compact?: boolean;
  page?: "layout" | "theme" | "both";
  reducedMotion?: boolean;
  onMotionChange?: (next: boolean) => void;
}

const samples = [
  { icon: MessageCircle, color: "#5865F2", en: "Discord", ru: "Discord", level: 76, meterBars: 6 },
  { icon: Gamepad2, color: "#EA580C", en: "Game", ru: "Игра", level: 61, meterBars: 5 },
  { icon: Music2, color: "#16A34A", en: "Music", ru: "Музыка", level: 44, meterBars: 4 },
] as const;

const extraSamples = [
  { icon: Globe, color: "#2563EB", en: "Browser", ru: "Браузер", level: 60, meterBars: 5 },
  { icon: MonitorPlay, color: "#7C3AED", en: "Stream", ru: "Стрим", level: 53, meterBars: 4 },
] as const;

function MiniIcon({ sample, tiny }: { sample: (typeof samples)[number] | (typeof extraSamples)[number]; tiny?: boolean }) {
  const Icon = sample.icon;
  return (
    <span className={(tiny ? "w-4 h-4" : "w-6 h-6") + " shrink-0 rounded-sm grid place-items-center text-white"}
      style={{ backgroundColor: sample.color }}>
      <Icon className={tiny ? "w-3 h-3" : "w-4 h-4"} aria-hidden="true" />
    </span>
  );
}

/** Decorative sample fader position and segmented meter, never live or measured values. */
function MiniFader({ level, tiny = false }: { level: number; tiny?: boolean }) {
  return (
    <div aria-hidden="true" className="relative min-w-[22px] flex-1 h-1.5 rounded-full bg-studio-track">
      <span className="absolute inset-y-0 left-0 rounded-full bg-studio-accent" style={{ width: level + "%" }} />
      <span className={"absolute top-1/2 -translate-x-1/2 -translate-y-1/2 rounded-full bg-studio-thumb border border-studio-border " +
        (tiny ? "w-2 h-2" : "w-3 h-3")} style={{ left: level + "%" }} />
    </div>
  );
}

function MiniMeter({ bars, vertical = false }: { bars: number; vertical?: boolean }) {
  return (
    <div aria-hidden="true" className={"shrink-0 flex gap-px " + (vertical ? "flex-col-reverse" : "items-center")}>
      {Array.from({ length: 10 }, (_, n) =>
        <span key={n} className={
          (vertical ? "h-[3px] w-[4px]" : "w-[3px] h-[7px]") + " " +
          (n < bars ? "bg-studio-green" : "bg-studio-track")
        } />
      )}
    </div>
  );
}

function SimplePreview({ language, theme, tiny = false }: { language: AppLanguage; theme: ThemeId; tiny?: boolean }) {
  return (
    <div data-theme={theme} aria-hidden="true"
      className={"rounded border border-studio-border bg-studio-bg text-studio-text flex overflow-hidden w-full " + (tiny ? "" : "min-h-[148px]")}>
      <div className={"flex-1 min-w-0 flex flex-col justify-center " + (tiny ? "gap-1 p-1" : "gap-1.5 p-2")}>
        {!tiny && <div className="flex items-center gap-1.5 text-[9px] text-studio-muted min-w-0">
          <span className="px-1.5 py-1 truncate border border-studio-border rounded-sm">
            {tr(language, "Headphones", "Наушники")} ▾
          </span>
          <div className="flex-1 flex min-w-[22px] items-center gap-1">
            <span>{tr(language, "Volume", "Громкость")}</span>
            <MiniFader level={66} tiny />
          </div>
          <span className="px-1 py-1 border border-studio-border rounded-sm truncate">
            {tr(language, "Profile", "Профиль")} ▾
          </span>
        </div>}
        {samples.map((sample) => (
          <div key={sample.en} className={
            "rounded-sm border border-studio-border bg-studio-strip flex items-center min-w-0 " +
            (tiny ? "gap-1 px-1 py-1" : "gap-2 px-2 py-1.5")
          }>
            <MiniIcon sample={sample} tiny={tiny} />
            {!tiny && <span className="w-12 truncate text-[10px] font-semibold">{language === "ru" ? sample.ru : sample.en}</span>}
            <MiniFader level={sample.level} tiny={tiny} />
            <MiniMeter bars={sample.meterBars} />
            {!tiny && <span className="border border-studio-border rounded-sm text-[9px] px-1 text-studio-muted">M</span>}
          </div>
        ))}
        {!tiny && <div className="flex gap-1.5 items-center pt-1 border-t border-studio-border text-[9px] text-studio-muted">
          <span className="px-1.5 py-0.5 border border-studio-border rounded-sm">Auto-Ducking</span>
          <span className="px-1.5 py-0.5 border border-studio-border rounded-sm">EQ</span>
        </div>}
      </div>
    </div>
  );
}

function StudioPreview({ language, theme }: { language: AppLanguage; theme: ThemeId }) {
  return (
    <div data-theme={theme} aria-hidden="true"
      className="rounded border border-studio-border bg-studio-bg text-studio-text flex flex-col w-full overflow-hidden min-h-[148px]">
      <div className="h-7 flex items-center gap-1.5 px-2 border-b border-studio-border bg-studio-strip">
        <SlidersHorizontal className="w-3 h-3 text-studio-accent shrink-0" />
        <span className="text-[9px] font-semibold">{tr(language, "Master", "Мастер")}</span>
        <div className="w-14 flex"><MiniFader level={66} tiny /></div>
        <span className="ml-auto min-w-0 truncate px-1.5 py-0.5 border border-studio-border rounded-sm flex gap-1 items-center text-[8px] text-studio-muted">
          <Headphones className="w-2.5 h-2.5 shrink-0" /> {tr(language, "Headphones", "Наушники")}
        </span>
      </div>
      <div className="flex flex-1 min-w-0">
        <div className="flex-1 min-w-0 flex gap-1 p-1.5">
          <div className="grid grid-cols-5 gap-1 flex-1 min-w-0">
            {[...samples, ...extraSamples].map((sample) => (
              <div key={sample.en} className="rounded-sm min-w-0 border border-studio-border bg-studio-strip flex flex-col gap-1 items-center py-1">
                <MiniIcon sample={sample} tiny />
                <div className="flex gap-1 items-end h-[58px]">
                  <div className="w-1.5 h-full bg-studio-track relative rounded-sm">
                    <div className="absolute bottom-0 w-full bg-studio-accent rounded-sm" style={{ height: sample.level + "%" }} />
                    <div className="absolute left-1/2 -translate-x-1/2 translate-y-1/2 bg-studio-thumb border border-studio-border w-3 h-1.5 rounded-sm"
                      style={{ bottom: sample.level + "%" }} />
                  </div>
                  <MiniMeter bars={sample.meterBars} vertical />
                </div>
              </div>
            ))}
          </div>
          <div className="w-[28%] shrink-0 border-l border-studio-border pl-1 flex flex-col gap-1">
            <div className="text-[8px] truncate text-studio-muted font-semibold">{tr(language, "Device buses", "Шины устройств")}</div>
            <div className="flex-1 flex gap-1 min-w-0">
              {[Headphones, Speaker].map((Icon, index) => (
                <div key={index} className="min-w-0 flex-1 rounded-sm border border-studio-border bg-studio-strip flex flex-col gap-1 items-center p-0.5">
                  <Icon className="w-3 h-3 text-studio-accent" />
                  <div className="flex items-end gap-1 h-[45px]">
                    <div className="relative w-1.5 h-full bg-studio-track rounded-sm">
                      <div className="absolute bottom-0 bg-studio-accent rounded-sm w-full" style={{ height: index ? "40%" : "72%" }} />
                    </div>
                    <MiniMeter bars={index ? 4 : 7} vertical />
                  </div>
                </div>
              ))}
            </div>
          </div>
        </div>
      </div>
      <div className="h-5 px-2 border-t border-studio-border bg-studio-strip flex gap-2 items-center">
        <Gamepad2 className="w-3 h-3 text-studio-muted" />
        <SlidersHorizontal className="w-3 h-3 text-studio-muted" />
        <AudioLines className="w-3 h-3 text-studio-muted" />
        <span className="h-4 px-1.5 border border-studio-accent/60 rounded-sm text-[8px] text-studio-accent flex items-center gap-1">
          <SlidersHorizontal className="w-2.5 h-2.5" />AutoEq
        </span>
      </div>
    </div>
  );
}

/** No audio callbacks. Native range semantics and vertical writing mode keep both
 * samples operable by mouse, touch, and keyboard without crossing into the mixer. */
function Demo({ mode, theme, language }: { mode: ViewMode; theme: ThemeId; language: AppLanguage }) {
  const [levels, setLevels] = useState<number[]>(() => samples.map((s) => s.level));
  const studio = mode === "studio";
  return (
    <div className="ob-demo" data-theme={theme} data-layout={mode}>
      <div className="ob-demo-title">
        <Headphones size={14} /> {tr(language, "Headphones", "Наушники")}
        <span>{tr(language, "Demo", "Пример")}</span>
      </div>
      <div className="ob-demo-controls">
        {samples.map((sample, index) => {
          const name = sample[language];
          return <label key={sample.en} className="ob-demo-channel">
            <MiniIcon sample={sample} tiny={studio} />
            <span>{name}</span>
            <input type="range" min={0} max={100} step={1}
              aria-label={[t(language, studio ? "viewStudio" : "viewSimple"), name, tr(language, "demo volume", "пример громкости")].join(" · ")}
              aria-valuetext={levels[index] + "%"} value={levels[index]}
              onChange={(e) => {
                const value = Number(e.currentTarget.value);
                setLevels((prev) => prev.map((level, i) => i === index ? value : level));
              }}/>
            <strong className="mono-num">{levels[index]}%</strong>
          </label>;
        })}
      </div>
    </div>
  );
}

export function MotionChoice({ language, value, onChange }: {
  language: AppLanguage; value: boolean; onChange: (next: boolean) => void;
}) {
  return <label className="ob-choice">
    <input type="checkbox" checked={value} onChange={(e) => onChange(e.currentTarget.checked)} />
    <span>{tr(language, "Reduce motion", "Уменьшить движение")}
      <small>{tr(language, "Windows motion preferences always apply.", "Если анимация отключена в Windows, она останется выключенной.")}</small>
    </span>
  </label>;
}

function ChoiceLegend({ step, children }: { step: number; children: ReactNode }) {
  return (
    <legend className="w-full pb-2">
      <span className="flex items-center gap-2 text-sm font-semibold text-studio-text">
        <span aria-hidden="true" className="w-6 h-6 shrink-0 rounded-full bg-studio-accent text-on-accent grid place-items-center mono-num text-[11px]">
          {step}
        </span>
        <span>{children}</span>
        <span aria-hidden="true" className="h-px flex-1 bg-studio-border" />
      </span>
    </legend>
  );
}

function ChoiceRadio({ name, checked, onChange, children, description }: {
  name: string;
  checked: boolean;
  onChange: () => void;
  children: ReactNode;
  description?: ReactNode;
}) {
  const descId = useId();
  const titleId = useId();
  return (
    <span className="flex gap-2 items-start text-xs">
      <input type="radio" name={name} checked={checked} onChange={(event) => {
        if (event.target.checked) onChange();
      }} className="w-4 h-4 shrink-0 mt-0.5 accent-studio-accent"
        aria-labelledby={titleId} aria-describedby={description ? descId : undefined} />
      <span className="flex flex-col gap-0.5 min-w-0">
        <span id={titleId} className="text-sm font-semibold text-studio-text break-words">{children}</span>
        {description && <span id={descId} className="text-[11px] text-studio-muted break-words">{description}</span>}
      </span>
    </span>
  );
}

const cardStyle = (chosen: boolean) =>
  "min-w-0 rounded border p-2.5 flex flex-col gap-2 cursor-pointer focus-within:ring-2 focus-within:ring-studio-focus " +
  (chosen ? "border-studio-accent bg-studio-active ring-1 ring-studio-accent" : "border-studio-border bg-studio-bg hover:border-studio-accent/50");

export function AppearancePicker({ language, value, onChange, disabled = false, showTitle = true, showFooter = true, compact = false, page = "both", reducedMotion = false, onMotionChange }: AppearancePickerProps) {
  const scope = useId();
  return (
    <div className="flex flex-col gap-3 min-w-0" data-ob-reduced={reducedMotion || undefined}>
      {showTitle && <h2 className="text-lg font-semibold text-studio-text">
        {t(language, "appearanceTitle")}
      </h2>}
      {page !== "theme" && <fieldset disabled={disabled} className="min-w-0">
        <legend className="mb-2 text-sm font-semibold">{tr(language, "Interface", "Оформление")}</legend>
        <div className="ob-skins">
          {(["classic", "fusion"] as const).map((design) => (
            <label key={design} data-skin={design} className={cardStyle(design === value.design)}>
              <ChoiceRadio name={scope + "-design"} checked={value.design === design}
                onChange={() => onChange({ ...value, design })}>{design === "fusion" ? "Fusion" : "Classic"}</ChoiceRadio>
              <span className="ob-skin" data-theme={value.theme} data-mode={value.viewMode} aria-hidden="true">
                <i/><span>{[.8,.4,.6,.35].map(n => <b key={n} style={{ backgroundSize: value.viewMode === "simple" ? n*100+"% 100%" : "100% "+n*100+"%" }}/>)}</span><em/>
              </span>
              <span className="text-[11px] text-studio-muted">{design === "fusion"
                ? tr(language,"Output groups and side inspector","Группы выходов и боковая панель")
                : tr(language,"Familiar controls and bottom panel","Привычный микшер и панель снизу")}</span>
            </label>
          ))}
        </div>
      </fieldset>}
      {page !== "theme" && <fieldset disabled={disabled} className="min-w-0 disabled:opacity-70">
        {page === "both" ? <ChoiceLegend step={1}>{t(language, "appearanceLayout")}</ChoiceLegend>
          : <legend className="sr-only">{t(language, "appearanceLayout")}</legend>}
        <div className="grid gap-2.5" style={{ gridTemplateColumns: "repeat(auto-fit, minmax(min(100%, 280px), 1fr))" }}>
          {(["simple", "studio"] as ViewMode[]).map((layout) => (
            <div key={layout} className={cardStyle(layout === value.viewMode) + " ob-layout"}>
              <label className="cursor-pointer">
              <ChoiceRadio name={scope + "-layout"} checked={layout === value.viewMode}
                onChange={() => onChange({ ...value, viewMode: layout })}
                description={layout === "simple"
                  ? t(language, "appearanceSimpleDesc")
                  : t(language, "appearanceStudioDesc")}>
                {t(language, layout === "simple" ? "viewSimple" : "viewStudio")}
              </ChoiceRadio>
              </label>
              {page === "layout" ? <Demo mode={layout} language={language} theme={value.theme} />
                : <label className="cursor-pointer" onClick={() => !disabled && onChange({ ...value, viewMode: layout })}>
                    {layout === "simple" ? <SimplePreview language={language} theme={value.theme} /> : <StudioPreview language={language} theme={value.theme} />}
                  </label>}
            </div>
          ))}
        </div>
      </fieldset>}
      {page !== "layout" && <fieldset disabled={disabled} className="min-w-0 disabled:opacity-70">
        {page === "both" ? <ChoiceLegend step={2}>{t(language, "appearanceTheme")}</ChoiceLegend>
          : <legend className="sr-only">{t(language, "appearanceTheme")}</legend>}
        <div className={"grid grid-cols-1 sm:grid-cols-2 gap-2 " + (compact ? "" : "lg:grid-cols-4")}>
          {THEME_IDS.map((theme) => (
            <label key={theme} className={cardStyle(theme === value.theme)}>
              <ChoiceRadio name={scope + "-theme"} checked={theme === value.theme}
                onChange={() => onChange({ ...value, theme })}>{APPEARANCE_THEME_NAMES[theme]}</ChoiceRadio>
              {page === "theme" ? <span aria-hidden="true" data-theme={theme} className="ob-palette">
                <span/><span/><span/><span/>
              </span> : <SimplePreview language={language} theme={theme} tiny />}
            </label>
          ))}
        </div>
      </fieldset>}
      {page === "theme" && <Demo mode={value.viewMode} language={language} theme={value.theme} />}
      {onMotionChange && <MotionChoice language={language} value={reducedMotion} onChange={onMotionChange} />}
      {showFooter && <p className="flex items-center gap-2 pt-2 border-t border-studio-border text-[11px] text-studio-muted">
        <Settings className="w-4 h-4 shrink-0" aria-hidden="true" />
        {t(language, "appearanceFooter")}
      </p>}
    </div>
  );
}
