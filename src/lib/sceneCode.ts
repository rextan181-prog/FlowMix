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

/**
 * Turns an exported scene (JSON) into a code. Machine-specific data is dropped: device IDs,
 * Equalizer APO preset file names and exe paths (which can contain the Windows user name).
 */
export async function encodeSceneCode(sceneJson: string): Promise<string> {
  const scene = JSON.parse(sceneJson) as Record<string, unknown>;
  const apps = Array.isArray(scene.app_settings) ? (scene.app_settings as Record<string, unknown>[]) : [];
  const portable = {
    ...scene,
    output_device_id: null,
    input_device_id: null,
    eq_apo_preset: null,
    app_settings: apps.map((a) => ({ ...a, exe_path: "" })),
  };
  const bytes = new TextEncoder().encode(JSON.stringify(portable));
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
    return new TextDecoder().decode(inflated);
  }
  const trimmed = text.trim();
  if (trimmed.startsWith("{")) return trimmed;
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
