// Executed in a dedicated browser profile before loading the unmodified Vite entry.
// All data and IPC responses are synthetic. Unknown commands fail closed and are reported.
module.exports = function fixture(options) {
  const {
    mode = 'simple', lang = 'en', count = 6, theme = 'midnight-violet', firstRun = false, legacy = false,
    duplicates = false, noDevices = false, longNames = false, complex = false, nonce, reset = true,
  } = options
  if (reset) {
    localStorage.clear()
    if (!legacy && !firstRun) localStorage.setItem('flowmix.design',options.design || 'fusion')
    if (!firstRun && !legacy) localStorage.setItem('flowmix.viewMode', mode)
    if (!firstRun) localStorage.setItem('flowmix.theme', theme)
  }
  const ru = lang === 'ru'
  const names = ['Discord', 'Spotify', 'Microsoft Edge', 'Microsoft Flight Simulator 2024', 'Steam', 'VLC media player']
  const colors = ['#5865f2', '#138240', '#1578bd', '#3656ab', '#152d53', '#bf5610']
  const volumes = [.8, .5, .35, .65, .25, .4]
  const endpoint = (id, flow, label, volume, is_default) => ({
    id, flow, name: duplicates ? 'USB Audio Device' : label, volume, is_default, muted: false,
    sample_rate_hz: 48000, bits_per_sample: 24, channels: 2,
  })
  const outputs = noDevices ? [] : [
    endpoint('render-A', 'render', ru ? 'USB-наушники' : 'USB headphones', .7, true),
    endpoint('render-B', 'render', ru ? 'Динамики Realtek' : 'Realtek speakers', .5, false),
  ]
  const inputs = noDevices ? [] : [endpoint('capture-A', 'capture', ru ? 'USB-микрофон' : 'USB microphone', .8, true)]
  if (duplicates && !noDevices) inputs.push(endpoint('capture-B', 'capture', 'USB Audio Device', .4, false))
  if (options.rack && outputs.length) {
    outputs[0].name = 'Наушники гарнитуры (G435 Wireless Gaming Headset)'
    outputs[1].name = 'SteelSeries Sonar — Game'
    outputs.push(endpoint('render-C', 'render', 'SteelSeries Sonar — Chat', .64, false),
      endpoint('render-D', 'render', 'Динамики Realtek', .72, false),
      endpoint('render-E', 'render', 'Монитор NVIDIA Audio', .57, false))
    inputs.push(endpoint('capture-B', 'capture', 'SteelSeries Sonar — Microphone', .32, false))
  }
  const groups = Array.from({ length: count }, (_, i) => {
    const app_name = (names[i] || 'Player ' + (i + 1)) + (longNames ? ' · Studio One Professional Extended Edition 2026' : '')
    const exe_path = 'C:\\Synthetic\\' + (names[i] || 'Player' + i).split(' ')[0] + '.exe'
    const app_key = exe_path.toLowerCase()
    const device = outputs[i === 1 || i === 5 || (i > 5 && i % 2) ? 1 : 0]
    const target = { device_id: device?.id ?? '', device_name: device?.name ?? '', short_device_name: device?.name ?? '' }
    const volume = volumes[i % 6], muted = i === 4
    const session = {
      session_id: 'session-' + i, pid: 100 + i, display_name: app_name, volume, muted, is_ducked: false,
      is_system_sounds: false, ...target, is_active_session: true,
    }
    const sessions = device ? [session] : []
    if (complex && i === 0 && outputs[1]) sessions.push({ ...session, session_id: 'session-second', device_id: outputs[1].id,
      device_name: outputs[1].name, short_device_name: outputs[1].name })
    if (complex && i === 1) sessions.splice(0)
    const icon = '<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><rect width="32" height="32" rx="8" fill="' +
      colors[i % 6] + '"/><text text-anchor="middle" x="16" y="22" fill="white" font-family="Segoe UI" font-size="17" font-weight="bold">' +
      ['D', 'S', 'E', 'F', 'St', 'V'][i % 6] + '</text></svg>'
    return {
      group_id: 'group-' + i, app_key, app_name, exe_path, icon_base64: 'data:image/svg+xml;base64,' + btoa(icon),
      ...target, device_count: sessions.length, is_default_device: !!device?.is_default, is_active: sessions.length > 0,
      is_pinned: !sessions.length, is_locked: i === 5, is_system_service: false, is_muted: muted,
      is_soloed: false, is_ducked: false, volume, balance: 0, sessions,
    }
  })
  const snap = {
    outputs, inputs, default_output_id: outputs[0]?.id ?? null, default_input_id: inputs[0]?.id ?? null,
    master_volume: .7, master_muted: false, default_input_muted: false, groups, active_profile_id: 'gaming',
    ducking_active: false, per_app_routing_supported: true, com_apartment: 'MTA',
  }
  const ducking = {
    enabled: count > 0 && !firstRun, trigger_app_key: groups[0]?.app_key || '', isolated_app_meter: false,
    target_app_keys: groups.slice(1).filter(g => !g.is_locked).map(g => g.app_key), duck_mode: 'targets',
    whitelist_app_keys: [], threshold: .05, duck_level: .2, release_hold_ms: 1500, fade_ms: 250,
  }
  const profile = {
    id: 'gaming', name: ru ? 'Игры' : 'Gaming', is_builtin: false, app_settings: [],
    output_device_id: snap.default_output_id, input_device_id: snap.default_input_id, master_volume: .7, master_muted: false,
    ducking, app_output_routes: count > 1 ? [{ app_key: groups[1].app_key, output_device_id: 'render-offline' }] : [],
  }
  const cfg = {
    app_meter_config_generation: '1', runtime_config_revision: '1', active_profile_id: 'gaming',
    profiles: [profile, { ...profile, id: 'work', name: ru ? 'Работа' : 'Work' }], pinned_apps: [], ducking, hotkeys: [],
    toggle_devices: { device_a_id: null, device_b_id: null },
    auto_scenes: { enabled: false, rules: [], active_rule_id: null, game_mode: { enabled: false, profile_id: null, excluded_exes: [] } },
    hide_system_apps: false, hidden_apps: [], locked_apps: groups.filter(g => g.is_locked).map(g => g.app_key),
    channel_order: [], language: lang, device_aliases: {}, midi: { enabled: false, bindings: [] },
    check_updates: false, eq_scope: 'legacy_global', eq_apo_enabled: false,
    schedule: { enabled: false, rules: [] }, peak_guard: { enabled: false, ceiling: .82, app_keys: [] },
    hud: { enabled: false, opacity: .8, click_through: false }, remote: { enabled: false, port: 0, pin: '' },
    mirror_config_generation: '1', sidetone_config_generation: '1',
    mirror: { enabled: false, source_device_id: null, target_device_id: null, gain: .5 },
    sidetone: { enabled: false, input_device_id: null, output_device_id: null, gain: .5, gate_threshold: .05 },
    ...(legacy ? {} : { onboarding_completed: !firstRun }),
  }
  if (options.rack) {
    cfg.hotkeys = Array.from({ length: 8 }, (_, i) => ({
      id: 'binding-' + i, enabled: true, vk: 65 + i, modifiers: 2,
      shortcut_label: 'Ctrl + ' + String.fromCharCode(65 + i),
      action: { type: 'active_window_volume_delta', delta: i % 2 ? -5 : 5 },
    }))
    cfg.eq_apo_enabled = true
  }
  const listeners = new Map(), callbacks = new Map()
  let next = 0
  function emit(event, payload) {
    for (const [id, name] of listeners) {
      if (name === event) callbacks.get(id)?.({ event, id, payload: structuredClone(payload) })
    }
  }
  function publish() {
    cfg.runtime_config_revision = String(Number(cfg.runtime_config_revision) + 1)
    emit('config://updated', cfg)
    return structuredClone(cfg)
  }
  function meters() {
    const values = key => Object.fromEntries(groups.map(g => [g[key], g.is_muted ? 0 : g.volume * .8]))
    emit('audio://meters', {
      master_peak: .65, mic_peak: .3, trigger_peak: .14, ducking_active: false, groups: values('group_id'),
      app_peaks: values('app_key'), output_peaks: { 'render-A': .65, 'render-B': .32 }, input_peaks: { 'capture-A': .3 }, sessions: {},
    })
  }
  const qa = window.qa = {
    nonce, ready: 0, dataReady: 0, calls: [], unsupported: [], reject: {}, delay: {}, inFlight: {}, maxFlight: {},
    snap, cfg, listeners, emit, publish, meters, writes() { return this.calls.filter(c => /^(set_|patch_|toggle_|apply_|complete_|save_|install_|update_)/.test(c.cmd)) },
  }
  function perform(cmd, args) {
    switch (cmd) {
      case 'plugin:event|listen': listeners.set(args.handler, args.event); return args.handler
      case 'plugin:event|unlisten': listeners.delete(args.eventId); return
      case 'plugin:event|emit': emit(args.event, args.payload); return
      case 'plugin:window|is_visible': case 'plugin:window|is_focused': return true
      case 'plugin:window|is_minimized': case 'plugin:window|is_maximized': return false
      case 'plugin:app|version': return '2.4.0-beta.4'
      case 'report_main_frontend_ready': qa.ready = performance.now(); return
      case 'report_main_mixer_data_ready': qa.dataReady = performance.now(); return
      case 'get_audio_snapshot': return snap
      case 'get_app_config': return cfg
      case 'get_windows_ducking': return 'off'
      case 'get_autostart_status': return false
      case 'get_remote_status': return { running: false, port: 0, urls: [], pin_required: false }
      case 'get_mirror_status': return { active: false, config_generation: '1', applied_generation: '1' }
      case 'get_sidetone_status': return { active: false, gate_open: false, config_generation: '1', applied_generation: '1' }
      case 'get_game_mode_status': return { phase: 'idle', reason: 'disabled', process: null, profile_id: null, elapsed_ms: 0 }
      case 'run_audio_doctor': return { findings: [], problems: 0, ignored_apps: 0 }
      case 'take_config_notice': case 'take_incoming_scene': case 'autoeq_suggest': case 'get_recovery_review': return null
      case 'get_profile_route_status': case 'list_running_processes': case 'get_midi_devices': return []
      case 'get_output_eq_status': return { scope: 'legacy_global', profile_id: cfg.active_profile_id, enabled: false, installed: false,
        writable: false, file_verified: false, outputs: {}, revision: 1 }
      case 'set_midi_learn': if (args.active === false) return; throw Error('QA cannot activate MIDI learning')
      case 'get_eq_apo_status': return { installed: false, writable: false, config_path: '', presets: [], output_id: snap.default_output_id, revision: qa.calls.filter(c => c.cmd === cmd).length }
      case 'set_master_volume': snap.master_volume = args.volume; return
      case 'set_master_mute': snap.master_muted = args.muted; return
      case 'set_device_volume': [...snap.inputs, ...snap.outputs].find(d => d.id === args.deviceId).volume = args.volume; return
      case 'set_app_volume': snap.groups.find(g => g.app_key === args.appKey).volume = args.volume; return
      case 'set_app_mute': snap.groups.find(g => g.app_key === args.appKey).is_muted = args.muted; return
      case 'set_ducking_parameters':
        if (args.expected.active_profile_id !== cfg.active_profile_id || args.expected.meter_generation !== cfg.app_meter_config_generation) throw Error('QA_STALE_DUCKING')
        Object.assign(cfg.ducking, args.patch); return publish()
      case 'set_ducking_config': cfg.ducking = args.config; return publish()
      case 'midi_surface_state': return {
        available: !!options.rack, status: {selected:false,phase:'off',detail:'',indicators:{}},
        ports:{ inputs:[{id:2,name:'Controller'}], outputs:[{id:3,name:'LED'}] },
      }
      case 'get_hotkey_registration': return cfg.hotkeys
      case 'set_app_balance': snap.groups.find(g => g.app_key === args.appKey).balance = args.balance; return
      case 'set_hotkeys': cfg.hotkeys = args.bindings; return publish()
      case 'set_toggle_devices': cfg.toggle_devices = args.devices; return publish()
      case 'set_safe_new_app_ceiling': cfg.safe_new_app_ceiling = args.ceiling; return publish()
      case 'set_peak_guard_config': cfg.peak_guard = args.peakGuard; return [snap, publish()]
      case 'set_preferences': cfg.language = args.language ?? cfg.language; return publish()
      case 'complete_onboarding': cfg.onboarding_completed = args.completed; return publish()
      case 'set_default_device': {
        const devices = args.flow === 'capture' ? snap.inputs : snap.outputs
        if (!devices.some(d => d.id === args.deviceId)) throw Error('Fixture endpoint unavailable')
        devices.forEach(d => { d.is_default = d.id === args.deviceId })
        snap[args.flow === 'capture' ? 'default_input_id' : 'default_output_id'] = args.deviceId
        return snap
      }
      case 'apply_profile': snap.active_profile_id = cfg.active_profile_id = args.profileId; return [snap, publish()]
      default: qa.unsupported.push(cmd); throw Error('QA: unsupported ' + cmd)
    }
  }
  window.addEventListener('pointerdown', e => { qa.lastPointer = e.pointerId }, true)
  window.isTauri = true
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener(_name, id) { callbacks.delete(id); listeners.delete(id) } }
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main', windowLabel: 'main' } },
    transformCallback(fn) { callbacks.set(++next, fn); return next },
    unregisterCallback(id) { callbacks.delete(id) },
    async invoke(cmd, args = {}) {
      const record = { cmd, args: structuredClone(args), time: performance.now() }
      qa.calls.push(record)
      qa.inFlight[cmd] = (qa.inFlight[cmd] || 0) + 1
      qa.maxFlight[cmd] = Math.max(qa.maxFlight[cmd] || 0, qa.inFlight[cmd])
      try {
        const ms = Array.isArray(qa.delay[cmd]) ? qa.delay[cmd].shift() : qa.delay[cmd]
        if (ms) await new Promise(resolve => setTimeout(resolve, ms))
        if (qa.reject[cmd]) { qa.reject[cmd]--; throw Error('QA_WRITE_DENIED') }
        return structuredClone(perform(cmd, args))
      } finally {
        qa.inFlight[cmd]--
        record.end = performance.now()
      }
    },
  }
}
