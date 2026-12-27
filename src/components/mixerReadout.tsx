import { useRef, useState, type RefObject } from "react";
import type { AppLanguage } from "../types/audio";
import { t } from "../lib/i18n";
import { appVolumeDbString, formatPercent, linearToDbString } from "../lib/meterStore";

interface MixerReadoutProps {
  language: AppLanguage;
  volume: number;
  label: string;
  disabled?: boolean;
  muted: boolean;
  app?: boolean;
  peak?: RefObject<HTMLSpanElement>;
  unverified?: boolean;
  onCommit: (volume: number) => void;
}

/** Editing is local and never writes on keydown except for an explicit Enter.
 * The parent key scopes a draft to its profile and exact target. */
export function MixerReadout({
  language, volume, label, disabled, muted, app, peak, unverified, onCommit,
}: MixerReadoutProps) {
  const [draft, setDraft] = useState<string | null>(null);
  const editing = useRef(false);
  const button = useRef<HTMLButtonElement | null>(null);
  const finish = (commit: boolean, returnFocus = false) => {
    if (!editing.current || draft === null) return;
    editing.current = false;
    setDraft(null);
    const text = draft.trim().replace(/%$/, "").replace(",", ".").trim();
    const value = Number(text);
    if (commit && !disabled && /^\d+(?:\.\d+)?$/.test(text) && Number.isFinite(value)) {
      onCommit(Math.min(100, value) / 100);
    }
    if (returnFocus) requestAnimationFrame(() => button.current?.focus({ preventScroll: true }));
  };
  const db = muted ? t(language, "muted") : (app ? appVolumeDbString(volume) : linearToDbString(volume));
  const tip = disabled ? t(language, "lockedTag") : t(language, "clickToTypeVol");
  return (
    <div className="mx-readout">
      {draft !== null ? (
        <input type="text" inputMode="decimal" value={draft} aria-label={label} disabled={disabled}
          onChange={e => setDraft(e.target.value)}
          onBlur={() => finish(true)}
          onKeyDown={e => {
            if (e.nativeEvent.isComposing || e.ctrlKey || e.metaKey || e.altKey) return;
            if (e.key === "Enter" || e.key === "Escape") {
              e.preventDefault();
              e.stopPropagation();
              finish(e.key === "Enter", true);
            }
          }}
          autoFocus onFocus={e => e.currentTarget.select()} />
      ) : (
        <button ref={button} type="button" disabled={disabled} title={tip}
          aria-label={`${label}, ${formatPercent(volume)}, ${db}. ${tip}`}
          onClick={() => {
            editing.current = true;
            setDraft(String(Math.round(volume * 100)));
          }}>
          <strong>{formatPercent(volume)}</strong>
          <small>{db}</small>
        </button>
      )}
      {(peak || unverified) && (
        <div className="mx-peak"><small>PK</small><span ref={unverified ? undefined : peak}>{unverified ? "—" : "−∞"}</span></div>
      )}
    </div>
  );
}
