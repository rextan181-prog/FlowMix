#[path="monitor_safety.rs"]
pub(crate) mod monitor_safety;
use monitor_safety::{finish_acquired_packet,RetryGate};
use crate::audio_extra_settings::{Desired, Observed, mirror_topology_matches};
use crate::models::{AudioMirrorConfig, AudioMirrorStatus};
use parking_lot::Mutex;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::Thread;
use std::time::{Duration,Instant};
use windows::core::{GUID, HSTRING, PCWSTR};
use windows::Win32::Media::Audio::{
    IAudioCaptureClient, IAudioClient, IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX,
    WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};

const WAVE_FORMAT_IEEE_FLOAT_TAG: u16 = 3;
const WAVE_FORMAT_PCM_TAG: u16 = 1;
const WAVE_FORMAT_EXTENSIBLE_TAG: u16 = 0xFFFE;
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID =
    GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
const KSDATAFORMAT_SUBTYPE_PCM: GUID =
    GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SampleFmt {
    Float32,
    Pcm16,
    Raw,
}
impl SampleFmt {
    pub(crate) fn bytes_per_sample(self)->Option<usize>{match self{Self::Float32=>Some(4),Self::Pcm16=>Some(2),Self::Raw=>None}}
}

#[derive(Clone)]
pub struct AudioMirrorHandle {
    config: Arc<Mutex<Desired<AudioMirrorConfig>>>,
    status: Arc<Mutex<Observed<AudioMirrorStatus>>>,
    stop: Arc<AtomicBool>,
    worker_thread: Thread,
}

impl AudioMirrorHandle {
    pub fn reload(&self, cfg: AudioMirrorConfig) {
        self.config.lock().replace(cfg);
        self.worker_thread.unpark();
    }
    pub(crate) fn generation(&self) -> u64 {self.config.lock().generation}
    pub(crate) fn desired_matches(&self, cfg:&AudioMirrorConfig)->bool {self.config.lock().config==*cfg}

    pub fn status(&self) -> AudioMirrorStatus {
        let desired=self.config.lock();
        let generation=desired.generation;
        let observed=self.status.lock();
        let pending=observed.pending(generation);
        let mut value=if pending {AudioMirrorStatus::default()}else{observed.value.clone()};
        value.config_generation=Some(generation.to_string());
        value.applied_generation=observed.generation.map(|g|g.to_string());
        value.pending=pending;
        value
    }

    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Release);
        self.worker_thread.unpark();
    }
}

struct ComGuard;
impl ComGuard {
    fn init() -> Result<Self, String> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(|e| format!("CoInitializeEx failed: {e}"))?;
        Ok(Self)
    }
}
impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct FormatGuard(*mut WAVEFORMATEX);
impl Drop for FormatGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CoTaskMemFree(Some(self.0 as *const c_void)) };
        }
    }
}

/// Scales captured PCM/Float frames cleanly into `dst` with perceptual quadratic gain.
pub fn copy_scaled_frames(
    src: &[u8],
    dst: &mut [u8],
    fmt: SampleFmt,
    gain_ui: f32,
) -> Result<(),String> {
    let width=fmt.bytes_per_sample().ok_or("Unsupported mirror PCM format; gain not safely applicable")?;
    if src.len()!=dst.len() || !src.len().is_multiple_of(width) || !gain_ui.is_finite(){
        return Err("Invalid mirror frame alignment or gain".into());
    }
    let g = gain_ui.clamp(0.0, 1.0);
    let scalar = g * g;
    let len = src.len().min(dst.len());
    if g==0.0 {dst.fill(0);return Ok(());}
    if (scalar - 1.0).abs() < 1e-4 && fmt == SampleFmt::Pcm16 {
        dst[..len].copy_from_slice(&src[..len]);
        return Ok(());
    }
    match fmt {
        SampleFmt::Float32 => {
            for (s_chunk, d_chunk) in src[..len].as_chunks::<4>().0.iter().zip(dst[..len].as_chunks_mut::<4>().0.iter_mut()) {
                let sample = f32::from_le_bytes(*s_chunk);
                let scaled = if !sample.is_finite() {
                    // A nonfinite source sample must never reach the render endpoint.
                    0.0
                } else if (scalar - 1.0).abs() < 1e-4 {
                    // Preserve existing near-unity passthrough, including finite overs.
                    sample
                } else {
                    (sample * scalar).clamp(-1.0, 1.0)
                };
                *d_chunk = scaled.to_le_bytes();
            }
        }
        SampleFmt::Pcm16 => {
            for (s_chunk, d_chunk) in src[..len].as_chunks::<2>().0.iter().zip(dst[..len].as_chunks_mut::<2>().0.iter_mut()) {
                let sample = i16::from_le_bytes([s_chunk[0], s_chunk[1]]) as f32;
                let scaled = (sample * scalar).round().clamp(-32768.0, 32767.0) as i16;
                d_chunk.copy_from_slice(&scaled.to_le_bytes());
            }
        }
        SampleFmt::Raw => return Err("Unsupported mirror PCM format".into()),
    }
    Ok(())
}

unsafe fn detect_sample_format(pwfx: *const WAVEFORMATEX) -> SampleFmt {
    let tag = (*pwfx).wFormatTag;
    let bits = (*pwfx).wBitsPerSample;
    if tag == WAVE_FORMAT_IEEE_FLOAT_TAG && bits == 32 {
        return SampleFmt::Float32;
    }
    if tag == WAVE_FORMAT_PCM_TAG && bits == 16 {
        return SampleFmt::Pcm16;
    }
    if tag == WAVE_FORMAT_EXTENSIBLE_TAG {
        let ext = &*(pwfx as *const WAVEFORMATEXTENSIBLE);
        let sub = std::ptr::addr_of!(ext.SubFormat).read_unaligned();
        if sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT && bits == 32 {
            return SampleFmt::Float32;
        }
        if sub == KSDATAFORMAT_SUBTYPE_PCM && bits == 16 {
            return SampleFmt::Pcm16;
        }
    }
    SampleFmt::Raw
}

struct MirrorSession {
    cap_audio: IAudioClient,
    cap_client: IAudioCaptureClient,
    ren_audio: IAudioClient,
    ren_client: IAudioRenderClient,
    ren_buf_frames: u32,
    block_align: usize,
    sample_fmt: SampleFmt,
}

impl MirrorSession {
    fn open(enumerator: &IMMDeviceEnumerator, source_id: &str, target_id: &str) -> Result<Self, String> {
        if source_id == target_id {
            return Err("Source and Target output devices must be different".to_string());
        }

        let src_h = HSTRING::from(source_id);
        let dst_h = HSTRING::from(target_id);
        let src_dev = unsafe { enumerator.GetDevice(PCWSTR(src_h.as_ptr())) }
            .map_err(|e| format!("Source device unavailable: {e}"))?;
        let dst_dev = unsafe { enumerator.GetDevice(PCWSTR(dst_h.as_ptr())) }
            .map_err(|e| format!("Target device unavailable: {e}"))?;

        let cap_audio: IAudioClient = unsafe { src_dev.Activate(CLSCTX_ALL, None) }
            .map_err(|e| format!("Activate source IAudioClient failed: {e}"))?;
        let ren_audio: IAudioClient = unsafe { dst_dev.Activate(CLSCTX_ALL, None) }
            .map_err(|e| format!("Activate target IAudioClient failed: {e}"))?;

        let pwfx = unsafe { cap_audio.GetMixFormat() }
            .map_err(|e| format!("GetMixFormat failed: {e}"))?;
        let _fmt_guard = FormatGuard(pwfx);

        let block_align = unsafe { (*pwfx).nBlockAlign } as usize;
        let sample_fmt = unsafe { detect_sample_format(pwfx) };
        let channels=unsafe {(*pwfx).nChannels} as usize;
        let width=sample_fmt.bytes_per_sample().ok_or("Unsupported mirror format; use float32 or PCM16 audio")?;
        if channels==0 || block_align!=channels*width {
            return Err("Invalid source mix format block alignment".to_string());
        }

        // 30ms buffer duration in 100-ns units
        let hns_duration: i64 = 300_000;
        unsafe {
            cap_audio.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                hns_duration,
                0,
                pwfx,
                None,
            )
        }
        .map_err(|e| format!("Source loopback init failed: {e}"))?;

        let ren_flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        unsafe {
            ren_audio.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                ren_flags,
                hns_duration,
                0,
                pwfx,
                None,
            )
        }
        .map_err(|e| format!("Target render init failed: {e}"))?;

        let cap_client: IAudioCaptureClient = unsafe { cap_audio.GetService() }
            .map_err(|e| format!("GetService IAudioCaptureClient failed: {e}"))?;
        let ren_client: IAudioRenderClient = unsafe { ren_audio.GetService() }
            .map_err(|e| format!("GetService IAudioRenderClient failed: {e}"))?;
        let ren_buf_frames = unsafe { ren_audio.GetBufferSize() }
            .map_err(|e| format!("GetBufferSize failed: {e}"))?;

        unsafe { ren_audio.Start() }.map_err(|e| format!("Target Start failed: {e}"))?;
        if let Err(e)=unsafe {cap_audio.Start()} {
            let _=unsafe {ren_audio.Stop()};
            return Err(format!("Source Start failed: {e}"));
        }

        Ok(Self {
            cap_audio,
            cap_client,
            ren_audio,
            ren_client,
            ren_buf_frames,
            block_align,
            sample_fmt,
        })
    }

    fn pump_once(&self, gain_ui: f32) -> Result<(), String> {
        loop {
            let packet_len = unsafe { self.cap_client.GetNextPacketSize() }
                .map_err(|e| format!("GetNextPacketSize failed: {e}"))?;
            if packet_len == 0 {
                // Even with a silent capture source, detect a disconnected render sink.
                unsafe {self.ren_audio.GetCurrentPadding()}.map_err(|e|format!("Mirror render padding failed: {e}"))?;
                break;
            }
            let mut data_ptr: *mut u8 = std::ptr::null_mut();
            let mut frames: u32 = 0;
            let mut flags: u32 = 0;
            unsafe { self.cap_client.GetBuffer(&mut data_ptr, &mut frames, &mut flags, None, None) }
                .map_err(|e| format!("Capture GetBuffer failed: {e}"))?;
            let body=(|| -> Result<(),String>{
                if frames==0 {return Ok(());}
                let padding=unsafe {self.ren_audio.GetCurrentPadding()}.map_err(|e|format!("Mirror render padding failed: {e}"))?;
                let avail=self.ren_buf_frames.saturating_sub(padding);
                if avail<frames {return Ok(());} // ordinary backpressure: retain previous drop behavior
                let dst_ptr=unsafe {self.ren_client.GetBuffer(frames)}.map_err(|e|format!("Mirror render GetBuffer failed: {e}"))?;
                let rendered=(|| -> Result<u32,String>{
                    if (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)!=0 || data_ptr.is_null(){
                        return Ok(AUDCLNT_BUFFERFLAGS_SILENT.0 as u32);
                    }
                    if dst_ptr.is_null(){return Err("Mirror render buffer has no data pointer".into());}
                    let byte_len=(frames as usize)*self.block_align;
                    let source=unsafe {std::slice::from_raw_parts(data_ptr,byte_len)};
                    let target=unsafe {std::slice::from_raw_parts_mut(dst_ptr,byte_len)};
                    copy_scaled_frames(source,target,self.sample_fmt,gain_ui)?;
                    Ok(0)
                })();
                let render_flags=rendered.as_ref().copied().unwrap_or(AUDCLNT_BUFFERFLAGS_SILENT.0 as u32);
                finish_acquired_packet(rendered.map(|_|()),|| unsafe {self.ren_client.ReleaseBuffer(frames,render_flags)}
                    .map_err(|e|format!("Mirror render ReleaseBuffer failed: {e}")))
            })();
            finish_acquired_packet(body,|| unsafe {self.cap_client.ReleaseBuffer(frames)}
                .map_err(|e|format!("Mirror capture ReleaseBuffer failed: {e}")))?;
        }
        Ok(())
    }

}

impl Drop for MirrorSession {
    fn drop(&mut self) {
        unsafe {
            let _ = self.cap_audio.Stop();
            let _ = self.ren_audio.Stop();
        }
    }
}

pub fn spawn_audio_mirror(initial: AudioMirrorConfig) -> Result<AudioMirrorHandle, String> {
    let config = Arc::new(Mutex::new(Desired::new(initial)));
    let status = Arc::new(Mutex::new(Observed::<AudioMirrorStatus>::default()));
    let stop = Arc::new(AtomicBool::new(false));

    let cfg_t = Arc::clone(&config);
    let status_t = Arc::clone(&status);
    let stop_t = Arc::clone(&stop);

    let join = std::thread::Builder::new()
        .name("flowmix-mirror-mta".to_string())
        .spawn(move || {
            let Ok(_com) = ComGuard::init() else {
                *status_t.lock()=Observed::failed(AudioMirrorStatus{error:Some("COM MTA init failed".to_string()),..Default::default()});
                return;
            };
            let enumerator: IMMDeviceEnumerator =
                match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
                    Ok(e) => e,
                    Err(err) => {
                        *status_t.lock()=Observed::failed(AudioMirrorStatus{error:Some(format!("MMDeviceEnumerator failed: {err}")),..Default::default()});
                        return;
                    }
                };

            let mut session: Option<MirrorSession> = None;

            let mut session_config=None;
            let mut retry=RetryGate::<AudioMirrorConfig>::default();
            while !stop_t.load(Ordering::Acquire) {
                let desired=cfg_t.lock().clone();
                let generation=desired.generation;
                let cfg=desired.config;
                if !cfg.enabled {
                    session = None;
                    retry.clear();
                    *status_t.lock()=Observed::readback(generation,AudioMirrorStatus::default());
                    std::thread::park_timeout(Duration::from_millis(400));
                    continue;
                }

                if let Some((remaining,error))=retry.remaining(&cfg,Instant::now(),mirror_topology_matches) {
                    *status_t.lock()=Observed::readback(generation,AudioMirrorStatus{error:Some(error),..Default::default()});
                    std::thread::park_timeout(remaining);continue;
                }
                if session.is_none() || !session_config.as_ref().is_some_and(|old|mirror_topology_matches(old,&cfg)) {
                    session = None;
                    if cfg_t.lock().generation!=generation {continue;}
                    match (cfg.source_device_id.as_deref(), cfg.target_device_id.as_deref()) {
                        (Some(src), Some(dst)) if !src.is_empty() && !dst.is_empty() => {
                            match MirrorSession::open(&enumerator, src, dst) {
                                Ok(s) => {
                                    if cfg_t.lock().generation!=generation {continue;}
                                    session_config=Some(cfg.clone());
                                    session = Some(s);
                                }
                                Err(err) => {
                                    retry.record(cfg.clone(),Instant::now(),Duration::from_millis(1200),err.clone());
                                    *status_t.lock()=Observed::readback(generation,AudioMirrorStatus{error:Some(err),..Default::default()});
                                    std::thread::park_timeout(Duration::from_millis(1200));
                                    continue;
                                }
                            }
                        }
                        _ => {
                            retry.record(cfg.clone(),Instant::now(),Duration::from_millis(500),"Select Source and Target outputs".into());
                            *status_t.lock()=Observed::readback(generation,AudioMirrorStatus{error:Some("Select Source and Target outputs".to_string()),..Default::default()});
                            std::thread::park_timeout(Duration::from_millis(500));
                            continue;
                        }
                    }
                }

                if cfg_t.lock().generation!=generation {continue;}
                if let Some(ref s) = session {
                    if let Err(err) = s.pump_once(cfg.gain) {
                        retry.record(cfg.clone(),Instant::now(),Duration::from_millis(800),err.clone());
                        *status_t.lock()=Observed::readback(generation,AudioMirrorStatus{error:Some(err),..Default::default()});
                        session = None;
                        std::thread::park_timeout(Duration::from_millis(800));
                        continue;
                    }
                    let mut status=status_t.lock();
                    if status.generation!=Some(generation)||!status.value.active {
                        *status=Observed::readback(generation,AudioMirrorStatus{active:true,..Default::default()});
                    }
                }
                std::thread::sleep(Duration::from_millis(4));
            }
        })
        .map_err(|e| format!("Failed to spawn audio mirror thread: {e}"))?;

    Ok(AudioMirrorHandle {
        config,
        status,
        stop,
        worker_thread: join.thread().clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_raw_never_bypasses_gain_and_valid_zero_gain_is_silent() {
        let raw=[0x11,0x33,0x55,0x77];let mut output=[0xAB;4];
        assert!(copy_scaled_frames(&raw,&mut output,SampleFmt::Raw,0.0).is_err());
        assert_eq!(output,[0xAB;4]); // no passthrough; adapter refuses Raw before stream open
        let input=0.9f32.to_le_bytes();copy_scaled_frames(&input,&mut output,SampleFmt::Float32,0.0).unwrap();
        assert_eq!(f32::from_le_bytes(output),0.0);
        assert!(copy_scaled_frames(&raw,&mut output,SampleFmt::Float32,f32::NAN).is_err());
    }
    #[test]
    fn float_mirror_sanitizes_nonfinite_samples_without_changing_finite_unity_passthrough() {
        let input = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1.25, -0.0, 0.5];
        let src: Vec<_> = input.iter().flat_map(|sample| sample.to_le_bytes()).collect();
        let mut dst = vec![0u8; src.len()];
        for gain in [1.0, 0.99999, 0.5, 0.0] {
            copy_scaled_frames(&src, &mut dst, SampleFmt::Float32, gain).unwrap();
            let rendered: Vec<_> = dst.as_chunks::<4>().0.iter().map(|bytes| f32::from_le_bytes(*bytes)).collect();
            assert!(rendered.iter().all(|sample| sample.is_finite()));
            assert_eq!(&rendered[..3], &[0.0; 3]);
            if gain == 1.0 || gain == 0.99999 {
                assert_eq!(&dst[12..], &src[12..]); // Includes overs and negative zero.
            } else if gain == 0.5 {
                assert_eq!(&rendered[3..], &[0.3125, -0.0, 0.125]);
            } else {
                assert!(rendered.iter().all(|sample| sample.to_bits() == 0));
            }
        }
    }

    #[test]
    fn pcm16_unity_and_near_unity_preserve_all_extreme_sample_bytes() {
        let input = [i16::MIN, -1, 0, 1, i16::MAX];
        let src: Vec<_> = input.iter().flat_map(|sample| sample.to_le_bytes()).collect();
        let mut dst = vec![0u8; src.len()];
        for gain in [1.0, 0.99999] {
            copy_scaled_frames(&src, &mut dst, SampleFmt::Pcm16, gain).unwrap();
            assert_eq!(dst, src);
        }
    }

    #[test]
    fn mirror_float32_and_pcm16_gain_scaling_preserves_zero_clipping() {
        let f_in = [0.8f32.to_le_bytes(), (-0.6f32).to_le_bytes()].concat();
        let mut f_out = vec![0u8; 8];
        // gain_ui = 0.5 -> perceptual scalar = 0.25
        copy_scaled_frames(&f_in, &mut f_out, SampleFmt::Float32, 0.5).unwrap();
        let s0 = f32::from_le_bytes(f_out[0..4].try_into().unwrap());
        let s1 = f32::from_le_bytes(f_out[4..8].try_into().unwrap());
        assert!((s0 - 0.2).abs() < 1e-5);
        assert!((s1 - (-0.15)).abs() < 1e-5);

        let p_in = [20000i16.to_le_bytes(), (-16000i16).to_le_bytes()].concat();
        let mut p_out = vec![0u8; 4];
        copy_scaled_frames(&p_in, &mut p_out, SampleFmt::Pcm16, 0.5).unwrap();
        let p0 = i16::from_le_bytes(p_out[0..2].try_into().unwrap());
        let p1 = i16::from_le_bytes(p_out[2..4].try_into().unwrap());
        assert_eq!(p0, 5000);
        assert_eq!(p1, -4000);
    }
}
