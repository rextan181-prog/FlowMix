// Isolated mocked actual TS handlers. No Tauri IPC, DOM, disk writes or hardware.
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const ts = require("typescript");
const root = path.join(__dirname, "..");
const read = p => fs.readFileSync(path.join(root,p),"utf8");
const extract = (s,re) => { const m=s.match(re); assert.ok(m, String(re)); return m[0]; };
function load(source,context){
  const mod={exports:{}};
  vm.runInNewContext(ts.transpileModule(source,{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2020}}).outputText,
    {module:mod,exports:mod.exports,...context});
  return mod.exports;
}
test("a failed schedule save retains the prior visible value; success merges only schedule", async()=>{
  const src=read("src/App.tsx");
  const handler=extract(src,/  const handleScheduleSave = [\s\S]*?\n  \}\);/);
  const old={enabled:false,rules:[]}; const next={enabled:true,rules:[]};
  let config={schedule:old,language:"ru"}; let fail=true;
  const fn=load(handler+"\nmodule.exports=handleScheduleSave;",{
    runSceneMutation: f=>f(), configEvents:{current:0}, invoke:()=>fail?Promise.reject(Error("access denied")):Promise.resolve({schedule:next,language:"stale"}),
    setConfig: f=>{config=f(config);}
  });
  await assert.rejects(fn(next),/access denied/);
  assert.equal(config.schedule,old);
  fail=false;await fn(next);
  assert.equal(config.schedule,next);assert.equal(config.language,"ru");
});
test("deleted draft selections cannot create dangling process or schedule rules",()=>{
  const src=read("src/components/AutoScenesPanel.tsx");
  const source=[
    extract(src,/function normalizeExe\([\s\S]*?\n\}/),
    extract(src,/  const ruleTarget = [^\n]*/),
    extract(src,/  const scheduleTarget = [^\n]*/),
    extract(src,/  const addRule = [\s\S]*?\n  \};/),
    extract(src,/  const addScheduleRule = [\s\S]*?\n  \};/),
    "module.exports={addRule,addScheduleRule};"
  ].join("\n");
  let calls=0;
  const fn=load(source,{
    profiles:[{id:"gaming"}], selectedProfileId:"deleted",schedProfileId:"deleted",schedTime:"23:00",
    customExe:"game.exe", selectedExe:"",config:{rules:[]},schedule:{rules:[]},withSceneAction:f=>f(),
    onSave:async()=>calls++,submitSchedule:()=>calls++,setCustomExe:()=>{},setSelectedExe:()=>{}
  });
  fn.addRule();fn.addScheduleRule();assert.equal(calls,0);
});
test("custom shortcut recording starts only after successful creation",async()=>{
  const src=read("src/components/HotkeysPanel.tsx");
  const body=extract(src,/  const addBinding = [\s\S]*?\n  \};/);
  let resolveSave; let recording=null;
  const add=load(body+"\nmodule.exports=addBinding;",{
    t:()=>"",language:"en",bindings:[], saveBindings:()=>new Promise(resolve=>resolveSave=resolve),
    setRecordingId:id=>recording=id
  });
  const a=add();assert.equal(recording,null);resolveSave(false);await a;assert.equal(recording,null);
  const b=add();assert.equal(recording,null);resolveSave(true);await b;assert.match(recording,/^hk-/);
});
