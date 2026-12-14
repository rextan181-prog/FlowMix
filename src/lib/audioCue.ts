let sharedCtx: AudioContext | null = null;
let lastCueAt = 0;

function getAudioContext(): AudioContext | null {
  if (typeof window === "undefined") return null;
  const Ctor =
    window.AudioContext ||
    (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
  if (!Ctor) return null;
  if (!sharedCtx) {
    sharedCtx = new Ctor();
  }
  if (sharedCtx.state === "suspended") {
    void sharedCtx.resume().catch(() => undefined);
  }
  return sharedCtx;
}

/**
 * Plays a crisp two-tone acoustic cue for microphone mute/unmute transitions.
 * Muted = falling pair (880 Hz -> 587 Hz); Live = rising pair (587 Hz -> 880 Hz).
 */
export function playMicCue(muted: boolean): void {
  const nowMs = Date.now();
  if (nowMs - lastCueAt < 90) {
    return;
  }
  lastCueAt = nowMs;

  try {
    const ctx = getAudioContext();
    if (!ctx) return;

    const base = ctx.currentTime + 0.008;
    const freqs = muted ? [880, 587.33] : [587.33, 880];

    freqs.forEach((freq, idx) => {
      const start = base + idx * 0.075;
      const stop = start + 0.068;

      const osc = ctx.createOscillator();
      const gain = ctx.createGain();
      osc.type = "triangle";
      osc.frequency.setValueAtTime(freq, start);

      gain.gain.setValueAtTime(0.0001, start);
      gain.gain.exponentialRampToValueAtTime(0.11, start + 0.01);
      gain.gain.exponentialRampToValueAtTime(0.0001, stop);

      osc.connect(gain);
      gain.connect(ctx.destination);
      osc.start(start);
      osc.stop(stop + 0.005);
    });
  } catch {
    // Ignore audio context autoplay restrictions in headless windows
  }
}
