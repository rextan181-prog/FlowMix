// Display-label regression, no routing calls, real endpoints or device data.
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const ts = require("typescript");
const source = fs.readFileSync(path.join(__dirname, "..", "src", "lib", "i18n.ts"), "utf8");
const mod = { exports: {} };
vm.runInNewContext(ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2020 },
}).outputText, { exports: mod.exports, module: mod });
const { getDistinctDeviceDisplayLabels, getDeviceDisplayName } = mod.exports;
const A = { id: "{0.0.0.00000000}.{12345678-9abc-def0-1234-56789abcdef0}", name: "USB Headphones" };
const B = { id: "{0.0.0.00000000}.{aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee}", name: "USB Headphones" };
const C = { id: "synthetic output c", name: "Speakers (High Definition Audio)" };
test("exact duplicate labels are distinguished without exposing raw endpoints; input order is irrelevant", () => {
  const labels = getDistinctDeviceDisplayLabels([A, B, C]);
  assert.notEqual(labels.get(A.id), labels.get(B.id));
  for (const dev of [A, B]) {
    assert.match(labels.get(dev.id), /^USB Headphones · [0-9A-Z]{7}/);
    assert.ok(!labels.get(dev.id).includes(dev.id));
  }
  const reordered = getDistinctDeviceDisplayLabels([C, B, A]);
  for (const dev of [A, B, C]) assert.equal(labels.get(dev.id), reordered.get(dev.id));
  assert.equal(labels.get(C.id), getDeviceDisplayName(C));
});
test("duplicate aliases get distinct labels; unique aliases/names are untouched", () => {
  const aliases = { [A.id]: " Desk ", [B.id]: "Desk", [C.id]: "Speakers" };
  const labels = getDistinctDeviceDisplayLabels([A, B, C], aliases);
  assert.notEqual(labels.get(A.id), labels.get(B.id));
  assert.match(labels.get(A.id), /^Desk · /);
  assert.match(labels.get(B.id), /^Desk · /);
  assert.equal(labels.get(C.id), "Speakers");
  assert.equal(getDistinctDeviceDisplayLabels([A], aliases).get(A.id), "Desk");
  assert.equal(getDistinctDeviceDisplayLabels([A], {}).get(A.id), getDeviceDisplayName(A));
});