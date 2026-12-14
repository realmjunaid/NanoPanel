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

#[tokio::test(flavor = "multi_thread")]
async fn security_page_routes() {
    let mut t = T::new().await;
    let (s, v) = t.call("GET", "/api/security", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["settings"]["brute_force"]["max_retry"], 5);
    assert_eq!(v["alerts"], json!({"ssh_login": true, "bans": false}));
    assert_eq!(v["ssh"]["ports"], json!([22]));
    assert_eq!(v["behind_cloudflare"], false);

    // brute force: validated, saved, written to the jail
    let (s, _) = t.call("PUT", "/api/security/brute-force", Some(json!({"ban_minutes": 0, "find_minutes": 10, "max_retry": 5}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = t.call("PUT", "/api/security/brute-force", Some(json!({"ban_minutes": 60, "find_minutes": 10, "max_retry": 5, "ignore": ["1.2.3.4; reboot"]}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v) = t.call("PUT", "/api/security/brute-force", Some(json!({"ban_minutes": 1440, "find_minutes": 30, "max_retry": 3, "ignore": [" 10.0.0.9 "], "repeat_offenders": true}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["settings"]["brute_force"]["ignore"], json!(["10.0.0.9"]));
    let jail = std::fs::read_to_string(t.paths.etc.join("fail2ban/jail.d/nanopanel.local")).unwrap();
    assert!(jail.contains("bantime = 1440m") && jail.contains("ignoreip = 127.0.0.1/8 ::1 10.0.0.9"));

    // web protection
    let (s, _) = t.call("PUT", "/api/security/web", Some(json!({"cloudflare_real_ip": true, "rate_limit": true, "requests_per_second": 0, "burst": 10, "logins_per_minute": 5, "block_bad_bots": true}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v) = t.call("PUT", "/api/security/web", Some(json!({"cloudflare_real_ip": true, "rate_limit": true, "requests_per_second": 15, "burst": 60, "logins_per_minute": 5, "block_bad_bots": true}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["settings"]["web"]["requests_per_second"], 15);

    // SSH: port change needs confirming; bad ports refused
    let (s, _) = t.call("POST", "/api/security/ssh/port", Some(json!({"port": 8443}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v) = t.call("POST", "/api/security/ssh/port", Some(json!({"port": 2222}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["ports"], json!([22, 2222]));
    assert_eq!(v["pending"]["new_port"], 2222);
    let (_, v) = t.call("POST", "/api/security/ssh/confirm", None).await;
    assert_eq!((v["ports"].clone(), v["pending"].clone()), (json!([2222]), Value::Null));
    let (s, _) = t.call("POST", "/api/security/ssh/cancel", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // keys only after a key exists
    let (s, v) = t.call("PUT", "/api/security/ssh/password", Some(json!({"enabled": false}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    let key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGyL9BjEn8bXHQ7c3EzTxkRZ8L8o4YvZ0sP4m1Yq2J9k owner@laptop";
    let (s, _) = t.call("POST", "/api/security/ssh/keys", Some(json!({"key": "-----BEGIN OPENSSH PRIVATE KEY-----"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v) = t.call("POST", "/api/security/ssh/keys", Some(json!({"key": key}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let fp = v["keys"][0]["fingerprint"].as_str().unwrap().to_string();
    let (s, v) = t.call("PUT", "/api/security/ssh/password", Some(json!({"enabled": false}))).await;
    assert_eq!((s, v["password_login"].clone()), (StatusCode::OK, json!(false)));
    let (s, _) = t.call("POST", "/api/security/ssh/keys/remove", Some(json!({"fingerprint": "SHA256:x;y"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v) = t.call("POST", "/api/security/ssh/keys/remove", Some(json!({"fingerprint": fp}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "last key with passwords off: {v}");

    // WAF: only for existing sites; alerts saved
    let (s, _) = t.call("PUT", "/api/sites/nosuch/waf", Some(json!({"mode": "on"}))).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = t.call("PUT", "/api/sites/x/waf", Some(json!({"mode": "loud"}))).await;
    assert!(s.is_client_error());
    let (s, v) = t.call("PUT", "/api/security/alerts", Some(json!({"ssh_login": false, "bans": true}))).await;
    assert_eq!((s, v["alerts"].clone()), (StatusCode::OK, json!({"ssh_login": false, "bans": true})));

    let (_, v) = t.call("GET", "/api/audit", None).await;
    let text = v.to_string();
    for a in ["security.brute_force", "security.web", "security.ssh_port", "security.ssh_key_add", "security.ssh_password", "security.alerts"] {
        assert!(text.contains(a), "{a} missing from audit");
    }

    // signed out: refused
    t.cookie = "nope".into();
    let (s, _) = t.call("GET", "/api/security", None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test(flavor = "multi_thread")]
async fn clamav_install_power_scan_and_schedule() {
    let mut t = T::new().await;
    let now = 1_700_000_000i64;
    sqlx::query("INSERT INTO sites (name, display_name, kind, php_version, created_at, updated_at) VALUES ('alhadi', 'Al hadi', 'wordpress', '8.3', ?, ?)")
        .bind(now)
        .bind(now)
        .execute(&t.st.db)
        .await
        .unwrap();
    let home = t.paths.home("alhadi");
    std::fs::create_dir_all(home.join("public")).unwrap();

    let (s, v) = t.call("GET", "/api/server/clamav", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["installed"], false);
    assert_eq!(v["need_mb"], 1100);
    assert_eq!(v["auto_hours"], 0);
    // a scan needs the scanner
    let (s, v) = t.call("POST", "/api/server/clamav/scan", Some(json!({"site": "alhadi"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");

    let (s, v) = t.call("POST", "/api/server/clamav/setup", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["message"].as_str().unwrap().contains("running"), "{v}");
    let (_, v) = t.call("GET", "/api/server/clamav", None).await;
    assert_eq!(v["installed"], true);
    assert_eq!(v["running"], true);
    assert_eq!(v["db_version"], 27484);

    // off and on
    let (s, _) = t.call("POST", "/api/server/clamav/power", Some(json!({"on": false}))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, v) = t.call("GET", "/api/server/clamav", None).await;
    assert_eq!(v["running"], false);
    assert_eq!(v["freshclam_running"], false);
    let (s, _) = t.call("POST", "/api/server/clamav/power", Some(json!({"on": true}))).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = t.call("POST", "/api/server/clamav/power", Some(json!({"on": "yes"}))).await;
    assert!(s.is_client_error());

    // manual scan: bad names and unknown projects are refused
    for bad in ["../etc", "nosuch", "a;b"] {
        let (s, _) = t.call("POST", "/api/server/clamav/scan", Some(json!({"site": bad}))).await;
        assert!(s.is_client_error(), "{bad}");
    }
    std::fs::write(home.join("public/eicar.com"), nanopanel_root_agent::testing::EICAR).unwrap();
    let (s, v) = t.call("POST", "/api/server/clamav/scan", Some(json!({"site": "alhadi"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let mut found = Value::Null;
    for _ in 0..50 {
        let (_, v) = t.call("GET", "/api/sites/alhadi/clamav", None).await;
        if !v["last_scan"].is_null() {
            found = v;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(found["last_scan"]["ok"], false, "{found}");
    assert!(found["last_scan"]["detail"].as_str().unwrap().contains("public/eicar.com"), "{found}");

    // schedules: only offered intervals
    let (s, _) = t.call("PUT", "/api/server/clamav/auto", Some(json!({"hours": 5}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v) = t.call("PUT", "/api/server/clamav/auto", Some(json!({"hours": 24}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["auto_hours"], 24);
    let (s, v) = t.call("PUT", "/api/sites/alhadi/clamav", Some(json!({"hours": 6}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["auto_hours"], 6);
    assert_eq!(v["server_hours"], 24);
    let (s, _) = t.call("PUT", "/api/sites/nosuch/clamav", Some(json!({"hours": 6}))).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // the project was just scanned: the automatic check leaves it alone
    let count = |db: sqlx::SqlitePool| async move {
        let n: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM audit_log WHERE action = 'server.clamav.scan'").fetch_one(&db).await.unwrap();
        n.0
    };
    nanopanel_web_api::routes::clamav::auto_check(&t.st).await;
    assert_eq!(count(t.st.db.clone()).await, 1);
    // seven hours later it is due (its own 6 h beat the server's 24 h)
    sqlx::query("UPDATE audit_log SET ts = ts - 7 * 3600 WHERE action = 'server.clamav.scan'").execute(&t.st.db).await.unwrap();
    nanopanel_web_api::routes::clamav::auto_check(&t.st).await;
    assert_eq!(count(t.st.db.clone()).await, 2);
    let (_, v) = t.call("GET", "/api/audit", None).await;
    assert!(v.to_string().contains("\"actor\":\"auto\""), "{v}");
    // project turned off: never scanned automatically
    let (_, v) = t.call("PUT", "/api/sites/alhadi/clamav", Some(json!({"hours": 0}))).await;
    assert_eq!(v["auto_hours"], 0);
    sqlx::query("UPDATE audit_log SET ts = ts - 30 * 24 * 3600 WHERE action = 'server.clamav.scan'").execute(&t.st.db).await.unwrap();
    nanopanel_web_api::routes::clamav::auto_check(&t.st).await;
    assert_eq!(count(t.st.db.clone()).await, 2);
    // back to the server setting
    let (_, v) = t.call("PUT", "/api/sites/alhadi/clamav", Some(json!({"hours": null}))).await;
    assert!(v["auto_hours"].is_null());

    // uninstall: confirmed in the UI, audited here
    let (s, v) = t.call("POST", "/api/server/components/uninstall", Some(json!({"component": "clamav"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v) = t.call("GET", "/api/server/clamav", None).await;
    assert_eq!(v["installed"], false);
    let (_, v) = t.call("GET", "/api/audit", None).await;
    let text = v.to_string();
    for a in ["server.clamav", "site.clamav", "server.clamav.scan", "server.uninstall"] {
        assert!(text.contains(a), "missing {a}");
    }
    assert!(text.contains("ClamAV"));
}
