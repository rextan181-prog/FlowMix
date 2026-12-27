// Local UI state with the production modules, no Tauri or user profile.
const test = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const vm = require('node:vm')
const ts = require('typescript')

function session(initial = {}, denied = '') {
  const values = new Map(Object.entries(initial))
  const listeners = new Map()
  const window = {
    localStorage: {
      getItem: key => values.get(key) ?? null,
      setItem(key, value) {
        if (key === denied) throw Error('Read only')
        values.set(key, value)
      },
      removeItem: key => values.delete(key),
    },
    addEventListener: (event, fn) => listeners.set(event, fn),
    removeEventListener: event => listeners.delete(event),
    dispatchEvent: event => listeners.get(event.type)?.(event),
  }
  const document = { documentElement: { dataset: {} } }
  const imports = { react: {} }
  for (const name of ['onboardingMotion', 'appearance', 'onboardingPause']) {
    const source = fs.readFileSync(path.resolve(__dirname, '../src/lib', name + '.ts'), 'utf8')
    const result = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 } })
    const exports = {}
    vm.runInNewContext(result.outputText, {
      window, document, exports,
      require: key => { assert.ok(Object.hasOwn(imports, key), key); return imports[key] },
      CustomEvent: class { constructor(type, detail) { Object.assign(this, { type }, detail) } },
    })
    imports['./' + name] = exports
  }
  return { ...imports['./appearance'], ...imports['./onboardingPause'], window, document, values }
}

for (const design of ['classic', 'fusion']) for (const viewMode of ['simple', 'studio']) {
  test(design + ' / ' + viewMode + ' preserves independent appearance choices and audio data', () => {
    const s = session({ untouched: 'profile' })
    let last
    const off = s.subscribeAppearance(event => { last = { ...event } })
    for (const theme of ['midnight-violet', 'graphite', 'daylight', 'amber']) {
      const expected = { design, viewMode, theme }
      assert.equal(s.commitAppearance(expected).persisted, true)
      assert.deepEqual({ ...s.readStoredAppearance() }, expected)
      assert.deepEqual(last, expected)
      assert.equal(s.document.documentElement.dataset.theme, theme)
      assert.equal(s.values.get('untouched'), 'profile')
    }
    const other = design === 'fusion' ? 'classic' : 'fusion'
    s.values.set(s.DESIGN_KEY, other)
    s.window.dispatchEvent({ type: 'storage', key: s.DESIGN_KEY, storageArea: s.window.localStorage })
    assert.deepEqual(last, { design: other, theme: 'amber', viewMode })
    off()
  })
}

test('migration reads legacy or invalid appearance without writing a default', () => {
  const s = session({ 'flowmix.theme': 'amber' })
  for (const complete of [true, undefined, false]) {
    const result = s.resolveAppearance(s.readStoredAppearance(), complete)
    assert.deepEqual({ ...result }, { design: 'classic', viewMode: complete === false ? 'simple' : 'studio', theme: 'amber' })
  }
  assert.equal(s.values.size, 1)
  s.values.set(s.DESIGN_KEY, 'garbage')
  assert.equal(s.readStoredAppearance().design, 'classic')
  assert.equal(s.values.get(s.DESIGN_KEY), 'garbage')
})

test('paused setup never resumes beyond devices or carries device consent', () => {
  const s = session()
  const appearance = { design: 'fusion', viewMode: 'studio', theme: 'graphite' }
  assert.ok(s.pauseSetup({ step: 4, appearance, reducedMotion: true, mascot: false }))
  assert.deepEqual(JSON.parse(JSON.stringify(s.readPause())), { step: 3, appearance, reducedMotion: true, mascot: false })
  assert.ok(s.pauseSetup(null))
  assert.equal(s.readPause(), null)
})

test('failure writing design rolls back storage and retains the current choice for this session', () => {
  const initial = { 'flowmix.design': 'classic', 'flowmix.theme': 'amber', 'flowmix.viewMode': 'studio' }
  const s = session(initial, 'flowmix.design')
  const next = { design: 'fusion', viewMode: 'simple', theme: 'graphite' }
  assert.equal(s.commitAppearance(next).persisted, false)
  assert.deepEqual(Object.fromEntries(s.values), initial)
  assert.deepEqual({ ...s.readStoredAppearance() }, next)
})
