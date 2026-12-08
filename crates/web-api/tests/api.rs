//! Integration tests: the real router, a real SQLite database in a temp dir,
//! and a real root-agent on a Unix socket (with a fake systemctl).

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use nanopanel_core::protocol::{ManagedService, ServiceState};
use nanopanel_web_api::config::Config;
use nanopanel_web_api::state::AppState;
use serde_json::{json, Value};
use tower::ServiceExt;

struct T {
    _dir: tempfile::TempDir,
    st: AppState,
    app: axum::Router,
    ip: SocketAddr,
}

impl T {
    async fn new() -> T { T::with_cfg(|_| {}).await }

    async fn with_cfg(f: impl FnOnce(&mut Config)) -> T {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::for_tests(dir.path().to_path_buf());
        f(&mut cfg);
        let st = AppState::new(cfg).await.unwrap();
        nanopanel_web_api::routes::setup::ensure_setup_token(&st).await.unwrap();
        let app = nanopanel_web_api::router(st.clone());
        T { _dir: dir, st, app, ip: "10.0.0.5:5555".parse().unwrap() }
    }

    fn token(&self) -> String {
        std::fs::read_to_string(self.st.cfg.setup_token_path()).unwrap()
    }

    async fn req(&self, method: &str, path: &str, cookie: Option<&str>, body: Option<Value>, csrf: bool) -> (StatusCode, Value, Option<String>, axum::http::HeaderMap) {
        let mut b = Request::builder().method(method).uri(path);
        if let Some(c) = cookie {
            b = b.header("cookie", format!("np_session={c}"));
        }
        if csrf {
            b = b.header("x-nanopanel", "1");
        }
        let body = match body {
            Some(v) => {
                b = b.header("content-type", "application/json");
                Body::from(v.to_string())
            }
            None => Body::empty(),
        };
        let mut r = b.body(body).unwrap();
        r.extensions_mut().insert(ConnectInfo(self.ip));
        let res = self.app.clone().oneshot(r).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        let set_cookie = headers.get("set-cookie").map(|v| {
            let s = v.to_str().unwrap();
            s.split(';').next().unwrap().trim_start_matches("np_session=").to_string()
        });
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let v = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, v, set_cookie, headers)
    }

    async fn get(&self, path: &str, c: Option<&str>) -> (StatusCode, Value) {
        let (s, v, _, _) = self.req("GET", path, c, None, false).await;
        (s, v)
    }
    async fn post(&self, path: &str, c: Option<&str>, body: Value) -> (StatusCode, Value, Option<String>) {
        let (s, v, ck, _) = self.req("POST", path, c, Some(body), true).await;
        (s, v, ck)
    }

    async fn setup_admin(&self) -> String {
        let (s, _, ck) = self.post("/api/setup", None, json!({"setup_token": self.token(), "username": "admin", "password": "a very long password"})).await;
        assert_eq!(s, StatusCode::OK);
        ck.unwrap()
    }
}

fn current_code(secret_b32: &str) -> String {
    let secret = totp_rs::Secret::Encoded(secret_b32.to_string()).to_bytes().unwrap();
    let t = nanopanel_web_api::auth::totp_for(&secret, "admin").unwrap();
    t.generate_current().unwrap()
}

#[tokio::test]
async fn first_run_setup_flow() {
    let t = T::new().await;
    let (s, v) = t.get("/api/setup/status", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["needs_setup"], true);

    // wrong token
    let (s, v, _) = t.post("/api/setup", None, json!({"setup_token": "nope", "username": "admin", "password": "a very long password"})).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    // weak password / bad username rejected
    let (s, _, _) = t.post("/api/setup", None, json!({"setup_token": t.token(), "username": "admin", "password": "short"})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _, _) = t.post("/api/setup", None, json!({"setup_token": t.token(), "username": "admin;rm -rf", "password": "a very long password"})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let cookie = t.setup_admin().await;
    assert!(!t.st.cfg.setup_token_path().exists(), "token file must be deleted after setup");
    let (s, v) = t.get("/api/auth/me", Some(&cookie)).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["username"], "admin");
    assert_eq!(v["two_factor_enabled"], false);

    // second setup refused
    let (s, _, _) = t.post("/api/setup", None, json!({"setup_token": "x", "username": "evil", "password": "a very long password"})).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (_, v) = t.get("/api/setup/status", None).await;
    assert_eq!(v["needs_setup"], false);
}

#[tokio::test]
async fn cookie_flags_are_strict() {
    let t = T::new().await;
    let (_, _, _, h) = t.req("POST", "/api/setup", None, Some(json!({"setup_token": t.token(), "username": "admin", "password": "a very long password"})), true).await;
    let c = h.get("set-cookie").unwrap().to_str().unwrap();
    for flag in ["HttpOnly", "Secure", "SameSite=Strict", "Path=/"] {
        assert!(c.contains(flag), "missing {flag} in {c}");
    }
}

#[tokio::test]
async fn login_logout_and_bad_credentials() {
    let t = T::new().await;
    t.setup_admin().await;
    let (s, v, ck) = t.post("/api/auth/login", None, json!({"username": "admin", "password": "wrong password!!"})).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "{v}");
    assert!(ck.is_none());
    // SQL injection attempt is just a wrong username
    let (s, _, _) = t.post("/api/auth/login", None, json!({"username": "admin' OR '1'='1", "password": "x"})).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _, ck) = t.post("/api/auth/login", None, json!({"username": "admin", "password": "a very long password"})).await;
    assert_eq!(s, StatusCode::OK);
    let c = ck.unwrap();
    assert_eq!(t.get("/api/auth/me", Some(&c)).await.0, StatusCode::OK);
    let (s, _, _) = t.post("/api/auth/logout", Some(&c), json!({})).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(t.get("/api/auth/me", Some(&c)).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn unauthenticated_and_forged_cookies_are_rejected() {
    let t = T::new().await;
    t.setup_admin().await;
    for path in ["/api/auth/me", "/api/server/stats", "/api/server/services", "/api/audit", "/api/auth/sessions", "/api/settings/telegram"] {
        assert_eq!(t.get(path, None).await.0, StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(t.get(path, Some(&"a".repeat(64))).await.0, StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(t.get(path, Some("' OR 1=1 --")).await.0, StatusCode::UNAUTHORIZED, "{path}");
    }
}

#[tokio::test]
async fn login_rate_limit() {
    let t = T::new().await;
    t.setup_admin().await;
    for _ in 0..10 {
        let (s, _, _) = t.post("/api/auth/login", None, json!({"username": "admin", "password": "wrong password!!"})).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
    }
    // even the right password is blocked now
    let (s, v, _) = t.post("/api/auth/login", None, json!({"username": "admin", "password": "a very long password"})).await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS, "{v}");
    assert!(v["hint"].as_str().unwrap().contains("15 minutes"));
}

#[tokio::test]
async fn csrf_header_required_for_writes() {
    let t = T::new().await;
    let (s, _, _, _) = t.req("POST", "/api/setup", None, Some(json!({"setup_token": t.token(), "username": "admin", "password": "a very long password"})), false).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert_eq!(t.get("/api/setup/status", None).await.1["needs_setup"], true);
}

#[tokio::test]
async fn unknown_json_fields_rejected() {
    let t = T::new().await;
    let (s, _, _) = t.post("/api/setup", None, json!({"setup_token": t.token(), "username": "admin", "password": "a very long password", "is_root": true})).await;
    assert!(s.is_client_error());
    assert_eq!(t.get("/api/setup/status", None).await.1["needs_setup"], true);
}

#[tokio::test]
async fn two_factor_full_flow() {
    let t = T::new().await;
    let c = t.setup_admin().await;
    let (s, setup, _) = t.post("/api/auth/2fa/setup", Some(&c), json!({})).await;
    assert_eq!(s, StatusCode::OK);
    assert!(setup["qr_svg"].as_str().unwrap().contains("<svg"));
    assert!(setup["otpauth_url"].as_str().unwrap().starts_with("otpauth://totp/"));
    let secret = setup["secret"].as_str().unwrap().to_string();

    let (s, _, _) = t.post("/api/auth/2fa/enable", Some(&c), json!({"code": "000000"})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v, _) = t.post("/api/auth/2fa/enable", Some(&c), json!({"code": current_code(&secret)})).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(t.get("/api/auth/me", Some(&c)).await.1["two_factor_enabled"], true);

    // password alone no longer gives a session
    let (s, v, ck) = t.post("/api/auth/login", None, json!({"username": "admin", "password": "a very long password"})).await;
    assert_eq!(s, StatusCode::OK);
    assert!(ck.is_none(), "no session before 2FA");
    let tf = v["two_factor_token"].as_str().unwrap().to_string();

    let (s, _, _) = t.post("/api/auth/login/2fa", None, json!({"two_factor_token": tf, "code": "123456"})).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    // the code used to enable 2FA cannot be replayed; wait is not possible in
    // tests, so accept either success (new step) or replay rejection
    let code = current_code(&secret);
    let (s, _, ck) = t.post("/api/auth/login/2fa", None, json!({"two_factor_token": tf, "code": code})).await;
    if s == StatusCode::OK {
        let c2 = ck.unwrap();
        assert_eq!(t.get("/api/auth/me", Some(&c2)).await.0, StatusCode::OK);
        // replay of the same code in a new login is refused
        let (_, v, _) = t.post("/api/auth/login", None, json!({"username": "admin", "password": "a very long password"})).await;
        let tf2 = v["two_factor_token"].as_str().unwrap().to_string();
        let (s, _, _) = t.post("/api/auth/login/2fa", None, json!({"two_factor_token": tf2, "code": code})).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "replayed code must fail");
    } else {
        assert_eq!(s, StatusCode::UNAUTHORIZED);
    }

    // bogus pending token
    let (s, _, _) = t.post("/api/auth/login/2fa", None, json!({"two_factor_token": "deadbeef", "code": "123456"})).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    // disabling needs password and code
    let (s, _, _) = t.post("/api/auth/2fa/disable", Some(&c), json!({"password": "wrong", "code": "000000"})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn pending_2fa_token_limited_attempts() {
    let t = T::new().await;
    let c = t.setup_admin().await;
    let (_, setup, _) = t.post("/api/auth/2fa/setup", Some(&c), json!({})).await;
    let secret = setup["secret"].as_str().unwrap().to_string();
    t.post("/api/auth/2fa/enable", Some(&c), json!({"code": current_code(&secret)})).await;
    let (_, v, _) = t.post("/api/auth/login", None, json!({"username": "admin", "password": "a very long password"})).await;
    let tf = v["two_factor_token"].as_str().unwrap().to_string();
    for _ in 0..5 {
        t.post("/api/auth/login/2fa", None, json!({"two_factor_token": tf, "code": "000001"})).await;
    }
    // sixth attempt: token is burned even with a valid-looking code
    let (s, _, _) = t.post("/api/auth/login/2fa", None, json!({"two_factor_token": tf, "code": current_code(&secret)})).await;
    assert!(s == StatusCode::UNAUTHORIZED || s == StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn sessions_list_revoke_and_password_change() {
    let t = T::new().await;
    let c1 = t.setup_admin().await;
    let (_, _, c2) = t.post("/api/auth/login", None, json!({"username": "admin", "password": "a very long password"})).await;
    let c2 = c2.unwrap();
    let (s, v) = t.get("/api/auth/sessions", Some(&c1)).await;
    assert_eq!(s, StatusCode::OK);
    let list = v.as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list.iter().filter(|x| x["current"] == true).count(), 1);
    let other = list.iter().find(|x| x["current"] == false).unwrap()["id"].as_str().unwrap().to_string();
    let (s, _, _, _) = t.req("DELETE", &format!("/api/auth/sessions/{other}"), Some(&c1), None, true).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(t.get("/api/auth/me", Some(&c2)).await.0, StatusCode::UNAUTHORIZED);
    let (s, _, _, _) = t.req("DELETE", "/api/auth/sessions/..%2f..%2fetc", Some(&c1), None, true).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    let (_, _, c3) = t.post("/api/auth/login", None, json!({"username": "admin", "password": "a very long password"})).await;
    let c3 = c3.unwrap();
    let (s, _, _) = t.post("/api/auth/password", Some(&c1), json!({"current_password": "nope", "new_password": "another long password"})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _, _) = t.post("/api/auth/password", Some(&c1), json!({"current_password": "a very long password", "new_password": "another long password"})).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(t.get("/api/auth/me", Some(&c3)).await.0, StatusCode::UNAUTHORIZED, "other sessions signed out");
    assert_eq!(t.get("/api/auth/me", Some(&c1)).await.0, StatusCode::OK);
    let (s, _, _) = t.post("/api/auth/login", None, json!({"username": "admin", "password": "another long password"})).await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test]
async fn audit_log_records_actions() {
    let t = T::new().await;
    let c = t.setup_admin().await;
    t.post("/api/auth/login", None, json!({"username": "admin", "password": "bad bad bad bad"})).await;
    let (s, v) = t.get("/api/audit?limit=10", Some(&c)).await;
    assert_eq!(s, StatusCode::OK);
    let actions: Vec<&str> = v.as_array().unwrap().iter().map(|r| r["action"].as_str().unwrap()).collect();
    assert!(actions.contains(&"setup.admin_created"), "{actions:?}");
    assert!(actions.contains(&"auth.login_failed"), "{actions:?}");
    let (_, v) = t.get("/api/audit?action=auth.", Some(&c)).await;
    assert!(v.as_array().unwrap().iter().all(|r| r["action"].as_str().unwrap().starts_with("auth.")));
}

#[tokio::test]
async fn server_stats_are_real() {
    let t = T::new().await;
    let c = t.setup_admin().await;
    let (s, v) = t.get("/api/server/stats", Some(&c)).await;
    assert_eq!(s, StatusCode::OK);
    assert!(v["mem_total"].as_u64().unwrap() > 0);
    assert!(v["disk_total"].as_u64().unwrap() > 0);
    assert!(v["cpu_cores"].as_u64().unwrap() >= 1);
}

#[tokio::test]
async fn services_go_through_root_agent() {
    struct Fake;
    impl nanopanel_root_agent::SystemOps for Fake {
        fn service_state(&self, s: ManagedService) -> std::pin::Pin<Box<dyn std::future::Future<Output = ServiceState> + Send + '_>> {
            Box::pin(async move { if s == ManagedService::Nginx { ServiceState::Active } else { ServiceState::NotInstalled } })
        }
    }
    let t = T::new().await;
    let c = t.setup_admin().await;

    // agent down -> agent_ok false, states unknown
    let (_, v) = t.get("/api/server/services", Some(&c)).await;
    assert_eq!(v["agent_ok"], false);

    let me = unsafe { libc::getuid() };
    let cfg = nanopanel_root_agent::AgentConfig { socket: t.st.cfg.agent_socket.clone(), allowed_uids: vec![me], socket_gid: None };
    let l = nanopanel_root_agent::bind(&cfg).unwrap();
    let d = t.st.cfg.data_dir.clone();
    let paths = nanopanel_root_agent::sites::Paths { nginx_conf_dir: d.join("n"), ols_root: d.join("o"), home_root: d.join("h"), backups: d.join("b"), state: d.join("s") };
    tokio::spawn(nanopanel_root_agent::run(l, vec![me], nanopanel_root_agent::Agent::new(Arc::new(Fake), Arc::new(nanopanel_root_agent::host::RealHost), paths)));
    let (s, v) = t.get("/api/server/services", Some(&c)).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["agent_ok"], true);
    let nginx = v["services"].as_array().unwrap().iter().find(|x| x["service"] == "nginx").unwrap();
    assert_eq!(nginx["state"], "active");
}

#[tokio::test]
async fn telegram_settings_never_leak_token() {
    use axum::routing::post;
    // mock Telegram API
    let mock = axum::Router::new().route("/{bot}/sendMessage", post(|axum::extract::Path(bot): axum::extract::Path<String>| async move {
        if bot.ends_with("GOODTOKENGOODTOKENGOODTOKENGOODTOKEN") { StatusCode::OK } else { StatusCode::UNAUTHORIZED }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });

    let dir = tempfile::tempdir().unwrap();
    let st = AppState::new(Config::for_tests(dir.path().to_path_buf())).await.unwrap().with_telegram_api(format!("http://{addr}"));
    nanopanel_web_api::routes::setup::ensure_setup_token(&st).await.unwrap();
    let app = nanopanel_web_api::router(st.clone());
    let t = T { _dir: dir, st, app, ip: "10.0.0.5:5555".parse().unwrap() };
    let c = t.setup_admin().await;

    let (s, _, _) = t.post("/api/settings/telegram/test", Some(&c), json!({})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "not configured yet");
    let (s, _, _, _) = t.req("PUT", "/api/settings/telegram", Some(&c), Some(json!({"bot_token": "bad token", "chat_id": "123"})), true).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _, _, _) = t.req("PUT", "/api/settings/telegram", Some(&c), Some(json!({"bot_token": "123456:GOODTOKENGOODTOKENGOODTOKENGOODTOKEN", "chat_id": "12; rm"})), true).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v, _, _) = t.req("PUT", "/api/settings/telegram", Some(&c), Some(json!({"bot_token": "123456:GOODTOKENGOODTOKENGOODTOKENGOODTOKEN", "chat_id": "-100123"})), true).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["configured"], true);
    assert!(!v.to_string().contains("GOODTOKEN"), "token must never be returned");
    let (s, v, _) = t.post("/api/settings/telegram/test", Some(&c), json!({})).await;
    assert_eq!(s, StatusCode::OK, "{v}");

    // stored encrypted
    let (raw,): (Vec<u8>,) = sqlx::query_as("SELECT value_enc FROM settings WHERE key='telegram_token'").fetch_one(&t.st.db).await.unwrap();
    assert!(!String::from_utf8_lossy(&raw).contains("GOODTOKEN"));

    // wrong token -> clear error without leaking token
    t.req("PUT", "/api/settings/telegram", Some(&c), Some(json!({"bot_token": "123456:BADTOKENBADTOKENBADTOKENBADTOKENBADX", "chat_id": "-100123"})), true).await;
    let (s, v, _) = t.post("/api/settings/telegram/test", Some(&c), json!({})).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(v["message"].as_str().unwrap().contains("bot token"));
    assert!(!v.to_string().contains("BADTOKEN"));
}

#[tokio::test]
async fn ip_allowlist_blocks_others() {
    let t = T::with_cfg(|c| c.allowed_ips = vec!["100.64.0.0/10".into()]).await;
    assert_eq!(t.get("/api/setup/status", None).await.0, StatusCode::FORBIDDEN);
    let mut t2 = T::with_cfg(|c| c.allowed_ips = vec!["10.0.0.0/8".into()]).await;
    t2.ip = "10.1.2.3:1".parse().unwrap();
    assert_eq!(t2.get("/api/setup/status", None).await.0, StatusCode::OK);
}

#[tokio::test]
async fn security_headers_present() {
    let t = T::new().await;
    let (_, _, _, h) = t.req("GET", "/api/setup/status", None, None, false).await;
    for k in ["content-security-policy", "x-frame-options", "x-content-type-options", "referrer-policy", "strict-transport-security"] {
        assert!(h.contains_key(k), "missing {k}");
    }
    assert_eq!(h.get("cache-control").unwrap(), "no-store");
}

#[tokio::test]
async fn unknown_api_route_is_json_404() {
    let t = T::new().await;
    let (s, v) = t.get("/api/../../etc/passwd", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, v2) = t.get("/api/nope", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(v2["error"], "not_found");
    let _ = v;
}
