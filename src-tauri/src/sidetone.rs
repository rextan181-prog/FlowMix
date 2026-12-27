use crate::audio_extra_settings::{Desired, Observed, sidetone_topology_matches};
use crate::audio_mirror::{SampleFmt,monitor_safety::{MonitorEndpoints,resolve_monitor_pair,follows_default,monitor_mic_muted,finish_acquired_packet,RetryGate}};
use crate::models::{SidetoneConfig, SidetoneStatus};
use parking_lot::Mutex;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::Thread;
use std::time::{Duration,Instant};
use windows::core::{GUID, HSTRING, PCWSTR};
use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, IAudioCaptureClient, IAudioClient, IAudioRenderClient,
    IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, EDataFlow, AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX,
    WAVEFORMATEXTENSIBLE,
};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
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
    config: Arc<Mutex<Desired<SidetoneConfig>>>,
    status: Arc<Mutex<Observed<SidetoneStatus>>>,
    mic_muted: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    worker_thread: Thread,
}

impl SidetoneHandle {
    pub fn reload(&self, cfg: SidetoneConfig) {
        self.config.lock().replace(cfg);
        self.worker_thread.unpark();
    }
    pub(crate) fn generation(&self) -> u64 {self.config.lock().generation}
    pub(crate) fn desired_matches(&self, cfg:&SidetoneConfig)->bool {self.config.lock().config==*cfg}

    pub fn set_mic_muted(&self, muted: bool) {
        self.mic_muted.store(muted, Ordering::Release);
    }

    pub fn status(&self) -> SidetoneStatus {
        let desired=self.config.lock();
        let generation=desired.generation;
        let observed=self.status.lock();
        let pending=observed.pending(generation);
        let mut value=if pending {SidetoneStatus::default()}else{observed.value.clone()};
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
        if mic_muted {
            samples.fill(0.0);
            self.reset_signal_state();
            return;
        }
        if samples.is_empty() {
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
                *s = self.high_pass_sample(c, *s);
                let a = s.abs();
                if a > frame_peak {
                    frame_peak = a;
                }
            }
        }

        let frames = samples.len() / ch;
        let (target_gate, coeff) = self.gate_transition(frames, gate_threshold, frame_peak);
        let g = gain_ui.clamp(0.0, 1.0);
        let scalar = g * g;

        for frame in samples.chunks_mut(ch) {
            self.gate_env += (target_gate - self.gate_env) * coeff;
            let amp = self.gate_env * scalar;
            for s in frame.iter_mut() {
                *s = (*s * amp).clamp(-0.98, 0.98);
            }
        }
    }

    fn high_pass_sample(&mut self, channel: usize, x: f32) -> f32 {
        let y = self.hp_alpha * (self.prev_y[channel] + x - self.prev_x[channel]);
        if !x.is_finite() || !y.is_finite() {
            // A bad Float32 packet (or overflowing filter intermediate)
            // must not permanently poison the recursive history of this channel.
            self.prev_x[channel] = 0.0;
            self.prev_y[channel] = 0.0;
            return 0.0;
        }
        self.prev_x[channel] = x;
        self.prev_y[channel] = y;
        y
    }

    // One transition per complete packet: a silent packet must not be split
    // into smaller decisions, which would change the gate's hysteresis.
    fn gate_transition(&mut self, frames: usize, gate_threshold: f32, frame_peak: f32) -> (f32, f32) {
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
        let coeff = if target_gate > self.gate_env { 0.02 } else { 0.0025 };
        (target_gate, coeff)
    }

    // Mute/discontinuity fences stale recursive state from the next audible packet.
    fn reset_signal_state(&mut self) {
        self.prev_x.fill(0.0);
        self.prev_y.fill(0.0);
        self.gate_env = 0.0;
        self.hold_counter = 0;
        self.gate_open = false;
    }

    // A WASAPI SILENT packet is timed silence, not a state reset. Advance
    // the identical filter and gate state directly; the rendered samples
    // are discarded, so no scratch allocation or sample pointer is needed.
    fn advance_silence(&mut self, frames: usize, gate_threshold: f32) {
        if frames == 0 {
            return;
        }
        let mut frame_peak = 0.0f32;
        for _ in 0..frames {
            for c in 0..self.prev_x.len() {
                frame_peak = frame_peak.max(self.high_pass_sample(c, 0.0).abs());
            }
        }
        let (target_gate, coeff) = self.gate_transition(frames, gate_threshold, frame_peak);
        for _ in 0..frames {
            self.gate_env += (target_gate - self.gate_env) * coeff;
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

fn device_id(device:&IMMDevice)->Result<String,String>{
    let raw=unsafe {device.GetId()}.map_err(|e|format!("Monitor endpoint identity unavailable: {e}"))?;
    if raw.is_null(){return Err("Monitor endpoint identity unavailable".into());}
    let id=unsafe {raw.to_string()};
    unsafe {CoTaskMemFree(Some(raw.0 as *const c_void))};
    let id=id.map_err(|e|format!("Monitor endpoint identity invalid: {e}"))?;
    if id.is_empty(){return Err("Monitor endpoint identity unavailable".into());}
    Ok(id)
}
fn default_id(enumerator:&IMMDeviceEnumerator,flow:EDataFlow)->Result<String,String>{
    let device=unsafe {enumerator.GetDefaultAudioEndpoint(flow,eConsole)}.map_err(|e|format!("No confirmed monitoring default endpoint: {e}"))?;
    device_id(&device)
}
fn current_endpoints(enumerator:&IMMDeviceEnumerator,cfg:&SidetoneConfig)->Result<MonitorEndpoints,String>{
    let input=if follows_default(cfg.input_device_id.as_deref()){Some(default_id(enumerator,eCapture)?)}else{None};
    let output=if follows_default(cfg.output_device_id.as_deref()){Some(default_id(enumerator,eRender)?)}else{None};
    resolve_monitor_pair(cfg.input_device_id.as_deref(),cfg.output_device_id.as_deref(),input.as_deref(),output.as_deref())
}
struct SidetoneSession {
    endpoints:MonitorEndpoints,
    cap_volume:IAudioEndpointVolume,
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
    fn open(enumerator:&IMMDeviceEnumerator,endpoints:MonitorEndpoints)->Result<Self,String>{
        let input=HSTRING::from(endpoints.input.as_str());
        let output=HSTRING::from(endpoints.output.as_str());
        let cap_dev=unsafe {enumerator.GetDevice(PCWSTR(input.as_ptr()))}.map_err(|e|format!("Mic unavailable: {e}"))?;
        let ren_dev=unsafe {enumerator.GetDevice(PCWSTR(output.as_ptr()))}.map_err(|e|format!("Target headphones unavailable: {e}"))?;
        if device_id(&cap_dev)?!=endpoints.input || device_id(&ren_dev)?!=endpoints.output {
            return Err("Monitoring endpoint identity changed before opening".into());
        }
        let cap_volume:IAudioEndpointVolume=unsafe {cap_dev.Activate(CLSCTX_ALL,None)}
            .map_err(|e|format!("Captured microphone mute cannot be verified: {e}"))?;
        let _verified_mute=unsafe {cap_volume.GetMute()}.map_err(|e|format!("Captured microphone mute cannot be verified: {e}"))?;

        let cap_audio: IAudioClient = unsafe { cap_dev.Activate(CLSCTX_ALL, None) }
            .map_err(|e| format!("Mic IAudioClient failed: {e}"))?;
        let ren_audio: IAudioClient = unsafe { ren_dev.Activate(CLSCTX_ALL, None) }
            .map_err(|e| format!("Headphones IAudioClient failed: {e}"))?;

        let pwfx = unsafe { cap_audio.GetMixFormat() }
            .map_err(|e| format!("Mic GetMixFormat failed: {e}"))?;
        let _fmt_guard = FormatGuard(pwfx);

        let sample_rate = unsafe { (*pwfx).nSamplesPerSec }.max(8000);
        let channels = unsafe { (*pwfx).nChannels } as usize;
        let block_align = unsafe { (*pwfx).nBlockAlign } as usize;
        let sample_fmt = unsafe { detect_format(pwfx) };
        let width=sample_fmt.bytes_per_sample().ok_or("Unsupported sidetone format; use float32 or PCM16 audio")?;
        if channels==0 || block_align!=channels*width {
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
        if let Err(e)=unsafe {cap_audio.Start()} {
            let _=unsafe {ren_audio.Stop()};
            return Err(format!("Mic Start failed: {e}"));
        }

        Ok(Self {
            endpoints,
            cap_volume,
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

    fn pump_once(&mut self,cfg:&SidetoneConfig,global_muted:bool)->Result<bool,String>{
        let mic_muted=monitor_mic_muted(global_muted,unsafe {self.cap_volume.GetMute()}.map(|m|m.as_bool()).map_err(|e|e.to_string()))?;
        if mic_muted {self.dsp.reset_signal_state();}
        let max_drift_frames=((self.sample_rate as f32)*0.035) as u32;
        loop {
            let packet_len=unsafe {self.cap_client.GetNextPacketSize()}.map_err(|e|format!("Sidetone GetNextPacketSize failed: {e}"))?;
            if packet_len==0 {
                unsafe {self.ren_audio.GetCurrentPadding()}.map_err(|e|format!("Sidetone render padding failed: {e}"))?;
                break;
            }
            let mut data_ptr:*mut u8=std::ptr::null_mut();let mut frames=0u32;let mut flags=0u32;
            unsafe {self.cap_client.GetBuffer(&mut data_ptr,&mut frames,&mut flags,None,None)}
                .map_err(|e|format!("Sidetone GetBuffer failed: {e}"))?;
            let body=(||->Result<(),String>{
                if flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0 {
                    self.dsp.reset_signal_state();
                }
                if frames==0 {return Ok(());}
                let padding=unsafe {self.ren_audio.GetCurrentPadding()}.map_err(|e|format!("Sidetone render padding failed: {e}"))?;
                let avail=self.ren_buf_frames.saturating_sub(padding);
                if padding>max_drift_frames || avail<frames {return Ok(());} // valid drift/backpressure drop
                let dst_ptr=unsafe {self.ren_client.GetBuffer(frames)}.map_err(|e|format!("Sidetone render GetBuffer failed: {e}"))?;
                let rendered=(||->Result<u32,String>{
                    if mic_muted {
                        return Ok(AUDCLNT_BUFFERFLAGS_SILENT.0 as u32);
                    }
                    if (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)!=0 || data_ptr.is_null(){
                        // Never dereference a SILENT packet's pointer. Advance
                        // prior DSP state without treating short silence as mute.
                        self.dsp.advance_silence(frames as usize, cfg.gate_threshold);
                        return Ok(AUDCLNT_BUFFERFLAGS_SILENT.0 as u32);
                    }
                    if dst_ptr.is_null(){return Err("Sidetone render buffer has no data pointer".into());}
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
                        SampleFmt::Raw => return Err("Unsupported sidetone format; processing refused".into()),
                    }
                    Ok(0)
                })();
                let render_flags=rendered.as_ref().copied().unwrap_or(AUDCLNT_BUFFERFLAGS_SILENT.0 as u32);
                finish_acquired_packet(rendered.map(|_|()),||unsafe {self.ren_client.ReleaseBuffer(frames,render_flags)}
                    .map_err(|e|format!("Sidetone render ReleaseBuffer failed: {e}")))
            })();
            finish_acquired_packet(body,||unsafe {self.cap_client.ReleaseBuffer(frames)}
                .map_err(|e|format!("Sidetone capture ReleaseBuffer failed: {e}")))?;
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
    let config = Arc::new(Mutex::new(Desired::new(initial)));
    let status = Arc::new(Mutex::new(Observed::<SidetoneStatus>::default()));
    let mic_muted = Arc::new(AtomicBool::new(initial_mic_muted));
    let stop = Arc::new(AtomicBool::new(false));

    let cfg_t = Arc::clone(&config);
    let status_t = Arc::clone(&status);
    let muted_t = Arc::clone(&mic_muted);
    let stop_t = Arc::clone(&stop);

    let join = std::thread::Builder::new()
        .name("flowmix-sidetone-mta".to_string())
        .spawn(move || {
            let Ok(_com) = ComGuard::init() else {
                *status_t.lock()=Observed::failed(SidetoneStatus{error:Some("COM MTA init failed".to_string()),..Default::default()});
                return;
            };
            let enumerator: IMMDeviceEnumerator =
                match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
                    Ok(e) => e,
                    Err(err) => {
                        *status_t.lock()=Observed::failed(SidetoneStatus{error:Some(format!("MMDeviceEnumerator failed: {err}")),..Default::default()});
                        return;
                    }
                };

            let mut session: Option<SidetoneSession> = None;

            let mut session_config=None;
            let mut retry=RetryGate::<SidetoneConfig>::default();
            let mut next_default_probe=Instant::now();
            const DEFAULT_PROBE:Duration=Duration::from_millis(100);
            while !stop_t.load(Ordering::Acquire) {
                let desired=cfg_t.lock().clone();
                let generation=desired.generation;
                let cfg=desired.config;
                if !cfg.enabled {
                    session = None;
                    retry.clear();
                    *status_t.lock()=Observed::readback(generation,SidetoneStatus::default());
                    std::thread::park_timeout(Duration::from_millis(400));
                    continue;
                }

                if let Some((remaining,error))=retry.remaining(&cfg,Instant::now(),sidetone_topology_matches) {
                    *status_t.lock()=Observed::readback(generation,SidetoneStatus{error:Some(error),..Default::default()});
                    std::thread::park_timeout(remaining);continue;
                }
                let implicit=follows_default(cfg.input_device_id.as_deref())||follows_default(cfg.output_device_id.as_deref());
                if implicit && session.is_some() && Instant::now()>=next_default_probe {
                    next_default_probe=Instant::now()+DEFAULT_PROBE;
                    match current_endpoints(&enumerator,&cfg) {
                        Ok(pair)=> {
                            if session.as_ref().is_some_and(|s|s.endpoints!=pair){
                                session=None;
                                *status_t.lock()=Observed::default();
                            }
                        },
                        Err(err)=>{
                            session=None;
                            retry.record(cfg.clone(),Instant::now(),Duration::from_millis(400),err.clone());
                            *status_t.lock()=Observed::readback(generation,SidetoneStatus{error:Some(err),..Default::default()});
                            std::thread::park_timeout(Duration::from_millis(400));continue;
                        }
                    }
                }
                if session.is_none() || !session_config.as_ref().is_some_and(|old|sidetone_topology_matches(old,&cfg)) {
                    session = None;
                    if cfg_t.lock().generation!=generation {continue;}
                    *status_t.lock()=Observed::default();
                    match current_endpoints(&enumerator,&cfg).and_then(|pair|SidetoneSession::open(&enumerator,pair)) {
                        Ok(s) => {
                            if cfg_t.lock().generation!=generation {continue;}
                            if implicit && !current_endpoints(&enumerator,&cfg).is_ok_and(|pair|pair==s.endpoints){
                                // Default changed/unknown during opening, never pump this stale pair.
                                retry.record(cfg.clone(),Instant::now(),DEFAULT_PROBE,"Monitoring default changed during opening; retrying".into());
                                *status_t.lock()=Observed::readback(generation,SidetoneStatus{error:Some("Monitoring default changed during opening; retrying".into()),..Default::default()});
                                drop(s);std::thread::park_timeout(DEFAULT_PROBE);continue;
                            }
                            next_default_probe=Instant::now()+DEFAULT_PROBE;
                            session_config=Some(cfg.clone());
                            session = Some(s);
                        }
                        Err(err) => {
                            retry.record(cfg.clone(),Instant::now(),Duration::from_millis(1200),err.clone());
                            *status_t.lock()=Observed::readback(generation,SidetoneStatus{error:Some(err),..Default::default()});
                            std::thread::park_timeout(Duration::from_millis(1200));
                            continue;
                        }
                    }
                }

                if cfg_t.lock().generation!=generation {continue;}
                if let Some(ref mut s) = session {
                    let muted = muted_t.load(Ordering::Acquire);
                    match s.pump_once(&cfg, muted) {
                        Ok(gate_open) => {
                            *status_t.lock()=Observed::readback(generation,SidetoneStatus{active:true,gate_open:gate_open && !muted,..Default::default()});
                        }
                        Err(err) => {
                            retry.record(cfg.clone(),Instant::now(),Duration::from_millis(800),err.clone());
                            *status_t.lock()=Observed::readback(generation,SidetoneStatus{error:Some(err),..Default::default()});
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
        stop,
        worker_thread: join.thread().clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidetone_recovers_nonfinite_history_without_poisoning_other_channels() {
        let mut dsp = SidetoneDsp::new(48000, 2);
        let mut reference = SidetoneDsp::new(48000, 2);
        let mut bad = [f32::NAN, 0.2, f32::INFINITY, 0.3, f32::NEG_INFINITY, -0.4];
        let mut expected = [0.0, 0.2, 0.0, 0.3, 0.0, -0.4];
        dsp.process_f32(&mut bad, 2, 0.0, 1.0, false);
        reference.process_f32(&mut expected, 2, 0.0, 1.0, false);
        assert_eq!(bad, expected);
        let mut next = [0.2, -0.3, 0.4, 0.6];
        let mut next_expected = next;
        dsp.process_f32(&mut next, 2, 0.0, 1.0, false);
        reference.process_f32(&mut next_expected, 2, 0.0, 1.0, false);
        assert_eq!(next, next_expected);
        assert!(next.iter().all(|sample| sample.is_finite()));
    }

    #[test]
    fn sidetone_recovers_if_finite_extreme_samples_overflow_the_filter() {
        let mut dsp = SidetoneDsp::new(48000, 1);
        let mut extreme = [f32::MAX, -f32::MAX];
        dsp.process_f32(&mut extreme, 1, 0.0, 1.0, false);
        assert!(extreme.iter().all(|sample| sample.is_finite()));
        let mut next = [0.2; 8];
        dsp.process_f32(&mut next, 1, 0.0, 1.0, false);
        assert!(next.iter().all(|sample| sample.is_finite()));
        assert!(next.iter().any(|sample| sample.abs() > 0.0));
    }

    #[test]
    fn sidetone_explicit_mute_and_native_mute_fence_clear_old_signal_and_hold() {
        for native_mute in [false, true] {
            let mut dsp = SidetoneDsp::new(48000, 1);
            let mut loud = [0.5; 4800];
            dsp.process_f32(&mut loud, 1, 0.05, 1.0, false);
            assert!(dsp.gate_open && dsp.hold_counter > 0);
            if native_mute {
                // The native pump's mute branch may have no acquired packet.
                dsp.reset_signal_state();
            } else {
                let mut muted = [0.5; 16];
                dsp.process_f32(&mut muted, 1, 0.05, 1.0, true);
                assert!(muted.iter().all(|sample| *sample == 0.0));
            }
            assert_eq!(dsp.hold_counter, 0);
            assert!(!dsp.gate_open);
            let mut quiet = [0.0; 480];
            dsp.process_f32(&mut quiet, 1, 0.05, 1.0, false);
            assert!(quiet.iter().all(|sample| *sample == 0.0));
            assert!(!dsp.gate_open);
        }
    }

    #[test]
    fn sidetone_silent_capture_advances_state_like_timed_zero_pcm() {
        let mut dsp = SidetoneDsp::new(48000, 1);
        let mut reference = SidetoneDsp::new(48000, 1);
        let mut loud = [0.5; 4800];
        let mut reference_loud = loud;
        dsp.process_f32(&mut loud, 1, 0.05, 1.0, false);
        reference.process_f32(&mut reference_loud, 1, 0.05, 1.0, false);
        let x_storage = dsp.prev_x.as_ptr();
        let y_storage = dsp.prev_y.as_ptr();
        let capacity = (dsp.prev_x.capacity(), dsp.prev_y.capacity());
        for frames in [480, 4000, 2048, 3200] {
            dsp.advance_silence(frames, 0.05);
            let mut zero = vec![0.0; frames];
            reference.process_f32(&mut zero, 1, 0.05, 1.0, false);
            assert_eq!(dsp.prev_x, reference.prev_x);
            assert_eq!(dsp.prev_y, reference.prev_y);
            assert_eq!(dsp.gate_env, reference.gate_env);
            assert_eq!(dsp.hold_counter, reference.hold_counter);
            assert_eq!(dsp.gate_open, reference.gate_open);
            if frames == 480 {
                assert!(dsp.gate_open);
            }
        }
        assert!(!dsp.gate_open);
        // Long silence exceeds the native 2048-sample initial scratch capacity,
        // but the silent path has no scratch and does not resize its histories.
        assert_eq!(dsp.prev_x.as_ptr(), x_storage);
        assert_eq!(dsp.prev_y.as_ptr(), y_storage);
        assert_eq!((dsp.prev_x.capacity(), dsp.prev_y.capacity()), capacity);
        let mut next = [0.3; 64];
        let mut expected = next;
        dsp.process_f32(&mut next, 1, 0.05, 1.0, false);
        reference.process_f32(&mut expected, 1, 0.05, 1.0, false);
        assert_eq!(next, expected);
    }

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
