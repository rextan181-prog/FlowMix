import type { NativeMascotWindowState } from "./mascotVisibilityPolicy";
type Unlisten = () => void;
export interface MascotWindowPort {
  label: string;
  isVisible(): Promise<boolean>;
  isMinimized(): Promise<boolean>;
  isFocused(): Promise<boolean>;
  onFocusChanged(cb: (event: { payload: boolean }) => void): Promise<Unlisten>;
  onResized(cb: () => void): Promise<Unlisten>;
}
export interface MascotPagePort {
  focused(): boolean;
  onFocus(cb: () => void): Unlisten;
  onBlur(cb: () => void): Unlisten;
  onVisibility(cb: () => void): Unlisten;
  visible(): boolean;
}
/** Native events only; invalidate before every query. Late async answers cannot
 * revive animation after blur/minimize/disposal. Fail closed on IPC errors.
 * A visible but unfocused main window pauses too. No polling. */
export function watchMascotWindow(port: MascotWindowPort, page: MascotPagePort,
  publish: (state: NativeMascotWindowState) => void): Unlisten {
  let alive = true, ready = false, generation = 0, sequence = 0;
  const unlisten: Unlisten[] = [];
  const hidden = () => {
    generation++;
    if (alive) publish({ sequence: ++sequence, visible: false, minimized: false });
  };
  const pageActive = () => page.visible() && page.focused();
  const refresh = () => {
    if (!alive) return;
    hidden();
    if (!ready || !pageActive()) return;
    const token = generation;
    void Promise.resolve().then(() => Promise.all([
      port.isVisible(), port.isMinimized(), port.isFocused(),
    ])).then(([visible, minimized, focused]) => {
      if (!alive || token !== generation || !pageActive()) return;
      publish({ sequence: ++sequence, visible: visible === true && focused === true, minimized: minimized !== false });
    }).catch(() => { if (alive && token === generation) hidden(); });
  };
  const dispose = () => {
    if (!alive) return;
    alive = false; generation++;
    for (const remove of unlisten.splice(0)) {
      try { remove(); } catch { /* native teardown may already have run */ }
    }
  };
  hidden();
  if (port.label !== "main") return dispose;
  try {
    unlisten.push(page.onFocus(refresh));
    unlisten.push(page.onBlur(hidden));
    unlisten.push(page.onVisibility(refresh));
  } catch { dispose(); return dispose; }
  const register = (fn: () => Promise<Unlisten>) =>
    Promise.resolve().then(fn).then((remove) => {
      if (alive) unlisten.push(remove);
      else { try { remove(); } catch { /* already disposed */ } }
    });
  void Promise.allSettled([
    register(() => port.onFocusChanged(({ payload }) => payload ? refresh() : hidden())),
    register(() => port.onResized(refresh)),
  ]).then((results) => {
    if (!alive) return;
    if (results.some(result => result.status !== "fulfilled")) { hidden(); dispose(); return; }
    ready = true; refresh();
  });
  return dispose;
}
