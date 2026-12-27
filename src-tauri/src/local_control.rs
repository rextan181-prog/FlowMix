//! Experimental 2.5 local CLI; no HTTP routes, autostart, tray focus, or profile import.
use super::{AppHandle, AppState, InnerAppState, Manager};
use flowmix_local_control::{applied, exact, Command, Failure, Request, Result};
use serde_json::{json, Value};

pub(crate) fn start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let res = flowmix_local_control::pipe::serve(move |req| {
            let a = app.clone();
            async move { dispatch(&a, req).await }
        })
        .await;
        if let Err(e) = res {
            tracing::warn!("Local CLI unavailable: {}", e.code)
        }
    });
}
fn app_dto(g: &crate::models::AppChannelGroup) -> Value {
    json!({"app_key":g.app_key,"label":g.app_name,"volume_percent":(g.volume.clamp(0.0,1.0)*100.0).round() as u8,"muted":g.is_muted})
}
async fn dispatch(app: &AppHandle, req: Request) -> Result<Value> {
    use Command::*;
    flowmix_local_control::validate(&req)?;
    if crate::shutdown_started() {
        return Err(Failure::new("not_ready", "FlowMix is closing"));
    }
    let st = app
        .try_state::<AppState>()
        .and_then(|s| s.try_get())
        .ok_or_else(|| Failure::new("not_ready", "FlowMix is starting"))?;
    if req.command.mutates() && st.profile_switch.recovery_pending() {
        return Err(Failure::new(
            "protected",
            "Resolve pending profile recovery in FlowMix first",
        ));
    }
    match req.command {
        AppsList {} => {
            let s = st
                .audio
                .get_snapshot()
                .await
                .map_err(|_| Failure::new("unavailable", "Audio snapshot unavailable"))?;
            let apps: Vec<_> = s
                .groups
                .iter()
                .filter(|g| {
                    !g.sessions.is_empty()
                        && !g.is_system_service
                        && g.app_key != "__system_sounds__"
                })
                .map(app_dto)
                .collect();
            Ok(json!({"apps":apps}))
        }
        AppGet { app_key } => {
            let s = st
                .audio
                .get_snapshot()
                .await
                .map_err(|_| Failure::new("unavailable", "Audio snapshot unavailable"))?;
            let g = exact(&s.groups, &app_key, |g| &g.app_key)?;
            if g.sessions.is_empty() || g.is_system_service || g.app_key == "__system_sounds__" {
                return Err(Failure::new("not_found", "No eligible live application"));
            }
            Ok(json!({"app":app_dto(g)}))
        }
        AppVolume { .. } | AppMute { .. } => {
            st.audio.local_app_write(req.command).await?;
            Ok(applied())
        }
        ProfilesList {} => {
            let store = st.store.lock();
            let profiles: Vec<_> = store
                .config
                .profiles
                .iter()
                .map(|p| json!({"id":p.id,"name":p.name}))
                .collect();
            Ok(json!({"profiles":profiles,"active_profile_id":store.config.active_profile_id}))
        }
        ProfileApply { profile_id } => profile(app, &st, &profile_id).await,
    }
}
async fn profile(app: &AppHandle, st: &InnerAppState, id: &str) -> Result<Value> {
    {
        let store = st.store.lock();
        exact(&store.config.profiles, id, |p| &p.id)?;
    }
    crate::profile_switch::manual(app, st, id)
        .await
        .map_err(|_| {
            Failure::new(
                "outcome_unknown",
                "Not all profile changes were confirmed; inspect FlowMix before retrying",
            )
        })?;
    Ok(applied())
}
