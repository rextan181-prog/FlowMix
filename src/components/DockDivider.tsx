import { useRef } from "react";
import { tr } from "../lib/i18n";
import type { AppLanguage } from "../types/audio";
import { mixerGestureActive } from "../lib/mixerGesture";

const clamp = (pixels: number) => Math.round(Math.min(620, Math.max(152, pixels)));

/** A panel has one height for all tools. Resizing only changes presentation.
 * Do not re-render the audio workspace on every pointer event. */
export function DockDivider({ language }: { language: AppLanguage }) {
  const drag = useRef<{ id: number; top: number; size: number } | null>(null);
  const label = tr(language, "Panel height", "Высота панели");
  const resize = (el: HTMLElement, next: number | null) => {
    const dock = el.parentElement;
    if (!dock || mixerGestureActive()) return;
    if (next === null) dock.style.removeProperty("--panel-h");
    else dock.style.setProperty("--panel-h", clamp(next) + "px");
    el.setAttribute("aria-valuenow", String(dock.offsetHeight));
  };
  return <div role="separator" className="fm-divider" tabIndex={0}
    aria-label={label} aria-orientation="horizontal" aria-valuemin={152} aria-valuemax={620}
    onFocus={e => e.currentTarget.setAttribute("aria-valuenow", String(e.currentTarget.parentElement!.offsetHeight))}
    aria-valuenow={clamp(window.innerHeight * .28)}
    title={label + tr(language, " · Drag or use ↑ ↓ · Double-click to reset", " · Тяните или используйте ↑ ↓ · Двойной щелчок для сброса")}
    onDoubleClick={e => resize(e.currentTarget, null)}
    onKeyDown={e => {
      if (e.altKey || e.ctrlKey || e.metaKey || e.nativeEvent.isComposing) return;
      const dy = e.shiftKey ? 48 : 12;
      const h = e.currentTarget.parentElement!.offsetHeight;
      const next = ({ ArrowUp: h + dy, ArrowDown: h - dy, Home: 152, End: 620, Enter: null } as Record<string, number | null>)[e.key];
      if (next === undefined) return;
      e.preventDefault();
      e.stopPropagation();
      resize(e.currentTarget, next);
    }}
    onPointerDown={e => {
      if (e.button !== 0 || drag.current || mixerGestureActive()) return;
      const el = e.currentTarget;
      el.setPointerCapture(e.pointerId);
      drag.current = { id: e.pointerId, top: e.clientY, size: el.parentElement!.offsetHeight };
    }}
    onPointerMove={e => {
      const start = drag.current;
      if (start?.id === e.pointerId) resize(e.currentTarget, start.size + start.top - e.clientY);
    }}
    onPointerCancel={() => { drag.current = null; }}
    onLostPointerCapture={e => { if (drag.current?.id === e.pointerId) drag.current = null; }}
  />;
}
