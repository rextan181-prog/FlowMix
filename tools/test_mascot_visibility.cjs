// Hermetic policy test: no app launch, Tauri IPC, DOM, clock, or audio engine.
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const ts = require("typescript");
const source = fs.readFileSync(path.join(__dirname, "..", "src", "lib", "mascotVisibilityPolicy.ts"), "utf8");
const mod = { exports: {} };
vm.runInNewContext(ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2020 },
}).outputText, { exports: mod.exports, module: mod });
const { resolveMascotMode, acceptNativeMascotState } = mod.exports;

const native = (sequence, visible, minimized) => ({ sequence, visible, minimized });
const active = {
  enabled: true, mainWindow: true, pageVisible: true, reducedMotion: false,
  slotVisible: true, nativeWindow: native(1, true, false),
};

test("only affirmative visibility and no reduced-motion preference permit animation", () => {
  const values = [true, false, null];
  const windows = [null, native(1, true, false), native(1, true, true),
    native(1, false, false), native(1, false, true)];
  let cases = 0;
  let animated = 0;
  for (const enabled of values)
    for (const mainWindow of [true, false])
      for (const pageVisible of values)
        for (const reducedMotion of values)
          for (const slotVisible of values)
            for (const nativeWindow of windows) {
              const input = {
                enabled, mainWindow, pageVisible, reducedMotion, slotVisible, nativeWindow,
              };
              const shouldHide = [
                enabled !== true, mainWindow === false, pageVisible === false,
                slotVisible === false, nativeWindow?.visible === false,
                nativeWindow?.minimized === true,
              ].some(Boolean);
              const mayAnimate = enabled === true && mainWindow === true &&
                pageVisible === true && reducedMotion === false && slotVisible === true &&
                nativeWindow !== null && nativeWindow.visible && !nativeWindow.minimized;
              const mode = resolveMascotMode(input);
              assert.equal(mode, shouldHide ? "hidden" : mayAnimate ? "animated" : "static",
                JSON.stringify(input));
              cases++;
              if (mode === "animated") animated++;
            }
  assert.equal(cases, 810);
  assert.equal(animated, 1);
});

test("hidden, minimized, tray, page-hidden, reduced motion and disabled each stop separately", () => {
  for (const [change, expected] of [
    [{ nativeWindow: native(2, false, false) }, "hidden"],
    [{ nativeWindow: native(2, true, true) }, "hidden"],
    [{ nativeWindow: native(2, false, true) }, "hidden"],
    [{ pageVisible: false }, "hidden"],
    [{ reducedMotion: true }, "static"],
    [{ enabled: false }, "hidden"],
    [{ mainWindow: false }, "hidden"],
    [{ slotVisible: false }, "hidden"],
    [{ nativeWindow: null }, "static"],
    [{ pageVisible: null }, "static"],
    [{ reducedMotion: null }, "static"],
    [{ slotVisible: null }, "static"],
  ]) {
    assert.equal(resolveMascotMode({ ...active, ...change }), expected);
  }
  assert.equal(resolveMascotMode(active), "animated");
});

test("a late startup response cannot revive an already-hidden window", () => {
  let state = acceptNativeMascotState(null, native(4, false, false));
  const hidden = state;
  state = acceptNativeMascotState(state, native(3, true, false));
  assert.equal(state, hidden);
  assert.equal(resolveMascotMode({ ...active, nativeWindow: state }), "hidden");
  state = acceptNativeMascotState(state, native(5, true, false));
  assert.equal(resolveMascotMode({ ...active, nativeWindow: state }), "animated");
});

test("out of order or conflicting duplicate sequence cannot resume animation", () => {
  const minimized = acceptNativeMascotState(null, native(7, true, true));
  for (const sequence of [0, 6, 7]) {
    const next = acceptNativeMascotState(minimized, native(sequence, true, false));
    assert.equal(next, minimized);
    assert.equal(resolveMascotMode({ ...active, nativeWindow: next }), "hidden");
  }
  const restored = acceptNativeMascotState(minimized, native(8, true, false));
  assert.equal(resolveMascotMode({ ...active, nativeWindow: restored }), "animated");
  // A restore doesn't override independent page and preference gates.
  assert.equal(resolveMascotMode({ ...active, pageVisible: false, nativeWindow: restored }), "hidden");
  assert.equal(resolveMascotMode({ ...active, reducedMotion: true, nativeWindow: restored }), "static");
});

test("malformed native snapshots never establish or replace confirmed state", () => {
  const confirmed = acceptNativeMascotState(null, native(2, false, false));
  for (const invalid of [
    null, undefined, {}, [], "visible", native(-1, true, false),
    native(1.5, true, false), native(Infinity, true, false),
    native(Number.MAX_SAFE_INTEGER + 1, true, false),
    native("3", true, false), native(3, "true", false), native(3, true, null),
  ]) {
    assert.equal(acceptNativeMascotState(null, invalid), null);
    assert.equal(acceptNativeMascotState(confirmed, invalid), confirmed);
  }
  assert.equal(resolveMascotMode({ ...active, nativeWindow: null }), "static");
});

test("the reducer copies accepted data, does not mutate prior state, and permits sequence zero", () => {
  const payload = native(0, true, false);
  const first = acceptNativeMascotState(null, payload);
  assert.notEqual(first, payload);
  assert.equal(first.sequence, 0);
  payload.visible = false;
  assert.equal(first.visible, true);
  const hidden = acceptNativeMascotState(first, native(1, false, false));
  assert.equal(first.visible, true);
  assert.equal(hidden.visible, false);
});
