//! Phase 13: self-update through the API against a stand-in release server.

use std::net::SocketAddr;
use std::process::Command;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use nanopanel_core::protocol::{ManagedService, ServiceState};
use nanopanel_root_agent::testing::{temp_paths, FakeHost};
use nanopanel_web_api::config::Config;
use nanopanel_web_api::state::AppState;
use serde_json::{json, Value};
use tower::ServiceExt;

struct NoSystemd;
impl nanopanel_root_agent::SystemOps for NoSystemd {
    fn service_state(&self, _: ManagedService) -> std::pin::Pin<Box<dyn std::future::Future<Output = ServiceState> + Send + '_>> {
        Box::pin(async { ServiceState::Unknown })
    }
}

struct T {
    _dir: tempfile::TempDir,
    st: AppState,
    app: axum::Router,
    cookie: String,
    paths: nanopanel_root_agent::sites::Paths,
}

impl T {
    async fn new() -> T {
        let dir = tempfile::tempdir().unwrap();
        let paths = temp_paths(&dir.path().join("sys"), false);
        std::fs::create_dir_all(&paths.nginx_logs).unwrap();
        let mut cfg = Config::for_tests(dir.path().join("data"));
        cfg.uploads_dir = Some(paths.uploads.clone());
        cfg.listen = "127.0.0.1:8443".parse().unwrap();
        let st = AppState::new(cfg).await.unwrap();
        let host = Arc::new(FakeHost::with_paths(false, &paths));
        let me = unsafe { libc::getuid() };
        let acfg = nanopanel_root_agent::AgentConfig { socket: st.cfg.agent_socket.clone(), allowed_uids: vec![me], socket_gid: None };
        let l = nanopanel_root_agent::bind(&acfg).unwrap();
        let agent = nanopanel_root_agent::Agent::new(Arc::new(NoSystemd), host, paths.clone());
        tokio::spawn(nanopanel_root_agent::run(l, vec![me], agent));
        nanopanel_web_api::routes::setup::ensure_setup_token(&st).await.unwrap();
        let token = std::fs::read_to_string(st.cfg.setup_token_path()).unwrap();
        let app = nanopanel_web_api::router(st.clone());
        let mut t = T { _dir: dir, st, app, cookie: String::new(), paths };
        let (s, v) = t.call("POST", "/api/setup", Some(json!({"setup_token": token, "username": "admin", "password": "a very long password"}))).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        t
    }

    async fn call(&mut self, m: &str, p: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut b = Request::builder().method(m).uri(p).header("x-nanopanel", "1").header("content-type", "application/json");
        if !self.cookie.is_empty() {
            b = b.header("cookie", format!("np_session={}", self.cookie));
        }
        let mut r = b.body(body.map(|v| Body::from(v.to_string())).unwrap_or(Body::empty())).unwrap();
        r.extensions_mut().insert(ConnectInfo("10.0.0.9:1".parse::<SocketAddr>().unwrap()));
        let res = self.app.clone().oneshot(r).await.unwrap();
        let s = res.status();
        if let Some(c) = res.headers().get("set-cookie") {
            self.cookie = c.to_str().unwrap().split(';').next().unwrap().trim_start_matches("np_session=").to_string();
        }
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (s, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

}


fn release(dir: &std::path::Path, version: &str) -> Vec<u8> {
    let src = dir.join("rel");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("nanopanel"), b"\x7fELF new panel").unwrap();
    std::fs::write(src.join("nanopanel-agent"), b"\x7fELF new agent").unwrap();
    std::fs::write(src.join("VERSION"), format!("{version}\n")).unwrap();
    let out = dir.join("rel.tar.gz");
    assert!(Command::new("tar").arg("-czf").arg(&out).arg("-C").arg(&src).args(["nanopanel", "nanopanel-agent", "VERSION"]).status().unwrap().success());
    std::fs::read(out).unwrap()
}

/// Serves /latest.json and /np.tar.gz; `tamper` serves other bytes.
async fn release_server(manifest: Value, archive: Vec<u8>) -> String {
    use axum::routing::get;
    let archive = std::sync::Arc::new(archive);
    let app = axum::Router::new()
        .route("/latest.json", get(move || { let m = manifest.clone(); async move { axum::Json(m) } }))
        .route("/np.tar.gz", get(move || { let a = archive.clone(); async move { (*a).clone() } }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("http://{addr}")
}

fn sha(b: &[u8]) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(b))
}

#[tokio::test(flavor = "multi_thread")]
async fn update_flow() {
    let mut t = T::new().await;
    let _ = &t.st;
    std::fs::create_dir_all(&t.paths.bin_dir).unwrap();
    std::fs::write(t.paths.bin_dir.join("nanopanel"), b"\x7fELF old").unwrap();
    std::fs::write(t.paths.bin_dir.join("nanopanel-agent"), b"\x7fELF old").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let good = release(dir.path(), "9.9.9");

    let (s, v) = t.call("GET", "/api/update", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["current"], env!("CARGO_PKG_VERSION"));
    // official GitHub releases unless another address is set
    assert_eq!(v["source"], "https://github.com/realmjunaid/NanoPanel/releases/latest/download/latest.json");
    let (s, _) = t.call("PUT", "/api/update/source", Some(json!({"url": "http://example.com/latest.json"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "plain http is refused");

    // a tampered archive: checksum in the manifest does not match
    let bad = release_server(json!({"version": "9.9.9", "url": "np.tar.gz", "sha256": sha(b"something else")}), good.clone()).await;
    let (s, _) = t.call("PUT", "/api/update/source", Some(json!({"url": format!("{bad}/latest.json")}))).await;
    assert_eq!(s, StatusCode::OK);
    let (s, v) = t.call("POST", "/api/update/check", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["available"]["version"], "9.9.9");
    let (s, _) = t.call("POST", "/api/update/apply", Some(json!({"password": "wrong password"}))).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, v) = t.call("POST", "/api/update/apply", Some(json!({"password": "a very long password"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    assert!(v["message"].as_str().unwrap().contains("checksum mismatch"), "{v}");
    assert_eq!(std::fs::read(t.paths.bin_dir.join("nanopanel")).unwrap(), b"\x7fELF old");

    // the real one
    let srv = release_server(json!({"version": "9.9.9", "url": "np.tar.gz", "sha256": sha(&good), "notes": "Faster."}), good.clone()).await;
    t.call("PUT", "/api/update/source", Some(json!({"url": format!("{srv}/latest.json")}))).await;
    let (s, v) = t.call("POST", "/api/update/apply", Some(json!({"password": "a very long password"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["message"].as_str().unwrap().contains("Installed 9.9.9"), "{v}");
    assert_eq!(std::fs::read(t.paths.bin_dir.join("nanopanel")).unwrap(), b"\x7fELF new panel");
    let (_, v) = t.call("GET", "/api/update", None).await;
    assert_eq!(v["agent"]["pending"]["to"], "9.9.9");
    assert_eq!(v["agent"]["previous"], env!("CARGO_PKG_VERSION"));
    // a panel backup was made first
    let (_, v) = t.call("GET", "/api/backups/panel", None).await;
    assert!(v["local"].as_array().is_some_and(|a| !a.is_empty()), "{v}");

    let (s, v) = t.call("POST", "/api/update/rollback", Some(json!({"password": "a very long password"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(std::fs::read(t.paths.bin_dir.join("nanopanel")).unwrap(), b"\x7fELF old");

    let (_, v) = t.call("GET", "/api/audit", None).await;
    let text = v.to_string();
    for a in ["update.source", "update.apply", "update.rollback"] {
        assert!(text.contains(a), "missing {a}");
    }
}
