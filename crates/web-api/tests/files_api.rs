//! Phase 7 API tests: file manager, cron jobs and logs.

use std::net::SocketAddr;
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
    app: axum::Router,
    cookie: String,
    _paths: nanopanel_root_agent::sites::Paths,
}

impl T {
    async fn new() -> T {
        T::new_with(|_| {}).await
    }

    async fn new_with(f: impl FnOnce(&mut Config)) -> T {
        let dir = tempfile::tempdir().unwrap();
        let paths = temp_paths(&dir.path().join("sys"), false);
        let mut cfg = Config::for_tests(dir.path().join("data"));
        cfg.uploads_dir = Some(paths.uploads.clone());
        f(&mut cfg);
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
        let mut t = T { _dir: dir, app, cookie: String::new(), _paths: paths };
        let (s, _, h) = t.req("POST", "/api/setup", Body::from(json!({"setup_token": token, "username": "admin", "password": "a very long password"}).to_string()), "application/json").await;
        assert_eq!(s, StatusCode::OK);
        t.cookie = h.unwrap();
        t
    }

    async fn req(&self, m: &str, p: &str, body: Body, ct: &str) -> (StatusCode, Value, Option<String>) {
        let mut b = Request::builder().method(m).uri(p).header("x-nanopanel", "1").header("content-type", ct);
        if !self.cookie.is_empty() {
            b = b.header("cookie", format!("np_session={}", self.cookie));
        }
        let mut r = b.body(body).unwrap();
        r.extensions_mut().insert(ConnectInfo("10.0.0.9:1".parse::<SocketAddr>().unwrap()));
        let res = self.app.clone().oneshot(r).await.unwrap();
        let s = res.status();
        let ck = res.headers().get("set-cookie").map(|v| v.to_str().unwrap().split(';').next().unwrap().trim_start_matches("np_session=").to_string());
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (s, serde_json::from_slice(&bytes).unwrap_or(Value::Null), ck)
    }
    async fn call(&self, m: &str, p: &str, body: Option<Value>) -> (StatusCode, Value) {
        let b = body.map(|v| Body::from(v.to_string())).unwrap_or(Body::empty());
        let (s, v, _) = self.req(m, p, b, "application/json").await;
        (s, v)
    }
}


async fn raw(t: &T, m: &str, p: &str, body: Body) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let mut r = Request::builder().method(m).uri(p).header("x-nanopanel", "1").header("cookie", format!("np_session={}", t.cookie)).body(body).unwrap();
    r.extensions_mut().insert(ConnectInfo("10.0.0.9:1".parse::<SocketAddr>().unwrap()));
    let res = t.app.clone().oneshot(r).await.unwrap();
    let s = res.status();
    let h = res.headers().clone();
    (s, h, res.into_body().collect().await.unwrap().to_bytes().to_vec())
}

#[tokio::test(flavor = "multi_thread")]
async fn files_cron_and_logs_through_the_api() {
    let t = T::new().await;
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "filez", "kind": "static", "domain": "filez.example.com", "www_redirect": false}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");

    // upload, list, read, rename, download, delete
    let (s, v, _) = t.req("POST", "/api/sites/filez/files/upload?path=public/index.html", Body::from("<h1>hi</h1>"), "application/octet-stream").await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v) = t.call("GET", "/api/sites/filez/files?path=public", None).await;
    assert!(v.as_array().unwrap().iter().any(|e| e["name"] == "index.html"), "{v}");
    let (_, v) = t.call("GET", "/api/sites/filez/files/read?path=public/index.html", None).await;
    assert_eq!(v["text"], "<h1>hi</h1>");
    let (s, _) = t.call("POST", "/api/sites/filez/files/op", Some(json!({"op": "mkdir", "path": "public/img"}))).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = t.call("POST", "/api/sites/filez/files/op", Some(json!({"op": "rename", "from": "public/index.html", "to": "public/home.html"}))).await;
    assert_eq!(s, StatusCode::OK);
    let (s, h, body) = raw(&t, "GET", "/api/sites/filez/files/download?path=public/home.html", Body::empty()).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body, b"<h1>hi</h1>");
    assert!(h["content-disposition"].to_str().unwrap().contains("home.html"));
    assert_eq!(h["x-content-type-options"], "nosniff");
    // read-only ops are not accepted on the op route; traversal is refused
    let (s, _) = t.call("POST", "/api/sites/filez/files/op", Some(json!({"op": "list", "path": ""}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = t.call("GET", "/api/sites/filez/files/read?path=../../etc/passwd", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _, _) = t.req("POST", "/api/sites/filez/files/upload?path=/etc/cron.d/x", Body::from("x"), "application/octet-stream").await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = t.call("POST", "/api/sites/filez/files/op", Some(json!({"op": "delete", "paths": ["public/home.html", "public/img"]}))).await;
    assert_eq!(s, StatusCode::OK);

    // cron
    let (s, v) = t.call("POST", "/api/sites/filez/cron", Some(json!({"schedule": "61 * * * *", "command": "echo hi"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    let (s, v) = t.call("POST", "/api/sites/filez/cron", Some(json!({"schedule": "*/10 * * * *", "command": "echo hi | sh"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    let (s, v) = t.call("POST", "/api/sites/filez/cron", Some(json!({"schedule": "*/10 * * * *", "command": "echo cron-says-hi"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["id"], 1);
    assert!(t._paths.systemd_dir.join("np-filez-cron-1.timer").exists());
    let (_, v) = t.call("GET", "/api/sites/filez/cron", None).await;
    assert_eq!(v[0]["schedule"], "*/10 * * * *");
    assert_eq!(v[0]["enabled"], true);
    let (s, _) = t.call("PUT", "/api/sites/filez/cron/1", Some(json!({"schedule": "@daily", "command": "echo cron-says-hi", "enabled": false}))).await;
    assert_eq!(s, StatusCode::OK);
    let tmr = std::fs::read_to_string(t._paths.systemd_dir.join("np-filez-cron-1.timer")).unwrap();
    assert!(tmr.contains("OnCalendar=*-*-* 00:00:00"), "{tmr}");
    let (s, _) = t.call("POST", "/api/sites/filez/cron/1/run", None).await;
    assert_eq!(s, StatusCode::OK);
    let start = std::time::Instant::now();
    loop {
        let (_, v) = t.call("GET", "/api/sites/filez/log?source=cron&id=1", None).await;
        if v["text"].as_str().unwrap_or("").contains("cron-says-hi") {
            break;
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(10), "{v}");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    // limits changes re-render the timers
    let (s, v) = t.call("PUT", "/api/sites/filez/limits", Some(json!({"preset": "tiny", "memory_mb": 256, "cpu_percent": 25, "tasks": 64, "nofile": 4096, "io_weight": 50, "disk_mb": 0, "build_memory_mb": 512, "build_cpu_percent": 50, "build_timeout_secs": 600}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let svc = std::fs::read_to_string(t._paths.systemd_dir.join("np-filez-cron-1.service")).unwrap();
    assert!(svc.contains("MemoryMax=256M"), "{svc}");
    let (s, _) = t.call("DELETE", "/api/sites/filez/cron/1", None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(!t._paths.systemd_dir.join("np-filez-cron-1.timer").exists());
    let (s, _) = t.call("DELETE", "/api/sites/filez/cron/1", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // logs
    std::fs::create_dir_all(&t._paths.nginx_logs).unwrap();
    std::fs::write(t._paths.nginx_logs.join("np-filez.access.log"), "a GET / 200\nb GET /missing 404\n").unwrap();
    let (_, v) = t.call("GET", "/api/sites/filez/log?source=nginx_access&filter=404", None).await;
    assert_eq!(v["text"], "b GET /missing 404");
    let (s, h, body) = raw(&t, "GET", "/api/sites/filez/log/download?source=nginx_access", Body::empty()).await;
    assert_eq!(s, StatusCode::OK);
    assert!(h["content-disposition"].to_str().unwrap().contains("filez-nginx-access.log"));
    assert_eq!(body, b"a GET / 200\nb GET /missing 404\n");
    let (s, _) = t.call("GET", "/api/sites/filez/log?source=etc_passwd", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = t.call("GET", "/api/sites/filez/log?source=app", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}
