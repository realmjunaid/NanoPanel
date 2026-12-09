//! Phase 6 API tests: databases against a real local MariaDB (skipped when none runs).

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

fn mariadb_up() -> bool {
    std::process::Command::new("mariadb").args(["--protocol=socket", "-uroot", "-e", "SELECT 1"]).output().map(|o| o.status.success()).unwrap_or(false)
}

fn sql_as(user: &str, pw: &str, db: &str, sql: &str) -> String {
    let o = std::process::Command::new("mariadb").args(["--protocol=socket", "-N", "-u", user, &format!("-p{pw}"), db, "-e", sql]).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn databases_through_the_api() {
    if !mariadb_up() {
        eprintln!("skipped: no MariaDB running");
        return;
    }
    let t = T::new().await;
    let site = format!("d{}", std::process::id() % 1_000_000);
    let _ = std::process::Command::new("mariadb").args(["-uroot", "-e", &format!("DROP DATABASE IF EXISTS {site}_main; DROP USER IF EXISTS '{site}_main'@'localhost';")]).output();
    let (s, v) = t.call("GET", "/api/databases/server", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["running"], true, "{v}");
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": site, "kind": "static", "domain": format!("{site}.example.com"), "www_redirect": false}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");

    // bad suffix refused
    let (s, _) = t.call("POST", &format!("/api/sites/{site}/databases"), Some(json!({"suffix": "Bad-Name"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v) = t.call("POST", &format!("/api/sites/{site}/databases"), Some(json!({"suffix": "main"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let db = format!("{site}_main");
    assert_eq!(v["name"], db.as_str());
    let pw = v["password"].as_str().unwrap().to_string();
    assert_eq!(pw.len(), 24);
    // duplicate refused
    let (s, _) = t.call("POST", &format!("/api/sites/{site}/databases"), Some(json!({"suffix": "main"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // the user can use its database
    sql_as(&db, &pw, &db, "CREATE TABLE posts (id INT PRIMARY KEY, title TEXT); INSERT INTO posts VALUES (1, 'hello');");
    let (s, v) = t.call("GET", &format!("/api/sites/{site}/databases/{db}/tables"), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v[0]["name"], "posts");
    let (_, v) = t.call("GET", &format!("/api/sites/{site}/databases"), None).await;
    assert_eq!(v[0]["tables"], 1, "{v}");
    let (_, v) = t.call("GET", "/api/databases", None).await;
    assert!(v.as_array().unwrap().iter().any(|d| d["name"] == db.as_str()));
    let (_, v) = t.call("GET", &format!("/api/sites/{site}/databases/{db}/password"), None).await;
    assert_eq!(v["password"], pw.as_str());

    // export streams a gzip and leaves nothing behind
    let r = Request::builder().method("GET").uri(format!("/api/sites/{site}/databases/{db}/export")).header("x-nanopanel", "1").header("cookie", format!("np_session={}", t.cookie));
    let mut r = r.body(Body::empty()).unwrap();
    r.extensions_mut().insert(ConnectInfo("10.0.0.9:1".parse::<SocketAddr>().unwrap()));
    let res = t.app.clone().oneshot(r).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(res.headers()["content-disposition"].to_str().unwrap().contains(".sql.gz"));
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&bytes[..2], &[0x1f, 0x8b]);
    assert!(!std::fs::read_dir(&t._paths.uploads).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with("export-")));

    // import plain SQL
    let (s, v, _) = t.req("POST", &format!("/api/sites/{site}/databases/{db}/import"), Body::from("INSERT INTO posts VALUES (2, 'two');\n"), "application/sql").await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(sql_as(&db, &pw, &db, "SELECT COUNT(*) FROM posts"), "2");
    // and the gzip from the export (restores one row)
    let (s, v, _) = t.req("POST", &format!("/api/sites/{site}/databases/{db}/import"), Body::from(bytes.to_vec()), "application/gzip").await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(sql_as(&db, &pw, &db, "SELECT COUNT(*) FROM posts"), "1");

    // reset password: old one stops working
    let (s, v) = t.call("POST", &format!("/api/sites/{site}/databases/{db}/password"), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let pw2 = v["password"].as_str().unwrap().to_string();
    assert_ne!(pw, pw2);
    assert_eq!(sql_as(&db, &pw2, &db, "SELECT COUNT(*) FROM posts"), "1");

    // WordPress routes only for WordPress sites
    let (s, _) = t.call("POST", &format!("/api/sites/{site}/wordpress/cli"), Some(json!({"action": "info"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = t.call("POST", &format!("/api/sites/{site}/wordpress/login"), Some(json!({"user": "admin"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = t.call("GET", &format!("/api/sites/{site}/wordpress/admins"), None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    // the panel never lets the browser choose the token hash
    let (s, _) = t.call("POST", &format!("/api/sites/{site}/wordpress/login"), Some(json!({"user": "admin", "token_hash": "aa"}))).await;
    assert!(s.is_client_error());
    // other projects' databases are not reachable through this one
    let (s, _) = t.call("GET", &format!("/api/sites/{site}/databases/other_main/tables"), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // delete needs the name
    let (s, _) = t.call("DELETE", &format!("/api/sites/{site}/databases/{db}"), Some(json!({"confirm": "nope"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v) = t.call("DELETE", &format!("/api/sites/{site}/databases/{db}"), Some(json!({"confirm": db}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v) = t.call("GET", &format!("/api/sites/{site}/databases"), None).await;
    assert_eq!(v, json!([]));

    // a database goes away with its project
    let (s, _) = t.call("POST", &format!("/api/sites/{site}/databases"), Some(json!({"suffix": "main"}))).await;
    assert_eq!(s, StatusCode::OK);
    let (s, v) = t.call("DELETE", &format!("/api/sites/{site}"), Some(json!({"confirm": site}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let o = std::process::Command::new("mariadb").args(["-uroot", "-N", "-e", &format!("SHOW DATABASES LIKE '{site}\\_%'")]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "");
}
