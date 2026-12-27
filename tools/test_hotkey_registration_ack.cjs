// An extracted actual UI helper is evaluated with synthetic bindings; desktop not touched.
const test=require("node:test");
const assert=require("node:assert/strict");
const fs=require("node:fs");
const path=require("node:path");
const vm=require("node:vm");
const ts=require("typescript");
const root=path.join(__dirname,"..");
const read=(file)=>{ const alternate=process.env.FLOWMIX_TEST_OVERLAY&&path.join(process.env.FLOWMIX_TEST_OVERLAY,file); return fs.readFileSync(alternate&&fs.existsSync(alternate)?alternate:path.join(root,file),"utf8"); };
const frontend=read("src/components/HotkeysPanel.tsx");
const start=frontend.indexOf("export const REGISTRATION_PENDING");
const end=frontend.indexOf("interface HotkeysPanelProps",start);
assert.ok(start>=0&&end>start);
const mod={exports:{}};
vm.runInNewContext(ts.transpileModule(frontend.slice(start,end),{
  compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2020}
}).outputText,{module:mod,exports:mod.exports});
const signature=mod.exports.hotkeyRegistrationSignature;
const matching=mod.exports.matchingRegistrationErrors;
const binding={id:"test",vk:65,modifiers:1,action:{type:"toggle_mic_mute"},enabled:true,shortcut_label:"Alt+A",registration_error:null};
test("readback signature changes for altered shortcut, action, enabled state and ordering",()=>{
  const current=signature([binding]);
  assert.notEqual(current,signature([{...binding,vk:66}]));
  assert.notEqual(current,signature([{...binding,action:{type:"active_window_mute"}}]));
  assert.notEqual(current,signature([{...binding,enabled:false}]));
  assert.notEqual(signature([binding,{...binding,id:"two"}]),signature([{...binding,id:"two"},binding]));
  assert.equal(current,signature([{...binding,registration_error:"Registration pending",shortcut_label:"Alternate text"}]));
});
test("status readback rejects stale signature; pending, rejection and confirmed success stay distinct",()=>{
  const current=signature([binding]);
  assert.equal(matching([{...binding,vk:66}],current),null);
  assert.equal(matching([{...binding,registration_error:"Registration pending"}],current).get(binding.id),"Registration pending");
  assert.equal(matching([{...binding,registration_error:"OS rejected"}],current).get(binding.id),"OS rejected");
  assert.equal(matching([binding],current).get(binding.id),null);
  assert.equal(matching([{...binding,registration_error:undefined}],current).get(binding.id),"Registration pending");
});
test("status IPC does not publish shared config; every publisher serializes snapshot and mutation",()=>{
  const native=read("src-tauri/src/lib.rs");
  assert.match(frontend,/invoke<HotkeyBinding\[\]>\("get_hotkey_registration"\)/);
  assert.doesNotMatch(frontend,/invoke[^\n]*get_app_config/);
  const ipc=native.match(/async fn get_hotkey_registration[\s\S]*?\n\}/);
  assert.ok(ipc);
  assert.match(ipc[0],/get_registration_errors\(&bindings\)/);
  assert.doesNotMatch(ipc[0],/sync_shared_config|shared_config\.lock|publish_config_snapshot/);
  const publish=native.match(/fn publish_config_snapshot[\s\S]*?\n\}/);
  assert.ok(publish);
  assert.match(publish[0],/let source = store\.lock\(\);[\s\S]*snapshot\(&source\);[\s\S]*shared_config\.lock\(\)[\s\S]*drop\(source\)/);
  assert.match(native,/fn sync_shared_config[\s\S]*publish_config_snapshot\(&self.store, &self.shared_config/);
  const display=native.match(/async fn push_display_prefs[\s\S]*?\n\}/);
  assert.ok(display);
  // The centralized publisher owns the runtime revision as well as serialization.
  assert.match(display[0],/let cfg = st\.sync_shared_config\(\);[\s\S]*\.await\?/);
  assert.doesNotMatch(display[0],/publish_config_snapshot|shared_config\.lock/);
  const sync=native.match(/fn sync_shared_config[\s\S]*?\n    \}/);
  assert.ok(sync);
  assert.match(sync[0],/publish_config_snapshot\(&self.store, &self.shared_config, \|store\|[\s\S]*runtime_config_revision = Some\(revision\.to_string\(\)\)/);
});
test("UI readback is bounded, visible only, and reports pending separately before Active",()=>{
  assert.match(frontend,/if \(disposed \|\| document.hidden\) return;/);
  assert.match(frontend,/remaining > 0\) timer = setTimeout\(\(\) => void refresh\(remaining - 1\), 250\)/);
  assert.match(frontend,/void refresh\(5\)/);
  assert.match(frontend,/registrationReadback\?\.signature === registrationSignature/);
  assert.match(frontend,/registrationError === REGISTRATION_PENDING/);
  assert.match(frontend,/listen\("hotkeys:\/\/registered"/);
  assert.match(frontend,/if \(disposed \|\| seq !== request\) return;/);
});
test("native config reads exact report and awaits bounded worker acknowledgement instead of 30ms guess",()=>{
  const native=read("src-tauri/src/lib.rs"),worker=read("src-tauri/src/hotkeys.rs");
  assert.match(native,/get_registration_errors\(&cfg.hotkeys\)/);
  assert.match(native,/let generation = st.hotkeys.reload\(\);\s*st.hotkeys.wait_for_registration\(generation\).await;/);
  assert.match(worker,/self.generation == generation/);
  assert.match(worker,/same_registration\(a, b\)/);
  assert.match(worker,/for _ in 0\.\.20/);
  assert.match(worker,/app.emit\("hotkeys:\/\/registered"/);
});
