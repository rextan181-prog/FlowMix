const assert=require("node:assert/strict");
const fs=require("node:fs"),path=require("node:path"),Module=require("node:module");
const ts=require("typescript");
const source=path.resolve(__dirname,"../src/lib/duckingParameters.ts");
const mod=new Module(source,module);
mod.filename=source;mod.paths=module.paths;
mod._compile(ts.transpileModule(fs.readFileSync(source,"utf8"),{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText,source);
const {DuckingParameterWriter,parameterContextKey}=mod.exports;
function compile(f,extras={}){
 const filename=path.resolve(__dirname,f);const loaded=new Module(filename,module);
 loaded.filename=filename;loaded.paths=module.paths;
 const nativeRequire=loaded.require.bind(loaded);loaded.require=p=>Object.hasOwn(extras,p)?extras[p]:nativeRequire(p);
 loaded._compile(ts.transpileModule(fs.readFileSync(filename,"utf8"),{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2022}}).outputText,filename);
 return loaded.exports;
}
const {ConfigRevisionGate}=compile("../src/lib/configRevision.ts");
const {MomentaryDuckHoldWriter}=compile("../src/lib/momentaryDuckHold.ts");
const config=(profile="A",generation="1")=>({active_profile_id:profile,app_meter_config_generation:generation,ducking:{enabled:true,trigger_app_key:"discord.exe",isolated_app_meter:true,duck_mode:"targets",target_app_keys:["music.exe"],whitelist_app_keys:[],threshold:.05,duck_level:.2,release_hold_ms:1500,fade_ms:250}});
const tick=()=>new Promise(r=>setImmediate(r));
const wait=async(f)=>{for(let i=0;i<100;i++){if(f())return;await new Promise(r=>setTimeout(r,3))}throw Error("timeout")};
function harness(base,ms=50){
 let current=base,active=0,maxActive=0,calls=[],errors=[],replies=[];
 const writer=new DuckingParameterWriter((expected,patch)=>new Promise((resolve,reject)=>{
  active++;maxActive=Math.max(maxActive,active);
  const c={expected,patch,resolve(){active--;current={...current,ducking:{...current.ducking,...patch}};resolve(current)},reject(){active--;reject(Error("fixture save failure"))},resolveAs(cfg){active--;resolve(cfg)}};
  calls.push(c);
 }),cfg=>replies.push(cfg),error=>errors.push(String(error)),ms);
 writer.observe(base);
 return {writer,calls,errors,replies,get current(){return current},get maxActive(){return maxActive}};
}
async function run(){
 const checks=[];
 let base=config(),h=harness(base,1000),w=h.writer;
 w.edit(base,{threshold:.1});await tick();assert.equal(h.calls.length,1);
 for(let i=11;i<=50;i++)w.edit(base,{threshold:i/100});
 w.edit(base,{duck_level:.7});w.edit(base,{fade_ms:1000});
 assert.deepEqual(w.getSnapshot().values,{threshold:.5,duck_level:.7,fade_ms:1000});
 assert.equal(h.calls.length,1);const flushed=w.flush();h.calls[0].resolve();await wait(()=>h.calls.length===2);
 assert.deepEqual(h.calls[1].patch,{threshold:.5,duck_level:.7,fade_ms:1000});
 h.calls[1].resolve();await flushed;
 assert.equal(h.maxActive,1);assert.equal(h.current.ducking.threshold,.5);assert.equal(h.current.ducking.duck_level,.7);assert.equal(w.getSnapshot(),null);
 w.edit(h.current,{threshold:.5});await tick();assert.equal(h.calls.length,2);
 checks.push("rapid mixed fields latest-only; one in flight; final exact persisted; duplicate no-op");
 base=config();h=harness(base,1000);w=h.writer;
 w.edit(base,{threshold:.12});await tick();w.edit(base,{threshold:.4});
 const changed=config("B","2");w.observe(changed);assert.equal(w.getSnapshot(),null);
 // Old reply may finish after external profile switch; never reapply its draft.
 h.calls[0].resolveAs(base);await w.flush();assert.equal(h.replies.length,0);assert.equal(h.calls.length,1);
 w.edit(changed,{fade_ms:800});const f=w.flush();await wait(()=>h.calls.length===2);assert.equal(h.calls[1].expected.active_profile_id,"B");
 h.calls[1].resolveAs({...changed,ducking:{...changed.ducking,fade_ms:800}});await f;assert.equal(h.replies.length,1);
 checks.push("external context/profile switch drops old queued writes and replies");
 base=config();h=harness(base,1000);w=h.writer;
 w.edit(base,{threshold:.13});await tick();w.edit(base,{threshold:.49,release_hold_ms:4700});
 const f2=w.flush();h.calls[0].reject();await wait(()=>h.calls.length===2);
 assert.equal(h.errors.length,1);assert.deepEqual(w.getSnapshot().values,{threshold:.49,release_hold_ms:4700});
 h.calls[1].resolve();await f2;assert.equal(h.current.ducking.threshold,.49);assert.equal(h.current.ducking.release_hold_ms,4700);
 checks.push("write failure does not erase newer draft and final patch persists");
 base=config();h=harness(base);w=h.writer;w.edit(base,{threshold:.3});await tick();const f3=w.flush();h.calls[0].reject();await f3;
 assert.equal(w.getSnapshot(),null);assert.equal(h.replies.length,0);assert.equal(h.errors.length,1);checks.push("last failed write clears unsaved draft and errors without fabricated backend state");
 // Same generation but changed numeric values: a late full cfg can't regress an ACK.
 let ui={...config(),runtime_config_revision:"40"},backend=ui;
 const stale=ui,gate=new ConfigRevisionGate();
 const accept=cfg=>{if(gate.accept(cfg.runtime_config_revision))ui=cfg;};
 accept(ui);
 const revisionWriter=new DuckingParameterWriter(async(_,patch)=>{
  backend={...backend,runtime_config_revision:"41",ducking:{...backend.ducking,...patch}};return backend;
 },accept,e=>{throw e},0);
 revisionWriter.edit(ui,{duck_level:.6});await revisionWriter.flush();
 assert.equal(ui.ducking.duck_level,.6);accept(stale);
 assert.equal(ui.ducking.duck_level,.6);assert.equal(revisionWriter.getSnapshot(),null);
 assert.equal(gate.accept(undefined),false);assert.equal(gate.accept("0042"),false);assert.equal(gate.accept("18446744073709551616"),false);
 assert.equal(gate.accept("41"),true);assert.equal(gate.accept("42"),true);
 assert.equal(new ConfigRevisionGate().accept("1"),true); // fresh webview/backend lifetime
 checks.push("same-meter-generation out-of-order full snapshots cannot regress confirmed numeric values");
 // Defense in depth: even with a legacy/equal generation, a local A→B→A transition
 // must not resurrect the old in-flight draft or publish its result.
 base=config();h=harness(base,1000);w=h.writer;
 w.edit(base,{threshold:.4});await tick();
 const b={...base,ducking:{...base.ducking,target_app_keys:["other.exe"]}};
 w.observe(b);assert.equal(w.getSnapshot(),null);w.observe(base);assert.equal(w.getSnapshot(),null);
 h.calls[0].resolveAs(base);await w.flush();assert.equal(h.replies.length,0);
 checks.push("A→B→A does not resurrect in-flight draft or ACK");
 // Start is pending when gesture is cancelled. Release must be sent afterwards,
 // never in a competing IPC request, and the heartbeat must stop.
 let holdCalls=[],holdActive=0,holdMax=0;
 let holdWriter=new MomentaryDuckHoldWriter(hold=>new Promise(resolve=>{
  holdMax=Math.max(holdMax,++holdActive);holdCalls.push({hold,finish(){--holdActive;resolve();}});
 }),25);
 holdWriter.set(true);await tick();assert.equal(holdCalls.length,1);
 holdWriter.set(false);assert.equal(holdCalls.length,1);holdCalls[0].finish();await wait(()=>holdCalls.length===2);
 assert.deepEqual(holdCalls.map(x=>x.hold),[true,false]);holdCalls[1].finish();await new Promise(r=>setTimeout(r,65));
 assert.equal(holdCalls.length,2);assert.equal(holdMax,1);
 holdWriter.set(true);await wait(()=>holdCalls.length===3);holdCalls[2].finish();await wait(()=>holdCalls.length===4);
 assert.equal(holdCalls[3].hold,true);holdWriter.set(false);holdCalls[3].finish();await wait(()=>holdCalls.length===5);
 assert.equal(holdCalls[4].hold,false);holdCalls[4].finish();await new Promise(r=>setTimeout(r,65));assert.equal(holdCalls.length,5);
 checks.push("momentary hold release ordered after start/renewal; renewal stops on release");
 let failureCalls=[];
 holdWriter=new MomentaryDuckHoldWriter(async hold=>{
  failureCalls.push(hold);
  if(failureCalls.length===1||!hold)throw Error("fixture IPC failure");
 },25);
 holdWriter.set(true);await wait(()=>failureCalls.length>=2);
 holdWriter.set(false);await wait(()=>failureCalls.includes(false));
 const afterRelease=failureCalls.length;await new Promise(r=>setTimeout(r,65));
 assert.equal(failureCalls[0],true);assert.equal(failureCalls[1],true);assert.equal(failureCalls.at(-1),false);
 assert.equal(failureCalls.length,afterRelease);
 checks.push("failed start retries only while held; failed release stops renewals (backend lease expiry)");
 // A getter/unrelated event can snapshot a store value before the engine ACK.
 // The backend deliberately omits the epoch for unconfirmed numeric settings;
 // use the actual meter gate to prove the UI retains its last confirmed value.
 const {meterStore}=compile("../src/lib/meterStore.ts",{"./i18n":{t:()=>""}});
 let selected={...config(),runtime_config_revision:"80"};let transactionGate=new ConfigRevisionGate();
 let command,txErrors=[];
 const txWriter=new DuckingParameterWriter((ctx,patch)=>new Promise((resolve,reject)=>{command={ctx,patch,reject,resolve}}),publish,e=>txErrors.push(String(e)),0);
 function publish(cfg){
  if(!transactionGate.accept(cfg.runtime_config_revision)||!meterStore.acceptAppMeterConfigGeneration(cfg.app_meter_config_generation))return false;
  selected=cfg;txWriter.observe(cfg);return true;
 }
 assert(publish(selected));
 txWriter.edit(selected,{duck_level:.6});await tick();
 let interim={...selected,runtime_config_revision:"81",app_meter_config_generation:undefined,ducking:{...selected.ducking,duck_level:.6}};
 assert.equal(publish(interim),false);assert.equal(selected.ducking.duck_level,.2);
 const restored={...selected,runtime_config_revision:"82",app_meter_config_generation:undefined};
 assert.equal(publish(restored),false); // engine unconfirmed, persisted rollback published
 command.reject(Error("engine unavailable; previous settings restored on disk"));await txWriter.flush();
 assert.equal(txErrors.length,1);assert.equal(txWriter.getSnapshot(),null);assert.equal(selected.ducking.duck_level,.2);
 assert.equal(publish({...interim,runtime_config_revision:"81",app_meter_config_generation:"1"}),false);
 assert(publish({...selected,runtime_config_revision:"83",app_meter_config_generation:"2"}));
 checks.push("failed numeric ACK after interim store publication keeps confirmed UI value; later confirmed readback recovers");
 // Source/grant failures use the same fail-closed meter gate. The pending
 // persisted consent is not a new Ready lease, nor is a rollback to old config
 // a claim that the engine resumed when its ACK failed.
 const meterSelection={appKey:selected.ducking.trigger_app_key,enabled:true,consented:true,configGeneration:"2"};
 meterStore.update({master_peak:0,mic_peak:0,trigger_peak:.4,ducking_active:false,groups:{},sessions:{},app_meter_status:{app_key:meterSelection.appKey,state:"ready",config_generation:"2",generation:"10"}});
 assert.equal(meterStore.getAppMeterState(meterSelection),"ready");
 assert.equal(publish({...selected,runtime_config_revision:"84",app_meter_config_generation:undefined,ducking:{...selected.ducking,trigger_app_key:"other.exe",isolated_app_meter:false}}),false);
 assert.equal(selected.ducking.trigger_app_key,meterSelection.appKey);
 assert.equal(meterStore.getAppMeterState(meterSelection),"checking");
 assert.equal(publish({...selected,runtime_config_revision:"85",app_meter_config_generation:undefined}),false);
 assert.equal(meterStore.getAppMeterState(meterSelection),"checking");
 // A failed new grant cannot supersede the previously-unconsented config.
 assert(publish({...selected,runtime_config_revision:"86",app_meter_config_generation:"3",ducking:{...selected.ducking,isolated_app_meter:false}}));
 assert.equal(publish({...selected,runtime_config_revision:"87",app_meter_config_generation:undefined,ducking:{...selected.ducking,isolated_app_meter:true}}),false);
 assert.equal(selected.ducking.isolated_app_meter,false);
 checks.push("unconfirmed source/grant persistence cannot masquerade as confirmed Ready consent");
 // Full settings import rotates epoch even if only numeric fields differ.
 base=config();h=harness(base,1000);w=h.writer;
 w.edit(base,{duck_level:.7});await tick();
 const imported={...base,app_meter_config_generation:"2",ducking:{...base.ducking,duck_level:.31}};
 w.edit(base,{fade_ms:900});w.observe(imported);assert.equal(w.getSnapshot(),null);
 h.calls[0].reject();await w.flush();assert.equal(h.calls.length,1);assert.equal(h.replies.length,0);assert.equal(h.errors.length,0);
 checks.push("full import epoch rotation discards old active/queued parameter writes");
 console.log(JSON.stringify({ok:true,checks}));
}
run().catch(e=>{console.error(e);process.exitCode=1});
