//! Exact native session registry. Kept on audio MTA, never sent to the
//! journal worker. Registry coverage is separate from stable held scope epoch.
use crate::{
    recovery_native_identity::{current_logon_scope,raw_control_id,raw_instance_identifier,EndpointRegistration,HeldSession,RawScopeEvidence,TopologyClock},
    recovery_observer::Origin,
};
use recovery_v2::{
    bridge::{MtaNativeIo,WriteGuard},
    policy::{NativeFault,Observation},
    schema::{Field,NativeValue,Scope,SessionKey},
};
use std::{
    collections::{BTreeMap,BTreeSet},
    sync::{Arc,atomic::{AtomicBool,Ordering}},thread,
};
use windows::core::{Interface,GUID,PWSTR};
use windows::Win32::Foundation::{CloseHandle,HANDLE,S_FALSE,S_OK,WAIT_TIMEOUT};
use windows::Win32::System::Threading::{GetProcessId,OpenProcess,QueryFullProcessImageNameW,WaitForSingleObject,PROCESS_NAME_FORMAT,PROCESS_QUERY_LIMITED_INFORMATION,PROCESS_SYNCHRONIZE};
use windows::Win32::Media::Audio::{AudioSessionStateActive,AudioSessionStateInactive,AudioSessionStateExpired,IAudioSessionControl,IAudioSessionControl2,IAudioSessionManager2,IMMDevice};

pub(crate) struct EndpointInput {
    pub id:String,
    pub device:IMMDevice,
    pub manager:IAudioSessionManager2,
}
pub(crate) struct Candidate {
    pub endpoint:String,
    pub app_key:String,
    pub control:IAudioSessionControl2,
}
struct RawSession {
    control:IAudioSessionControl,
    instance:Option<String>,
}
struct Endpoint {
    manager_id:usize,
    device:IMMDevice,
    registration:EndpointRegistration,
    raw:BTreeMap<usize,RawSession>,
    complete:bool,
}
impl Endpoint {
    fn insert_raw(&mut self,control:IAudioSessionControl)->bool{
        let Some(id)=raw_control_id(&control)else{return false;};
        let instance=control.cast::<IAudioSessionControl2>().ok().and_then(|c|raw_instance_identifier(&c));
        let confirmed=instance.is_some();
        if self.raw.len()>=8192&&!self.raw.contains_key(&id){return false;}
        self.raw.insert(id,RawSession{control,instance});
        confirmed
    }
    fn scan(&mut self)->bool{
        let mut complete=self.registration.complete();
        match self.registration.drain_created(){
            Ok(batch)=>{complete&=batch.drained;for c in batch.controls{complete&=self.insert_raw(c);}}
            Err(_)=>complete=false,
        }
        match self.registration.enumerate_once(){
            Ok(controls)=>for c in controls{complete&=self.insert_raw(c);},
            Err(_)=>complete=false,
        }
        match self.registration.drain_created(){
            Ok(batch)=>{complete&=batch.drained;for c in batch.controls{complete&=self.insert_raw(c);}}
            Err(_)=>complete=false,
        }
        // Keep callback-only live controls. Remove only explicitly expired.
        self.raw.retain(|_,r|{
            match unsafe{r.control.GetState()} {
                Ok(state) if state==AudioSessionStateExpired=>false,
                Ok(state) if state==AudioSessionStateActive||state==AudioSessionStateInactive=>{
                    r.instance=r.control.cast::<IAudioSessionControl2>().ok().and_then(|c|raw_instance_identifier(&c));
                    complete&=r.instance.is_some();true
                }
                _=>{complete=false;true}
            }
        });
        self.complete=complete&&self.registration.complete();
        self.complete
    }
}
fn unambiguous_app_key(key:&str)->bool{
    !key.trim().is_empty()&&!key.eq_ignore_ascii_case("unknown")&&!key.to_ascii_lowercase().starts_with("pid:")
}
struct CoverageProcess(HANDLE);
impl Drop for CoverageProcess{
    fn drop(&mut self){let _=unsafe{CloseHandle(self.0)};}
}
fn exact_owner(control:&IAudioSessionControl2)->Option<u32>{
    if unsafe{control.IsSystemSoundsSession()}!=S_FALSE{return None;}
    let mut pid=0;
    let hr=unsafe{(control.vtable().GetProcessId)(control.as_raw(),&mut pid)};
    (hr==S_OK&&pid!=0).then_some(pid)
}
/// A system-sounds control or a known service may be intentionally absent
/// from the held user-session registry. Confirm its key from native evidence,
/// not an instance-derived display hint or a PID fallback.
fn verify_unheld_special(raw:&RawSession,app:&str)->bool{
    let Some(instance)=raw.instance.as_deref()else{return false;};
    let Ok(control)=raw.control.cast::<IAudioSessionControl2>()else{return false;};
    let current=||raw_instance_identifier(&control).as_deref()==Some(instance)
        &&unsafe{control.GetState()}.ok().is_some_and(|s|s==AudioSessionStateActive||s==AudioSessionStateInactive);
    if !current(){return false;}
    if app=="__system_sounds__"{return unsafe{control.IsSystemSoundsSession()}==S_OK&&current();}
    if !crate::icon_extractor::is_background_service_exe(app){return false;}
    let Some(pid)=exact_owner(&control)else{return false;};
    let Ok(handle)=(unsafe{OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION|PROCESS_SYNCHRONIZE,false,pid)})else{return false;};
    let process=CoverageProcess(handle);
    let alive=||(unsafe{GetProcessId(process.0)})==pid&&(unsafe{WaitForSingleObject(process.0,0)})==WAIT_TIMEOUT;
    if !alive(){return false;}
    // Query through the same retained process handle, not a second PID open.
    // The bounded buffer deliberately fails closed on an exceptionally long path.
    let mut buffer=[0u16;1024];
    let mut len=buffer.len() as u32;
    if unsafe{QueryFullProcessImageNameW(process.0,PROCESS_NAME_FORMAT(0),PWSTR(buffer.as_mut_ptr()),&mut len)}.is_err(){return false;}
    let Some(path)=buffer.get(..len as usize)else{return false;};
    let Ok(image)=String::from_utf16(path)else{return false;};
    if !std::path::Path::new(&image).is_absolute(){return false;}
    let canonical=crate::icon_extractor::canonical_app_identity(&image,"").0;
    canonical==app&&unambiguous_app_key(&canonical)&&alive()&&exact_owner(&control)==Some(pid)&&current()
}

fn covers_candidate_ids<'a>(complete:bool,raw:impl IntoIterator<Item=(&'a str,usize)>,proved:impl IntoIterator<Item=(&'a str,usize,&'a str)>,candidates:&[(String,String,String,Option<usize>)])->bool{
    if !complete{return false;}
    let mut seen:BTreeMap<_,Option<&str>>=BTreeMap::new();
    for (app,endpoint,_,id) in candidates{
        if let Some(id)=id{
            seen.entry((endpoint.as_str(),*id)).and_modify(|previous|{
                if *previous!=Some(app.as_str()){*previous=None;}
            }).or_insert(Some(app.as_str()));
        }
    }
    let mut keys=BTreeMap::new();
    for (endpoint,id,app) in proved{
        if !unambiguous_app_key(app)||keys.insert((endpoint,id),app).is_some(){return false;}
        if seen.get(&(endpoint,id)).copied().flatten()!=Some(app){return false;}
    }
    raw.into_iter().all(|(endpoint,id)|keys.contains_key(&(endpoint,id)))
}
pub(crate) struct Registry {
    clock:Arc<TopologyClock>,
    endpoint_dirty:Arc<AtomicBool>,
    endpoint_notifications_valid:bool,
    endpoints:BTreeMap<String,Endpoint>,
    held:BTreeMap<SessionKey,HeldSession>,
    logon:Option<String>,
    run:String,
    next_nonce:u64,
    stable_revision:Option<u64>,
}
impl Registry {
    pub fn new(run:String,endpoint_dirty:Arc<AtomicBool>,endpoint_notifications_valid:bool)->Self{
        Self{clock:Arc::new(TopologyClock::default()),endpoint_dirty,endpoint_notifications_valid,endpoints:BTreeMap::new(),held:BTreeMap::new(),logon:current_logon_scope(),run,next_nonce:0,stable_revision:None}
    }
    pub fn complete(&self)->bool{
        self.endpoint_notifications_valid&&self.logon.is_some()&&!self.endpoint_dirty.load(Ordering::Acquire)&&self.stable_revision.is_some()&&self.stable_revision==self.clock.token()&&self.endpoints.values().all(|e|e.complete&&e.registration.complete())
    }
    /// Only forget a live app appearance when the complete raw registry is
    /// actually represented in this collection (including callback-only
    /// controls). Unknown/omitted controls cannot prove an app disappeared.
    pub fn covers_candidates(&self,candidates:&[(String,String,String,Option<usize>)])->bool{
        if !self.complete(){return false;}
        let mut proved=Vec::new();
        for held in self.held.values(){
            let canonical=crate::icon_extractor::canonical_app_identity(held.image_identity(),"").0;
            if canonical!=held.app_key()||!unambiguous_app_key(held.app_key()){return false;}
            proved.push((held.endpoint_id(),held.control_id(),held.app_key()));
        }
        let held_ids:BTreeSet<_>=proved.iter().map(|(endpoint,id,_)|(*endpoint,*id)).collect();
        let candidates_by_id:BTreeMap<_,_>=candidates.iter().filter_map(|(app,endpoint,_,id)|id.map(|id|((endpoint.as_str(),id),app.as_str()))).collect();
        for (endpoint,e) in &self.endpoints{
            for (id,raw) in &e.raw{
                if held_ids.contains(&(endpoint.as_str(),*id)){continue;}
                let Some(app)=candidates_by_id.get(&(endpoint.as_str(),*id))else{return false;};
                if !verify_unheld_special(raw,app){return false;}
                proved.push((endpoint.as_str(),*id,*app));
            }
        }
        covers_candidate_ids(self.complete(),self.endpoints.iter().flat_map(|(endpoint,raw)|raw.raw.keys().map(move|id|(endpoint.as_str(),*id))),proved,candidates)
    }
    fn nonce(&mut self)->Option<u64>{
        self.next_nonce=self.next_nonce.checked_add(1)?;
        Some(self.next_nonce)
    }
    fn remove_endpoint(&mut self,id:&str,lost:&mut Vec<SessionKey>){
        if let Some(mut old)=self.endpoints.remove(id){let _=old.registration.close();}
        let keys:Vec<_>=self.held.keys().filter(|k|k.endpoint_id==id).cloned().collect();
        for key in keys{if let Some(h)=self.held.remove(&key){let _=h.close();lost.push(key);}}
        let _=self.clock.changed();
    }
    /// Called only from complete endpoint enumeration, before display dedupe.
    /// Callback-only raw controls not found in the display list stay in the
    /// registry for ambiguity checks; they never become auto-write targets.
    pub fn refresh(&mut self,inputs:Vec<EndpointInput>,complete_inputs:bool,candidates:Vec<Candidate>)->Vec<SessionKey>{
        self.stable_revision=None;let mut lost=Vec::new();
        if !complete_inputs||inputs.is_empty()||inputs.len()>256||self.logon.is_none(){return lost;}
        let names:BTreeSet<_>=inputs.iter().map(|i|i.id.clone()).collect();
        if names.len()!=inputs.len(){return lost;}
        let removed:Vec<_>=self.endpoints.keys().filter(|id|!names.contains(*id)).cloned().collect();
        for id in removed{self.remove_endpoint(&id,&mut lost);}
        for input in inputs{
            let Some(manager_id)=raw_control_id(&input.manager)else{return lost;};
            if self.endpoints.get(&input.id).is_some_and(|e|e.manager_id==manager_id){continue;}
            self.remove_endpoint(&input.id,&mut lost);
            let Some(registration)=EndpointRegistration::attach(&input.manager,self.clock.clone(),thread::current(),256)else{return lost;};
            self.endpoints.insert(input.id,Endpoint{manager_id,device:input.device,registration,raw:BTreeMap::new(),complete:false});
        }
        if self.endpoints.len()!=names.len(){return lost;}
        let Some(scan_revision)=self.clock.token()else{return lost;};
        let mut raw_complete=true;
        for endpoint in self.endpoints.values_mut(){raw_complete&=endpoint.scan();}
        if !raw_complete||self.clock.token()!=Some(scan_revision){return lost;}
        // Drop a held control only after a complete confirmed raw scan.
        let vanished:Vec<_>=self.held.iter().filter(|(k,h)|{
            self.endpoints.get(&k.endpoint_id).is_none_or(|e|!e.raw.contains_key(&h.control_id()))
        }).map(|(k,_)|k.clone()).collect();
        for key in vanished{if let Some(h)=self.held.remove(&key){let _=h.close();lost.push(key);}}
        for candidate in candidates{
            let Some(instance)=raw_instance_identifier(&candidate.control)else{continue;};
            let Some(id)=raw_control_id(&candidate.control)else{continue;};
            let Some(endpoint)=self.endpoints.get(&candidate.endpoint)else{continue;};
            if !endpoint.raw.get(&id).is_some_and(|r|r.instance.as_deref()==Some(instance.as_str())){continue;}
            if endpoint.raw.values().filter(|r|r.instance.as_deref()==Some(instance.as_str())).count()!=1{continue;}
            if self.held.values().any(|h|h.endpoint_id()==candidate.endpoint&&h.same_control(&candidate.control)){continue;}
            let collisions:Vec<_>=self.held.keys().filter(|key|key.endpoint_id==candidate.endpoint&&key.session_instance_id==instance).cloned().collect();
            for key in collisions{if let Some(h)=self.held.remove(&key){let _=h.close();lost.push(key);}}
            if self.held.len()>=8192{self.clock.invalidate();return lost;}
            let device=endpoint.device.clone();let Some(nonce)=self.nonce()else{self.clock.invalidate();return lost;};
            let Some(held)=HeldSession::attach(&candidate.control,&device,self.logon.as_ref().unwrap(),candidate.app_key,self.run.clone(),nonce,nonce,self.clock.clone(),thread::current())else{continue;};
            self.held.insert(held.session_key(),held);
        }
        // Attaching/rebinding observers changes clock; a fresh complete scan
        // is required before claiming that raw topology is stable.
        if self.clock.token()==Some(scan_revision){self.stable_revision=Some(scan_revision);}
        lost
    }
    fn raw_scope(&self,key:&SessionKey)->Option<RawScopeEvidence>{
        if !self.complete(){return None;}
        let endpoint=self.endpoints.get(&key.endpoint_id)?;
        let held=self.held.get(key)?;
        if !endpoint.raw.contains_key(&held.control_id()){return None;}
        let exact_matches=endpoint.raw.values().filter(|r|r.instance.as_deref()==Some(key.session_instance_id.as_str())).count().try_into().ok()?;
        Some(RawScopeEvidence{complete:true,exact_matches,registry_revision:self.stable_revision?})
    }
    pub fn scope(&self,endpoint:&str,instance:&str,field:Field,control_id:usize)->Option<Scope>{
        let mut matches=self.held.iter().filter(|(k,h)|k.endpoint_id==endpoint&&k.session_instance_id==instance&&h.control_id()==control_id).map(|(k,_)|k);
        let key=matches.next()?.clone();
        if matches.next().is_some(){return None;}
        Some(Scope{session:key,field})
    }
    pub fn mute_scopes(&self)->Vec<(Scope,String)>{
        self.held.iter().map(|(k,h)|(Scope{session:k.clone(),field:Field::Mute},h.app_key().to_string())).collect()
    }
    pub fn generation(&self,scope:&Scope)->Option<u64>{
        self.held.get(&scope.session)?.field_generation(scope.field)
    }
    pub fn app_key(&self,scope:&Scope)->Option<&str>{
        Some(self.held.get(&scope.session)?.app_key())
    }
    pub fn manual_context(&self,scope:&Scope,intended:NativeValue)->Option<GUID>{
        let h=self.held.get(&scope.session)?;
        if intended.field()!=scope.field{return None;}
        h.prepare_manual_context(intended)
    }
    pub fn manual_uncertain(&self,scope:&Scope){
        if let Some(h)=self.held.get(&scope.session){h.invalidate_for_manual_fallback();}
    }
    pub fn close(&mut self){
        for (_,h) in std::mem::take(&mut self.held){let _=h.close();}
        for (_,mut e) in std::mem::take(&mut self.endpoints){let _=e.registration.close();}
        self.stable_revision=None;
    }
}
impl MtaNativeIo for Registry{
    fn observe(&mut self,scope:&Scope)->Result<Option<Observation>,NativeFault>{
        let Some(held)=self.held.get(&scope.session)else{return Ok(None);};
        held.observe(scope.field,||self.raw_scope(&scope.session))
    }
    fn write_guarded(&mut self,expected:&Observation,intended:NativeValue,stamp:&recovery_v2::schema::Stamp,guard:&WriteGuard<'_>)->Result<(),NativeFault>{
        let held=self.held.get(&expected.scope().session).ok_or(NativeFault("native scope unavailable"))?;
        let origin=match (guard.is_explicit_review(),intended.field()){
            (true,Field::Volume)=>Origin::ReviewVolume,
            (true,Field::Mute)=>Origin::ReviewMute,
            (false,Field::Volume)=>Origin::TemporaryVolume,
            (false,Field::Mute)=>Origin::TemporaryMute,
        };
        held.write_verified(expected,intended,stamp,origin,||self.raw_scope(&expected.scope().session),||guard.claim())
    }
}

#[cfg(test)]
mod coverage_tests{
    use super::*;
    #[test]
    fn callback_only_or_unknown_control_does_not_prove_disappearance(){
        let candidates=vec![("music".into(),"render-a".into(),"session".into(),Some(10))];
        let held=[("render-a",10,"music")];
        assert!(covers_candidate_ids(true,[("render-a",10)],held,&candidates));
        assert!(!covers_candidate_ids(false,[("render-a",10)],held,&candidates));
        assert!(!covers_candidate_ids(true,[("render-a",10),("render-a",11)],held,&candidates));
        assert!(!covers_candidate_ids(true,[("render-b",10)],held,&candidates));
        assert!(!covers_candidate_ids(true,[("render-a",10)],[("render-a",10,"old-music")],&candidates));
        let conflicting=vec![("music".into(),"render-a".into(),"session".into(),Some(10)),("pid:42".into(),"render-a".into(),"session".into(),Some(10))];
        assert!(!covers_candidate_ids(true,[("render-a",10)],held,&conflicting));
        let unheld_pid=vec![("pid:42".into(),"render-a".into(),"session".into(),Some(10))];
        assert!(!covers_candidate_ids(true,[("render-a",10)],[],&unheld_pid));
        assert!(!covers_candidate_ids(true,[("render-a",10)],[("render-a",10,"pid:42")],&unheld_pid));
        assert!(!covers_candidate_ids(true,[("render-a",10)],[],&candidates));
        let system=vec![("__system_sounds__".into(),"render-a".into(),"system".into(),Some(11))];
        assert!(covers_candidate_ids(true,[("render-a",11)],[("render-a",11,"__system_sounds__")],&system));
        assert!(covers_candidate_ids(true,std::iter::empty::<(&str,usize)>(),std::iter::empty::<(&str,usize,&str)>(),&[]));
    }
}
