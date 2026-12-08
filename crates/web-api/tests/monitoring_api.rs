//! Phase 9: monitoring samples, history ranges, hourly rollup, overview.

use std::io::Write;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use nanopanel_core::protocol::{ManagedService, ServiceState};
use nanopanel_root_agent::testing::{temp_paths, FakeHost};
use nanopanel_web_api::config::Config;
use nanopanel_web_api::monitoring;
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

    fn hit(&self, status: u16, bytes: u64, n: usize) {
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(self.paths.nginx_logs.join("np-mon.access.log")).unwrap();
        for _ in 0..n {
            writeln!(f, "10.0.0.1 - - [08/Dec/2026:10:00:00 +0000] \"GET / HTTP/1.1\" {status} {bytes} \"-\" \"t\"").unwrap();
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn samples_ranges_and_rollup() {
    let mut t = T::new().await;
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "mon", "kind": "static", "domain": "mon.example.com"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");

    // first tick only remembers counters
    t.hit(200, 999, 3);
    monitoring::tick(&t.st).await;
    let (_, v) = t.call("GET", "/api/monitoring/server?range=1h", None).await;
    assert_eq!(v["ts"].as_array().unwrap().len(), 0, "{v}");

    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    t.hit(200, 100, 4);
    t.hit(502, 10, 2);
    monitoring::tick(&t.st).await;

    let (s, v) = t.call("GET", "/api/monitoring/server?range=1h", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["step"], 30);
    assert_eq!(v["ts"].as_array().unwrap().len(), 1, "{v}");
    assert!(v["mem"][0].as_f64().unwrap() > 0.0);
    assert!(v["disk"][0].as_f64().unwrap() > 0.0);

    let (s, v) = t.call("GET", "/api/sites/mon/metrics?range=1h", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    // 6 requests in one 30 s bucket = 12 per minute; 420 bytes / 30 s = 14 B/s
    assert_eq!(v["requests"][0], 12.0, "{v}");
    assert_eq!(v["errors"][0], 4.0, "{v}");
    assert_eq!(v["bandwidth"][0], 14.0, "{v}");
    assert_eq!(v["up"][0], Value::Null, "static sites have no app state");

    let (s, v) = t.call("GET", "/api/monitoring/sites", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let m = &v["sites"][0];
    assert_eq!((m["name"].as_str(), m["requests_24h"].as_i64(), m["errors_24h"].as_i64(), m["bytes_24h"].as_i64()), (Some("mon"), Some(6), Some(2), Some(420)), "{v}");
    assert!(m["latest"]["disk_bytes"].as_u64().is_some(), "{v}");

    // wrong range, unknown site, signed out
    assert_eq!(t.call("GET", "/api/monitoring/server?range=1y", None).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(t.call("GET", "/api/sites/nope/metrics", None).await.0, StatusCode::NOT_FOUND);

    // hourly rollup: the sample's hour becomes one row in the 7 day range
    let next_hour = (nanopanel_web_api::db::now() / 3600 + 1) * 3600;
    monitoring::rollup(&t.st, next_hour).await;
    monitoring::rollup(&t.st, next_hour).await; // twice is harmless
    let (_, v) = t.call("GET", "/api/sites/mon/metrics?range=7d", None).await;
    assert_eq!(v["ts"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v["requests"][0], 0.1, "6 requests in an hour = 0.1 per minute: {v}");

    // deleting the project removes its history
    let (s, v) = t.call("DELETE", "/api/sites/mon", Some(json!({"confirm": "mon"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let n: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM metrics WHERE site_id != 0").fetch_one(&t.st.db).await.unwrap();
    assert_eq!(n.0, 0);

    t.cookie.clear();
    assert_eq!(t.call("GET", "/api/monitoring/sites", None).await.0, StatusCode::UNAUTHORIZED);
}
