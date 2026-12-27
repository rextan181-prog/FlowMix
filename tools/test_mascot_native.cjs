const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const ts = require("typescript");
function load(rel, external = {}) {
  const filename = path.join(__dirname, "..", "src", "lib", rel);
  const mod = {exports:{}};
  const source = ts.transpileModule(fs.readFileSync(filename, "utf8"), {
    compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2020}
  }).outputText;
  vm.runInNewContext(source, {module:mod,exports:mod.exports,...external});
  return mod.exports;
}
const { watchMascotWindow } = load("mascotNativeWindow.ts");
const drain = () => new Promise(resolve => setImmediate(resolve));
function fixture(opts={}) {
  let focused=true, visible=true, nativeFocused=true, nativeVisible=true, minimized=false;
  const callbacks=new Map(), history=[];
  let reads=0, registrationResolve;
  const listen = (name, callback) => {
    callbacks.set(name, callback);
    return () => callbacks.delete(name);
  };
  const emit=(name,value)=>callbacks.get(name)?.(value);
  const port={
    label:opts.label||"main",
    isVisible:async()=>{reads++;return nativeVisible;},
    isMinimized:async()=>minimized,
    isFocused:async()=>nativeFocused,
    onFocusChanged:async(cb)=>listen("nativeFocus",cb),
    onResized:async(cb)=>listen("resize",cb),
  };
  if(opts.deferRegistration) port.onResized=cb=>new Promise(resolve=>{registrationResolve=()=>resolve(listen("resize",cb));});
  if(opts.failRegistration) port.onResized=async()=>{throw Error("denied")};
  const page={
    focused:()=>focused,visible:()=>visible,
    onFocus:cb=>listen("pageFocus",cb),onBlur:cb=>listen("pageBlur",cb),
    onVisibility:cb=>listen("pageVisibility",cb),
  };
  return {port,page,callbacks,history,emit,readCount:()=>reads,
    resolveRegistration:()=>registrationResolve?.(),
    set:(value)=>{({focused=focused,visible=visible,nativeFocused=nativeFocused,nativeVisible=nativeVisible,minimized=minimized}=value)},
    start:()=>watchMascotWindow(port,page,s=>history.push(s)),
    active:()=>history.at(-1)?.visible===true && history.at(-1)?.minimized===false,
  };
}
test("native subscription precedes snapshot; no polling and inactive non-main windows", async()=>{
  const f=fixture({deferRegistration:true});const end=f.start();await drain();
  assert.equal(f.active(),false);assert.equal(f.readCount(),0);
  f.resolveRegistration();await drain();assert.equal(f.active(),true);assert.equal(f.readCount(),1);
  await drain();await drain();assert.equal(f.readCount(),1);end();assert.equal(f.callbacks.size,0);
  const other=fixture({label:"traymenu"});const dispose=other.start();await drain();assert.equal(other.active(),false);
  assert.equal(other.readCount(),0);assert.equal(other.callbacks.size,0);dispose();
});
test("focus loss immediately halts and late visible snapshots cannot revive",async()=>{
  const f=fixture();let complete;
  f.port.isVisible=()=>new Promise(resolve=>{complete=resolve});
  const end=f.start();await drain();assert.equal(f.active(),false);
  f.set({focused:false,nativeFocused:false});f.emit("nativeFocus",{payload:false});assert.equal(f.active(),false);
  complete(true);await drain();assert.equal(f.active(),false);
  end();assert.equal(f.callbacks.size,0);
});
test("resize/minimize, hidden document and restoration recompute state",async()=>{
  const f=fixture();const end=f.start();await drain();assert.equal(f.active(),true);
  f.set({minimized:true});f.emit("resize");assert.equal(f.active(),false);await drain();assert.equal(f.active(),false);
  f.set({minimized:false});f.emit("resize");await drain();assert.equal(f.active(),true);
  f.set({visible:false});f.emit("pageVisibility");assert.equal(f.active(),false);await drain();
  const stopped=f.readCount();
  f.emit("resize");await drain();assert.equal(f.readCount(),stopped);
  f.set({visible:true,nativeVisible:false});f.emit("pageVisibility");await drain();assert.equal(f.active(),false);
  f.set({nativeVisible:true});f.emit("pageFocus");await drain();assert.equal(f.active(),true);end();
});
test("native registration or query failure fails closed; all listeners released",async()=>{
  const f=fixture({failRegistration:true});const stop=f.start();await drain();
  assert.equal(f.active(),false);assert.equal(f.readCount(),0);assert.equal(f.callbacks.size,0);stop();
  const g=fixture();g.port.isFocused=async()=>{throw Error("denied")};const off=g.start();await drain();assert.equal(g.active(),false);off();
});
test("dispose before asynchronous event registration removes late listener",async()=>{
  const f=fixture({deferRegistration:true});const stop=f.start();await drain();stop();
  f.resolveRegistration();await drain();assert.equal(f.callbacks.size,0);assert.equal(f.readCount(),0);
});
test("local opt-out persists, storage errors respect current session choice",()=>{
  const events=new Map(), store=new Map();let failing=false, writes=0, unsubscribe;
  const win={
    localStorage:{ getItem:k=>store.get(k)??null,setItem:(k,v)=>{writes++;if(failing)throw Error("denied");store.set(k,v)} },
    addEventListener:(k,cb)=>events.set(k,cb),removeEventListener:k=>events.delete(k),
  };
  const react={useSyncExternalStore:(subscribe,read)=>{unsubscribe=subscribe(()=>{});return read()}};
  const p=load("mascotPreference.ts",{window:win,require:id=>{assert.equal(id,"react");return react}});
  assert.equal(p.useMascotPreference(),true);assert.equal(writes,0);unsubscribe();
  assert.equal(p.setMascotPreference(false),true);assert.equal(store.get(p.MASCOT_KEY),"false");
  assert.equal(p.useMascotPreference(),false);unsubscribe();
  failing=true;assert.equal(p.setMascotPreference(true),false);
  assert.equal(p.useMascotPreference(),true);unsubscribe();assert.equal(events.size,0);
});
