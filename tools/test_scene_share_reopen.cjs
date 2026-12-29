const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const ts = require('typescript');
const root = path.join(__dirname, '..');

function load(file, deps = {}) {
  const mod = {exports: {}};
  const source = fs.readFileSync(path.join(root, file), 'utf8');
  const js = ts.transpileModule(source, {compilerOptions: {
    target: ts.ScriptTarget.ES2020, module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX
  }}).outputText;
  vm.runInNewContext(js, {
    module: mod, exports: mod.exports, Blob, CompressionStream, DecompressionStream,
    TextEncoder, TextDecoder, btoa, atob, Uint8Array, Error,
    require: name => {
      if (!(name in deps)) throw new Error('Unexpected import: ' + name);
      return deps[name];
    },
  });
  return mod.exports;
}
const scene = load('src/lib/sceneCode.ts');
const i18n = load('src/lib/i18n.ts');
const jsx = (type, props, key) => ({type, props, key});
function find(node, predicate) {
  if (!node || typeof node !== 'object') return;
  if (Array.isArray(node)) {
    for (const child of node) { const result = find(child, predicate); if (result) return result; }
  } else {
    return predicate(node) ? node : find(node.props?.children, predicate);
  }
}

// Minimal hook/effect scheduler: executes real component and handlers, preserves
// hook state across renders and honors dependency cleanup and keyed unmount.
function fixture(decode = scene.decodeSceneText, performImport = async () => {}) {
  let slot, child, outer = {hooks: []}, props, tree, dirty = true;
  const calls = [];
  function hook() { return slot.cursor++; }
  const React = {
    useState(value) {
      const i = hook(), current = slot;
      if (!(i in current.hooks)) current.hooks[i] = {value: typeof value === 'function' ? value() : value};
      return [current.hooks[i].value, next => {
        if (current.dead) return;
        const old = current.hooks[i].value;
        const value = typeof next === 'function' ? next(old) : next;
        if (!Object.is(old, value)) { current.hooks[i].value = value; dirty = true; }
      }];
    },
    useRef(value) {
      const i = hook();
      return slot.hooks[i] ??= {current: value};
    },
    useEffect(effect, deps) {
      const current = slot, i = hook(), old = current.hooks[i];
      if (!old || !deps || !old.deps || deps.length !== old.deps.length || deps.some((d,j) => !Object.is(d,old.deps[j]))) {
        current.pending.push(() => {
          old?.cleanup?.();
          current.hooks[i] = {deps, cleanup: effect()};
        });
      }
    },
  };
  React.useLayoutEffect = React.useEffect;
  const {SceneShareModal} = load('src/components/SceneShareModal.tsx', {
    react: React, 'react/jsx-runtime': {jsx, jsxs: jsx},
    '../lib/appearance': {installDialogFocus: () => () => {}},
    '@tauri-apps/api/core': {invoke: () => { throw Error('unexpected IPC'); }},
    'lucide-react': new Proxy({}, {get: (_, key) => String(key)}),
    '../lib/i18n': i18n, '../lib/sceneCode': {...scene, decodeSceneText: decode},
  });
  function unmount(instance) {
    if (!instance) return;
    instance.dead = true;
    for (const h of instance.hooks) h?.cleanup?.();
  }
  function render(instance, Component, p) {
    slot = instance; slot.cursor = 0; slot.pending = [];
    return Component(p);
  }
  function flush() {
    for (let cycles = 0; dirty; cycles++) {
      assert(cycles < 20, 'effect render loop');
      dirty = false;
      tree = render(outer, SceneShareModal, props);
      if (tree && typeof tree.type === 'function') {
        if (!child || child.type !== tree.type || child.key !== tree.key) {
          unmount(child);
          child = {hooks: [], type: tree.type, key: tree.key};
        }
        tree = render(child, tree.type, tree.props);
      } else {
        unmount(child); child = null;
      }
      for (const cb of outer.pending) cb();
      for (const cb of child?.pending ?? []) cb();
    }
  }
  const close = () => { props = {...props, open: false, initialTab: 'share', initialImportText: null}; dirty = true; };
  props = {open:false,language:'en',initialTab:'share',initialImportText:null,activeSceneName:null,
    onExport: async () => {throw Error('unexpected export');}, onImport: async json => {calls.push(JSON.parse(json)); await performImport(json);}, onClose:close};
  const open = text => {props = {...props, open:true, initialTab:'import', initialImportText:text}; dirty = true; flush();};
  const settle = async () => {
    for (let i=0;i<8;i++) {await new Promise(r=>setTimeout(r,5)); flush();}
  };
  const button = () => find(tree, n => n.type==='button' && n.props.children===i18n.t('en','importApply'));
  const closeButton = () => find(tree, n => n.type==='button' && n.props['aria-label']==='Close');
  const input = () => find(tree, n => n.type==='textarea');
  const name = expected => Boolean(find(tree,n=>n.type==='div' && n.props.children===expected));
  return {calls,open,settle,flush,button,closeButton,input,name,close,
    edit(text) {input().props.onChange({target:{value:text}});flush();},
    file(file) {find(tree,n=>n.type==='input'&&n.props.type==='file').props.onChange({target:{files:[file],value:'fixture'}});flush();}};
}
const raw = name => JSON.stringify({name, app_settings:[{app_key:'music.exe',app_name:'Music',volume:.4}]});
test('cold file preview, X cancellation, byte-identical warm file restores preview and only explicit apply imports', async () => {
  const f = fixture();
  const code = await scene.encodeSceneCode(raw('FlowMix VM QA B'));
  const text = 'FlowMix scene: FlowMix VM QA B\r\n'+code+'\r\n';
  f.open(text); await f.settle();
  assert.equal(f.input().props.value,text);
  assert(f.name('FlowMix VM QA B'));
  assert.equal(f.button().props.disabled,false);
  f.closeButton().props.onClick();f.flush();
  assert.equal(f.calls.length,0);
  f.open(text);await f.settle();
  assert.equal(f.input().props.value,text);
  assert(f.name('FlowMix VM QA B'),'warm identical file must render its preview');
  assert.equal(f.button().props.disabled,false);
  assert.equal(f.calls.length,0,'opening/previewing is not importing');
  f.button().props.onClick();await f.settle();
  assert.equal(f.calls.length,1);
  assert.equal(f.calls[0].name,'FlowMix VM QA B');
});
test('pending decode does not enable stale preview after text edit; late first decode cannot replace latest', async () => {
  const pending = [];
  const f = fixture(text => new Promise(resolve=>pending.push({text,resolve})));
  f.open(raw('First'));assert.equal(f.button().props.disabled,true);
  pending.shift().resolve(await scene.decodeSceneText(raw('First')));await f.settle();
  assert(f.name('First'));
  f.edit(raw('Second'));assert.equal(f.button().props.disabled,true);
  f.edit(raw('Third'));assert.equal(f.button().props.disabled,true);
  const second=pending.find(p=>p.text===raw('Second')), third=pending.find(p=>p.text===raw('Third'));
  third.resolve(await scene.decodeSceneText(third.text));await f.settle();assert(f.name('Third'));
  second.resolve(await scene.decodeSceneText(second.text));await f.settle();assert(f.name('Third'));assert(!f.name('Second'));
  assert.equal(f.calls.length,0);
});
test('closing pending decode and reopening ignores old result, even for the same file text', async () => {
  const pending=[];
  const f=fixture(text=>new Promise((resolve,reject)=>pending.push({text,resolve,reject})));
  f.open(raw('Same'));const first=pending.shift();
  f.closeButton().props.onClick();f.flush();
  f.open(raw('Same'));const latest=pending.shift();assert(latest);
  first.reject(Error('old failed decode'));await f.settle();
  assert.equal(f.button().props.disabled,true);assert(!f.name('Same'));
  latest.resolve(await scene.decodeSceneText(latest.text));await f.settle();
  assert(f.name('Same'));assert.equal(f.button().props.disabled,false);assert.equal(f.calls.length,0);
});
test('delayed file-picker read cannot replace a newer pasted scene or another dialog', async () => {
  const f=fixture();f.open(raw('Existing'));await f.settle();
  let resolve;f.file({size:100,text:()=>new Promise(r=>resolve=r)});
  f.edit(raw('Pasted'));await f.settle();resolve(raw('Old file'));await f.settle();
  assert(f.name('Pasted'));assert(!f.name('Old file'));
  f.file({size:100,text:()=>new Promise(r=>resolve=r)});
  f.closeButton().props.onClick();f.flush();f.open(raw('Reopened'));await f.settle();
  resolve(raw('Old dialog file'));await f.settle();
  assert(f.name('Reopened'));assert.equal(f.calls.length,0);
});

test('a rejected current decode cannot keep an earlier valid apply enabled', async () => {
  const f=fixture();f.open(raw('Previous'));await f.settle();
  assert.equal(f.button().props.disabled,false);
  f.edit('invalid scene');assert.equal(f.button().props.disabled,true);
  await f.settle();assert(!f.name('Previous'));assert.equal(f.button().props.disabled,true);assert.equal(f.calls.length,0);
});
test('old explicitly confirmed import completion cannot close a new session', async () => {
  let finish;
  const f=fixture(scene.decodeSceneText,()=>new Promise(r=>finish=r));
  f.open(raw('Confirmed'));await f.settle();f.button().props.onClick();f.flush();
  assert.equal(f.calls.length,1);assert.equal(f.button().props.disabled,true);
  f.closeButton().props.onClick();f.flush();
  f.open(raw('Next'));await f.settle();assert(f.name('Next'));
  finish();await f.settle();assert(f.name('Next'));assert.equal(f.calls.length,1);
});
