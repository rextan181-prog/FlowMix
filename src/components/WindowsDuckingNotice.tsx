import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { AlertTriangle, Check } from "lucide-react";
import type { AppLanguage } from "../types/audio";
import { t } from "../lib/i18n";

type WindowsDucking = "mute" | "reduce80" | "reduce50" | "off";

/**
 * Warns when Windows' own "reduce other sounds during calls" setting is on: it ducks everything
 * whenever Discord/Teams open the mic, on top of FlowMix Auto-Ducking. One click turns it off.
 */
export function WindowsDuckingNotice({ language, className = "" }: { language: AppLanguage; className?: string }) {
  const [state, setState] = useState<WindowsDucking | null>(null);
  const [justFixed, setJustFixed] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    invoke<WindowsDucking>("get_windows_ducking")
      .then((s) => alive && setState(s))
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);

  if (justFixed) {
    return (
      <div className={`flex items-start gap-2 rounded border border-studio-green/40 bg-studio-green/10 px-2.5 py-2 text-[11px] text-studio-text ${className}`}>
        <Check className="w-3.5 h-3.5 text-studio-green shrink-0 mt-px" />
        <span>{t(language, "winDuckFixed")}</span>
      </div>
    );
  }
  if (!state || state === "off") return null;

  const amount =
    state === "mute" ? t(language, "winDuckMute") : state === "reduce50" ? "−50%" : "−80%";

  const fix = async () => {
    setBusy(true);
    setError(null);
    try {
      const next = await invoke<WindowsDucking>("disable_windows_ducking");
      setState(next);
      setJustFixed(next === "off");
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className={`flex items-start gap-2 rounded border border-studio-warn/40 bg-studio-warn/10 px-2.5 py-2 text-[11px] ${className}`}>
      <AlertTriangle className="w-3.5 h-3.5 text-studio-warn shrink-0 mt-px" />
      <div className="flex-1 min-w-0 flex flex-col gap-1">
        <span className="text-studio-text break-words">
          {t(language, "winDuckWarn").replace("{amount}", amount)}
        </span>
        {error && <span className="text-studio-danger break-words">{error}</span>}
      </div>
      <button
        type="button"
        disabled={busy}
        onClick={() => void fix()}
        className="shrink-0 px-2 py-1 rounded border border-studio-warn text-studio-warn font-semibold hover:bg-studio-warn/10 disabled:opacity-50"
      >
        {t(language, "winDuckFix")}
      </button>
    </div>
  );
}
