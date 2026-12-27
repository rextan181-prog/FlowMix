//! Experimental native recovery runtime. Actual activation is limited to
//! recovery-v2-native QA feature until controlled Windows VM/audio gate.
use crate::recovery_registry::{Candidate,EndpointInput,Registry};
use recovery_v2::{
    bridge::{NativeMailbox,MtaNativeIo},
    effects::{Scheduler,State},
    schema::{Entry,Field,NativeValue,Scope},
    policy::{assess,Assessment,Observation,Outcome,ReviewAction},
    store::Loaded,
    worker::{Job,Pending,Reply,ReviewProposal,Worker,WorkerFault},
};
use serde_json::{json,Value};
use sha2::{Digest,Sha256};
use std::{
    collections::{BTreeMap,BTreeSet},path::PathBuf,
    sync::{Arc,atomic::{AtomicBool,AtomicUsize,Ordering}},time::{Duration,Instant},
};
use windows::core::GUID;
use windows::Win32::System::Com::CoCreateGuid;
pub(crate) type SharedReview=Arc<parking_lot::Mutex<Value>>;
pub(crate) fn unavailable_review()->Value{
    json!({"journal_revision":null,"storage":"unavailable","observation":"unavailable","unresolved_count":null,"rows":[],"archive":{"state":"unavailable","source_count":0,"legacy_hint_count":0},"automation_paused":true,"unsupported_scope_count":0,"review_actions_enabled":false})
}
fn clean(s:&str)->String{
    let text:String=s.chars().filter(|c|!c.is_control()).take(200).collect();
    if text.is_empty(){"Unknown".into()}else{text}
}
fn digest<T:serde::Serialize>(value:&T)->String{
    let raw=serde_json::to_vec(value).unwrap_or_default();
    let d=Sha256::digest(raw);
    d.iter().map(|b|format!("{b:02x}")).collect()
}
const SAMPLE_MAX:usize=32;
const SAMPLE_TTL:Duration=Duration::from_secs(8);
pub(crate) type ReviewReply=tokio::sync::oneshot::Sender<Result<Value,String>>;
struct ReviewSamples {
    revision:u64,
    sampled_at:Instant,
    values:BTreeMap<Scope,Observation>,
}
impl ReviewSamples {
    fn fresh(&self,revision:u64)->bool{self.revision==revision&&self.sampled_at.elapsed()<SAMPLE_TTL}
}
struct UiTicket{
    id:String,
    proposal:ReviewProposal,
    expires:Instant,
    prior_epoch:u64,
}
enum ReviewKind{
    Refresh,
    Prepare{scope:Scope,revision:u64,current:NativeValue,baseline:NativeValue,prior_epoch:u64,action:ReviewAction},
    Confirm{scope:Scope,baseline:NativeValue,current:NativeValue,prior_epoch:u64,action:ReviewAction},
}
struct ReviewFlight{
    kind:ReviewKind,
    pending:Pending,
    reply:ReviewReply,
}
fn entry_needs_review(entry:&Entry,run:&str,review:&BTreeSet<Scope>)->bool{
    !entry.phase.terminal()&&(entry.stamp.run!=run||review.contains(&entry.scope)||entry.phase==recovery_v2::schema::Phase::Blocked)
}
fn scope_label(scope:&Scope)->Value{
    let key=&scope.session;
    let label=std::path::Path::new(&key.image_identity).file_name().and_then(|s|s.to_str()).unwrap_or("Unknown");
    let id=digest(scope);
    json!({"application":clean(label),"endpoint":clean(&key.endpoint_id),"discriminator":format!("PID {} / {}",key.pid,&id[..12])})
}
fn observed_change_supersedes(state:State,owned:Option<(NativeValue,NativeValue)>,current:Option<NativeValue>)->bool{
    // A prior unresolved review has no live lease. An ambiguous foreign
    // callback may be for the peer field; do not erase its historical evidence.
    state!=State::ReviewRequired&&owned.is_some_and(|(last,_)|current.is_some_and(|v|v!=last))
}
/// A held scope whose callback generation is unavailable is not eligible for persistent auto writes.
fn persistent_auto_gate(generation:Option<u64>,state:State)->bool{
    generation.is_some()&&state==State::Idle
}
fn assessment(value:Assessment)->&'static str{
    match value{
        Assessment::Terminal=>"terminal",
        Assessment::UnknownOrAbsent=>"unknown_or_absent",
        Assessment::AlreadyDesired=>"already_desired",
        Assessment::DifferentLive=>"different_live",
        Assessment::UserConfirmationRequired=>"user_confirmation_required",
    }
}
#[allow(clippy::too_many_arguments)]
fn review_value(loaded:Option<&Loaded>,run:&str,review:&BTreeSet<Scope>,native_ready:bool,paused:bool,temp_archives:usize,unsupported:usize,samples:Option<&ReviewSamples>)->Value{
    let Some(loaded)=loaded else{return unavailable_review();};
    let snap=loaded.snapshot();
    let mut rows=Vec::new();let mut count=0usize;
    let healthy=matches!(loaded,Loaded::Ready{..});
    let samples=samples.filter(|s|healthy&&native_ready&&s.fresh(snap.revision));
    let mut actions_enabled=false;
    for entry in &snap.entries{
        if !entry_needs_review(entry,run,review){continue;}
        count+=1;
        if rows.len()>=8192{continue;}
        let sample=samples.and_then(|s|s.values.get(&entry.scope));
        let decision=assess(entry,sample);
        if matches!(decision,Assessment::UserConfirmationRequired|Assessment::AlreadyDesired|Assessment::DifferentLive)&&sample.is_some(){actions_enabled=true;}
        rows.push(json!({"source":"v2_exact","row_id":digest(&entry.scope),"label":scope_label(&entry.scope),"field":entry.scope.field,"phase":entry.phase,"assessment":assessment(decision),"exact_verified":sample.is_some(),"current":sample.map(Observation::value),"baseline":entry.desired,"terminal_committed":false}));
    }
    for hint in &snap.legacy{
        if rows.len()>=8192{break;}
        // Legacy application-level archive is read-only even with a matching
        // new app. No candidate-selection/restore command this milestone.
        rows.push(json!({"source":"legacy_hint","row_id":digest(hint),"application":clean(&hint.app_key),"field":hint.desired_ui.field(),"historical":hint.desired_ui,"candidates":[]}));
    }
    let archive=match &snap.migration_digest{
        Some(d)=>json!({"state":"preserved","source_count":1+temp_archives,"legacy_hint_count":snap.legacy.len(),"digest_prefix":d.chars().take(12).collect::<String>()}),
        None=>json!({"state":if temp_archives>0{"preserved"}else{"none"},"source_count":temp_archives,"legacy_hint_count":0}),
    };
    json!({"journal_revision":snap.revision.to_string(),"storage":if healthy{"healthy"}else{"degraded_read_only"},"observation":if native_ready{"ready"}else{"checking"},"unresolved_count":count,"rows":rows,"archive":archive,"automation_paused":paused,"unsupported_scope_count":unsupported,"review_actions_enabled":actions_enabled})
}
pub(crate) struct RecoveryRuntime{
    registry:Registry,
    worker:Option<Worker>,
    mailbox:Option<NativeMailbox>,
    temp_archives:Arc<AtomicUsize>,
    scheduler:Scheduler,
    run:String,
    next_epoch:u64,
    gains:BTreeMap<Scope,u64>,
    solo_targets:BTreeMap<Scope,u64>,
    solo_apps:BTreeSet<String>,
    raw_solo_candidates:Vec<(String,String,String,Option<usize>)>,
    unverified_gain:usize,
    unverified_solo:usize,
    generations:BTreeMap<Scope,u64>,
    manually_accepted:BTreeSet<Scope>,
    loaded:Option<Loaded>,
    review_pending:Option<Pending>,
    review_pending_absence:BTreeSet<Scope>,
    review_samples:Option<ReviewSamples>,
    review_ticket:Option<UiTicket>,
    review_flight:Option<ReviewFlight>,
    next_review_at:Instant,
    shared:SharedReview,
    stopping:bool,
    failed:bool,
}
impl RecoveryRuntime{
    pub fn new(root:PathBuf,dirty:Arc<AtomicBool>,shared:SharedReview,endpoint_notifications_valid:bool)->Self{
        let guid=unsafe{CoCreateGuid()}.ok();let run=guid.map_or_else(||"unavailable-run".into(),|g|format!("{g:?}"));
        let worker=guid.and_then(|_|Worker::spawn_disk_with_archive_count(root,run.clone(),Duration::from_secs(2)).ok());
        let (worker,mailbox,temp_archives)=worker.map_or_else(||(None,None,Arc::new(AtomicUsize::new(0))),|(w,m,c)|(Some(w),Some(m),c));
        Self{registry:Registry::new(run.clone(),dirty,endpoint_notifications_valid),failed:worker.is_none(),worker,mailbox,temp_archives,scheduler:Scheduler::default(),run,next_epoch:0,gains:BTreeMap::new(),solo_targets:BTreeMap::new(),solo_apps:BTreeSet::new(),raw_solo_candidates:Vec::new(),unverified_gain:0,unverified_solo:0,generations:BTreeMap::new(),manually_accepted:BTreeSet::new(),loaded:None,review_pending:None,review_pending_absence:BTreeSet::new(),review_samples:None,review_ticket:None,review_flight:None,next_review_at:Instant::now(),shared,stopping:false}
    }
    fn epoch(&mut self)->Option<u64>{
        self.next_epoch=self.next_epoch.checked_add(1)?;
        Some(self.next_epoch)
    }
    fn storage_ready(&self)->bool{matches!(self.loaded,Some(Loaded::Ready{..}))&&!self.failed}
    pub fn allow_automatic_profile(&self)->bool{
        self.storage_ready()&&self.registry.complete()&&self.temp_archives.load(Ordering::Acquire)==0&&!self.scheduler.review_required()&&self.loaded.as_ref().is_some_and(|e|{
            let snap=e.snapshot();
            snap.legacy.is_empty()&&!snap.entries.iter().any(|entry|!entry.phase.terminal()&&entry.stamp.run!=self.run)
        })
    }
    fn allow_scope(&self,scope:&Scope)->bool{
        if self.stopping||!self.storage_ready(){return false;}
        if self.temp_archives.load(Ordering::Acquire)>0&&!self.manually_accepted.contains(scope){return false;}
        let Some(snap)=self.loaded.as_ref().map(Loaded::snapshot)else{return false;};
        if snap.get(scope).is_some_and(|e|e.stamp.run!=self.run&&!e.phase.terminal())&&!self.manually_accepted.contains(scope){return false;}
        let app=self.registry.app_key(scope);
        !app.is_some_and(|app|snap.legacy.iter().any(|h|h.app_key==app&&h.desired_ui.field()==scope.field))||self.manually_accepted.contains(scope)
    }
    pub fn persistent_appearance_scan_complete(&self)->bool{
        self.registry.covers_candidates(&self.raw_solo_candidates)
    }
    pub fn allow_persistent_auto(&self,app:&str,endpoint:&str,instance:&str,field:Field,control_id:Option<usize>)->bool{
        if !self.storage_ready()||!self.registry.complete(){return false;}
        let Some(control_id)=control_id else{return false;};
        let Some(scope)=self.registry.scope(endpoint,instance,field,control_id)else{
            // Unknown identity, old records with matching app may still exist.
            // No blind persistent auto-write while exact evidence unavailable.
            return false;
        };
        self.registry.app_key(&scope)==Some(app)&&self.allow_scope(&scope)&&persistent_auto_gate(self.registry.generation(&scope),self.scheduler.state(&scope))
    }
    pub fn refresh(&mut self,inputs:Vec<EndpointInput>,complete:bool,candidates:Vec<Candidate>,raw_solo_candidates:Vec<(String,String,String,Option<usize>)>){
        self.raw_solo_candidates=raw_solo_candidates;
        let lost=self.registry.refresh(inputs,complete,candidates);
        for key in lost{
            for field in [Field::Volume,Field::Mute]{
                let scope=Scope{session:key.clone(),field};
                self.invalidate_review_scope(&scope);
                self.scheduler.unavailable(&scope);
                self.gains.remove(&scope);self.solo_targets.remove(&scope);self.generations.remove(&scope);
            }
        }
        self.observe_foreign_events();
    }
    fn observe_foreign_events(&mut self){
        for scope in self.scheduler.tracked_scopes(){
            let Some(generation)=self.registry.generation(&scope)else{continue;};
            if self.generations.insert(scope.clone(),generation).is_some_and(|old|old!=generation){
                self.invalidate_review_scope(&scope);
                let epoch=self.gains.get(&scope).or_else(||self.solo_targets.get(&scope)).copied().unwrap_or(self.next_epoch);
                // A foreign notification may describe only the other field.
                // Supersede durable ownership solely when this exact field's
                // live value is proven different; equal/unknown is review-only.
                let owned=self.scheduler.confirmed_values(&scope);
                let current=self.registry.observe(&scope).ok().flatten().map(|o|o.value());
                let state=self.scheduler.state(&scope);
                if observed_change_supersedes(state,owned,current) {
                    self.scheduler.manual_override(&scope,epoch);
                }else if owned.is_none()&&!matches!(state,State::Waiting|State::ReviewRequired){
                    // There is no confirmed owned field to supersede. Suppress
                    // this episode without deleting possible prior-run evidence.
                    let prior_unresolved=self.loaded.as_ref().is_some_and(|e|e.snapshot().get(&scope).is_some_and(|entry|!entry.phase.terminal()));
                    self.scheduler.begin_manual(&scope,epoch,prior_unresolved);
                }else{self.scheduler.uncertain(&scope);}
            }
        }
    }
    fn remember_generation(&mut self,scope:&Scope){
        if let Some(g)=self.registry.generation(scope){self.generations.insert(scope.clone(),g);}
    }
    pub fn baseline(&self,endpoint:&str,instance:&str,control_id:Option<usize>,observed:Option<f32>,previous_ui:Option<f32>)->Option<f32>{
        let scope=self.registry.scope(endpoint,instance,Field::Volume,control_id?)?;
        let current_generation=self.registry.generation(&scope)?;
        if Some(current_generation)!=self.generations.get(&scope).copied(){return None;}
        let waiting=self.scheduler.state(&scope)==State::Waiting;
        if let Some((last,base))=self.scheduler.confirmed_values(&scope){
            if !waiting&&observed.and_then(NativeValue::volume).is_some_and(|v|v!=last){return None;}
            if let NativeValue::VolumeBits(bits)=base{return Some(f32::from_bits(bits));}
        }
        // While first write is awaiting durable readback, retaining the prior
        // visible fader avoids treating our transient lower scalar as a new
        // user baseline. Foreign generation and review status disable it.
        if waiting {previous_ui.map(|v|v.clamp(0.0,1.0).powi(2))}else{None}
    }
    /// Input is already-selected visible session and effective raw scalar;
    /// absent target means release. Exact raw identity is never synthesized.
    pub fn gain_targets(&mut self,targets:&[(String,String,Option<usize>,Option<f32>)]){
        if self.stopping{return;}
        self.unverified_gain=0;
        if !self.registry.complete(){self.unverified_gain=targets.iter().filter(|(_,_,_,t)|t.is_some()).count();return;}
        let mut active=BTreeSet::new();
        for (endpoint,instance,control_id,target) in targets{
            let Some(target)=target.and_then(NativeValue::volume)else{continue;};
            let Some(control_id)=control_id else{self.unverified_gain+=1;continue;};
            let Some(scope)=self.registry.scope(endpoint,instance,Field::Volume,*control_id)else{self.unverified_gain+=1;continue;};
            active.insert(scope.clone());
            if !self.allow_scope(&scope){self.unverified_gain+=1;self.scheduler.release(&scope);continue;}
            let epoch=if let Some(&e)=self.gains.get(&scope){e}else{let Some(e)=self.epoch()else{self.failed=true;return;};self.gains.insert(scope.clone(),e);self.remember_generation(&scope);e};
            self.scheduler.want(&scope,target,epoch,true);
        }
        let release:Vec<_>=self.gains.keys().filter(|s|!active.contains(*s)).cloned().collect();
        for scope in release{self.gains.remove(&scope);self.scheduler.release(&scope);}
    }
    pub fn set_solo(&mut self,selected:BTreeSet<String>){
        if self.solo_apps!=selected{
            // Explicit Solo gesture may re-arm only suppressed exact scopes;
            // current owners keep epochs so another selection cannot flicker.
            let reset:Vec<_>=self.solo_targets.keys().filter(|s|self.scheduler.state(s)==State::Suppressed).cloned().collect();
            for s in reset{self.solo_targets.remove(&s);}
        }
        self.solo_apps=selected;self.drive_solo();
    }
    fn drive_solo(&mut self){
        if self.stopping{return;}
        self.unverified_solo=0;
        if !self.solo_apps.is_empty(){
            self.unverified_solo=self.raw_solo_candidates.iter().filter(|(app,endpoint,instance,id)|!self.solo_apps.contains(app)&&(!self.registry.complete()||id.and_then(|id|self.registry.scope(endpoint,instance,Field::Mute,id)).is_none_or(|scope|!self.allow_scope(&scope)))).count();
        }
        if !self.registry.complete(){return;}
        let sessions=self.registry.mute_scopes();let mut active=BTreeSet::new();
        for (scope,app) in sessions{
            if self.solo_apps.is_empty()||self.solo_apps.contains(&app){continue;}
            active.insert(scope.clone());
            if !self.allow_scope(&scope){self.scheduler.release(&scope);continue;}
            let epoch=if let Some(&e)=self.solo_targets.get(&scope){e}else{let Some(e)=self.epoch()else{self.failed=true;return;};self.solo_targets.insert(scope.clone(),e);self.remember_generation(&scope);e};
            self.scheduler.want(&scope,NativeValue::Mute(true),epoch,true);
        }
        let release:Vec<_>=self.solo_targets.keys().filter(|s|!active.contains(*s)).cloned().collect();
        for scope in release{self.solo_targets.remove(&scope);self.scheduler.release(&scope);}
    }
    /// Ordinary user writes remain available; the returned GUID is only an
    /// optional exact observer correlation. Existing native setter handles HRESULT.
    pub fn manual_context(&mut self,endpoint:&str,instance:&str,control_id:Option<usize>,intended:NativeValue)->(Option<Scope>,Option<GUID>){
        let Some(control_id)=control_id else{return (None,None);};
        let Some(scope)=self.registry.scope(endpoint,instance,intended.field(),control_id)else{return (None,None);};
        self.invalidate_review_scope(&scope);
        let epoch=self.gains.get(&scope).or_else(||self.solo_targets.get(&scope)).copied().unwrap_or(self.next_epoch);
        let prior_unresolved=self.loaded.as_ref().is_some_and(|e|e.snapshot().get(&scope).is_some_and(|entry|!entry.phase.terminal()));
        self.scheduler.begin_manual(&scope,epoch,prior_unresolved);
        let guid=self.registry.manual_context(&scope,intended);
        if guid.is_none(){
            self.registry.manual_uncertain(&scope);
            let other=Scope{session:scope.session.clone(),field:if scope.field==Field::Mute{Field::Volume}else{Field::Mute}};
            self.invalidate_review_scope(&other);self.scheduler.uncertain(&other);self.remember_generation(&other);
        }
        self.remember_generation(&scope);
        (Some(scope),guid)
    }
    pub fn manual_succeeded(&mut self,scope:Option<&Scope>){
        if let Some(scope)=scope{
            let epoch=self.gains.get(scope).or_else(||self.solo_targets.get(scope)).copied().unwrap_or(self.next_epoch);
            let prior_or_unknown=self.loaded.as_ref().is_none_or(|e|e.snapshot().get(scope).is_some_and(|entry|!entry.phase.terminal()));
            self.scheduler.confirm_manual(scope,epoch,prior_or_unknown);
            self.manually_accepted.insert(scope.clone());
        }
    }
    fn invalidate_review_scope(&mut self,scope:&Scope){
        if self.review_ticket.as_ref().is_some_and(|t|&t.proposal.scope==scope){self.review_ticket=None;}
        if let Some(samples)=&mut self.review_samples{samples.values.remove(scope);}
        if let Some(f)=&self.review_flight{
            let same=match &f.kind{ReviewKind::Refresh=>false,ReviewKind::Prepare{scope:s,..}|ReviewKind::Confirm{scope:s,..}=>s==scope};
            if same{f.pending.revoke();}
        }
    }
    fn review_fault(reply:ReviewReply,text:&str){let _=reply.send(Err(text.into()));}
    pub fn request_review_refresh(&mut self,reply:ReviewReply){
        if self.stopping||self.review_flight.is_some(){Self::review_fault(reply,"recovery review busy or closing");return;}
        self.review_ticket=None;self.review_samples=None;
        let Some(worker)=&self.worker else{Self::review_fault(reply,"recovery worker unavailable");return;};
        match worker.submit(Job::Evidence,Duration::from_secs(3)){
            Ok(pending)=>self.review_flight=Some(ReviewFlight{kind:ReviewKind::Refresh,pending,reply}),
            Err(_)=>Self::review_fault(reply,"recovery review request unavailable"),
        }
    }
    pub fn request_review_prepare(&mut self,row_id:String,candidate_id:Option<String>,expected_revision:String,reply:ReviewReply){
        if self.stopping||self.review_flight.is_some()||candidate_id.is_some()||!self.storage_ready()||!self.registry.complete(){
            Self::review_fault(reply,"only fresh exact v2 review is available; legacy is read-only");return;
        }
        let Some(revision)=expected_revision.parse::<u64>().ok().filter(|v|v.to_string()==expected_revision)else{Self::review_fault(reply,"invalid review revision");return;};
        let Some(samples)=self.review_samples.as_ref().filter(|s|s.fresh(revision))else{Self::review_fault(reply,"review sample expired; refresh");return;};
        let Some(snap)=self.loaded.as_ref().map(Loaded::snapshot).filter(|s|s.revision==revision)else{Self::review_fault(reply,"journal revision changed; refresh");return;};
        let unresolved=self.scheduler.review_scopes();
        let Some((scope,sample))=samples.values.iter().find(|(scope,_)|digest(*scope)==row_id)else{Self::review_fault(reply,"current exact value unavailable; refresh");return;};
        let scope=scope.clone();
        let Some(entry)=snap.get(&scope).filter(|e|entry_needs_review(e,&self.run,&unresolved))else{Self::review_fault(reply,"review row unavailable");return;};
        let action=match assess(entry,Some(sample)){
            Assessment::UserConfirmationRequired=>ReviewAction::Restore,
            Assessment::AlreadyDesired|Assessment::DifferentLive=>ReviewAction::AcknowledgeCurrent,
            _=>{Self::review_fault(reply,"exact current state unavailable or no action appropriate; refresh");return;}
        };
        if self.registry.generation(&scope)!=Some(sample.external_generation())||!self.scheduler.review_eligible(&scope){
            Self::review_fault(reply,"exact current state changed or no restore is appropriate; refresh");return;
        }
        let (current,baseline,prior_epoch)=(sample.value(),entry.desired,entry.stamp.policy_generation);
        let suspend_current_owner=entry.stamp.run==self.run&&entry.phase==recovery_v2::schema::Phase::Owned;
        if !self.scheduler.reserve_review(&scope){Self::review_fault(reply,"automatic ownership is still active");return;}
        self.remember_generation(&scope);
        self.review_ticket=None;
        let Some(worker)=&self.worker else{Self::review_fault(reply,"recovery worker unavailable");return;};
        match worker.submit(Job::OfferReview{scope:scope.clone(),expected_revision:revision,suspend_current_owner,action},Duration::from_secs(3)){
            Ok(pending)=>self.review_flight=Some(ReviewFlight{kind:ReviewKind::Prepare{scope,revision,current,baseline,prior_epoch,action},pending,reply}),
            Err(_)=>Self::review_fault(reply,"review request unavailable; refresh before retry"),
        }
    }
    pub fn request_review_confirm(&mut self,ticket_id:String,reply:ReviewReply){
        if self.stopping||self.review_flight.is_some(){Self::review_fault(reply,"review busy or closing; no new write requested");return;}
        let Some(ticket)=self.review_ticket.take()else{let _=reply.send(Ok(json!({"kind":"no_write","reason":"expired_ticket"})));return;};
        if ticket.id!=ticket_id||Instant::now()>=ticket.expires||!self.registry.complete()||!self.storage_ready()||!self.scheduler.review_eligible(&ticket.proposal.scope)||self.loaded.as_ref().is_none_or(|s|s.snapshot().revision!=ticket.proposal.revision){
            let _=reply.send(Ok(json!({"kind":"no_write","reason":"expired_or_stale_ticket"})));return;
        }
        let scope=ticket.proposal.scope;
        if !self.scheduler.reserve_review(&scope){
            let _=reply.send(Ok(json!({"kind":"no_write","reason":"active_automatic_owner"})));return;
        }
        let Some(worker)=&self.worker else{Self::review_fault(reply,"recovery worker unavailable");return;};
        let remaining=ticket.expires.saturating_duration_since(Instant::now()).min(Duration::from_secs(3));
        match worker.submit(Job::ConfirmReview{ticket:ticket.proposal.ticket},remaining){
            Ok(pending)=>self.review_flight=Some(ReviewFlight{kind:ReviewKind::Confirm{scope,baseline:ticket.proposal.baseline,current:ticket.proposal.current,prior_epoch:ticket.prior_epoch,action:ticket.proposal.action},pending,reply}),
            Err(_)=>{let _=reply.send(Ok(json!({"kind":"no_write","reason":"worker_unavailable"})));}
        }
    }
    fn fresh_review_sample(&mut self)->Value{
        let Some(loaded)=self.loaded.as_ref()else{return unavailable_review();};
        let snap=loaded.snapshot();
        let revision=snap.revision;
        let review=self.scheduler.review_scopes();
        let entries:Vec<_>=snap.entries.iter().filter(|e|entry_needs_review(e,&self.run,&review)&&self.scheduler.review_eligible(&e.scope)).take(SAMPLE_MAX).map(|e|e.scope.clone()).collect();
        let sampled_at=Instant::now();let mut values=BTreeMap::new();
        if self.storage_ready()&&self.registry.complete(){
            for scope in entries{
                if sampled_at.elapsed()>Duration::from_millis(350){break;}
                if let Ok(Some(observation))=self.registry.observe(&scope){
                    if observation.scope()==&scope{values.insert(scope,observation);}
                }
            }
        }
        self.review_samples=Some(ReviewSamples{revision,sampled_at,values});
        let paused=!self.allow_automatic_profile();
        review_value(self.loaded.as_ref(),&self.run,&review,self.registry.complete(),paused,self.temp_archives.load(Ordering::Acquire),self.unverified_gain.saturating_add(self.unverified_solo),self.review_samples.as_ref())
    }
    fn finish_ui_review(&mut self,scope:&Scope,baseline:NativeValue,reviewed_current:NativeValue,prior_epoch:u64,action:ReviewAction,outcome:Outcome)->Value{
        match outcome{
            Outcome::Restored(value) if value==baseline&&action==ReviewAction::Restore=>{
                // The worker has already durably confirmed the exact setter.
                // Recheck local live state before claiming currently restored.
                let current=self.registry.observe(scope).ok().flatten().map(|o|o.value());
                self.next_epoch=self.next_epoch.max(prior_epoch);
                self.scheduler.finish_review(scope,self.next_epoch);
                self.manually_accepted.insert(scope.clone());
                match current{
                    Some(v) if v==baseline=>json!({"kind":"restored","reason":"durable_readback_confirmed","value":v}),
                    Some(_)=>json!({"kind":"superseded","reason":"live_changed_after_durable_restore"}),
                    None=>json!({"kind":"pending","reason":"current_native_readback_unconfirmed"}),
                }
            }
            Outcome::AlreadyDesired=>{
                let current=self.registry.observe(scope).ok().flatten().map(|o|o.value());
                self.next_epoch=self.next_epoch.max(prior_epoch);self.scheduler.finish_review(scope,self.next_epoch);
                self.manually_accepted.insert(scope.clone());
                if current==Some(baseline){json!({"kind":"already_desired","reason":"already_equal_no_new_write","value":baseline})}
                else{json!({"kind":"pending","reason":"current_native_readback_unconfirmed"})}
            }
            Outcome::Superseded=>{
                self.next_epoch=self.next_epoch.max(prior_epoch);self.scheduler.finish_review(scope,self.next_epoch);
                if action==ReviewAction::AcknowledgeCurrent{
                    self.manually_accepted.insert(scope.clone());
                    let live=self.registry.observe(scope).ok().flatten().map(|o|o.value());
                    if live==Some(reviewed_current){json!({"kind":"superseded","reason":"durable_acknowledged_no_native_write","value":reviewed_current})}
                    else{json!({"kind":"superseded","reason":"durable_acknowledged_no_native_write"})}
                }else{json!({"kind":"superseded","reason":"live_state_superseded"})}
            }
            Outcome::NoWrite(reason)=>json!({"kind":"no_write","reason":format!("{reason:?}")}),
            Outcome::Pending(reason)=>json!({"kind":"pending","reason":format!("{reason:?}")}),
            _=>json!({"kind":"pending","reason":"unexpected_recovery_result"}),
        }
    }
    fn poll_review_flight(&mut self){
        if self.review_ticket.as_ref().is_some_and(|t|Instant::now()>=t.expires){self.review_ticket=None;}
        let Some(result)=self.review_flight.as_ref().and_then(|f|f.pending.poll())else{return;};
        let flight=self.review_flight.take().unwrap();
        let value=match (flight.kind,result){
            (ReviewKind::Refresh,Ok(Reply::Evidence(e)))=>{self.loaded=Some(e);Ok(self.fresh_review_sample())}
            (ReviewKind::Prepare{scope,revision,current,baseline,prior_epoch,action},Ok(Reply::Review(Some(proposal)))) if proposal.scope==scope&&proposal.revision==revision&&proposal.current==current&&proposal.baseline==baseline&&proposal.action==action&&!proposal.legacy=>{
                let ttl=proposal.expires_in_secs.saturating_sub(1);
                let unchanged=self.review_samples.as_ref().and_then(|s|s.values.get(&scope)).is_some_and(|o|self.registry.generation(&scope)==Some(o.external_generation()));
                if ttl==0||!self.scheduler.review_eligible(&scope)||!unchanged||self.stopping{Err("review ticket expired or scope changed; refresh".into())}
                else if let Ok(guid)=unsafe{CoCreateGuid()}{
                    let id=format!("{guid:?}");
                    let response=json!({"ticket_id":id,"expires_in_ms":ttl*1000,"label":scope_label(&scope),"field":scope.field,"current":current,"baseline":baseline,"source":"v2_exact","journal_revision":revision.to_string(),"action":if action==ReviewAction::Restore{"restore"}else{"acknowledge_current"}});
                    self.review_ticket=Some(UiTicket{id,proposal,expires:Instant::now()+Duration::from_secs(ttl),prior_epoch});
                    Ok(response)
                }else{Err("could not create opaque review ticket".into())}
            }
            (ReviewKind::Prepare{..},_)=>Err("exact review changed or unavailable; refresh before another request".into()),
            (ReviewKind::Confirm{scope,baseline,current,prior_epoch,action},Ok(Reply::Outcome(outcome)))=>Ok(self.finish_ui_review(&scope,baseline,current,prior_epoch,action,outcome)),
            (ReviewKind::Confirm{..},Err(WorkerFault::Expired))=>Ok(json!({"kind":"no_write","reason":"expired_before_worker_execution"})),
            (ReviewKind::Confirm{..},_)=>Ok(json!({"kind":"pending","reason":"native_or_storage_result_unconfirmed"})),
            (ReviewKind::Refresh,_)=>Err("recovery evidence unavailable; refresh later".into()),
        };
        let _=flight.reply.send(value);
    }
    pub fn tick(&mut self)->bool{
        let mut changed=false;
        self.observe_foreign_events();
        // Drain stale/expired native request before submitting any next job.
        if let Some(mailbox)=&self.mailbox{mailbox.service_one(&mut self.registry);}
        if let Some(result)=self.review_pending.as_ref().and_then(Pending::poll){
            self.review_pending=None;
            let proofs=std::mem::take(&mut self.review_pending_absence);
            match result{
                Ok(Reply::Evidence(e))=>{
                    if let Loaded::Ready{snapshot,..}=&e{
                        for scope in proofs{self.scheduler.reconcile_manual_absence(&scope,snapshot);}
                    }
                    self.loaded=Some(e);
                }
                _=>{self.loaded=None;}
            }
            changed|=self.update_review();
        }
        let explicit_refresh=self.review_flight.as_ref().is_some_and(|f|matches!(f.kind,ReviewKind::Refresh));
        self.poll_review_flight();
        if explicit_refresh&&self.review_flight.is_none(){
            // Direct explicit refresh reply has its own new sample; keep cached
            // status current without racing a redundant event against it.
            self.update_review();changed=false;
        }
        self.drive_solo();
        if let Some(worker)=&self.worker{
            self.scheduler.tick_review_gate(worker,self.registry.complete(),self.review_flight.is_none()&&self.review_ticket.is_none()&&self.storage_ready());
            if self.review_pending.is_none()&&self.review_flight.is_none()&&Instant::now()>=self.next_review_at{
                self.next_review_at=Instant::now()+Duration::from_secs(1);
                let proofs=self.scheduler.manual_absence_checks();
                if let Ok(p)=worker.submit(Job::Evidence,Duration::from_secs(3)){self.review_pending_absence=proofs;self.review_pending=Some(p);}
            }
        }
        changed
    }
    fn update_review(&self)->bool{
        let review=self.scheduler.review_scopes();
        let temp_archives=self.temp_archives.load(Ordering::Acquire);
        let unsupported=self.unverified_gain.saturating_add(self.unverified_solo);
        let paused=!self.allow_automatic_profile()||temp_archives>0||unsupported>0;
        let next=review_value(self.loaded.as_ref(),&self.run,&review,self.registry.complete(),paused,temp_archives,unsupported,None);
        let mut shared=self.shared.lock();
        if *shared==next{return false;}
        *shared=next;true
    }
    pub fn needs_service(&self)->bool{self.review_pending.is_some()||self.review_flight.is_some()||self.scheduler.needs_service()}
    pub fn shutdown(&mut self)->bool{
        self.stopping=true;self.review_ticket=None;self.review_samples=None;
        if let Some(f)=&self.review_flight{f.pending.cancel_unclaimed();}
        self.gains.clear();self.solo_apps.clear();self.solo_targets.clear();
        self.scheduler.release_all();
        let deadline=Instant::now()+Duration::from_secs(3);
        while (!self.scheduler.idle()||self.review_flight.is_some())&&Instant::now()<deadline{
            self.tick();std::thread::park_timeout(Duration::from_millis(2));
        }
        let confirmed=self.scheduler.idle()&&self.review_flight.is_none()&&!self.scheduler.review_required();
        self.update_review();
        self.registry.close();confirmed
    }
}

#[cfg(test)]
mod review_ui_tests{
    use super::*;
    use recovery_v2::{
        identity::{EvidenceSample,InstanceEvidence,OwnerEvidence,SessionState},
        schema::{SessionKey,Stamp,Phase,Snapshot,LegacyCandidate,LegacyValue},
        store::Slot,
    };
    fn fixture()->(Entry,Observation){fixture_with_value(0.3)}
    fn fixture_with_value(current:f32)->(Entry,Observation){
        let key=SessionKey{logon_scope:"logon".into(),endpoint_id:"endpoint".into(),session_instance_id:"instance".into(),pid:42,process_created:100,image_identity:"C:/music.exe".into()};
        let scope=Scope{session:key.clone(),field:Field::Volume};
        let entry=Entry{scope:scope.clone(),phase:Phase::Owned,stamp:Stamp{run:"old-run".into(),operation:1,external_generation:1,topology_generation:1,policy_generation:1},desired:NativeValue::volume(0.8).unwrap(),before:NativeValue::volume(0.8).unwrap(),intended:NativeValue::volume(0.3).unwrap(),last_owned:NativeValue::volume(0.3)};
        let evidence=EvidenceSample{logon_scope:key.logon_scope,endpoint_id:key.endpoint_id,instance:InstanceEvidence::NativeExact(key.session_instance_id),owner:OwnerEvidence::Single,session_pid:key.pid,process_pid:key.pid,process_created:key.process_created,image_identity:key.image_identity,process_alive:true,process_handle_nonce:1,session_handle_nonce:2,state:SessionState::Active,complete_raw_scope:true,exact_matches:1,observer_run:"new-run".into(),observer_active:true,observer_generation:2,topology_generation:3,app_key:"music.exe".into()};
        let observation=Observation::from_evidence(&evidence,&evidence,Field::Volume,NativeValue::volume(current).unwrap()).unwrap();
        (entry,observation)
    }
    fn loaded(entry:Entry)->Loaded{
        Loaded::Ready{snapshot:Snapshot{revision:2,entries:vec![entry],legacy:vec![LegacyCandidate{app_key:"other.exe".into(),desired_ui:LegacyValue::Mute(false)}],migration_digest:Some("a".repeat(64))},slot:Some(Slot::A)}
    }
    #[test]
    fn persistent_auto_rejects_unavailable_observer_even_if_idle(){
        use crate::recovery_observer::Observer;
        let observer=Observer::new(4).unwrap();
        assert!(persistent_auto_gate(observer.token(Field::Volume),State::Idle));
        observer.invalidate();
        assert!(!persistent_auto_gate(observer.token(Field::Volume),State::Idle));
        assert!(!persistent_auto_gate(None,State::Suppressed));
        for state in [State::Owned,State::Waiting,State::Suppressed,State::ReviewRequired]{
            assert!(!persistent_auto_gate(Some(1),state));
        }
    }
    #[test]
    fn cached_view_has_no_native_actions_and_explicit_sample_exact_only(){
        let(entry,observation)=fixture();let scope=entry.scope.clone();let loaded=loaded(entry);
        let cached=review_value(Some(&loaded),"new-run",&BTreeSet::new(),true,true,0,0,None);
        assert_eq!(cached["review_actions_enabled"],false);assert!(cached["rows"][0]["current"].is_null());
        let sample=ReviewSamples{revision:2,sampled_at:Instant::now(),values:BTreeMap::from([(scope,observation)])};
        let explicit=review_value(Some(&loaded),"new-run",&BTreeSet::new(),true,true,0,0,Some(&sample));
        assert_eq!(explicit["review_actions_enabled"],true);
        assert_eq!(explicit["rows"][0]["exact_verified"],true);
        assert_eq!(explicit["rows"][0]["assessment"],"user_confirmation_required");
        assert_eq!(explicit["rows"][1]["source"],"legacy_hint");
        assert_eq!(explicit["rows"][1]["candidates"],json!([]));
    }
    #[test]
    fn expired_mismatched_revision_and_degraded_samples_never_enable_actions(){
        let(entry,observation)=fixture();let scope=entry.scope.clone();let loaded=loaded(entry.clone());
        let old=ReviewSamples{revision:2,sampled_at:Instant::now()-Duration::from_secs(9),values:BTreeMap::from([(scope.clone(),observation.clone())])};
        let stale=review_value(Some(&loaded),"new-run",&BTreeSet::new(),true,true,0,0,Some(&old));
        assert_eq!(stale["review_actions_enabled"],false);assert!(stale["rows"][0]["current"].is_null());
        let wrong=ReviewSamples{revision:3,sampled_at:Instant::now(),values:BTreeMap::from([(scope.clone(),observation.clone())])};
        assert_eq!(review_value(Some(&loaded),"new-run",&BTreeSet::new(),true,true,0,0,Some(&wrong))["review_actions_enabled"],false);
        let sample=ReviewSamples{revision:2,sampled_at:Instant::now(),values:BTreeMap::from([(scope,observation)])};
        let degraded=Loaded::Degraded{snapshot:loaded.snapshot().clone(),slot:Slot::A};
        assert_eq!(review_value(Some(&degraded),"new-run",&BTreeSet::new(),true,true,0,0,Some(&sample))["review_actions_enabled"],false);
        assert!(!entry_needs_review(&entry,"old-run",&BTreeSet::new()));
    }
    #[test]
    fn ambiguous_foreign_callback_never_retires_prior_review_evidence(){
        let low=NativeValue::volume(0.3).unwrap();let base=NativeValue::volume(0.8).unwrap();
        assert!(!observed_change_supersedes(State::ReviewRequired,None,Some(low)));
        assert!(!observed_change_supersedes(State::Suppressed,None,Some(base)));
        assert!(!observed_change_supersedes(State::Idle,None,Some(base)));
        assert!(!observed_change_supersedes(State::ReviewRequired,Some((low,base)),Some(base)));
        assert!(!observed_change_supersedes(State::Owned,Some((low,base)),Some(low)));
        assert!(observed_change_supersedes(State::Owned,Some((low,base)),Some(base)));
    }

    #[test]
    fn exact_equal_and_different_rows_enable_only_explicit_review_sample(){
        for (current,expected) in [(0.8,"already_desired"),(0.5,"different_live")]{
            let(entry,observation)=fixture_with_value(current);let scope=entry.scope.clone();let loaded=loaded(entry);
            let samples=ReviewSamples{revision:2,sampled_at:Instant::now(),values:BTreeMap::from([(scope,observation)])};
            let view=review_value(Some(&loaded),"new-run",&BTreeSet::new(),true,true,0,0,Some(&samples));
            assert_eq!(view["review_actions_enabled"],true);
            assert_eq!(view["rows"][0]["assessment"],expected);
            assert_eq!(view["rows"][1]["candidates"],json!([]));
        }
    }

}
