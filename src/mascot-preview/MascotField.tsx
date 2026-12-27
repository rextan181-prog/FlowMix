import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { PointerEvent, RefObject } from "react";
import {
  createMascotScene, resizeMascotScene, setMascotActive, beginYarnDrag,
  moveYarnDrag, releaseYarn, cancelYarnDrag, stepMascotScene,
  needsMascotFrame, getMascotSleepRequest, beginMascotSleep, canPetMascot, petMascot, type MascotScene,
} from "../lib/mascotPhysics";
import { resolveMascotMode, type MascotMode, type NativeMascotWindowState } from "../lib/mascotVisibilityPolicy";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { watchMascotWindow } from "../lib/mascotNativeWindow";
import { CatArt, YarnArt } from "./MascotArt";

const DEMO_WINDOW = { sequence: 0, visible: true, minimized: false } as const;
const initialScene = () => createMascotScene({
  width: 1, height: 1, floorY: 1, ballRadius: 10, catWidth: 64, catHeight: 52,
}, false);

type Hold = {
  id: number;
  target: HTMLButtonElement;
  x: number;
  y: number;
};

interface Props {
  playfield: RefObject<HTMLDivElement>;
  enabled: boolean;
  forceStatic: boolean;
  onModeChange: (mode: MascotMode) => void;
  nativeRequired?: boolean;
  yarnLabel?: string;
}

/**
 * Standalone preview adapter. The browser visibility state is real; DEMO_WINDOW is
 * an explicit visible-window fixture, not a native-IPC integration.
 */
export function MascotField({ playfield, enabled, forceStatic, onModeChange, nativeRequired = false, yarnLabel }: Props) {
  const [nativeWindow, setNativeWindow] = useState<NativeMascotWindowState | null>(null);
  const [scene, setScene] = useState(initialScene);
  const sceneRef = useRef(scene);
  const [pageVisible, setPageVisible] = useState<boolean | null>(null);
  const [prefersReduced, setPrefersReduced] = useState<boolean | null>(null);
  const [hasBounds, setHasBounds] = useState<boolean | null>(null);
  const [inViewport, setInViewport] = useState<boolean | null>(null);
  const hold = useRef<Hold | null>(null);
  const raf = useRef<number | null>(null);
  const wakeRef = useRef<() => void>(() => {});
  const lastFrame = useRef<number | null>(null);
  const sleepTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [pet, setPet] = useState<number | null>(null);
  const petSerial = useRef(0);
  const lastStroke = useRef(-Infinity);
  const petTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const clearPet = useCallback(() => {
    if (petTimer.current !== null) clearTimeout(petTimer.current);
    petTimer.current = null;
    setPet(null);
    lastStroke.current = -Infinity;
  }, []);
  const cancelSleep = useCallback(() => {
    if (sleepTimer.current !== null) clearTimeout(sleepTimer.current);
    sleepTimer.current = null;
  }, []);
  const slotVisible = hasBounds === false || inViewport === false ? false
    : hasBounds === true && inViewport === true ? true : null;
  const mode = resolveMascotMode({
    enabled, mainWindow: true, pageVisible,
    reducedMotion: forceStatic ? true : prefersReduced,
    slotVisible, nativeWindow: nativeRequired ? nativeWindow : DEMO_WINDOW,
  });
  const modeRef = useRef<MascotMode>(mode);
  // A queued frame can read the newest policy before layout/effect cleanup.
  modeRef.current = mode;

  const replaceScene = useCallback((next: MascotScene) => {
    if (sceneRef.current !== next) {
      sceneRef.current = next;
      setScene(next);
    }
    wakeRef.current();
  }, []);
  const update = useCallback((fn: (value: MascotScene) => MascotScene) => {
    replaceScene(fn(sceneRef.current));
  }, [replaceScene]);

  const releaseCapture = useCallback(() => {
    const current = hold.current;
    hold.current = null; // lostpointercapture must not cancel an already completed throw
    if (current) {
      try {
        if (current.target.hasPointerCapture(current.id)) current.target.releasePointerCapture(current.id);
      } catch {
        // The DOM target may already have been detached on visibility loss.
      }
    }
  }, []);

  const halt = useCallback((nextMode: MascotMode) => {
    modeRef.current = nextMode;
    clearPet();
    cancelSleep();
    if (raf.current !== null) cancelAnimationFrame(raf.current);
    raf.current = null;
    lastFrame.current = null;
    releaseCapture();
    const next = setMascotActive(sceneRef.current, false);
    if (next !== sceneRef.current) {
      sceneRef.current = next;
      setScene(next);
    }
  }, [releaseCapture, cancelSleep, clearPet]);

  useEffect(() => {
    if (!enabled || !nativeRequired) return;
    try {
      const current = getCurrentWindow();
      if (current.label !== "main") {
        halt("hidden");
        setNativeWindow({ sequence: 0, visible: false, minimized: false });
        return;
      }
      const bind = (target: EventTarget, name: string, callback: () => void) => {
        target.addEventListener(name, callback);
        return () => target.removeEventListener(name, callback);
      };
      return watchMascotWindow(current, {
        focused: () => document.hasFocus(),
        visible: () => document.visibilityState === "visible",
        onFocus: (callback) => bind(window, "focus", callback),
        onBlur: (callback) => bind(window, "blur", callback),
        onVisibility: (callback) => bind(document, "visibilitychange", callback),
      }, (state) => {
        if (!state.visible || state.minimized) halt("hidden");
        setNativeWindow(state);
      });
    } catch {
      halt("hidden");
      setNativeWindow({ sequence: 0, visible: false, minimized: false });
    }
  }, [enabled, nativeRequired, halt]);

  // One self-sleeping frame scheduler; no idle RAF heartbeat or catch-up.
  useEffect(() => {
    let alive = true;
    const mayRun = () => alive && modeRef.current === "animated"
      && document.visibilityState === "visible" && needsMascotFrame(sceneRef.current);
    const tick = (now: number) => {
      raf.current = null;
      if (!mayRun()) { lastFrame.current = null; return; }
      const elapsed = lastFrame.current === null ? 0 : now - lastFrame.current;
      lastFrame.current = now;
      const next = stepMascotScene(sceneRef.current, elapsed);
      if (next !== sceneRef.current) {
        sceneRef.current = next;
        setScene(next);
      }
      if (mayRun()) raf.current = requestAnimationFrame(tick);
      else lastFrame.current = null;
    };
    wakeRef.current = () => {
      if (raf.current !== null || !mayRun()) return;
      lastFrame.current = null;
      raf.current = requestAnimationFrame(tick);
    };
    wakeRef.current();
    return () => {
      alive = false;
      wakeRef.current = () => {};
      if (raf.current !== null) cancelAnimationFrame(raf.current);
      raf.current = null;
      lastFrame.current = null;
      releaseCapture();
      cancelSleep();
      clearPet();
    };
  }, [releaseCapture, cancelSleep, clearPet]);

  // One cancellable visible-only sleep delay, not a recurring timer. The pure
  // token protects against stale callbacks after resize, gesture or hide.
  const sleepRequest = mode === "animated" ? getMascotSleepRequest(scene) : null;
  const sleepToken = sleepRequest?.token ?? null;
  const sleepDelay = sleepRequest?.delayMs ?? 0;
  useEffect(() => {
    cancelSleep();
    if (sleepToken === null || mode !== "animated") return;
    sleepTimer.current = setTimeout(() => {
      sleepTimer.current = null;
      if (modeRef.current !== "animated" || document.visibilityState !== "visible") return;
      replaceScene(beginMascotSleep(sceneRef.current, sleepToken));
    }, sleepDelay);
    return cancelSleep;
  }, [sleepToken, sleepDelay, mode, cancelSleep, replaceScene]);

  useLayoutEffect(() => {
    onModeChange(mode);
    if (mode === "animated") update((s) => setMascotActive(s, true));
    else halt(mode);
  }, [mode, update, halt, onModeChange]);

  useEffect(() => {
    if (!enabled) {
      setPageVisible(null);
      setPrefersReduced(null);
      setHasBounds(null);
      setInViewport(null);
      return;
    }
    const el = playfield.current;
    if (!el) return;
    const query = window.matchMedia("(prefers-reduced-motion: reduce)");
    const visibility = () => {
      const shown = document.visibilityState === "visible";
      if (!shown) halt("hidden");
      setPageVisible(shown);
    };
    const preference = () => {
      if (query.matches) halt("static");
      setPrefersReduced(query.matches);
    };
    const resize = () => {
      const rect = el.getBoundingClientRect();
      const width = Math.max(0, rect.width);
      const height = Math.max(0, rect.height);
      // The dock slot is allowed to collapse to zero. Do not shrink art or
      // controls to force it to fit; pause until full-size sprites fit again.
      const valid = nativeRequired ? width >= 104 && height >= 64 : width >= 4 && height >= 8;
      if (!valid) halt("hidden");
      setHasBounds(valid);
      if (valid) {
        const bounds = { width, height, floorY: Math.max(0, height - 4),
          ballRadius: nativeRequired ? 15 : 10, catWidth: 64, catHeight: 52 };
        // First real layout must not inherit the 1px placeholder's coordinates.
        const previous = sceneRef.current;
        const next = previous.bounds.width < 4 || previous.bounds.floorY < 4
          ? createMascotScene(bounds, previous.active)
          : resizeMascotScene(previous, bounds);
        if (hold.current && next.drag?.pointerId !== hold.current.id) releaseCapture();
        replaceScene(next);
      }
    };
    visibility();
    preference();
    resize();
    document.addEventListener("visibilitychange", visibility);
    query.addEventListener("change", preference);
    const observer = new ResizeObserver(resize);
    observer.observe(el);
    const intersection = new IntersectionObserver((entries) => {
      const visible = entries.some((entry) => entry.isIntersecting && entry.intersectionRatio > 0);
      if (!visible) halt("hidden");
      setInViewport(visible);
    }, { threshold: 0 });
    intersection.observe(el);
    return () => {
      observer.disconnect();
      intersection.disconnect();
      document.removeEventListener("visibilitychange", visibility);
      query.removeEventListener("change", preference);
      releaseCapture();
    };
  }, [enabled, playfield, halt, replaceScene, releaseCapture, nativeRequired]);

  function local(event: PointerEvent<HTMLButtonElement>) {
    const rect = playfield.current?.getBoundingClientRect();
    return rect ? { x: event.clientX - rect.left, y: event.clientY - rect.top } : null;
  }
  function pointerDown(event: PointerEvent<HTMLButtonElement>) {
    if (modeRef.current !== "animated" || hold.current || event.pointerType !== "mouse" || !event.isPrimary || event.button !== 0) return;
    const point = local(event);
    if (!point) return;
    const next = beginYarnDrag(sceneRef.current, event.pointerId, point.x, point.y, event.timeStamp);
    if (next.drag?.pointerId !== event.pointerId) return;
    clearPet();
    cancelSleep();
    event.preventDefault();
    event.stopPropagation();
    event.currentTarget.focus({ preventScroll: true });
    try {
      event.currentTarget.setPointerCapture(event.pointerId);
      hold.current = { id: event.pointerId, target: event.currentTarget, ...point };
      replaceScene(next);
    } catch {
      replaceScene(cancelYarnDrag(next, event.pointerId));
    }
  }
  function pointerMove(event: PointerEvent<HTMLButtonElement>) {
    const current = hold.current;
    if (!current || current.id !== event.pointerId) return;
    const point = local(event);
    if (!point) return;
    event.stopPropagation();
    current.x = point.x; current.y = point.y;
    update((s) => moveYarnDrag(s, current.id, point.x, point.y, event.timeStamp));
  }
  function pointerEnd(event: PointerEvent<HTMLButtonElement>) {
    const current = hold.current;
    if (!current || current.id !== event.pointerId) return;
    event.stopPropagation();
    const point = local(event);
    let next = sceneRef.current;
    if (point && (point.x !== current.x || point.y !== current.y)) {
      next = moveYarnDrag(next, current.id, point.x, point.y, event.timeStamp);
    }
    next = releaseYarn(next, current.id, event.timeStamp);
    // Invalid/stale event time must never leave the pure scene in drag mode.
    if (next.drag?.pointerId === current.id) next = cancelYarnDrag(next, current.id);
    releaseCapture();
    replaceScene(next);
  }
  function cancelHold(id?: number) {
    const current = hold.current;
    if (!current || (id !== undefined && current.id !== id)) return;
    releaseCapture();
    update((s) => cancelYarnDrag(s, current.id));
  }
  function stroke(event: PointerEvent<HTMLSpanElement>, pressed: boolean) {
    if (modeRef.current !== "animated" || document.visibilityState !== "visible" ||
        event.pointerType !== "mouse" || !event.isPrimary || hold.current ||
        (!pressed && (event.buttons !== 1 || event.timeStamp - lastStroke.current < 420)) ||
        (pressed && event.button !== 0)) return;
    const next = petMascot(sceneRef.current);
    if (next === sceneRef.current) return;
    event.preventDefault(); event.stopPropagation();
    lastStroke.current = event.timeStamp;
    cancelSleep();
    replaceScene(next);
    if (petTimer.current !== null) clearTimeout(petTimer.current);
    const token = ++petSerial.current;
    setPet(token);
    petTimer.current = setTimeout(() => {
      petTimer.current = null;
      setPet(current => current === token ? null : current);
    }, 1700);
  }
  if (mode === "hidden") return null;
  const animated = mode === "animated";
  const moving = animated && needsMascotFrame(scene);
  const { cat, ball, bounds } = scene;
  const catWidth = bounds.catWidth;
  const catHeight = bounds.catHeight * 160 / 150;
  const ballDiameter = Math.max(2, Math.min(30, bounds.ballRadius * 2 + 10, bounds.width, bounds.height));
  const artDiameter = Math.min(ballDiameter, bounds.ballRadius * 2 + 10);
  return <div className="mascot-overlay" data-testid="mascot-layer" data-mode={mode}>
    <div className="mascot-cat" data-testid="mascot-cat" data-pose={animated ? cat.pose : "idle"}
      data-petting={animated && pet !== null ? "yes" : "no"}
      style={{
        width: catWidth, height: catHeight,
        transform: "translate3d(" + (cat.x - catWidth / 2) + "px," + (cat.y - bounds.catHeight) + "px,0)",
      }}>
      <div className="mascot-cat-facing" style={{ transform: "scaleX(" + cat.facing + ")" }}>
        <CatArt pose={animated ? cat.pose : "idle"} phase={cat.phase} speed={Math.abs(cat.vx)}
          ballElevation={(cat.y - ball.y) / Math.max(1, bounds.catHeight)} interacting={scene.engaged || scene.drag !== null}
          moving={moving} animated={animated} petting={animated && pet !== null}/>
      </div>
      {animated && canPetMascot(scene) && <span className="mascot-pet-target" data-testid="mascot-pet-target"
        aria-hidden="true" onPointerDown={(e) => stroke(e, true)} onPointerMove={(e) => stroke(e, false)}/>}
      {animated && pet !== null && <span className="mascot-pet-reaction" key={pet} aria-hidden="true">
        <span className="mascot-heart">&#9829;</span><span className="mascot-heart">&#9829;</span>
      </span>}
    </div>
    {animated
      ? <button className="mascot-yarn-handle" type="button" data-testid="mascot-yarn"
          data-dragging={scene.drag ? "true" : "false"}
          aria-label={yarnLabel ?? "Yarn ball: drag and release with the mouse"} tabIndex={-1}
          aria-describedby={nativeRequired ? undefined : "mascot-pointer-help"}
          style={{ width:ballDiameter, height:ballDiameter, left:ball.x-ballDiameter/2, top:ball.y-ballDiameter/2 }}
          onPointerDown={pointerDown} onPointerMove={pointerMove} onPointerUp={pointerEnd}
          onPointerCancel={(e) => cancelHold(e.pointerId)}
          onLostPointerCapture={(e) => cancelHold(e.pointerId)}
          onBlur={() => cancelHold()}>
          <span className="mascot-yarn-visual" style={{ width: artDiameter, height: artDiameter, transform:"rotate(" + ball.rotation + "deg)" }}><YarnArt/></span>
        </button>
      : <span aria-hidden="true" className="mascot-yarn-still"
          style={{ width:artDiameter, height:artDiameter, left:ball.x-artDiameter/2, top:ball.y-artDiameter/2 }}>
          <YarnArt/>
        </span>}
  </div>;
}
