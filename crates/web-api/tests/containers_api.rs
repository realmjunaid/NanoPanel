//! Container projects API: validation, abuse cases (malicious compose files), cross-checks with sites.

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

#[allow(dead_code)]
struct T {
    _dir: tempfile::TempDir,
    app: axum::Router,
    cookie: String,
    host: Arc<FakeHost>,
    paths: nanopanel_root_agent::sites::Paths,
    state: nanopanel_web_api::state::AppState,
}

impl T {
    async fn new(ols: bool) -> T {
        T::build(ols, false).await
    }

    /// With simulated container users, user systemd and Podman.
    async fn with_podman() -> T {
        T::build(false, true).await
    }

    async fn build(ols: bool, podman: bool) -> T {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::for_tests(dir.path().join("data"));
        cfg.public_ips = vec!["203.0.113.7".parse().unwrap()];
        let st = AppState::new(cfg).await.unwrap();
        let paths = temp_paths(&dir.path().join("sys"), ols);
        let mut fake = FakeHost::with_paths(ols, &paths);
        fake.fake_containers = podman;
        let host = Arc::new(fake);
        let me = unsafe { libc::getuid() };
        let acfg = nanopanel_root_agent::AgentConfig { socket: st.cfg.agent_socket.clone(), allowed_uids: vec![me], socket_gid: None };
        let l = nanopanel_root_agent::bind(&acfg).unwrap();
        let agent = nanopanel_root_agent::Agent::new(Arc::new(NoSystemd), host.clone(), paths.clone());
        tokio::spawn(nanopanel_root_agent::run(l, vec![me], agent));
        nanopanel_web_api::routes::setup::ensure_setup_token(&st).await.unwrap();
        let token = std::fs::read_to_string(st.cfg.setup_token_path()).unwrap();
        let app = nanopanel_web_api::router(st.clone());
        let mut t = T { _dir: dir, app, cookie: String::new(), host, paths, state: st.clone() };
        let (s, _, h) = t.raw("POST", "/api/setup", Some(json!({"setup_token": token, "username": "admin", "password": "a very long password"}))).await;
        assert_eq!(s, StatusCode::OK);
        t.cookie = h.unwrap();
        t
    }

    async fn raw(&self, m: &str, p: &str, body: Option<Value>) -> (StatusCode, Value, Option<String>) {
        let mut b = Request::builder().method(m).uri(p).header("x-nanopanel", "1");
        if !self.cookie.is_empty() {
            b = b.header("cookie", format!("np_session={}", self.cookie));
        }
        let body = match body {
            Some(v) => {
                b = b.header("content-type", "application/json");
                Body::from(v.to_string())
            }
            None => Body::empty(),
        };
        let mut r = b.body(body).unwrap();
        r.extensions_mut().insert(ConnectInfo("10.0.0.9:1".parse::<SocketAddr>().unwrap()));
        let res = self.app.clone().oneshot(r).await.unwrap();
        let s = res.status();
        let ck = res.headers().get("set-cookie").map(|v| v.to_str().unwrap().split(';').next().unwrap().trim_start_matches("np_session=").to_string());
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (s, serde_json::from_slice(&bytes).unwrap_or(Value::Null), ck)
    }
    async fn call(&self, m: &str, p: &str, body: Option<Value>) -> (StatusCode, Value) {
        let (s, v, _) = self.raw(m, p, body).await;
        (s, v)
    }
}


fn compose(services: &str) -> String {
    format!("services:\n{services}")
}

async fn create_compose(t: &T, name: &str, text: &str, env: &str) -> (StatusCode, Value) {
    t.call("POST", "/api/containers", Some(json!({"name": name, "mode": "compose", "domain": format!("{name}.example.com"), "compose": text, "env": env}))).await
}

#[tokio::test]
async fn malicious_compose_files_are_rejected_with_plain_reasons() {
    let t = T::new(false).await;
    let web = "  web:\n    image: nginx:1.27\n    ports: [\"127.0.0.1:18080:80\"]\n";
    let cases: Vec<(String, &str, &str)> = vec![
        (format!("{web}    privileged: true\n"), "", "privileged"),
        (format!("{web}    network_mode: host\n"), "", "network_mode"),
        (format!("{web}    pid: host\n"), "", "pid"),
        (format!("{web}    ipc: host\n"), "", "ipc"),
        (format!("{web}    userns_mode: host\n"), "", "userns"),
        (format!("{web}    cap_add: [SYS_ADMIN]\n"), "", "cap_add"),
        (format!("{web}    devices: [\"/dev/sda:/dev/sda\"]\n"), "", "devices"),
        (format!("{web}    security_opt: [\"seccomp=unconfined\"]\n"), "", "security_opt"),
        (format!("{web}    security_opt: [\"apparmor=unconfined\"]\n"), "", "security_opt"),
        (format!("{web}    volumes: [\"/var/run/docker.sock:/var/run/docker.sock\"]\n"), "", "docker.sock"),
        (format!("{web}    volumes: [\"/run/podman/podman.sock:/s\"]\n"), "", "podman.sock"),
        (format!("{web}    volumes: [\"/etc:/host-etc\"]\n"), "", "/etc"),
        (format!("{web}    volumes: [\"../../..:/x\"]\n"), "", ".."),
        // the path hidden in .env is still caught
        (format!("{web}    volumes: [\"${{SOCK}}:/s\"]\n"), "SOCK=/var/run/docker.sock\n", "docker.sock"),
        ("  web:\n    image: nginx:1.27\n    ports: [\"0.0.0.0:18080:80\"]\n".to_string(), "", "127.0.0.1"),
        ("  web:\n    image: nginx:1.27\n    ports: [\"18080:80\"]\n".to_string(), "", "127.0.0.1"),
        ("  web:\n    image: nginx:1.27\n    ports: [\"127.0.0.1:3306:80\"]\n".to_string(), "", "3306"),
    ];
    for (svc, env, want) in cases {
        let (s, v) = create_compose(&t, "evil", &compose(&svc), env).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{svc}\n{v}");
        let m = v["message"].as_str().unwrap();
        assert!(m.contains(want), "expected '{want}' in: {m}");
    }
    // a YAML bomb is refused, not expanded
    let bomb = "a: &a [\"x\",\"x\",\"x\",\"x\",\"x\",\"x\",\"x\",\"x\",\"x\"]\nb: &b [*a,*a,*a,*a,*a,*a,*a,*a,*a]\nc: &c [*b,*b,*b,*b,*b,*b,*b,*b,*b]\nd: &d [*c,*c,*c,*c,*c,*c,*c,*c,*c]\ne: &e [*d,*d,*d,*d,*d,*d,*d,*d,*d]\nf: &f [*e,*e,*e,*e,*e,*e,*e,*e,*e]\nservices: {}\n";
    let (s, _) = create_compose(&t, "bomb", bomb, "").await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    // nothing was created
    let (_, v) = t.call("GET", "/api/containers", None).await;
    assert_eq!(v.as_array().unwrap().len(), 0);
    let audit = t.call("GET", "/api/audit", None).await.1.to_string();
    assert!(!audit.contains("container.create\",\"target\":\"evil\",\"ok\":true"));
}

#[tokio::test]
async fn agents_take_no_yaml_and_need_a_dashboard_password() {
    let t = T::new(false).await;
    let (s, v) = t.call("POST", "/api/containers", Some(json!({"name": "bot1", "mode": "agent", "template": "n8n", "domain": "n8n.example.com", "compose": "services: {}", "dashboard_password": "a long enough pw"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(v["message"].as_str().unwrap().contains("fixed template"), "{v}");
    let (s, v) = t.call("POST", "/api/containers", Some(json!({"name": "bot1", "mode": "agent", "template": "n8n", "domain": "n8n.example.com"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(v["message"].as_str().unwrap().contains("dashboard password"), "{v}");
    let (s, v) = t.call("POST", "/api/containers", Some(json!({"name": "bot1", "mode": "agent", "template": "hermes", "domain": "h.example.com", "dashboard_password": "a long enough pw", "secrets": [["LD_PRELOAD", "/tmp/x.so"]]}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(v["message"].as_str().unwrap().contains("not a secret"), "{v}");
    let (s, v) = t.call("POST", "/api/containers", Some(json!({"name": "bot1", "mode": "agent", "template": "hermes", "domain": "h.example.com", "dashboard_password": "a long enough pw", "settings": [["image", "evil:latest"]]}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    // unknown fields (raw podman options) are refused outright
    let (s, _) = t.call("POST", "/api/containers", Some(json!({"name": "bot1", "mode": "agent", "template": "hermes", "domain": "h.example.com", "dashboard_password": "a long enough pw", "privileged": true}))).await;
    assert!(s.is_client_error());
}

#[tokio::test]
async fn templates_follow_the_latest_release_and_secrets_are_never_returned() {
    let t = T::new(false).await;
    let (s, v) = t.call("GET", "/api/containers/templates", None).await;
    assert_eq!(s, StatusCode::OK);
    let a = v.as_array().unwrap();
    assert_eq!(a.len(), 3);
    for tpl in a {
        let img = tpl["image"].as_str().unwrap();
        assert!(img.ends_with(":latest"), "{img}");
        assert_eq!(tpl["version"], "latest");
    }
    let n8n = a.iter().find(|x| x["id"] == "n8n").unwrap();
    assert_eq!(n8n["secrets"][0]["name"], "N8N_ENCRYPTION_KEY");
    assert_eq!(n8n["secrets"][0]["generated"], true);
}

#[tokio::test]
async fn container_projects_need_podman_and_share_names_and_domains_with_sites() {
    let t = T::new(false).await;
    // runtime status is reported (Podman is not installed in the fake host)
    let (s, v) = t.call("GET", "/api/containers/runtime", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["installed"], false);
    assert!(!v["problems"].as_array().unwrap().is_empty());
    // creating fails with a readable message and leaves nothing behind
    let ok = compose("  web:\n    image: nginx:1.27\n    ports: [\"127.0.0.1:18080:80\"]\n");
    let (s, v) = create_compose(&t, "shop", &ok, "").await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    assert!(v["message"].as_str().unwrap().contains("Podman is not installed"), "{v}");
    let (_, v) = t.call("GET", "/api/containers", None).await;
    assert_eq!(v.as_array().unwrap().len(), 0);
    // a site's name and domain cannot be reused
    let (s, _) = t.call("POST", "/api/sites", Some(json!({"name": "blog", "kind": "static", "domain": "blog.example.com"}))).await;
    assert_eq!(s, StatusCode::OK);
    let (s, v) = create_compose(&t, "blog", &ok, "").await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(v["message"].as_str().unwrap().contains("already exists"), "{v}");
    let (s, v) = t.call("POST", "/api/containers", Some(json!({"name": "other", "mode": "compose", "domain": "blog.example.com", "compose": ok}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(v["message"].as_str().unwrap().contains("already used"), "{v}");
    // unknown project / bad action
    let (s, _) = t.call("GET", "/api/containers/nope/status", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = t.call("GET", "/api/containers/..%2Fetc/status", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn container_api_needs_login() {
    let mut t = T::new(false).await;
    t.cookie.clear();
    for (m, p) in [("GET", "/api/containers"), ("GET", "/api/containers/runtime"), ("POST", "/api/containers/runtime/install"), ("POST", "/api/containers/x/action/up")] {
        let (s, _) = t.call(m, p, None).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{m} {p}");
    }
}

#[tokio::test]
async fn a_compose_app_runs_is_backed_up_monitored_and_deleted() {
    let t = T::with_podman().await;
    let (s, v) = t.call("POST", "/api/containers/runtime/install", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v) = t.call("GET", "/api/containers/runtime", None).await;
    assert_eq!(v["installed"], true, "{v}");
    let ok = compose("  web:\n    image: docker.io/library/nginx:1.27\n    ports: [\"127.0.0.1:18080:80\"]\n    volumes: [\"./html:/usr/share/nginx/html:ro\"]\n");
    let (s, v) = t.call("POST", "/api/containers", Some(json!({"name": "store", "mode": "compose", "domain": "store.example.com", "compose": ok, "env": "A=1\n", "start": false}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = t.call("POST", "/api/containers/store/action/up?wait=true", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v) = t.call("GET", "/api/containers/store/status", None).await;
    assert_eq!(v["services"][0]["state"], "active", "{v}");

    // backups: schedule, a manual backup, the Backups page lists it
    let (s, v) = t.call("GET", "/api/sites/store/backups/schedule", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["kind"], "compose");
    let mut sched = v["schedule"].clone();
    sched["frequency"] = json!("daily");
    let (s, v) = t.call("PUT", "/api/sites/store/backups/schedule", Some(sched)).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["schedule"]["frequency"], "daily");
    let (s, v) = t.call("POST", "/api/sites/store/backups", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let file = v["file"].as_str().unwrap().to_string();
    let (_, v) = t.call("GET", "/api/backups", None).await;
    assert!(v["sites"].as_array().unwrap().iter().any(|o| o["name"] == "store" && o["schedule"]["frequency"] == "daily"), "{v}");
    let (s, v) = t.call("POST", &format!("/api/sites/store/backups/{file}/restore"), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v) = t.call("GET", "/api/containers/store/status", None).await;
    assert_eq!(v["services"][0]["state"], "active", "running again after the restore: {v}");

    // monitoring: a sample is stored and shown
    nanopanel_web_api::monitoring::tick(&t.state).await;
    nanopanel_web_api::monitoring::tick(&t.state).await;
    let (s, v) = t.call("GET", "/api/sites/store/metrics?range=1h", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, v) = t.call("GET", "/api/monitoring/sites", None).await;
    assert!(v["sites"].as_array().unwrap().iter().any(|o| o["name"] == "store" && o["kind"] == "compose" && !o["latest"].is_null()), "{v}");

    // the Files tab: the same file manager as other projects, confined to the
    // project's own folder and run as its user
    let (s, v) = t.call("POST", "/api/sites/store/files/op", Some(json!({"op": "mkdir", "path": "notes"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = t.call("GET", "/api/sites/store/files", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v.as_array().unwrap().iter().any(|e| e["name"] == "notes"), "{v}");
    let (s, _) = t.call("GET", "/api/sites/store/files/read?path=../../etc/passwd", None).await;
    assert!(s.is_client_error(), "{s}");
    let (s, _) = t.call("GET", "/api/sites/nosuchproj/files", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (_, v) = t.call("GET", "/api/audit?limit=20", None).await;
    assert!(v.to_string().contains("file.op"), "{v}");

    // delete: confirmation, then nothing is left
    let (s, _) = t.call("DELETE", "/api/containers/store", Some(json!({"confirm": "nope"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v) = t.call("DELETE", "/api/containers/store", Some(json!({"confirm": "store"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, _) = t.call("GET", "/api/sites/store/backups/schedule", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (_, v) = t.call("GET", "/api/monitoring/sites", None).await;
    assert!(!v["sites"].as_array().unwrap().iter().any(|o| o["name"] == "store"), "{v}");
    assert!(!nanopanel_root_agent::container_projects::sources_dir(&t.paths, "store").exists());

    // a project already gone from the server (an earlier delete finished
    // there but not in the panel) still deletes: it used to fail with
    // "site not found" every time and could never be removed
    let (s, v) = create_compose(&t, "ghost", &ok, "").await;
    assert_eq!(s, StatusCode::OK, "{v}");
    std::fs::remove_file(t.paths.state.join("ghost.json")).unwrap();
    let (s, v) = t.call("DELETE", "/api/containers/ghost", Some(json!({"confirm": "ghost"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, _) = t.call("GET", "/api/containers/ghost", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

/// Domain, limit and temp-domain saves share one lock with the certificate
/// step (so a save cannot write a site back without its HTTPS block). The lock
/// must always be let go again, also after a refused save.
#[tokio::test]
async fn project_saves_at_the_same_time_all_finish_and_never_leave_the_lock_held() {
    let t = T::with_podman().await;
    let (s, _) = t.call("POST", "/api/containers/runtime/install", None).await;
    assert_eq!(s, StatusCode::OK);
    let (s, v) = t.call("POST", "/api/containers", Some(json!({"name": "busy", "mode": "compose", "compose": "services:\n  web:\n    image: nginx:1.27\n    ports: [\"127.0.0.1:18096:80\"]\n", "start": false}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let work = async {
        let a = t.call("PUT", "/api/containers/busy/domains", Some(json!({"domains": ["busy.example.com"], "www_redirect": false})));
        let b = t.call("POST", "/api/containers/busy/domains/temp", None);
        let c = t.call("PUT", "/api/containers/busy/domains", Some(json!({"domains": ["bad domain"], "www_redirect": false})));
        let d = t.call("PUT", "/api/containers/busy/domains", Some(json!({"domains": ["busy.example.org"], "www_redirect": false})));
        let (a, b, c, d) = tokio::join!(a, b, c, d);
        assert_eq!(c.0, StatusCode::BAD_REQUEST, "{}", c.1);
        for r in [&a, &b, &d] {
            assert!(r.0 == StatusCode::OK || r.0 == StatusCode::BAD_REQUEST, "{}", r.1);
        }
        // the lock is free again: one more save goes through
        let (s, v) = t.call("PUT", "/api/containers/busy/domains", Some(json!({"domains": ["busy.example.net"], "www_redirect": false}))).await;
        assert_eq!(s, StatusCode::OK, "{v}");
    };
    tokio::time::timeout(std::time::Duration::from_secs(60), work).await.expect("a save hung: the lock was never released");
    let conf = std::fs::read_to_string(t.paths.nginx_conf("busy")).unwrap();
    assert!(conf.contains("busy.example.net"), "{conf}");
}

#[tokio::test]
async fn a_template_is_shown_as_compose_and_the_domain_can_come_later() {
    let t = T::with_podman().await;
    let (s, _) = t.call("POST", "/api/containers/runtime/install", None).await;
    assert_eq!(s, StatusCode::OK);

    // the template list and one template's compose, ready to edit
    let (s, v) = t.call("GET", "/api/containers/catalog", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v.as_array().unwrap().iter().any(|e| e["id"] == "uptime-kuma" && e["kind"] == "compose"), "{v}");
    let (s, v) = t.call("GET", "/api/containers/catalog/wordpress", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let port = v["port"].as_u64().unwrap();
    assert!(v["compose"].as_str().unwrap().contains(&format!("127.0.0.1:{port}:80")), "{v}");
    let env = v["env"].as_str().unwrap();
    let pw = env.lines().find_map(|l| l.strip_prefix("DB_PASSWORD=")).expect("DB_PASSWORD line");
    assert!(pw.len() >= 20 && !env.contains("RANDOM"), "{env}");
    // an agent written as compose keeps its hardening; secrets stay placeholders
    let (s, v) = t.call("GET", "/api/containers/catalog/hermes?domain=bot.example.com", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let yml = v["compose"].as_str().unwrap();
    assert!(yml.contains("read_only: true") && yml.contains("- ALL") && yml.contains("${OPENAI_API_KEY}"), "{yml}");
    assert!(v["env"].as_str().unwrap().contains("HERMES_DASHBOARD_BASIC_AUTH_PASSWORD="));
    let (s, _) = t.call("GET", "/api/containers/catalog/nope", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = t.call("GET", "/api/containers/catalog/gitea?domain=bad%20domain", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // deploy the (edited) compose without a domain: no Nginx site yet
    let edited = v["compose"].as_str().unwrap().to_string();
    let (s, v) = t.call("POST", "/api/containers", Some(json!({"name": "later", "mode": "compose", "compose": edited, "env": v["env"], "start": false}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["primary_domain"], "", "{v}");
    assert!(!t.paths.nginx_conf("later").exists());
    // HTTPS needs a domain
    let (s, v) = t.call("POST", "/api/containers/later/ssl", Some(json!({}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    assert!(v["message"].as_str().unwrap_or("").contains("no domain"), "{v}");
    // the domain comes later from the Domain tab
    let (s, v) = t.call("PUT", "/api/containers/later/domains", Some(json!({"domains": ["later.example.com"], "www_redirect": false}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["primary_domain"], "later.example.com");
    let conf = std::fs::read_to_string(t.paths.nginx_conf("later")).unwrap();
    assert!(conf.contains("later.example.com"), "{conf}");
    // and can be removed again while HTTPS is off
    let (s, v) = t.call("PUT", "/api/containers/later/domains", Some(json!({"domains": [], "www_redirect": false}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(!t.paths.nginx_conf("later").exists());
    // a temporary domain from the Domain tab; one per project
    let (s, v) = t.call("POST", "/api/containers/later/domains/temp", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["primary_domain"], "later.203-0-113-7.sslip.io");
    assert!(std::fs::read_to_string(t.paths.nginx_conf("later")).unwrap().contains("later.203-0-113-7.sslip.io"));
    let (s, _) = t.call("POST", "/api/containers/later/domains/temp", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    // own domain added next to it, then the temporary one removed
    let (s, v) = t.call("PUT", "/api/containers/later/domains", Some(json!({"domains": ["later.203-0-113-7.sslip.io", "later.example.com"], "www_redirect": false}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = t.call("PUT", "/api/containers/later/domains", Some(json!({"domains": ["later.example.com"], "www_redirect": false}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["primary_domain"], "later.example.com");

    // created with a temporary domain
    let (s, v) = t.call("POST", "/api/containers", Some(json!({"name": "quick", "mode": "compose", "compose": "services:\n  web:\n    image: nginx:1.27\n    ports: [\"127.0.0.1:18095:80\"]\n", "temp_domain": true, "start": false}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["primary_domain"], "quick.203-0-113-7.sslip.io");
}
