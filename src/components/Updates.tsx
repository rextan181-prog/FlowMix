import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { getVersion } from "@tauri-apps/api/app";
import { listen } from "@tauri-apps/api/event";
import { ArrowUpCircle, ExternalLink, RefreshCw, X } from "lucide-react";
import type { AppLanguage, UpdateInfo } from "../types/audio";
import { tr } from "../lib/i18n";

function openReleasePage(url: string) {
  void invoke("open_help_link", { url }).catch(() => {});
}

/** Short error for the UI; the full text stays in the tooltip and the log. */
function shortError(err: unknown): string {
  const text = String(err ?? "");
  return text.length > 90 ? `${text.slice(0, 87)}…` : text;
}

interface UpdateBannerProps {
  language: AppLanguage;
  info: UpdateInfo;
  onDismiss: () => void;
}

/** "FlowMix X is out" strip under the top bar; "Update" downloads, verifies and installs it. */
export function UpdateBanner({ language, info, onDismiss }: UpdateBannerProps) {
  const [phase, setPhase] = useState<"idle" | "downloading" | "installing" | "error">("idle");
  const [percent, setPercent] = useState<number | null>(null);
  const [error, setError] = useState("");

  useEffect(() => {
    const unlisten = listen<{ downloaded: number; total: number | null }>("update://progress", (e) => {
      const { downloaded, total } = e.payload;
      if (total && total > 0) {
        const p = Math.min(100, Math.round((downloaded / total) * 100));
        setPercent(p);
        if (p >= 100) setPhase("installing");
      }
    });
    return () => {
      void unlisten.then((u) => u());
    };
  }, []);

  const busy = phase === "downloading" || phase === "installing";

  const handleUpdate = async () => {
    setPhase("downloading");
    setPercent(null);
    setError("");
    try {
      // On success FlowMix exits here and the installer starts the new version.
      await invoke("install_update");
    } catch (err) {
      setPhase("error");
      setError(String(err));
    }
  };

  let status: string;
  if (phase === "downloading") {
    status = tr(language, "Downloading", "Скачивание") + (percent !== null ? ` ${percent}%` : "…");
  } else if (phase === "installing") {
    status = tr(language, "Installing… FlowMix will restart by itself", "Установка… FlowMix перезапустится сам");
  } else if (phase === "error") {
    status = tr(language, "Update failed: ", "Не удалось обновить: ") + shortError(error);
  } else {
    status = tr(language, `FlowMix ${info.version} is out`, `Вышла FlowMix ${info.version}`) +
      tr(language, ` (you have ${info.current_version})`, ` (у вас ${info.current_version})`);
  }

  return (
    <div className="bg-studio-accent/10 border-b border-studio-accent/60 px-3 py-1 text-[11px] flex items-center justify-between gap-3">
      <span className={`min-w-0 break-words ${phase === "error" ? "text-studio-warn" : "text-studio-text"}`} title={error || undefined}>
        <ArrowUpCircle className="inline w-3.5 h-3.5 mr-1.5 -mt-px text-studio-accent" />
        {status}
      </span>
      <div className="flex items-center gap-3 shrink-0">
        <button
          type="button"
          onClick={() => openReleasePage(info.url)}
          className="inline-flex items-center gap-1 text-studio-muted hover:text-studio-text"
        >
          <ExternalLink className="w-3 h-3" />
          {tr(language, "What's new", "Что нового")}
        </button>
        <button
          type="button"
          disabled={busy}
          onClick={() => void handleUpdate()}
          className="px-2 py-0.5 rounded border border-studio-accent text-studio-accent font-semibold hover:bg-studio-accent/10 disabled:opacity-50 disabled:cursor-wait"
        >
          {phase === "error" ? tr(language, "Try again", "Повторить") : tr(language, "Update", "Обновить")}
        </button>
        {!busy && (
          <button
            type="button"
            onClick={onDismiss}
            title={tr(language, "Later", "Позже")}
            aria-label={tr(language, "Later", "Позже")}
            className="text-studio-muted hover:text-studio-text"
          >
            <X className="w-3.5 h-3.5" />
          </button>
        )}
      </div>
    </div>
  );
}

interface UpdateSettingsSectionProps {
  language: AppLanguage;
  checkUpdates: boolean;
  onSetCheckUpdates: (enabled: boolean) => Promise<void>;
  onUpdateFound: (info: UpdateInfo) => void;
}

/** Settings → Updates: current version, the automatic-check switch and "Check now". */
export function UpdateSettingsSection({ language, checkUpdates, onSetCheckUpdates, onUpdateFound }: UpdateSettingsSectionProps) {
  const [version, setVersion] = useState<string | null>(null);
  const [status, setStatus] = useState<
    { kind: "idle" } | { kind: "checking" } | { kind: "latest" } | { kind: "found"; info: UpdateInfo } | { kind: "error"; message: string }
  >({ kind: "idle" });

  useEffect(() => {
    void getVersion()
      .then(setVersion)
      .catch(() => {});
  }, []);

  const checkNow = async () => {
    setStatus({ kind: "checking" });
    try {
      const info = await invoke<UpdateInfo | null>("check_for_update");
      if (info) {
        setStatus({ kind: "found", info });
        onUpdateFound(info);
      } else {
        setStatus({ kind: "latest" });
      }
    } catch (err) {
      setStatus({ kind: "error", message: String(err) });
    }
  };

  return (
    <section className="bg-studio-bg border border-studio-border rounded p-3 flex flex-col gap-2.5">
      <div className="flex items-center justify-between gap-3">
        <span className="text-[10px] font-semibold uppercase tracking-wider text-studio-muted">
          {tr(language, "Updates", "Обновления")}
        </span>
        {version && <span className="text-[11px] text-studio-dim mono-num">FlowMix {version}</span>}
      </div>

      <label className="flex items-center justify-between gap-3 py-1 cursor-pointer">
        <div>
          <div className="font-medium text-studio-text">
            {tr(language, "Check for updates automatically", "Проверять обновления автоматически")}
          </div>
          <div className="text-[11px] text-studio-dim">
            {tr(
              language,
              "At startup and once a day FlowMix asks github.com whether a new version is out. Nothing is downloaded until you press Update.",
              "При запуске и раз в день FlowMix спрашивает у github.com, вышла ли новая версия. Скачивается только после нажатия «Обновить»."
            )}
          </div>
        </div>
        <input
          type="checkbox"
          checked={checkUpdates}
          onChange={(e) => void onSetCheckUpdates(e.target.checked)}
          className="w-4 h-4 accent-studio-accent cursor-pointer"
        />
      </label>

      <div className="flex items-center gap-3 flex-wrap">
        <button
          type="button"
          disabled={status.kind === "checking"}
          onClick={() => void checkNow()}
          className="inline-flex items-center gap-1.5 px-2.5 py-1 bg-studio-strip border border-studio-border rounded text-[11px] text-studio-text hover:border-studio-accent disabled:opacity-60"
        >
          <RefreshCw className={`w-3.5 h-3.5 text-studio-accent ${status.kind === "checking" ? "animate-spin" : ""}`} />
          {tr(language, "Check now", "Проверить сейчас")}
        </button>
        <span
          className={`text-[11px] min-w-0 break-words ${
            status.kind === "error" ? "text-studio-warn" : status.kind === "found" ? "text-studio-accent" : "text-studio-dim"
          }`}
          title={status.kind === "error" ? status.message : undefined}
        >
          {status.kind === "checking" && tr(language, "Checking…", "Проверяю…")}
          {status.kind === "latest" && tr(language, "You have the latest version.", "У вас последняя версия.")}
          {status.kind === "found" &&
            tr(
              language,
              `Version ${status.info.version} is out: the Update button is at the top of the window.`,
              `Вышла версия ${status.info.version}: кнопка «Обновить» вверху окна.`
            )}
          {status.kind === "error" &&
            tr(language, "Could not check: ", "Не удалось проверить: ") + shortError(status.message)}
        </span>
      </div>
    </section>
  );
}
