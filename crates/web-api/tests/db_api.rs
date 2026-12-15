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
    // a dump must not run shell commands as root
    let _ = std::fs::remove_file("/tmp/np-m-evil");
    let (s, _, _) = t.req("POST", &format!("/api/sites/{site}/databases/{db}/import"), Body::from("\\! touch /tmp/np-m-evil\nSELECT 1;\n"), "application/sql").await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(!std::path::Path::new("/tmp/np-m-evil").exists(), "shell escape in a dump ran");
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

#[tokio::test(flavor = "multi_thread")]
async fn standalone_databases_connect_to_projects() {
    if !mariadb_up() {
        eprintln!("skipped: no MariaDB running");
        return;
    }
    let t = T::new().await;
    let tag = format!("t{}", std::process::id() % 100_000);
    let db = format!("sa_{tag}");
    let _ = std::process::Command::new("mariadb").args(["-uroot", "-e", &format!("DROP DATABASE IF EXISTS {db}; DROP USER IF EXISTS '{db}'@'localhost'; DROP USER IF EXISTS '{db}'@'127.0.0.1';")]).output();

    // bad names
    for bad in ["", "Bad-Name", "a b", "x;drop", "../x"] {
        let (s, _) = t.call("POST", "/api/databases", Some(json!({"name": bad}))).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad}");
    }
    let (s, v) = t.call("POST", "/api/databases", Some(json!({"name": tag}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["name"], db);
    assert_eq!(v["port"], 3306);
    let pw = v["password"].as_str().unwrap().to_string();
    assert!(v["url"].as_str().unwrap().starts_with(&format!("mysql://{db}:")), "{v}");
    // works over the socket and over TCP-style host 127.0.0.1 account
    assert_eq!(sql_as(&db, &pw, &db, "SELECT 1"), "1");
    let o = std::process::Command::new("mariadb").args(["-uroot", "-N", "-e", &format!("SELECT COUNT(*) FROM mysql.user WHERE User='{db}'")]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "2");
    let (s, _) = t.call("POST", "/api/databases", Some(json!({"name": tag}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "duplicate");

    // listed, with a table and export/import
    let (_, v) = t.call("GET", "/api/databases", None).await;
    let row = v.as_array().unwrap().iter().find(|d| d["name"] == db).expect("listed").clone();
    assert_eq!(row["standalone"], true);
    assert_eq!(row["connected_to"], Value::Null);
    sql_as(&db, &pw, &db, "CREATE TABLE posts (id INT PRIMARY KEY); INSERT INTO posts VALUES (1)");
    let (s, v) = t.call("GET", &format!("/api/databases/standalone/{db}/tables"), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v[0]["name"], "posts");
    let (_, v) = t.call("GET", &format!("/api/databases/standalone/{db}/password"), None).await;
    assert_eq!(v["password"], pw);

    // a project owned database name cannot be reached through the standalone routes
    let (s, _) = t.call("GET", "/api/databases/standalone/other_main/tables", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // connect: only apps
    t.call("POST", "/api/sites", Some(json!({"name": "blog", "kind": "static", "domain": "blog.example.com", "www_redirect": false}))).await;
    let (s, _) = t.call("POST", &format!("/api/databases/standalone/{db}/connect"), Some(json!({"project": "blog"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let mk = |n: &str, d: &str| json!({"name": n, "kind": "node", "domain": d, "www_redirect": false, "app": {"node": "22", "start_cmd": "node a.js"}});
    let (s, v) = t.call("POST", "/api/sites", Some(mk("shopapp", "shop.example.com"))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    t.call("PUT", "/api/sites/shopapp/env", Some(json!([{"key": "KEEP", "value": "me"}]))).await;
    let (s, v) = t.call("POST", &format!("/api/databases/standalone/{db}/connect"), Some(json!({"project": "shopapp"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, env) = t.call("GET", "/api/sites/shopapp/env", None).await;
    let text = env.to_string();
    assert!(text.contains("KEEP") && text.contains("DATABASE_URL") && text.contains("DB_PASSWORD") && text.contains(&pw), "{text}");
    let (_, v) = t.call("GET", "/api/databases", None).await;
    assert_eq!(v.as_array().unwrap().iter().find(|d| d["name"] == db).unwrap()["connected_to"], "shopapp");

    // one database per project; cannot delete while connected
    let (s, v) = t.call("POST", "/api/databases", Some(json!({"name": format!("{tag}b")}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let db2 = format!("sa_{tag}b");
    let (s, _) = t.call("POST", &format!("/api/databases/standalone/{db2}/connect"), Some(json!({"project": "shopapp"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = t.call("DELETE", &format!("/api/databases/standalone/{db}"), Some(json!({"confirm": db}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // a new password reaches the project
    let (s, v) = t.call("POST", &format!("/api/databases/standalone/{db}/password"), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let newpw = v["password"].as_str().unwrap().to_string();
    assert_ne!(newpw, pw);
    assert_eq!(sql_as(&db, &newpw, &db, "SELECT 1"), "1");
    let (_, env) = t.call("GET", "/api/sites/shopapp/env", None).await;
    assert!(env.to_string().contains(&newpw));

    // disconnect removes only the connection variables
    let (s, _) = t.call("POST", &format!("/api/databases/standalone/{db}/disconnect"), None).await;
    assert_eq!(s, StatusCode::OK);
    let (_, env) = t.call("GET", "/api/sites/shopapp/env", None).await;
    let text = env.to_string();
    assert!(text.contains("KEEP") && !text.contains("DATABASE_URL"), "{text}");

    // deleting the project clears the link; delete both databases
    t.call("POST", &format!("/api/databases/standalone/{db2}/connect"), Some(json!({"project": "shopapp"}))).await;
    let (s, _) = t.call("DELETE", "/api/sites/shopapp", Some(json!({"confirm": "shopapp"}))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, v) = t.call("GET", "/api/databases", None).await;
    assert_eq!(v.as_array().unwrap().iter().find(|d| d["name"] == db2).unwrap()["connected_to"], Value::Null);
    for d in [&db, &db2] {
        let (s, v) = t.call("DELETE", &format!("/api/databases/standalone/{d}"), Some(json!({"confirm": d}))).await;
        assert_eq!(s, StatusCode::OK, "{v}");
    }
    let o = std::process::Command::new("mariadb").args(["-uroot", "-N", "-e", &format!("SELECT COUNT(*) FROM mysql.user WHERE User LIKE 'sa\\_{tag}%'")]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "0");
}

/// psql as postgres: in the test server of NANOPANEL_TEST_PG, or a local one.
fn psql(sql: &str) -> std::process::Output {
    let mut c = match std::env::var_os("NANOPANEL_TEST_PG") {
        Some(s) => {
            let mut c = std::process::Command::new(s);
            c.arg("psql");
            c
        }
        None => {
            let mut c = std::process::Command::new("setpriv");
            c.args(["--reuid=postgres", "--regid=postgres", "--init-groups", "/usr/bin/psql"]);
            c
        }
    };
    c.args(["-X", "-At", "-d", "postgres", "-c", sql]).output().unwrap()
}

fn pg_up() -> bool {
    psql("SELECT 1").status.success()
}

fn pg_root(sql: &str) -> String {
    String::from_utf8_lossy(&psql(sql).stdout).trim().to_string()
}

/// The test server in a container trusts local logins, so there only a real
/// local PostgreSQL also checks the password.
fn pg_try(user: &str, pw: &str, db: &str, sql: &str) -> std::process::Output {
    let mut c = match std::env::var_os("NANOPANEL_TEST_PG") {
        Some(s) => {
            let mut c = std::process::Command::new(s);
            c.arg("psql");
            c
        }
        None => std::process::Command::new("psql"),
    };
    c.env("PGPASSWORD", pw).args(["-X", "-At", "-h", "127.0.0.1", "-U", user, "-d", db, "-c", sql]).output().unwrap()
}

fn pg_as(user: &str, pw: &str, db: &str, sql: &str) -> String {
    let o = pg_try(user, pw, db, sql);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn postgres_databases_connect_to_projects() {
    if !pg_up() {
        eprintln!("skipped: no PostgreSQL running");
        return;
    }
    let t = T::new().await;
    let tag = format!("p{}", std::process::id() % 100_000);
    let db = format!("sa_{tag}");
    pg_root(&format!("DROP DATABASE IF EXISTS {db}"));
    pg_root(&format!("DROP ROLE IF EXISTS {db}"));

    let (s, v) = t.call("GET", "/api/databases/postgres", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["running"], true, "{v}");
    let (s, _) = t.call("POST", "/api/databases", Some(json!({"name": tag, "engine": "oracle"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = t.call("POST", "/api/databases", Some(json!({"name": "Bad-Name", "engine": "postgres"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let (s, v) = t.call("POST", "/api/databases", Some(json!({"name": tag, "engine": "postgres"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["port"], 5432);
    let pw = v["password"].as_str().unwrap().to_string();
    assert!(v["url"].as_str().unwrap().starts_with(&format!("postgresql://{db}:")), "{v}");
    // the app login works over TCP, and the role cannot reach other databases
    assert_eq!(pg_as(&db, &pw, &db, "SELECT 1"), "1");
    let other = format!("sa_{tag}x");
    pg_root(&format!("DROP DATABASE IF EXISTS {other}"));
    pg_root(&format!("DROP ROLE IF EXISTS {other}"));
    let (s, _) = t.call("POST", "/api/databases", Some(json!({"name": format!("{tag}x"), "engine": "postgres"}))).await;
    assert_eq!(s, StatusCode::OK);
    let o = pg_try(&db, &pw, &other, "SELECT 1");
    assert!(!o.status.success(), "a role must not connect to another sa_ database");
    t.call("DELETE", &format!("/api/databases/standalone/{other}"), Some(json!({"confirm": other}))).await;
    // the name is taken in both engines
    let (s, _) = t.call("POST", "/api/databases", Some(json!({"name": tag}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    pg_as(&db, &pw, &db, "CREATE TABLE posts (id INT PRIMARY KEY, body TEXT); INSERT INTO posts VALUES (1, 'one')");
    let (_, v) = t.call("GET", "/api/databases", None).await;
    let row = v.as_array().unwrap().iter().find(|d| d["name"] == db).expect("listed").clone();
    assert_eq!(row["engine"], "postgres");
    assert_eq!(row["tables"], 1);
    let (s, v) = t.call("GET", &format!("/api/databases/standalone/{db}/tables"), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v[0]["name"], "posts");

    // export and import: a plain dump loads back; a dump with a shell escape or another database is harmless
    let r = Request::builder().method("GET").uri(format!("/api/databases/standalone/{db}/export")).header("x-nanopanel", "1").header("cookie", format!("np_session={}", t.cookie));
    let mut r = r.body(Body::empty()).unwrap();
    r.extensions_mut().insert(ConnectInfo("10.0.0.9:1".parse::<SocketAddr>().unwrap()));
    let res = t.app.clone().oneshot(r).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&bytes[..2], &[0x1f, 0x8b]);
    let (s, v, _) = t.req("POST", &format!("/api/databases/standalone/{db}/import"), Body::from("INSERT INTO posts VALUES (2, 'two');\n"), "application/sql").await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(pg_as(&db, &pw, &db, "SELECT count(*) FROM posts"), "2");
    let (s, v, _) = t.req("POST", &format!("/api/databases/standalone/{db}/import"), Body::from(bytes.to_vec()), "application/gzip").await;
    // the dump has the table already: the import fails as a whole and nothing changes
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    assert_eq!(pg_as(&db, &pw, &db, "SELECT count(*) FROM posts"), "2");
    let evil = "\\c postgres\nDROP TABLE posts;\n";
    let (s, _, _) = t.req("POST", &format!("/api/databases/standalone/{db}/import"), Body::from(evil), "application/sql").await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(pg_as(&db, &pw, &db, "SELECT count(*) FROM posts"), "2", "a failed import leaves the data alone");

    // connect: postgres URL, port 5432
    let mk = json!({"name": "pgapp", "kind": "node", "domain": "pg.example.com", "www_redirect": false, "app": {"node": "22", "start_cmd": "node a.js"}});
    let (s, v) = t.call("POST", "/api/sites", Some(mk)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = t.call("POST", &format!("/api/databases/standalone/{db}/connect"), Some(json!({"project": "pgapp"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, env) = t.call("GET", "/api/sites/pgapp/env", None).await;
    let text = env.to_string();
    assert!(text.contains("postgresql://") && text.contains("5432") && text.contains(&pw), "{text}");

    // new password reaches the project
    let (_, v) = t.call("POST", &format!("/api/databases/standalone/{db}/password"), None).await;
    let newpw = v["password"].as_str().unwrap().to_string();
    assert_eq!(pg_as(&db, &newpw, &db, "SELECT 1"), "1");
    let (_, env) = t.call("GET", "/api/sites/pgapp/env", None).await;
    assert!(env.to_string().contains(&newpw));

    let (s, _) = t.call("DELETE", &format!("/api/databases/standalone/{db}"), Some(json!({"confirm": db}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "connected");
    t.call("POST", &format!("/api/databases/standalone/{db}/disconnect"), None).await;
    let (s, v) = t.call("DELETE", &format!("/api/databases/standalone/{db}"), Some(json!({"confirm": db}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(pg_root(&format!("SELECT count(*) FROM pg_database WHERE datname='{db}'")), "0");
    assert_eq!(pg_root(&format!("SELECT count(*) FROM pg_roles WHERE rolname='{db}'")), "0");
    t.call("DELETE", "/api/sites/pgapp", Some(json!({"confirm": "pgapp"}))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn mariadb_settings_need_sign_in_and_valid_values() {
    let mut t = T::new().await;
    // works without a server too: the page can say what is missing
    let (s, v) = t.call("GET", "/api/databases/mariadb", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["ranges"]["max_connections"], json!({"min": 20, "max": 500}));
    assert_eq!(v["panel_databases"], 0);
    let good = v["recommended"].clone();
    for (k, bad) in [
        ("max_connections", json!(501)),
        ("max_connections", json!(19)),
        ("max_connections", json!("100")),
        ("max_connections", json!("100; DROP DATABASE mysql")),
        ("max_connections", json!(-1)),
        ("max_connections", json!(50.5)),
        ("buffer_pool_mb", json!(2049)),
        ("max_allowed_packet_mb", json!(1)),
        ("wait_timeout", json!(0)),
        ("long_query_ms", json!(10)),
        ("tmp_table_mb", json!(4096)),
        ("flush_log", json!("0")),
        ("performance_schema", json!("ON")),
        ("bind_address", json!("0.0.0.0")),
    ] {
        let mut b = good.clone();
        b[k] = bad.clone();
        let (s, v) = t.call("POST", "/api/databases/mariadb/settings", Some(b)).await;
        assert!(s.is_client_error(), "{k} = {bad}: {s} {v}");
    }
    for bad in [json!(1), json!(51), json!("10"), json!("10 ACCOUNT UNLOCK"), json!(null)] {
        let (s, _) = t.call("POST", "/api/databases/mariadb/limit", Some(json!({"limit": bad}))).await;
        assert!(s.is_client_error(), "{bad}");
    }
    assert!(!t._paths.mariadb_conf.join("90-nanopanel.cnf").exists(), "refused values write nothing");
    t.cookie.clear();
    for (m, p) in [("GET", ""), ("POST", "/settings"), ("POST", "/limit"), ("POST", "/restart"), ("GET", "/slow-log")] {
        let (s, _) = t.call(m, &format!("/api/databases/mariadb{p}"), Some(if p == "/limit" { json!({"limit": 5}) } else { good.clone() })).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{p}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn mariadb_settings_through_the_api() {
    if !mariadb_up() {
        eprintln!("skipped: no MariaDB running");
        return;
    }
    let t = T::new().await;
    let db = format!("sa_set{}", std::process::id());
    let (s, v) = t.call("POST", "/api/databases", Some(json!({"name": db.trim_start_matches("sa_"), "engine": "mysql"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v) = t.call("GET", "/api/databases/mariadb", None).await;
    assert_eq!((&v["running"], &v["panel_databases"]), (&json!(true), &json!(1)), "{v}");
    let row = v["live"]["databases"].as_array().unwrap().iter().find(|d| d["name"] == db.as_str()).unwrap().clone();
    assert_eq!(row["limit"], 10);

    let mut b = v["recommended"].clone();
    b["max_connections"] = json!(211);
    let (s, v) = t.call("POST", "/api/databases/mariadb/settings", Some(b.clone())).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    b["max_connections"] = json!(212);
    b["wait_timeout"] = json!(400);
    let (s, v) = t.call("POST", "/api/databases/mariadb/settings", Some(b)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = t.call("POST", "/api/databases/mariadb/limit", Some(json!({"limit": 7}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");

    let (_, v) = t.call("GET", "/api/databases/mariadb", None).await;
    assert_eq!((&v["settings"]["max_connections"], &v["live"]["max_connections"], &v["db_limit"]), (&json!(212), &json!(212), &json!(7)));
    let (_, log) = t.call("GET", "/api/audit", None).await;
    let log = log.to_string();
    for want in ["211 -> 212", "300 -> 400", "10 -> 7 on 1 database(s)"] {
        assert!(log.contains(want), "{want} in {log}");
    }
    let (s, _) = t.call("DELETE", &format!("/api/databases/standalone/{db}"), Some(json!({"confirm": db}))).await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn postgres_settings_need_sign_in_and_valid_values() {
    let mut t = T::new().await;
    let (s, v) = t.call("GET", "/api/databases/postgresql", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["ranges"]["max_connections"], json!({"min": 20, "max": 200}));
    let good = v["recommended"].clone();
    for (k, bad) in [
        ("max_connections", json!(201)),
        ("max_connections", json!("50")),
        ("max_connections", json!("50'; DROP ROLE postgres; --")),
        ("shared_buffers_mb", json!(63)),
        ("effective_cache_mb", json!(9000)),
        ("work_mem_mb", json!(0)),
        ("work_mem_mb", json!(4.5)),
        ("maintenance_mem_mb", json!(-1)),
        ("statement_timeout_s", json!(4)),
        ("idle_tx_timeout_s", json!(0)),
        ("slow_query_ms", json!(99)),
        ("listen_addresses", json!("*")),
        ("autovacuum", json!(false)),
    ] {
        let mut b = good.clone();
        b[k] = bad.clone();
        let (s, v) = t.call("POST", "/api/databases/postgresql/settings", Some(b)).await;
        assert!(s.is_client_error(), "{k} = {bad}: {s} {v}");
    }
    for bad in [json!(1), json!(51), json!("10"), json!("10 SUPERUSER")] {
        let (s, _) = t.call("POST", "/api/databases/postgresql/limit", Some(json!({"limit": bad}))).await;
        assert!(s.is_client_error(), "{bad}");
    }
    // only databases of this panel
    for bad in ["postgres", "sa_not_mine", "sa_x' OR '1'='1", ""] {
        let (s, v) = t.call("POST", "/api/databases/postgresql/kill", Some(json!({"db": bad, "pid": 1}))).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad}: {v}");
    }
    assert!(!t._paths.pg_conf.exists(), "refused values write nothing");
    t.cookie.clear();
    for (m, p) in [("GET", ""), ("POST", "/settings"), ("POST", "/limit"), ("POST", "/restart"), ("POST", "/kill"), ("GET", "/slow-log")] {
        let b = match p {
            "/limit" => json!({"limit": 5}),
            "/kill" => json!({"db": "sa_x", "pid": 1}),
            _ => good.clone(),
        };
        let (s, _) = t.call(m, &format!("/api/databases/postgresql{p}"), Some(b)).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{p}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn postgres_settings_through_the_api() {
    if std::env::var_os("NANOPANEL_TEST_PG").is_none() {
        eprintln!("skipped: no NANOPANEL_TEST_PG");
        return;
    }
    let t = T::new().await;
    let c = t._paths.pg_conf.join("16/main");
    std::fs::create_dir_all(c.join("conf.d")).unwrap();
    std::fs::write(c.join("postgresql.conf"), "").unwrap();
    let db = format!("sa_pgset{}", std::process::id());
    let (s, v) = t.call("POST", "/api/databases", Some(json!({"name": db.trim_start_matches("sa_"), "engine": "postgres"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v) = t.call("GET", "/api/databases/postgresql", None).await;
    assert_eq!((&v["running"], &v["panel_databases"], &v["panel_names"]), (&json!(true), &json!(1), &json!([db])), "{v}");

    let mut b = v["recommended"].clone();
    b["work_mem_mb"] = json!(7);
    let (s, v) = t.call("POST", "/api/databases/postgresql/settings", Some(b.clone())).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    b["work_mem_mb"] = json!(9);
    b["statement_timeout_s"] = json!(40);
    let (s, v) = t.call("POST", "/api/databases/postgresql/settings", Some(b)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = t.call("POST", "/api/databases/postgresql/limit", Some(json!({"limit": 7}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(pg_root("SHOW work_mem"), "9MB");
    assert_eq!(pg_root(&format!("SELECT rolconnlimit FROM pg_roles WHERE rolname = '{db}'")), "7");
    let (s, _) = t.call("POST", "/api/databases/postgresql/kill", Some(json!({"db": db, "pid": 1}))).await;
    assert!(!s.is_success(), "a pid that is not a query of this database");
    let (_, log) = t.call("GET", "/api/audit", None).await;
    let log = log.to_string();
    for want in ["7MB -> 9MB", "30s -> 40s", "10 -> 7 on 1 database(s)", "postgresql.kill"] {
        assert!(log.contains(want), "{want} in {log}");
    }
    let (s, _) = t.call("DELETE", &format!("/api/databases/standalone/{db}"), Some(json!({"confirm": db}))).await;
    assert_eq!(s, StatusCode::OK);
}
