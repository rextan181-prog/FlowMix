// Pure startup readiness scheduling: no Tauri IPC or real webview.
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const ts = require("typescript");
const source = fs.readFileSync(path.join(__dirname, "..", "src", "lib", "webviewStartup.ts"), "utf8");
const mod = { exports: {} };
vm.runInNewContext(ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2020 },
}).outputText, { exports: mod.exports, module: mod });
const { afterPaintOpportunity, createMixerDataReporter } = mod.exports;

function clock() {
  let next = 0;
  const callbacks = new Map();
  return {
    requestAnimationFrame(fn) { const id = ++next; callbacks.set(id, fn); return id; },
    cancelAnimationFrame(id) { callbacks.delete(id); },
    frame() {
      const current = [...callbacks];
      callbacks.clear();
      current.forEach(([, fn]) => fn(0));
    },
  };
}

test("reports only after two frame opportunities, exactly once", () => {
  const c = clock();
  let calls = 0;
  afterPaintOpportunity(() => calls++, c);
  assert.equal(calls, 0);
  c.frame();
  assert.equal(calls, 0);
  c.frame();
  c.frame();
  assert.equal(calls, 1);
});

test("cancel before either frame suppresses stale readiness", () => {
  for (const frames of [0, 1]) {
    const c = clock();
    let calls = 0;
    const stop = afterPaintOpportunity(() => calls++, c);
    if (frames) c.frame();
    stop();
    c.frame();
    c.frame();
    assert.equal(calls, 0);
  }
});

test("strict mode cleanup then a new mount emits only the replacement signal", () => {
  const c = clock();
  let calls = 0;
  const stop = afterPaintOpportunity(() => calls++, c);
  stop();
  afterPaintOpportunity(() => calls++, c);
  c.frame();
  c.frame();
  assert.equal(calls, 1);
});

test("mixer data reports only after both values are present, independent of shell paint", () => {
  for (const configFirst of [true, false]) {
    const c = clock();
    let shell = 0;
    let mixer = 0;
    afterPaintOpportunity(() => shell++, c);
    const report = createMixerDataReporter(() => mixer++);
    report(false, false);
    report(configFirst, !configFirst);
    assert.equal(mixer, 0);
    report(true, true);
    assert.equal(mixer, 1);
    assert.equal(shell, 0);
    report(false, true);
    report(true, true);
    assert.equal(mixer, 1);
    c.frame();
    c.frame();
    assert.equal(shell, 1);
  }
});
