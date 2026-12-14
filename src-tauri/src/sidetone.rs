use crate::audio_mirror::SampleFmt;
use crate::models::{SidetoneConfig, SidetoneStatus};
use parking_lot::Mutex;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::Thread;
use std::time::Duration;
use windows::core::{GUID, HSTRING, PCWSTR};
use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, IAudioCaptureClient, IAudioClient, IAudioRenderClient,
    IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX,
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

#[derive(Clone)]
pub struct SidetoneHandle {
    config: Arc<Mutex<SidetoneConfig>>,
    status: Arc<Mutex<SidetoneStatus>>,
    mic_muted: Arc<AtomicBool>,
    dirty: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    worker_thread: Thread,
}

impl SidetoneHandle {
    pub fn reload(&self, cfg: SidetoneConfig) {
        *self.config.lock() = cfg;
        self.dirty.store(true, Ordering::Release);
        self.worker_thread.unpark();
    }

    pub fn set_mic_muted(&self, muted: bool) {
        self.mic_muted.store(muted, Ordering::Release);
    }

    pub fn status(&self) -> SidetoneStatus {
        self.status.lock().clone()
    }

    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Release);
        self.dirty.store(true, Ordering::Release);
        self.worker_thread.unpark();
    }
}

/// Real-time mono/multi-channel voice DSP: 85Hz 1-pole HPF + smooth RMS/peak Noise Gate.
pub struct SidetoneDsp {
    hp_alpha: f32,
    prev_x: Vec<f32>,
    prev_y: Vec<f32>,
    gate_env: f32,
    hold_samples: usize,
    hold_counter: usize,
    pub gate_open: bool,
}

impl SidetoneDsp {
    pub fn new(sample_rate: u32, channels: usize) -> Self {
        let sr = (sample_rate.max(8000)) as f32;
        let rc = 1.0 / (2.0 * std::f32::consts::PI * 85.0);
        let dt = 1.0 / sr;
        let hp_alpha = (rc / (rc + dt)).clamp(0.5, 0.999);
        let ch = channels.max(1);
        Self {
            hp_alpha,
            prev_x: vec![0.0; ch],
            prev_y: vec![0.0; ch],
            gate_env: 0.0,
            hold_samples: ((sr * 0.16) as usize).max(1),
            hold_counter: 0,
            gate_open: false,
        }
    }

    /// Processes an audio buffer in-place (`samples_interleaved`), applying HPF, Gate, and Gain.
    pub fn process_f32(
        &mut self,
        samples: &mut [f32],
        channels: usize,
        gate_threshold: f32,
        gain_ui: f32,
        mic_muted: bool,
    ) {
        let ch = channels.max(1);
        if mic_muted || samples.is_empty() {
            samples.fill(0.0);
            self.gate_env = 0.0;
            self.gate_open = false;
            return;
        }

        if self.prev_x.len() != ch {
            self.prev_x.resize(ch, 0.0);
            self.prev_y.resize(ch, 0.0);
        }

        // First apply 85Hz high-pass per channel and measure frame peak
        let mut frame_peak = 0.0f32;
        for frame in samples.chunks_mut(ch) {
            for (c, s) in frame.iter_mut().enumerate() {
                let x = *s;
                let y = self.hp_alpha * (self.prev_y[c] + x - self.prev_x[c]);
                self.prev_x[c] = x;
                self.prev_y[c] = y;
                *s = y;
                let a = y.abs();
                if a > frame_peak {
                    frame_peak = a;
                }
            }
        }

        let frames = samples.len() / ch;
        let thr = gate_threshold.clamp(0.0, 0.5);
        let above = thr <= 0.0005 || frame_peak >= thr;
        if above {
            self.hold_counter = self.hold_samples;
            self.gate_open = true;
        } else if self.hold_counter > frames {
            self.hold_counter -= frames;
            self.gate_open = true;
        } else {
            self.hold_counter = 0;
            self.gate_open = false;
        }

        let target_gate = if self.gate_open { 1.0 } else { 0.0 };
        let g = gain_ui.clamp(0.0, 1.0);
        let scalar = g * g;
        let coeff = if target_gate > self.gate_env { 0.02 } else { 0.0025 };

        for frame in samples.chunks_mut(ch) {
            self.gate_env += (target_gate - self.gate_env) * coeff;
            let amp = self.gate_env * scalar;
            for s in frame.iter_mut() {
                *s = (*s * amp).clamp(-0.98, 0.98);
            }
        }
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

unsafe fn detect_format(pwfx: *const WAVEFORMATEX) -> SampleFmt {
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

struct SidetoneSession {
    cap_audio: IAudioClient,
    cap_client: IAudioCaptureClient,
    ren_audio: IAudioClient,
    ren_client: IAudioRenderClient,
    ren_buf_frames: u32,
    sample_rate: u32,
    channels: usize,
    block_align: usize,
    sample_fmt: SampleFmt,
    dsp: SidetoneDsp,
    scratch: Vec<f32>,
}

impl SidetoneSession {
    fn open(
        enumerator: &IMMDeviceEnumerator,
        input_id: Option<&str>,
        output_id: Option<&str>,
    ) -> Result<Self, String> {
        let cap_dev = match input_id.filter(|s| !s.is_empty()) {
            Some(id) => {
                let h = HSTRING::from(id);
                unsafe { enumerator.GetDevice(PCWSTR(h.as_ptr())) }
                    .map_err(|e| format!("Mic unavailable: {e}"))?
            }
            None => unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, eConsole) }
                .map_err(|e| format!("No default microphone: {e}"))?,
        };

        let ren_dev = match output_id.filter(|s| !s.is_empty()) {
            Some(id) => {
                let h = HSTRING::from(id);
                unsafe { enumerator.GetDevice(PCWSTR(h.as_ptr())) }
                    .map_err(|e| format!("Target headphones unavailable: {e}"))?
            }
            None => unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
                .map_err(|e| format!("No default headphones output: {e}"))?,
        };

        let cap_audio: IAudioClient = unsafe { cap_dev.Activate(CLSCTX_ALL, None) }
            .map_err(|e| format!("Mic IAudioClient failed: {e}"))?;
        let ren_audio: IAudioClient = unsafe { ren_dev.Activate(CLSCTX_ALL, None) }
            .map_err(|e| format!("Headphones IAudioClient failed: {e}"))?;

        let pwfx = unsafe { cap_audio.GetMixFormat() }
            .map_err(|e| format!("Mic GetMixFormat failed: {e}"))?;
        let _fmt_guard = FormatGuard(pwfx);

        let sample_rate = unsafe { (*pwfx).nSamplesPerSec }.max(8000);
        let channels = unsafe { (*pwfx).nChannels }.max(1) as usize;
        let block_align = unsafe { (*pwfx).nBlockAlign } as usize;
        let sample_fmt = unsafe { detect_format(pwfx) };
        if block_align == 0 {
            return Err("Invalid microphone format".to_string());
        }

        // Low-latency 20ms shared buffer
        let hns_duration: i64 = 200_000;
        unsafe {
            cap_audio.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, hns_duration, 0, pwfx, None)
        }
        .map_err(|e| format!("Mic capture Initialize failed: {e}"))?;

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
        .map_err(|e| format!("Sidetone render Initialize failed: {e}"))?;

        let cap_client: IAudioCaptureClient = unsafe { cap_audio.GetService() }
            .map_err(|e| format!("GetService IAudioCaptureClient failed: {e}"))?;
        let ren_client: IAudioRenderClient = unsafe { ren_audio.GetService() }
            .map_err(|e| format!("GetService IAudioRenderClient failed: {e}"))?;
        let ren_buf_frames = unsafe { ren_audio.GetBufferSize() }
            .map_err(|e| format!("GetBufferSize failed: {e}"))?;

        unsafe { ren_audio.Start() }.map_err(|e| format!("Sidetone Start failed: {e}"))?;
        unsafe { cap_audio.Start() }.map_err(|e| format!("Mic Start failed: {e}"))?;

        Ok(Self {
            cap_audio,
            cap_client,
            ren_audio,
            ren_client,
            ren_buf_frames,
            sample_rate,
            channels,
            block_align,
            sample_fmt,
            dsp: SidetoneDsp::new(sample_rate, channels),
            scratch: Vec::with_capacity(2048),
        })
    }

    fn pump_once(&mut self, cfg: &SidetoneConfig, mic_muted: bool) -> Result<bool, String> {
        let max_drift_frames = ((self.sample_rate as f32) * 0.035) as u32;
        loop {
            let packet_len = unsafe { self.cap_client.GetNextPacketSize() }
                .map_err(|e| format!("Sidetone GetNextPacketSize failed: {e}"))?;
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
            .map_err(|e| format!("Sidetone GetBuffer failed: {e}"))?;

            if frames > 0 {
                let padding = unsafe { self.ren_audio.GetCurrentPadding() }.unwrap_or(0);
                let avail = self.ren_buf_frames.saturating_sub(padding);
                // Drift protection: skip packet if render queue already holds > 35ms
                if padding <= max_drift_frames && avail >= frames {
                    if let Ok(dst_ptr) = unsafe { self.ren_client.GetBuffer(frames) } {
                        let is_silent = (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0;
                        if is_silent || mic_muted || data_ptr.is_null() {
                            self.dsp.gate_open = false;
                            let _ = unsafe {
                                self.ren_client
                                    .ReleaseBuffer(frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)
                            };
                        } else {
                            let sample_count = (frames as usize) * self.channels;
                            self.scratch.clear();
                            self.scratch.resize(sample_count, 0.0);
                            let byte_len = (frames as usize) * self.block_align;
                            let src = unsafe { std::slice::from_raw_parts(data_ptr, byte_len) };

                            match self.sample_fmt {
                                SampleFmt::Float32 => {
                                    for (i, ch) in src.as_chunks::<4>().0.iter().take(sample_count).enumerate() {
                                        self.scratch[i] =
                                            f32::from_le_bytes([ch[0], ch[1], ch[2], ch[3]]);
                                    }
                                    self.dsp.process_f32(
                                        &mut self.scratch,
                                        self.channels,
                                        cfg.gate_threshold,
                                        cfg.gain,
                                        mic_muted,
                                    );
                                    let dst = unsafe {
                                        std::slice::from_raw_parts_mut(dst_ptr, byte_len)
                                    };
                                    for (s, ch) in
                                        self.scratch.iter().zip(dst.as_chunks_mut::<4>().0.iter_mut())
                                    {
                                        ch.copy_from_slice(&s.to_le_bytes());
                                    }
                                }
                                SampleFmt::Pcm16 => {
                                    for (i, ch) in src.as_chunks::<2>().0.iter().take(sample_count).enumerate() {
                                        let v = i16::from_le_bytes([ch[0], ch[1]]) as f32 / 32768.0;
                                        self.scratch[i] = v;
                                    }
                                    self.dsp.process_f32(
                                        &mut self.scratch,
                                        self.channels,
                                        cfg.gate_threshold,
                                        cfg.gain,
                                        mic_muted,
                                    );
                                    let dst = unsafe {
                                        std::slice::from_raw_parts_mut(dst_ptr, byte_len)
                                    };
                                    for (s, ch) in
                                        self.scratch.iter().zip(dst.as_chunks_mut::<2>().0.iter_mut())
                                    {
                                        let q = (*s * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
                                        ch.copy_from_slice(&q.to_le_bytes());
                                    }
                                }
                                SampleFmt::Raw => {
                                    let dst = unsafe {
                                        std::slice::from_raw_parts_mut(dst_ptr, byte_len)
                                    };
                                    dst.copy_from_slice(src);
                                }
                            }
                            let _ = unsafe { self.ren_client.ReleaseBuffer(frames, 0) };
                        }
                    }
                }
            }

            let _ = unsafe { self.cap_client.ReleaseBuffer(frames) };
        }
        Ok(self.dsp.gate_open)
    }
}

impl Drop for SidetoneSession {
    fn drop(&mut self) {
        unsafe {
            let _ = self.cap_audio.Stop();
            let _ = self.ren_audio.Stop();
        }
    }
}

pub fn spawn_sidetone_engine(
    initial: SidetoneConfig,
    initial_mic_muted: bool,
) -> Result<SidetoneHandle, String> {
    let config = Arc::new(Mutex::new(initial));
    let status = Arc::new(Mutex::new(SidetoneStatus::default()));
    let mic_muted = Arc::new(AtomicBool::new(initial_mic_muted));
    let dirty = Arc::new(AtomicBool::new(true));
    let stop = Arc::new(AtomicBool::new(false));

    let cfg_t = Arc::clone(&config);
    let status_t = Arc::clone(&status);
    let muted_t = Arc::clone(&mic_muted);
    let dirty_t = Arc::clone(&dirty);
    let stop_t = Arc::clone(&stop);

    let join = std::thread::Builder::new()
        .name("flowmix-sidetone-mta".to_string())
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

            let mut session: Option<SidetoneSession> = None;

            while !stop_t.load(Ordering::Acquire) {
                let cfg = cfg_t.lock().clone();
                if !cfg.enabled {
                    session = None;
                    *status_t.lock() = SidetoneStatus::default();
                    dirty_t.store(false, Ordering::Release);
                    std::thread::park_timeout(Duration::from_millis(400));
                    continue;
                }

                if dirty_t.swap(false, Ordering::AcqRel) || session.is_none() {
                    session = None;
                    match SidetoneSession::open(
                        &enumerator,
                        cfg.input_device_id.as_deref(),
                        cfg.output_device_id.as_deref(),
                    ) {
                        Ok(s) => {
                            *status_t.lock() = SidetoneStatus {
                                active: true,
                                gate_open: false,
                                error: None,
                            };
                            session = Some(s);
                        }
                        Err(err) => {
                            *status_t.lock() = SidetoneStatus {
                                active: false,
                                gate_open: false,
                                error: Some(err),
                            };
                            std::thread::park_timeout(Duration::from_millis(1200));
                            continue;
                        }
                    }
                }

                if let Some(ref mut s) = session {
                    let muted = muted_t.load(Ordering::Acquire);
                    match s.pump_once(&cfg, muted) {
                        Ok(gate_open) => {
                            let mut st = status_t.lock();
                            st.active = true;
                            st.gate_open = gate_open && !muted;
                            st.error = None;
                        }
                        Err(err) => {
                            *status_t.lock() = SidetoneStatus {
                                active: false,
                                gate_open: false,
                                error: Some(err),
                            };
                            session = None;
                            std::thread::park_timeout(Duration::from_millis(800));
                            continue;
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(3));
            }
        })
        .map_err(|e| format!("Failed to spawn sidetone thread: {e}"))?;

    Ok(SidetoneHandle {
        config,
        status,
        mic_muted,
        dirty,
        stop,
        worker_thread: join.thread().clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidetone_dsp_hpf_removes_dc_and_noise_gate_blocks_quiet_floor() {
        let mut dsp = SidetoneDsp::new(48000, 1);

        // Constant DC offset should settle well below input magnitude via 85Hz HPF
        let mut dc = vec![0.5f32; 4800];
        dsp.process_f32(&mut dc, 1, 0.01, 1.0, false);
        assert!(dc.last().unwrap().abs() < 0.05);

        // Quiet fan noise below gate threshold (0.08) -> closes cleanly to ~0
        let mut dsp2 = SidetoneDsp::new(48000, 1);
        let mut quiet: Vec<f32> = (0..1024)
            .map(|i| 0.015 * ((i as f32) * 0.1).sin())
            .collect();
        dsp2.process_f32(&mut quiet, 1, 0.08, 1.0, false);
        assert!(!dsp2.gate_open);
        assert!(quiet.iter().all(|v| v.abs() < 1e-4));

        // Voice burst above gate threshold -> opens gate
        let mut loud: Vec<f32> = (0..1024)
            .map(|i| 0.45 * ((i as f32) * 0.08).sin())
            .collect();
        dsp2.process_f32(&mut loud, 1, 0.08, 1.0, false);
        assert!(dsp2.gate_open);
        assert!(loud.iter().any(|v| v.abs() > 0.02));

        // Muted mic forces instantaneous silence
        dsp2.process_f32(&mut loud, 1, 0.08, 1.0, true);
        assert!(!dsp2.gate_open);
        assert!(loud.iter().all(|v| *v == 0.0));
    }
}
