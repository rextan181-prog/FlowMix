import type { AppConfig, AudioMirrorConfig, AudioMirrorStatus, SidetoneConfig, SidetoneStatus } from "../types/audio";

export type AudioExtraFeature = "mirror" | "sidetone";
type ConfigFor = { mirror: AudioMirrorConfig; sidetone: SidetoneConfig };
type StatusFor = { mirror: AudioMirrorStatus; sidetone: SidetoneStatus };
export type AudioExtraPatch<K extends AudioExtraFeature> = Partial<ConfigFor[K]>;
export interface AudioExtraContext { generation: string; profileId: string | null }
export interface AudioExtraDraft<K extends AudioExtraFeature> {
  context: AudioExtraContext | null;
  values: AudioExtraPatch<K>;
  epoch: number;
  pending: boolean;
  error: string | null;
}
type FeatureState<K extends AudioExtraFeature> = { context: AudioExtraContext; values: ConfigFor[K] };
const maxU64 = 18446744073709551615n;
export function validAudioGeneration(generation: unknown): generation is string {
  return typeof generation === "string" && /^(0|[1-9]\d{0,19})$/.test(generation) && BigInt(generation) <= maxU64;
}
export function audioExtraContext(generation: unknown, profileId: string | null): AudioExtraContext | null {
  return validAudioGeneration(generation) ? { generation, profileId } : null;
}
export function audioExtraContextEqual(a: AudioExtraContext | null, b: AudioExtraContext | null): boolean {
  return a === null || b === null ? a === b : a.generation === b.generation && a.profileId === b.profileId;
}
function oneGenerationAfter(a: AudioExtraContext, b: AudioExtraContext): boolean {
  return a.profileId === b.profileId && BigInt(a.generation) < maxU64 && BigInt(b.generation) === BigInt(a.generation) + 1n;
}
function featureState<K extends AudioExtraFeature>(config: AppConfig | null, feature: K): FeatureState<K> | null {
  if (!config) return null;
  const context = audioExtraContext(feature === "mirror" ? config.mirror_config_generation : config.sidetone_config_generation, config.active_profile_id ?? null);
  const values = config[feature] as ConfigFor[K] | undefined;
  return context && values ? { context, values } : null;
}
function fieldEqual(a: unknown, b: unknown): boolean {
  // Backend settings are f32; compare the exact f32 values, not JS decimal formatting.
  return typeof a === "number" && typeof b === "number" ? Math.fround(a) === Math.fround(b) : a === b;
}
function valuesEqual<T extends object>(a: T, b: T): boolean {
  const keys = new Set([...Object.keys(a), ...Object.keys(b)]);
  return [...keys].every(k => fieldEqual(a[k as keyof T], b[k as keyof T]));
}
const nonempty = (patch: object) => Object.keys(patch).length !== 0;

/** One flight + one coalesced field patch per audio feature. Runtime generation
 * is the CAS edit context, not the global config publication revision. A matching
 * event may precede the direct ACK, but queued edits can advance to its context
 * only after that ACK proves it was our own successful mutation. */
export class AudioExtraPatchWriter<K extends AudioExtraFeature> {
  private current: FeatureState<K> | null = null;
  private queued: AudioExtraPatch<K> = {};
  private active: { epoch: number; expected: AudioExtraContext; expectedValues: ConfigFor[K]; patch: AudioExtraPatch<K> } | null = null;
  private flight: Promise<void> | null = null;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private epoch = 0;
  private error: string | null = null;
  private lastStart = -Infinity;
  private snapshot: AudioExtraDraft<K> = { context: null, values: {}, epoch: 0, pending: false, error: null };
  private listeners = new Set<() => void>();
  constructor(private feature: K, private send: (context: AudioExtraContext, patch: AudioExtraPatch<K>) => Promise<[AppConfig, StatusFor[K]]>,
    private onReply: (config: AppConfig) => void, private cadenceMs = 50) {}
  subscribe = (fn: () => void) => { this.listeners.add(fn); return () => { this.listeners.delete(fn); }; };
  getSnapshot = () => this.snapshot;
  private publish() {
    const active = this.active?.epoch === this.epoch ? this.active.patch : {};
    const values = { ...active, ...this.queued } as AudioExtraPatch<K>;
    this.snapshot = { context: this.current?.context ?? null, values, epoch: this.epoch,
      pending: nonempty(values), error: this.error };
    for (const fn of this.listeners) fn();
  }
  private invalidate(message: string | null = null) {
    const hadEdits = this.active?.epoch === this.epoch || nonempty(this.queued);
    ++this.epoch;
    this.queued = {};
    this.error = hadEdits ? message : null;
    if (this.timer !== null) { clearTimeout(this.timer); this.timer = null; }
  }
  private isPlausibleOwnEvent(next: FeatureState<K>): boolean {
    const active = this.active;
    return !!active && active.epoch === this.epoch && oneGenerationAfter(active.expected, next.context) &&
      valuesEqual(active.expectedValues, next.values);
  }
  observe(config: AppConfig | null) {
    const next = featureState(config, this.feature), previous = this.current;
    if (!next && !previous) return;
    if (next && previous && audioExtraContextEqual(next.context, previous.context) && valuesEqual(next.values, previous.values)) return;
    if (previous && (!next || !this.isPlausibleOwnEvent(next))) {
      // Includes an import that publishes changed values before issuing new feature generations,
      // a profile A->B->A transition, or an external endpoint mutation.
      this.invalidate("Audio settings changed; queued edits were discarded.");
    }
    this.current = next;
    this.publish();
  }
  edit(context: AudioExtraContext | null, epoch: number, patch: AudioExtraPatch<K>) {
    if (epoch !== this.epoch || !context || !this.current) return;
    const current = this.current;
    const same = audioExtraContextEqual(context, current.context);
    const provisional = this.active?.epoch === this.epoch && this.isPlausibleOwnEvent(current) && audioExtraContextEqual(context, this.active.expected);
    // A render from another profile/generation may not send into the new context.
    if (!same && !provisional) return;
    const effective = { ...current.values, ...this.snapshot.values } as ConfigFor[K];
    const delta: AudioExtraPatch<K> = {};
    for (const key of Object.keys(patch) as (keyof ConfigFor[K])[]) {
      const val = patch[key];
      if (val !== undefined && !fieldEqual(val, effective[key])) delta[key] = val;
    }
    if (!nonempty(delta)) return;
    this.error = null;
    this.queued = { ...this.queued, ...delta };
    this.publish();
    this.pump();
  }
  private pump(force = false) {
    if (this.flight || !this.current || !nonempty(this.queued)) return;
    if (this.timer !== null) { clearTimeout(this.timer); this.timer = null; }
    const delay = this.cadenceMs - (performance.now() - this.lastStart);
    if (!force && delay > 0) { this.timer = setTimeout(() => { this.timer = null; this.pump(); }, delay); return; }
    const { context: expected, values } = this.current;
    const patch = this.queued;
    this.queued = {};
    // Avoid persisting no-op patches when an ACK already confirmed the requested value.
    if (Object.keys(patch).every(k => fieldEqual(values[k as keyof ConfigFor[K]], patch[k as keyof ConfigFor[K]]))) { this.publish(); return; }
    const epoch = this.epoch;
    const expectedValues = { ...values, ...patch } as ConfigFor[K];
    this.active = { epoch, expected, expectedValues, patch };
    this.lastStart = performance.now();
    this.publish();
    this.flight = Promise.resolve().then(() => this.send(expected, patch)).then(([reply]) => {
      if (epoch !== this.epoch) return;
      const replyState = featureState(reply, this.feature);
      if (!replyState || (!audioExtraContextEqual(expected, replyState.context) && !oneGenerationAfter(expected, replyState.context)) || !valuesEqual(expectedValues, replyState.values)) {
        this.invalidate("Audio settings reply no longer matches the original edit; retry.");
        this.publish();
        return;
      }
      // App publishes only through the global config revision gate; observe runs
      // synchronously if accepted. A higher unrelated revision may already contain
      // this same feature generation, which is also valid acknowledgement.
      this.onReply(reply);
      if (epoch === this.epoch && (!this.current || !audioExtraContextEqual(replyState.context, this.current.context) || !valuesEqual(replyState.values, this.current.values))) {
        this.invalidate("Audio settings changed before confirmation; queued edits were discarded.");
      }
    }).catch(error => {
      if (epoch !== this.epoch) return;
      if (!audioExtraContextEqual(this.current?.context ?? null, expected)) {
        // A provisional event without successful own ACK must never authorize
        // rebasing old drag intent to that generation (e.g. imported settings).
        this.invalidate(String(error));
      } else {
        // Current-context failure: preserve newer queued intent, not the failed patch.
        this.error = String(error);
      }
    }).finally(() => {
      this.active = null;
      this.flight = null;
      this.publish();
      this.pump();
    });
  }
  async flush() {
    while (this.flight || nonempty(this.queued)) {
      this.pump(true);
      const flight = this.flight;
      if (!flight) break;
      await flight;
    }
  }
}

export type AudioExtraPhase = "saving" | "checking" | "unknown" | "applying" | "error" | "active" | "off" | "inactive";
export function audioExtraPhase(enabled: boolean, generation: string | null, localPending: boolean,
  status: AudioMirrorStatus | SidetoneStatus | null, readError = false): AudioExtraPhase {
  if (localPending) return "saving";
  if (!validAudioGeneration(generation)) return "checking";
  if (readError) return "unknown";
  if (!status || status.config_generation !== generation) return "checking";
  if (status.pending) return "applying";
  // Fatal worker initialization reports a current-generation error without
  // an applied generation. Native readback suppresses old errors as pending.
  if (status.error) return "error";
  if (status.applied_generation !== generation) return "applying";
  if (status.active) return enabled ? "active" : "checking";
  return enabled ? "inactive" : "off";
}
