use crate::audio_engine::AudioHandle;
use crate::models::{AudioProfile, RemoteServerConfig, RemoteStatus};
use crate::profiles::ProfileStore;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::Thread;
use std::time::{Duration, Instant};

/// Concurrent HTTP connections served at once; extra connections are dropped (a slow client
/// must not be able to block the remote for everyone).
const MAX_CONNECTIONS: usize = 8;
/// Wrong PINs allowed per client IP before it is locked out for `LOCKOUT`.
const MAX_PIN_FAILURES: u32 = 5;
const LOCKOUT: Duration = Duration::from_secs(60);

/// Random 6-digit PIN (std's hasher keys are seeded from the OS RNG).
pub fn generate_pin() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
    );
    format!("{:06}", h.finish() % 1_000_000)
}

/// Failed PIN attempts per client IP.
#[derive(Default)]
struct AuthGuard {
    failures: HashMap<IpAddr, (u32, Instant)>,
}

impl AuthGuard {
    fn locked_out(&mut self, ip: IpAddr) -> bool {
        self.failures.retain(|_, (_, at)| at.elapsed() < LOCKOUT);
        self.failures
            .get(&ip)
            .map(|(n, _)| *n >= MAX_PIN_FAILURES)
            .unwrap_or(false)
    }

    fn record_failure(&mut self, ip: IpAddr) {
        let entry = self.failures.entry(ip).or_insert((0, Instant::now()));
        entry.0 += 1;
        entry.1 = Instant::now();
        if entry.0 == MAX_PIN_FAILURES {
            tracing::warn!("remote control: {ip} locked out after {MAX_PIN_FAILURES} wrong PINs");
        }
    }

    fn record_success(&mut self, ip: IpAddr) {
        self.failures.remove(&ip);
    }
}
use tauri::{AppHandle, Emitter};

#[derive(Clone)]
pub struct RemoteHandle {
    config: Arc<Mutex<RemoteServerConfig>>,
    status: Arc<Mutex<RemoteStatus>>,
    shutdown_flag: Arc<AtomicBool>,
    worker_thread: Thread,
}

impl RemoteHandle {
    pub fn reload_config(&self, cfg: RemoteServerConfig) {
        *self.config.lock() = cfg;
        self.worker_thread.unpark();
    }

    pub fn get_status(&self) -> RemoteStatus {
        self.status.lock().clone()
    }

    pub fn shutdown(&self) {
        self.shutdown_flag.store(true, Ordering::Release);
        self.worker_thread.unpark();
    }
}

#[derive(Serialize)]
struct RemoteSnapshotDto {
    master_volume: f32,
    master_peak: f32,
    master_muted: bool,
    mic_peak: f32,
    mic_muted: bool,
    ducking_active: bool,
    default_output_id: Option<String>,
    active_profile_id: Option<String>,
    outputs: Vec<RemoteDeviceDto>,
    profiles: Vec<RemoteProfileDto>,
    groups: Vec<RemoteGroupDto>,
}

#[derive(Serialize)]
struct RemoteDeviceDto {
    id: String,
    name: String,
    is_default: bool,
}

#[derive(Serialize)]
struct RemoteProfileDto {
    id: String,
    name: String,
}

#[derive(Serialize)]
struct RemoteGroupDto {
    app_key: String,
    app_name: String,
    volume: f32,
    peak: f32,
    balance: f32,
    is_muted: bool,
    is_soloed: bool,
    is_ducked: bool,
    is_locked: bool,
    dca_group: Option<String>,
    short_device_name: String,
}

#[derive(Deserialize)]
struct RemoteActionReq {
    action: String,
    app_key: Option<String>,
    volume: Option<f32>,
    balance: Option<f32>,
    muted: Option<bool>,
    profile_id: Option<String>,
    device_id: Option<String>,
}

pub fn detect_lan_ipv4s(port: u16) -> Vec<String> {
    let mut urls = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for probe in ["192.168.1.1:80", "10.0.0.1:80", "8.8.8.8:80"] {
        if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
            if sock.connect(probe).is_ok() {
                if let Ok(addr) = sock.local_addr() {
                    let ip = addr.ip();
                    if ip.is_ipv4() && !ip.is_loopback() {
                        let s = format!("http://{ip}:{port}");
                        if seen.insert(s.clone()) {
                            urls.push(s);
                        }
                    }
                }
            }
        }
    }
    let local = format!("http://127.0.0.1:{port}");
    if seen.insert(local.clone()) {
        urls.push(local);
    }
    urls
}

fn build_qr_map(urls: &[String]) -> HashMap<String, String> {
    urls.iter()
        .filter_map(|u| crate::qrcode::encode_qr_svg(u).map(|svg| (u.clone(), svg)))
        .collect()
}

pub fn spawn_remote_server(
    app: AppHandle,
    audio: AudioHandle,
    store: Arc<Mutex<ProfileStore>>,
    initial_cfg: RemoteServerConfig,
) -> Result<RemoteHandle, String> {
    let config = Arc::new(Mutex::new(initial_cfg.clone()));
    let init_urls = detect_lan_ipv4s(initial_cfg.port);
    let status = Arc::new(Mutex::new(RemoteStatus {
        running: false,
        port: initial_cfg.port,
        qr_svgs: build_qr_map(&init_urls),
        urls: init_urls,
        pin_required: !initial_cfg.pin.trim().is_empty(),
        error: None,
    }));
    let shutdown_flag = Arc::new(AtomicBool::new(false));

    let cfg_clone = Arc::clone(&config);
    let status_clone = Arc::clone(&status);
    let stop_clone = Arc::clone(&shutdown_flag);

    let join = std::thread::Builder::new()
        .name("flowmix-remote-http".to_string())
        .spawn(move || {
            let mut active_listener: Option<(u16, TcpListener)> = None;
            let active_conns = Arc::new(AtomicUsize::new(0));
            let auth = Arc::new(Mutex::new(AuthGuard::default()));

            while !stop_clone.load(Ordering::Acquire) {
                let cfg = cfg_clone.lock().clone();
                let pin_req = !cfg.pin.trim().is_empty();

                if !cfg.enabled {
                    active_listener = None;
                    let urls = detect_lan_ipv4s(cfg.port);
                    let mut st = status_clone.lock();
                    // QR codes are only rebuilt when the address list actually changed.
                    if st.urls != urls || st.port != cfg.port || st.running {
                        *st = RemoteStatus {
                            running: false,
                            port: cfg.port,
                            qr_svgs: build_qr_map(&urls),
                            urls,
                            pin_required: pin_req,
                            error: None,
                        };
                    } else {
                        st.pin_required = pin_req;
                    }
                    drop(st);
                    std::thread::park_timeout(Duration::from_millis(1500));
                    continue;
                }

                let need_rebind = match active_listener {
                    Some((bound_port, _)) => bound_port != cfg.port,
                    None => true,
                };

                if need_rebind {
                    active_listener = None;
                    let bind_addr = format!("0.0.0.0:{}", cfg.port);
                    let urls = detect_lan_ipv4s(cfg.port);
                    match TcpListener::bind(&bind_addr) {
                        Ok(listener) => {
                            let _ = listener.set_nonblocking(true);
                            *status_clone.lock() = RemoteStatus {
                                running: true,
                                port: cfg.port,
                                qr_svgs: build_qr_map(&urls),
                                urls,
                                pin_required: pin_req,
                                error: None,
                            };
                            active_listener = Some((cfg.port, listener));
                        }
                        Err(err) => {
                            *status_clone.lock() = RemoteStatus {
                                running: false,
                                port: cfg.port,
                                qr_svgs: build_qr_map(&urls),
                                urls,
                                pin_required: pin_req,
                                error: Some(format!("Port {} bind failed: {err}", cfg.port)),
                            };
                            std::thread::park_timeout(Duration::from_millis(1200));
                            continue;
                        }
                    }
                } else {
                    let mut st = status_clone.lock();
                    st.pin_required = pin_req;
                }

                if let Some((_, ref listener)) = active_listener {
                    let mut accepted_any = false;
                    for _ in 0..8 {
                        match listener.accept() {
                            Ok((stream, peer)) => {
                                accepted_any = true;
                                if active_conns.load(Ordering::Acquire) >= MAX_CONNECTIONS {
                                    drop(stream);
                                    continue;
                                }
                                let _ = stream.set_nonblocking(false);
                                active_conns.fetch_add(1, Ordering::AcqRel);
                                let conns = Arc::clone(&active_conns);
                                let pin = cfg.pin.clone();
                                let (app, audio, store, auth) = (
                                    app.clone(),
                                    audio.clone(),
                                    Arc::clone(&store),
                                    Arc::clone(&auth),
                                );
                                let spawned = std::thread::Builder::new()
                                    .name("flowmix-remote-conn".to_string())
                                    .spawn(move || {
                                        handle_http_connection(
                                            stream,
                                            peer.ip(),
                                            &pin,
                                            &auth,
                                            &app,
                                            &audio,
                                            &store,
                                        );
                                        conns.fetch_sub(1, Ordering::AcqRel);
                                    });
                                if spawned.is_err() {
                                    active_conns.fetch_sub(1, Ordering::AcqRel);
                                }
                            }
                            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                            Err(_) => break,
                        }
                    }
                    if !accepted_any {
                        std::thread::park_timeout(Duration::from_millis(35));
                    }
                }
            }
        })
        .map_err(|e| format!("Failed to spawn remote HTTP server: {e}"))?;

    Ok(RemoteHandle {
        config,
        status,
        shutdown_flag,
        worker_thread: join.thread().clone(),
    })
}

pub fn parse_http_head(raw: &[u8]) -> Option<(String, String, HashMap<String, String>, usize)> {
    let marker = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head_str = std::str::from_utf8(&raw[..marker]).ok()?;
    let mut lines = head_str.lines();
    let req_line = lines.next()?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next()?.to_ascii_uppercase();
    let path = parts.next()?.split('?').next()?.to_string();

    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    Some((method, path, headers, marker + 4))
}

/// Constant-time comparison so response timing does not leak how many PIN digits matched.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= usize::from(x ^ y);
    }
    diff == 0
}

pub fn verify_remote_pin(expected_pin: &str, headers: &HashMap<String, String>) -> bool {
    let trimmed = expected_pin.trim();
    if trimmed.is_empty() {
        return true;
    }
    headers
        .get("x-flowmix-pin")
        .map(|v| constant_time_eq(v.trim().as_bytes(), trimmed.as_bytes()))
        .unwrap_or(false)
}

/// DNS-rebinding guard: browsers send the hostname the page was loaded from. The remote UI is
/// opened by IP (QR code) or `localhost`; any other hostname means a foreign site is pointing a
/// DNS name at this machine to script it.
pub fn is_allowed_host(headers: &HashMap<String, String>) -> bool {
    let Some(host) = headers.get("host") else {
        return false;
    };
    let host = host.trim();
    let bare = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        host.rsplit_once(':').map(|(h, _)| h).unwrap_or(host)
    };
    bare.eq_ignore_ascii_case("localhost") || bare.parse::<IpAddr>().is_ok()
}

fn handle_http_connection(
    mut stream: TcpStream,
    peer_ip: IpAddr,
    expected_pin: &str,
    auth: &Mutex<AuthGuard>,
    app: &AppHandle,
    audio: &AudioHandle,
    store: &Arc<Mutex<ProfileStore>>,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(800)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(800)));

    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 2048];
    let mut parsed_head: Option<(String, String, HashMap<String, String>, usize)> = None;

    for _ in 0..12 {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if parsed_head.is_none() {
                    parsed_head = parse_http_head(&buf);
                }
                if let Some((_, _, ref hdrs, body_start)) = parsed_head {
                    let content_len = hdrs
                        .get("content-length")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(0)
                        .min(32 * 1024);
                    if buf.len() >= body_start + content_len {
                        break;
                    }
                }
                if buf.len() > 36 * 1024 {
                    break;
                }
            }
            Err(_) => break,
        }
    }

    let Some((method, path, headers, body_start)) = parsed_head else {
        write_http(&mut stream, "400 Bad Request", "text/plain", b"Bad Request");
        return;
    };

    if !is_allowed_host(&headers) {
        write_http(&mut stream, "421 Misdirected Request", "text/plain", b"Use the IP address");
        return;
    }

    if method == "OPTIONS" {
        // No CORS: the remote page is same-origin, foreign sites get no preflight approval.
        write_http(&mut stream, "204 No Content", "text/plain", b"");
        return;
    }

    if path == "/" || path == "/index.html" {
        write_http(&mut stream, "200 OK", "text/html; charset=utf-8", REMOTE_WEB_HTML.as_bytes());
        return;
    }

    if path.starts_with("/api/") {
        if auth.lock().locked_out(peer_ip) {
            write_http(
                &mut stream,
                "429 Too Many Requests",
                "application/json",
                br#"{"error":"LOCKED_OUT"}"#,
            );
            return;
        }
        // The custom header forces a CORS preflight for any cross-site request (CSRF guard).
        if !headers.contains_key("x-flowmix-remote") {
            write_http(&mut stream, "403 Forbidden", "application/json", br#"{"error":"FORBIDDEN"}"#);
            return;
        }
        if !verify_remote_pin(expected_pin, &headers) {
            if headers.contains_key("x-flowmix-pin") {
                auth.lock().record_failure(peer_ip);
            }
            write_http(
                &mut stream,
                "401 Unauthorized",
                "application/json",
                br#"{"error":"PIN_REQUIRED"}"#,
            );
            return;
        }
        auth.lock().record_success(peer_ip);
    }

    if method == "GET" && path == "/api/snapshot" {
        match tauri::async_runtime::block_on(audio.get_snapshot()) {
            Ok(snap) => {
                let meters = audio.get_latest_meters();
                let (profiles, aliases) = {
                    let st = store.lock();
                    (st.config.profiles.clone(), st.config.device_aliases.clone())
                };
                let dto = RemoteSnapshotDto {
                    master_volume: snap.master_volume,
                    master_peak: meters.master_peak,
                    master_muted: snap.master_muted,
                    mic_peak: meters.mic_peak,
                    mic_muted: snap.default_input_muted,
                    ducking_active: snap.ducking_active,
                    default_output_id: snap.default_output_id,
                    active_profile_id: snap.active_profile_id,
                    outputs: snap
                        .outputs
                        .into_iter()
                        .map(|d| RemoteDeviceDto {
                            name: aliases.get(&d.id).cloned().unwrap_or(d.name),
                            id: d.id,
                            is_default: d.is_default,
                        })
                        .collect(),
                    profiles: profiles
                        .into_iter()
                        .map(|p| RemoteProfileDto {
                            id: p.id,
                            name: p.name,
                        })
                        .collect(),
                    groups: snap
                        .groups
                        .into_iter()
                        .filter(|g| g.is_active)
                        .map(|g| {
                            let peak = meters
                                .groups
                                .get(&g.group_id)
                                .copied()
                                .or_else(|| meters.app_peaks.get(&g.app_key).copied())
                                .unwrap_or(0.0);
                            RemoteGroupDto {
                                app_key: g.app_key,
                                app_name: g.app_name,
                                volume: g.volume,
                                peak,
                                balance: g.balance,
                                is_muted: g.is_muted,
                                is_soloed: g.is_soloed,
                                is_ducked: g.is_ducked,
                                is_locked: g.is_locked,
                                dca_group: g.dca_group,
                                short_device_name: g.short_device_name,
                            }
                        })
                        .collect(),
                };
                let json = serde_json::to_vec(&dto).unwrap_or_else(|_| b"{}".to_vec());
                write_http(&mut stream, "200 OK", "application/json", &json);
            }
            Err(e) => {
                let body = serde_json::to_vec(&serde_json::json!({ "error": e })).unwrap_or_default();
                write_http(&mut stream, "500 Internal Server Error", "application/json", &body);
            }
        }
        return;
    }

    if method == "POST" && path == "/api/action" {
        let content_len = headers
            .get("content-length")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0)
            .min(32 * 1024);
        let body_end = (body_start + content_len).min(buf.len());
        let Ok(req) = serde_json::from_slice::<RemoteActionReq>(&buf[body_start..body_end]) else {
            write_http(&mut stream, "400 Bad Request", "application/json", br#"{"error":"Invalid JSON"}"#);
            return;
        };

        let result: Result<(), String> = tauri::async_runtime::block_on(async {
            match req.action.as_str() {
                "master_volume" => {
                    let vol = req.volume.unwrap_or(1.0);
                    audio.set_master_volume(vol).await?;
                }
                "master_mute" => {
                    let muted = req.muted.unwrap_or(false);
                    audio.set_master_mute(muted).await?;
                }
                "mic_mute" => {
                    let muted = req.muted.unwrap_or(false);
                    let snap = audio.set_input_mute(muted).await?;
                    crate::update_tray_mic_indicator(app, snap.default_input_muted);
                }
                "app_volume" => {
                    if let (Some(k), Some(v)) = (req.app_key, req.volume) {
                        audio.set_app_volume(k, v).await?;
                    }
                }
                "app_mute" => {
                    if let (Some(k), Some(m)) = (req.app_key, req.muted) {
                        audio.set_app_mute(k, m).await?;
                    }
                }
                "app_balance" => {
                    if let (Some(k), Some(b)) = (req.app_key, req.balance) {
                        audio.set_app_balance(k, b).await?;
                    }
                }
                "default_output" => {
                    if let Some(dev_id) = req.device_id {
                        let snap = audio
                            .set_default_device(dev_id, crate::models::DeviceFlow::Render)
                            .await?;
                        let cfg = store.lock().config.clone();
                        crate::rebuild_tray_menu(app, &cfg, &snap.outputs);
                        let _ = app.emit("audio://sessions", &snap);
                    }
                }
                "toggle_output" => {
                    let (a, b) = {
                        let st = store.lock();
                        (
                            st.config.toggle_devices.device_a_id.clone(),
                            st.config.toggle_devices.device_b_id.clone(),
                        )
                    };
                    let snap = audio.toggle_output_pair(a, b).await?;
                    let cfg = store.lock().config.clone();
                    crate::rebuild_tray_menu(app, &cfg, &snap.outputs);
                    let _ = app.emit("audio://sessions", &snap);
                }
                "apply_profile" => {
                    if let Some(pid) = req.profile_id {
                        let profile_opt: Option<AudioProfile> = {
                            let mut st = store.lock();
                            let found = st.config.profiles.iter().find(|p| p.id == pid).cloned();
                            if found.is_some() {
                                st.config.active_profile_id = Some(pid);
                                let _ = st.save();
                            }
                            found
                        };
                        if let Some(profile) = profile_opt {
                            let snap = audio.apply_profile(profile.clone()).await?;
                            let cfg = store.lock().config.clone();
                            crate::sync_eq_apo_for_profile(&cfg, &profile).await;
                            crate::rebuild_tray_menu(app, &cfg, &snap.outputs);
                            let _ = app.emit("audio://sessions", &snap);
                            let _ = app.emit("config://updated", &cfg);
                        }
                    }
                }
                _ => return Err("Unknown action".to_string()),
            }
            Ok(())
        });

        match result {
            Ok(()) => write_http(&mut stream, "200 OK", "application/json", br#"{"ok":true}"#),
            Err(e) => {
                let body = serde_json::to_vec(&serde_json::json!({ "error": e })).unwrap_or_default();
                write_http(&mut stream, "400 Bad Request", "application/json", &body);
            }
        }
        return;
    }

    write_http(&mut stream, "404 Not Found", "text/plain", b"Not Found");
}

fn write_http(stream: &mut TcpStream, status: &str, content_type: &str, body: &[u8]) {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

const REMOTE_WEB_HTML: &str = r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no" />
<title>FlowMix Remote</title>
<style>
  :root{--bg:#090B0E;--panel:#11151B;--card:#171C24;--border:#222A35;--text:#E6EDF3;--muted:#8B949E;--accent:#38BDF8;--green:#22C55E;--warn:#F59E0B;--danger:#EF4444}
  *{box-sizing:border-box;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Inter,sans-serif;-webkit-tap-highlight-color:transparent}
  body{margin:0;background:var(--bg);color:var(--text);padding:12px;max-width:720px;margin-inline:auto}
  .mono{font-family:ui-monospace,SFMono-Regular,Consolas,monospace;font-variant-numeric:tabular-nums}
  header{display:flex;align-items:center;justify-content:space-between;background:var(--panel);border:1px solid var(--border);border-radius:4px;padding:10px 12px;margin-bottom:10px}
  .brand{display:flex;align-items:center;gap:8px;font-weight:700;letter-spacing:.08em;font-size:13px}
  .dot{width:8px;height:8px;border-radius:50%;background:var(--green)}
  .row{display:flex;gap:8px;flex-wrap:wrap;margin-bottom:10px}
  .box{background:var(--panel);border:1px solid var(--border);border-radius:4px;padding:10px 12px;margin-bottom:10px}
  .lbl{font-size:10px;text-transform:uppercase;letter-spacing:.08em;color:var(--muted);margin-bottom:6px;display:flex;justify-content:space-between}
  .btn{background:var(--card);border:1px solid var(--border);color:var(--text);border-radius:4px;padding:8px 11px;font-size:12px;font-weight:600;cursor:pointer}
  .btn.active{border-color:var(--accent);color:var(--accent)}
  .btn.danger{border-color:var(--danger);color:var(--danger);background:rgba(239,68,68,.15)}
  select{width:100%;background:var(--bg);color:var(--text);border:1px solid var(--border);border-radius:4px;padding:8px;font-size:13px}
  input[type=range]{-webkit-appearance:none;width:100%;height:26px;background:transparent;margin:4px 0}
  input[type=range]::-webkit-slider-runnable-track{height:6px;background:#1F2630;border:1px solid var(--border);border-radius:2px}
  input[type=range]::-webkit-slider-thumb{-webkit-appearance:none;width:18px;height:24px;margin-top:-10px;border-radius:3px;background:var(--accent);border:1px solid #E6EDF3}
  .chan{background:var(--card);border:1px solid var(--border);border-radius:4px;padding:10px;margin-bottom:8px}
  .chan-top{display:flex;align-items:center;justify-content:space-between;gap:8px;margin-bottom:4px}
  .meter-track{height:5px;background:#090B0E;border:1px solid var(--border);border-radius:2px;overflow:hidden;margin-top:4px}
  .meter-fill{height:100%;width:0%;background:linear-gradient(90deg,#22C55E 0%,#EAB308 75%,#EF4444 95%);transition:width 90ms linear}
  .pill{font-size:10px;padding:2px 6px;border-radius:3px;border:1px solid var(--border);color:var(--muted)}
  .pin-overlay{position:fixed;inset:0;background:rgba(9,11,14,.94);display:none;align-items:center;justify-content:center;padding:20px;z-index:20}
  .pin-card{background:var(--panel);border:1px solid var(--border);border-radius:4px;padding:18px;width:100%;max-width:300px;text-align:center}
  .pin-input{width:100%;background:var(--bg);border:1px solid var(--accent);color:var(--text);padding:10px;border-radius:4px;font-size:18px;text-align:center;margin:12px 0}
</style>
</head>
<body>
<header>
  <div class="brand"><span class="dot" id="connDot"></span>FLOWMIX REMOTE</div>
  <div style="display:flex;gap:6px">
    <button class="btn" id="micBtn" onclick="toggleMic()">MIC</button>
    <button class="btn" onclick="act({action:'toggle_output'})">A↔B</button>
  </div>
</header>

<div class="box">
  <div class="lbl"><span>Master Output</span><span class="mono" id="masterVal">100%</span></div>
  <div style="display:flex;align-items:center;gap:10px">
    <button class="btn" id="masterMuteBtn" onclick="toggleMasterMute()">MUTE</button>
    <input type="range" id="masterSlider" min="0" max="100" value="100" oninput="onMasterInput(this.value)" />
  </div>
  <div class="meter-track"><div class="meter-fill" id="masterMeter"></div></div>
  <div style="margin-top:8px">
    <select id="outSelect" onchange="act({action:'default_output',device_id:this.value})"></select>
  </div>
</div>

<div class="box">
  <div class="lbl"><span>Scenes</span></div>
  <div class="row" id="scenesRow" style="margin-bottom:0"></div>
</div>

<div class="box">
  <div class="lbl"><span>Active Channels</span><span class="mono" id="chanCount">0</span></div>
  <div id="channelsList"></div>
</div>

<div class="pin-overlay" id="pinBox">
  <div class="pin-card">
    <div style="font-weight:700;margin-bottom:4px">FLOWMIX PIN</div>
    <div style="font-size:12px;color:var(--muted)">Enter remote control PIN from Settings</div>
    <input class="pin-input mono" id="pinField" type="password" inputmode="numeric" placeholder="••••" />
    <button class="btn active" style="width:100%" onclick="savePin()">Unlock</button>
  </div>
</div>

<script>
let state = null;
let dragLock = new Map();
let activeTouch = false;
let lastKeysSig = '';
let lastOutSig = '';
let lastSceneSig = '';
let pin = localStorage.getItem('flowmix_pin') || '';

function idSafe(s){
  let h = '';
  for(let i = 0; i < s.length; i++){ h += s.charCodeAt(i).toString(16); }
  return h;
}

function headers(){
  const h = {'Content-Type':'application/json'};
  h['X-FlowMix-Remote'] = '1';
  if(pin) h['X-FlowMix-Pin'] = pin;
  return h;
}
async function act(payload){
  const r = await fetch('/api/action',{method:'POST',headers:headers(),body:JSON.stringify(payload)});
  if(r.status === 401){ document.getElementById('pinBox').style.display='flex'; return; }
  poll();
}
function savePin(){
  pin = document.getElementById('pinField').value.trim();
  localStorage.setItem('flowmix_pin', pin);
  document.getElementById('pinBox').style.display='none';
  poll();
}
function onMasterInput(v){
  dragLock.set('__master__', Date.now());
  document.getElementById('masterVal').textContent = v + '%';
  act({action:'master_volume', volume: Number(v)/100});
}
function toggleMasterMute(){
  if(!state) return;
  act({action:'master_mute', muted: !state.master_muted});
}
function toggleMic(){
  if(!state) return;
  act({action:'mic_mute', muted: !state.mic_muted});
}
function onAppVol(key, v){
  dragLock.set(key, Date.now());
  const lbl = document.getElementById('lbl-' + idSafe(key));
  if(lbl) lbl.textContent = v + '%';
  act({action:'app_volume', app_key: key, volume: Number(v)/100});
}
function render(s){
  state = s;
  const now = Date.now();
  const micBtn = document.getElementById('micBtn');
  micBtn.textContent = s.mic_muted ? 'MIC OFF' : 'MIC LIVE';
  micBtn.className = 'btn ' + (s.mic_muted ? 'danger' : 'active');

  const mBtn = document.getElementById('masterMuteBtn');
  mBtn.textContent = s.master_muted ? 'MUTED' : 'MUTE';
  mBtn.className = 'btn ' + (s.master_muted ? 'danger' : '');
  const mMeter = document.getElementById('masterMeter');
  if(mMeter) mMeter.style.width = (s.master_muted ? 0 : Math.min(100, Math.round((s.master_peak || 0) * 100))) + '%';
  if(!activeTouch && (!dragLock.has('__master__') || now - dragLock.get('__master__') > 550)){
    const pct = Math.round(s.master_volume * 100);
    document.getElementById('masterSlider').value = pct;
    document.getElementById('masterVal').textContent = pct + '%';
  }

  const outSig = (s.default_output_id||'') + '|' + s.outputs.map(d => d.id + ':' + d.name).join(';');
  if(outSig !== lastOutSig){
    lastOutSig = outSig;
    const sel = document.getElementById('outSelect');
    sel.innerHTML = s.outputs.map(d => `<option value="${d.id}" ${d.is_default?'selected':''}>${d.name}</option>`).join('');
  }

  const sceneSig = (s.active_profile_id||'') + '|' + s.profiles.map(p => p.id + ':' + p.name).join(';');
  if(sceneSig !== lastSceneSig){
    lastSceneSig = sceneSig;
    document.getElementById('scenesRow').innerHTML = s.profiles.map(p =>
      `<button class="btn ${p.id===s.active_profile_id?'active':''}" onclick="act({action:'apply_profile',profile_id:'${p.id}'})">${p.name}</button>`
    ).join('');
  }

  document.getElementById('chanCount').textContent = s.groups.length;
  const keysSig = s.groups.map(g => g.app_key + '|' + g.is_muted + '|' + g.is_ducked + '|' + (g.dca_group||'') + '|' + g.is_locked).join(';');
  const list = document.getElementById('channelsList');
  if(!activeTouch && keysSig !== lastKeysSig){
    lastKeysSig = keysSig;
    list.innerHTML = s.groups.map(g => {
      const pct = Math.round(g.volume * 100);
      const hid = idSafe(g.app_key);
      const lockTag = g.dca_group ? `<span class="pill">L·${g.dca_group}</span>` : '';
      const duckTag = g.is_ducked ? `<span class="pill" style="color:var(--warn);border-color:var(--warn)">DUCKED</span>` : '';
      return `<div class="chan">
        <div class="chan-top">
          <div style="display:flex;align-items:center;gap:6px;min-width:0">
            <strong style="white-space:nowrap;overflow:hidden;text-overflow:ellipsis">${g.app_name}</strong>
            <span class="pill mono">${g.short_device_name}</span>${lockTag}${duckTag}
          </div>
          <div style="display:flex;align-items:center;gap:6px">
            <span class="mono" id="lbl-${hid}">${pct}%</span>
            <button class="btn ${g.is_muted?'danger':''}" style="padding:4px 9px" onclick='act({action:"app_mute",app_key:${JSON.stringify(g.app_key)},muted:${!g.is_muted}})'>M</button>
          </div>
        </div>
        <input id="rng-${hid}" type="range" min="0" max="100" value="${pct}" ${g.is_locked?'disabled':''}
          ontouchstart="activeTouch=true" ontouchend="activeTouch=false" onmousedown="activeTouch=true" onmouseup="activeTouch=false"
          oninput='onAppVol(${JSON.stringify(g.app_key)}, this.value)' />
        <div class="meter-track"><div class="meter-fill" id="mtr-${hid}" style="width:${g.is_muted?0:Math.min(100,Math.round((g.peak||0)*100))}%"></div></div>
      </div>`;
    }).join('');
  } else if(!activeTouch) {
    for(const g of s.groups){
      const hid = idSafe(g.app_key);
      const mtr = document.getElementById('mtr-' + hid);
      if(mtr) mtr.style.width = (g.is_muted ? 0 : Math.min(100, Math.round((g.peak || 0) * 100))) + '%';
      if(dragLock.has(g.app_key) && now - dragLock.get(g.app_key) <= 550) continue;
      const pct = Math.round(g.volume * 100);
      const rng = document.getElementById('rng-' + hid);
      const lbl = document.getElementById('lbl-' + hid);
      if(rng) rng.value = pct;
      if(lbl) lbl.textContent = pct + '%';
    }
  } else {
    for(const g of s.groups){
      const mtr = document.getElementById('mtr-' + idSafe(g.app_key));
      if(mtr) mtr.style.width = (g.is_muted ? 0 : Math.min(100, Math.round((g.peak || 0) * 100))) + '%';
    }
  }
}
async function poll(){
  try{
    const r = await fetch('/api/snapshot',{headers:headers()});
    if(r.status === 401){ document.getElementById('pinBox').style.display='flex'; return; }
    if(!r.ok) return;
    document.getElementById('connDot').style.background='var(--green)';
    const data = await r.json();
    render(data);
  }catch{
    document.getElementById('connDot').style.background='var(--danger)';
  }
}
poll();
setInterval(poll, 280);
</script>
</body>
</html>
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_guard_accepts_ip_and_localhost_only() {
        let mk = |h: &str| {
            let mut m = HashMap::new();
            m.insert("host".to_string(), h.to_string());
            m
        };
        assert!(is_allowed_host(&mk("192.168.1.20:7420")));
        assert!(is_allowed_host(&mk("localhost:7420")));
        assert!(is_allowed_host(&mk("[fe80::1]:7420")));
        assert!(!is_allowed_host(&mk("evil.example.com:7420")));
        assert!(!is_allowed_host(&HashMap::new()));
    }

    #[test]
    fn pin_helpers_behave() {
        assert!(constant_time_eq(b"123456", b"123456"));
        assert!(!constant_time_eq(b"123456", b"123457"));
        assert!(!constant_time_eq(b"1234", b"12345"));
        let pin = generate_pin();
        assert_eq!(pin.len(), 6);
        assert!(pin.chars().all(|c| c.is_ascii_digit()));
    }

    #[test]
    fn auth_guard_locks_out_after_repeated_failures() {
        let mut g = AuthGuard::default();
        let ip: IpAddr = "10.0.0.5".parse().unwrap();
        for _ in 0..MAX_PIN_FAILURES {
            assert!(!g.locked_out(ip));
            g.record_failure(ip);
        }
        assert!(g.locked_out(ip));
        let other: IpAddr = "10.0.0.6".parse().unwrap();
        assert!(!g.locked_out(other));
    }

    #[test]
    fn parses_http_head_and_pin_cleanly() {
        let req = b"POST /api/action HTTP/1.1\r\nHost: localhost:7420\r\nX-FlowMix-Pin: 4242\r\nContent-Length: 15\r\n\r\n{\"action\":\"ok\"}";
        let (method, path, hdrs, body_start) = parse_http_head(req).expect("parsed head");
        assert_eq!(method, "POST");
        assert_eq!(path, "/api/action");
        assert_eq!(&req[body_start..], br#"{"action":"ok"}"#);
        assert!(verify_remote_pin("4242", &hdrs));
        assert!(!verify_remote_pin("9999", &hdrs));
        assert!(verify_remote_pin("", &hdrs));
    }
}
