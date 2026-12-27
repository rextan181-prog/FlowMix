// Static inspection only. Does not launch FlowMix or contact any server.
// Run from project root after the offline release build (target under _qa25).
const fs = require('node:fs')
const path = require('node:path')
const { createHash } = require('node:crypto')
const { brotliDecompressSync } = require('node:zlib')
const assert = require('node:assert/strict')
const hash = buf => createHash('sha256').update(buf).digest('hex')
const root = path.resolve(__dirname, '..')
const target = path.resolve(root, process.argv[2] || '_qa25/target/release')
const dist = path.join(root, 'dist')
const exe = fs.readFileSync(path.resolve(target, process.argv[3] || 'flowmix.exe'))
assert.equal(exe.toString('ascii', 0, 2), 'MZ')
const pe = exe.readUInt32LE(60)
assert.equal(exe.readUInt32LE(pe), 0x4550)
const sections = Array.from({ length: exe.readUInt16LE(pe + 6) }, (_, n) => {
  const pos = pe + 24 + exe.readUInt16LE(pe + 20) + n * 40
  const name = exe.toString('ascii', pos, pos + 8).replace(/\0/g, '')
  const offset = exe.readUInt32LE(pos + 20)
  return { name, offset, end: offset + exe.readUInt32LE(pos + 16) }
})
const fingerprints = fs.readdirSync(target, { recursive: true }).filter(x =>
  /(?:^|[\\/])\.?fingerprint[\\/]/.test(x) && /(?:lib-tauri|bin-flowmix)\.json$/.test(x))
function flags(name, required) {
  const sets = fingerprints.filter(f => path.basename(f) === name + '.json')
    .map(f => JSON.parse(JSON.parse(fs.readFileSync(path.join(target, f), 'utf8')).features))
  assert.ok(sets.length && sets.every(set => required.every(flag => set.includes(flag))), 'missing flags: ' + name)
  return sets[0]
}
const tauri = flags('lib-tauri', ['compression', 'custom-protocol'])
const features = flags('bin-flowmix', ['recovery-v2-native', 'local-control-v1', 'midi-surface-v2'])
const cfg = JSON.parse(fs.readFileSync(path.join(root, 'src-tauri/tauri.conf.json'), 'utf8'))
assert.equal(cfg.build.frontendDist, '../dist')
const dep = fs.readFileSync(path.join(target, 'flowmix.d'), 'utf8').replace(/\\ /g, ' ')
const dir = 'tauri-codegen-assets'
const out = dep.slice(dep.indexOf(': ', 2) + 2, dep.indexOf(dir) + dir.length)
const encoded = Array.from(dep.matchAll(/tauri-codegen-assets[\\/]([a-f0-9]{64}\.\w+)/g), m => {
  const payload = fs.readFileSync(path.join(out, m[1]))
  const offset = exe.indexOf(payload)
  const section = sections.find(s => offset >= s.offset && offset + payload.length <= s.end)
  assert.ok(section, 'complete payload absent from PE sections: ' + m[1])
  const content = brotliDecompressSync(exe.subarray(offset, offset + payload.length))
  return { file: m[1], offset, section: section.name, content, length: payload.length, sha256: hash(content) }
})
assert.ok(encoded.length)
const routeRefs = html => Array.from(html.matchAll(/(?:src|href)="([^"]+)"/g), m => m[1]).sort()
const files = fs.readdirSync(dist, { recursive: true }).filter(f => fs.statSync(path.join(dist, f)).isFile())
const resources = files.map(file => {
  const route = '/' + file.split(path.sep).join('/')
  assert.ok(exe.includes(route), 'missing PE route: ' + route)
  const data = fs.readFileSync(path.join(dist, file))
  const html = file === 'index.html'
  const asset = encoded.find(e => html ? e.file.endsWith('.html') : data.equals(e.content))
  assert.ok(asset, 'missing payload: ' + file)
  if (html) {
    // Tauri serializes HTML again, normalizing void elements and attributes.
    const refs = routeRefs(asset.content.toString())
    assert.deepEqual(refs, routeRefs(data.toString()))
    assert.ok(refs.some(s => s.endsWith('.css')) && refs.some(s => s.endsWith('.js')))
    assert.ok(refs.every(s => s.startsWith('/assets/') && fs.existsSync(path.join(dist, s))))
    assert.ok(asset.content.includes('id="root"') && !/localhost|127\.0\.0\.1/.test(asset.content.toString()))
  }
  const { offset, section, length, sha256 } = asset
  return { route, offset, section, length, sha256, validation: html ? 'normalized HTML, root and exact local asset URLs' : 'byte-identical' }
})
assert.equal(files.length, encoded.length)
const report = { sha256: hash(exe), bytes: exe.length, features, tauri, frontendDist: cfg.build.frontendDist, resources }
fs.mkdirSync(path.join(root, '_qa25/logs'), { recursive: true })
fs.writeFileSync(path.join(root, '_qa25/logs/embedding.json'), JSON.stringify(report, null, 2))
console.log('PASS', resources.length, 'assets verified in the EXE, SHA-256', report.sha256)
