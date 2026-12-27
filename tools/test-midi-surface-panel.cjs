// Isolated Studio component test. No Tauri runtime, MIDI ports, network, or audio.
const path=require("node:path"),fs=require("node:fs"),vm=require("node:vm"),test=require("node:test"),assert=require("node:assert/strict");
const root=path.resolve(__dirname,".."),deps=process.env.FLOWMIX_TEST_NODE_MODULES||path.join(root,"node_modules");
const ts=require(path.join(deps,"typescript"));
const file=path.join(root,"src","components","MidiSurfacePanel.tsx");
function typecheck(){
 const options={noEmit:true,strict:true,jsx:ts.JsxEmit.ReactJSX,target:ts.ScriptTarget.ES2022,module:ts.ModuleKind.ESNext,moduleResolution:ts.ModuleResolutionKind.Bundler,allowSyntheticDefaultImports:true,skipLibCheck:true};
 const host=ts.createCompilerHost(options),orig=path.join(root,"node_modules");function map(f){const from=path.normalize(f),lower=from.toLowerCase(),prefix=orig.toLowerCase();return lower===prefix||lower.startsWith(prefix+path.sep)?path.join(deps,from.slice(orig.length)):f;}
 for(const name of ["readFile","fileExists","directoryExists","getDirectories","realpath"]){if(!host[name])continue;const base=host[name].bind(host);host[name]=f=>base(map(f));}
 host.getSourceFile=(name,lang)=>{const s=host.readFile(name);return s===undefined?undefined:ts.createSourceFile(name,s,lang);};
 const p=ts.createProgram([file,path.join(root,"src","components","MidiPanel.tsx")],options,host);
 return ts.getPreEmitDiagnostics(p).map(d=>ts.flattenDiagnosticMessageText(d.messageText,"\n"));
}
test("new Studio section and parent typecheck against the project's real TS types",()=>assert.deepEqual(typecheck(),[]));
const source=ts.transpileModule(fs.readFileSync(file,"utf8"),{compilerOptions:{module:ts.ModuleKind.CommonJS,jsx:ts.JsxEmit.ReactJSX,target:ts.ScriptTarget.ES2022}}).outputText;
const stable=(a,b)=>a&&b&&a.length===b.length&&a.every((x,i)=>x===b[i]);
function setup(available=true){
 let cursor=0,pending=[],hooks=[],tree,info={available,status:{selected:false,phase:"off",detail:"",indicators:{}},ports:{inputs:[{id:2,name:"Controller"}],outputs:[{id:3,name:"LED"}]}};
 const calls=[],selected=[],ticks=new Map(),api={};
 let handlers={
 useState(v){let i=cursor++;if(!(i in hooks))hooks[i]=v;return[hooks[i],n=>{hooks[i]=typeof n==="function"?n(hooks[i]):n;}];},
 useRef(v){let i=cursor++;return hooks[i]||=( {current:v} );},
 useCallback(f,deps){let i=cursor++;if(!hooks[i]||!stable(deps,hooks[i].deps))hooks[i]={f,deps};return hooks[i].f;},
 useEffect(f,deps){let i=cursor++;if(!hooks[i]||!stable(deps,hooks[i].deps)){let old=hooks[i];hooks[i]={deps};pending.push(()=>{old?.clean?.();hooks[i].clean=f();});}}
 };
 async function invoke(cmd,args){calls.push([cmd,JSON.parse(JSON.stringify(args))]);if(cmd==="midi_surface_state")return info;
   if(cmd==="midi_surface_configure"){info.status={selected:!!args.options,phase:args.options?"active":"off",detail:"",indicators:{}};return info.status;}
   throw Error(cmd);}
 const jsx=(type,props)=>({type,props});
 vm.runInNewContext(source,{exports:api,require(name){if(name==="react")return handlers;if(name==="react/jsx-runtime")return{jsx,jsxs:jsx};if(name==="@tauri-apps/api/core")return{invoke};throw Error(name);},window:{setInterval(fn){const id=ticks.size+1;ticks.set(id,fn);return id;},clearInterval:id=>ticks.delete(id)}});
 const props={enabled:true,groups:[],language:"en",onExclusiveChange:v=>selected.push(v)};
 function render(){cursor=0;tree=api.MidiSurfacePanel(props);for(let cb of pending.splice(0))cb();}
 function all(x){if(!x||typeof x!=="object")return [];if(Array.isArray(x))return x.flatMap(all);return [x,...all(x.props?.children)];}
 async function flush(){for(let i=0;i<3;i++){await Promise.resolve();render();}}
 return {calls,selected,render,flush,controls:k=>all(tree).filter(x=>x.type===k),get tree(){return tree;},info,props};
}
test("flag absent hides Studio panel and never requests MIDI configuration",async()=>{const r=setup(false);r.render();await r.flush();assert.equal(r.tree,null);assert.deepEqual(r.calls.map(c=>c[0]),["midi_surface_state"]);});
test("Studio: no auto-open; connect explicitly without output and disconnect without touching legacy mappings",async()=>{
 const r=setup();r.render();await r.flush();const button=()=>r.controls("button").at(-1);
 assert.equal(button().props.disabled,true);let selects=r.controls("select");selects[1].props.onChange({target:{value:'[2,"Controller"]'}});r.render();
 assert.equal(button().props.disabled,false);await button().props.onClick();await r.flush();
 let cfg=r.calls.filter(c=>c[0]==="midi_surface_configure");assert.equal(cfg.length,1);assert.deepEqual(cfg[0][1].options,{input:{id:2,name:"Controller"},output:null,template:"desk",apps:[]});assert.equal(r.selected.at(-1),true);
 await button().props.onClick();await r.flush();cfg=r.calls.filter(c=>c[0]==="midi_surface_configure");assert.deepEqual(cfg.map(c=>c[1].options===null),[false,true]);assert.equal(r.selected.at(-1),false);
});
test("explicit output and strip selection are sent without guessing app IDs",async()=>{const r=setup();r.render();await r.flush();
 const change=(i,value)=>{r.controls("select")[i].props.onChange({target:{value}});r.render();};change(0,"strips");change(1,'[2,"Controller"]');change(2,'[3,"LED"]');change(3,"verified-app-key");
 await r.controls("button").at(-1).props.onClick();await r.flush();const options=r.calls.find(c=>c[0]==="midi_surface_configure")[1].options;
 assert.equal(options.template,"strips");assert.deepEqual(options.output,{id:3,name:"LED"});assert.deepEqual(options.apps,["verified-app-key",null,null,null]);});
