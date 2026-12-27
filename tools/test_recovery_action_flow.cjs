const fs=require('node:fs'),path=require('node:path'),vm=require('node:vm'),test=require('node:test'),assert=require('node:assert/strict');
const deps=process.env.FLOWMIX_TEST_DEPS||path.join(__dirname,'..','node_modules'),ts=require(path.join(deps,'typescript')),React=require(path.join(deps,'react')),SSR=require(path.join(deps,'react-dom/server'));
function compile(file,customRequire,post=''){const m={exports:{}};vm.runInNewContext(ts.transpileModule(fs.readFileSync(path.join(__dirname,'..','src','components','recovery',file),'utf8')+post,{compilerOptions:{module:ts.ModuleKind.CommonJS,target:ts.ScriptTarget.ES2020,jsx:ts.JsxEmit.ReactJSX,esModuleInterop:true}}).outputText,{module:m,exports:m.exports,require:customRequire,performance});return m.exports}
const view=compile('recoveryReviewView.ts');const flow=compile('recoveryActionFlow.ts',id=>id==='./recoveryReviewView'?view:require(path.join(deps,id)));const {ReviewActionFlow,reviewContexts,validateProposal,decodeOutcome,contextKey}=flow;
const {ActionReviewCard}=compile('RecoveryJournalReadOnly.tsx',id=>id==='./recoveryReviewView'?view:id==='./recoveryActionFlow'?flow:require(path.join(deps,id)),'\nexport {ActionReviewCard};');
function bits(v){const d=new DataView(new ArrayBuffer(4));d.setFloat32(0,v);return d.getUint32(0)}
const native=v=>({kind:'volume_bits',value:bits(v)}),mute=v=>({kind:'mute',value:v});const label={application:'Discord',endpoint:'Headphones',discriminator:'PID 12 / #4'};
const row=(extra={})=>({source:'v2_exact',row_id:'exact-1',label,field:'volume',phase:'blocked',assessment:'user_confirmation_required',exact_verified:true,current:native(.0625),baseline:native(.36),terminal_committed:false,...extra});
const raw=(rows=[row()],extra={})=>({journal_revision:'12',storage:'healthy',observation:'ready',unresolved_count:rows.filter(r=>r.source==='v2_exact'&&!r.terminal_committed).length,review_actions_enabled:true,rows,...extra});
const context=()=>reviewContexts(raw(),'ready',true)[0];const ticket=(c=context(),extra={})=>({ticket_id:'ticket-1',expires_in_ms:20000,label:c.label,field:c.field,current:c.current,baseline:c.baseline,source:'v2_exact',action:c.action,journal_revision:c.revision,...extra});
const defer=()=>{let resolve,reject;const promise=new Promise((a,b)=>{resolve=a;reject=b});return {promise,resolve,reject}};
function rig(ctxOverride){let time=1000;const calls=[],states=[],p=defer(),c=defer();const machine=new ReviewActionFlow({prepare:args=>{calls.push(['prepare',args]);return p.promise},confirm:args=>{calls.push(['confirm',args]);return c.promise}},()=>time,s=>states.push(s));const ctx=ctxOverride||context();machine.setContexts([ctx],9000);return {machine,ctx,calls,states,p,c,time:v=>{time=v}}}
function render(state,lang='en',canConfirm=true){return SSR.renderToStaticMarkup(React.createElement(ActionReviewCard,{state,lang,now:1001,onConfirm:()=>{throw Error('SSR')},onCancel:()=>{throw Error('SSR')},canConfirm}))}
test('native capability fresh exact proof nonterminal only, legacy candidates never eligible',()=>{
 assert.equal(reviewContexts(raw(),'ready',true).length,1);for(const phase of ['prepared','owned','restoring','user_restore_intent','blocked'])assert.equal(reviewContexts(raw([row({phase})]),'ready',true).length,1);
 for(const extra of [{review_actions_enabled:false},{review_actions_enabled:undefined},{storage:'degraded_read_only'},{observation:'checking'},{unresolved_count:null}])assert.equal(reviewContexts(raw([row()],extra),'ready',true).length,0);
 for(const extra of [{exact_verified:false},{current:null},{assessment:'unknown_or_absent'},{assessment:'already_desired'},{phase:'resolved'},{phase:'superseded'},{current:native(.36)},{current:mute(false)}])assert.equal(reviewContexts(raw([row(extra)]),'ready',true).length,0);
 for(const freshness of ['stale','loading'])assert.equal(reviewContexts(raw(),freshness,true).length,0);assert.equal(reviewContexts(raw(),'ready',false).length,0);
 const hint={source:'legacy_hint',row_id:'old',application:'Discord',field:'volume',historical:{kind:'ui_volume_bits',value:bits(.5)},candidates:[{candidate_id:'known',label,current:native(.0625),exact_verified:true}]};assert.equal(reviewContexts(raw([hint]),'ready',true).length,0);
});
test('proposal strictly binds exact labels, revision, kind and values; TTL includes transport',()=>{
 const c=context();assert.equal(validateProposal(ticket(c),c,1000,1110).expiresAt,21000);
 for(const extra of [{ticket_id:''},{ticket_id:'x\n'},{source:'legacy_hint'},{field:'mute'},{journal_revision:'13'},{label:{...label,discriminator:'same pid new instance'}},{current:native(.063)},{baseline:native(.37)},{expires_in_ms:20001},{expires_in_ms:1.5}])assert.equal(validateProposal(ticket(c,extra),c,1000,1100),null);
 assert.equal(validateProposal(ticket(c,{expires_in_ms:100}),c,1000,1100),null);
});
test('prepare separate, double click sends one ticket only after explicit confirm',async()=>{
 const r=rig();const p=r.machine.prepare(r.ctx);void r.machine.prepare(r.ctx);assert.equal(r.calls.length,1);assert.deepEqual(JSON.parse(JSON.stringify(r.calls[0][1])),{rowId:'exact-1',candidateId:null,expectedRevision:'12'});
 r.p.resolve(ticket());await p;assert.equal(r.machine.snapshot.kind,'proposal');assert.equal(r.calls.length,1);
 const confirm=r.machine.confirm();await r.machine.confirm();assert.equal(r.calls.length,2);assert.deepEqual(JSON.parse(JSON.stringify(r.calls[1][1])),{ticketId:'ticket-1'});r.c.resolve({kind:'restored',value:r.ctx.baseline});await confirm;assert.equal(r.machine.snapshot.outcome,'confirmed');assert(!r.machine.canPrepare(r.ctx));
});
test('cancel while prepare unresolved prevents late proposal and concurrent replacement ticket',async()=>{
 const r=rig();const task=r.machine.prepare(r.ctx);r.machine.cancel();await r.machine.prepare(r.ctx);assert.equal(r.calls.length,1);r.p.resolve(ticket());await task;assert.equal(r.machine.snapshot.kind,'idle');await r.machine.confirm();assert.equal(r.calls.length,1);
});
test('refresh/focus invalidation discards pending and issued proposal with no write',async()=>{
 for(const during of [true,false]){const r=rig();const p=r.machine.prepare(r.ctx);if(during)r.machine.setContexts([],0);r.p.resolve(ticket());await p;if(!during)r.machine.setContexts([],0);await r.machine.confirm();assert.equal(r.machine.snapshot.outcome,'stale');assert.equal(r.calls.length,1);}
});
test('same app/revision different exact observed value invalidates ticket',async()=>{
 const r=rig();const p=r.machine.prepare(r.ctx);r.p.resolve(ticket());await p;const changed={...r.ctx,current:native(.16)};assert.notEqual(contextKey(r.ctx),contextKey(changed));r.machine.setContexts([changed],9000);await r.machine.confirm();assert.equal(r.calls.length,1);assert.equal(r.machine.snapshot.outcome,'stale');
});
test('expired proof blocks new review; issued ticket retains own lifetime; expired ticket cannot confirm',async()=>{
 const r=rig();r.time(9000);assert(!r.machine.canPrepare(r.ctx));await r.machine.prepare(r.ctx);assert.equal(r.calls.length,0);
 const q=rig();const p=q.machine.prepare(q.ctx);q.p.resolve(ticket());await p;q.time(10000);const c=q.machine.confirm();assert.equal(q.calls.length,2);q.c.resolve({kind:'already_desired',value:q.ctx.baseline});await c;assert.equal(q.machine.snapshot.outcome,'already');
 const s=rig();const pending=s.machine.prepare(s.ctx);s.p.resolve(ticket());await pending;s.time(21000);await s.machine.confirm();assert.equal(s.machine.snapshot.outcome,'expired');assert.equal(s.calls.length,1);
});
test('pending or transport loss stays uncertain; same context cannot repeat',async()=>{
 for(const fail of [false,true]){const r=rig(),p=r.machine.prepare(r.ctx);r.p.resolve(ticket());await p;const c=r.machine.confirm();r.machine.setContexts([],0);if(fail)r.c.reject(Error('transport lost'));else r.c.resolve({kind:'pending'});await c;assert.equal(r.machine.snapshot.outcome,'uncertain');r.machine.setContexts([r.ctx],18000);assert(!r.machine.canPrepare(r.ctx));assert.equal(r.calls.length,2);}
});
test('restored requires exact readback, already distinct, stale no success',()=>{
 const c=context();for(const result of [null,{}, {kind:'restored'}, {kind:'restored',value:native(.2)},{kind:'pending'},{kind:'already_desired',value:mute(true)}])assert.equal(decodeOutcome(result,c),'uncertain');assert.equal(decodeOutcome({kind:'restored',value:c.baseline},c),'confirmed');assert.equal(decodeOutcome({kind:'already_desired',value:c.baseline},c),'already');assert.equal(decodeOutcome({kind:'superseded'},c),'superseded');assert.equal(decodeOutcome({kind:'no_write'},c),'failed');
});
test('actual React confirmation is bilingual, compares current and target, disables stale, no confirm on pending or outcome',()=>{
 const c=context(),proposal=validateProposal(ticket(c),c,1000,1001);const en=render({kind:'proposal',proposal});assert.match(en,/25.0%/);assert.match(en,/60.0%/);assert.match(en,/Confirm this one change/);assert.match(en,/Cancel without changing audio/);assert.match(render({kind:'proposal',proposal},'ru',false),/disabled=""/);assert.match(render({kind:'proposal',proposal},'ru'),/Подтвердить только это изменение/);
 const pending=render({kind:'confirming',proposal});assert.doesNotMatch(pending,/Confirm this one change|Cancel without/);assert.match(pending,/Waiting for verified completion/);
 for(const outcome of ['uncertain','failed','stale','expired','superseded'])assert.doesNotMatch(render({kind:'outcome',outcome,context:c}),/Recorded value restored and verified|Confirm this one change/);assert.match(render({kind:'outcome',outcome:'confirmed',context:c}),/Recorded value restored and verified/);
});

test('new fresh sample with identical values invalidates old ticket even if loading render was batched',async()=>{
 for(const during of [true,false]){const r=rig();const p=r.machine.prepare(r.ctx);if(during)r.machine.setContexts([r.ctx],18000);r.p.resolve(ticket());await p;if(!during)r.machine.setContexts([r.ctx],18000);await r.machine.confirm();assert.equal(r.machine.snapshot.outcome,'stale');assert.equal(r.calls.length,1);}
});

test('acknowledge requires exact current and matching equal/different assessment; no legacy or contradictory action',()=>{
 const equal=reviewContexts(raw([row({assessment:'already_desired',current:native(.36)})]),'ready',true)[0];
 const different=reviewContexts(raw([row({assessment:'different_live'})]),'ready',true)[0];
 assert.equal(equal.action,'acknowledge_current');assert.equal(different.action,'acknowledge_current');assert.equal(context().action,'restore');
 assert.equal(reviewContexts(raw([row({assessment:'different_live',current:native(.36)})]),'ready',true).length,0);
 assert.equal(reviewContexts(raw([row({assessment:'already_desired'})]),'ready',true).length,0);
 assert.notEqual(contextKey(different),contextKey(context()));
 assert.equal(validateProposal(ticket(different,{action:'restore'}),different,1000,1001),null);
 assert.equal(validateProposal(ticket(context(),{action:'acknowledge_current'}),context(),1000,1001),null);
});
test('acknowledgment exact action prepares then confirms opaque ticket exactly once, never implies restore',async()=>{
 for(const rowOverrides of [{assessment:'already_desired',current:native(.36)},{assessment:'different_live'}]){
  const ctx=reviewContexts(raw([row(rowOverrides)]),'ready',true)[0],r=rig(ctx);const p=r.machine.prepare(ctx);r.p.resolve(ticket(ctx));await p;assert.equal(r.calls.length,1);assert.equal(r.machine.snapshot.kind,'proposal');
  const c=r.machine.confirm();await r.machine.confirm();assert.equal(r.calls.length,2);assert.deepEqual(JSON.parse(JSON.stringify(r.calls[1][1])),{ticketId:'ticket-1'});
  r.c.resolve(rowOverrides.assessment==='already_desired'?{kind:'already_desired',value:ctx.baseline}:{kind:'superseded',reason:'durable_acknowledged_no_native_write',value:ctx.current});await c;
  assert.equal(r.machine.snapshot.outcome,rowOverrides.assessment==='already_desired'?'already':'acknowledged_verified');
 }
});
test('acknowledgment durable no-write distinct from post-ack readback and restore supersession',()=>{
 const ctx=reviewContexts(raw([row({assessment:'different_live'})]),'ready',true)[0];
 assert.equal(decodeOutcome({kind:'superseded',reason:'durable_acknowledged_no_native_write',value:ctx.current},ctx),'acknowledged_verified');
 for(const value of [undefined,native(.25),mute(true)])assert.equal(decodeOutcome({kind:'superseded',reason:'durable_acknowledged_no_native_write',value},ctx),'acknowledged');
 assert.equal(decodeOutcome({kind:'superseded',reason:'race'},ctx),'uncertain');assert.equal(decodeOutcome({kind:'restored',value:ctx.baseline},ctx),'uncertain');
 assert.equal(decodeOutcome({kind:'superseded',reason:'durable_acknowledged_no_native_write'},context()),'superseded');
});
test('acknowledgment current or action change invalidates ticket without confirmation',async()=>{
 const ctx=reviewContexts(raw([row({assessment:'different_live'})]),'ready',true)[0];
 for(const changed of [{...ctx,current:native(.16)},context()]){const r=rig(ctx);const p=r.machine.prepare(ctx);r.p.resolve(ticket(ctx));await p;r.machine.setContexts([changed],9000);await r.machine.confirm();assert.equal(r.machine.snapshot.outcome,'stale');assert.equal(r.calls.length,1);}
});
test('actual React acknowledgment compares values, labels explicit no-write, no false verified claim',()=>{
 const ctx=reviewContexts(raw([row({assessment:'different_live'})]),'ready',true)[0],proposal=validateProposal(ticket(ctx),ctx,1000,1001);
 const en=render({kind:'proposal',proposal});assert.match(en,/25.0%/);assert.match(en,/60.0%/);assert.match(en,/Recorded value \(will not be applied\)/);assert.match(en,/Confirm: keep current and mark reviewed/);assert.doesNotMatch(en,/Confirm this one change/);assert.match(render({kind:'proposal',proposal},'ru'),/Подтвердить: сохранить текущее/);
 const unknown=render({kind:'outcome',outcome:'acknowledged',context:ctx});assert.match(unknown,/FlowMix made no audio write/);assert.match(unknown,/not verified/);assert.doesNotMatch(unknown,/restored and verified/);
 const verified=render({kind:'outcome',outcome:'acknowledged_verified',context:ctx});assert.match(verified,/reviewed current value was verified again/);assert.doesNotMatch(verified,/restored and verified/);
});
