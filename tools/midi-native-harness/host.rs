//! Tiny integration harness; compiles the actual surface adapter with the cached Windows
//! bindings. Mock dispatcher denies all attempts to open inputs or request live audio.
#![allow(dead_code,non_snake_case,non_upper_case_globals)]
extern crate self as tauri;
pub mod async_runtime {pub fn block_on<T:std::future::Future>(_:T)->T::Output {panic!("unexpected real runtime call")}}
mod models {pub struct MidiDeviceInfo{pub id:u32,pub name:String}}
#[path="host_midi.rs"] mod midi_engine;
#[path="host_audio.rs"] mod audio_engine;
