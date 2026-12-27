// Pure AutoEq error presentation; no Tauri commands, browser, network or audio.
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const ts = require("typescript");
const root = path.join(__dirname, "..");
function load(relative, deps = {}) {
  const code = ts.transpileModule(fs.readFileSync(path.join(root, relative), "utf8"), {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2020, jsx: ts.JsxEmit.ReactJSX },
    fileName: relative,
  }).outputText;
  const mod = { exports: {} };
  vm.runInNewContext(code, { exports: mod.exports, module: mod,
    require: name => {
      if (Object.prototype.hasOwnProperty.call(deps, name)) return deps[name];
      throw new Error("Unexpected import " + name);
    },
  });
  return mod.exports;
}
const i18n = load("src/lib/i18n.ts");
const { onlineAutoEqErrorText, headphoneErrorText } = load("src/components/HeadphoneCorrectionPanel.tsx", {
  react: {}, "react/jsx-runtime": {}, "@tauri-apps/api/core": {}, "lucide-react": {},
  "../lib/i18n": i18n, "../assets/opra.png": "test-asset",
});
test("known fetch errors remain distinct from unknown IPC errors in both languages", () => {
  for (const language of ["en", "ru"]) {
    for (const [code, key] of [["online_preset_unavailable", "aeOnlinePresetUnavailable"],
      ["online_index_unavailable", "aeOnlineIndexUnavailable"], ["online_busy", "aeOnlineBusy"],
      ["online_source_expired", "aeOnlineSourceExpired"], ["online_preset_invalid", "aeOnlinePresetInvalid"]]) {
      assert.equal(onlineAutoEqErrorText(language, code), i18n.t(language, key));
    }
    for (const error of [new Error("IPC request failed: https://example.invalid/private"),
      "constructor", "__proto__", {}, "arbitrary_error:private_token"]) {
      assert.equal(onlineAutoEqErrorText(language, error), i18n.t(language, "aeOnlineRequestFailed"));
    }
    assert.notEqual(i18n.t(language, "aeOnlineRequestFailed"), i18n.t(language, "aeOnlinePresetUnavailable"));
  }
});
test("only translated known parser details are shown, never arbitrary error strings", () => {
  for (const language of ["en", "ru"]) {
    const base = i18n.t(language, "aeOnlinePresetInvalid");
    assert.equal(onlineAutoEqErrorText(language, "online_preset_invalid:syntax:2"),
      base + " " + headphoneErrorText(language, "syntax:2"));
    for (const extra of ["secret_token:123", "constructor:2", "__proto__:1", "https://example.invalid/private", "unsupported_body"]) {
      assert.equal(onlineAutoEqErrorText(language, "online_preset_invalid:" + extra), base);
    }
  }
});
