//! Same user/session, local Windows named pipe. No network or app bootstrap.
use super::{validate, Failure, Reply, Request, Result, MAX_REQUEST, MAX_RESPONSE};
use std::{
    future::Future, io, mem::size_of, os::windows::io::AsRawHandle, ptr::null_mut, time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions},
    time::{sleep, timeout, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, LocalFree, HANDLE},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        },
        GetTokenInformation, TokenElevation, TokenSessionId, TokenUser, SECURITY_ATTRIBUTES,
        TOKEN_QUERY, TOKEN_USER,
    },
    Storage::FileSystem::SECURITY_IDENTIFICATION,
    System::{
        Pipes::{GetNamedPipeClientProcessId, GetNamedPipeServerProcessId},
        Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
};
const IO: Duration = Duration::from_secs(2);
const WAIT: Duration = Duration::from_secs(12);
fn err(code: &str, message: &str) -> Failure {
    Failure::new(code, message)
}
fn identity_error() -> Failure {
    err(
        "permission_denied",
        "Could not verify local Windows user and session",
    )
}
struct Owned(HANDLE);
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
struct Local(*mut std::ffi::c_void);
impl Drop for Local {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Identity {
    sid: String,
    session: u32,
}
fn identity(process: HANDLE) -> Result<Identity> {
    // Buffer is pointer-aligned. Windows owns the SID inside it; copy its string before dropping.
    unsafe {
        let mut h = null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut h) == 0 {
            return Err(identity_error());
        }
        let tok = Owned(h);
        let mut len = 0;
        GetTokenInformation(tok.0, TokenUser, null_mut(), 0, &mut len);
        if !(size_of::<TOKEN_USER>() as u32..=65536).contains(&len) {
            return Err(identity_error());
        }
        let mut mem = vec![0usize; (len as usize).div_ceil(size_of::<usize>())];
        let mut got = 0;
        if GetTokenInformation(tok.0, TokenUser, mem.as_mut_ptr().cast(), len, &mut got) == 0 {
            return Err(identity_error());
        }
        let sid = (*(mem.as_ptr() as *const TOKEN_USER)).User.Sid;
        let mut wide = null_mut();
        if ConvertSidToStringSidW(sid, &mut wide) == 0 {
            return Err(identity_error());
        }
        let _owned = Local(wide.cast());
        let mut n = 0;
        while *wide.add(n) != 0 {
            n += 1;
        }
        let sid = String::from_utf16(std::slice::from_raw_parts(wide, n))
            .map_err(|_| identity_error())?;
        let mut session = 0u32;
        let mut elevation = 0u32;
        for (class, out) in [
            (TokenSessionId, &mut session),
            (TokenElevation, &mut elevation),
        ] {
            if GetTokenInformation(tok.0, class, (out as *mut u32).cast(), 4, &mut got) == 0
                || got != 4
            {
                return Err(identity_error());
            }
        }
        // Never allow an elevated broker or an elevated peer to proxy through this channel.
        if elevation != 0 {
            return Err(err(
                "permission_denied",
                "Local controls require ordinary, non-elevated processes",
            ));
        }
        Ok(Identity { sid, session })
    }
}
fn own() -> Result<Identity> {
    identity(unsafe { GetCurrentProcess() })
}
fn path(id: &Identity) -> String {
    format!(r"\\.\pipe\FlowMix.Ctl.v1.{}.{}", id.sid, id.session)
}
fn peer(h: HANDLE, server: bool, me: &Identity) -> Result<()> {
    unsafe {
        let mut pid = 0;
        let ok = if server {
            GetNamedPipeClientProcessId(h, &mut pid)
        } else {
            GetNamedPipeServerProcessId(h, &mut pid)
        };
        if ok == 0 || pid == 0 {
            return Err(identity_error());
        }
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return Err(identity_error());
        }
        let p = Owned(handle);
        if identity(p.0)? != *me {
            return Err(identity_error());
        }
        Ok(())
    }
}
fn bind(addr: &str, me: &Identity) -> Result<NamedPipeServer> {
    // No inherited ACEs and only the user SID; pipe namespace squatting fails closed
    // at bind. On both ends the kernel-reported peer PID is verified separately.
    let s: Vec<u16> = format!("D:P(A;;GA;;;{})", me.sid)
        .encode_utf16()
        .chain(Some(0))
        .collect();
    unsafe {
        let mut descriptor = null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            s.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        ) == 0
        {
            return Err(identity_error());
        }
        let _owner = Local(descriptor);
        let mut attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        ServerOptions::new()
            .first_pipe_instance(true)
            .max_instances(1)
            .reject_remote_clients(true)
            .in_buffer_size(8192)
            .out_buffer_size(8192)
            .create_with_security_attributes_raw(
                addr,
                (&mut attrs as *mut SECURITY_ATTRIBUTES).cast(),
            )
            .map_err(|_| err("unavailable", "Local control endpoint was not available"))
    }
}
async fn read_frame<S: AsyncRead + Unpin>(s: &mut S, limit: usize) -> io::Result<Vec<u8>> {
    let n = s.read_u32_le().await? as usize;
    if n == 0 || n > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Frame outside defined size",
        ));
    }
    let mut b = vec![0; n];
    s.read_exact(&mut b).await?;
    Ok(b)
}
async fn write_frame<S: AsyncWrite + Unpin>(s: &mut S, b: &[u8]) -> io::Result<()> {
    s.write_u32_le(b.len() as u32).await?;
    s.write_all(b).await?;
    s.flush().await
}
/// Only called by the existing GUI process. Accepts one request per connection.
/// Dispatch is not cancelled on I/O timeout: no hidden retry after a mutation.
pub async fn serve<F, Fut>(dispatch: F) -> Result<()>
where
    F: Fn(Request) -> Fut,
    Fut: Future<Output = Result<serde_json::Value>>,
{
    let me = own()?;
    let endpoint = path(&me);
    let mut server = bind(&endpoint, &me)?;
    loop {
        server
            .connect()
            .await
            .map_err(|_| err("unavailable", "Control pipe closed"))?;
        serve_one(&mut server, &me, &dispatch).await;
        server
            .disconnect()
            .map_err(|_| err("unavailable", "Control pipe disconnected"))?;
    }
}
async fn serve_one<F, Fut>(s: &mut NamedPipeServer, me: &Identity, dispatch: &F)
where
    F: Fn(Request) -> Fut,
    Fut: Future<Output = Result<serde_json::Value>>,
{
    if peer(s.as_raw_handle(), true, me).is_err() {
        return;
    }
    let req = match timeout(IO, read_frame(s, MAX_REQUEST)).await {
        Ok(Ok(bytes)) => serde_json::from_slice::<Request>(&bytes)
            .map_err(|_| err("invalid_request", "Malformed control request")),
        _ => return,
    };
    let reply = match req.and_then(|r| validate(&r).map(|_| r)) {
        Ok(r) => Reply::from_result(dispatch(r).await),
        Err(e) => Reply::from_result(Err(e)),
    };
    let Ok(mut b) = serde_json::to_vec(&reply) else {
        return;
    };
    if b.len() > MAX_RESPONSE {
        b = serde_json::to_vec(&Reply::from_result(Err(err(
            "too_large",
            "Result exceeds response limit",
        ))))
        .unwrap()
    }
    if matches!(timeout(IO, write_frame(s, &b)).await, Ok(Ok(()))) {
        // DisconnectNamedPipe discards unread bytes: receipt guarantees the client got the reply.
        let _ = timeout(IO, s.read_u8()).await;
    }
}
pub async fn client(req: Request) -> Result<Reply> {
    let me = own()?;
    let p = path(&me);
    client_at(req, &p, &me).await
}
async fn client_at(req: Request, p: &str, me: &Identity) -> Result<Reply> {
    validate(&req)?;
    let end = Instant::now() + Duration::from_millis(550);
    let mut s = loop {
        match ClientOptions::new()
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(p)
        {
            Ok(s) => break s,
            Err(e) => match e.raw_os_error() {
                Some(2 | 3) => {
                    return Err(err(
                        "offline",
                        "FlowMix is not running or its local control is disabled",
                    ))
                }
                Some(231) if Instant::now() < end => sleep(Duration::from_millis(25)).await,
                Some(231) => return Err(err("busy", "Local control is busy; no request was sent")),
                Some(5) => return Err(identity_error()),
                _ => return Err(err("unavailable", "Local control could not be opened")),
            },
        }
    };
    peer(s.as_raw_handle(), false, me)?;
    let b =
        serde_json::to_vec(&req).map_err(|_| err("invalid_request", "Request encoding failed"))?;
    if b.len() > MAX_REQUEST {
        return Err(err("invalid_request", "Request too large"));
    }
    let uncertain = || {
        if req.command.mutates() {
            err(
                "outcome_unknown",
                "Delivery was interrupted; read current state before retrying",
            )
        } else {
            err("timeout", "No verified local reply")
        }
    };
    match timeout(IO, write_frame(&mut s, &b)).await {
        Ok(Ok(())) => {}
        _ => return Err(uncertain()),
    }
    let b = timeout(WAIT, read_frame(&mut s, MAX_RESPONSE))
        .await
        .map_err(|_| uncertain())?
        .map_err(|_| uncertain())?;
    let result: Reply = serde_json::from_slice(&b).map_err(|_| uncertain())?;
    if !result.valid() {
        return Err(uncertain());
    }
    let _ = timeout(IO, s.write_u8(1)).await;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{applied, Command};
    // Test the actual process token independently. The privileged CI path must
    // prove rejection; the real roundtrip below must still run as a normal user.
    fn process_is_elevated() -> bool {
        unsafe {
            let mut handle = null_mut();
            assert_ne!(
                OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut handle),
                0
            );
            let token = Owned(handle);
            let mut value = 0u32;
            let mut got = 0u32;
            assert_ne!(
                GetTokenInformation(
                    token.0,
                    TokenElevation,
                    (&mut value as *mut u32).cast(),
                    4,
                    &mut got
                ),
                0
            );
            assert_eq!(got, 4);
            value != 0
        }
    }

    #[test]
    fn local_control_identity_respects_actual_elevation() {
        let elevated = process_is_elevated();
        if !elevated {
            assert!(
                own().is_ok(),
                "non-elevated token must have verified identity"
            );
            println!("FlowMix CLI identity test: ordinary identity verified");
            return;
        }

        let denied = own().expect_err("elevated token must be refused");
        assert_eq!(denied.code, "permission_denied");
        assert_eq!(
            denied.message,
            "Local controls require ordinary, non-elevated processes"
        );
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let request = Request {
                v: 1,
                command: Command::AppsList {},
            };
            let client_denied = client(request)
                .await
                .expect_err("elevated client must be refused");
            assert_eq!(client_denied, denied);
            let server_denied = serve(|_| async { panic!("elevated server must not dispatch") })
                .await
                .expect_err("elevated server must be refused before binding");
            assert_eq!(server_denied, denied);
        });
        println!("FlowMix CLI identity test: elevated client and server rejected");
    }

    #[test]
    fn local_native_roundtrip_with_fake_dispatch_only() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        tokio::task::LocalSet::new().block_on(&rt, async {
            let me = own().expect("requires ordinary Windows user");
            let p = format!("{}.test.{}", path(&me), std::process::id());
            let mut s = bind(&p, &me).unwrap();
            assert!(bind(&p, &me).is_err());
            let server_id = me.clone();
            let h = tokio::task::spawn_local(async move {
                s.connect().await.unwrap();
                serve_one(&mut s, &server_id, &|r| async move {
                    assert!(matches!(r.command, Command::AppVolume { percent: 37, .. }));
                    Ok(applied())
                })
                .await;
                s.disconnect().unwrap();
            });
            let req = Request {
                v: 1,
                command: Command::AppVolume {
                    app_key: "fixture-only".into(),
                    percent: 37,
                },
            };
            let out = client_at(req, &p, &me).await.unwrap();
            assert!(out.ok);
            h.await.unwrap();
        })
    }
    #[test]
    fn framing_rejects_bad_lengths() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            for n in [0u32, 8193, u32::MAX] {
                let b = n.to_le_bytes();
                assert!(read_frame(&mut &b[..], 8192).await.is_err())
            }
        })
    }
}
