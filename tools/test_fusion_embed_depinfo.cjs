const { test } = require('node:test')
const assert = require('node:assert/strict')
const fs = require('node:fs')
const os = require('node:os')
const path = require('node:path')
const { dependencyTokens, generatedAssetPaths, resolveGeneratedAssets } = require('./fusion_embed_depinfo.cjs')

const assetA = 'a'.repeat(64) + '.woff2'
const assetB = 'b'.repeat(64) + '.js'
const ciRoot = String.raw`D:\a\FlowMix\FlowMix`
const ciTarget = ciRoot + String.raw`\src-tauri\target\release`
const ciAssets = ciTarget + String.raw`\build\flowmix\8c221b9bf052e92f\out\tauri-codegen-assets`
const winJoin = (base, name) => base + '\\' + name
const escapeSpace = value => value.replace(/ /g, '\\ ')

test('GitHub Actions dependency ordering: source and dist precede generated Tauri assets', () => {
  const ordinary = [
    ciRoot + String.raw`\local-control\src\guard.rs`,
    ciRoot + String.raw`\dist\assets\index-CmeLB4At.js`,
    ciRoot + String.raw`\src-tauri\binaries\flowmixctl-x86_64-pc-windows-msvc.exe`
  ]
  const generated = [winJoin(ciAssets, assetA), winJoin(ciAssets, assetB)]
  const dep = winJoin(ciTarget, 'flowmix.exe') + ': ' + [...ordinary, ...generated].join(' ') + '\r\n'
  assert.deepEqual(dependencyTokens(dep), [...ordinary, ...generated])
  assert.deepEqual(generatedAssetPaths(dep), generated)
  const reordered = winJoin(ciTarget, 'flowmix.exe') + ': ' + [...generated, ...ordinary].join(' ')
  assert.deepEqual(generatedAssetPaths(reordered), generated)
})

test('Windows drive letters, escaped spaces, continuations and later Make rules', () => {
  const root = String.raw`D:\FlowMix\QA workspace\a folder`
  const out = root + String.raw`\target\release\build\flowmix\hash\out\tauri-codegen-assets`
  const generated = [winJoin(out, assetA), winJoin(out, assetB)]
  const other = root + String.raw`\src\foo.rs`
  const dep = escapeSpace(root + String.raw`\target\release\flowmix.exe`) + ': ' +
    escapeSpace(other) + ' \\\r\n  ' + generated.map(escapeSpace).join(' ') + '\r\n' +
    escapeSpace(other) + ':\r\n'
  assert.deepEqual(dependencyTokens(dep), [other, ...generated])
  assert.deepEqual(generatedAssetPaths(dep), generated)
})

test('malformed, missing and duplicated generated dependencies fail closed', () => {
  assert.throws(() => dependencyTokens('not a dep rule'), /malformed/)
  assert.throws(() => generatedAssetPaths(winJoin(ciTarget, 'flowmix.exe') + ': ' + ciRoot), /no generated/)
  assert.throws(() => generatedAssetPaths('flowmix.exe: ' + winJoin(ciAssets, 'bad.exe')), /invalid generated/)
  const f = winJoin(ciAssets, assetA)
  assert.throws(() => generatedAssetPaths('flowmix.exe: ' + f + ' ' + f), /duplicate/)
})

test('resolved generated paths are confined to exactly one asset directory in target/build', t => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'flowmix-embed-depinfo-'))
  t.after(() => {
    const resolved = fs.realpathSync(tmp)
    assert.equal(path.dirname(resolved), fs.realpathSync(os.tmpdir()))
    assert.ok(path.basename(resolved).startsWith('flowmix-embed-depinfo-'))
    fs.rmSync(resolved, { recursive: true, force: true })
  })
  const target = path.join(tmp, 'target with spaces')
  function makeAsset(base, branch, name) {
    const dir = path.join(base, 'build', branch, 'out', 'tauri-codegen-assets')
    fs.mkdirSync(dir, { recursive: true })
    const file = path.join(dir, name)
    fs.writeFileSync(file, 'fixture-only')
    return file
  }
  const one = makeAsset(target, 'flowmix-a', assetA)
  const two = makeAsset(target, 'flowmix-a', assetB)
  const diff = makeAsset(target, 'flowmix-b', assetB)
  const outside = makeAsset(path.join(tmp, 'foreign'), 'flowmix-a', assetA)
  const dep = (...files) => escapeSpace(path.join(target, 'flowmix.exe')) + ': ' + files.map(escapeSpace).join(' ')
  assert.deepEqual(resolveGeneratedAssets(dep(one, two), target), [fs.realpathSync(one), fs.realpathSync(two)])
  assert.throws(() => resolveGeneratedAssets(dep(one, diff), target), /ambiguous/)
  assert.throws(() => resolveGeneratedAssets(dep(outside), target), /escapes/)
  assert.throws(() => resolveGeneratedAssets(dep(path.relative(target, one)), target), /not absolute/)
})
