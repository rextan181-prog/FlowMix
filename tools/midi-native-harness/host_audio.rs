use crate::midi_engine::surface::{AudioRequest,CheckedWrite,Readings,Reading,Target};
use std::collections::{BTreeMap,HashMap,HashSet};
use std::sync::{Arc,atomic::{AtomicBool,Ordering}};
use parking_lot::Mutex;
use midi_surface::Slot;
pub struct AudioHandle;
impl AudioHandle{pub async fn midi_surface_io(&self,_:AudioRequest)->Result<Readings,String>{panic!("test must not call the live audio handle");}}
#[derive(Default)] struct FakeEp{v:f32,mute:bool}
struct FakeBool(bool);impl FakeBool{fn as_bool(&self)->bool{self.0}}
impl FakeEp{
 unsafe fn GetMasterVolumeLevelScalar(&self)->Result<f32,()>{Ok(self.v)}
 unsafe fn GetMasterVolume(&self)->Result<f32,()>{Ok(self.v)}
 unsafe fn GetMute(&self)->Result<FakeBool,()>{Ok(FakeBool(self.mute))}
}
#[derive(Default)]struct SessionMock{device_id:String,app_key:String,session_id:String,pid:u32,is_active_session:bool,is_system_service:bool,is_system_sounds:bool,volume:f32,volume_iface:FakeEp}
const eRender:usize=0;const eCapture:usize=1;
fn get_default_device_id(e:&[Option<String>;2],f:usize)->Option<String>{e[f].clone()}
fn effective_volume(d:&bool,_:&(),_:&str,v:f32)->f32{if *d{v/2.}else{v}}
fn linear_to_ui(v:f32)->f32{v}
#[derive(Default)]struct WasapiRuntime{
 enumerator:[Option<String>;2],active_render_id:Option<String>,active_capture_id:Option<String>,render_volume:Option<FakeEp>,capture_volume:Option<FakeEp>,endpoint_dirty:AtomicBool,
 locked_app_keys:HashSet<String>,dca_groups:HashMap<String,String>,scene_fade:Option<()>,sessions:Vec<SessionMock>,attenuated:HashMap<String,()>,ducking:bool,peak_guard:(),writes:usize,
}
impl WasapiRuntime{
 fn set_master_volume(&mut self,v:f32)->Result<(),String>{self.render_volume.as_mut().unwrap().v=v;self.writes+=1;Ok(())}
 fn set_input_mute(&mut self,v:bool)->Result<(),String>{self.capture_volume.as_mut().unwrap().mute=v;self.writes+=1;Ok(())}
 fn set_session_volume(&mut self,id:&str,v:f32)->Result<(),String>{
  let s=self.sessions.iter_mut().find(|s|s.session_id==id).unwrap();s.volume_iface.v=v;self.writes+=1;Ok(())
 }
}
#[path="../../src-tauri/src/audio_engine/surface_io.rs"] mod surface_io;
#[cfg(test)]mod tests{
use super::*;
fn rt()->WasapiRuntime{WasapiRuntime{enumerator:[Some("speakers".into()),Some("mic".into())],active_render_id:Some("speakers".into()),active_capture_id:Some("mic".into()),render_volume:Some(FakeEp{v:0.5,mute:false}),capture_volume:Some(FakeEp::default()),..Default::default()}}
fn req(t:Target,w:Option<CheckedWrite>)->AudioRequest{AudioRequest{targets:BTreeMap::from([(Slot::Master,t)]),write:w}}
fn read(r:&mut WasapiRuntime,t:Target)->Option<Reading>{r.midi_surface_io(req(t,None)).unwrap().remove(&Slot::Master).flatten()}
fn w(t:Target,r:Reading,v:u8)->CheckedWrite{CheckedWrite{target:t,expected:r,value:v,generation:1,lease:Arc::new(Mutex::new(1))}}
#[test]fn sampling_does_not_change_audio(){let mut r=rt();assert_eq!(read(&mut r,Target::Master).unwrap().value,64);assert_eq!(read(&mut r,Target::Mic).unwrap().value,0);assert_eq!(r.writes,0);}
#[test]fn guard_refuses_old_endpoint_old_scalar_revoked_session_and_hotplug(){for mode in 0..4{let mut r=rt();let last=read(&mut r,Target::Master).unwrap();let token=w(Target::Master,last,127);match mode{0=>r.enumerator[0]=Some("new".into()),1=>r.render_volume.as_mut().unwrap().v=0.502,2=>*token.lease.lock()=2,_=>r.endpoint_dirty.store(true,Ordering::Release)};assert!(r.midi_surface_io(req(Target::Master,Some(token))).is_err());assert_eq!(r.writes,0);}}
#[test]fn confirmed_master_and_mic_are_read_back(){for (target,v) in [(Target::Master,23),(Target::Mic,127)]{let mut r=rt();let last=read(&mut r,target.clone()).unwrap();let token=w(target.clone(),last,v);let actual=r.midi_surface_io(req(target,Some(token))).unwrap();assert_eq!(actual[&Slot::Master].as_ref().unwrap().value,v);assert_eq!(r.writes,1);}}
#[test]fn arbitrary_mic_values_fail_closed(){let mut r=rt();let last=read(&mut r,Target::Mic).unwrap();let token=w(Target::Mic,last,64);assert!(r.midi_surface_io(req(Target::Mic,Some(token))).is_err());assert_eq!(r.writes,0);}
fn session(id:&str)->SessionMock{SessionMock{device_id:"headphones".into(),session_id:id.into(),app_key:"music".into(),pid:3,is_active_session:true,volume:0.5,volume_iface:FakeEp{v:0.5,mute:false},..Default::default()}}
#[test]fn app_write_requires_single_current_session_and_no_linked_automation(){for mode in 0..8{let mut r=rt();r.sessions.push(session("s1"));let t=Target::App("music".into());let last=read(&mut r,t.clone()).unwrap();match mode{0=>r.sessions.clear(),1=>r.sessions.push(session("s2")),2=>{r.dca_groups.insert("music".into(),"grp".into());},3=>{r.locked_app_keys.insert("music".into());},4=>{r.attenuated.insert("s1".into(),());},5=>r.sessions[0].is_active_session=false,6=>r.ducking=true,_=>r.sessions[0].session_id="s2".into()};let token=w(t.clone(),last,12);assert!(r.midi_surface_io(req(t,Some(token))).is_err());assert_eq!(r.writes,0);}}
#[test]fn missing_strip_never_changes_master(){let mut r=rt();assert_eq!(read(&mut r,Target::App("missing".into())),None);assert_eq!(r.writes,0);}
#[test]fn eligible_app_writes_only_its_exact_session(){let mut r=rt();r.sessions.push(session("s1"));let t=Target::App("music".into());let last=read(&mut r,t.clone()).unwrap();let token=w(t.clone(),last,47);let x=r.midi_surface_io(req(t,Some(token))).unwrap();assert_eq!(x[&Slot::Master].as_ref().unwrap().value,47);assert_eq!(read(&mut r,Target::Master).unwrap().value,64);assert_eq!(r.writes,1);}
}
