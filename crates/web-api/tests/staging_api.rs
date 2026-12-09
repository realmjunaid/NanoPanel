//! Phase 12: PHP settings, Redis per project, clone / staging / push.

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
    _st: AppState,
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
        let mut t = T { _dir: dir, _st: st.clone(), app, cookie: String::new(), paths };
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


fn mariadb_up() -> bool {
    std::process::Command::new("mariadb").args(["--protocol=socket", "-uroot", "-e", "SELECT 1"]).output().map(|o| o.status.success()).unwrap_or(false)
}

#[tokio::test(flavor = "multi_thread")]
async fn php_settings_redis_and_staging() {
    let mut t = T::new().await;
    let n = std::process::id() % 100_000;
    let live = format!("pl{n}");
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": live, "kind": "static", "domain": format!("{live}.example.com"), "www_redirect": false}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["php_memory_mb"], 256);

    // limits for uploads and run time apply to any site; memory only to PHP
    let (s, v) = t.call("PUT", &format!("/api/sites/{live}/settings"), Some(json!({"www_redirect": false, "php": null, "upload_mb": 200, "max_exec_secs": 300}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["upload_mb"], 200);
    let (s, _) = t.call("PUT", &format!("/api/sites/{live}/settings"), Some(json!({"www_redirect": false, "php": null, "upload_mb": 99999}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let conf = std::fs::read_to_string(t.paths.nginx_conf_dir.join(format!("np-{live}.conf"))).unwrap();
    assert!(conf.contains("client_max_body_size 200m") || conf.contains("client_max_body_size 200M"), "{conf}");

    // Redis needs the server set up first
    let (s, v) = t.call("POST", &format!("/api/sites/{live}/redis"), None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    assert!(v["message"].as_str().unwrap().contains("Set up Redis"));
    let (s, v) = t.call("GET", &format!("/api/sites/{live}/redis"), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["enabled"], false);
    assert_eq!(v["prefix"], format!("np_{live}:"));
    let (s, _) = t.call("POST", "/api/server/redis/setup", Some(json!({"max_mb": 1}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    if !mariadb_up() {
        eprintln!("skipped clone part: no MariaDB running");
        return;
    }
    let (s, v) = t.call("POST", &format!("/api/sites/{live}/databases"), Some(json!({"suffix": "main"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");

    // apps cannot be copied; names are checked
    let (s, _) = t.call("POST", &format!("/api/sites/{live}/clone"), Some(json!({"name": "Bad Name", "domain": "x.example.com"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v) = t.call("POST", &format!("/api/sites/{live}/clone"), Some(json!({"name": live, "domain": "x.example.com"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    let (s, v) = t.call("POST", &format!("/api/sites/{live}/clone"), Some(json!({"name": format!("cp{n}"), "domain": format!("{live}.example.com")}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "domain in use: {v}");

    let (s, v) = t.call("POST", &format!("/api/sites/{live}/staging"), Some(json!({}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let stg = v["name"].as_str().unwrap().to_string();
    assert_eq!(stg, format!("{live}stg"));
    assert_eq!(v["primary_domain"], format!("staging.{live}.example.com"));
    assert_eq!(v["staging_of"], live.as_str());
    assert_eq!(v["upload_mb"], 200);
    let (_, v) = t.call("GET", &format!("/api/sites/{stg}/databases"), None).await;
    assert_eq!(v[0]["name"], format!("{stg}_main"));
    let (_, v) = t.call("GET", &format!("/api/sites/{live}"), None).await;
    assert_eq!(v["stagings"], json!([stg]));
    // no staging of a staging copy
    let (s, _) = t.call("POST", &format!("/api/sites/{stg}/staging"), Some(json!({}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // push needs the live name typed; only from a staging copy
    let (s, _) = t.call("POST", &format!("/api/sites/{stg}/push"), Some(json!({"confirm": "nope"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = t.call("POST", &format!("/api/sites/{live}/push"), Some(json!({"confirm": live}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    std::fs::write(t.paths.home(&stg).join("public/index.html"), "staged").unwrap();
    let (s, v) = t.call("POST", &format!("/api/sites/{stg}/push"), Some(json!({"confirm": live}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(std::fs::read_to_string(t.paths.home(&live).join("public/index.html")).unwrap(), "staged");

    let (_, v) = t.call("GET", "/api/audit", None).await;
    let text = v.to_string();
    for a in ["site.staging", "site.push", "site.settings"] {
        assert!(text.contains(a), "missing {a}");
    }
    for name in [&stg, &live] {
        let (s, v) = t.call("DELETE", &format!("/api/sites/{name}"), Some(json!({"confirm": name}))).await;
        assert_eq!(s, StatusCode::OK, "{v}");
    }
}
