import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  ArrowDownWideNarrow,
  Check,
  ChevronDown,
  Layers,
  Maximize2,
  MousePointerClick,
  PictureInPicture2,
  Power,
  Speaker,
  Stethoscope,
  Volume2,
} from "lucide-react";
import type { AppConfig, AudioSnapshot } from "../types/audio";
import { BrandLogo } from "./BrandLogo";
import { getDistinctDeviceDisplayLabels, normalizeLang, tr } from "../lib/i18n";

interface TrayMenuOpen {
  seq: number;
  problems: number;
}

type Section = "profiles" | "outputs" | null;

/** Right-click menu of the tray icon, drawn by FlowMix instead of the Windows menu. */
export function TrayMenu() {
  const [open, setOpen] = useState<TrayMenuOpen | null>(null);
  const [config, setConfig] = useState<AppConfig | null>(null);
  const [snapshot, setSnapshot] = useState<AudioSnapshot | null>(null);
  const [section, setSection] = useState<Section>(null);
  const rootRef = useRef<HTMLDivElement>(null);
  const latestSeq = useRef(0);
  const renderedSeq = useRef(0);
  const lang = normalizeLang(config?.language);
  useEffect(() => { document.documentElement.lang = lang; }, [lang]);

  useEffect(() => {
    document.documentElement.style.background = "transparent";
    document.body.style.background = "transparent";

    const unlisten = listen<TrayMenuOpen>("traymenu://open", async (e) => {
      // Fresh state on every open; discard responses from superseded requests.
      latestSeq.current = e.payload.seq;
      const [snap, cfg] = await Promise.all([
        invoke<AudioSnapshot>("get_audio_snapshot").catch(() => null),
        invoke<AppConfig>("get_app_config").catch(() => null),
      ]);
      if (latestSeq.current !== e.payload.seq) return;
      setSnapshot(snap);
      setConfig(cfg);
      setSection(null);
      setOpen(e.payload);
    });
    // Native fallback, if selected by Rust, remains attached until restart.
    void unlisten.catch(() => undefined);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        void invoke("tray_menu_action", { seq: renderedSeq.current, id: "close" });
      } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        const items = Array.from(
          rootRef.current?.querySelectorAll<HTMLButtonElement>("button:not(:disabled)") ?? []
        );
        if (items.length === 0) return;
        const at = items.indexOf(document.activeElement as HTMLButtonElement);
        const step = e.key === "ArrowDown" ? 1 : -1;
        const next = at < 0 ? (step > 0 ? 0 : items.length - 1) : (at + step + items.length) % items.length;
        items[next].focus();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => {
      void unlisten.then((u) => u());
      window.removeEventListener("keydown", onKey);
    };
  }, []);

  // Tell the backend our height once rendered (and again when a section opens): it sizes,
  // places and shows the window. No answer means a dead webview, and the Windows menu is used.
  useLayoutEffect(() => {
    if (!open || !rootRef.current) return;
    renderedSeq.current = open.seq;
    const height = Math.ceil(rootRef.current.getBoundingClientRect().height);
    void invoke("tray_menu_ready", { seq: open.seq, height });
  }, [open, section, config, snapshot]);

  const run = useCallback((id: string) => {
    if (open) void invoke("tray_menu_action", { seq: open.seq, id });
  }, [open]);

  if (!open) {
    return <div ref={rootRef} className="w-[232px]" />;
  }

  const profiles = config?.profiles ?? [];
  const activeProfileId = config?.active_profile_id ?? snapshot?.active_profile_id ?? null;
  const activeProfile = profiles.find((p) => p.id === activeProfileId);
  const outputs = snapshot?.outputs ?? [];
  const defaultOutput = outputs.find((d) => d.is_default);
  const aliases = config?.device_aliases ?? {};
  const outputLabels = getDistinctDeviceDisplayLabels(outputs, aliases);
  const hudEnabled = config?.hud?.enabled ?? false;

  return (
    <div
      ref={rootRef}
      className="w-[232px] bg-studio-bg/95 text-studio-text border border-studio-border rounded-md overflow-hidden select-none flex flex-col"
    >
      <header className="flex items-center gap-2 px-2.5 py-1.5 bg-studio-strip border-b border-studio-border">
        <BrandLogo size={16} />
        <div className="min-w-0 leading-tight">
          <div className="text-[10px] font-semibold uppercase tracking-wider">FlowMix</div>
          <div className="text-[10px] text-studio-muted truncate" title={defaultOutput ? outputLabels.get(defaultOutput.id) : undefined}>
            {activeProfile ? activeProfile.name : tr(lang, "No profile", "Без профиля")}
            {defaultOutput ? ` · ${outputLabels.get(defaultOutput.id)}` : ""}
          </div>
        </div>
      </header>

      <div className="py-0.5">
        <Item icon={<Maximize2 />} label={tr(lang, "Show FlowMix", "Показать FlowMix")} onClick={() => run("show")} />
        <Item
          icon={<Stethoscope />}
          label={tr(lang, "Fix My Sound", "Починить звук")}
          onClick={() => run("doctor")}
          trailing={
            open.problems > 0 ? (
              <span className="min-w-[16px] h-4 px-1 rounded-full bg-studio-danger text-on-danger text-[9.5px] font-semibold mono-num flex items-center justify-center">
                {open.problems}
              </span>
            ) : undefined
          }
        />

        <Divider />

        <Toggle
          icon={<ArrowDownWideNarrow />}
          label={tr(lang, "Auto-Ducking", "Авто-приглушение")}
          on={config?.ducking?.enabled ?? false}
          onClick={() => run("ducking:toggle")}
        />
        <Item icon={<Volume2 />} label={tr(lang, "Unmute All", "Снять весь мут")} onClick={() => run("unmute_all")} />
        <Toggle icon={<PictureInPicture2 />} label="Mini-HUD" on={hudEnabled} onClick={() => run("hud:toggle")} />
        <Toggle
          icon={<MousePointerClick />}
          label={tr(lang, "HUD click-through", "Сквозные клики HUD")}
          on={config?.hud?.click_through ?? false}
          disabled={!hudEnabled}
          onClick={() => run("hud:clickthrough")}
          inset
        />

        <Divider />

        <SectionHeader
          icon={<Layers />}
          label={tr(lang, "Profiles", "Профили")}
          value={activeProfile?.name}
          expanded={section === "profiles"}
          onClick={() => setSection(section === "profiles" ? null : "profiles")}
        />
        {section === "profiles" && (
          <Choices
            items={profiles.map((p) => ({ id: `profile:${p.id}`, label: p.name, checked: p.id === activeProfileId }))}
            empty={tr(lang, "No profiles yet", "Профилей пока нет")}
            onPick={run}
          />
        )}
        <SectionHeader
          icon={<Speaker />}
          label={tr(lang, "Output Device", "Устройство вывода")}
          value={defaultOutput ? outputLabels.get(defaultOutput.id) : undefined}
          expanded={section === "outputs"}
          onClick={() => setSection(section === "outputs" ? null : "outputs")}
        />
        {section === "outputs" && (
          <Choices
            items={outputs.map((d) => ({
              id: `output:${d.id}`,
              label: outputLabels.get(d.id) ?? d.name,
              checked: d.is_default,
            }))}
            wrapLabels
            empty={tr(lang, "No output devices", "Нет устройств вывода")}
            onPick={run}
          />
        )}

        <Divider />

        <Item icon={<Power />} label={tr(lang, "Quit FlowMix", "Выйти из FlowMix")} onClick={() => run("quit")} danger />
      </div>
    </div>
  );
}

const ROW =
  "w-full flex items-center gap-2 px-2.5 h-[26px] text-[12px] text-left outline-none transition-colors " +
  "hover:bg-studio-active focus-visible:bg-studio-active disabled:opacity-40 disabled:hover:bg-transparent";

function RowIcon({ children, className = "" }: { children: ReactNode; className?: string }) {
  return (
    <span className={`w-3.5 h-3.5 shrink-0 flex items-center justify-center text-studio-muted [&>svg]:w-3.5 [&>svg]:h-3.5 ${className}`}>
      {children}
    </span>
  );
}

function Item({
  icon,
  label,
  onClick,
  trailing,
  danger = false,
}: {
  icon: ReactNode;
  label: string;
  onClick: () => void;
  trailing?: ReactNode;
  danger?: boolean;
}) {
  return (
    <button type="button" className={`${ROW} group ${danger ? "hover:text-studio-danger focus-visible:text-studio-danger" : ""}`} onClick={onClick}>
      <RowIcon className={danger ? "group-hover:text-studio-danger" : "group-hover:text-studio-accent"}>{icon}</RowIcon>
      <span className="flex-1 truncate">{label}</span>
      {trailing}
    </button>
  );
}

function Toggle({
  icon,
  label,
  on,
  onClick,
  disabled = false,
  inset = false,
}: {
  icon: ReactNode;
  label: string;
  on: boolean;
  onClick: () => void;
  disabled?: boolean;
  inset?: boolean;
}) {
  return (
    <button type="button" role="switch" aria-checked={on} className={`${ROW} group ${inset ? "pl-5" : ""}`} onClick={onClick} disabled={disabled}>
      <RowIcon className={on ? "text-studio-accent" : "group-hover:text-studio-text"}>{icon}</RowIcon>
      <span className="flex-1 truncate">{label}</span>
      <span
        className={`relative w-6 h-3.5 rounded-full shrink-0 transition-colors ${on ? "bg-studio-accent" : "bg-studio-border"}`}
        aria-hidden="true"
      >
        <span
          className={`absolute top-[2px] w-2.5 h-2.5 rounded-full bg-studio-thumb border border-studio-thumb-edge transition-all ${on ? "left-[12px]" : "left-[2px]"}`}
        />
      </span>
    </button>
  );
}

function SectionHeader({
  icon,
  label,
  value,
  expanded,
  onClick,
}: {
  icon: ReactNode;
  label: string;
  value?: string;
  expanded: boolean;
  onClick: () => void;
}) {
  return (
    <button type="button" aria-expanded={expanded} className={`${ROW} group`} onClick={onClick}>
      <RowIcon className="group-hover:text-studio-accent">{icon}</RowIcon>
      <span className="shrink-0">{label}</span>
      <span className="flex-1 min-w-0 truncate text-right text-[10.5px] text-studio-muted">{value}</span>
      <ChevronDown className={`w-3 h-3 shrink-0 text-studio-muted transition-transform ${expanded ? "rotate-180" : ""}`} />
    </button>
  );
}

function Choices({
  items,
  empty,
  onPick,
  wrapLabels = false,
}: {
  items: { id: string; label: string; checked: boolean }[];
  empty: string;
  onPick: (id: string) => void;
  wrapLabels?: boolean;
}) {
  return (
    <div className="mx-1.5 mb-0.5 rounded-md bg-studio-strip border border-studio-border py-0.5 max-h-52 overflow-y-auto">
      {items.length === 0 && <div className="px-3 py-1.5 text-[11px] text-studio-dim">{empty}</div>}
      {items.map((it) => (
        <button
          key={it.id}
          type="button"
          className={`${ROW} ${wrapLabels ? "min-h-6 py-1" : "h-6"} px-2 text-[11.5px] ${it.checked ? "text-studio-accent" : ""}`}
          title={it.label}
          onClick={() => onPick(it.id)}
        >
          <span className="w-3.5 shrink-0 flex justify-center">{it.checked && <Check className="w-3 h-3" />}</span>
          <span className={`flex-1 min-w-0 ${wrapLabels ? "whitespace-normal break-words" : "truncate"}`}>{it.label}</span>
        </button>
      ))}
    </div>
  );
}

function Divider() {
  return <div className="my-0.5 mx-2.5 h-px bg-studio-border" />;
}
