// Actual UI handlers with fake IPC; no audio or Windows device operations.
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const ts = require("typescript");
const source = fs.readFileSync(path.join(__dirname, "../src/App.tsx"), "utf8");
const master = source.slice(source.indexOf("  const applyMasterVolumeDirect"), source.indexOf("  const handleToggleOutputPair"));
const undoStart = source.indexOf("  const handleUndo = useCallback");
const undo = source.slice(undoStart, source.indexOf("  useEffect(() => {", undoStart));
function fixture(id, volume = 0.9, muted = false) {
  return { default_output_id: id, master_volume: volume, master_muted: muted };
}
function harness(initial) {
  let state = initial;
  const stack = { current: [] }, commands = [], notices = [], signatures = [];
  const eqOutput = { current: { id: initial?.default_output_id ?? null } };
  const ctx = {
    snapshot: initial,
    recordUndo: (sig, entry) => { stack.current.push(entry); signatures.push(sig); },
    setSnapshot: next => { state = typeof next === "function" ? next(state) : next; },
    invoke: (cmd, args) => {
      commands.push({ cmd, args: args && { ...args } });
      // Keep native replies pending; we only verify which write would be made.
      return new Promise(() => {});
    },
    setErrorMsg: () => { throw Error("unexpected failure"); },
    setNoticeMsg: text => notices.push(text),
    useCallback: fn => fn,
    undoStackRef: stack, setUndoDepth: () => {},
    lastUndoBurstRef: { current: null }, eqOutput,
    latestConfigRef: { current: { language: "en" } }, normalizeLang: value => value,
    applyAppVolumeDirect: () => {}, applyAppMuteDirect: () => {}, applyAppBalanceDirect: () => {},
    module: { exports: {} },
  };
  const body = master + undo + "\nmodule.exports={handleMasterVolume,handleMasterMute,handleUndo,setVisible:(next)=>{snapshot=next;}};";
  const code = ts.transpileModule(body, { compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2020 } }).outputText;
  vm.runInNewContext(code, ctx);
  const api = ctx.module.exports;
  return { ...api, stack, commands, notices, signatures, state: () => state,
    changeOutput: next => { state=next; eqOutput.current.id=next?.default_output_id ?? null; api.setVisible(next); },
    newerCaptureBeforeRender: next => { state=next; eqOutput.current.id=next?.default_output_id ?? null; }
  };
}

test("undo master volume skips other output; no accidental high headphone volume", () => {
  const h = harness(fixture("speakers", 1));
  h.handleMasterVolume(0.2);
  assert.deepEqual(h.commands[0], {cmd:"set_device_volume",args:{deviceId:"speakers",flow:"render",volume:0.2}});
  h.changeOutput(fixture("headphones", 0.05));
  h.handleUndo();
  assert.equal(h.commands.length, 1);
  assert.equal(h.state().master_volume, 0.05);
  assert.equal(h.notices.length, 1);
  assert.equal(h.stack.current.length, 0);
});

test("master undo on same output always passes exact device id to native", () => {
  const h = harness(fixture("speakers", 0.7));
  h.handleMasterVolume(0.3);
  h.handleUndo();
  assert.deepEqual(h.commands[1], {cmd:"set_device_volume",args:{deviceId:"speakers",flow:"render",volume:0.7}});
  const m = harness(fixture("speakers", 0.7, false));
  m.handleMasterMute(true);
  m.handleUndo();
  assert.deepEqual(m.commands[1], {cmd:"set_device_mute",args:{deviceId:"speakers",flow:"render",muted:false}});
});

test("mute undo and volume undo refuse unknown or changed output", () => {
  const h = harness(fixture("A", 0.5, true));
  h.handleMasterMute(false);
  h.changeOutput(fixture("B", 0.1, true));
  h.handleUndo();
  assert.equal(h.commands.length, 1);
  const n = harness(fixture("A", 0.8));
  n.handleMasterVolume(0.1);
  n.changeOutput(fixture(null));
  n.handleUndo();
  assert.equal(n.commands.length, 1);
  assert.equal(n.notices.length, 1);
});

test("optimistic master write cannot overwrite another output after a newer capture", () => {
  const h = harness(fixture("A", 0.8)); // rendered A
  h.newerCaptureBeforeRender(fixture("B", 0.05)); // native now B
  h.handleMasterVolume(0.3);
  assert.equal(h.state().default_output_id, "B");
  assert.equal(h.state().master_volume, 0.05);
  assert.equal(h.commands[0].args.deviceId, "A"); // exact rendered endpoint, not new default
  h.handleUndo();
  assert.equal(h.commands.length, 1);
});

test("volume undo coalescing is keyed to the exact output; unknown output does not write", () => {
  const h = harness(fixture("A"));
  h.handleMasterVolume(0.1);
  h.changeOutput(fixture("B"));
  h.handleMasterVolume(0.2);
  assert.notEqual(h.signatures[0], h.signatures[1]);
  const n = harness(fixture(null));
  n.handleMasterVolume(0.5);
  n.handleMasterMute(true);
  assert.equal(n.commands.length, 0);
  assert.equal(n.stack.current.length, 0);
});
