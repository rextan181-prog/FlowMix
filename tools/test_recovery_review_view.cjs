const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),test=require('node:test'),assert=require('node:assert/strict');
const deps=process.env.FLOWMIX_TEST_DEPS||path.join(__dirname,'..','node_modules'),ts=require(path.join(deps,'typescript')),React=require(path.join(deps,'react')),SSR=require(path.join(deps,'react-dom/server'));
function compile(file,customRequire){const m={exports:{}};vm.runInNewContext(ts.transpileModule(fs.readFileSync(path.join(__dirname,'..','src','components','recovery',file),'utf8'),{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2020,jsx:ts.JsxEmit.ReactJSX,esModuleInterop:true}}).outputText,{module:m,exports:m.exports,require:customRequire,performance});return m.exports}
const view=compile('recoveryReviewView.ts');const {canonicalScalar,parseValue,formatValue,parseSnapshot,buildReadOnlyRecoveryView}=view;
const action=compile('recoveryActionFlow.ts',id=>id==='./recoveryReviewView'?view:require(path.join(deps,id)));
const {RecoveryJournalReadOnly}=compile('RecoveryJournalReadOnly.tsx',id=>id==='./recoveryReviewView'?view:id==='./recoveryActionFlow'?action:require(path.join(deps,id)));
function bits(v){const d=new DataView(new ArrayBuffer(4));d.setFloat32(0,v);return d.getUint32(0)}
const native=v=>({kind:'volume_bits',value:bits(v)}),legacy=v=>({kind:'ui_volume_bits',value:bits(v)}),mute=v=>({kind:'mute',value:v});
const label=(application='Discord',endpoint='Headphones',discriminator='#01')=>({application,endpoint,discriminator});
const exact=(overrides={})=>({source:'v2_exact',row_id:'exact-1',label:label(),field:'volume',phase:'blocked',assessment:'user_confirmation_required',exact_verified:true,current:native(.0625),baseline:native(.36),terminal_committed:false,...overrides});
const hint=(overrides={})=>({source:'legacy_hint',row_id:'hint-1',application:'Music',field:'volume',historical:legacy(.5),candidates:[],...overrides});
const snapshot=(rows=[],overrides={})=>({journal_revision:'12',storage:'healthy',observation:'ready',unresolved_count:rows.filter(r=>r.source==='v2_exact'&&!r.terminal_committed).length,rows,...overrides});
function render(raw,lang='en',freshness='ready'){return SSR.renderToStaticMarkup(React.createElement(RecoveryJournalReadOnly,{raw,lang,freshness,onRefresh:()=>{throw Error('SSR must not call refresh')}}))}
test('native volume uses sqrt perceptual scale; legacy UI volume remains direct and mute distinct',()=>{
 assert.equal(formatValue(native(.25),'en').text,'50.0%');assert.equal(formatValue(legacy(.25),'en').text,'25.0%');assert.equal(formatValue(native(.25),'ru').text,'50,0%');assert.notEqual(formatValue(mute(true),'en').text,formatValue(native(0),'en').text);assert.equal(formatValue(mute(false),'ru').text,'Звук включён');assert.match(formatValue(native(.25),'en').details,/0\.250000000/);
});
test('strict native bits reject negative zero, invalid numbers and mismatched field',()=>{
 for(const val of [bits(-0),bits(-.1),bits(1.1),bits(Infinity),bits(NaN),-1,2**32,1.5,'1',null])assert.equal(canonicalScalar(val),null);
 assert.equal(canonicalScalar(bits(0)),0);assert.equal(canonicalScalar(bits(1)),1);assert.equal(parseValue(mute(true),'volume'),null);assert.equal(parseValue(legacy(.2),'volume',false),null);assert.equal(parseValue(native(.2),'volume',true),null);assert.equal(parseValue({kind:'mute',value:'true'},'mute'),null);
});
test('missing, corrupt, degraded and stale journal keep persistent warning and unknown count',()=>{
 for(const raw of [null,{},snapshot([], {journal_revision:'bad'}),snapshot([],{unresolved_count:-1}),snapshot([exact()],{unresolved_count:0})]){const v=buildReadOnlyRecoveryView(raw,'en');assert.equal(v.warning,true);assert.equal(v.count,null);assert.equal(v.restoreActionsEnabled,false)}
 const degraded=buildReadOnlyRecoveryView(snapshot([exact()],{storage:'degraded_read_only'}),'ru');assert(degraded.warning);assert(!degraded.healthy);assert.match(degraded.title,/только для чтения/);
 const stale=buildReadOnlyRecoveryView(snapshot([exact()],{archive:{state:'preserved',source_count:1,legacy_hint_count:2}}),'en','stale');assert(stale.warning);assert.equal(stale.count,null);assert.equal(stale.archiveNote,null);assert.equal(stale.rows[0].current,null);
 const unavailable=buildReadOnlyRecoveryView(snapshot([exact()],{storage:'unavailable',observation:'unavailable',unresolved_count:null}),'en');assert(unavailable.warning);assert.equal(unavailable.rows[0].current,null);
});
test('healthy zero exact unresolved keeps historical banner without inflating exact count',()=>{
 const v=buildReadOnlyRecoveryView(snapshot([hint()],{archive:{state:'preserved',source_count:1,legacy_hint_count:1}}),'en');assert.equal(v.warning,true);assert.equal(v.count,0);assert.match(v.archiveNote,/Historical archive preserved/);assert.equal(v.rows[0].target.text,'50.0%');assert.equal(v.rows[0].current,null);
});
test('same app name with replacement session or absent identity cannot display invented current',()=>{
 for(const r of [exact({exact_verified:false}),exact({current:null}),exact({assessment:'unknown_or_absent'}),exact({current:mute(true)})]){const v=buildReadOnlyRecoveryView(snapshot([r]),'en');assert(v.warning);assert.equal(v.rows[0].current,null);assert.match(v.rows[0].note,/unavailable/);assert.equal(v.rows[0].canOfferReview,false)}
 const v=buildReadOnlyRecoveryView(snapshot([exact()],{observation:'checking'}),'en');assert.equal(v.rows[0].current,null);assert.match(v.description,/cannot be verified/);
});
test('exact current and baseline separate, field independent, no restore action even eligible',()=>{
 const r1=exact(),r2=exact({row_id:'mute-1',field:'mute',current:mute(false),baseline:mute(true)}),v=buildReadOnlyRecoveryView(snapshot([r1,r2]),'en');assert.equal(v.count,2);assert.equal(v.rows[0].current.text,'25.0%');assert.equal(v.rows[0].target.text,'60.0%');assert.equal(v.rows[1].current.text,'Sound enabled');assert.equal(v.rows[1].target.text,'Muted');assert(v.rows.every(r=>!r.canOfferReview));assert.equal(v.restoreActionsEnabled,false);
});
test('equal readback is not durable restoration; different live value remains read-only',()=>{
 const same=exact({assessment:'already_desired',current:native(.36)}),different=exact({row_id:'diff',assessment:'different_live',current:native(.9)});const v=buildReadOnlyRecoveryView(snapshot([same,different]),'en');assert.match(v.rows[0].note,/completion is not confirmed/);assert.match(v.rows[1].note,/will not be overwritten/);assert.doesNotMatch(JSON.stringify(v),/Restored and verified/);
});
test('legacy multiple candidates stay distinct, unverified discarded, none selected',()=>{
 const c1={candidate_id:'opaque-1',label:label('Music','Speakers','#A17D'),current:native(.1225),exact_verified:true};const c2={candidate_id:'opaque-2',label:label('Music','Headphones','#D993'),current:native(.6724),exact_verified:true};const bad={candidate_id:'opaque-3',label:label('Music','Headphones','#BAD'),current:native(.5),exact_verified:false};const r=hint({candidates:[c1,c2,bad]}),v=buildReadOnlyRecoveryView(snapshot([r]),'en');assert.equal(v.rows[0].candidates.length,2);assert.notEqual(v.rows[0].candidates[0].title,v.rows[0].candidates[1].title);assert.equal(v.rows[0].canOfferReview,false);assert(!('selected' in v.rows[0]));assert.equal(parseSnapshot(snapshot([hint({candidates:[c1,c1]})])),null);
});
test('invalid/duplicate row identifiers and mismatched recorded field fail closed',()=>{
 assert.equal(parseSnapshot(snapshot([exact(),exact()])),null);assert.equal(parseSnapshot(snapshot([exact({baseline:mute(true)})])),null);assert.equal(parseSnapshot(snapshot([hint({historical:native(.5)})])),null);
 assert.equal(parseSnapshot(snapshot([], {journal_revision:'18446744073709551616'})),null);
});
test('pause statement is explicitly backend-confirmed, never inferred from degraded state',()=>{
 const no=buildReadOnlyRecoveryView(snapshot([],{storage:'degraded_read_only'}),'en');assert.doesNotMatch(no.description,/adjustments are paused/);
 const yes=buildReadOnlyRecoveryView(snapshot([],{storage:'degraded_read_only',automation_paused:true}),'en');assert.match(yes.description,/adjustments are paused/);
});
test('actual React SSR renders bilingual warning, unknown current, escaped labels; exposes read-only refresh only',()=>{
 const unsafe=exact({label:label('<img src=x onerror=alert(1)>','Devices','#01'),exact_verified:false});const html=render(snapshot([unsafe]),'ru');assert.match(html,/role="alert"/);assert.match(html,/Текущее значение/);assert.match(html,/Неизвестно/);assert.match(html,/&lt;img/);assert.doesNotMatch(html,/<img|type="radio"|Подтвердить|Восстановить записанное/);assert.match(html,/Обновить журнал/);
 const english=render(snapshot([exact(),hint()]));assert.match(english,/Current verified/);assert.match(english,/Historical hint/);assert.match(english,/Read-only review/);assert.doesNotMatch(english,/Confirm this one change|Restore recorded setting/);
});
test('row pagination limits initial rendering while preserving total count and warning',()=>{
 const many=Array.from({length:101},(_,i)=>exact({row_id:`r${i}`,label:label('App','Device',`#${i}`)}));const html=render(snapshot(many));assert.match(html,/101 settings need review/);assert.match(html,/Exact journal records \(101\)/);assert.match(html,/1\/3/);assert.match(html,/Next/);assert(!html.includes('#100'));assert(html.includes('#49'));
});
test('persistent legacy archive and unsupported automation targets warn even without exact unresolved rows',()=>{
 const archive={state:'preserved',source_count:2,legacy_hint_count:0};
 assert.equal(buildReadOnlyRecoveryView(snapshot([],{archive}),'en').warning,true);
 const unsupported=snapshot([],{automation_paused:true,unsupported_scope_count:3});
 const model=buildReadOnlyRecoveryView(unsupported,'en');
 assert.equal(model.warning,true);
 assert.match(model.description,/Unverified temporary targets: 3/);
 assert.equal(model.restoreActionsEnabled,false);
});
