const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')

function prepare() {
  const qa = window.qa
  qa.tool = (name = 'ducking') => document.querySelector('button[data-tool=' + name + ']') ||
    [...document.querySelectorAll('button')].find(b => b.innerText.startsWith(name === 'ducking' ? 'Auto-Ducking' : 'Parametric EQ'))
  if (!qa.tool()) return false
  qa.tool().dataset.qaDock = 'true'
  return true
}
async function perf(send) {
  const { metrics } = await send('Performance.getMetrics')
  return Object.fromEntries(metrics
    .filter(m => ['JSHeapUsedSize', 'Nodes', 'JSEventListeners', 'TaskDuration', 'LayoutDuration', 'RecalcStyleDuration'].includes(m.name))
    .map(m => [m.name, m.value]))
}
async function testMotion({ open, read, click, wait, send, key, shot }, row) {
  await open(row.opts)
  assert.ok(await read(prepare))
  row.before = await perf(send)
  await click('[data-qa-dock]')
  await wait(355)
  row.initial = await read(() => ({
    active: qa.tool().getAttribute('aria-expanded'),
    transitions: getComputedStyle(document.querySelector('.fm-drawer') || qa.tool()).transitionDuration,
    listeners: qa.listeners.size,
  }))
  assert.equal(row.initial.active, 'true')
  row.metrics = await read(async () => {
    const samples = [], inputs = [], long = [], responses = []
    const summary = a => {
      const sorted = a.slice().sort((a, b) => a - b)
      const nth = p => +(sorted[Math.max(0, Math.ceil(p * a.length) - 1)] || 0).toFixed(2)
      return { samples: a.length, p50: nth(.5), p95: nth(.95), max: nth(1), over25: a.filter(x => x > 25).length }
    }
    const obs = new PerformanceObserver(list => long.push(...list.getEntries().map(e => e.duration)))
    obs.observe({ type: 'longtask' })
    let last, id
    const frame = t => { if (last) samples.push(t - last); last = t; id = requestAnimationFrame(frame) }
    id = requestAnimationFrame(frame)
    for (let i = 0; i < 24; i++) {
      const requested = performance.now()
      qa.tool().click()
      requestAnimationFrame(() => {
        const hit = qa.tool().getAttribute('aria-expanded') === String(!!(i % 2))
        responses.push(hit)
        requestAnimationFrame(() => inputs.push(performance.now() - requested))
      })
      await new Promise(r => setTimeout(r, 52))
    }
    await new Promise(r => setTimeout(r, 420))
    cancelAnimationFrame(id)
    obs.disconnect()
    return {
      frameMs: summary(samples), clickToDoubleRafMs: summary(inputs), longTasks: long,
      missedAtFirstRaf: responses.filter(hit => !hit).length, listeners: qa.listeners.size,
      active: qa.tool().getAttribute('aria-expanded'), drawers: document.querySelectorAll('.fm-drawer[data-open=true]').length,
      writes: qa.writes().map(c => c.cmd),
    }
  })
  row.after = await perf(send)
  assert.equal(row.metrics.active, 'true')
  assert.equal(row.metrics.clickToDoubleRafMs.samples, 24)
  assert.deepEqual(row.metrics.writes, [])
  assert.equal(row.metrics.listeners, row.initial.listeners)
  const fusion = await read('!!document.querySelector(".fm-drawer")')
  if (!fusion) return
  assert.equal(row.metrics.drawers, 1)
  if (row.opts.reduced) assert.ok(row.initial.transitions.split(',').every(s => parseFloat(s) <= .001))
  await read(async () => {
    for (let i = 0; i < 20; i++) {
      qa.tool(i % 2 ? 'ducking' : 'eq').click()
      await new Promise(r => setTimeout(r, 42))
    }
  })
  await wait(375)
  assert.equal(await read('qa.tool().getAttribute("aria-expanded")'), 'true')
  await read(() => document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', isComposing: true, bubbles: true })))
  await wait(75)
  assert.equal(await read('qa.tool().getAttribute("aria-expanded")'), 'true')
  await key('Escape', 27)
  await wait(350)
  row.final = await read(() => ({
    active: qa.tool().getAttribute('aria-expanded'), focusRestored: document.activeElement === qa.tool(),
    writes: qa.writes().map(c => c.cmd), listeners: qa.listeners.size,
  }))
  assert.equal(row.final.active, 'false')
  assert.equal(row.final.focusRestored, true)
  assert.deepEqual(row.final.writes, [])
  if (row.opts.reduced) await shot('reduced-closed')
}

async function testDrag({ open, read, mouse, wait, send, key }, row) {
  await open(row.opts)
  assert.ok(await read(prepare))
  const point = await read(() => {
    const faders = [...document.querySelectorAll('[aria-orientation=vertical][role=slider]')]
    const s = faders.find(el => el.getAttribute('aria-label')?.includes('Discord')) || faders[0]
    if (!s) return null
    s.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'instant' })
    qa.slider = s
    qa.fader = () => {
      const el = qa.slider
      const { x, y, width, height } = el.getBoundingClientRect()
      return { x: x + width / 2, y: y + height / 2, h: height, value: Number(el.getAttribute('aria-valuenow')),
        connected: el.isConnected, capture: el.hasPointerCapture(qa.lastPointer || 1), pid: qa.lastPointer, label: el.getAttribute('aria-label') }
    }
    return qa.fader()
  })
  assert.ok(point && point.h > 50, 'No usable vertical fader')
  row.initial = point
  const { x, y, h } = point
  await mouse('mouseMoved', x, y)
  await mouse('mousePressed', x, y, 1, 'left')
  await mouse('mouseMoved', x, y + h * .2, 1)
  row.captured = await read('qa.fader()')
  assert.equal(row.captured.capture, true)
  const fusion = await read('!!document.querySelector(".fm-tools")')
  if (fusion) {
    await read(async () => {
      qa.snap.outputs.push({ ...qa.snap.outputs[0], id: 'render-C', is_default: false })
      qa.snap.outputs.forEach(d => { d.is_default = d.id === 'render-B' })
      qa.snap.default_output_id = 'render-B'
      qa.emit('audio://sessions', qa.snap)
      for (let i = 0; i < 21; i++) {
        qa.tool().click()
        await new Promise(r => setTimeout(r, 25))
      }
    })
    row.during = await read('qa.fader()')
  }
  await mouse('mouseMoved', x, y - h * .17, 1)
  await mouse('mouseReleased', x, y - h * .17, 0, 'left')
  await wait(380)
  row.end = await read('qa.fader()')
  assert.equal(row.end.capture, false)
  assert.ok(row.end.value > 60 && row.end.value < 80, 'Final position mismatch')
  if (fusion) {
    assert.ok(row.during.connected && row.during.capture, 'Gesture lost during hotplug')
    assert.ok(Math.abs(row.during.x - x) < 1 && Math.abs(row.during.h - h) < 1, 'Active fader moved')
    if (await read('qa.tool().getAttribute("aria-expanded")==="true"')) {
      await read('qa.tool().click()')
      await wait(350)
    }
  }
  await read('qa.slider.focus()')
  await key('Home', 36)
  await wait(50)
  assert.equal(await read('qa.fader().value'), 0)
  await key('ArrowUp', 38)
  await wait(50)
  assert.equal(await read('qa.fader().value'), 2)
  if (fusion) {
    await key('PageUp', 33)
    await wait(50)
    assert.equal(await read('qa.fader().value'), 12)
  }
  const wheel = await read('qa.fader()')
  await send('Input.dispatchMouseEvent', { type: 'mouseWheel', x: wheel.x, y: wheel.y, deltaX: 0, deltaY: 36 })
  await wait(110)
  row.wheel = await read('qa.fader()')
  if (fusion) assert.equal(row.wheel.value, wheel.value)
  for (const kind of ['pointercancel', 'blur']) {
    const current = await read('qa.fader()')
    await mouse('mousePressed', current.x, current.y, 1, 'left')
    await read(kind => {
      if (kind === 'blur') window.dispatchEvent(new Event('blur'))
      else qa.slider.dispatchEvent(new PointerEvent(kind, { pointerId: qa.lastPointer, bubbles: true }))
    }, kind)
    await wait(45)
    row[kind] = await read('qa.fader()')
    await mouse('mouseReleased', current.x, current.y, 0, 'left')
    if (fusion) assert.equal(row[kind].capture, false)
  }
  row.commands = await read('qa.writes().map(c=>c.cmd)')
  assert.ok(row.commands.every(c => c === 'set_app_volume'))
}

async function testQueue({ open, read, click, wait, key, mouse, until }, row) {
  await open()
  assert.ok(await read(prepare))
  await click('[data-qa-dock]')
  await wait(370)
  const ranges = await read(() => {
    qa.params = [50, 80].map(max => [...document.querySelectorAll('[role=slider]')].find(el => Number(el.getAttribute('aria-valuemax')) === max))
    if (!qa.params.every(Boolean)) return []
    qa.delay.set_ducking_parameters = [3000, 0]
    qa.values = () => [50, 80].map(max => +[...document.querySelectorAll('[role=slider]')].find(el => Number(el.getAttribute('aria-valuemax')) === max)?.getAttribute('aria-valuenow'))
    qa.moves = []
    for (const event of ['pointerdown', 'pointermove', 'pointerup', 'pointercancel', 'lostpointercapture']) {
      window.addEventListener(event, e => { if (e.buttons || event !== 'pointermove') qa.moves.push([event,e.pointerId,Math.round(e.clientX),e.target.closest('[role=slider]')?.getAttribute('aria-label')]) }, true)
    }
    return qa.values()
  })
  assert.deepEqual(ranges, [5, 20])
  for (const [i, hz] of [[0, 24], [1, 120]]) {
    const pos = await read(i => {
      const node = qa.params[i]
      node.scrollIntoView({ block: 'center', behavior: 'instant' })
      const { x, y, width, height } = node.getBoundingClientRect()
      return [x, y + height / 2, width]
    }, i)
    const [x, y, width] = pos
    await mouse('mousePressed', x + 9, y, 1, 'left')
    for (let n = 1; n <= 10; n++) {
      await mouse('mouseMoved', x + 9 + (width - 18) * n / 15, y, 1)
      await wait(1000 / hz)
    }
    await mouse('mouseReleased', x + 9 + (width - 18) * 2 / 3, y, 0, 'left')
  }
  row.pending = await read(() => {
    const times = qa.writes().map(w => w.time)
    const info = { ui: qa.values(), moves:qa.moves, count: times.length, active: qa.inFlight.set_ducking_parameters }
    qa.emit('config://updated', qa.cfg)
    return info
  })
  await wait(80)
  row.afterEvent = await read('qa.values()')
  assert.deepEqual(row.afterEvent, row.pending.ui)
  await until('qa.writes().length >= 2 && !qa.inFlight.set_ducking_parameters', 4800)
  await wait(100)
  row.ack = await read(() => ({
    ui: qa.values(), cfg: [Math.round(qa.cfg.ducking.threshold * 100), Math.round(qa.cfg.ducking.duck_level * 100)],
    flight: qa.maxFlight.set_ducking_parameters, writes: qa.writes().map(c => c.args.patch),
  }))
  assert.equal(row.pending.active, 1)
  assert.equal(row.pending.count, 1)
  assert.equal(row.ack.flight, 1)
  assert.equal(row.ack.writes.length, 2)
  assert.ok(row.pending.ui[0] > 25 && row.pending.ui[1] > 40)
  assert.deepEqual(row.ack.ui, row.pending.ui)
  assert.deepEqual(row.ack.cfg, row.pending.ui)
  await read(() => { qa.reject.set_ducking_parameters = 1; qa.params[0].focus() })
  await key('Home', 36)
  await wait(240)
  row.rejection = await read(() => ({ ui: qa.values(), reported: document.body.innerText.includes('QA_WRITE_DENIED') }))
  assert.deepEqual(row.rejection.ui, row.ack.ui)
  assert.ok(row.rejection.reported)
  await read(() => { qa.delay.set_ducking_parameters = [450]; qa.params[1].focus() })
  await key('End', 35)
  await key('Home', 36)
  await read(() => {
    qa.cfg.active_profile_id = qa.snap.active_profile_id = 'work'
    qa.cfg.ducking.duck_level = .44
    qa.publish()
    qa.emit('audio://sessions', qa.snap)
  })
  await wait(600)
  row.changed = await read(() => ({ ui: qa.values(), total: qa.writes().length }))
  assert.equal(row.changed.total, 4, 'Old queued patch crossed profile change')
  assert.equal(row.changed.ui[1], 44)
}

// Timestamped frames from the tested page. Deliberately use the original, variable CDP
// sample intervals rather than converting this to an invented constant frame rate.
async function record({ open, send, read, wait, observers, out }, row) {
  await open()
  assert.ok(await read(prepare))
  const frames = []
  function collect(event) {
    if (event.method !== 'Page.screencastFrame') return
    const { data, metadata, sessionId } = event.params
    send('Page.screencastFrameAck', { sessionId }).catch(() => {})
    frames.push({ t: metadata.timestamp, src: 'data:image/jpeg;base64,' + data })
  }
  observers.add(collect)
  try {
    await send('Page.startScreencast', { format: 'jpeg', quality: 82, everyNthFrame: 1 })
    await wait(200)
    for (const [tool, delay] of [['ducking', 580], ['eq', 480], ['ducking', 460], ['ducking', 120], ['ducking', 510], ['ducking', 480]]) {
      await read(name => qa.tool(name).click(), tool)
      await wait(delay)
    }
  } finally {
    await send('Page.stopScreencast')
    observers.delete(collect)
  }
  assert.ok(frames.length > 3 && frames.every(f => Number.isFinite(f.t)))
  const offset = frames[0].t
  for (const f of frames) f.t = Math.round((f.t - offset) * 1000)
  row.frames = frames.length
  row.durationMs = frames.at(-1).t
  const html = '<!doctype html><meta charset="utf-8"><title>FlowMix · Edge CDP</title>' +
    '<style>body{margin:20px;color:#eee;background:#14131b;font:15px Segoe UI}img{display:block;width:min(100%,1240px);margin-top:1em}button{padding:6px 10px}</style>' +
    '<button>Повторить</button> · Запись окна Edge · Синтетические данные · ' + row.frames + ' кадров за ' + row.durationMs +
    ' мс · Частота захвата переменная<img alt="FlowMix"><script>const frames=' + JSON.stringify(frames) +
    ';let raf;function play(){cancelAnimationFrame(raf);let start=performance.now(),i=0;function tick(now){let next=i;while(i<frames.length&&frames[i].t<=now-start)i++;if(i>next)document.querySelector("img").src=frames[i-1].src;if(i<frames.length)raf=requestAnimationFrame(tick)}raf=requestAnimationFrame(tick)}document.querySelector("button").onclick=play;play()</script>'
  fs.writeFileSync(path.join(out, 'motion.html'), html)
}

module.exports = { testMotion, testDrag, testQueue, record }
