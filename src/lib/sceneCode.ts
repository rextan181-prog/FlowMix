/**
 * Short shareable scene codes: "FMX1-" + base64url(deflate-raw(scene JSON)).
 * A code fits in a Discord/Telegram message; `.flowmix` files hold the same text.
 */
const PREFIX = "FMX1-";
const CODE_RE = /FMX1-([A-Za-z0-9_-]+)/i;
/** Decompressed scenes are a few KB; the cap stops a crafted code from exhausting memory. */
const MAX_SCENE_BYTES = 256 * 1024;

async function collect(stream: ReadableStream<Uint8Array>, limit: number): Promise<Uint8Array> {
  const reader = stream.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.length;
    if (total > limit) {
      await reader.cancel();
      throw new Error("Scene code is too large");
    }
    chunks.push(value);
  }
  const out = new Uint8Array(total);
  let offset = 0;
  for (const c of chunks) {
    out.set(c, offset);
    offset += c.length;
  }
  return out;
}

function toBase64Url(bytes: Uint8Array): string {
  let bin = "";
  for (const b of bytes) bin += String.fromCharCode(b);
  return btoa(bin).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function fromBase64Url(text: string): Uint8Array<ArrayBuffer> {
  const b64 = text.replace(/-/g, "+").replace(/_/g, "/");
  const bin = atob(b64 + "=".repeat((4 - (b64.length % 4)) % 4));
  return Uint8Array.from(bin, (c) => c.charCodeAt(0));
}

function asRecord(value: unknown): Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value) ? value as Record<string, unknown> : {};
}

/** Endpoint triggers, process IDs and Windows path-like app keys are not portable. */
function portableAppKey(raw: unknown): string | null {
  if (typeof raw !== "string") return null;
  const key = raw.trim();
  if (!key || /^(?:input::|output::|pid:|\{)/i.test(key)) return null;
  return key.split(/[\\/]/).pop() || null;
}

const finite = (value: unknown) => typeof value === "number" && Number.isFinite(value) ? value : undefined;
const boolean = (value: unknown) => typeof value === "boolean" ? value : undefined;

function portableKeys(raw: unknown): string[] {
  return Array.isArray(raw)
    ? raw.flatMap((item) => { const key = portableAppKey(item); return key ? [key] : []; })
    : [];
}

/**
 * The same explicit allowlist is used for export and import. New machine-local
 * profile fields cannot leak because they are not spread into a portable code.
 */
export function portableSceneJson(sceneJson: string): string {
  const scene = asRecord(JSON.parse(sceneJson));
  if (typeof scene.name !== "string" || !scene.name.trim()) throw new Error("Scene has no name");
  const apps = Array.isArray(scene.app_settings) ? scene.app_settings : [];
  const ducking = asRecord(scene.ducking);
  const trigger = portableAppKey(ducking.trigger_app_key);
  const bands = Array.isArray(scene.eq_bands) ? scene.eq_bands : [];
  const portable = {
    id: typeof scene.id === "string" ? scene.id : undefined, name: scene.name, is_builtin: false,
    output_device_id: null, input_device_id: null, fallback_output_device_id: null,
    app_output_routes: [], eq_apo_preset: null,
    master_volume: finite(scene.master_volume), master_muted: boolean(scene.master_muted),
    app_settings: apps.flatMap((item) => {
      const app = asRecord(item);
      const key = portableAppKey(app.app_key);
      if (!key) return [];
      return [{
        app_key: key, exe_path: "",
        app_name: typeof app.app_name === "string"
          ? (/^(?:[a-z]:[\\/]|\\\\)/i.test(app.app_name) ? app.app_name.split(/[\\/]/).pop() : app.app_name) : key,
        volume: finite(app.volume), muted: boolean(app.muted), balance: finite(app.balance),
      }];
    }),
    ducking: {
      enabled: Boolean(trigger && ducking.enabled === true),
      trigger_app_key: trigger ?? "__mic__",
      // Process measurement permission is local and never portable.
      isolated_app_meter: false,
      target_app_keys: portableKeys(ducking.target_app_keys),
      whitelist_app_keys: portableKeys(ducking.whitelist_app_keys),
      duck_mode: ducking.duck_mode === "targets" || ducking.duck_mode === "all_except" ? ducking.duck_mode : undefined,
      threshold: finite(ducking.threshold), duck_level: finite(ducking.duck_level),
      release_hold_ms: finite(ducking.release_hold_ms), fade_ms: finite(ducking.fade_ms),
    },
    eq_bands: bands.map((item) => {
      const band = asRecord(item);
      return {
        kind: band.kind === "PK" || band.kind === "LSC" || band.kind === "HSC" ? band.kind : undefined,
        freq_hz: finite(band.freq_hz), gain_db: finite(band.gain_db), q: finite(band.q), enabled: boolean(band.enabled),
      };
    }),
    eq_auto_preamp: boolean(scene.eq_auto_preamp),
  };
  return JSON.stringify(portable);
}

/** Turns a portable scene JSON into the shareable FMX1 code. */
export async function encodeSceneCode(sceneJson: string): Promise<string> {
  const bytes = new TextEncoder().encode(portableSceneJson(sceneJson));
  if (bytes.length > MAX_SCENE_BYTES) throw new Error("Scene code is too large");
  const compressed = await collect(
    new Blob([bytes]).stream().pipeThrough(new CompressionStream("deflate-raw")),
    MAX_SCENE_BYTES
  );
  return PREFIX + toBase64Url(compressed);
}

/** Scene JSON from a pasted code (anywhere in the text), a `.flowmix` file, or raw JSON. */
export async function decodeSceneText(text: string): Promise<string> {
  const match = CODE_RE.exec(text);
  if (match) {
    let bytes: Uint8Array<ArrayBuffer>;
    try {
      bytes = fromBase64Url(match[1]);
    } catch {
      throw new Error("Damaged scene code");
    }
    const inflated = await collect(
      new Blob([bytes]).stream().pipeThrough(new DecompressionStream("deflate-raw")),
      MAX_SCENE_BYTES
    ).catch((err: unknown) => {
      throw err instanceof Error && err.message.includes("too large") ? err : new Error("Damaged scene code");
    });
    return portableSceneJson(new TextDecoder().decode(inflated));
  }
  const trimmed = text.trim();
  if (trimmed.startsWith("{")) {
    if (new TextEncoder().encode(trimmed).length > MAX_SCENE_BYTES) throw new Error("Scene code is too large");
    return portableSceneJson(trimmed);
  }
  throw new Error("No FlowMix scene code found");
}

export interface ScenePreview {
  name: string;
  apps: string[];
  eqBands: number;
  ducking: boolean;
}

export function previewScene(sceneJson: string): ScenePreview {
  const scene = JSON.parse(sceneJson) as {
    name?: unknown;
    app_settings?: { app_name?: unknown; app_key?: unknown }[];
    eq_bands?: unknown[];
    ducking?: { enabled?: unknown };
  };
  if (typeof scene.name !== "string" || !scene.name.trim()) throw new Error("Scene has no name");
  return {
    name: scene.name.trim(),
    apps: (scene.app_settings ?? []).map((a) => String(a.app_name || a.app_key || "?")),
    eqBands: Array.isArray(scene.eq_bands) ? scene.eq_bands.length : 0,
    ducking: Boolean(scene.ducking?.enabled),
  };
}
