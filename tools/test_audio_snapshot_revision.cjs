// Hermetic actual component setters; no app, Windows audio or build.
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const ts = require("typescript");
const root = path.join(__dirname, "..");
const read = p => fs.readFileSync(path.join(root, p), "utf8");
function load(src, context = {}) {
  const mod = { exports: {} };
  const out = ts.transpileModule(src, { compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2020 } }).outputText;
  vm.runInNewContext(out, { module: mod, exports: mod.exports, ...context });
  return mod.exports;
}
const { AudioSnapshotRevisionGate } = load(read("src/lib/audioSnapshotRevision.ts"));
const fixture = (revision, name, volume = 0.4) => ({
  runtime_audio_revision: revision, default_output_id: name,
  active_profile_id: "profile-" + name, default_input_muted: name === "B",
  master_volume: volume, groups: []
});

test("capture gate rejects delayed replies, delayed events, duplicates and invalid revisions", () => {
  const gate = new AudioSnapshotRevisionGate();
  assert(gate.accept(undefined)); // unsupported old backend before seeing revision
  assert(gate.accept("10"));
  assert(gate.accept("12"));
  assert(!gate.accept("11"));
  assert(!gate.accept("12"));
  for (const bad of [undefined, null, 13, "-1", "013", "1.5", "1e2", "18446744073709551616"]) assert(!gate.accept(bad));
  assert(gate.accept("18446744073709551614"));
  assert(gate.accept("18446744073709551615"));
  assert(!gate.accept("13"));
  assert(new AudioSnapshotRevisionGate().accept("1")); // fresh process+webview lifetime
});

function mainHarness() {
  const app = read("src/App.tsx");
  const source = app.slice(app.indexOf("  const setSnapshot = useCallback"), app.indexOf("  const defaultOutputId"));
  const eqOutput = { current: { id: null } };
  const prevMicMutedRef = { current: null };
  const lastRouteSnapshotProfile = { current: null };
  const advances = [], routeRefreshes = [];
  let state = null;
  const { setSnapshot } = load(source + "\nmodule.exports={setSnapshot};", {
    useCallback: f => f,
    audioSnapshotRevision: { current: new AudioSnapshotRevisionGate() },
    prevMicMutedRef, eqOutput, lastRouteSnapshotProfile,
    latestEqStatus: { current: null },
    advanceEqTarget: (target, id) => { advances.push(id); return target.id === id ? target : { id }; },
    refreshRouteStatus: () => routeRefreshes.push(lastRouteSnapshotProfile.current),
    setRawSnapshot: next => { state = typeof next === "function" ? next(state) : next; }
  });
  return { setSnapshot, advances, routeRefreshes, prevMicMutedRef, get state() { return state; } };
}

test("actual Main setter orders all direct replies and events by MTA capture, before EQ or route side effects", async () => {
  const h = mainHarness();
  let resolveA;
  const pendingA = new Promise(resolve => { resolveA = resolve; }).then(h.setSnapshot);
  h.setSnapshot(fixture("12", "B", 0.2));  // B event
  resolveA(fixture("11", "A", 0.8));       // older A direct reply arrives afterward
  await pendingA;
  assert.equal(h.state.default_output_id, "B");
  assert.equal(h.state.master_volume, 0.2);
  assert.equal(h.prevMicMutedRef.current, true);
  assert.deepEqual(h.advances, ["B"]);
  assert.deepEqual(h.routeRefreshes, ["profile-B"]);

  h.setSnapshot(fixture("10", "C")); // delayed event from before B
  assert.deepEqual(h.advances, ["B"]);
  h.setSnapshot(fixture("13", "A")); // actual later A despite earlier issue time
  assert.equal(h.state.default_output_id, "A");
  assert.deepEqual(h.advances, ["B", "A"]);
});

test("actual Main setter drops older startup snapshot and equal-revision duplicate after an optimistic edit", () => {
  const h = mainHarness();
  h.setSnapshot(fixture("3", "B", 0.2));
  h.setSnapshot(fixture("1", "A", 0.8)); // slow startup result
  assert.equal(h.prevMicMutedRef.current, true);
  h.setSnapshot(prev => ({ ...prev, master_volume: 0.6 }));
  h.setSnapshot(fixture("3", "B", 0.2)); // duplicate same native capture
  assert.equal(h.state.master_volume, 0.6);
  assert.deepEqual(h.advances, ["B"]);
  h.setSnapshot(fixture("4", "B", 0.5)); // later authoritative capture
  assert.equal(h.state.master_volume, 0.5);
});

for (const name of ["MiniHud", "TrayFlyout"]) {
  test("actual " + name + " setter likewise preserves current revision and drops duplicate", () => {
    const source = read("src/components/" + name + ".tsx");
    const setter = source.slice(source.indexOf("  const setSnapshot = useCallback"), source.indexOf("  const [config, setConfig]"));
    let state = null;
    const {setSnapshot} = load(setter + "\nmodule.exports={setSnapshot};", {
      useCallback: f => f,
      audioSnapshotRevision: { current: new AudioSnapshotRevisionGate() },
      setRawSnapshot: next => { state = typeof next === "function" ? next(state) : next; }
    });
    setSnapshot(fixture("11", "B", 0.2));
    setSnapshot(fixture("10", "A", 0.8));
    assert.equal(state.default_output_id, "B");
    setSnapshot(old => ({ ...old, master_muted: true }));
    setSnapshot(fixture("11", "B", 0.2));
    assert.equal(state.master_muted, true);
    setSnapshot(fixture("12", "B", 0.2));
    assert.equal(state.runtime_audio_revision, "12");
    assert.doesNotMatch(source, /listen<boolean>\("audio:\/\/mic-mute"/);
  });
}

test("legacy mic event remains cue-only; snapshot ordering covers mic state", () => {
  const app = read("src/App.tsx");
  const block = app.slice(app.indexOf("    const unlistenMic ="), app.indexOf("    return () => {", app.indexOf("    const unlistenMic =")));
  assert.match(block, /playMicCue\(e\.payload\)/);
  assert.doesNotMatch(block, /setSnapshot\(/);
});
