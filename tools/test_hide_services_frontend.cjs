// Hermetic service filter state and request lifecycle checks; no UI or live audio.
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const ts = require("typescript");
const code = ts.transpileModule(fs.readFileSync(path.join(__dirname, "../src/lib/serviceFilter.ts"), "utf8"), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2020 },
}).outputText;
const mod = { exports: {} };
vm.runInNewContext(code, { exports: mod.exports, module: mod });
const { serviceFilterState, mergeHideSystemReply, runServiceFilterToggle } = mod.exports;

test("clear toggle action even with zero service channels", () => {
  assert.equal(serviceFilterState(true, false).action, "show");
  assert.equal(serviceFilterState(true, false).pressed, true);
  assert.equal(serviceFilterState(false, false).action, "hide");
  assert.equal(serviceFilterState(false, false).nextHide, true);
  assert.equal(serviceFilterState(false, true).disabled, true);
  assert.equal(serviceFilterState(false, true).action, "pending");
});

test("reply updates own preference, cannot clobber EQ or newer config events", () => {
  const cur = { hide_system_apps: true, language: "ru", output_eq: { x: 1 } };
  const reply = { hide_system_apps: false, language: "en", output_eq: { x: 9 } };
  const next = mergeHideSystemReply(cur, reply, 1, 1);
  assert.equal(next.hide_system_apps, false);
  assert.equal(next.language, "ru");
  assert.equal(next.output_eq, cur.output_eq);
  assert.equal(mergeHideSystemReply(cur, reply, 1, 2), cur);
});

test("pending blocks double click; rejection surfaced; next attempt works", async () => {
  const busy = { current: false };
  let release;
  const calls = [], pending = [], replies = [], errs = [];
  const action = (hide, request) => runServiceFilterToggle(hide, busy, request,
    (v) => pending.push(v), (x) => replies.push(x), (e) => errs.push(String(e)));
  const first = action(false, (v) => {
    calls.push(v);
    return new Promise((resolve) => { release = resolve; });
  });
  await action(true, (v) => {
    calls.push(v);
    return Promise.resolve("unexpected");
  });
  assert.deepEqual(calls, [false]);
  assert.equal(busy.current, true);
  release("applied");
  await first;
  await action(true, () => Promise.reject(new Error("save failed")));
  assert.equal(busy.current, false);
  assert.equal(errs.length, 1);
  await action(true, () => Promise.resolve("retried"));
  assert.deepEqual(replies, ["applied", "retried"]);
  assert.deepEqual(pending, [true, false, true, false, true, false]);
});
