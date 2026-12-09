//! Phase 10: off-server storage, schedules, panel backup, restore tests.

use std::io::Read;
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
    mnt: std::path::PathBuf,
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.mnt);
    }
}

impl T {
    async fn new() -> T {
        let dir = tempfile::tempdir().unwrap();
        let paths = temp_paths(&dir.path().join("sys"), false);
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
        let mnt = std::path::PathBuf::from(format!("/mnt/np-api-{}-{}", std::process::id(), dir.path().file_name().unwrap().to_string_lossy()));
        std::fs::create_dir_all(&mnt).unwrap();
        let mut t = T { _dir: dir, st, app, cookie: String::new(), paths, mnt };
        let (s, v) = t.call("POST", "/api/setup", Some(json!({"setup_token": token, "username": "admin", "password": "a very long password"}))).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        t
    }

    async fn raw(&mut self, m: &str, p: &str, body: Option<Value>) -> (StatusCode, Vec<u8>) {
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
        (s, res.into_body().collect().await.unwrap().to_bytes().to_vec())
    }

    async fn call(&mut self, m: &str, p: &str, body: Option<Value>) -> (StatusCode, Value) {
        let (s, b) = self.raw(m, p, body).await;
        (s, serde_json::from_slice(&b).unwrap_or(Value::Null))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn storage_schedules_panel_backup_and_restore_tests() {
    if !std::path::Path::new("/usr/bin/rclone").exists() {
        eprintln!("rclone not installed, skipped");
        return;
    }
    let mut t = T::new().await;
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "bkp", "kind": "static", "domain": "bkp.example.com"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    std::fs::write(t.paths.home("bkp").join("public/index.html"), "<p>original</p>").unwrap();

    // nothing set up yet
    let (_, v) = t.call("GET", "/api/backups", None).await;
    assert_eq!(v["storage"]["configured"], false);
    assert_eq!(v["panel"]["schedule"]["frequency"], "daily");
    assert_eq!(t.call("POST", "/api/backups/storage/test", None).await.0, StatusCode::BAD_REQUEST);

    // bad settings are refused before anything is saved
    let (s, v) = t.call("PUT", "/api/backups/storage", Some(json!({"kind": {"type": "folder", "path": "/etc"}}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    let (s, v) = t.call("PUT", "/api/backups/storage", Some(json!({"kind": {"type": "s3", "provider": "other", "endpoint": "https://127.0.0.1:9", "bucket": "nope", "access_key": "AK", "secret_key": "SK"}}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    assert!(v["message"].as_str().unwrap().contains("Remote storage error"), "{v}");
    assert_eq!(t.call("GET", "/api/backups/storage", None).await.1["configured"], false);

    // a folder (mounted disk) works offline; the key is shown once
    let path = t.mnt.to_string_lossy().to_string();
    let (s, v) = t.call("PUT", "/api/backups/storage", Some(json!({"kind": {"type": "folder", "path": path}, "prefix": "vps1"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let key = v["recovery_key"].as_str().unwrap().to_string();
    assert!(key.starts_with("AGE-SECRET-KEY-1"));
    let (_, v) = t.call("PUT", "/api/backups/storage", Some(json!({"kind": {"type": "folder", "path": path}, "prefix": "vps1"}))).await;
    assert_eq!(v["recovery_key"], Value::Null, "{v}");
    let (_, v) = t.call("GET", "/api/backups/storage", None).await;
    assert_eq!(v["kind"]["type"], "folder");
    assert!(!v.to_string().contains("AGE-SECRET"));
    assert_eq!(t.call("POST", "/api/backups/key", Some(json!({"password": "wrong"}))).await.0, StatusCode::FORBIDDEN);
    let (_, v) = t.call("POST", "/api/backups/key", Some(json!({"password": "a very long password"}))).await;
    assert_eq!(v["recovery_key"], key);

    // project schedule; Backup now keeps 2 scheduled... and copies off the server
    let (s, v) = t.call("PUT", "/api/sites/bkp/backups/schedule", Some(json!({"frequency": "daily", "hour": 4, "weekday": 0, "keep_local": 2, "keep_remote": 5, "remote": true}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["next_run"].as_i64().unwrap() > 0);
    assert_eq!(t.call("PUT", "/api/sites/bkp/backups/schedule", Some(json!({"frequency": "daily", "hour": 25, "weekday": 0, "keep_local": 2, "keep_remote": 5, "remote": true}))).await.0, StatusCode::BAD_REQUEST);
    let (s, v) = t.call("POST", "/api/sites/bkp/backups/run", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["message"].as_str().unwrap().contains("copied off the server"), "{v}");
    let (_, remote) = t.call("GET", "/api/sites/bkp/backups/remote", None).await;
    assert_eq!(remote.as_array().unwrap().len(), 1, "{remote}");
    let file = remote[0]["file"].as_str().unwrap().to_string();
    assert!(t.mnt.join("vps1/bkp").join(format!("{file}.age")).exists());

    // restore test
    let (s, v) = t.call("POST", "/api/sites/bkp/backups/verify", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v) = t.call("GET", "/api/sites/bkp/backups/schedule", None).await;
    assert_eq!(v["status"]["verify_ok"], true, "{v}");
    assert!(v["status"]["last_remote_at"].as_i64().is_some());

    // the server copy is gone and the site is broken: restore from the remote copy
    t.call("DELETE", &format!("/api/sites/bkp/backups/{file}"), None).await;
    std::fs::write(t.paths.home("bkp").join("public/index.html"), "broken").unwrap();
    let (s, v) = t.call("POST", &format!("/api/sites/bkp/backups/remote/{file}/restore"), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(std::fs::read_to_string(t.paths.home("bkp").join("public/index.html")).unwrap(), "<p>original</p>");

    // download a server copy
    let (_, list) = t.call("GET", "/api/sites/bkp/backups", None).await;
    let f = list.as_array().unwrap().iter().find(|b| b["file"] == file.as_str()).unwrap()["file"].as_str().unwrap().to_string();
    let (s, body) = t.raw("GET", &format!("/api/sites/bkp/backups/{f}/download"), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(&body[..2], &[0x1f, 0x8b]);
    assert_eq!(t.raw("GET", "/api/sites/bkp/backups/..%2Fx/download", None).await.0, StatusCode::NOT_FOUND);

    // the panel's own backup: database, master key, readme; local and remote
    let (s, v) = t.call("POST", "/api/backups/panel", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v) = t.call("GET", "/api/backups/panel", None).await;
    assert_eq!(v["local"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v["remote"].as_array().unwrap().len(), 1, "{v}");
    let pf = v["local"][0]["file"].as_str().unwrap().to_string();
    let (s, body) = t.raw("GET", &format!("/api/backups/panel/{pf}/download"), None).await;
    assert_eq!(s, StatusCode::OK);
    let mut names = vec![];
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(&body[..]));
    for e in ar.entries().unwrap() {
        let mut e = e.unwrap();
        let n = e.path().unwrap().to_string_lossy().to_string();
        if n == "nanopanel.db" {
            let mut b = vec![];
            e.read_to_end(&mut b).unwrap();
            assert!(b.starts_with(b"SQLite format 3"));
        }
        names.push(n);
    }
    assert!(names.contains(&"nanopanel.db".into()) && names.contains(&"master.key".into()) && names.contains(&"README.txt".into()), "{names:?}");
    let (s, v) = t.call("POST", "/api/backups/panel/verify", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["message"].as_str().unwrap().starts_with("Restore test passed"));

    // the scheduler: a schedule for the current hour is due once
    let hour = (nanopanel_web_api::db::now() % 86_400 / 3600) as u8;
    t.call("PUT", "/api/sites/bkp/backups/schedule", Some(json!({"frequency": "daily", "hour": hour, "weekday": 0, "keep_local": 2, "keep_remote": 5, "remote": true}))).await;
    sqlx::query("UPDATE backup_status SET last_run_at = 0 WHERE owner = 'bkp'").execute(&t.st.db).await.unwrap();
    nanopanel_web_api::routes::backups::tick(&t.st).await;
    let (_, v) = t.call("GET", "/api/sites/bkp/backups/schedule", None).await;
    assert!(v["status"]["last_run_at"].as_i64().unwrap() > 0 && v["status"]["last_ok"] == true, "{v}");
    let (_, list) = t.call("GET", "/api/sites/bkp/backups", None).await;
    assert!(list.as_array().unwrap().iter().any(|b| b["reason"] == "scheduled"), "{list}");

    // overview has every project
    let (_, v) = t.call("GET", "/api/backups", None).await;
    assert_eq!(v["sites"][0]["name"], "bkp");
    assert!(v["storage"]["describe"].as_str().unwrap().ends_with("/vps1"));

    // removing the storage keeps the key for later
    t.call("DELETE", "/api/backups/storage", None).await;
    assert_eq!(t.call("GET", "/api/backups/storage", None).await.1["configured"], false);
    let (_, v) = t.call("POST", "/api/backups/key", Some(json!({"password": "a very long password"}))).await;
    assert_eq!(v["recovery_key"], key);

    t.cookie.clear();
    assert_eq!(t.call("GET", "/api/backups", None).await.0, StatusCode::UNAUTHORIZED);
}
