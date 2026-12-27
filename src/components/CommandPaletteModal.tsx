import React, { useEffect, useMemo, useRef, useState } from "react";
import { Layers, Mic, Search, Sliders, Speaker, Volume2, X } from "lucide-react";
import type {
  AppChannelGroup,
  AppLanguage,
  AudioDevice,
  AudioProfile,
  DeviceFlow,
} from "../types/audio";
import { getDistinctDeviceDisplayLabels, t, tr } from "../lib/i18n";
import { getGuide } from "../lib/helpGuide";
import { installDialogFocus } from "../lib/appearance";

interface CommandItem {
  id: string;
  group: string;
  label: string;
  badge?: string;
  icon: "scene" | "output" | "input" | "app" | "tool";
  run: () => void;
}

interface CommandPaletteModalProps {
  open: boolean;
  language: AppLanguage;
  deviceAliases: Record<string, string>;
  profiles: AudioProfile[];
  outputs: AudioDevice[];
  inputs: AudioDevice[];
  groups: AppChannelGroup[];
  inputMuted: boolean;
  masterMuted: boolean;
  duckingEnabled: boolean;
  hudEnabled: boolean;
  onClose: () => void;
  onApplyProfile: (id: string) => void;
  onSelectDevice: (id: string, flow: DeviceFlow) => void;
  onToggleAppMute: (appKey: string, muted: boolean) => void;
  onToggleInputMute: () => void;
  onToggleMasterMute: () => void;
  onToggleDucking: () => void;
  onToggleHud: () => void;
  onOpenSettings: () => void;
  /** Opens the guide on an article (null = the first one). */
  onOpenHelp: (articleId: string | null) => void;
}

export function CommandPaletteModal({
  open,
  language,
  deviceAliases,
  profiles,
  outputs,
  inputs,
  groups,
  inputMuted,
  masterMuted,
  duckingEnabled,
  hudEnabled,
  onClose,
  onApplyProfile,
  onSelectDevice,
  onToggleAppMute,
  onToggleInputMute,
  onToggleMasterMute,
  onToggleDucking,
  onToggleHud,
  onOpenSettings,
  onOpenHelp,
}: CommandPaletteModalProps) {
  const [query, setQuery] = useState("");
  const [selectedIdx, setSelectedIdx] = useState(0);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  const resultRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!open) return;
    setQuery("");
    setSelectedIdx(0);
    if (!dialogRef.current) return;
    const uninstall = installDialogFocus(dialogRef.current, () => closeRef.current());
    inputRef.current?.focus({ preventScroll: true });
    return uninstall;
  }, [open]);

  const items = useMemo<CommandItem[]>(() => {
    const out: CommandItem[] = [];
    const outputLabels = getDistinctDeviceDisplayLabels(outputs, deviceAliases);
    const inputLabels = getDistinctDeviceDisplayLabels(inputs, deviceAliases);
    for (const p of profiles) {
      out.push({
        id: `scene:${p.id}`,
        group: t(language, "scenes"),
        label: p.name,
        badge: tr(language, "SCENE", "СЦЕНА"),
        icon: "scene",
        run: () => onApplyProfile(p.id),
      });
    }
    for (const d of outputs) {
      out.push({
        id: `out:${d.id}`,
        group: t(language, "out"),
        label: outputLabels.get(d.id) ?? d.name,
        badge: d.is_default ? t(language, "busDefault") : t(language, "out"),
        icon: "output",
        run: () => onSelectDevice(d.id, "render"),
      });
    }
    for (const d of inputs) {
      out.push({
        id: `in:${d.id}`,
        group: t(language, "in"),
        label: inputLabels.get(d.id) ?? d.name,
        badge: d.is_default ? t(language, "busDefault") : t(language, "in"),
        icon: "input",
        run: () => onSelectDevice(d.id, "capture"),
      });
    }
    for (const g of groups.filter((x) => !x.is_system_service)) {
      out.push({
        id: `app:${g.app_key}`,
        group: tr(language, "Mixer", "Микшер"),
        label: `${g.is_muted ? tr(language, "Unmute", "Включить звук:") : tr(language, "Mute", "Выключить звук:")} ${g.app_name}`,
        badge: g.is_muted ? t(language, "muted") : `${Math.round(g.volume * 100)}%`,
        icon: "app",
        run: () => onToggleAppMute(g.app_key, !g.is_muted),
      });
    }
    out.push(
      {
        id: "tool:mic",
        group: tr(language, "Controls", "Управление"),
        label: inputMuted ? t(language, "micOff") : t(language, "mic"),
        badge: tr(language, "TOGGLE", "ВКЛ/ВЫКЛ"),
        icon: "tool",
        run: onToggleInputMute,
      },
      {
        id: "tool:master",
        group: tr(language, "Controls", "Управление"),
        label: `${t(language, "master")}: ${masterMuted ? tr(language, "unmute", "включить звук") : tr(language, "mute", "выключить звук")}`,
        badge: tr(language, "TOGGLE", "ВКЛ/ВЫКЛ"),
        icon: "tool",
        run: onToggleMasterMute,
      },
      {
        id: "tool:duck",
        group: tr(language, "Controls", "Управление"),
        label: `Auto-Ducking (${duckingEnabled ? tr(language, "on", "вкл") : tr(language, "off", "выкл")})`,
        badge: tr(language, "TOGGLE", "ВКЛ/ВЫКЛ"),
        icon: "tool",
        run: onToggleDucking,
      },
      {
        id: "tool:hud",
        group: tr(language, "Controls", "Управление"),
        label: `${tr(language, "Mini-HUD", "Мини-HUD")} (${hudEnabled ? tr(language, "shown", "показан") : tr(language, "hidden", "скрыт")})`,
        badge: tr(language, "WINDOW", "ОКНО"),
        icon: "tool",
        run: onToggleHud,
      },
      {
        id: "tool:settings",
        group: tr(language, "Controls", "Управление"),
        label: t(language, "settings"),
        badge: tr(language, "WINDOW", "ОКНО"),
        icon: "tool",
        run: onOpenSettings,
      },
      {
        id: "tool:help",
        group: tr(language, "Controls", "Управление"),
        label: t(language, "helpBtn"),
        badge: "F1",
        icon: "tool",
        run: () => onOpenHelp(null),
      }
    );
    // Guide article titles, so typing "equalizer" or "profile" in Ctrl+K also finds the how-to.
    for (const a of getGuide(language).articles) {
      out.push({
        id: `help:${a.id}`,
        group: t(language, "helpBtn"),
        label: a.title,
        badge: "?",
        icon: "tool",
        run: () => onOpenHelp(a.id),
      });
    }
    return out;
  }, [
    language,
    deviceAliases,
    profiles,
    outputs,
    inputs,
    groups,
    inputMuted,
    masterMuted,
    duckingEnabled,
    hudEnabled,
    onApplyProfile,
    onSelectDevice,
    onToggleAppMute,
    onToggleInputMute,
    onToggleMasterMute,
    onToggleDucking,
    onToggleHud,
    onOpenSettings,
    onOpenHelp,
  ]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return items.slice(0, 14);
    return items
      .filter(
        (it) =>
          it.label.toLowerCase().includes(q) ||
          it.group.toLowerCase().includes(q) ||
          (it.badge ?? "").toLowerCase().includes(q)
      )
      .slice(0, 14);
  }, [items, query]);

  useEffect(() => {
    if (!open) return;
    const selected = Math.min(selectedIdx, Math.max(0, filtered.length - 1));
    if (selected !== selectedIdx) setSelectedIdx(selected);
    resultRef.current?.querySelector(`[data-result-index="${selected}"]`)?.scrollIntoView({ block: "nearest" });
  }, [open, selectedIdx, filtered.length]);

  if (!open) return null;

  const handleKeyDown = (e: React.KeyboardEvent) => {
    // Only search-input navigation may run the highlighted result. Native buttons
    // own Enter/Space; Tab to Close must NEVER change the audio profile.
    if (e.target !== inputRef.current || e.defaultPrevented || e.nativeEvent.isComposing || e.ctrlKey || e.metaKey || e.altKey) return;
    if (e.key === "Escape") {
      e.preventDefault();
      onClose();
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      setSelectedIdx((i) => Math.min(Math.max(0, filtered.length - 1), i + 1));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setSelectedIdx((i) => Math.max(0, i - 1));
    } else if (e.key === "Enter" && filtered[selectedIdx]) {
      e.preventDefault();
      filtered[selectedIdx].run();
      onClose();
    }
  };

  return (
    <div
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
      className="fixed inset-0 z-50 bg-studio-scrim/70 flex items-start justify-center p-4 sm:pt-12"
    >
      <div
        ref={dialogRef}
        tabIndex={-1}
        role="dialog"
        aria-modal="true"
        aria-label={tr(language, "Command palette", "Палитра команд")}
        className="w-full max-w-lg max-h-full bg-studio-strip border border-studio-border rounded overflow-hidden shadow-2xl flex flex-col"
      >
        <div className="px-3 py-2 bg-studio-bg border-b border-studio-border flex items-center gap-2">
          <Search className="w-4 h-4 text-studio-accent shrink-0" />
          <input
            ref={inputRef}
            type="text"
            aria-label={t(language, "cmdPalettePlaceholder")}
            onKeyDown={handleKeyDown}
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              setSelectedIdx(0);
            }}
            placeholder={t(language, "cmdPalettePlaceholder")}
            className="flex-1 bg-transparent text-xs text-studio-text placeholder:text-studio-dim focus:outline-none"
          />
          <button
            type="button"
            onClick={onClose}
            aria-label={tr(language, "Close", "Закрыть")}
            className="p-0.5 text-studio-muted hover:text-studio-text"
          >
            <X className="w-3.5 h-3.5" />
          </button>
        </div>

        <div ref={resultRef} className="min-h-0 max-h-72 overflow-y-auto divide-y divide-studio-border/40">
          {filtered.length === 0 ? (
            <div className="px-3 py-4 text-center text-xs text-studio-dim">
              {t(language, "cmdPaletteEmpty")}
            </div>
          ) : (
            filtered.map((item, idx) => (
              <button
                key={item.id}
                data-result-index={idx}
                type="button"
                onClick={() => {
                  item.run();
                  onClose();
                }}
                onMouseEnter={() => setSelectedIdx(idx)}
                onFocus={() => setSelectedIdx(idx)}
                className={`w-full px-3 py-2 flex items-center justify-between gap-2 text-left text-xs transition-colors ${
                  idx === selectedIdx
                    ? "bg-studio-active text-studio-text"
                    : "text-studio-muted hover:bg-studio-bg"
                }`}
              >
                <div className="flex items-center gap-2 min-w-0">
                  {item.icon === "scene" ? (
                    <Layers className="w-3.5 h-3.5 text-studio-accent shrink-0" />
                  ) : item.icon === "output" ? (
                    <Speaker className="w-3.5 h-3.5 text-studio-accent shrink-0" />
                  ) : item.icon === "input" ? (
                    <Mic className="w-3.5 h-3.5 text-studio-green shrink-0" />
                  ) : item.icon === "app" ? (
                    <Volume2 className="w-3.5 h-3.5 text-studio-text shrink-0" />
                  ) : (
                    <Sliders className="w-3.5 h-3.5 text-studio-warn shrink-0" />
                  )}
                  <span className="text-[10px] uppercase tracking-wider text-studio-dim w-14 shrink-0">
                    {item.group}
                  </span>
                  <span className="truncate font-medium">{item.label}</span>
                </div>
                {item.badge && (
                  <span className="text-[10px] mono-num px-1.5 py-0.5 rounded-sm bg-studio-bg border border-studio-border text-studio-accent shrink-0">
                    {item.badge}
                  </span>
                )}
              </button>
            ))
          )}
        </div>
      </div>
    </div>
  );
}
