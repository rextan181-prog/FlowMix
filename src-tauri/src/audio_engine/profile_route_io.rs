//! Windows adapter for the pure explicit-route journal. It does not use UI grouping
//! cache or infer routes from active devices. All calls run on the audio COM worker.
use super::{canonical_app_identity, build_pid_exe_map, policy_com, session_pid, pwstr_to_string_free,
    AudioPolicyRouter, RenderDeviceSessionSlot, DEVINTERFACE_AUDIO_RENDER_GUID};
use super::profile_routes::{self as policy, AppStatus, Journal, Observation, Outcome,
    ProcessIdentity, ProfilePlan, Route};
use std::collections::HashSet;
use std::time::{Duration, Instant};
use windows::core::{Interface, PWSTR};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, S_OK, WAIT_TIMEOUT};
use windows::Win32::Media::Audio::{
    eConsole, eMultimedia, eCommunications, eRender, AudioSessionStateExpired,
    DEVICE_STATE_ACTIVE, ERole, IAudioSessionControl2, IMMDeviceEnumerator,
};
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
    PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};

const ROLES: [ERole; 3] = [eConsole, eMultimedia, eCommunications];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProfileRouteMode {
    #[default] Permanent,
    /// Preference edit, not a fresh explicit profile selection.
    UpdatePermanent,
    Temporary,
    Restore,
}

#[derive(Clone, Debug, serde::Serialize, PartialEq, Eq)]
pub struct ProfileRouteStatus {
    pub(crate) app_key: String,
    pub(crate) mode: &'static str,
    pub(crate) state: &'static str,
    pub(crate) requested_output_id: Option<String>,
    pub(crate) effective_output_id: Option<String>,
    pub(crate) effective_known: bool,
    pub(crate) observed_output_id: Option<String>,
    pub(crate) observed_known: bool,
}

fn normalize_endpoint(id: &str) -> Option<String> {
    // Only the canonical MMDevice render endpoint form is accepted.
    (id.starts_with("{0.0.0.00000000}.") && crate::eq_apo::endpoint_guid(id).is_some())
        .then(|| id.to_ascii_lowercase())
}

fn output_id(route: &Route) -> Option<String> {
    match route { Route::SystemDefault => None, Route::Endpoint(id) => Some(id.clone()) }
}

pub(super) fn active_output_ids(enumerator: &IMMDeviceEnumerator) -> Option<HashSet<String>> {
    let devices = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) }.ok()?;
    let count = unsafe { devices.GetCount() }.ok()?;
    let mut ids = HashSet::new();
    for index in 0..count {
        let d = unsafe { devices.Item(index) }.ok()?;
        let id = pwstr_to_string_free(unsafe { d.GetId() }.ok()?);
        ids.insert(normalize_endpoint(&id)?);
    }
    Some(ids)
}

fn decode_policy(raw: Option<String>) -> Option<Route> {
    let Some(raw) = raw else { return Some(Route::SystemDefault); };
    if raw.starts_with("{0.0.0.00000000}.") {
        return normalize_endpoint(&raw).map(Route::Endpoint);
    }
    // Require the explicit MMDevice render class, not an arbitrary packed path.
    let lower = raw.to_ascii_lowercase();
    let prefix = r"\\?\swd#mmdevapi#";
    let tail = lower.strip_prefix(prefix)?;
    let (id, class) = tail.split_once('#')?;
    if class != DEVINTERFACE_AUDIO_RENDER_GUID { return None; }
    normalize_endpoint(id).map(Route::Endpoint)
}

fn role_route(router: &AudioPolicyRouter, pid: u32, role: ERole) -> Option<Route> {
    let factory = router.factory.as_ref()?;
    // Only a successful empty HSTRING is a confirmed system-default setting.
    // HRESULT failure is UNKNOWN, not permission to clear or overwrite a route.
    decode_policy(policy_com::get_persisted_endpoint(factory, pid, eRender, role).ok()?)
}

fn put_role(router: &AudioPolicyRouter, pid: u32, role: ERole, route: &Route) -> Result<(), String> {
    let factory = router.factory.as_ref().ok_or("Per-app routing unavailable")?;
    let packed = output_id(route).map(|id| format!(r"\\?\SWD#MMDEVAPI#{id}#{DEVINTERFACE_AUDIO_RENDER_GUID}"));
    policy_com::set_persisted_endpoint(factory, pid, eRender, role, packed.as_deref())
}

struct HeldProcess(HANDLE);
impl Drop for HeldProcess {
    fn drop(&mut self) { let _ = unsafe { CloseHandle(self.0) }; }
}
fn creation(handle: HANDLE) -> Option<u64> {
    let mut c = FILETIME::default();
    let mut e = FILETIME::default();
    let mut k = FILETIME::default();
    let mut u = FILETIME::default();
    unsafe { GetProcessTimes(handle, &mut c, &mut e, &mut k, &mut u) }.ok()?;
    let stamp = ((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64;
    (stamp != 0).then_some(stamp)
}
fn actual_image(handle: HANDLE) -> Option<String> {
    let mut path = vec![0u16; 32768];
    let mut len = path.len() as u32;
    unsafe { QueryFullProcessImageNameW(handle, PROCESS_NAME_FORMAT(0), PWSTR(path.as_mut_ptr()), &mut len) }.ok()?;
    String::from_utf16(path.get(..len as usize)?).ok().filter(|s| !s.is_empty())
}

struct VerifiedProcess {
    identity: ProcessIdentity,
    process: HeldProcess,
    ctrl: IAudioSessionControl2,
}
impl VerifiedProcess {
    fn current(&self) -> bool {
        (unsafe { WaitForSingleObject(self.process.0, 0) }) == WAIT_TIMEOUT
            && creation(self.process.0) == Some(self.identity.started_at)
            && session_pid(&self.ctrl) == (self.identity.pid, true)
            && unsafe { self.ctrl.GetState() }.is_ok_and(|s| s != AudioSessionStateExpired)
    }
    fn read_role(&self, router: &AudioPolicyRouter, index: usize) -> Option<Route> {
        if !self.current() { return None; }
        let route = role_route(router, self.identity.pid, *ROLES.get(index)?)?;
        self.current().then_some(route)
    }
    fn read_roles(&self, router: &AudioPolicyRouter) -> [Option<Route>;3] {
        std::array::from_fn(|i| self.read_role(router, i))
    }
    fn write_role(&self, router: &AudioPolicyRouter, index: usize, route: &Route) -> Result<(), String> {
        if !self.current() { return Err("Process/session identity changed".into()); }
        put_role(router, self.identity.pid, *ROLES.get(index).ok_or("Invalid role")?, route)
    }
}

struct Frame {
    outputs: HashSet<String>,
    processes: Vec<VerifiedProcess>,
    observations: Vec<Observation>,
    blocked: HashSet<String>,
}

/// Fresh, complete enumeration of active render endpoint IDs and session lists.
/// A protected process may be skipped only if ToolHelp can identify it as a different
/// app; if its name matches a tracked app, that app is indeterminate.
fn observe(
    enumerator: &IMMDeviceEnumerator,
    slots: &[RenderDeviceSessionSlot],
    router: &AudioPolicyRouter,
    keys: &HashSet<String>,
) -> Option<Frame> {
    let outputs = active_output_ids(enumerator)?;
    let managed: HashSet<_> = slots.iter().map(|s| normalize_endpoint(&s.device_id)).collect::<Option<_>>()?;
    if outputs != managed { return None; } // device discovery hasn't converged
    let mut processes: Vec<VerifiedProcess> = Vec::new();
    let mut blocked = HashSet::new();
    let mut names = None;
    for slot in slots {
        let sessions = unsafe { slot.session_manager.GetSessionEnumerator() }.ok()?;
        let count = unsafe { sessions.GetCount() }.ok()?;
        for idx in 0..count {
            let session = unsafe { sessions.GetSession(idx) }.ok()?;
            let state = unsafe { session.GetState() }.ok()?;
            if state == AudioSessionStateExpired { continue; }
            let ctrl = session.cast::<IAudioSessionControl2>().ok()?;
            if unsafe { ctrl.IsSystemSoundsSession() } == S_OK { continue; }
            let (pid, single_owner) = session_pid(&ctrl);
            if pid == 0 { return None; }
            if pid == std::process::id() { continue; }
            let opened = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, pid) }
                .ok().map(HeldProcess);
            let resolved = opened.and_then(|process| {
                let key = canonical_app_identity(&actual_image(process.0)?, "").0;
                let id = ProcessIdentity::new(&key, pid, creation(process.0)?)?;
                Some((id,process))
            });
            let Some((identity,process)) = resolved else {
                // Inaccessibility never authorizes acting on a PID or guessed name.
                let map = names.get_or_insert_with(build_pid_exe_map);
                let name = map.get(&pid)?;
                let key = canonical_app_identity(name, "").0;
                if keys.contains(&key) { blocked.insert(key); }
                continue;
            };
            let key = &identity.app_key;
            if !keys.contains(key) { continue; }
            let candidate = VerifiedProcess { identity, process, ctrl };
            if !single_owner || !candidate.current() {
                blocked.insert(candidate.identity.app_key.clone());
                continue;
            }
            if let Some(old) = processes.iter().find(|p| p.identity.pid == pid) {
                if old.identity != candidate.identity {
                    blocked.insert(old.identity.app_key.clone());
                    blocked.insert(candidate.identity.app_key.clone());
                }
            } else {
                processes.push(candidate);
            }
        }
    }
    let observations = processes.iter().map(|p| Observation::from_roles(p.identity.clone(),
        if blocked.contains(&p.identity.app_key) { [None,None,None] } else { p.read_roles(router) }
    )).collect();
    Some(Frame { outputs, processes, observations, blocked })
}

#[derive(Clone, Debug)]
struct Cell {
    process: usize,
    role: usize,
    prior: Route,
}

/// Only confirmed writes are eligible for compensation, and only while fresh
/// state still equals our written value. Never overwrite an external manual edit.
fn rollback_cells(
    cells: &[Cell],
    target: &Route,
    read: &mut impl FnMut(&Cell) -> Option<Route>,
    write: &mut impl FnMut(&Cell, &Route) -> Result<(), String>,
) -> bool {
    let mut complete = true;
    for cell in cells.iter().rev() {
        match read(cell) {
            Some(current) if current == cell.prior => {},
            Some(current) if current == *target => {
                if write(cell, &cell.prior).is_err() || read(cell).as_ref() != Some(&cell.prior) {
                    complete = false;
                }
            }
            _ => complete = false,
        }
    }
    complete
}

/// Verify and write every PID/role in a canonical app group, stopping on first
/// conflict. Windows may update a shared policy for sibling PIDs; only accept
/// an already-changed cell after a confirmed write of that role in this group.
fn transact_cells(
    cells: &[Cell],
    target: &Route,
    read: &mut impl FnMut(&Cell) -> Option<Route>,
    write: &mut impl FnMut(&Cell, &Route) -> Result<(), String>,
) -> Result<Vec<Cell>, String> {
    if cells.is_empty() || cells.iter().any(|c| read(c).as_ref() != Some(&c.prior)) {
        return Err("Route changed before writing; no change attempted".into());
    }
    let mut touched: Vec<Cell> = Vec::new();
    let result = (|| {
        for cell in cells {
            let current = read(cell).ok_or("Route read became unknown")?;
            if current == *target {
                if current != cell.prior && !touched.iter().any(|p| p.role == cell.role) {
                    return Err("Route changed outside this operation".to_string());
                }
                continue;
            }
            if current != cell.prior { return Err("Route changed outside this operation".into()); }
            let written = write(cell,target);
            let after = read(cell);
            if after.as_ref() == Some(target) {
                touched.push(cell.clone());
            }
            written?;
            if after.as_ref() != Some(target) { return Err("Route write was not confirmed".into()); }
        }
        if cells.iter().any(|c| read(c).as_ref() != Some(target)) {
            return Err("Group route readback disagrees across processes/roles".into());
        }
        Ok(())
    })();
    match result {
        Ok(()) => Ok(touched),
        Err(e) => {
            let rolled_back = rollback_cells(&touched,target,read,write)
                && cells.iter().all(|c| read(c).as_ref() == Some(&c.prior));
            if rolled_back { Err(e) } else { Err(format!("{e}; route rollback not fully confirmed")) }
        }
    }
}

fn cells_for(frame: &Frame, app: &str, router: &AudioPolicyRouter) -> Option<Vec<Cell>> {
    if frame.blocked.contains(app) { return None; }
    let mut cells = Vec::new();
    for (process,p) in frame.processes.iter().enumerate().filter(|(_,p)| p.identity.app_key==app) {
        for (role,prior) in p.read_roles(router).into_iter().enumerate() {
            cells.push(Cell { process, role, prior:prior? });
        }
    }
    (!cells.is_empty()).then_some(cells)
}

fn write_group(frame: &Frame, app: &str, target: &Route, expected: Option<&Route>, router: &AudioPolicyRouter)
    -> Result<Vec<Cell>,String>
{
    let cells = cells_for(frame,app,router).ok_or("No fully verified live application route")?;
    if expected.is_some_and(|prior| cells.iter().any(|c| &c.prior != prior)) {
        return Err("Application role routes changed before writing".into());
    }
    transact_cells(&cells,target,
        &mut |c| frame.processes[c.process].read_role(router,c.role),
        &mut |c,r| frame.processes[c.process].write_role(router,c.role,r))
}

fn compensate(frame: &Frame, touched: &[Cell], target: &Route, router: &AudioPolicyRouter) -> bool {
    rollback_cells(touched,target,
        &mut |c| frame.processes[c.process].read_role(router,c.role),
        &mut |c,r| frame.processes[c.process].write_role(router,c.role,r))
}

fn plan_from_routes(routes: Vec<(String,Option<String>)>) -> Result<ProfilePlan,String> {
    let entries = routes.into_iter().map(|(key,id)| {
        let route = match id {
            Some(id) => Route::Endpoint(normalize_endpoint(&id).ok_or("Invalid saved render endpoint")?),
            None => Route::SystemDefault,
        };
        Ok((key,route))
    }).collect::<Result<Vec<_>,&str>>()?;
    ProfilePlan::new(entries).map_err(str::to_string)
}

#[derive(Default)]
pub(super) struct RouteWorker {
    permanent: Journal,
    temporary: Journal,
    mode: ProfileRouteMode,
    last_report: Vec<ProfileRouteStatus>,
    report_dirty: bool,
    quiescing: bool,
}

impl RouteWorker {
    pub(super) fn set_plan(&mut self, routes: Vec<(String,Option<String>)>, mode: ProfileRouteMode) -> Result<(),String> {
        if self.quiescing { return Err("FlowMix route worker is closing".into()); }
        let plan = plan_from_routes(routes)?;
        match mode {
            ProfileRouteMode::Permanent => {
                // A fresh user-selected (or scheduled) profile intentionally
                // reapplies its saved explicit routes, even on a same-profile
                // reselect. This revokes the prior lease, not an unrelated edit.
                self.temporary.abandon_for_manual_profile();
                self.permanent.abandon_for_manual_profile();
                self.permanent.set_permanent_plan(plan);
                self.mode=ProfileRouteMode::Permanent;
            }
            ProfileRouteMode::UpdatePermanent => {
                if self.mode==ProfileRouteMode::Temporary {
                    return Err("Cannot update permanent routes while temporary profile owns routing".into());
                }
                // A remembered preference edited within the current selection
                // keeps same-plan manual suppression and pending restoration.
                self.permanent.set_permanent_plan(plan);
            }
            ProfileRouteMode::Temporary => {
                self.temporary.set_plan(plan);
                self.mode=ProfileRouteMode::Temporary;
            }
            ProfileRouteMode::Restore => {
                self.temporary.end();
                self.permanent.set_permanent_plan(plan);
                self.mode=ProfileRouteMode::Restore;
            }
        }
        Ok(())
    }

    pub(super) fn manual_override(&mut self, app_key: &str) {
        self.permanent.manual_override(app_key);
        self.temporary.manual_override(app_key);
    }

    fn keys(&self) -> HashSet<String> {
        let mut keys: HashSet<_> = self.temporary.poll_keys().collect();
        if self.mode != ProfileRouteMode::Temporary {
            keys.extend(self.permanent.poll_keys().filter(|key| !self.temporary.blocks_app(key)));
        }
        keys
    }

    fn reconcile_journals(&mut self) {
        for restored in self.temporary.take_confirmed_restores() {
            self.permanent.accept_temporary_restore(&restored);
        }
        for app in self.temporary.take_relinquished() {
            self.permanent.manual_override(&app);
        }
        self.permanent.take_relinquished();
    }

    pub(super) fn status(&self) -> Vec<ProfileRouteStatus> { self.last_report.clone() }

    pub(super) fn take_report(&mut self) -> Option<Vec<ProfileRouteStatus>> {
        std::mem::take(&mut self.report_dirty).then(|| self.last_report.clone())
    }

    fn report(&mut self, frame: Option<&Frame>, supported: bool) {
        let output_set = frame.map(|f| &f.outputs);
        let observations = frame.map(|f| f.observations.as_slice()).unwrap_or_default();
        let mut items = Vec::new();
        let add = |items: &mut Vec<ProfileRouteStatus>, journal: &Journal, key: &str, mode: &'static str| {
            let requested = journal.requested_route(key);
            let effective = requested.and_then(|r| output_set.map(|ids| r.available(ids)));
            let observed = policy::consensus(key,observations).map(|(_,r)| r);
            let status = journal.status(key);
            let state = if !supported { "unsupported" } else {
                match status {
                    Some(AppStatus::Suppressed) => "suppressed",
                    Some(AppStatus::ApplyFailed) => "apply_failed",
                    Some(AppStatus::RestoreFailed) => "restore_failed",
                    Some(AppStatus::Indeterminate) => "indeterminate",
                    Some(AppStatus::PendingRestore) => "restore_pending",
                    Some(AppStatus::Owned) if effective.as_ref() == observed && observed.is_some() => "applied",
                    Some(AppStatus::Observed) if effective.as_ref() == observed && observed.is_some() => "already_set",
                    _ => "pending",
                }
            };
            items.push(ProfileRouteStatus {
                app_key:key.to_owned(),mode,state,requested_output_id:requested.and_then(output_id),
                effective_output_id:effective.as_ref().and_then(output_id),effective_known:effective.is_some(),
                observed_output_id:observed.and_then(output_id),observed_known:observed.is_some(),
            });
        };
        for key in self.temporary.report_keys() {
            add(&mut items,&self.temporary,&key,if self.mode==ProfileRouteMode::Temporary {"temporary"} else {"restore"});
        }
        if self.mode!=ProfileRouteMode::Temporary {
            for key in self.permanent.report_keys() {
                if !self.temporary.blocks_app(&key) {
                    add(&mut items,&self.permanent,&key,"permanent");
                }
            }
        }
        items.sort_by(|a,b| a.app_key.cmp(&b.app_key));
        if self.last_report!=items {
            self.last_report=items;
            self.report_dirty=true;
        }
    }

    /// The caller refreshes normal session snapshots after any write attempt.
    /// No more than one canonical group transaction per poll.
    pub(super) fn tick(
        &mut self, enumerator: &IMMDeviceEnumerator, slots: &[RenderDeviceSessionSlot], router: &AudioPolicyRouter,
        shutting_down: bool,
    ) -> bool {
        let keys=self.keys();
        if keys.is_empty() || !router.is_supported() {
            self.report(None, router.is_supported());
            return false;
        }
        let Some(mut frame)=observe(enumerator,slots,router,&keys) else {
            self.report(None,true);
            return false;
        };

        // Restore removed temporary routes before attempting any permanent work.
        let temp_intent=self.temporary.next_intent(&frame.observations,&frame.outputs);
        self.reconcile_journals();
        let (temporary,intent)=if let Some(intent)=temp_intent {(true,Some(intent))}
        else if self.mode!=ProfileRouteMode::Temporary && !shutting_down && !self.quiescing {
            let available:Vec<_>=frame.observations.iter().filter(|o| !self.temporary.blocks_app(&o.identity.app_key)).cloned().collect();
            (false,self.permanent.next_intent(&available,&frame.outputs))
        } else {(true,None)};
        let Some(intent)=intent else {self.report(Some(&frame),true);return false;};
        let journal=if temporary {&mut self.temporary} else {&mut self.permanent};
        let Some(fresh)=observe(enumerator,slots,router,&keys) else {
            journal.cancel_unexecuted(&intent);
            self.report(None,true);
            return false;
        };
        frame=fresh;
        if !journal.validate(&intent,&frame.observations,&frame.outputs) {
            journal.cancel_unexecuted(&intent);
            self.report(Some(&frame),true);
            return false;
        }
        let result=write_group(&frame,&intent.identity.app_key,&intent.target,Some(&intent.expected),router);
        let mut after=observe(enumerator,slots,router,&keys);
        let mut confirmed_success=false;
        if let Ok(ref touched)=result {
            // Validate readback against every fresh observed process. If there is a new PID with
            // different policy, don't claim group success; undo only our verified touched roles.
            let confirmed=after.as_ref().is_some_and(|f| {
                policy::consensus(&intent.identity.app_key,&f.observations).is_some_and(|(_,r)| *r==intent.target)
                    && f.observations.iter().any(|o| o.identity==intent.identity)
            });
            confirmed_success=confirmed;
            if !confirmed {
                let ok=compensate(&frame,touched,&intent.target,router);
                tracing::warn!(app_key=%intent.identity.app_key,rollback_confirmed=ok,"profile route changed during readback; transaction not confirmed");
                after=observe(enumerator,slots,router,&keys);
            }
        } else if let Err(ref err)=result {
            tracing::warn!(app_key=%intent.identity.app_key,error=%err,"profile route write failed or was rolled back");
        }
        let observed=after.as_ref().map(|f| f.observations.as_slice()).unwrap_or_default();
        // A failed setter or failed group validation is never turned into success
        // merely because an uncertain/rolled-back policy now resembles the target.
        let unchanged=policy::consensus(&intent.identity.app_key,observed).is_some_and(|(_,r)|*r==intent.expected);
        let outcome=journal.acknowledge(&intent,if confirmed_success||unchanged {observed} else {&[]});
        match outcome {
            Outcome::Applied|Outcome::Restored => tracing::info!(app_key=%intent.identity.app_key,?outcome,"profile route policy confirmed"),
            _ => tracing::warn!(app_key=%intent.identity.app_key,?outcome,"profile route not confirmed"),
        }
        self.reconcile_journals();
        self.report(after.as_ref(),true);
        true
    }

    pub(super) fn shutdown(&mut self, enumerator:&IMMDeviceEnumerator, slots:&[RenderDeviceSessionSlot], router:&AudioPolicyRouter) {
        self.temporary.end();
        self.mode=ProfileRouteMode::Restore;
        self.quiescing=true;
        // Don't lengthen shutdown indefinitely on unavailable devices/closed apps.
        let deadline=Instant::now()+Duration::from_secs(1);
        for _ in 0..8 {
            if Instant::now()>=deadline || !self.tick(enumerator,slots,router,true) { break; }
        }
        let pending=self.temporary.report_keys().len();
        if pending>0 { tracing::warn!(pending,"temporary routes could not all be restored before exit; no stale PID was used"); }
    }
}

/// Explicit manual route IPC. User intent may unify split roles, but partial
/// changes are compensated using the individual confirmed prior role values.
pub(super) fn apply_manual(
    enumerator:&IMMDeviceEnumerator, slots:&[RenderDeviceSessionSlot],
    router:&AudioPolicyRouter, app_key:&str, device_id:Option<&str>,
) -> Result<(),String> {
    let keys=HashSet::from([app_key.to_owned()]);
    let frame=observe(enumerator,slots,router,&keys).ok_or(
        "Windows did not supply a complete current device/session list. No route was written. Start audio in the app, refresh and retry; if unavailable, use Windows Volume Mixer.")?;
    let desired=match device_id {
        None=>Route::SystemDefault,
        Some(id)=>{
            let id=normalize_endpoint(id).ok_or("Invalid render endpoint")?;
            if !frame.outputs.contains(&id) {return Err("Output device is no longer available".into());}
            Route::Endpoint(id)
        }
    };
    let touched=write_group(&frame,app_key,&desired,None,router).map_err(|e| {
        if e=="No fully verified live application route" {
            "Windows did not confirm the prior route for every live render process and all three roles. No route was written. Start audio in the app, refresh and retry; if this persists, use Windows Volume Mixer.".to_owned()
        } else {
            format!("{e}. Recheck the application's output in Windows Volume Mixer before retrying.")
        }
    })?;
    let confirmed=observe(enumerator,slots,router,&keys).is_some_and(|after|
        policy::consensus(app_key,&after.observations).is_some_and(|(_,r)|*r==desired));
    if confirmed {Ok(())} else {
        let rolled_back=compensate(&frame,&touched,&desired,router);
        Err(if rolled_back {"Manual route group readback was not confirmed; attempted write rolled back".into()}
            else {"Manual route not confirmed and rollback was incomplete".into()})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell as Value,RefCell};
    fn ep(s:&str)->Route {Route::Endpoint(s.into())}
    fn cells(n:usize,prior:&Route)->Vec<Cell> {(0..n).flat_map(|process|(0..3).map(move|role|Cell{process,role,prior:prior.clone()})).collect()}
    #[test]
    fn default_and_unknown_policy_are_not_equivalent() {
        let id="{0.0.0.00000000}.{12345678-9abc-def0-1234-56789abcdef0}";
        assert_eq!(decode_policy(None),Some(Route::SystemDefault));
        assert_eq!(decode_policy(Some(String::new())),None);
        assert_eq!(decode_policy(Some(id.into())),Some(ep(id)));
        assert_eq!(decode_policy(Some(format!(r"\\?\SWD#MMDEVAPI#{id}#{DEVINTERFACE_AUDIO_RENDER_GUID}"))),Some(ep(id)));
        assert_eq!(decode_policy(Some(format!(r"\\?\SWD#MMDEVAPI#{id}#wrong-class"))),None);
    }
    #[test]
    fn all_roles_and_processes_verify_and_partial_failure_rolls_back() {
        let a=ep("A");let b=ep("B");
        let body=RefCell::new(vec![vec![a.clone();3];2]);
        let fail_at=Value::new(Some((1,1)));
        let read=|c:&Cell|Some(body.borrow()[c.process][c.role].clone());
        let write=|c:&Cell,r:&Route| {
            if fail_at.get()==Some((c.process,c.role)) && r==&b {return Err("failed".into());}
            body.borrow_mut()[c.process][c.role]=r.clone();Ok(())
        };
        assert!(transact_cells(&cells(2,&a),&b,&mut {read},&mut {write}).is_err());
        assert_eq!(*body.borrow(),vec![vec![a.clone();3];2]);
        fail_at.set(None);
        assert_eq!(transact_cells(&cells(2,&a),&b,&mut {read},&mut {write}).unwrap().len(),6);
        assert_eq!(*body.borrow(),vec![vec![b;3];2]);
    }
    #[test]
    fn partial_group_rollback_never_overwrites_manual_edit() {
        let a=ep("A");let b=ep("B");let manual=ep("manual");
        let body=RefCell::new(vec![vec![a.clone();3]]);
        let mut read=|c:&Cell|Some(body.borrow()[c.process][c.role].clone());
        let mut write=|c:&Cell,r:&Route| {
            if c.role==1 && r==&b {
                body.borrow_mut()[0][0]=manual.clone();
                return Err("second role failed".into());
            }
            body.borrow_mut()[c.process][c.role]=r.clone();Ok(())
        };
        let err=transact_cells(&cells(1,&a),&b,&mut read,&mut write).unwrap_err();
        assert!(err.contains("rollback not fully confirmed"));
        assert_eq!(body.borrow()[0][0],manual);
    }
    #[test]
    fn group_policy_shared_by_processes_is_verified_not_rewritten() {
        let a=ep("A");let b=ep("B");
        let body=RefCell::new(vec![a.clone();3]);
        let writes=Value::new(0);
        let mut read=|c:&Cell|Some(body.borrow()[c.role].clone());
        let mut write=|c:&Cell,r:&Route|{writes.set(writes.get()+1);body.borrow_mut()[c.role]=r.clone();Ok(())};
        assert_eq!(transact_cells(&cells(2,&a),&b,&mut read,&mut write).unwrap().len(),3);
        assert_eq!(writes.get(),3);
    }
    #[test]
    fn status_reports_pending_fallback_and_emits_only_changes() {
        let id="{0.0.0.00000000}.{12345678-9abc-def0-1234-56789abcdef0}";
        let mut worker=RouteWorker::default();
        worker.set_plan(vec![("discord.exe".into(),Some(id.into()))],ProfileRouteMode::Permanent).unwrap();
        worker.report(None,true);
        let first=worker.take_report().unwrap();
        assert_eq!(first[0].state,"pending");
        assert!(!first[0].effective_known && !first[0].observed_known);
        let f=Frame { outputs:HashSet::new(), processes:vec![], observations:vec![], blocked:HashSet::new() };
        worker.report(Some(&f),true);
        let fallback=worker.take_report().unwrap();
        assert_eq!(fallback[0].requested_output_id.as_deref(),Some(id));
        assert!(fallback[0].effective_known);
        assert!(fallback[0].effective_output_id.is_none());
        worker.report(Some(&f),true);
        assert!(worker.take_report().is_none());
    }
    #[test]
    fn explicit_permanent_reselect_is_fresh_but_preference_edit_preserves_suppression() {
        let target="{0.0.0.00000000}.{12345678-9abc-def0-1234-56789abcdef0}";
        let other="{0.0.0.00000000}.{12345678-9abc-def0-1234-56789abcdef1}";
        let key="discord.exe";
        let routes=||vec![(key.into(),Some(target.into()))];
        let devices=HashSet::from([target.into(),other.into()]);
        let observation=Observation::from_roles(ProcessIdentity::new(key,3,7).unwrap(),
            [Some(ep(other)),Some(ep(other)),Some(ep(other))]);
        let mut worker=RouteWorker::default();
        worker.set_plan(routes(),ProfileRouteMode::Permanent).unwrap();
        worker.manual_override(key);
        worker.set_plan(routes(),ProfileRouteMode::UpdatePermanent).unwrap();
        assert_eq!(worker.permanent.status(key),Some(AppStatus::Suppressed));
        assert!(worker.permanent.next_intent(std::slice::from_ref(&observation),&devices).is_none());
        worker.set_plan(routes(),ProfileRouteMode::Permanent).unwrap();
        let intent=worker.permanent.next_intent(std::slice::from_ref(&observation),&devices).unwrap();
        assert_eq!(intent.target,ep(target));
        assert_eq!(intent.expected,ep(other));
    }
    #[test]
    fn paused_permanent_plan_cannot_override_new_manual_route_during_game() {
        let a="{0.0.0.00000000}.{12345678-9abc-def0-1234-56789abcdef0}";
        let b="{0.0.0.00000000}.{12345678-9abc-def0-1234-56789abcdef1}";
        let c="{0.0.0.00000000}.{12345678-9abc-def0-1234-56789abcdef2}";
        let app="discord.exe";
        let ids=HashSet::from([a.to_owned(),b.to_owned(),c.to_owned()]);
        let observation=|r:Route| Observation::from_roles(ProcessIdentity::new(app,6,9).unwrap(),
            [Some(r.clone()),Some(r.clone()),Some(r)]);
        let mut worker=RouteWorker::default();
        worker.set_plan(vec![(app.into(),Some(a.into()))],ProfileRouteMode::Permanent).unwrap();
        assert!(worker.permanent.next_intent(&[observation(ep(a))],&ids).is_none());
        worker.set_plan(vec![(app.into(),Some(b.into()))],ProfileRouteMode::Temporary).unwrap();
        let intent=worker.temporary.next_intent(&[observation(ep(a))],&ids).unwrap();
        assert_eq!(worker.temporary.acknowledge(&intent,&[observation(ep(b))]),Outcome::Applied);
        worker.set_plan(vec![(app.into(),Some(a.into()))],ProfileRouteMode::Restore).unwrap();
        // User changed Windows route while departing the game; skip restore and
        // propagate the same suppression to the paused permanent profile.
        assert!(worker.temporary.next_intent(&[observation(ep(c))],&ids).is_none());
        worker.reconcile_journals();
        assert_eq!(worker.permanent.status(app),Some(AppStatus::Suppressed));
        assert!(worker.permanent.next_intent(&[observation(ep(c))],&ids).is_none());
        assert!(worker.keys().is_empty());
    }
    #[test]
    fn unknown_role_rejects_all_writes() {
        let a=ep("A");let b=ep("B");
        let writes=Value::new(0);
        let mut read=|c:&Cell|if c.role==1 {None} else {Some(a.clone())};
        let mut write=|_:&Cell,_:&Route|{writes.set(writes.get()+1);Ok(())};
        assert!(transact_cells(&cells(1,&a),&b,&mut read,&mut write).is_err());
        assert_eq!(writes.get(),0);
    }
}
