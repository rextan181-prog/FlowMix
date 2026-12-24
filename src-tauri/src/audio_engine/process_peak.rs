//! Opt-in, selected application level only. No PCM is copied, persisted,
//! returned, logged, streamed, or played; only a transient normalized peak
//! leaves the process-loopback worker. The ordinary endpoint meters are not
//! evidence of a selected application's sound on a shared device.
//!
//! Microsoft API/sample: https://learn.microsoft.com/en-us/samples/microsoft/windows-classic-samples/applicationloopbackaudio-sample/
//! Runtime activation is the support check (ordinary Windows 10 builds may
//! not support this API). Do not fall back to endpoint or session scalars.
use crate::icon_extractor::canonical_app_identity;
use crate::models::AppMeterState;
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::mem::{size_of, ManuallyDrop};
use std::path::Path;
use std::ptr::NonNull;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::core::{implement, Interface, Ref, HRESULT, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_NO_MORE_FILES, E_OUTOFMEMORY, FILETIME, HANDLE, WAIT_TIMEOUT,
};
use windows::Win32::Media::Audio::{
    ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl,
    IAudioCaptureClient, IAudioClient, AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY,
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDIOCLIENT_ACTIVATION_PARAMS, AUDIOCLIENT_ACTIVATION_PARAMS_0,
    AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
    WAVEFORMATEX, WAVE_FORMAT_PCM,
};
use windows::Win32::System::Com::StructuredStorage::{
    PropVariantClear, PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
};
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemAlloc, CoTaskMemFree, CoUninitialize, BLOB, COINIT_MULTITHREADED,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    CreateEventW, GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
    PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};
use windows::Win32::System::Variant::VT_BLOB;

const MAX_ROOTS: usize = 8;
const MAX_TREE: usize = 128;
const MAX_PROCESSES: usize = 32_768;
const MAX_PACKET_FRAMES: u32 = 44_100;
const MAX_PACKET_AGE_100NS: u64 = 2_500_000;
const WAIT_FRESH: Duration = Duration::from_millis(500);
const MAX_PACKETS_PER_TICK: usize = 32;
const TICK: Duration = Duration::from_millis(20);
const LEASE: Duration = Duration::from_millis(250);
const FRESH: Duration = Duration::from_millis(150);
const ACTIVATE_TIMEOUT: Duration = Duration::from_secs(2);
const RETRY_DELAY: Duration = Duration::from_secs(3);

pub(super) fn is_app_source(key: &str) -> bool {
    !key.trim().is_empty()
        && !key.starts_with("__")
        && !key.starts_with("input::")
        && !key.starts_with("output::")
}

#[derive(Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub(super) struct Identity {
    pub pid: u32,
    started_at: u64,
    image: String,
}

struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}
struct VerifiedProcess {
    id: Identity,
    handle: OwnedHandle,
}
impl VerifiedProcess {
    fn open(pid: u32) -> Option<Self> {
        if pid == 0 || pid == std::process::id() {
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
        let mut path = vec![0u16; 32_768];
        let mut len = path.len() as u32;
        unsafe {
            QueryFullProcessImageNameW(
                handle.0,
                PROCESS_NAME_FORMAT(0),
                PWSTR(path.as_mut_ptr()),
                &mut len,
            )
        }
        .ok()?;
        // Match FlowMix's existing canonical basename normalization; do not
        // alter non-ASCII letters in app keys (e.g. localized executables).
        let image = String::from_utf16(path.get(..len as usize)?)
            .ok()?
            .to_ascii_lowercase();
        if !Path::new(&image).is_absolute() {
            return None;
        }
        let (mut created, mut exit, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        unsafe { GetProcessTimes(handle.0, &mut created, &mut exit, &mut kernel, &mut user) }
            .ok()?;
        let started_at =
            (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
        if started_at == 0 || unsafe { WaitForSingleObject(handle.0, 0) } != WAIT_TIMEOUT {
            return None;
        }
        Some(Self {
            id: Identity {
                pid,
                started_at,
                image,
            },
            handle,
        })
    }
    fn alive(&self) -> bool {
        (unsafe { WaitForSingleObject(self.handle.0, 0) }) == WAIT_TIMEOUT
    }
}

/// A selected render session's evidence, from the actual executable and
/// creation time on one open process handle. Never a basename, instance-string
/// guess, system process, or unrelated launcher promoted to a root.
pub(super) fn verify_identity(pid: u32, observed_image: &str, app_key: &str) -> Option<Identity> {
    let process = VerifiedProcess::open(pid)?;
    (process.id.image == observed_image.to_ascii_lowercase()
        && canonical_app_identity(&process.id.image, "").0 == app_key)
        .then_some(process.id)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Plan {
    app_key: String,
    roots: Vec<Identity>,
    blocked_pids: Vec<u32>,
}
impl Plan {
    /// A process-loopback stream includes actual renders of the selected
    /// process tree across outputs, not the per-endpoint numerical meters.
    /// A verified, audible but excluded session is NOT an eligible root.
    /// It must not poison an independently eligible root of the exact same
    /// PID, image and creation time, either. Different identities remain
    /// blocked (including if encountered as descendants); unknown/muted or
    /// foreign evidence was already blocked by the caller and stays blocked.
    pub(super) fn with_excluded_evidence(
        app_key: &str,
        roots: Vec<Identity>,
        excluded: Vec<Identity>,
        mut blocked_pids: Vec<u32>,
    ) -> Option<Self> {
        for evidence in excluded {
            if !roots.contains(&evidence) {
                blocked_pids.push(evidence.pid);
            }
        }
        Self::new(app_key, roots, blocked_pids)
    }

    pub(super) fn new(
        app_key: &str,
        mut roots: Vec<Identity>,
        mut blocked_pids: Vec<u32>,
    ) -> Option<Self> {
        roots.sort_unstable();
        roots.dedup();
        blocked_pids.sort_unstable();
        blocked_pids.dedup();
        if !is_app_source(app_key)
            || roots.is_empty()
            || roots.len() > MAX_ROOTS
            || roots
                .windows(2)
                .any(|p| p[0].pid == p[1].pid || p[0].image != p[1].image)
        {
            return None;
        }
        if roots
            .iter()
            .any(|r| blocked_pids.binary_search(&r.pid).is_ok())
        {
            return None;
        }
        Some(Self {
            app_key: app_key.to_owned(),
            roots,
            blocked_pids,
        })
    }
}

#[derive(Clone, Copy)]
struct Reading {
    state: AppMeterState,
    peak: f32,
    at: Instant,
}
impl Reading {
    fn new(state: AppMeterState, peak: f32) -> Self {
        Self {
            state,
            peak: if state == AppMeterState::Ready && peak.is_finite() {
                peak.clamp(0.0, 1.0)
            } else {
                0.0
            },
            at: Instant::now(),
        }
    }
    fn fresh(self, now: Instant) -> (AppMeterState, f32) {
        if self.state == AppMeterState::Ready && now.saturating_duration_since(self.at) > FRESH {
            (AppMeterState::Unavailable, 0.0)
        } else {
            (self.state, self.peak)
        }
    }
}
#[derive(Clone)]
struct Request {
    generation: u64,
    plan: Plan,
    at: Instant,
}
#[derive(Default)]
struct Shared {
    generation: u64,
    lease_generation: u64,
    request: Option<Request>,
    reading: Option<Reading>,
    closed: bool,
}
impl Shared {
    fn update(&mut self, plan: Option<Plan>, now: Instant) -> bool {
        let changed = self.request.as_ref().map(|r| &r.plan) != plan.as_ref()
            || self
                .request
                .as_ref()
                .is_some_and(|r| now.saturating_duration_since(r.at) > LEASE);
        if changed {
            self.generation = self.generation.saturating_add(1);
            self.lease_generation = self.lease_generation.saturating_add(1);
            self.reading = None;
        }
        self.request = plan.map(|plan| Request {
            generation: self.generation,
            plan,
            at: now,
        });
        changed
    }
    fn current(&self, generation: u64, now: Instant) -> bool {
        !self.closed
            && self.request.as_ref().is_some_and(|r| {
                r.generation == generation && now.saturating_duration_since(r.at) <= LEASE
            })
    }
    fn restart(&mut self, generation: u64, state: AppMeterState, now: Instant) {
        if self.current(generation, now) {
            self.lease_generation = self.lease_generation.saturating_add(1);
            self.reading = Some(Reading::new(state, 0.0));
        }
    }
    fn publish(&mut self, generation: u64, reading: Reading, now: Instant) {
        if self.current(generation, now) {
            self.reading = Some(reading);
        }
    }
}

#[derive(Default)]
pub(super) struct Controller {
    shared: Arc<Mutex<Shared>>,
    worker: Option<JoinHandle<()>>,
    spawn_failed: bool,
}
impl Controller {
    /// Called only on the ordinary engine MTA. No audio COM waits here.
    pub(super) fn update(&mut self, plan: Option<Plan>) -> (AppMeterState, f32, u64) {
        let now = Instant::now();
        let wanted = plan.is_some();
        let mut shared = self.shared.lock();
        let changed = shared.update(plan, now);
        let (state, peak) = shared
            .reading
            .map_or((AppMeterState::Acquiring, 0.0), |r| r.fresh(now));
        let generation = shared.lease_generation;
        let reading = (state, peak, generation);
        drop(shared);
        if !wanted {
            if changed {
                if let Some(worker) = &self.worker {
                    worker.thread().unpark();
                }
            }
            return (AppMeterState::WaitingForApp, 0.0, generation);
        }
        if self.spawn_failed || self.worker.as_ref().is_some_and(JoinHandle::is_finished) {
            return (AppMeterState::Unavailable, 0.0, generation);
        }
        if self.worker.is_none() {
            let state = Arc::clone(&self.shared);
            match thread::Builder::new()
                .name("flowmix-selected-app-peak".into())
                .spawn(move || worker(state))
            {
                Ok(thread) => self.worker = Some(thread),
                Err(_) => {
                    self.spawn_failed = true;
                    return (AppMeterState::Unavailable, 0.0, generation);
                }
            }
        }
        if changed {
            if let Some(worker) = &self.worker {
                worker.thread().unpark();
            }
        }
        reading
    }
    pub(super) fn cancel(&mut self) -> u64 {
        self.update(None).2
    }
}
impl Drop for Controller {
    fn drop(&mut self) {
        let mut shared = self.shared.lock();
        shared.closed = true;
        shared.update(None, Instant::now());
        drop(shared);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            // The async OS activation cannot be forcibly canceled; the closed
            // lease prohibits Start/read. Do not block app shutdown on COM.
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Node {
    pid: u32,
    parent: u32,
}
fn snapshot() -> Option<Vec<Node>> {
    let snap = OwnedHandle(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.ok()?);
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    unsafe { Process32FirstW(snap.0, &mut entry) }.ok()?;
    let mut nodes = Vec::new();
    loop {
        nodes.push(Node {
            pid: entry.th32ProcessID,
            parent: entry.th32ParentProcessID,
        });
        if nodes.len() > MAX_PROCESSES {
            return None;
        }
        match unsafe { Process32NextW(snap.0, &mut entry) } {
            Ok(()) => (),
            Err(err) if err.code() == HRESULT::from_win32(ERROR_NO_MORE_FILES.0) => break,
            Err(_) => return None,
        }
    }
    Some(nodes)
}

/// Every root is an independently verified active render-session process;
/// never widen the root to another process. Remove descendants of other
/// selected roots, but validate their identities and every included child.
fn tree_members(nodes: &[Node], roots: &[Identity]) -> Option<Vec<(u32, u32)>> {
    let mut parent = HashMap::new();
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    let root_ids: HashSet<_> = roots.iter().map(|r| r.pid).collect();
    for &Node { pid, parent: p } in nodes {
        if parent.insert(pid, p).is_some() {
            return None;
        }
        if pid != p {
            children.entry(p).or_default().push(pid);
        }
    }
    let mut chosen = Vec::new();
    for r in roots {
        let mut current = r.pid;
        let mut seen = HashSet::new();
        let mut covered = false;
        while let Some(&next) = parent.get(&current) {
            if next == 0 || current == next {
                break;
            }
            if !seen.insert(current) {
                return None;
            }
            if root_ids.contains(&next) {
                covered = true;
            }
            current = next;
        }
        if !parent.contains_key(&r.pid) {
            return None;
        }
        if !covered {
            chosen.push(r.pid);
        }
    }
    if chosen.is_empty() {
        return None;
    }
    let mut found = HashSet::new();
    let mut result = Vec::new();
    for root in chosen {
        let mut stack = vec![root];
        while let Some(pid) = stack.pop() {
            if !found.insert(pid) || result.len() >= MAX_TREE {
                return None;
            }
            result.push((root, pid));
            if let Some(kids) = children.get(&pid) {
                stack.extend(kids);
            }
        }
    }
    if !root_ids.is_subset(&found) {
        return None;
    }
    result.sort_unstable();
    Some(result)
}

#[derive(Debug, PartialEq, Eq)]
struct Tree {
    members: Vec<(u32, Identity)>,
    roots: Vec<Identity>,
}
fn member_matches(plan: &Plan, root: &Identity, member: &Identity) -> bool {
    plan.blocked_pids.binary_search(&member.pid).is_err()
        && member.image == root.image
        && member.started_at >= root.started_at
        && plan
            .roots
            .iter()
            .find(|r| r.pid == member.pid)
            .is_none_or(|r| r == member)
        && canonical_app_identity(&member.image, "").0 == plan.app_key
}
fn chronology_valid(nodes: &[Node], members: &[(u32, Identity)]) -> bool {
    let parents: HashMap<_, _> = nodes.iter().map(|n| (n.pid, n.parent)).collect();
    let ids: HashMap<_, _> = members
        .iter()
        .map(|(root, id)| (id.pid, (*root, id)))
        .collect();
    members.iter().all(|(root, id)| {
        if *root == id.pid {
            return true;
        }
        // ToolHelp parent IDs are numeric and can be reused. Checking only
        // the oldest root is insufficient: every direct parent must be
        // in this proven subtree and older than (or same time as) the child.
        parents
            .get(&id.pid)
            .and_then(|parent| ids.get(parent))
            .is_some_and(|(parent_root, parent)| {
                parent_root == root && parent.started_at <= id.started_at
            })
    })
}
fn attest(plan: &Plan) -> Option<Tree> {
    let nodes = snapshot()?;
    let members = tree_members(&nodes, &plan.roots)?;
    let mut verified = Vec::with_capacity(members.len());
    let mut roots = Vec::new();
    for (root, pid) in members {
        let root_id = plan.roots.iter().find(|r| r.pid == root)?;
        let p = VerifiedProcess::open(pid)?;
        // Very conservative: a child must be the same executable at the
        // same exact path, not merely a name or UI group. Different helpers
        // are not included implicitly (they can have an independent root).
        if !member_matches(plan, root_id, &p.id) {
            return None;
        }
        if root == pid {
            if *root_id != p.id {
                return None;
            }
            roots.push(p.id.clone());
        }
        verified.push((root, p.id));
    }
    if !chronology_valid(&nodes, &verified) {
        return None;
    }
    Some(Tree {
        members: verified,
        roots,
    })
}

/// Fixed-address raw task-allocator memory, not a reference derived from a
/// moving Rust Box. Only used for native POD activation structures. The
/// allocator and deallocator match the documented PROPVARIANT BLOB contract.
struct CoTaskBlock<T>(NonNull<T>);
impl<T> CoTaskBlock<T> {
    fn new_zeroed() -> windows::core::Result<Self> {
        let ptr = NonNull::new(unsafe { CoTaskMemAlloc(size_of::<T>()) }.cast::<T>())
            .ok_or_else(|| windows::core::Error::from_hresult(E_OUTOFMEMORY))?;
        unsafe {
            ptr.as_ptr().cast::<u8>().write_bytes(0, size_of::<T>());
        }
        Ok(Self(ptr))
    }
    fn as_ptr(&self) -> *mut T {
        self.0.as_ptr()
    }
    fn into_raw(self) -> *mut T {
        let ptr = self.0.as_ptr();
        std::mem::forget(self);
        ptr
    }
}
impl<T> Drop for CoTaskBlock<T> {
    fn drop(&mut self) {
        unsafe {
            CoTaskMemFree(Some(self.as_ptr().cast()));
        }
    }
}

/// A VT_BLOB owns task-allocated activation data. Its backing PROPVARIANT
/// and BLOB remain immutable at fixed raw addresses through OS completion.
/// Clear the initialized PROPVARIANT exactly once, then free its allocation.
/// No borrowed Rust Box pointer survives a move of a Box into a COM object.
struct ActivationStorage {
    variant: CoTaskBlock<PROPVARIANT>,
}
impl ActivationStorage {
    fn new(pid: u32) -> windows::core::Result<Self> {
        let params = CoTaskBlock::<AUDIOCLIENT_ACTIVATION_PARAMS>::new_zeroed()?;
        let variant = CoTaskBlock::<PROPVARIANT>::new_zeroed()?;
        unsafe {
            params.as_ptr().write(AUDIOCLIENT_ACTIVATION_PARAMS {
                ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
                Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                    ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                        TargetProcessId: pid,
                        ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                    },
                },
            });
            // No fallible operations between transferring task memory and
            // installing VT_BLOB. Should a prior allocation fail, RAII frees
            // both independent blocks without clearing an uninitialized value.
            let blob = params.into_raw();
            variant.as_ptr().write(PROPVARIANT {
                Anonymous: PROPVARIANT_0 {
                    Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                        vt: VT_BLOB,
                        wReserved1: 0,
                        wReserved2: 0,
                        wReserved3: 0,
                        Anonymous: PROPVARIANT_0_0_0 {
                            blob: BLOB {
                                cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                                pBlobData: blob.cast(),
                            },
                        },
                    }),
                },
            });
        }
        Ok(Self { variant })
    }
    fn as_ptr(&self) -> *const PROPVARIANT {
        self.variant.as_ptr()
    }
}
// SAFETY: immutable, task-allocated native POD is read only by the async API
// after creation. Its agile COM owner stays referenced while Windows may
// access it. Finalization frees the VT_BLOB on the thread releasing final
// ownership; no thread-affine interface or borrowed Rust reference is stored.
unsafe impl Send for ActivationStorage {}
unsafe impl Sync for ActivationStorage {}
impl Drop for ActivationStorage {
    fn drop(&mut self) {
        // PropVariantClear releases only the owned VT_BLOB here. The field's
        // CoTaskBlock Drop subsequently releases the outer PROPVARIANT.
        // Never separately free the BLOB, even if clearing reports failure.
        unsafe {
            let _ = PropVariantClear(self.variant.as_ptr());
        }
    }
}

/// A bounded, phase/HRESULT-only trace to identify native startup or teardown
/// failures without logging captured audio, the selected process or endpoint.
/// Only the first 48 phase entries per worker are emitted, even on retries.
struct PhaseLog {
    remaining: AtomicUsize,
}
impl PhaseLog {
    fn new() -> Self {
        Self {
            remaining: AtomicUsize::new(48),
        }
    }
    fn mark(&self, phase: &'static str, step: &'static str, hr: Option<HRESULT>) {
        loop {
            let n = self.remaining.load(Ordering::Relaxed);
            if n == 0 {
                return;
            }
            if self
                .remaining
                .compare_exchange_weak(n, n - 1, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
            {
                break;
            }
        }
        if let Some(hr) = hr {
            tracing::info!(target: "flowmix::process_peak", phase, step, hresult = %format_args!("{:#010x}", hr.0 as u32), "process meter phase");
        } else {
            tracing::info!(target: "flowmix::process_peak", phase, step, "process meter phase");
        }
    }
    fn result<T>(&self, phase: &'static str, result: &windows::core::Result<T>) {
        self.mark(
            phase,
            "end",
            Some(result.as_ref().map_or_else(|e| e.code(), |_| HRESULT(0))),
        );
    }
    fn invoke<T>(
        &self,
        phase: &'static str,
        f: impl FnOnce() -> windows::core::Result<T>,
    ) -> windows::core::Result<T> {
        self.mark(phase, "begin", None);
        let result = f();
        self.result(phase, &result);
        result
    }
}

// windows-rs's implement macro supplies IAgileObject/IMarshal by default.
// The handler owns the immutable input storage until the OS completes even
// if our request is canceled. No client creation/start occurs on callback.
#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Complete {
    done: Arc<AtomicBool>,
    _storage: ActivationStorage,
}
impl IActivateAudioInterfaceCompletionHandler_Impl for Complete_Impl {
    fn ActivateCompleted(
        &self,
        _: Ref<IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        self.done.store(true, Ordering::Release);
        Ok(())
    }
}
struct Pending {
    // Drop operation before releasing the caller's handler reference. Windows
    // also retains a handler reference until completion and operation release.
    operation: IActivateAudioInterfaceAsyncOperation,
    _handler: IActivateAudioInterfaceCompletionHandler,
    done: Arc<AtomicBool>,
}
impl Pending {
    fn start(pid: u32, diagnostics: &PhaseLog) -> windows::core::Result<Self> {
        let storage = diagnostics.invoke("activation_storage", || ActivationStorage::new(pid))?;
        let ptr = storage.as_ptr();
        let done = Arc::new(AtomicBool::new(false));
        let handler: IActivateAudioInterfaceCompletionHandler = Complete {
            done: Arc::clone(&done),
            _storage: storage,
        }
        .into();
        let operation = diagnostics.invoke("ActivateAudioInterfaceAsync", || unsafe {
            ActivateAudioInterfaceAsync(
                VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
                &IAudioClient::IID,
                Some(ptr),
                &handler,
            )
        })?;
        Ok(Self {
            operation,
            _handler: handler,
            done,
        })
    }
    fn finished(&self) -> bool {
        self.done.load(Ordering::Acquire)
    }
    fn result(&self, diagnostics: &PhaseLog) -> Option<IAudioClient> {
        diagnostics.mark("ActivateCompleted", "observed", None);
        let mut hr = HRESULT(0);
        let mut out = None;
        diagnostics
            .invoke("GetActivateResult", || unsafe {
                self.operation.GetActivateResult(&mut hr, &mut out)
            })
            .ok()?;
        diagnostics.mark("GetActivateResultInner", "end", Some(hr));
        hr.ok().ok()?;
        let out = out?;
        diagnostics
            .invoke("QueryInterface_IAudioClient", || out.cast())
            .ok()
    }
}

struct Capture {
    // Rust drops fields in declaration order. Release the service before its
    // parent audio client, and retain the associated event through both.
    reader: IAudioCaptureClient,
    client: IAudioClient,
    event: OwnedHandle,
    process: VerifiedProcess,
    diagnostics: Arc<PhaseLog>,
    started: bool,
    first_poll_logged: bool,
    first_packet_logged: bool,
    last: Option<(Instant, f32)>,
}

enum Drain {
    Empty,
    Invalid,
    Peak { peak: f32, at: Instant },
}

fn packet_age(qpc: u64, now: u64) -> Option<Duration> {
    // QPC from IAudioCaptureClient is already expressed in 100ns units.
    let age = now.checked_sub(qpc)?;
    (qpc != 0 && age <= MAX_PACKET_AGE_100NS).then_some(Duration::from_nanos(age * 100))
}
fn qpc_100ns(frequency: i64) -> Option<u64> {
    let mut counter = 0;
    unsafe { QueryPerformanceCounter(&mut counter) }.ok()?;
    if counter < 0 || frequency <= 0 {
        return None;
    }
    u64::try_from((counter as u128 * 10_000_000) / frequency as u128).ok()
}
impl Capture {
    fn prepare(
        client: IAudioClient,
        process: VerifiedProcess,
        diagnostics: &Arc<PhaseLog>,
    ) -> Option<Self> {
        let event = OwnedHandle(
            diagnostics
                .invoke("CreateEvent", || unsafe {
                    CreateEventW(None, false, false, None)
                })
                .ok()?,
        );
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 2,
            nSamplesPerSec: 44_100,
            nAvgBytesPerSec: 176_400,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        diagnostics
            .invoke("Initialize", || unsafe {
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_LOOPBACK
                        | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
                    0,
                    0,
                    &format,
                    None,
                )
            })
            .ok()?;
        // Obtain the service BEFORE handing the event to the audio client.
        // Build the ordered RAII object before SetEventHandle, so even a
        // failure there releases service/client while the event is alive.
        let reader = diagnostics
            .invoke("GetService_IAudioCaptureClient", || unsafe {
                client.GetService::<IAudioCaptureClient>()
            })
            .ok()?;
        let capture = Self {
            reader,
            client,
            event,
            process,
            diagnostics: Arc::clone(diagnostics),
            started: false,
            first_poll_logged: false,
            first_packet_logged: false,
            last: None,
        };
        diagnostics
            .invoke("SetEventHandle", || unsafe {
                capture.client.SetEventHandle(capture.event.0)
            })
            .ok()?;
        Some(capture)
    }

    fn start(&mut self) -> windows::core::Result<()> {
        self.diagnostics
            .invoke("Start", || unsafe { self.client.Start() })?;
        self.started = true;
        Ok(())
    }

    /// The API loaned us a buffer; reduce it in place, release immediately.
    /// No sample survives this call. Invalid/discontinuous/timestamp-error
    /// packets poison the whole batch; a newer clean batch can recover.
    fn drain(
        &mut self,
        frequency: i64,
        shared: &Mutex<Shared>,
        generation: u64,
    ) -> Result<Drain, ()> {
        let mut peak: Option<f32> = None;
        let mut latest = None;
        let mut valid = true;
        for _ in 0..MAX_PACKETS_PER_TICK {
            if !current(shared, generation) {
                return Ok(Drain::Invalid);
            }
            let first_poll = !self.first_poll_logged;
            if first_poll {
                self.diagnostics.mark("GetNextPacketSize", "begin", None);
            }
            let next_result = unsafe { self.reader.GetNextPacketSize() };
            if first_poll || next_result.is_err() {
                self.diagnostics.result("GetNextPacketSize", &next_result);
            }
            self.first_poll_logged = true;
            let next = next_result.map_err(|_| ())?;
            if next == 0 {
                return Ok(if !valid {
                    Drain::Invalid
                } else if let (Some(peak), Some(at)) = (peak, latest) {
                    Drain::Peak { peak, at }
                } else {
                    Drain::Empty
                });
            }
            if !current(shared, generation) {
                return Ok(Drain::Invalid);
            }
            let mut data = std::ptr::null_mut();
            let (mut frames, mut flags) = (0, 0);
            let mut qpc = 0;
            let first_packet = !self.first_packet_logged;
            if first_packet {
                self.diagnostics.mark("GetBuffer", "begin", None);
            }
            let buffer_result = unsafe {
                self.reader
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut qpc))
            };
            if first_packet || buffer_result.is_err() {
                self.diagnostics.result("GetBuffer", &buffer_result);
            }
            buffer_result.map_err(|_| ())?;
            let received = Instant::now();
            let packet_at = qpc_100ns(frequency)
                .and_then(|now| packet_age(qpc, now))
                .and_then(|age| received.checked_sub(age));
            let result = if !current(shared, generation)
                || frames == 0
                || frames > MAX_PACKET_FRAMES
                || packet_at.is_none()
                || flags
                    & (AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32
                        | AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32)
                    != 0
            {
                None
            } else if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                Some(0.0)
            } else if data.is_null() {
                None
            } else {
                // PCM16 stereo, exactly frames*4 bytes specified by the
                // successful Initialize + GetBuffer contract. Read directly
                // as bytes: no alignment assumption, allocation or copy.
                let bytes = unsafe { std::slice::from_raw_parts(data, frames as usize * 4) };
                Some(peak_pcm16(bytes))
            };
            if first_packet {
                self.diagnostics.mark("ReleaseBuffer", "begin", None);
            }
            let release_result = unsafe { self.reader.ReleaseBuffer(frames) };
            if first_packet || release_result.is_err() {
                self.diagnostics.result("ReleaseBuffer", &release_result);
            }
            self.first_packet_logged = true;
            release_result.map_err(|_| ())?;
            if let (Some(p), Some(at)) = (result, packet_at) {
                peak = Some(peak.unwrap_or_default().max(p));
                // The largest scalar may belong to the oldest packet.
                latest = Some(latest.map_or(at, |prev: Instant| prev.min(at)));
            } else {
                valid = false;
            }
        }
        // Overrun/backlog is not proof of a timely level.
        Err(())
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        if self.started {
            let _ = self
                .diagnostics
                .invoke("Stop", || unsafe { self.client.Stop() });
        }
    }
}
fn peak_pcm16(bytes: &[u8]) -> f32 {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| i16::from_le_bytes(*pair).unsigned_abs())
        .max()
        .unwrap_or_default() as f32
        / 32768.0
}

fn publish(shared: &Mutex<Shared>, generation: u64, state: AppMeterState, peak: f32) {
    shared
        .lock()
        .publish(generation, Reading::new(state, peak), Instant::now());
}
fn restart(shared: &Mutex<Shared>, generation: u64, state: AppMeterState) {
    shared.lock().restart(generation, state, Instant::now());
}
fn current(shared: &Mutex<Shared>, generation: u64) -> bool {
    shared.lock().current(generation, Instant::now())
}

fn bind(
    request: &Request,
    tree: &Tree,
    shared: &Mutex<Shared>,
    orphan: &mut Option<Pending>,
    diagnostics: &Arc<PhaseLog>,
) -> Result<Vec<Capture>, AppMeterState> {
    let mut captures = Vec::new();
    for root in &tree.roots {
        if !current(shared, request.generation) {
            return Err(AppMeterState::Acquiring);
        }
        let process = VerifiedProcess::open(root.pid)
            .filter(|p| p.id == *root)
            .ok_or(AppMeterState::Ambiguous)?;
        // Re-attest before activating; do not Start a tree which changed.
        if attest(&request.plan).as_ref() != Some(tree) {
            return Err(AppMeterState::Ambiguous);
        }
        let pending =
            Pending::start(root.pid, diagnostics).map_err(|_| AppMeterState::Unavailable)?;
        let deadline = Instant::now() + ACTIVATE_TIMEOUT;
        while !pending.finished() {
            if !current(shared, request.generation) || Instant::now() >= deadline {
                // At most one outstanding activation. Retain the handler +
                // input even after timeout; don't accumulate callbacks.
                *orphan = Some(pending);
                return Err(AppMeterState::Unavailable);
            }
            thread::sleep(Duration::from_millis(10));
        }
        let client = pending
            .result(diagnostics)
            .ok_or(AppMeterState::Unavailable)?;
        if !current(shared, request.generation)
            || !process.alive()
            || attest(&request.plan).as_ref() != Some(tree)
        {
            return Err(AppMeterState::Ambiguous);
        }
        let capture =
            Capture::prepare(client, process, diagnostics).ok_or(AppMeterState::Unavailable)?;
        // Do not start any stream until all roots have been prepared.
        captures.push(capture);
    }
    if !current(shared, request.generation) || attest(&request.plan).as_ref() != Some(tree) {
        return Err(AppMeterState::Ambiguous);
    }
    for capture in &mut captures {
        if !current(shared, request.generation) || !capture.process.alive() {
            return Err(AppMeterState::Ambiguous);
        }
        capture.start().map_err(|_| AppMeterState::Unavailable)?;
    }
    Ok(captures)
}

fn worker(shared: Arc<Mutex<Shared>>) {
    let diagnostics = Arc::new(PhaseLog::new());
    diagnostics.mark("CoInitializeEx", "begin", None);
    let init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    diagnostics.mark("CoInitializeEx", "end", Some(init));
    if init.is_err() {
        return;
    }
    struct ComGuard;
    impl Drop for ComGuard {
        fn drop(&mut self) {
            unsafe {
                CoUninitialize();
            }
        }
    }
    let _com = ComGuard;
    let mut frequency = 0;
    if unsafe { QueryPerformanceFrequency(&mut frequency) }.is_err() || frequency <= 0 {
        return;
    }
    let mut bound_since = Instant::now();
    let mut captures = Vec::<Capture>::new();
    let mut bound_tree: Option<Tree> = None;
    let mut generation = None;
    let mut retry_at = Instant::now();
    let mut orphan: Option<Pending> = None;
    loop {
        let (closed, request) = {
            let state = shared.lock();
            (
                state.closed,
                state
                    .request
                    .as_ref()
                    .filter(|r| state.current(r.generation, Instant::now()))
                    .cloned(),
            )
        };
        if orphan.as_ref().is_some_and(Pending::finished) {
            orphan = None;
        }
        if closed {
            captures.clear();
            // System retains a COM reference to a still-pending handler. No
            // further activation or Start/read is possible on this worker.
            return;
        }
        let Some(request) = request else {
            captures.clear();
            bound_tree = None;
            generation = None;
            thread::park_timeout(Duration::from_millis(100));
            continue;
        };
        if generation != Some(request.generation) {
            captures.clear();
            bound_tree = None;
            generation = Some(request.generation);
            retry_at = Instant::now();
        }
        if orphan.is_some() {
            publish(&shared, request.generation, AppMeterState::Unavailable, 0.0);
            thread::park_timeout(TICK);
            continue;
        }
        if Instant::now() < retry_at {
            thread::park_timeout(TICK);
            continue;
        }
        let Some(tree) = attest(&request.plan) else {
            captures.clear();
            bound_tree = None;
            retry_at = Instant::now() + RETRY_DELAY;
            publish(&shared, request.generation, AppMeterState::Ambiguous, 0.0);
            thread::park_timeout(TICK);
            continue;
        };
        if bound_tree.as_ref() != Some(&tree) || captures.iter().any(|c| !c.process.alive()) {
            captures.clear();
            bound_tree = None;
            restart(&shared, request.generation, AppMeterState::Acquiring);
            match bind(&request, &tree, &shared, &mut orphan, &diagnostics) {
                Ok(ready) => {
                    captures = ready;
                    bound_tree = Some(tree);
                    bound_since = Instant::now();
                }
                Err(state) => {
                    retry_at = Instant::now() + RETRY_DELAY;
                    publish(&shared, request.generation, state, 0.0);
                }
            }
            thread::park_timeout(TICK);
            continue;
        }
        let mut peak: f32 = 0.0;
        let mut all_fresh = true;
        let mut invalid = false;
        let mut oldest = Instant::now();
        let mut failed = false;
        for c in &mut captures {
            if !current(&shared, request.generation) || !c.process.alive() {
                failed = true;
                break;
            }
            match c.drain(frequency, &shared, request.generation) {
                Ok(Drain::Peak { peak, at }) => c.last = Some((at, peak)),
                Ok(Drain::Empty) => (),
                // First packet after Start can be discontinuous. Discard its
                // whole batch, but do not enter a permanent rebind loop.
                Ok(Drain::Invalid) => {
                    c.last = None;
                    invalid = true;
                }
                Err(()) => {
                    c.last = None;
                    failed = true;
                }
            }
            if let Some((at, p)) = c.last.filter(|(at, _)| at.elapsed() <= FRESH) {
                oldest = oldest.min(at);
                peak = peak.max(p);
            } else {
                all_fresh = false;
            }
        }
        // A newly spawned child, exiting PID or changed lease invalidates a
        // whole batch before its scalar can cross the worker boundary. The OS
        // API always includes a tree; this is conservative snapshot evidence,
        // not an impossible claim that process creation is atomic with WASAPI.
        if !current(&shared, request.generation) || attest(&request.plan).as_ref() != Some(&tree) {
            captures.clear();
            bound_tree = None;
            retry_at = Instant::now() + RETRY_DELAY;
            restart(&shared, request.generation, AppMeterState::Ambiguous);
        } else if failed {
            captures.clear();
            bound_tree = None;
            retry_at = Instant::now() + RETRY_DELAY;
            restart(&shared, request.generation, AppMeterState::Unavailable);
        } else if invalid {
            publish(&shared, request.generation, AppMeterState::Unavailable, 0.0);
        } else if all_fresh && oldest.elapsed() <= FRESH {
            let mut reading = Reading::new(AppMeterState::Ready, peak);
            reading.at = oldest;
            shared
                .lock()
                .publish(request.generation, reading, Instant::now());
        } else {
            let state = if bound_since.elapsed() > WAIT_FRESH {
                AppMeterState::Unavailable
            } else {
                AppMeterState::Acquiring
            };
            publish(&shared, request.generation, state, 0.0);
        }
        thread::park_timeout(TICK);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn id(pid: u32, started: u64) -> Identity {
        Identity {
            pid,
            started_at: started,
            image: r"c:\fake\voice.exe".into(),
        }
    }
    #[test]
    fn native_activation_blob_is_correct_and_stable_across_owner_moves() {
        // Pure task-allocator layout/lifetime exercise. No COM activation,
        // render session, AudioClient or PCM operation is performed.
        assert_eq!(size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>(), 12);
        assert_eq!(
            size_of::<PROPVARIANT>(),
            if cfg!(target_pointer_width = "64") {
                24
            } else {
                16
            }
        );
        for pid in [123, 456, 789] {
            let storage = ActivationStorage::new(pid).unwrap();
            let original = storage.as_ptr();
            let moved = std::hint::black_box(storage);
            assert_eq!(original, moved.as_ptr());
            unsafe {
                let v =
                    &*std::ptr::addr_of!((*original).Anonymous.Anonymous).cast::<PROPVARIANT_0_0>();
                assert_eq!(v.vt, VT_BLOB);
                let b = v.Anonymous.blob;
                assert_eq!(b.cbSize, size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32);
                assert!(!b.pBlobData.is_null());
                let p = &*b.pBlobData.cast::<AUDIOCLIENT_ACTIVATION_PARAMS>();
                assert_eq!(
                    p.ActivationType,
                    AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK
                );
                assert_eq!(p.Anonymous.ProcessLoopbackParams.TargetProcessId, pid);
                assert_eq!(
                    p.Anonymous.ProcessLoopbackParams.ProcessLoopbackMode,
                    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE
                );
            }
            drop(moved);
        }
    }
    #[test]
    fn phase_diagnostic_budget_never_unrolls_to_unbounded_logging() {
        let diag = PhaseLog::new();
        for _ in 0..128 {
            diag.mark("fixture", "begin", None);
        }
        assert_eq!(diag.remaining.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn pcm_peak_handles_clipping_and_silence_without_copying() {
        assert_eq!(peak_pcm16(&[0, 0, 0, 0]), 0.0);
        assert_eq!(peak_pcm16(&[0, 0x80, 0xff, 0x7f]), 1.0);
        assert_eq!(peak_pcm16(&[0, 0x40]), 0.5);
    }
    #[test]
    fn only_selected_app_has_plan_and_pid_generations_dedup() {
        assert!(!is_app_source("__mic__"));
        assert!(!is_app_source("input::mic"));
        assert!(!is_app_source("output::headset"));
        assert!(Plan::new("voice.exe", vec![id(2, 3), id(2, 3)], vec![])
            .is_some_and(|p| p.roots.len() == 1));
        assert!(Plan::new("voice.exe", vec![id(2, 3), id(2, 4)], vec![]).is_none());
    }
    #[test]
    fn same_verified_audible_root_is_not_poisoned_by_excluded_duplicate() {
        let root = id(2, 3);
        let plan = Plan::with_excluded_evidence(
            "voice.exe",
            vec![root.clone()],
            vec![root.clone()],
            vec![],
        )
        .unwrap();
        assert_eq!(plan.roots, vec![root.clone()]);
        assert!(plan.blocked_pids.is_empty());
        assert!(member_matches(&plan, &root, &root));
        // Exclusion alone cannot authorize a root; a mixed unknown/muted or
        // foreign root stays blocked even if its identity also appears valid.
        assert!(
            Plan::with_excluded_evidence("voice.exe", vec![], vec![root.clone()], vec![]).is_none()
        );
        assert!(Plan::with_excluded_evidence(
            "voice.exe",
            vec![root.clone()],
            vec![root.clone()],
            vec![root.pid]
        )
        .is_none());
        assert!(Plan::with_excluded_evidence(
            "voice.exe",
            vec![root.clone()],
            vec![id(2, 4)],
            vec![]
        )
        .is_none());
        let other_image = Identity {
            image: r"d:\\other\\voice.exe".into(),
            ..root.clone()
        };
        assert!(Plan::with_excluded_evidence(
            "voice.exe",
            vec![root.clone()],
            vec![other_image],
            vec![]
        )
        .is_none());
        let excluded_child = id(7, 4);
        let plan = Plan::with_excluded_evidence(
            "voice.exe",
            vec![root.clone()],
            vec![excluded_child.clone()],
            vec![],
        )
        .unwrap();
        assert!(!member_matches(&plan, &root, &excluded_child));
    }

    #[test]
    fn process_tree_member_rejects_foreign_mixed_muted_and_reused_identity() {
        let root = id(2, 3);
        let plan = Plan::new("voice.exe", vec![root.clone(), id(4, 5)], vec![9]).unwrap();
        assert!(member_matches(&plan, &root, &id(3, 4)));
        assert!(!member_matches(&plan, &root, &id(3, 2)));
        assert!(!member_matches(&plan, &root, &id(4, 6)));
        assert!(!member_matches(&plan, &root, &id(9, 4)));
        assert!(!member_matches(
            &plan,
            &root,
            &Identity {
                image: r"c:\\fake\\different.exe".into(),
                ..id(3, 4)
            }
        ));
    }
    #[test]
    fn different_installations_with_same_basename_are_ambiguous() {
        let other = Identity {
            image: r"d:\\other\\voice.exe".into(),
            ..id(3, 4)
        };
        assert!(Plan::new("voice.exe", vec![id(2, 3), other], vec![]).is_none());
    }
    #[test]
    fn old_child_cannot_be_attributed_to_reused_direct_parent() {
        let nodes = [
            Node { pid: 2, parent: 1 },
            Node { pid: 3, parent: 2 },
            Node { pid: 4, parent: 3 },
        ];
        assert!(chronology_valid(
            &nodes,
            &[(2, id(2, 10)), (2, id(3, 20)), (2, id(4, 30))]
        ));
        assert!(!chronology_valid(
            &nodes,
            &[(2, id(2, 10)), (2, id(3, 40)), (2, id(4, 30))]
        ));
    }
    #[test]
    fn overlapping_render_roots_are_not_captured_twice_or_widened() {
        let nodes = [
            Node { pid: 1, parent: 0 },
            Node { pid: 2, parent: 1 },
            Node { pid: 3, parent: 2 },
            Node { pid: 4, parent: 1 },
        ];
        let members = tree_members(&nodes, &[id(2, 3), id(3, 4)]).unwrap();
        assert_eq!(members, vec![(2, 2), (2, 3)]);
        assert_eq!(tree_members(&nodes, &[id(3, 4)]).unwrap(), vec![(3, 3)]);
        assert!(tree_members(&nodes, &[id(99, 4)]).is_none());
    }
    #[test]
    fn renewing_expired_identical_plan_cannot_reuse_late_old_peak() {
        let t = Instant::now();
        let mut s = Shared::default();
        let plan = Plan::new("voice.exe", vec![id(2, 3)], vec![]);
        s.update(plan.clone(), t);
        let old = s.generation;
        let late = t + LEASE - Duration::from_millis(10);
        s.publish(
            old,
            Reading {
                state: AppMeterState::Ready,
                peak: 0.9,
                at: late,
            },
            late,
        );
        assert!(s.reading.is_some());
        assert!(s.update(plan, t + LEASE + TICK));
        assert!(s.generation > old && s.reading.is_none());
        s.publish(
            old,
            Reading::new(AppMeterState::Ready, 1.0),
            t + LEASE + TICK,
        );
        assert!(s.reading.is_none());
    }
    #[test]
    fn stale_reading_and_old_generation_fail_closed() {
        let t = Instant::now();
        let mut s = Shared::default();
        s.update(Plan::new("voice.exe", vec![id(2, 3)], vec![]), t);
        let first = s.generation;
        s.publish(
            first,
            Reading {
                state: AppMeterState::Ready,
                peak: 0.8,
                at: t,
            },
            t,
        );
        assert_eq!(s.reading.unwrap().fresh(t), (AppMeterState::Ready, 0.8));
        assert_eq!(
            s.reading.unwrap().fresh(t + FRESH + TICK),
            (AppMeterState::Unavailable, 0.0)
        );
        s.update(Plan::new("voice.exe", vec![id(2, 4)], vec![]), t);
        s.publish(first, Reading::new(AppMeterState::Ready, 1.0), t);
        assert!(s.reading.is_none());
        s.publish(
            s.generation,
            Reading::new(AppMeterState::Ready, 1.0),
            t + LEASE + TICK,
        );
        assert!(s.reading.is_none());
        s.update(None, t);
        assert!(!s.current(first, t));
    }
    #[test]
    fn rejects_missing_future_and_backlogged_packet_timestamps() {
        assert_eq!(packet_age(100, 200), Some(Duration::from_nanos(10_000)));
        assert!(packet_age(0, 200).is_none());
        assert!(packet_age(201, 200).is_none());
        assert!(packet_age(100, 100 + MAX_PACKET_AGE_100NS + 1).is_none());
    }
    #[test]
    fn unready_status_never_carries_positive_scalar() {
        for state in [
            AppMeterState::ConsentRequired,
            AppMeterState::WaitingForApp,
            AppMeterState::Ambiguous,
            AppMeterState::Acquiring,
            AppMeterState::Unavailable,
        ] {
            assert_eq!(Reading::new(state, 1.0).peak, 0.0);
        }
    }
}
