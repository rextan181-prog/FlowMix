import type { AppConfig, AudioSnapshot, DeviceFlow, DuckingConfig, HotkeyBinding, ToggleDevicesConfig } from "../types/audio";
import type { AppearancePreferences } from "./appearance";
import { EAR_GUARD_CEILING } from "./appClasses";
import { parameterContext, parameterContextKey } from "./duckingParameters";
import { normalizeLang, tr } from "./i18n";
import { prepareGenericDuckingConfig } from "./meterStore";

export interface EndpointChoice {
  flow: DeviceFlow;
  from: string | null;
  id: string;
}

export interface OnboardingResult {
  baseline: AppConfig;
  appearance: AppearancePreferences | null;
  reducedMotion: boolean | null;
  mascot: boolean | null;
  defaults: EndpointChoice[];
  windowsConsent: boolean;
  toggleDevices: ToggleDevicesConfig | null;
  ducking: DuckingConfig | null;
  earGuard: { enabled: boolean; appKeys: string[] } | null;
  knobHotkeys: boolean | null;
}

export function isKnobBinding(b: HotkeyBinding): boolean {
  return b.modifiers === 2 && (b.vk === 0xae || b.vk === 0xaf) && b.action.type === "active_window_volume_delta";
}

function knobBindings(existing: HotkeyBinding[], enabled: boolean, conflict: string): HotkeyBinding[] {
  const next = existing.map(b => isKnobBinding(b) ? { ...b, enabled } : b);
  if (enabled) {
    const stamp = Date.now();
    for (const vk of [0xae, 0xaf]) {
      if (existing.some(b => b.modifiers === 2 && b.vk === vk && !isKnobBinding(b))) throw Error(conflict);
      if (existing.some(b => b.vk === vk && isKnobBinding(b))) continue;
      const up = vk === 0xaf;
      next.push({
        id: "hk-knob-" + (up ? "up-" : "down-") + stamp,
        vk, modifiers: 2, enabled: true, shortcut_label: "Ctrl + " + (up ? "VolUp" : "VolDown"),
        action: { type: "active_window_volume_delta", delta: up ? 2 : -2 },
      });
    }
  }
  return next;
}

export function validChoices(snapshot: AudioSnapshot, choices: EndpointChoice[]): boolean {
  return choices.every(({ flow, from, id }) => {
    const devices = flow === "render" ? snapshot.outputs : snapshot.inputs;
    const current = flow === "render" ? snapshot.default_output_id : snapshot.default_input_id;
    return current === from && id !== current && devices.some(d => d.id === id && d.flow === flow);
  });
}

type Invoke = <T>(name: string, args?: Record<string, unknown>) => Promise<T>;

/** Run only from an explicit Finish. Do not change any setting that wasn't edited.
 * Native writes have independent acknowledgements. Never synthesize a successful
 * snapshot, roll back Windows manually or mark the wizard complete after a failure. */
export async function applySoundChoices(result: OnboardingResult, current: AppConfig, invoke: Invoke,
  onConfig: (cfg: AppConfig) => void, onSnapshot: (snap: AudioSnapshot) => void) {
  const { baseline, defaults, toggleDevices, ducking, earGuard, knobHotkeys } = result;
  const lang = normalizeLang(current.language);
  const stale = tr(lang, "Settings changed. Reopen setup to review the changes.", "Настройки изменились. Откройте мастер заново и проверьте изменения.");
  const devicesChanged = tr(lang, "Devices changed. Go back and check your selection.", "Устройства изменились. Вернитесь и проверьте выбор.");
  if (defaults.length && !result.windowsConsent) throw Error(devicesChanged);
  if (ducking && parameterContextKey(current) !== parameterContextKey(baseline)) throw Error(stale);
  if (toggleDevices && JSON.stringify(current.toggle_devices) !== JSON.stringify(baseline.toggle_devices)) throw Error(stale);
  const bindings = knobHotkeys === null ? null : knobBindings(current.hotkeys, knobHotkeys,
    tr(lang, "These keys already have another action.", "Эти клавиши уже заняты другим действием."));
  const pair = [toggleDevices?.device_a_id, toggleDevices?.device_b_id];
  if (defaults.length || pair.some(Boolean)) {
    const snap = await invoke<AudioSnapshot>("get_audio_snapshot");
    if (!validChoices(snap, defaults) || (pair.some(Boolean) && (pair[0] === pair[1] ||
      !pair.every(id => snap.outputs.some(d => d.id === id && d.flow === "render"))))) {
      onSnapshot(snap);
      throw Error(devicesChanged);
    }
  }
  if (ducking) {
    const requested = prepareGenericDuckingConfig(current.ducking, ducking);
    onConfig(await invoke<AppConfig>("set_ducking_config", { config: requested, expected: parameterContext(current) }));
  }
  if (toggleDevices) onConfig(await invoke<AppConfig>("set_toggle_devices", { devices: toggleDevices }));
  if (earGuard) {
    const ceiling = earGuard.enabled ? current.safe_new_app_ceiling ?? EAR_GUARD_CEILING : null;
    if (ceiling !== (current.safe_new_app_ceiling ?? null)) {
      onConfig(await invoke<AppConfig>("set_safe_new_app_ceiling", { ceiling }));
    }
    const previous = current.peak_guard;
    const peakGuard = {
      enabled: earGuard.enabled, ceiling: previous?.ceiling ?? 0.82,
      app_keys: [...new Set([...(previous?.app_keys ?? []), ...(earGuard.enabled ? earGuard.appKeys : [])])],
    };
    const [snap, cfg] = await invoke<[AudioSnapshot, AppConfig]>("set_peak_guard_config", { peakGuard });
    onConfig(cfg);
    onSnapshot(snap);
  }
  if (bindings) {
    const cfg = await invoke<AppConfig>("set_hotkeys", { bindings });
    onConfig(cfg);
    if (knobHotkeys) {
      const registered = await invoke<HotkeyBinding[]>("get_hotkey_registration");
      if (!bindings.filter(isKnobBinding).every(b => registered.some(r =>
        r.id === b.id && r.enabled && r.vk === b.vk && isKnobBinding(r) && !r.registration_error))) {
        throw Error(tr(lang, "Check the shortcuts in Hotkeys. Windows did not confirm registration.",
          "Проверьте горячие клавиши. Windows не подтвердила регистрацию."));
      }
    }
  }
  for (const choice of defaults) {
    // A microphone can disappear, or another app can change the default between calls.
    const fresh = await invoke<AudioSnapshot>("get_audio_snapshot");
    if (!validChoices(fresh, [choice])) {
      onSnapshot(fresh);
      throw Error(devicesChanged);
    }
    const snap = await invoke<AudioSnapshot>("set_default_device", { deviceId: choice.id, flow: choice.flow });
    onSnapshot(snap);
    if ((choice.flow === "render" ? snap.default_output_id : snap.default_input_id) !== choice.id) {
      throw Error(devicesChanged);
    }
  }
}
