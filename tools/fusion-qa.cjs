// From project root: node tools/fusion-qa.cjs _fusion/qa/baseline before
//                     node tools/fusion-qa.cjs dist after
// Optional third argument: comma-separated cases, e.g. simple,studio,duck,matrix
const fs = require('node:fs')
const path = require('node:path')
const assert = require('node:assert/strict')
const { withBrowser } = require('./fusion-qa-driver.cjs')
const { testMotion, testDrag, testQueue, record } = require('./fusion-qa-motion.cjs')


const cases = [
  ['simple', { lang: 'ru' }],
  ['studio', { lang: 'ru', mode: 'studio' }],
  ['duck', { theme: 'daylight' }, 'Auto-Ducking'],
  ['matrix', { mode: 'studio', theme: 'daylight' }, 'Routing Matrix'],
  ['eq', { width: 900, height: 650, dpi: 1.5, mode: 'studio', theme: 'graphite' }, 'Parametric EQ'],
  ['tiny', { width: 420, height: 380, dpi: 2, lang: 'ru', longNames: true, count: 1 }],
  ['tiny-studio', { width: 420, height: 380, dpi: 1.5, lang: 'ru', mode: 'studio', duplicates: true, longNames: true, theme: 'amber' }],
  ['tiny-panel', { width: 420, height: 380, dpi: 1.25, lang: 'ru', theme: 'graphite', reduced: true }, 'Auto-Ducking'],
  ['empty', { width: 900, height: 650, count: 0, noDevices: true, theme: 'daylight' }],
  ['twenty', { width: 1280, height: 720, count: 20, mode: 'studio', dpi: 1.25, theme: 'amber', lang: 'ru' }],
  ['large', { width: 1920, height: 1080, count: 30, mode: 'studio', theme: 'graphite', longNames: true }],
  ['duplicates', { width: 900, height: 650, lang: 'ru', duplicates: true, complex: true, dpi: 1.25, longNames: true }],
  ['legacy', { legacy: true, theme: 'graphite' }],
  ['welcome', { firstRun: true, lang: 'ru', dpi: 1.5 }],
  ['welcome-empty', { width: 420, height: 380, firstRun: true, count: 0, noDevices: true, dpi: 2, reduced: true }],
]
function inspect() {
  const root = document.documentElement, header = document.querySelector('header')
  const body = document.body.innerText
  const visible = el => !!el.getClientRects().length && !el.closest('[inert]') && getComputedStyle(el).visibility !== 'hidden'
  const sliders = [...document.querySelectorAll('[role=slider]')].filter(visible)
  const expanded = [...document.querySelectorAll('button[aria-expanded=true]')].filter(visible)
  const dialog = [...document.querySelectorAll('[role=dialog],dialog[open]')].filter(visible)
  const controls = [...document.querySelectorAll('button,select,[role=slider],input')].filter(visible)
  const unlabeled = controls.filter(el => !(el.innerText?.trim() || el.labels?.length || el.title || el.getAttribute('aria-label') ||
    el.getAttribute('aria-labelledby') || el.placeholder || el.closest('label'))).map(el => el.outerHTML.slice(0, 125))
  const badOverflow = [...document.querySelectorAll('div,aside,section,header,footer,main,nav')].filter(el => {
    if (!visible(el) || !el.clientWidth || el.scrollWidth - el.clientWidth < 5) return false
    if (!['clip', 'hidden'].includes(getComputedStyle(el).overflowX)) return false
    return [...el.children].some(child => {
      const a = el.getBoundingClientRect(), b = child.getBoundingClientRect()
      return b.left < a.left - 4 || b.right > a.right + 4
    })
  }).map(el => [el.className?.toString()?.slice(0, 85), el.scrollWidth - el.clientWidth])
  return {
    ready: qa.ready, dataReady: qa.dataReady, paint: performance.getEntriesByType('paint').map(p => [p.name, p.startTime]),
    width: innerWidth, height: innerHeight, dpi: devicePixelRatio, lang: root.lang, theme: root.dataset.theme,
    reduced: matchMedia('(prefers-reduced-motion: reduce)').matches, title: header?.innerText.slice(0, 80),
    xOverflow: root.scrollWidth - root.clientWidth, yOverflow: root.scrollHeight - root.clientHeight,
    sliders: sliders.length, vertical: sliders.filter(s => s.getAttribute('aria-orientation') === 'vertical').length,
    dialogs: dialog.length, expanded: expanded.map(d => d.innerText), discord: body.includes('Discord'),
    invalidText: /NaN|undefined|\[object Object\]/.test(body), unlabeled, overflowReview: badOverflow.slice(0, 12),
    calls: qa.calls.length, writes: qa.writes().map(c => c.cmd), listeners: qa.listeners.size, unknown: qa.unsupported,
  }
}
async function screen(api, name, opts, panel, row) {
  const { open, read, click, wait, shot } = api
  await open(opts)
  await read(() => qa.meters())
  if (panel) {
    const target = await read(name => {
      const tool = { 'Auto-Ducking': 'ducking', 'Routing Matrix': 'matrix', 'Parametric EQ': 'eq' }[name]
      const button = document.querySelector('button[data-tool=' + tool + ']') ||
        [...document.querySelectorAll('button')].find(b => b.innerText.trim().startsWith(name))
      if (!button) return null
      button.dataset.qaPanel = 'true'
      return button.getAttribute('aria-expanded')
    }, panel)
    if (target !== 'true') await click('[data-qa-panel]')
  }
  await wait(380)
  row.metrics = await read(inspect)
  await shot(name)
  const m = row.metrics
  assert.equal(m.width, opts.width || 1240)
  assert.equal(m.height, opts.height || 780)
  assert.equal(m.dpi, opts.dpi || 1)
  assert.equal(m.lang, opts.lang || 'en')
  assert.equal(m.theme, opts.theme || 'midnight-violet')
  assert.equal(m.reduced, !!opts.reduced)
  assert.equal(m.xOverflow, 0)
  assert.equal(m.invalidText, false)
  assert.equal(m.dialogs, opts.firstRun ? 1 : 0)
  assert.ok(m.ready > 0 && m.dataReady > 0, 'Missing readiness callbacks')
  assert.deepEqual(m.writes, [])
  if (opts.count !== 0 && !opts.firstRun) {
    assert.ok(m.discord, 'Missing first app')
    assert.ok(m.sliders >= 1, 'No sliders')
    assert.equal(m.vertical > 0, opts.mode === 'studio' || !!opts.legacy)
  }
  if (panel) assert.ok(await read(name => {
    const button = document.querySelector('[data-qa-panel]')
    return button?.getAttribute('aria-expanded') === 'true' || (!button?.hasAttribute('aria-expanded') &&
      name === 'Routing Matrix' && document.body.innerText.includes('No current policy operations reported.'))
  }, panel), 'Panel did not open')
}
async function run(api, build, label, selection) {
  const baseline = /baseline/.test(build)
  const report = {
    started: new Date().toISOString(), build, label, browser: api.browser.product,
    environment: 'Vite index.html on loopback, headless Edge CDP with temporary profile, synthetic Tauri responses. No OS/audio access.',
    limits: [
      'GPU disabled. Shared PC with competing workloads. No isolated CPU, hardware FPS or timing guarantee.',
      'Observed first app UI and declared assertions only. Review PNGs, overflowReview and unlabeled candidates manually.',
      'DPI emulates Chromium CSS pixel ratio. No physical Windows scaling, refresh rate, GPU, WebView2 or native audio measurement.',
      'rAF gaps and input to double-rAF are scheduling proxies, not display latency. Long tasks include harness overhead.',
      'First navigation in new browser profile, subsequent pages can reuse bundled assets. Startup timings are browser only.',
    ],
    results: [],
  }
  const save = () => fs.writeFileSync(path.join(api.out, 'report.json'), JSON.stringify(report, null, 2) + '\n')
  async function test(name, opts, action) {
    if (selection && !selection.includes(name)) return
    const row = { name, opts, status: 'FAIL' }
    report.results.push(row)
    api.errors.length = 0
    try {
      await action(row)
      row.unsupported = await api.read('qa.unsupported')
      assert.deepEqual(row.unsupported, [], 'Unmodelled command')
      assert.deepEqual(api.errors, [], 'Browser errors')
      row.status = 'PASS'
    } catch (err) {
      row.reason = String(err.stack).slice(0, 750)
      row.browserErrors = [...api.errors].slice(0, 5)
      row.debug = await api.read('({text:document.body.innerText.slice(-500),active:document.activeElement?.outerHTML.slice(0,160),unsupported:window.qa?.unsupported})').catch(() => null)
      await api.shot(name + '-error').catch(() => {})
    }
    save()
    await api.wait(700)
    console.log(row.status, name, row.reason?.split('\n')[0] || '')
  }
  for (const [name, opts, panel] of cases) await test(name, opts, row => screen(api, name, opts, panel, row))
  for (const count of [6, 30]) await test('motion-' + count, { count }, row => testMotion(api, row))
  await test('reduced', { reduced: true }, row => testMotion(api, row))
  await test('drag', { mode: 'studio' }, row => testDrag(api, row))
  await test('queue', {}, row => testQueue(api, row))
  if (!baseline) {
    const { wizard } = require('./fusion-qa-onboarding.cjs')
    for (const scenario of ['complete', 'skip', 'denied', 'later', 'nodevice']) {
      await test('wizard-' + scenario, { scenario }, row => wizard(api, row))
    }
    await test('record', {}, row => record(api, row))
  }
  if (!report.results.length) throw Error('No matching cases')
  report.finished = new Date().toISOString()
  report.passed = report.results.filter(t => t.status === 'PASS').length
  report.failed = report.results.length - report.passed
  save()
  console.log('PASS', report.passed, 'FAIL', report.failed)
  if (report.failed) process.exitCode = 1
}
const [build = 'dist', label = 'after', filter] = process.argv.slice(2)
withBrowser(build, label, api => run(api, build, label, filter?.split(','))).catch(e => { console.error(e); process.exitCode = 1 })
