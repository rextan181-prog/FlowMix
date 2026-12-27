// Offline Windows UI test helper. No product mocks are included in the application bundle.
const fs = require('node:fs')
const path = require('node:path')
const http = require('node:http')
const { spawn } = require('node:child_process')
const { once } = require('node:events')
const { setTimeout: wait } = require('node:timers/promises')
const fixture = require('./fusion-qa-fixture.cjs')
const root = path.resolve(__dirname, '..')
const qa = path.join(root, '_qa25', 'qa')
const mime = { '.html': 'text/html', '.css': 'text/css', '.js': 'text/javascript', '.woff': 'font/woff', '.woff2': 'font/woff2', '.webp': 'image/webp', '.svg': 'image/svg+xml', '.png': 'image/png' }
const inside = (tree, file) => file.startsWith(tree + path.sep)

async function withBrowser(build, label, work) {
  const base = path.resolve(root, build)
  if (!inside(root, base) || !fs.existsSync(path.join(base, 'index.html'))) throw Error('Expected Vite output inside working copy')
  if (!/^[A-Za-z0-9_-]+$/.test(label) || label === 'baseline') throw Error('Invalid report label')
  const out = path.join(qa, label)
  fs.mkdirSync(out, { recursive: true })
  const profile = fs.mkdtempSync(path.join(qa, 'profile-'))
  const server = http.createServer((req, res) => {
    const file = new URL(req.url, 'http://localhost').pathname.replace(/^\/$/, '/index.html')
    const asset = path.resolve(base, '.' + file)
    if (!/^\/(index\.html|assets\/[-a-zA-Z0-9_.]+)$/.test(file) || !inside(base, asset) || !fs.existsSync(asset)) {
      res.writeHead(404).end()
      return
    }
    res.writeHead(200, {
      'Content-Type': mime[path.extname(asset)] || 'application/octet-stream',
      'Content-Security-Policy': "default-src 'self'; object-src 'none'; media-src 'none'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'none'",
      'Permissions-Policy': 'microphone=(),camera=(),display-capture=()',
      'Cache-Control': 'private, max-age=60',
    })
    fs.createReadStream(asset).pipe(res)
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  const origin = 'http://127.0.0.1:' + server.address().port
  const exe = path.join(process.env['ProgramFiles(x86)'] || 'C:\\Program Files (x86)', 'Microsoft', 'Edge', 'Application', 'msedge.exe')
  const edge = spawn(exe, [
    '--headless=new', '--remote-debugging-pipe', '--no-first-run', '--disable-features=msEdgeStartupBoost,msEdgeBackgroundMode',
    '--disable-background-mode', '--disable-sync', '--disable-extensions', '--disable-background-networking',
    '--no-default-browser-check', '--mute-audio', '--disable-gpu', '--user-data-dir=' + profile, 'about:blank',
  ], { stdio: ['ignore', 'ignore', 'pipe', 'pipe', 'pipe'], windowsHide: true })
  const done = once(edge, 'exit').catch(() => null)
  let error = '', serial = 0, pending = '', session, first, init
  const calls = new Map(), errors = [], observers = new Set()
  edge.stderr.on('data', d => { error = (error + String(d)).slice(-500) })
  edge.stdio[4].setEncoding('utf8')
  edge.stdio[4].on('data', chunk => {
    const frames = (pending + chunk).split('\0')
    pending = frames.pop()
    for (const frame of frames) {
      if (!frame) continue
      const message = JSON.parse(frame)
      calls.get(message.id)?.(message)
      if (message.method === 'Runtime.exceptionThrown') {
        const e = message.params.exceptionDetails
        errors.push(e.exception?.description ?? e.text)
      }
      if (message.method === 'Runtime.consoleAPICalled' && message.params.type === 'error') {
        errors.push(message.params.args.map(a => a.description ?? a.value).join(' '))
      }
      for (const observer of observers) observer(message)
    }
  })
  function send(method, params = {}, sessionId = session) {
    const id = ++serial
    return new Promise((resolve, reject) => {
      const timeout = setTimeout(() => { calls.delete(id); reject(Error(method + ' timed out ' + error)) }, method === 'Page.navigate' ? 45000 : 15000)
      calls.set(id, m => {
        clearTimeout(timeout)
        calls.delete(id)
        if (m.error) reject(Error(method + ': ' + JSON.stringify(m.error)))
        else resolve(m.result)
      })
      edge.stdio[3].write(JSON.stringify({ id, method, params, sessionId: sessionId || undefined }) + '\0')
    })
  }
  async function read(fn, ...args) {
    const expression = typeof fn === 'function' ? '(' + fn + ')(...' + JSON.stringify(args) + ')' : fn
    const r = await send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true })
    if (r.exceptionDetails) throw Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text)
    return r.result.value
  }
  async function until(fn, ms = 4500) {
    const limit = Date.now() + ms
    do {
      if (await read(fn)) return
      await wait(50)
    } while (Date.now() < limit)
    throw Error('Timed out: ' + fn.toString().slice(0, 160) + ' ' + errors.join(' ').slice(0, 500))
  }
  async function open(opts = {}) {
    const { width = 1240, height = 780, dpi = 1, reduced = false } = opts
    await send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: dpi, mobile: false })
    await send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: reduced ? 'reduce' : 'no-preference' }] })
    if (init) await send('Page.removeScriptToEvaluateOnNewDocument', init)
    const nonce = ++first
    init = await send('Page.addScriptToEvaluateOnNewDocument', { source: '(' + fixture + ')(' + JSON.stringify({ ...opts, nonce }) + ')' })
    errors.length = 0
    await send('Page.navigate', { url: origin + '/index.html?test=' + nonce })
    await until('window.qa?.nonce===' + nonce + ' && document.readyState==="complete" && !!document.querySelector("#root header") && qa.ready > 0')
    await read('document.fonts.ready.then(()=>true)')
    await wait(180)
  }
  async function shot(name) {
    if (!/^[\w.-]+$/.test(name)) throw Error('Invalid screenshot name')
    const img = await send('Page.captureScreenshot', { format: 'png', fromSurface: true })
    fs.writeFileSync(path.join(out, name + '.png'), Buffer.from(img.data, 'base64'))
  }
  const key = async (key, vk, modifiers = 0) => {
    for (const type of ['keyDown', 'keyUp']) await send('Input.dispatchKeyEvent', {
      type, key, code: key === ' ' ? 'Space' : key, windowsVirtualKeyCode: vk, modifiers,
      ...(type === 'keyDown' && key === 'Enter' ? { text: '\r', unmodifiedText: '\r' } : {}),
    })
  }
  const mouse = (type, x, y, buttons = 0, button = buttons ? 'left' : 'none') =>
    send('Input.dispatchMouseEvent', { type, x, y, buttons, button, clickCount: type === 'mouseMoved' ? 0 : 1 })
  async function click(fn) {
    const selector = typeof fn === 'function' ? '(' + fn + ')()' : 'document.querySelector(' + JSON.stringify(fn) + ')'
    await read('(' + selector + ')?.scrollIntoView({block:"nearest",inline:"nearest",behavior:"instant"})')
    const point = await read('(' + ((el) => {
      if (!el || el.disabled) return
      const box = el.getBoundingClientRect()
      const x = box.left + box.width / 2, y = box.top + box.height / 2
      if (el.contains(document.elementFromPoint(x, y))) return [x, y]
    }) + ')(' + selector + ')')
    if (!point) throw Error('Button not hittable: ' + selector)
    await mouse('mouseMoved', ...point)
    await mouse('mousePressed', ...point, 1, 'left')
    await mouse('mouseReleased', ...point, 0, 'left')
  }
  try {
    first = 0
    const browser = await send('Browser.getVersion')
    const { targetId } = await send('Target.createTarget', { url: 'about:blank' })
    session = (await send('Target.attachToTarget', { targetId, flatten: true })).sessionId
    for (const domain of ['Page', 'Runtime', 'Performance']) await send(domain + '.enable')
    return await work({ open, read, send, click, key, mouse, shot, until, wait, errors, browser, out, observers })
  } finally {
    server.close()
    server.closeAllConnections()
    await send('Browser.close', {}, null).catch(() => {})
    await Promise.race([done, wait(2500)])
    if (edge.exitCode === null && !edge.killed) edge.kill()
    if (edge.exitCode !== null && inside(qa, profile) && path.basename(profile).startsWith('profile-')) {
      try { fs.rmSync(profile, { recursive: true, force: true, maxRetries: 2 }) }
      catch { console.warn('Isolated Edge test profile remains at', profile) }
    }
  }
}

module.exports = { withBrowser }
