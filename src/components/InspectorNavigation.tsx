import { type ReactNode, useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { DockTab } from "../lib/helpGuide";
import { mixerGestureActive } from "../lib/mixerGesture";

type Location = { tab: DockTab; expanded: boolean };
type Views = Record<"simple" | "studio", Location>;
const initial: Location = { tab: "ducking", expanded: false };

/** Navigation is independent of backend snapshots. Only the last click during a live
 * mixer gesture may change the geometry when capture ends. */
export function useInspectorNavigation(simple: boolean, compact: boolean, jump?: { tab: DockTab; seq: number } | null) {
  const view = simple ? "simple" : "studio";
  const [views, setViews] = useState<Views>({ simple: initial, studio: initial });
  const intent = useRef(views);
  const section = useRef<HTMLElement>(null);
  const panel = useRef<HTMLElement>(null);
  const body = useRef<HTMLDivElement>(null);
  const offsets = useRef(new Map<DockTab, number>());
  const launcher = useRef<HTMLElement | null>(null);
  const focusPanel = useRef(false);
  const { tab, expanded } = views[view];
  const open = expanded && !compact;

  const navigate = useCallback((next: DockTab, force?: boolean, source?: HTMLElement) => {
    if (simple && next !== "ducking" && next !== "eq") return;
    const old = intent.current[view];
    const expand = force ?? (next !== old.tab || !old.expanded);
    if (source) launcher.current = source;
    focusPanel.current = expand;
    intent.current = { ...intent.current, [view]: { tab: next, expanded: expand } };
    if (!mixerGestureActive()) setViews(intent.current);
  }, [view, simple]);

  useEffect(() => {
    const flush = () => {
      const rail = panel.current?.parentElement;
      if (mixerGestureActive()) {
        if (rail && rail.getAnimations().some((item) => item instanceof CSSTransition && ["width", "height"].includes(item.transitionProperty))) {
          const rect = rail.getBoundingClientRect();
          if (getComputedStyle(rail).getPropertyValue("--side").trim() === "1") rail.style.width = rect.width + "px";
          else rail.style.height = rect.height + "px";
        }
      } else {
        rail?.style.removeProperty("width");
        rail?.style.removeProperty("height");
        setViews(intent.current);
      }
    };
    window.addEventListener("flowmix:mixer-gesture", flush);
    return () => window.removeEventListener("flowmix:mixer-gesture", flush);
  }, []);

  const handled = useRef<number>();
  useLayoutEffect(() => {
    if (!jump || compact || handled.current === jump.seq) return;
    if (simple && jump.tab !== "ducking" && jump.tab !== "eq") return;
    handled.current = jump.seq;
    navigate(jump.tab, true, section.current?.querySelector<HTMLElement>('[data-tool="' + jump.tab + '"]') ?? undefined);
  }, [jump, navigate, compact, simple]);

  // Reveal a newly opened panel in a short window after its track has settled.
  useEffect(() => {
    if (!open) return;
    const surface = panel.current;
    const element = surface?.parentElement;
    if (!element || !surface) return;
    const reveal = () => {
      if (document.activeElement === surface) surface.scrollIntoView({ block: "nearest", behavior: "instant" });
    };
    element.addEventListener("transitionend", reveal);
    return () => element.removeEventListener("transitionend", reveal);
  }, [open, tab]);

  const wasOpen = useRef(false);
  useLayoutEffect(() => {
    const surface = panel.current;
    const scroll = body.current;
    if (!surface || !scroll) return;
    surface.inert = !open;
    if (open) {
      scroll.scrollTop = offsets.current.get(tab) ?? 0;
      if (focusPanel.current) {
        surface.focus({ preventScroll: true });
        surface.scrollIntoView({ block: "nearest", inline: "nearest", behavior: "instant" });
      }
    } else if (wasOpen.current && !compact &&
               (surface.parentElement?.contains(document.activeElement) || document.activeElement === document.body)) {
      const target = launcher.current;
      if (target?.isConnected) target.focus();
    }
    focusPanel.current = false;
    wasOpen.current = open;
  }, [open, tab, views, compact]);

  useEffect(() => {
    if (!open) return;
    const escape = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented || event.isComposing || event.keyCode === 229 ||
          event.repeat || document.querySelector('[aria-modal="true"]:not([hidden]), [role="menu"]:not([hidden])')) return;
      if (event.target instanceof HTMLElement && event.target.closest('input,textarea,[contenteditable="true"]') &&
          !panel.current?.contains(event.target)) return;
      event.preventDefault();
      navigate(tab, false);
    };
    window.addEventListener("keydown", escape);
    return () => window.removeEventListener("keydown", escape);
  }, [navigate, open, tab]);

  return { open, tab, navigate, section, panel, body,
    remember: () => { if (open && body.current) offsets.current.set(tab, body.current.scrollTop); } };
}

/** Mount stateful workspaces on first use. Preserve in-progress forms without
 * duplicating the audio tree. Transient workers opt out on the very first close. */
export function InspectorPage({ active, current, keep = false, children }: {
  active: boolean; current: boolean; keep?: boolean; children: ReactNode;
}) {
  const [visited, setVisited] = useState(active);
  useLayoutEffect(() => { if (active && !visited) setVisited(true); }, [active, visited]);
  if (!active && !(visited && (keep || current))) return null;
  return <div className="fm-page" hidden={!current}>{children}</div>;
}
