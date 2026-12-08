use std::sync::Arc;

use nanopanel_core::protocol::{read_frame, write_frame, AgentCommand, AgentResponse, ManagedService, ServiceState};
use nanopanel_root_agent::host::RealHost;
use nanopanel_root_agent::sites::Paths;
use nanopanel_root_agent::{bind, parse_systemctl_show, run, Agent, AgentConfig, SystemOps};
use tokio::io::AsyncWriteExt;
use tokio::net::UnixStream;

struct Fake;
impl SystemOps for Fake {
    fn service_state(&self, s: ManagedService)
        -> std::pin::Pin<Box<dyn std::future::Future<Output = ServiceState> + Send + '_>> {
        Box::pin(async move {
            if s == ManagedService::Nginx { ServiceState::Active } else { ServiceState::NotInstalled }
        })
    }
}

fn me() -> u32 { unsafe { libc::getuid() } }

async fn start(allowed: Vec<u32>) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("agent.sock");
    let cfg = AgentConfig { socket: sock.clone(), allowed_uids: allowed.clone(), socket_gid: None };
    let l = bind(&cfg).unwrap();
    let paths = Paths { nginx_conf_dir: dir.path().join("n"), ols_root: dir.path().join("o"), home_root: dir.path().join("h"), backups: dir.path().join("b"), state: dir.path().join("s") };
    tokio::spawn(run(l, allowed, Agent::new(Arc::new(Fake), Arc::new(RealHost), paths)));
    (dir, sock)
}

async fn send(sock: &std::path::Path, cmd: &AgentCommand) -> std::io::Result<AgentResponse> {
    let mut s = UnixStream::connect(sock).await?;
    write_frame(&mut s, cmd).await.map_err(std::io::Error::other)?;
    read_frame(&mut s).await.map_err(std::io::Error::other)
}

#[tokio::test]
async fn ping_and_service_status() {
    let (_d, sock) = start(vec![me()]).await;
    assert!(matches!(send(&sock, &AgentCommand::Ping).await.unwrap(), AgentResponse::Pong { .. }));
    let r = send(&sock, &AgentCommand::ServiceStatus { service: ManagedService::Nginx }).await.unwrap();
    assert_eq!(r, AgentResponse::ServiceStatus { service: ManagedService::Nginx, state: ServiceState::Active });
}

#[tokio::test]
async fn socket_permissions_are_0660() {
    use std::os::unix::fs::PermissionsExt;
    let (_d, sock) = start(vec![me()]).await;
    let mode = std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o660);
}

#[tokio::test]
async fn unauthorized_uid_is_dropped() {
    if me() == 0 {
        // root is always allowed, so this case cannot be tested as root
        eprintln!("skipped: running as root");
        return;
    }
    let (_d, sock) = start(vec![me() + 12345]).await;
    assert!(send(&sock, &AgentCommand::Ping).await.is_err());
}

#[tokio::test]
async fn malicious_payloads_get_error_not_execution() {
    let (_d, sock) = start(vec![me()]).await;
    for payload in [
        br#"{"cmd":"exec","line":"touch /tmp/pwned"}"#.to_vec(),
        br#"{"cmd":"service_status","service":"nginx; reboot"}"#.to_vec(),
        b"not json at all".to_vec(),
    ] {
        let mut s = UnixStream::connect(&sock).await.unwrap();
        s.write_all(&(payload.len() as u32).to_be_bytes()).await.unwrap();
        s.write_all(&payload).await.unwrap();
        let r: AgentResponse = read_frame(&mut s).await.unwrap();
        assert!(matches!(r, AgentResponse::Error { .. }), "{r:?}");
    }
    // oversized frame
    let mut s = UnixStream::connect(&sock).await.unwrap();
    s.write_all(&(10u32 * 1024 * 1024).to_be_bytes()).await.unwrap();
    let r: AgentResponse = read_frame(&mut s).await.unwrap();
    assert!(matches!(r, AgentResponse::Error { .. }));
}

#[test]
fn parses_systemctl_output() {
    assert_eq!(parse_systemctl_show("loaded\nactive\n"), ServiceState::Active);
    assert_eq!(parse_systemctl_show("loaded\nfailed\n"), ServiceState::Failed);
    assert_eq!(parse_systemctl_show("not-found\ninactive\n"), ServiceState::NotInstalled);
    assert_eq!(parse_systemctl_show(""), ServiceState::Unknown);
}
