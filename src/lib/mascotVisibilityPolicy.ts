/** Pure policy only: no timers, DOM, IPC, audio, or persisted preferences. */
export type MascotMode = "hidden" | "static" | "animated";

export interface NativeMascotWindowState {
  readonly sequence: number;
  readonly visible: boolean;
  readonly minimized: boolean;
}

export interface MascotVisibilityInputs {
  readonly enabled: boolean | null;
  readonly mainWindow: boolean;
  readonly pageVisible: boolean | null;
  readonly reducedMotion: boolean | null;
  /** True when the placement is known to be visible; null means not yet measured. */
  readonly slotVisible: boolean | null;
  readonly nativeWindow: NativeMascotWindowState | null;
}

/**
 * Hidden removes the visual (a containing layout slot may stay reserved).
 * Static is a still asset, never a paused animated asset.
 * Animated requires affirmative visibility and an explicit lack of reduced motion.
 */
export function resolveMascotMode(input: MascotVisibilityInputs): MascotMode {
  const { enabled, mainWindow, pageVisible, reducedMotion, slotVisible, nativeWindow } = input;
  if (enabled !== true || mainWindow !== true || pageVisible === false ||
      slotVisible === false || nativeWindow?.visible === false ||
      nativeWindow?.minimized === true) {
    return "hidden";
  }
  if (pageVisible !== true || reducedMotion !== false || slotVisible !== true ||
      nativeWindow?.visible !== true || nativeWindow?.minimized !== false) {
    return "static";
  }
  return "animated";
}

function isNativeMascotWindowState(value: unknown): value is NativeMascotWindowState {
  if (typeof value !== "object" || value === null) return false;
  const state = value as Partial<NativeMascotWindowState>;
  return typeof state.sequence === "number" && Number.isSafeInteger(state.sequence) &&
    state.sequence >= 0 && typeof state.visible === "boolean" &&
    typeof state.minimized === "boolean";
}

/**
 * Merge a native event or initial snapshot from the same main-window stream.
 * The caller subscribes before querying that initial snapshot. Newer events
 * then win even if the snapshot response arrives later. On a new subscription/
 * native window lifetime the caller begins with null, never a cached state.
 */
export function acceptNativeMascotState(
  current: NativeMascotWindowState | null,
  incoming: unknown,
): NativeMascotWindowState | null {
  if (!isNativeMascotWindowState(incoming) ||
      (current !== null && incoming.sequence <= current.sequence)) {
    return current;
  }
  return {
    sequence: incoming.sequence,
    visible: incoming.visible,
    minimized: incoming.minimized,
  };
}
