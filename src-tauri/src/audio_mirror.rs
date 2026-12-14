use crate::models::{AudioMirrorConfig, AudioMirrorStatus};
use parking_lot::Mutex;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::Thread;
use std::time::Duration;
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

#[derive(Clone)]
pub struct AudioMirrorHandle {
    config: Arc<Mutex<AudioMirrorConfig>>,
    status: Arc<Mutex<AudioMirrorStatus>>,
    dirty: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    worker_thread: Thread,
}

impl AudioMirrorHandle {
    pub fn reload(&self, cfg: AudioMirrorConfig) {
        *self.config.lock() = cfg;
        self.dirty.store(true, Ordering::Release);
        self.worker_thread.unpark();
    }

    pub fn status(&self) -> AudioMirrorStatus {
        self.status.lock().clone()
    }

    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Release);
        self.dirty.store(true, Ordering::Release);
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
) {
    let g = gain_ui.clamp(0.0, 1.0);
    let scalar = g * g;
    let len = src.len().min(dst.len());
    if (scalar - 1.0).abs() < 1e-4 || fmt == SampleFmt::Raw {
        dst[..len].copy_from_slice(&src[..len]);
        return;
    }
    match fmt {
        SampleFmt::Float32 => {
            for (s_chunk, d_chunk) in src[..len].as_chunks::<4>().0.iter().zip(dst[..len].as_chunks_mut::<4>().0.iter_mut()) {
                let sample = f32::from_le_bytes(*s_chunk);
                let scaled = (sample * scalar).clamp(-1.0, 1.0);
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
        SampleFmt::Raw => {
            dst[..len].copy_from_slice(&src[..len]);
        }
    }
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
        if block_align == 0 {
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
        unsafe { cap_audio.Start() }.map_err(|e| format!("Source Start failed: {e}"))?;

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
                break;
            }
            let mut data_ptr: *mut u8 = std::ptr::null_mut();
            let mut frames: u32 = 0;
            let mut flags: u32 = 0;
            unsafe {
                self.cap_client
                    .GetBuffer(&mut data_ptr, &mut frames, &mut flags, None, None)
            }
            .map_err(|e| format!("Capture GetBuffer failed: {e}"))?;

            if frames > 0 {
                let padding = unsafe { self.ren_audio.GetCurrentPadding() }.unwrap_or(0);
                let avail = self.ren_buf_frames.saturating_sub(padding);
                if avail >= frames {
                    if let Ok(dst_ptr) = unsafe { self.ren_client.GetBuffer(frames) } {
                        let byte_len = (frames as usize) * self.block_align;
                        let is_silent = (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0;
                        if is_silent || data_ptr.is_null() {
                            let _ = unsafe {
                                self.ren_client
                                    .ReleaseBuffer(frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)
                            };
                        } else {
                            let src_slice = unsafe { std::slice::from_raw_parts(data_ptr, byte_len) };
                            let dst_slice = unsafe { std::slice::from_raw_parts_mut(dst_ptr, byte_len) };
                            copy_scaled_frames(src_slice, dst_slice, self.sample_fmt, gain_ui);
                            let _ = unsafe { self.ren_client.ReleaseBuffer(frames, 0) };
                        }
                    }
                }
            }

            let _ = unsafe { self.cap_client.ReleaseBuffer(frames) };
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
    let config = Arc::new(Mutex::new(initial));
    let status = Arc::new(Mutex::new(AudioMirrorStatus::default()));
    let dirty = Arc::new(AtomicBool::new(true));
    let stop = Arc::new(AtomicBool::new(false));

    let cfg_t = Arc::clone(&config);
    let status_t = Arc::clone(&status);
    let dirty_t = Arc::clone(&dirty);
    let stop_t = Arc::clone(&stop);

    let join = std::thread::Builder::new()
        .name("flowmix-mirror-mta".to_string())
        .spawn(move || {
            let Ok(_com) = ComGuard::init() else {
                status_t.lock().error = Some("COM MTA init failed".to_string());
                return;
            };
            let enumerator: IMMDeviceEnumerator =
                match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
                    Ok(e) => e,
                    Err(err) => {
                        status_t.lock().error = Some(format!("MMDeviceEnumerator failed: {err}"));
                        return;
                    }
                };

            let mut session: Option<MirrorSession> = None;

            while !stop_t.load(Ordering::Acquire) {
                let cfg = cfg_t.lock().clone();
                if !cfg.enabled {
                    session = None;
                    *status_t.lock() = AudioMirrorStatus {
                        active: false,
                        error: None,
                    };
                    dirty_t.store(false, Ordering::Release);
                    std::thread::park_timeout(Duration::from_millis(400));
                    continue;
                }

                if dirty_t.swap(false, Ordering::AcqRel) || session.is_none() {
                    session = None;
                    match (cfg.source_device_id.as_deref(), cfg.target_device_id.as_deref()) {
                        (Some(src), Some(dst)) if !src.is_empty() && !dst.is_empty() => {
                            match MirrorSession::open(&enumerator, src, dst) {
                                Ok(s) => {
                                    *status_t.lock() = AudioMirrorStatus {
                                        active: true,
                                        error: None,
                                    };
                                    session = Some(s);
                                }
                                Err(err) => {
                                    *status_t.lock() = AudioMirrorStatus {
                                        active: false,
                                        error: Some(err),
                                    };
                                    std::thread::park_timeout(Duration::from_millis(1200));
                                    continue;
                                }
                            }
                        }
                        _ => {
                            *status_t.lock() = AudioMirrorStatus {
                                active: false,
                                error: Some("Select Source and Target outputs".to_string()),
                            };
                            std::thread::park_timeout(Duration::from_millis(500));
                            continue;
                        }
                    }
                }

                if let Some(ref s) = session {
                    if let Err(err) = s.pump_once(cfg.gain) {
                        *status_t.lock() = AudioMirrorStatus {
                            active: false,
                            error: Some(err),
                        };
                        session = None;
                        std::thread::park_timeout(Duration::from_millis(800));
                        continue;
                    }
                }
                std::thread::sleep(Duration::from_millis(4));
            }
        })
        .map_err(|e| format!("Failed to spawn audio mirror thread: {e}"))?;

    Ok(AudioMirrorHandle {
        config,
        status,
        dirty,
        stop,
        worker_thread: join.thread().clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_float32_and_pcm16_gain_scaling_preserves_zero_clipping() {
        let f_in = [0.8f32.to_le_bytes(), (-0.6f32).to_le_bytes()].concat();
        let mut f_out = vec![0u8; 8];
        // gain_ui = 0.5 -> perceptual scalar = 0.25
        copy_scaled_frames(&f_in, &mut f_out, SampleFmt::Float32, 0.5);
        let s0 = f32::from_le_bytes(f_out[0..4].try_into().unwrap());
        let s1 = f32::from_le_bytes(f_out[4..8].try_into().unwrap());
        assert!((s0 - 0.2).abs() < 1e-5);
        assert!((s1 - (-0.15)).abs() < 1e-5);

        let p_in = [20000i16.to_le_bytes(), (-16000i16).to_le_bytes()].concat();
        let mut p_out = vec![0u8; 4];
        copy_scaled_frames(&p_in, &mut p_out, SampleFmt::Pcm16, 0.5);
        let p0 = i16::from_le_bytes(p_out[0..2].try_into().unwrap());
        let p1 = i16::from_le_bytes(p_out[2..4].try_into().unwrap());
        assert_eq!(p0, 5000);
        assert_eq!(p1, -4000);
    }
}
