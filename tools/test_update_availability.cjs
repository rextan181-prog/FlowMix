// Actual settings/banner handlers with synthetic responses; no network or installer.
const test=require("node:test"),assert=require("node:assert/strict");
const fs=require("node:fs"),path=require("node:path"),vm=require("node:vm"),ts=require("typescript");
const root=path.join(__dirname,"..");
function read(file) {
  const alt=process.env.FLOWMIX_TEST_OVERLAY&&path.join(process.env.FLOWMIX_TEST_OVERLAY,file);
  return fs.readFileSync(alt&&fs.existsSync(alt)?alt:path.join(root,file),"utf8");
}
function handler(name,context) {
  const source=read("src/components/Updates.tsx");
  const m=source.match(new RegExp("  const "+name+" = async [\\s\\S]*?\\n  \\};"));assert.ok(m);
  const mod={exports:{}};
  const code=ts.transpileModule(m[0]+"\nmodule.exports="+name+";",{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2020}}).outputText;
  vm.runInNewContext(code,{module:mod,exports:mod.exports,...context});
  return mod.exports;
}
test("manual check status follows synthetic results; only serialized native events publish banners",async()=>{
  const found={version:"2.4.0",current_version:"2.3.0",url:"fixture"};
  let status,values=[found,null,found,Error("network disconnected")];
  const check=handler("checkNow",{setStatus:v=>status=v,invoke:async()=>{const v=values.shift();if(v instanceof Error)throw v;return v;}});
  await check();assert.equal(status.kind,"found");
  await check();assert.equal(status.kind,"latest");
  await check();assert.equal(status.kind,"found");
  await check();assert.equal(status.kind,"error");
  const updater=read("src-tauri/src/updater.rs");
  assert.match(updater,/let _guard = state.check_serial.lock\(\).await;/);
  assert.match(updater,/app.emit\("update:\/\/available", result.as_ref\(\).ok\(\).and_then\(\|info\| info.as_ref\(\)\)\)/);
  assert.doesNotMatch(read("src-tauri/src/lib.rs"),/let mut announced: Option<String>/);
  assert.doesNotMatch(read("src/components/Updates.tsx"),/onUpdateFound/);
});
test("banner authorizes the displayed version and reports stale rejection without retrying another version",async()=>{
  let phase,error,calls=[];
  const install=handler("handleUpdate",{
    info:{version:"2.4.0-beta.1"},setPhase:v=>phase=v,setPercent:()=>{},setError:v=>error=v,
    invoke:async(name,args)=>{calls.push([name,args.expectedVersion]);throw Error("Update changed; check again in Settings.");}
  });
  await install();
  assert.deepEqual(calls,[["install_update","2.4.0-beta.1"]]);
  assert.equal(phase,"error");assert.match(error,/check again/);
});
test("native selection validates exact version inside check serialization before reserving download",()=>{
  const updater=read("src-tauri/src/updater.rs");
  const native=read("src-tauri/src/lib.rs");
  assert.match(native,/async fn install_update\(app: AppHandle, expected_version: String\)[\s\S]*?updater::install\(app, expected_version\)/);
  const install=updater.slice(updater.indexOf("pub async fn install"));
  const lock=install.indexOf("state.check_serial.lock().await");
  const verify=install.indexOf("verify_expected_version(&expected_version");
  const reserve=install.indexOf("state.installing.swap(true");
  const download=install.indexOf(".download(");
  assert.ok(lock>=0&&verify>lock&&reserve>verify&&download>reserve);
  assert.match(updater,/if state.installing.load\(Ordering::Acquire\) \{\s*return Err\("Update installation in progress/);
});
