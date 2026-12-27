/** A short-lived layout interlock. The session owns no audio state.
 * Coexisting pointers release independently, including cancel/blur/unmount. */
const gestures = new Set<symbol>();

export function mixerGestureActive() {
  return gestures.size > 0;
}

function notify() {
  window.dispatchEvent(new CustomEvent("flowmix:mixer-gesture", { detail: mixerGestureActive() }));
}

export function beginMixerGesture() {
  const id = Symbol();
  gestures.add(id);
  if (gestures.size === 1) notify();
  return () => {
    if (gestures.delete(id) && gestures.size === 0) notify();
  };
}
