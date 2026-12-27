// Pure frontend EQ identity, revision and readback regression checks; no UI, Tauri IPC or audio.
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const ts = require("typescript");
const root = path.join(__dirname, "..");
const code = ts.transpileModule(fs.readFileSync(path.join(root, "src", "lib", "outputEq.ts"), "utf8"), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2020 },
}).outputText;
const mod = { exports: {} };
vm.runInNewContext(code, { exports: mod.exports, module: mod,
  require: (name) => {
    if (name === "react" || name === "@tauri-apps/api/core" || name === "@tauri-apps/api/event") return {};
    throw new Error("Unexpected import " + name);
  },
});
const { canonicalRenderId, endpointValue, outputEqStatusIsNewer, selectedApoStatus, mergeOutputEqConfig, canDisableOrphanCorrection, offlineEqBypass, independentEqBadge } = mod.exports;
const A = "{0.0.0.00000000}.{12345678-9abc-def0-1234-56789abcdef0}";
const B = "{0.0.0.00000000}.{aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee}";
function status(extra = {}) {
  return { revision: 5, scope: "per_output", profile_id: "p", enabled: true, installed: true, writable: true,
    error: null, file_verified: true, outputs: {}, ...extra };
}
function row(id, extras = {}) {
  return { device_id: id, available: true, apo_attached: true, manual_enabled: true, correction_saved: true,
    correction_enabled: true, before: false, manual_written: true, correction_written: true, preamp_db: -2,
    pending: false, error: null, ...extras };
}
test("canonical render ID only; no bare/name/capture or trimmed aliases", () => {
  assert.equal(canonicalRenderId(A.toUpperCase()), A);
  for (const bad of [null, "", "Headphones", A.slice(19), A.replace("{0.0.0", "{0.0.1"), " " + A, A + " "]) {
    assert.equal(canonicalRenderId(bad), null);
  }
  assert.equal(endpointValue({ [A.toUpperCase()]: "A", [B]: "B" }, A), "A");
  assert.equal(endpointValue({ [A]: 1, [A.toUpperCase()]: 2 }, A), undefined);
});
test("reject old revision and same-revision change of context", () => {
  const prior = status();
  assert.equal(outputEqStatusIsNewer(prior, status({ revision: 4 })), false);
  assert.equal(outputEqStatusIsNewer(prior, status({ profile_id: "other" })), false);
  assert.equal(outputEqStatusIsNewer(prior, status({ scope: "legacy_global" })), false);
  assert.equal(outputEqStatusIsNewer(prior, status({ enabled: false })), false);
  assert.equal(outputEqStatusIsNewer(prior, status({ file_verified: false })), true);
  assert.equal(outputEqStatusIsNewer(prior, status({ revision: 6, profile_id: "other" })), true);
});
test("per-target receipt cannot fall back to another output; offline/unverified is not written", () => {
  assert.equal(selectedApoStatus(status({ outputs: { [B]: row(B) } }), A).correction_written, false);
  assert.equal(selectedApoStatus(status({ outputs: { [A]: row(B) } }), A).correction_written, false);
  assert.equal(selectedApoStatus(status({ outputs: { [A]: row(A, { available: false }) } }), A).correction_written, false);
  assert.equal(selectedApoStatus(status({ outputs: { [A]: row(A, { apo_attached: null }) } }), A).correction_written, false);
  assert.equal(selectedApoStatus(status({ file_verified: false, outputs: { [A]: row(A) } }), A).correction_written, false);
  const selected = selectedApoStatus(status({ outputs: { [A]: row(A), [B]: row(B, { preamp_db: -10 }) } }), A);
  assert.equal(selected.output_id, A);
  assert.equal(selected.preamp_db, -2);
  assert.equal(selected.correction_written, true);
});
test("only an exact retained orphan correction can be explicitly deactivated; offline is allowed", () => {
  const cfg = { eq_scope: "per_output", active_profile_id: "p", output_eq_corrections: [A], headphone_eq: {} };
  const missing = row(A, { available: false, apo_attached: null, correction_saved: false,
    correction_enabled: true, correction_written: false, pending: true, error: "correction_not_found" });
  const exact = status({ outputs: { [A]: missing } });
  assert.equal(canDisableOrphanCorrection(cfg, exact, A), true);
  assert.equal(canDisableOrphanCorrection(cfg, status({ outputs: { [A]: {
    ...missing, available: true, apo_attached: false, error: "ambiguous_output_correction" } } }), A), true);
  assert.equal(canDisableOrphanCorrection(cfg, exact, B), false);
  assert.equal(canDisableOrphanCorrection(cfg, exact, "headphones"), false);
  assert.equal(canDisableOrphanCorrection({ ...cfg, output_eq_corrections: [B] }, exact, A), false);
  assert.equal(canDisableOrphanCorrection({ ...cfg, eq_scope: "legacy_global" }, exact, A), false);
  assert.equal(canDisableOrphanCorrection({ ...cfg, active_profile_id: "other" }, exact, A), false);
  assert.equal(canDisableOrphanCorrection({ ...cfg, headphone_eq: { [A]: { enabled: true } } }, exact, A), false);
  for (const patch of [
    { device_id: B }, { correction_enabled: false }, { correction_saved: true },
    { error: "eq_output_attachment_unconfirmed" }, { error: "file_write_failed" }, { error: null },
  ]) assert.equal(canDisableOrphanCorrection(cfg, status({ outputs: { [A]: { ...missing, ...patch } } }), A), false);
  assert.equal(canDisableOrphanCorrection(cfg, status({ scope: "legacy_global", outputs: { [A]: missing } }), A), false);
});
test("merge an EQ response only into EQ fields, retaining profile routes, volume and other current settings", () => {
  const base = { language: "ru", eq_scope: "legacy_global", profiles: [{ id: "p", master_volume: 0.3,
    app_output_routes: [{ app_key: "test", output_device_id: B }], eq_apo_preset: "legacy", output_eq: {} }] };
  const reply = { language: "en", eq_scope: "per_output", eq_apo_enabled: true, output_eq_corrections: [A],
    profiles: [{ id: "p", master_volume: 0.9, app_output_routes: [], eq_apo_preset: null,
      output_eq: { [A]: { enabled: true, bands: [], auto_preamp: true } } }] };
  const merged = mergeOutputEqConfig(base, reply);
  assert.equal(merged.language, "ru");
  assert.equal(merged.profiles[0].master_volume, 0.3);
  assert.equal(merged.profiles[0].app_output_routes[0].output_device_id, B);
  assert.equal(merged.profiles[0].eq_apo_preset, "legacy");
  assert.equal(merged.eq_scope, "per_output");
  assert.equal(merged.profiles[0].output_eq[A].enabled, true);
});
test("offline disable can only bypass existing exact-device settings, never alter bands or other profiles", () => {
  const saved = { enabled: true, bands: [{ kind: "PK", freq_hz: 1234, gain_db: 5, q: 1, enabled: true }], auto_preamp: false };
  const config = { eq_scope: "per_output", eq_apo_enabled: true, active_profile_id: "p", profiles: [{ id: "p", output_eq: { [A]: saved } }],
    headphone_eq: { [A]: { enabled: true } }, output_eq_corrections: [A] };
  const offline = row(A, { available: false, apo_attached: null, pending: true });
  const result = offlineEqBypass(config, status({ outputs: { [A]: offline } }), A);
  assert.equal(result.manual.enabled, false);
  assert.equal(result.manual.bands, saved.bands);
  assert.equal(result.manual.auto_preamp, false);
  assert.equal(result.correction, true);
  assert.equal(saved.enabled, true);
  const blocked = [status({ outputs: { [A]: row(A) } }), status({ profile_id: "wrong", outputs: { [A]: offline } }),
    status({ outputs: { [A]: row(B, { available: false }) } }), status({ outputs: { [B]: offline } }),
    status({ enabled: false, outputs: { [A]: offline } }), status({ error: "conflict", outputs: { [A]: offline } })];
  for (const candidate of blocked) {
    const result = offlineEqBypass(config, candidate, A);
    assert.equal(result.manual, null); assert.equal(result.correction, false);
  }
  const correctionOnly = offlineEqBypass({ ...config, profiles: [{ id: "p", output_eq: {} }] }, status({ outputs: { [A]: offline } }), A);
  assert.equal(correctionOnly.manual, null); assert.equal(correctionOnly.correction, true);
  const manualOnly = offlineEqBypass({ ...config, output_eq_corrections: [] }, status({ outputs: { [A]: offline } }), A);
  assert.equal(manualOnly.manual.enabled, false); assert.equal(manualOnly.correction, false);
});

test("independent EQ badge distinguishes attached written filters from offline, empty and partial plans", () => {
  const offline = row(A, { available: false, apo_attached: null, pending: true });
  assert.equal(independentEqBadge(status({ outputs: { [A]: offline } })), "unattached");
  assert.equal(independentEqBadge(status({ outputs: { [A]: row(A, { apo_attached: false }) } })), "unattached");
  assert.equal(independentEqBadge(status()), "empty");
  assert.equal(independentEqBadge(status({ outputs: { [A]: row(A, { manual_written: false, correction_written: false }) } })), "empty");
  assert.equal(independentEqBadge(status({ outputs: { [A]: row(A), [B]: row(B, { available: false }) } })), "partial");
  assert.equal(independentEqBadge(status({ outputs: { [A]: row(A) } })), "verified");
  assert.equal(independentEqBadge(status({ file_verified: false, outputs: { [A]: row(A) } })), "setup");
  assert.equal(independentEqBadge(status({ error: "restore pending", outputs: { [A]: row(A) } })), "setup");
  assert.notEqual(independentEqBadge(status({ outputs: { [A]: row(B) } })), "verified");
});

test("two same-name render endpoints with the same short ID always have different labels", () => {
  const { eqOutputIdentityHint: hint } = mod.exports;
  const C = A.replace("12345678-", "12345679-");
  assert.notEqual(A, C);
  assert.equal(A.slice(-9), C.slice(-9));
  assert.equal(hint(A, [A]), "");
  assert.equal(hint(A, [A, B]), A.slice(-9, -1));
  assert.equal(hint(A, [A, C, B]), A.slice(-37, -1));
  assert.equal(hint(C, [B, C, A]), C.slice(-37, -1));
  assert.equal(hint(A, [C, A]), hint(A, [A, C]));
  assert.equal(hint("Not an endpoint", [A]), "");
});

test("persistent reasons win over pending, and a prepared file is not proof on a different device", () => {
  const check = (statusPatch, rowPatch, live = true) => mod.exports.eqTargetReadiness(
    status({ outputs: { [A]: row(A, { pending: true, ...rowPatch }), [B]: row(B) }, ...statusPatch }), A, live);
  assert.equal(check({installed:false, writable:false, file_verified:false}, {}), "missing");
  assert.equal(check({writable:false, error:"readonly"}, {}), "readonly");
  assert.equal(check({error:"restore required"}, {}), "error");
  assert.equal(check({}, {error:"correction_not_found"}), "error");
  assert.equal(check({}, {apo_attached:false, error:"eq_output_attachment_unconfirmed"}), "attachment");
  assert.equal(check({}, {apo_attached:null}), "attachment");
  assert.equal(check({}, {available:false}), "offline");
  assert.equal(check({}, {}, false), "offline");
  assert.equal(check({enabled:false}, {}), "off");
  assert.equal(check({file_verified:false}, {}), "unverified");
  assert.equal(check({}, {}), "pending");
  assert.equal(check({}, {device_id:B}), "pending");
  assert.equal(check({}, {pending:false}), "written");
  assert.equal(check({}, {manual_written:false,correction_written:false,pending:false}), "empty");
  assert.equal(mod.exports.eqTargetReadiness(null, A, true), "checking");
  assert.equal(mod.exports.eqTargetReadiness(status(), null, true), "choose");
});

test("render actual output EQ selector/status for same-name simultaneous A/B; show only target reason", () => {
  const React = require("react");
  const { renderToStaticMarkup } = require("react-dom/server");
  const jsx = ts.transpileModule(fs.readFileSync(path.join(root, "src/components/OutputEqWorkspace.tsx"), "utf8"), {
    fileName: "OutputEqWorkspace.tsx",
    compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX, target: ts.ScriptTarget.ES2020 },
  }).outputText;
  const component = { exports: {} };
  const imports = { react: React, "react/jsx-runtime": require("react/jsx-runtime"), "../lib/outputEq": mod.exports,
    "../lib/i18n": { tr: (_language, en) => en, t: (_language, key) => key, getDeviceDisplayName: (d) => d.name },
    "./ParametricEqPanel": { ParametricEqPanel: () => null }, "./HeadphoneCorrectionPanel": {} };
  vm.runInNewContext(jsx, { exports: component.exports, module: component, require: (id) => {
    if (!(id in imports)) throw Error("Unexpected import: " + id);
    return imports[id];
  } });
  const C = A.replace("12345678-", "12345679-");
  const config = { eq_scope: "per_output", active_profile_id:"p", eq_apo_enabled:true,
    profiles: [{id:"p",name:"Demo",output_eq:{}}], output_eq_corrections:[], headphone_eq:{} };
  const props = { language:"en", config, activeProfileId:"p", outputs:[A,C].map(id=>({id,name:"USB Audio"})),
    defaultOutputId: null, selectedOutputId: A, setSelectedOutputId(){}, aliases:{}, otherPending:false,
    controller:{ pending:false,error:null,status: status({ outputs: {
      [A]:row(A,{apo_attached:null,pending:true,error:"eq_output_attachment_unconfirmed"}),[C]:row(C) } }) } };
  const render = (id) => renderToStaticMarkup(React.createElement(component.exports.OutputEqWorkspace, {...props, selectedOutputId:id}));
  const html = render(A);
  assert.ok(html.includes("USB Audio · " + A.slice(-37, -1)));
  assert.ok(html.includes("USB Audio · " + C.slice(-37, -1)));
  assert.match(html, /role="status"[^>]*>Check the APO attachment for this output</);
  assert.match(render(C), /role="status"[^>]*>Filters written for this output</);
});
