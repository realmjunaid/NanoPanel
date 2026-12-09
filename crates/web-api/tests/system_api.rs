//! Phase 11: server page routes (firewall lockout guard, swap, fail2ban, updates, journal, services).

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

#[tokio::test(flavor = "multi_thread")]
async fn server_page_routes() {
    let mut t = T::new().await;
    let _ = &t.st;
    std::fs::create_dir_all(&t.paths.etc).unwrap();
    std::fs::write(t.paths.etc.join("fstab"), "UUID=x / ext4 defaults 0 1\n").unwrap();

    let (s, v) = t.call("GET", "/api/server/firewall", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["your_ip"], "10.0.0.9");
    assert!(v["config"].is_null());

    // a list that leaves out this browser is refused
    let (s, v) = t.call("PUT", "/api/server/firewall", Some(json!({"panel_from": ["198.51.100.4"], "tailscale": false, "extra": []}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(v["message"].as_str().unwrap().contains("10.0.0.9"), "{v}");
    let (s, v) = t.call("PUT", "/api/server/firewall", Some(json!({"panel_from": ["10.0.0.0/24", " "], "tailscale": true, "extra": [{"port": 25565, "proto": "tcp", "note": "game"}]}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["config"]["panel_from"], json!(["10.0.0.0/24"]));
    assert_eq!(v["config"]["extra"][0]["port"], 25565);

    let (s, v) = t.call("PUT", "/api/server/swap", Some(json!({"size_mb": 512, "swappiness": 10}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = t.call("POST", "/api/server/fail2ban/setup", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, _) = t.call("POST", "/api/server/fail2ban/unban", Some(json!({"jail": "sshd", "ip": "1.2.3.4;x"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v) = t.call("PUT", "/api/server/updates", Some(json!({"enabled": true}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["auto_enabled"], true);
    let (s, v) = t.call("PUT", "/api/server/journal", Some(json!({"max_mb": 300}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["max_mb"], 300);

    let (s, v) = t.call("POST", "/api/server/services/nginx/reload", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, _) = t.call("POST", "/api/server/services/sshd/restart", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = t.call("POST", "/api/server/services/nginx/kill", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // stop exists now, but never for Nginx
    let (s, _) = t.call("POST", "/api/server/services/nginx/stop", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = t.call("POST", "/api/server/services/nano_panel/restart", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let (_, v) = t.call("GET", "/api/audit", None).await;
    let text = v.to_string();
    for a in ["server.firewall", "server.swap", "server.fail2ban", "server.unban", "server.auto_updates", "server.journal", "server.service"] {
        assert!(text.contains(a), "missing {a}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn uninstall_blocked_while_in_use() {
    let mut t = T::new().await;
    let now = 1_700_000_000i64;
    sqlx::query("INSERT INTO sites (name, display_name, kind, php_version, created_at, updated_at) VALUES ('alhadi', 'Al hadi', 'wordpress', '8.3', ?, ?)")
        .bind(now)
        .bind(now)
        .execute(&t.st.db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO sites (name, display_name, kind, created_at, updated_at, app_json) VALUES ('shopapi', 'Shop API', 'node', ?, ?, ?)")
        .bind(now)
        .bind(now)
        .bind(r#"{"node":"22","install_cmd":"","build_cmd":"","start_cmd":"node a.js","port_a":3001,"port_b":3002,"health_path":"/"}"#)
        .execute(&t.st.db)
        .await
        .unwrap();
    for (c, who) in [
        (json!({"component": "php", "version": "8.3"}), "alhadi"),
        (json!({"component": "openlitespeed"}), "alhadi"),
        (json!({"component": "node", "version": "22"}), "shopapi"),
    ] {
        let (s, v) = t.call("POST", "/api/server/components/uninstall", Some(c.clone())).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{c} {v}");
        let m = v["message"].as_str().unwrap();
        assert!(m.contains("in use") && m.contains(who), "{m}");
    }
    // not used by anything: goes to the agent (the fake has nothing installed)
    let (s, v) = t.call("POST", "/api/server/components/uninstall", Some(json!({"component": "php", "version": "8.2"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    assert!(v["message"].as_str().unwrap().contains("not installed"), "{v}");
    // never offered: Nginx, MariaDB, python3 itself
    for c in [json!({"component": "nginx"}), json!({"component": "mariadb"}), json!({"component": "python"})] {
        let (s, _) = t.call("POST", "/api/server/components/uninstall", Some(c.clone())).await;
        assert!(s.is_client_error(), "{c}");
    }
    // start/stop through the same service route
    let (s, v) = t.call("POST", "/api/server/services/redis/stop", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, _) = t.call("POST", "/api/server/services/nginx/stop", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (_, v) = t.call("GET", "/api/audit", None).await;
    assert!(v.to_string().contains("server.uninstall"), "{v}");
}
