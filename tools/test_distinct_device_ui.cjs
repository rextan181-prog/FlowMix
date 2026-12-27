// Source-level UI contract plus actual shared label helper with synthetic endpoints.
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const ts = require("typescript");
const root = path.join(__dirname, "..");
function read(file) {
  const alt = process.env.FLOWMIX_TEST_OVERLAY && path.join(process.env.FLOWMIX_TEST_OVERLAY, file);
  return fs.readFileSync(alt && fs.existsSync(alt) ? alt : path.join(root, file), "utf8");
}
const mod = {exports:{}};
vm.runInNewContext(ts.transpileModule(read("src/lib/i18n.ts"), {
  compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2020}
}).outputText,{exports:mod.exports,module:mod});
const {getDistinctDeviceDisplayLabels} = mod.exports;
const first={id:"synthetic-endpoint-id-a",name:"USB Headphones"};
const second={id:"synthetic-endpoint-id-b",name:"USB Headphones"};
test("same names/aliases are distinguishable without changing endpoint identities",()=>{
  for (const aliases of [{},{[first.id]:"Desk",[second.id]:"Desk"}]) {
    const labels=getDistinctDeviceDisplayLabels([first,second],aliases);
    assert.notEqual(labels.get(first.id),labels.get(second.id));
    assert.deepEqual([...labels.keys()].sort(),[first.id,second.id]);
    assert.ok(!labels.get(first.id).includes(first.id));
    assert.equal(labels.get(first.id),getDistinctDeviceDisplayLabels([second,first],aliases).get(first.id));
  }
});
const cases=[
  ["TrayFlyout",2,"dev","dev.id"],["HotkeysPanel",2,"d","d.id"],
  ["RoutingMatrixPanel",2,"dev","dev.id.toLowerCase()"],
  ["AutoScenesPanel",1,"dev","dev.id.toLowerCase()"]
];
for(const [component,count,id,value] of cases){
  test(component+" keeps endpoint value and uses shared distinct label in every output option",()=>{
    const source=read("src/components/"+component+".tsx");
    const ast=ts.createSourceFile(component+".tsx",source,ts.ScriptTarget.Latest,true,ts.ScriptKind.TSX);
    assert.equal(ast.parseDiagnostics.length,0);
    const selection=[];
    function walk(node){
      if(ts.isJsxElement(node)&&node.openingElement.tagName.getText(ast)==="option"){
        const attr=node.openingElement.attributes.properties.find(p=>ts.isJsxAttribute(p)&&p.name.getText(ast)==="value");
        if(attr?.initializer?.getText(ast)==="{"+value+"}") selection.push(node.getText(ast));
      }
      ts.forEachChild(node,walk);
    }
    walk(ast);
    assert.equal(selection.length,count);
    assert.ok(selection.every(text=>text.includes("outputLabels.get("+id+".id)")));
    assert.match(source,/const outputLabels = getDistinctDeviceDisplayLabels\(outputs, deviceAliases\)/);
  });
}
test("TrayMenu action identity remains raw, output choices wrap distinct labels",()=>{
  const text=read("src/components/TrayMenu.tsx");
  assert.match(text,/id: `output:\$\{d\.id\}`,\s*label: outputLabels\.get\(d\.id\)/);
  assert.match(text,/const outputLabels = getDistinctDeviceDisplayLabels\(outputs, aliases\)/);
  assert.match(text,/wrapLabels\s+empty=/);
  assert.match(text,/wrapLabels \? "whitespace-normal break-words"/);
});
test("routing matrix accessible names and duplicate heading do not lose discriminator",()=>{
  const text=read("src/components/RoutingMatrixPanel.tsx");
  assert.match(text,/aria-label=\{group\.app_name \+ .*outputLabels\.get\(dev\.id\)/);
  assert.match(text,/const shortName = collision \? fullName : getShortDeviceDisplayName/);
  assert.match(text,/collision \? "whitespace-normal break-words"/);
});
