// Cargo writes Make-style dep-info. A Windows drive colon is not a rule separator,
// and a backslash before whitespace escapes that whitespace, not a path separator.
const fs = require('node:fs')
const path = require('node:path')
const assert = require('node:assert/strict')
const assetName = /^[a-f0-9]{64}\.\w+$/

function dependencyTokens(text) {
  const firstRule = text.replace(/\\\r?\n/g, ' ').split(/\r?\n/)[0]
  const separator = /:[ \t]/.exec(firstRule)
  assert.ok(separator && separator.index > 0, 'malformed Cargo dep-info rule')
  const body = firstRule.slice(separator.index + 1)
  const result = []
  let current = ''
  for (let i = 0; i < body.length; i++) {
    const ch = body[i]
    if (ch === '\\' && (body[i + 1] === ' ' || body[i + 1] === '\t')) {
      current += body[++i]
    } else if (ch === ' ' || ch === '\t') {
      if (current) result.push(current)
      current = ''
    } else {
      current += ch
    }
  }
  if (current) result.push(current)
  return result
}

function generatedAssetPaths(text) {
  const result = []
  for (const token of dependencyTokens(text)) {
    const parts = token.split(/[\\/]/)
    if (!parts.includes('tauri-codegen-assets')) continue
    assert.ok(parts.at(-2) === 'tauri-codegen-assets' && assetName.test(parts.at(-1)),
      'invalid generated Tauri asset dependency: ' + token)
    result.push(token)
  }
  assert.ok(result.length, 'no generated Tauri assets in dep-info')
  assert.equal(new Set(result).size, result.length, 'duplicate generated Tauri asset dependency')
  return result
}

function resolveGeneratedAssets(text, target) {
  const root = fs.realpathSync(target)
  const result = generatedAssetPaths(text).map(token => {
    assert.ok(path.isAbsolute(token), 'generated Tauri asset dependency is not absolute')
    const file = fs.realpathSync(token)
    const rel = path.relative(root, file)
    const parts = rel.split(path.sep)
    assert.ok(!path.isAbsolute(rel) && parts[0] === 'build' &&
      parts.at(-2) === 'tauri-codegen-assets' && assetName.test(parts.at(-1)),
    'generated Tauri asset dependency escapes the exact Cargo target')
    assert.ok(fs.statSync(file).isFile(), 'generated Tauri asset is not a file')
    return file
  })
  assert.equal(new Set(result).size, result.length, 'duplicate resolved generated Tauri asset')
  assert.equal(new Set(result.map(file => path.dirname(file))).size, 1, 'ambiguous generated Tauri asset directories')
  return result
}

module.exports = { dependencyTokens, generatedAssetPaths, resolveGeneratedAssets }
