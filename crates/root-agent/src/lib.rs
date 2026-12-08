//! NanoPanel root agent: a small privileged daemon. It listens on a Unix
//! socket, accepts only connections from allowed UIDs (checked with
//! SO_PEERCRED), and runs only the typed commands in
//! `nanopanel_core::protocol::AgentCommand`. Commands are spawned with
//! separate arguments, never through a shell.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use nanopanel_core::protocol::{
    read_frame, write_frame, AgentCommand, AgentResponse, ManagedService, ServiceState,
};
use tokio::net::{UnixListener, UnixStream};
use tokio::process::Command;

/// Runs system commands. A trait so tests can replace systemctl.
pub trait SystemOps: Send + Sync + 'static {
    fn service_state(&self, service: ManagedService)
        -> std::pin::Pin<Box<dyn std::future::Future<Output = ServiceState> + Send + '_>>;
}

/// The real implementation, backed by `systemctl`.
pub struct Systemd;

impl SystemOps for Systemd {
    fn service_state(&self, service: ManagedService)
        -> std::pin::Pin<Box<dyn std::future::Future<Output = ServiceState> + Send + '_>> {
        Box::pin(async move {
            let out = Command::new("systemctl")
                .arg("show")
                .arg("--property=LoadState,ActiveState")
                .arg("--value")
                .arg(service.unit())
                .env_clear()
                .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
                .output();
            let out = match tokio::time::timeout(Duration::from_secs(5), out).await {
                Ok(Ok(o)) => o,
                _ => return ServiceState::Unknown,
            };
            parse_systemctl_show(&String::from_utf8_lossy(&out.stdout))
        })
    }
}

/// `systemctl show --value` prints LoadState then ActiveState, one per line.
pub fn parse_systemctl_show(out: &str) -> ServiceState {
    let mut lines = out.lines().map(str::trim);
    let load = lines.next().unwrap_or("");
    let active = lines.next().unwrap_or("");
    if load == "not-found" {
        return ServiceState::NotInstalled;
    }
    match active {
        "active" | "reloading" => ServiceState::Active,
        "inactive" | "deactivating" => ServiceState::Inactive,
        "failed" => ServiceState::Failed,
        "activating" => ServiceState::Activating,
        _ => ServiceState::Unknown,
    }
}

pub struct AgentConfig {
    pub socket: PathBuf,
    /// UIDs allowed to connect. Root (0) is always allowed.
    pub allowed_uids: Vec<u32>,
    /// Group that owns the socket (the panel's service group), if any.
    pub socket_gid: Option<u32>,
}

pub async fn handle(cmd: AgentCommand, ops: &dyn SystemOps) -> AgentResponse {
    match cmd {
        AgentCommand::Ping => AgentResponse::Pong { version: env!("CARGO_PKG_VERSION").to_string() },
        AgentCommand::ServiceStatus { service } => AgentResponse::ServiceStatus {
            service,
            state: ops.service_state(service).await,
        },
    }
}

async fn serve_conn(mut stream: UnixStream, ops: Arc<dyn SystemOps>) {
    // One request per connection, with a short deadline.
    let req = tokio::time::timeout(Duration::from_secs(10), read_frame::<_, AgentCommand>(&mut stream)).await;
    let resp = match req {
        Ok(Ok(cmd)) => {
            tracing::info!(?cmd, "agent command");
            handle(cmd, ops.as_ref()).await
        }
        Ok(Err(e)) => AgentResponse::Error { message: format!("bad request: {e}") },
        Err(_) => AgentResponse::Error { message: "timeout".into() },
    };
    let _ = write_frame(&mut stream, &resp).await;
}

pub fn bind(cfg: &AgentConfig) -> anyhow::Result<UnixListener> {
    if let Some(dir) = cfg.socket.parent() {
        std::fs::create_dir_all(dir)?;
    }
    remove_stale(&cfg.socket)?;
    let listener = UnixListener::bind(&cfg.socket)?;
    std::fs::set_permissions(&cfg.socket, std::fs::Permissions::from_mode(0o660))?;
    if let Some(gid) = cfg.socket_gid {
        chown(&cfg.socket, 0, gid)?;
        // the panel group must be able to traverse the socket directory
        if let Some(dir) = cfg.socket.parent() {
            chown(dir, 0, gid)?;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o750))?;
        }
    }
    Ok(listener)
}

pub async fn run(listener: UnixListener, allowed_uids: Vec<u32>, ops: Arc<dyn SystemOps>) -> anyhow::Result<()> {
    loop {
        let (stream, _) = listener.accept().await?;
        let uid = match stream.peer_cred() {
            Ok(c) => c.uid(),
            Err(_) => continue,
        };
        if uid != 0 && !allowed_uids.contains(&uid) {
            tracing::warn!(uid, "rejected connection from unauthorized uid");
            drop(stream);
            continue;
        }
        let ops = ops.clone();
        tokio::spawn(serve_conn(stream, ops));
    }
}

fn remove_stale(p: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.file_type().is_symlink() || !m.is_dir() => std::fs::remove_file(p),
        Ok(_) => Err(std::io::Error::other("socket path is a directory")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn chown(p: &Path, uid: u32, gid: u32) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(std::io::Error::other)?;
    // SAFETY: c is a valid NUL-terminated path.
    let rc = unsafe { libc::chown(c.as_ptr(), uid, gid) };
    if rc == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// Look up a user's uid/gid by name via getpwnam.
pub fn lookup_user(name: &str) -> Option<(u32, u32)> {
    let c = std::ffi::CString::new(name).ok()?;
    // SAFETY: getpwnam returns a pointer to static storage or null.
    let pw = unsafe { libc::getpwnam(c.as_ptr()) };
    if pw.is_null() {
        return None;
    }
    // SAFETY: pw is non-null.
    unsafe { Some(((*pw).pw_uid, (*pw).pw_gid)) }
}
