import { memo, useLayoutEffect, useRef, useState } from "react";
import type { AppLanguage } from "../types/audio";
import { tr } from "../lib/i18n";
import { setMascotPreference, useMascotPreference } from "../lib/mascotPreference";
import { MascotField } from "../mascot-preview/MascotField";
import "../mascot-preview/mascot-art.css";
import "./mascot-floor.css";
const ignoreMode = () => {};
type ArenaBounds = { left: number; top: number; width: number; height: number };
/** A scrolled dock card can be taller than its visible viewport. Anchor the
 *  full-size mascot inside the *visible* slice rather than the clipped bottom.
 *  Event-driven geometry only; no polling or additional layout height. */
function useVisibleArena(host: React.RefObject<HTMLDivElement>): ArenaBounds | null {
  const [bounds, setBounds] = useState<ArenaBounds | null>(null);
  useLayoutEffect(() => {
    const node = host.current;
    if (!node) return;
    const dock = node.closest<HTMLElement>("#flowmix-dock-controls");
    const calculate = () => {
      const area = node.getBoundingClientRect();
      let left = Math.max(0, area.left), top = Math.max(0, area.top);
      let right = Math.min(document.documentElement.clientWidth, area.right);
      let bottom = Math.min(document.documentElement.clientHeight, area.bottom);
      if (dock) {
        const rect = dock.getBoundingClientRect();
        // client dimensions also exclude native vertical/horizontal scrollbars.
        const dockLeft = rect.left + dock.clientLeft;
        const dockTop = rect.top + dock.clientTop;
        left = Math.max(left, dockLeft);
        top = Math.max(top, dockTop);
        right = Math.min(right, dockLeft + dock.clientWidth);
        bottom = Math.min(bottom, dockTop + dock.clientHeight);
      }
      const offsetX = Math.max(0, Math.ceil(left - area.left));
      const offsetY = Math.max(0, Math.ceil(top - area.top));
      const width = Math.max(0, Math.floor(right - area.left - offsetX));
      const height = Math.max(0, Math.floor(bottom - area.top - offsetY));
      const next = width >= 104 && height >= 64
        ? { left: offsetX, top: offsetY, width, height } : null;
      setBounds(previous => previous?.left === next?.left && previous?.top === next?.top &&
        previous?.width === next?.width && previous?.height === next?.height ? previous : next);
    };
    calculate();
    window.addEventListener("resize", calculate);
    // Capture nested dock scrolling as well as root-window scrolling.
    window.addEventListener("scroll", calculate, { capture: true, passive: true });
    const resize = new ResizeObserver(calculate);
    resize.observe(node);
    if (dock) resize.observe(dock);
    const intersection = new IntersectionObserver(calculate);
    intersection.observe(node);
    return () => {
      window.removeEventListener("resize", calculate);
      window.removeEventListener("scroll", calculate, true);
      resize.disconnect();
      intersection.disconnect();
    };
  }, [host]);
  return bounds;
}
/** Fill only the visible part of existing empty dock-card slot. Never add intrinsic layout height. */
export const MascotFloor = memo(function MascotFloor({ language }: { language: AppLanguage }) {
  const host = useRef<HTMLDivElement>(null);
  const field = useRef<HTMLDivElement>(null);
  const bounds = useVisibleArena(host);
  return <div ref={host} className="flowmix-mascot-host" data-testid="flowmix-mascot-host">
    {bounds && <div ref={field} className="flowmix-mascot-floor" data-testid="flowmix-mascot-floor" style={bounds}>
      <MascotField playfield={field} enabled forceStatic={false} onModeChange={ignoreMode}
        nativeRequired yarnLabel={tr(language, "Yarn ball: drag and release with the mouse", "\u041a\u043b\u0443\u0431\u043e\u043a: \u043c\u044b\u0448\u044c\u044e")}/>
    </div>}
  </div>;
});
export function MascotSettings({ language }: { language: AppLanguage }) {
  const enabled = useMascotPreference();
  const [unpersisted, setUnpersisted] = useState(false);
  return <div className="mt-1 border-t border-studio-border pt-2">
    <label className="flex items-center gap-2 text-studio-text">
      <input type="checkbox" checked={enabled} onChange={(event) => {
        setUnpersisted(!setMascotPreference(event.currentTarget.checked));
      }}/>
      {tr(language, "Studio kitten", "\u041a\u043e\u0442\u0438\u043a \u0432 \u0441\u0442\u0443\u0434\u0438\u0438")}
    </label>
    <p className="mt-1 text-[11px] text-studio-muted">
      {tr(language, "Mouse-only play; pauses when the mixer is inactive. Reduced motion uses a still image.",
        "\u0418\u0433\u0440\u0430 \u043c\u044b\u0448\u044c\u044e. \u041f\u0430\u0443\u0437\u0430 \u043f\u0440\u0438 \u043d\u0435\u0430\u043a\u0442\u0438\u0432\u043d\u043e\u043c \u043e\u043a\u043d\u0435. \u041f\u0440\u0438 \u0443\u043c\u0435\u043d\u044c\u0448\u0435\u043d\u0438\u0438 \u0430\u043d\u0438\u043c\u0430\u0446\u0438\u0438 \u043a\u0430\u0440\u0442\u0438\u043d\u043a\u0430 \u0441\u0442\u0430\u0442\u0438\u0447\u043d\u0430\u044f.")}
    </p>
    {unpersisted && <p role="status" className="mt-1 text-[11px] text-studio-warn">
      {tr(language, "Saved for this session only.", "\u0421\u043e\u0445\u0440\u0430\u043d\u0435\u043d\u043e \u0442\u043e\u043b\u044c\u043a\u043e \u043d\u0430 \u044d\u0442\u0443 \u0441\u0435\u0441\u0441\u0438\u044e.")}
    </p>}
  </div>;
}
