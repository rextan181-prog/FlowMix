//! Native proof acquisition/notification RAII proposal for the Recovery v2
//! coordinator. Do not call from UI thread. No automatic discovery or startup
//! replay. Integration must compute RawScopeEvidence from the complete held
//! endpoint registry (union notifications + fresh enumeration BEFORE UI dedup).
use crate::recovery_observer::{CallbackFence, EventId, Observer, Origin, Pair};
use recovery_v2::{
    identity::{EvidenceSample, InstanceEvidence, Observation, OwnerEvidence, SessionState},
    policy::NativeFault,
    schema::{Field, NativeValue, SessionKey, Stamp},
};
use sha2::{Digest, Sha256};
use std::{
    ffi::c_void,
    marker::PhantomData,
    mem::size_of,
    path::Path,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError},
        Arc,
    },
    thread::Thread,
};
use windows::core::{implement, IUnknown, Interface, Ref, BOOL, GUID, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, S_FALSE, S_OK, WAIT_TIMEOUT};
use windows::Win32::Media::Audio::{
    AudioSessionDisconnectReason, AudioSessionState, AudioSessionStateActive,
    AudioSessionStateInactive, IAudioSessionControl, IAudioSessionControl2, IAudioSessionEvents,
    IAudioSessionEvents_Impl, IAudioSessionManager2, IAudioSessionNotification,
    IAudioSessionNotification_Impl, IMMDevice, ISimpleAudioVolume, DEVICE_STATE_ACTIVE,
};
use windows::Win32::Security::{
    GetTokenInformation, TokenSessionId, TokenStatistics, TokenUser, TOKEN_QUERY, TOKEN_STATISTICS,
    TOKEN_USER,
};
use windows::Win32::System::Com::{
    CoCreateGuid, CoGetApartmentType, CoTaskMemFree, APTTYPE, APTTYPEQUALIFIER, APTTYPE_MTA,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessId, GetProcessTimes, OpenProcess, OpenProcessToken,
    QueryFullProcessImageNameW, WaitForSingleObject, PROCESS_NAME_FORMAT,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};

const MAX_ID: usize = 8192;
fn valid_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_ID && !value.contains('\0')
}
fn is_mta() -> bool {
    let (mut kind, mut qualifier) = (APTTYPE::default(), APTTYPEQUALIFIER::default());
    unsafe { CoGetApartmentType(&mut kind, &mut qualifier) }.is_ok() && kind == APTTYPE_MTA
}
fn checked_advance(counter: &AtomicU64, valid: &AtomicBool) -> Option<u64> {
    if !valid.load(Ordering::Acquire) {
        return None;
    }
    for _ in 0..8 {
        let old = counter.load(Ordering::Acquire);
        let Some(next) = old.checked_add(1) else {
            valid.store(false, Ordering::Release);
            return None;
        };
        if counter
            .compare_exchange(old, next, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            return valid.load(Ordering::Acquire).then_some(next);
        }
    }
    valid.store(false, Ordering::Release);
    None
}
/// One run-wide topology clock, not one counter per register/re-register. A
/// rebuilt observer can never silently revive an old ticket/ownership epoch.
pub struct TopologyClock {
    revision: AtomicU64,
    valid: AtomicBool,
}
impl Default for TopologyClock {
    fn default() -> Self {
        Self {
            revision: AtomicU64::new(1),
            valid: AtomicBool::new(true),
        }
    }
}
impl TopologyClock {
    pub fn token(&self) -> Option<u64> {
        if !self.valid.load(Ordering::Acquire) {
            return None;
        }
        let v = self.revision.load(Ordering::Acquire);
        self.valid.load(Ordering::Acquire).then_some(v)
    }
    pub fn changed(&self) -> Option<u64> {
        checked_advance(&self.revision, &self.valid)
    }
    pub fn invalidate(&self) {
        self.valid.store(false, Ordering::Release)
    }
}
struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}
fn open_token(process: HANDLE) -> Option<OwnedHandle> {
    let mut h = HANDLE::default();
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut h) }.ok()?;
    Some(OwnedHandle(h))
}
fn token_u32(token: HANDLE) -> Option<u32> {
    let (mut data, mut size) = (0u32, 0u32);
    unsafe {
        GetTokenInformation(
            token,
            TokenSessionId,
            Some((&mut data as *mut u32).cast()),
            size_of::<u32>() as u32,
            &mut size,
        )
    }
    .ok()?;
    (size as usize == size_of::<u32>()).then_some(data)
}
fn token_statistics(token: HANDLE) -> Option<TOKEN_STATISTICS> {
    let mut data = TOKEN_STATISTICS::default();
    let mut size = 0;
    unsafe {
        GetTokenInformation(
            token,
            TokenStatistics,
            Some((&mut data as *mut TOKEN_STATISTICS).cast()),
            size_of::<TOKEN_STATISTICS>() as u32,
            &mut size,
        )
    }
    .ok()?;
    (size as usize == size_of::<TOKEN_STATISTICS>()).then_some(data)
}
/// Validate SID pointer bounds before constructing a slice or trusting the OS
/// token buffer's SID header. SID layout: revision + count + authority[6] + n*u32.
fn sid_bytes(buffer: &[u8], base: usize, sid_address: usize) -> Option<&[u8]> {
    let offset = sid_address.checked_sub(base)?;
    let remaining = buffer.get(offset..)?;
    if remaining.len() < 8 || remaining[0] != 1 || remaining[1] > 15 {
        return None;
    }
    let len = 8usize.checked_add(4usize.checked_mul(remaining[1] as usize)?)?;
    remaining.get(..len)
}
fn token_sid(token: HANDLE) -> Option<Vec<u8>> {
    let mut required = 0u32;
    let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut required) };
    if required < size_of::<TOKEN_USER>() as u32 || required > 65536 {
        return None;
    }
    let mut buffer = vec![0usize; (required as usize).div_ceil(size_of::<usize>())];
    let mut actual = 0;
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            required,
            &mut actual,
        )
    }
    .ok()?;
    if actual < size_of::<TOKEN_USER>() as u32 || actual > required {
        return None;
    }
    // Aligned storage, initialized TOKEN_USER on success, validate its SID pointer against actual byte bounds.
    let user = unsafe { &*(buffer.as_ptr().cast::<TOKEN_USER>()) };
    let bytes =
        unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), actual as usize) };
    Some(sid_bytes(bytes, bytes.as_ptr() as usize, user.User.Sid.0 as usize)?.to_vec())
}
fn scope_string(session: u32, auth_high: i32, auth_low: u32, sid: &[u8]) -> String {
    let hash = Sha256::digest(sid)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    format!(
        "sid-sha256:{hash};terminal:{session};logon:{:08x}{:08x}",
        auth_high as u32, auth_low
    )
}
fn logon_scope(process: HANDLE) -> Option<String> {
    let t = open_token(process)?;
    let stats = token_statistics(t.0)?;
    let sid = token_sid(t.0)?;
    Some(scope_string(
        token_u32(t.0)?,
        stats.AuthenticationId.HighPart,
        stats.AuthenticationId.LowPart,
        &sid,
    ))
}
pub fn current_logon_scope() -> Option<String> {
    logon_scope(unsafe { GetCurrentProcess() })
}
fn creation(process: HANDLE) -> Option<u64> {
    let (mut c, mut e, mut k, mut u) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    unsafe { GetProcessTimes(process, &mut c, &mut e, &mut k, &mut u) }.ok()?;
    let stamp = ((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64;
    (stamp != 0).then_some(stamp)
}
fn image(process: HANDLE) -> Option<String> {
    let mut buffer = vec![0u16; 32768];
    let mut len = buffer.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        )
    }
    .ok()?;
    let result = String::from_utf16(buffer.get(..len as usize)?).ok()?;
    (valid_id(&result) && Path::new(&result).is_absolute()).then_some(result)
}
struct HeldProcess {
    handle: OwnedHandle,
    pid: u32,
    created: u64,
    image: String,
    logon: String,
    nonce: u64,
}
impl HeldProcess {
    fn open(pid: u32, expected_logon: &str, nonce: u64) -> Option<Self> {
        if pid == 0 || pid == std::process::id() || nonce == 0 || !valid_id(expected_logon) {
            return None;
        }
        let handle = OwnedHandle(
            unsafe {
                OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                    false,
                    pid,
                )
            }
            .ok()?,
        );
        if unsafe { GetProcessId(handle.0) } != pid
            || unsafe { WaitForSingleObject(handle.0, 0) } != WAIT_TIMEOUT
        {
            return None;
        }
        let created = creation(handle.0)?;
        let image = image(handle.0)?;
        let logon = logon_scope(handle.0)?;
        let result = Self {
            handle,
            pid,
            created,
            image,
            logon,
            nonce,
        };
        (result.logon == expected_logon && result.current()).then_some(result)
    }
    fn current(&self) -> bool {
        (unsafe { GetProcessId(self.handle.0) }) == self.pid
            && (unsafe { WaitForSingleObject(self.handle.0, 0) }) == WAIT_TIMEOUT
            && creation(self.handle.0) == Some(self.created)
            && image(self.handle.0).as_deref() == Some(self.image.as_str())
            && logon_scope(self.handle.0).as_deref() == Some(self.logon.as_str())
    }
}
fn strict_pwstr(value: PWSTR) -> Option<String> {
    if value.is_null() {
        return None;
    }
    let text = unsafe { value.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(value.0 as *const c_void)) };
    text.filter(|s| valid_id(s))
}
pub fn raw_instance_identifier(ctrl: &IAudioSessionControl2) -> Option<String> {
    strict_pwstr(unsafe { ctrl.GetSessionInstanceIdentifier() }.ok()?)
}
fn device_id(device: &IMMDevice) -> Option<String> {
    strict_pwstr(unsafe { device.GetId() }.ok()?)
}
fn owner_pid(ctrl: &IAudioSessionControl2) -> Option<u32> {
    // windows-rs's high-level GetProcessId returns Ok for shared-process S_*.
    if unsafe { ctrl.IsSystemSoundsSession() } != S_FALSE {
        return None;
    }
    let mut pid = 0;
    let hr = unsafe { (ctrl.vtable().GetProcessId)(ctrl.as_raw(), &mut pid) };
    (hr == S_OK && pid != 0).then_some(pid)
}
fn session_state(ctrl: &IAudioSessionControl2) -> Option<SessionState> {
    match unsafe { ctrl.GetState() }.ok()? {
        s if s == AudioSessionStateActive => Some(SessionState::Active),
        s if s == AudioSessionStateInactive => Some(SessionState::Inactive),
        _ => None,
    }
}
fn exact_unknown<T: Interface>(value: &T) -> Option<IUnknown> {
    value.cast::<IUnknown>().ok()
}
fn same_unknown<T: Interface>(held: &IUnknown, other: &T) -> bool {
    exact_unknown(other).is_some_and(|u| u.as_raw() == held.as_raw())
}
/// Ephemeral identity for deduplicating references to the SAME held IUnknown.
/// Never persist or compare after releasing the native control object.
pub fn raw_control_id<T: Interface>(control: &T) -> Option<usize> {
    exact_unknown(control).map(|u| u.as_raw() as usize)
}
fn event_id(guid: GUID) -> EventId {
    let mut b = [0u8; 16];
    b[..4].copy_from_slice(&guid.data1.to_be_bytes());
    b[4..6].copy_from_slice(&guid.data2.to_be_bytes());
    b[6..8].copy_from_slice(&guid.data3.to_be_bytes());
    b[8..].copy_from_slice(&guid.data4);
    EventId(b)
}

#[implement(IAudioSessionEvents)]
struct SessionEvents {
    observer: Arc<Observer>,
    clock: Arc<TopologyClock>,
    worker: Thread,
}
impl SessionEvents {
    fn lose(&self) {
        self.observer.disconnect();
        let _ = self.clock.changed();
        self.worker.unpark();
    }
}
impl IAudioSessionEvents_Impl for SessionEvents_Impl {
    fn OnDisplayNameChanged(&self, _: &PCWSTR, _: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnIconPathChanged(&self, _: &PCWSTR, _: *const GUID) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnSimpleVolumeChanged(
        &self,
        volume: f32,
        muted: BOOL,
        ctx: *const GUID,
    ) -> windows::core::Result<()> {
        // Context pointer is callback-borrowed; copy only while callback is live.
        let context = if ctx.is_null() {
            None
        } else {
            Some(event_id(unsafe { *ctx }))
        };
        let _ = self
            .observer
            .simple_change(context, volume, muted.as_bool());
        self.worker.unpark();
        Ok(())
    }
    fn OnChannelVolumeChanged(
        &self,
        _: u32,
        _: *const f32,
        _: u32,
        _: *const GUID,
    ) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnGroupingParamChanged(&self, _: *const GUID, _: *const GUID) -> windows::core::Result<()> {
        self.lose();
        Ok(())
    }
    fn OnStateChanged(&self, state: AudioSessionState) -> windows::core::Result<()> {
        if state != AudioSessionStateActive && state != AudioSessionStateInactive {
            self.lose()
        }
        Ok(())
    }
    fn OnSessionDisconnected(&self, _: AudioSessionDisconnectReason) -> windows::core::Result<()> {
        self.lose();
        Ok(())
    }
}
/// Keeps both COM control and callback references until same-MTA unregister.
/// Registry must close these before CoUninitialize, never in callback.
struct Registration {
    control: IAudioSessionControl2,
    callback: IAudioSessionEvents,
    observer: Arc<Observer>,
    clock: Arc<TopologyClock>,
    registered: bool,
    _mta: PhantomData<Rc<()>>,
}
impl Registration {
    fn attach(
        control: &IAudioSessionControl2,
        clock: Arc<TopologyClock>,
        worker: Thread,
    ) -> Option<Self> {
        if !is_mta() {
            return None;
        }
        let observer = Arc::new(Observer::new(64)?);
        let callback: IAudioSessionEvents = SessionEvents {
            observer: observer.clone(),
            clock: clock.clone(),
            worker,
        }
        .into();
        unsafe { control.RegisterAudioSessionNotification(&callback) }.ok()?;
        let registration = Self {
            control: control.clone(),
            callback,
            observer,
            clock,
            registered: true,
            _mta: PhantomData,
        };
        registration.clock.changed()?;
        Some(registration)
    }
    fn close(&mut self) -> Result<(), NativeFault> {
        if !self.registered {
            return Ok(());
        }
        self.registered = false;
        self.observer.disconnect();
        let _ = self.clock.changed();
        if !is_mta() {
            return Err(NativeFault("session observer closed outside MTA"));
        }
        unsafe {
            self.control
                .UnregisterAudioSessionNotification(&self.callback)
        }
        .map_err(|_| NativeFault("session observer unregister failed"))
    }
}
impl Drop for Registration {
    fn drop(&mut self) {
        let _ = self.close();
    }
}
/// Supplied by run-wide held registry, not by UI. Recompute from raw unique
/// IUnknown objects before/after reads (no app/session display fallback).
#[derive(Debug, Clone, Copy)]
pub struct RawScopeEvidence {
    pub complete: bool,
    pub exact_matches: u32,
    /// Global registry freshness for this read, NOT the persisted scope epoch.
    pub registry_revision: u64,
}
impl RawScopeEvidence {
    fn current(self, clock: &TopologyClock) -> bool {
        self.complete && self.exact_matches == 1 && clock.token() == Some(self.registry_revision)
    }
}
/// One held exact session. Reuse across polls only when same IUnknown object;
/// replacement requires new nonce/registration and topology change.
pub struct HeldSession {
    registration: Registration,
    volume: ISimpleAudioVolume,
    unknown: IUnknown,
    device: IMMDevice,
    endpoint: String,
    instance: String,
    process: HeldProcess,
    session_nonce: u64,
    observer_run: String,
    app_key: String,
}
impl HeldSession {
    /// Registry MUST supply the actual render device from whose session manager
    /// this exact control came; session_nonce must be run-wide monotonically
    /// nonreused per observer rebind/gap. It is the stable per-scope epoch, never
    /// the moving global registry revision. No UI ID.
    #[allow(clippy::too_many_arguments)]
    pub fn attach(
        control: &IAudioSessionControl2,
        device: &IMMDevice,
        expected_logon: &str,
        app_key: String,
        observer_run: String,
        process_nonce: u64,
        session_nonce: u64,
        clock: Arc<TopologyClock>,
        worker: Thread,
    ) -> Option<Self> {
        if !is_mta()
            || session_nonce == 0
            || !valid_id(&app_key)
            || observer_run.is_empty()
            || observer_run.len() > 256
            || observer_run.contains('\0')
        {
            return None;
        }
        let pid = owner_pid(control)?;
        session_state(control)?;
        let native_instance = raw_instance_identifier(control)?;
        if unsafe { device.GetState() }.ok()? != DEVICE_STATE_ACTIVE {
            return None;
        }
        let endpoint = device_id(device)?;
        let process = HeldProcess::open(pid, expected_logon, process_nonce)?;
        let unknown = exact_unknown(control)?;
        let volume = control.cast::<ISimpleAudioVolume>().ok()?;
        if !same_unknown(&unknown, &volume) {
            return None;
        }
        let registration = Registration::attach(control, clock, worker)?;
        let result = Self {
            registration,
            volume,
            unknown,
            device: device.clone(),
            endpoint,
            instance: native_instance,
            process,
            session_nonce,
            observer_run,
            app_key,
        };
        result.current_identity().then_some(result)
    }
    pub fn same_control(&self, control: &IAudioSessionControl2) -> bool {
        same_unknown(&self.unknown, control)
    }
    pub fn endpoint_id(&self) -> &str {
        &self.endpoint
    }
    #[allow(dead_code)] // Standalone helper retained; actual call site uses exact session_key/context.
    pub fn instance_id(&self) -> &str {
        &self.instance
    }
    #[allow(dead_code)] // Standalone helper retained; actual call site uses exact session_key/context.
    pub fn pid(&self) -> u32 {
        self.process.pid
    }
    #[allow(dead_code)] // Standalone helper retained; actual call site uses exact session_key/context.
    pub fn process_created(&self) -> u64 {
        self.process.created
    }
    #[allow(dead_code)] // Standalone helper retained; actual call site uses exact session_key/context.
    pub fn image_identity(&self) -> &str {
        &self.process.image
    }
    pub fn app_key(&self) -> &str {
        &self.app_key
    }
    pub fn control_id(&self) -> usize {
        self.unknown.as_raw() as usize
    }
    /// Registry key, not sufficient proof to write; fresh observation required.
    pub fn session_key(&self) -> SessionKey {
        SessionKey {
            logon_scope: self.process.logon.clone(),
            endpoint_id: self.endpoint.clone(),
            session_instance_id: self.instance.clone(),
            pid: self.process.pid,
            process_created: self.process.created,
            image_identity: self.process.image.clone(),
        }
    }

    pub fn close(mut self) -> Result<(), NativeFault> {
        self.registration.close()
    }
    /// Invoke after cancelling policy/journal scope, even for an unchanged
    /// manual value. Manual action itself must remain available outside adapter.
    pub fn manual_intent(&self, field: Field) -> Option<u64> {
        self.registration.observer.manual_intent(field)
    }
    /// Call instead of manual_intent before an ordinary user setter, after the
    /// coordinator cancelled prior scope. Optional GUID correlation only: if
    /// unavailable, manual action still proceeds through ordinary UI path.
    pub fn prepare_manual_context(&self, intended: NativeValue) -> Option<GUID> {
        if !intended.valid() {
            return None;
        }
        let generation = self.manual_intent(intended.field())?;
        let before = self.read_pair().ok()?;
        let (after, origin) = match intended {
            NativeValue::VolumeBits(bits) => (
                Pair::from_raw(f32::from_bits(bits), before.muted)?,
                Origin::ManualVolume,
            ),
            NativeValue::Mute(mute) => (
                Pair::from_raw(before.raw_volume(), mute)?,
                Origin::ManualMute,
            ),
        };
        let guid = unsafe { CoCreateGuid() }.ok()?;
        self.registration
            .observer
            .arm(generation, event_id(guid), after, origin)
            .then_some(guid)
    }
    /// Cheap field-specific callback continuity check. This is not a full native identity proof.
    pub fn field_generation(&self, field: Field) -> Option<u64> {
        self.registration.observer.token(field)
    }
    /// Call when ordinary raw setter fallback is required; both fields become
    /// review-only for this held observer even if the fallback is a no-op.
    pub fn invalidate_for_manual_fallback(&self) {
        self.registration.observer.invalidate();
    }
    /// A known exact-session user setter. Coordinator must cancel the intended
    /// field first. Unlike automation, manual intent is never blocked: on error
    /// caller may use the ordinary user setter, with both fields invalidated.
    /// Does not update pinned preference, journal or claim a verified readback.
    #[allow(dead_code)] // Standalone helper retained; actual call site uses exact session_key/context.
    pub fn write_manual_known(&self, intended: NativeValue) -> Result<(), NativeFault> {
        let result = (|| {
            if !self.current_identity() {
                return Err(NativeFault("manual identity unavailable"));
            }
            let guid = self
                .prepare_manual_context(intended)
                .ok_or(NativeFault("manual context unavailable"))?;
            if !self.current_identity() {
                return Err(NativeFault("manual identity changed"));
            }
            let result = match intended {
                NativeValue::VolumeBits(bits) => unsafe {
                    self.volume.SetMasterVolume(f32::from_bits(bits), &guid)
                },
                NativeValue::Mute(mute) => unsafe { self.volume.SetMute(mute, &guid) },
            };
            result.map_err(|_| NativeFault("manual setter failed; readback required"))
        })();
        if result.is_err() {
            self.invalidate_for_manual_fallback();
        }
        result
    }
    fn current_identity(&self) -> bool {
        is_mta()
            && self.registration.observer.token(Field::Volume).is_some()
            && owner_pid(&self.registration.control) == Some(self.process.pid)
            && session_state(&self.registration.control).is_some()
            && raw_instance_identifier(&self.registration.control).as_deref()
                == Some(self.instance.as_str())
            && unsafe { self.device.GetState() }.ok() == Some(DEVICE_STATE_ACTIVE)
            && device_id(&self.device).as_deref() == Some(self.endpoint.as_str())
            && same_unknown(&self.unknown, &self.registration.control)
            && same_unknown(&self.unknown, &self.volume)
            && self.process.current()
    }
    fn evidence(&self, field: Field, scope: RawScopeEvidence) -> Option<EvidenceSample> {
        if !scope.current(&self.registration.clock) {
            return None;
        }
        let generation = self.registration.observer.token(field)?;
        if !self.current_identity() {
            return None;
        }
        let state = session_state(&self.registration.control)?;
        if !self.registration.observer.token_matches(field, generation)
            || !scope.current(&self.registration.clock)
        {
            return None;
        }
        Some(EvidenceSample {
            logon_scope: self.process.logon.clone(),
            endpoint_id: self.endpoint.clone(),
            instance: InstanceEvidence::NativeExact(self.instance.clone()),
            owner: OwnerEvidence::Single,
            session_pid: self.process.pid,
            process_pid: self.process.pid,
            process_created: self.process.created,
            image_identity: self.process.image.clone(),
            process_alive: true,
            process_handle_nonce: self.process.nonce,
            session_handle_nonce: self.session_nonce,
            state,
            complete_raw_scope: scope.complete,
            exact_matches: scope.exact_matches,
            observer_run: self.observer_run.clone(),
            observer_active: true,
            observer_generation: generation,
            // Stable while this exact held observer remains continuous. An
            // unrelated new app changes raw registry revision, not this lease.
            topology_generation: self.session_nonce,
            app_key: self.app_key.clone(),
        })
    }
    fn read_pair(&self) -> Result<Pair, NativeFault> {
        let raw = unsafe { self.volume.GetMasterVolume() }
            .map_err(|_| NativeFault("native scalar read failed"))?;
        let muted = unsafe { self.volume.GetMute() }
            .map_err(|_| NativeFault("native mute read failed"))?
            .as_bool();
        Pair::from_raw(raw, muted).ok_or(NativeFault("native scalar outside finite 0..1"))
    }
    fn observe_pair(
        &self,
        field: Field,
        scope: &mut impl FnMut() -> Option<RawScopeEvidence>,
    ) -> Result<Option<(Observation, Pair, u64)>, NativeFault> {
        let Some(before_scope) = scope() else {
            return Ok(None);
        };
        let Some(before) = self.evidence(field, before_scope) else {
            return Ok(None);
        };
        let pair = self.read_pair()?;
        let Some(after_scope) = scope() else {
            return Ok(None);
        };
        if after_scope.registry_revision != before_scope.registry_revision {
            return Ok(None);
        }
        let Some(after) = self.evidence(field, after_scope) else {
            return Ok(None);
        };
        let value = match field {
            Field::Volume => NativeValue::volume(pair.raw_volume())
                .ok_or(NativeFault("invalid native scalar"))?,
            Field::Mute => NativeValue::Mute(pair.muted),
        };
        Ok(Observation::from_evidence(&before, &after, field, value)
            .map(|o| (o, pair, after_scope.registry_revision)))
    }
    pub fn observe(
        &self,
        field: Field,
        mut scope: impl FnMut() -> Option<RawScopeEvidence>,
    ) -> Result<Option<Observation>, NativeFault> {
        self.observe_pair(field, &mut scope)
            .map(|o| o.map(|(o, _, _)| o))
    }
    /// Adapter side of coordinator NativeIo::write_verified, called ONLY after
    /// durable prepare receipt and policy token validation. HRESULT is not
    /// proof; coordinator must observe exact readback afterwards. Does not
    /// invoke journal, auto-retry, or write a replacement session.
    pub fn write_verified<C>(
        &self,
        expected: &Observation,
        intended: NativeValue,
        stamp: &Stamp,
        origin: Origin,
        mut scope: impl FnMut() -> Option<RawScopeEvidence>,
        claim: impl FnOnce() -> Option<C>,
    ) -> Result<(), NativeFault> {
        let origin_ok = matches!(
            (intended.field(), origin),
            (
                Field::Volume,
                Origin::TemporaryVolume | Origin::ReviewVolume
            ) | (Field::Mute, Origin::TemporaryMute | Origin::ReviewMute)
        );
        if !origin_ok
            || !stamp.valid()
            || stamp.run != expected.run()
            || stamp.external_generation != expected.external_generation()
            || stamp.topology_generation != expected.topology_generation()
            || !intended.valid()
            || intended.field() != expected.scope().field
        {
            return Err(NativeFault("invalid prepared stamp/value"));
        }
        let Some((observed, before_pair, _)) = self.observe_pair(intended.field(), &mut scope)?
        else {
            return Err(NativeFault("native identity/readback unavailable"));
        };
        if &observed != expected {
            return Err(NativeFault("native state changed before setter"));
        }
        if observed.value() == intended {
            return Ok(());
        } // no setter, no callback expected
        let after_pair = match intended {
            NativeValue::VolumeBits(bits) => {
                Pair::from_raw(f32::from_bits(bits), before_pair.muted)
            }
            NativeValue::Mute(mute) => Pair::from_raw(before_pair.raw_volume(), mute),
        }
        .ok_or(NativeFault("invalid intended pair"))?;
        let guid = unsafe { CoCreateGuid() }
            .map_err(|_| NativeFault("cannot create native event GUID"))?;
        if !self.registration.observer.arm(
            expected.external_generation(),
            event_id(guid),
            after_pair,
            origin,
        ) {
            return Err(NativeFault("observer changed while arming setter"));
        }
        let Some((final_observed, final_pair, registry_revision)) =
            self.observe_pair(intended.field(), &mut scope)?
        else {
            return Err(NativeFault("native preflight unavailable"));
        };
        if &final_observed != expected
            || final_pair != before_pair
            || !self
                .registration
                .observer
                .token_matches(intended.field(), expected.external_generation())
            || self.registration.clock.token() != Some(registry_revision)
        {
            return Err(NativeFault("native preflight changed"));
        }
        // There is no atomic OS CAS. External write after this final check can
        // still race the setter; coordinator must never restore over uncertainty.
        // Claim is a nonblocking, one-shot cancellation/deadline guard supplied
        // by the bridge and held through COM return. Claim only after preflight.
        let _claim = claim().ok_or(NativeFault("native write cancelled before setter"))?;
        match intended {
            NativeValue::VolumeBits(bits) => unsafe {
                self.volume.SetMasterVolume(f32::from_bits(bits), &guid)
            },
            NativeValue::Mute(mute) => unsafe { self.volume.SetMute(mute, &guid) },
        }
        .map_err(|_| NativeFault("native setter failed; readback required"))
    }
}

/// Transfer an AddRef'd control ONLY within the same process-wide MTA. The
/// registration/receiver is !Send and checks MTA on attach/drain/drop; callback
/// refuses other apartments. No cross-apartment raw pointer transport.
struct MtaControl(IAudioSessionControl);
// SAFETY: created only after callback CoGetApartmentType == MTA, drained by
// same-process MTA registration owner; interface references never leave MTA.
unsafe impl Send for MtaControl {}
#[implement(IAudioSessionNotification)]
struct CreatedNotifier {
    sender: SyncSender<MtaControl>,
    valid: Arc<AtomicBool>,
    callbacks: Arc<CallbackFence>,
    clock: Arc<TopologyClock>,
    worker: Thread,
}
impl IAudioSessionNotification_Impl for CreatedNotifier_Impl {
    fn OnSessionCreated(&self, newsession: Ref<IAudioSessionControl>) -> windows::core::Result<()> {
        if !self.valid.load(Ordering::Acquire) {
            return Ok(());
        }
        let Some(callback) = self.callbacks.enter() else {
            self.valid.store(false, Ordering::Release);
            let _ = self.clock.changed();
            self.worker.unpark();
            return Ok(());
        };
        if self.clock.changed().is_none() || !is_mta() {
            self.valid.store(false, Ordering::Release);
            self.worker.unpark();
            return Ok(());
        }
        // Docs require maintaining a reference to callback-created sessions; no
        // registration/unregistration, no scanning, no blocking queue send.
        if newsession
            .cloned()
            .is_none_or(|control| self.sender.try_send(MtaControl(control)).is_err())
        {
            self.valid.store(false, Ordering::Release)
        }
        // Close bump/enqueue gap: no complete proof while callback is active,
        // and a second revision change precedes releasing its fence.
        let _ = self.clock.changed();
        drop(callback);
        self.worker.unpark();
        Ok(())
    }
}
/// Endpoint session creation observer. Register BEFORE GetSessionEnumerator +
/// GetCount; maintain registry union of notifications & enumeration, not only
/// enum. `complete()` is necessary but NOT sufficient for complete raw scope.
pub struct CreatedBatch {
    pub controls: Vec<IAudioSessionControl>,
    pub drained: bool,
}
pub struct EndpointRegistration {
    manager: IAudioSessionManager2,
    callback: IAudioSessionNotification,
    receiver: Receiver<MtaControl>,
    valid: Arc<AtomicBool>,
    callbacks: Arc<CallbackFence>,
    clock: Arc<TopologyClock>,
    registered: bool,
    queue_capacity: usize,
    _mta: PhantomData<Rc<()>>,
}
impl EndpointRegistration {
    pub fn attach(
        manager: &IAudioSessionManager2,
        clock: Arc<TopologyClock>,
        worker: Thread,
        queue_capacity: usize,
    ) -> Option<Self> {
        if !is_mta() || !(1..=4096).contains(&queue_capacity) {
            return None;
        }
        let valid = Arc::new(AtomicBool::new(true));
        let callbacks = Arc::new(CallbackFence::default());
        let (sender, receiver) = mpsc::sync_channel(queue_capacity);
        let callback: IAudioSessionNotification = CreatedNotifier {
            sender,
            valid: valid.clone(),
            callbacks: callbacks.clone(),
            clock: clock.clone(),
            worker,
        }
        .into();
        unsafe { manager.RegisterSessionNotification(&callback) }.ok()?;
        let registration = Self {
            manager: manager.clone(),
            callback,
            receiver,
            valid,
            callbacks,
            clock,
            registered: true,
            queue_capacity,
            _mta: PhantomData,
        };
        registration.clock.changed()?;
        // GetCount enables notifications; caller still needs complete registry
        // from enumerate_once + drain_created, reconciled at stable topology.
        let enumerator = unsafe { registration.manager.GetSessionEnumerator() }.ok()?;
        let count = unsafe { enumerator.GetCount() }.ok()?;
        if !(0..=8192).contains(&count) {
            return None;
        }
        Some(registration)
    }
    pub fn complete(&self) -> bool {
        self.registered
            && self.valid.load(Ordering::Acquire)
            && self.callbacks.quiet()
            && self.clock.token().is_some()
            && self.callbacks.quiet()
    }
    /// Any failed native enumeration is incomplete. Keep previous held controls;
    /// never infer a disappearance from a failed enumeration.
    pub fn enumerate_once(&self) -> Result<Vec<IAudioSessionControl>, NativeFault> {
        if !is_mta() || !self.complete() {
            return Err(NativeFault("endpoint registry unconfirmed"));
        }
        let enumerator = unsafe { self.manager.GetSessionEnumerator() }
            .map_err(|_| NativeFault("session enumeration unavailable"))?;
        let count = unsafe { enumerator.GetCount() }
            .map_err(|_| NativeFault("session count unavailable"))?;
        if !(0..=8192).contains(&count) {
            return Err(NativeFault("raw session count outside bound"));
        }
        let mut result = Vec::with_capacity(count as usize);
        for i in 0..count {
            result.push(
                unsafe { enumerator.GetSession(i) }
                    .map_err(|_| NativeFault("partial raw session enumeration"))?,
            )
        }
        Ok(result)
    }
    /// Always reconcile this union into the held registry; don't lose callback
    /// controls on failed/stale enumeration. Queue overflow marks incomplete.
    pub fn drain_created(&self) -> Result<CreatedBatch, NativeFault> {
        if !is_mta() {
            return Err(NativeFault("session queue drained outside MTA"));
        }
        let mut controls = Vec::with_capacity(self.queue_capacity);
        for _ in 0..self.queue_capacity {
            match self.receiver.try_recv() {
                Ok(MtaControl(control)) => controls.push(control),
                Err(TryRecvError::Empty) => {
                    return Ok(CreatedBatch {
                        controls,
                        drained: self.callbacks.quiet(),
                    })
                }
                Err(TryRecvError::Disconnected) => {
                    self.valid.store(false, Ordering::Release);
                    return Err(NativeFault("session notification disconnected"));
                }
            }
        }
        // Bounded work even under a producer flood. No proof until a later
        // drain sees Empty and topology remains stable throughout the scan.
        Ok(CreatedBatch {
            controls,
            drained: false,
        })
    }
    pub fn close(&mut self) -> Result<(), NativeFault> {
        if !self.registered {
            return Ok(());
        }
        self.registered = false;
        self.valid.store(false, Ordering::Release);
        let _ = self.clock.changed();
        if !is_mta() {
            return Err(NativeFault("endpoint observer closed outside MTA"));
        }
        unsafe { self.manager.UnregisterSessionNotification(&self.callback) }
            .map_err(|_| NativeFault("endpoint unregister failed"))
    }
}
impl Drop for EndpointRegistration {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sid_bounds_and_header_rejected() {
        let b = [1, 1, 0, 0, 0, 0, 0, 5, 21, 0, 0, 0];
        assert_eq!(sid_bytes(&b, 100, 100), Some(&b[..]));
        assert_eq!(sid_bytes(&b, 100, 99), None);
        assert_eq!(sid_bytes(&b, 100, 105), None);
        let mut bad = b;
        bad[1] = 15;
        assert_eq!(sid_bytes(&bad, 100, 100), None);
        bad[1] = 16;
        assert_eq!(sid_bytes(&bad, 100, 100), None);
        bad[0] = 0;
        bad[1] = 1;
        assert_eq!(sid_bytes(&bad, 100, 100), None);
    }
    #[test]
    fn exact_logon_scope_distinguishes_terminal_authentication_and_sid() {
        let a = scope_string(1, 0, 42, &[1, 2, 3]);
        assert_ne!(a, scope_string(2, 0, 42, &[1, 2, 3]));
        assert_ne!(a, scope_string(1, 1, 42, &[1, 2, 3]));
        assert_ne!(a, scope_string(1, 0, 43, &[1, 2, 3]));
        assert_ne!(a, scope_string(1, 0, 42, &[1, 2, 4]));
        assert_eq!(a, scope_string(1, 0, 42, &[1, 2, 3]));
    }
    #[test]
    fn in_flight_creation_cannot_look_quiescent_between_bump_and_enqueue() {
        let c = TopologyClock::default();
        let f = CallbackFence::default();
        let before = c.token().unwrap();
        let callback = f.enter().unwrap();
        let during = c.changed().unwrap();
        assert_ne!(before, during);
        assert!(!f.quiet());
        let after = c.changed().unwrap();
        drop(callback);
        assert!(f.quiet());
        assert_ne!(during, after);
    }
    #[test]
    fn registry_revision_is_freshness_not_persisted_scope_epoch() {
        let c = TopologyClock::default();
        let a = RawScopeEvidence {
            complete: true,
            exact_matches: 1,
            registry_revision: c.token().unwrap(),
        };
        assert!(a.current(&c));
        c.changed();
        assert!(!a.current(&c));
        let b = RawScopeEvidence {
            complete: true,
            exact_matches: 1,
            registry_revision: c.token().unwrap(),
        };
        assert!(b.current(&c));
        let mut sample = EvidenceSample {
            logon_scope: "logon".into(),
            endpoint_id: "endpoint".into(),
            instance: InstanceEvidence::NativeExact("instance".into()),
            owner: OwnerEvidence::Single,
            session_pid: 123,
            process_pid: 123,
            process_created: 456,
            image_identity: "image".into(),
            process_alive: true,
            process_handle_nonce: 5,
            session_handle_nonce: 77,
            state: SessionState::Active,
            complete_raw_scope: true,
            exact_matches: 1,
            observer_run: "run".into(),
            observer_active: true,
            observer_generation: 1,
            topology_generation: 77,
            app_key: "app".into(),
        };
        let first =
            Observation::from_evidence(&sample, &sample, Field::Mute, NativeValue::Mute(true))
                .unwrap();
        let fresh =
            Observation::from_evidence(&sample, &sample, Field::Mute, NativeValue::Mute(true))
                .unwrap();
        assert_eq!(first, fresh);
        sample.session_handle_nonce = 78;
        sample.topology_generation = 78;
        let rebound =
            Observation::from_evidence(&sample, &sample, Field::Mute, NativeValue::Mute(true))
                .unwrap();
        assert_ne!(first, rebound);
        assert_ne!(a.registry_revision, b.registry_revision);
    }
    #[test]
    fn topology_clock_rebind_and_overflow() {
        let c = TopologyClock::default();
        let old = c.token().unwrap();
        assert!(c.changed().unwrap() > old);
        c.revision.store(u64::MAX, Ordering::Release);
        assert_eq!(c.changed(), None);
        assert_eq!(c.token(), None);
    }
    #[test]
    fn guid_receipt_encoding_exact() {
        let g = GUID::from_u128(0x01020304_0506_0708_090a_0b0c0d0e0f10);
        assert_eq!(
            event_id(g),
            EventId([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16])
        );
    }
    #[test]
    fn rejects_empty_or_nul_ids() {
        assert!(!valid_id("") && !valid_id("a\0b") && !valid_id(&"x".repeat(MAX_ID + 1)));
        assert!(valid_id("opaque:Device#Id"));
    }
}
