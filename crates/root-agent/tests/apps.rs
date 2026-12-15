//! App deploy tests: real zips, real `node` and `python3` processes started
//! by the fake systemd in `FakeHost`, real HTTP health checks.

use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};

use nanopanel_core::app::{AppSpec, NodeVersion, Slot};
use nanopanel_core::protocol::{AgentCommand, AgentResponse, AppAction, ReleaseInfo, ReleaseState, ServiceState};
use nanopanel_core::site::{SiteKind, SiteSpec};
use nanopanel_root_agent::sites::{self, Paths};
use nanopanel_root_agent::testing::{link_system_node, temp_paths, FakeHost};
use nanopanel_root_agent::{apps, handle, Agent, Systemd};

fn port_base() -> u16 {
    // spread parallel test runs over the port range
    // upper half: the panel tests hand out ports from 20000 up
    25000 + (std::process::id() % 200) as u16 * 20
}

fn setup() -> (tempfile::TempDir, Arc<Agent>, Arc<FakeHost>) {
    let d = tempfile::tempdir().unwrap();
    let paths = temp_paths(d.path(), false);
    link_system_node(&paths);
    let h = Arc::new(FakeHost::with_paths(false, &paths));
    (d, Agent::new(Arc::new(Systemd), h.clone(), paths), h)
}

fn node_spec(name: &str, port: u16, start: &str) -> SiteSpec {
    SiteSpec {
        name: name.into(),
        kind: SiteKind::Node,
        domains: vec![format!("{name}.example.com")],
        www_redirect: false,
        php: None,
        upload_mb: 64,
        max_exec_secs: 60, php_memory_mb: 256,
        ssl: false,
        app: Some(AppSpec {
            node: Some(NodeVersion::V22),
            install_cmd: "node -e \"require('fs').writeFileSync('installed.txt','yes')\"".into(),
            build_cmd: String::new(),
            start_cmd: start.into(),
            port_a: port,
            port_b: port + 1,
            health_path: "/health".into(),
            worker_cmd: String::new(),
            scheduler_cmd: String::new(),
            active: Slot::A,
        }),
        limits: None,
        container: None,
    }
}

const SERVER_JS: &str = r#"
const http = require('http');
const fs = require('fs');
const v = fs.readFileSync('version.txt', 'utf8').trim();
http.createServer((req, res) => {
  res.end(JSON.stringify({ v, greeting: process.env.GREETING || '', installed: fs.existsSync('installed.txt') }));
}).listen(Number(process.env.PORT), process.env.HOST);
"#;

fn make_zip(paths: &Paths, files: &[(&str, &str)], top: Option<&str>) -> String {
    let id: String = (0..64).map(|i| char::from(b"0123456789abcdef"[(i * 7 + std::process::id() as usize + files.len() * 3 + rand_byte()) % 16])).collect();
    let f = std::fs::File::create(paths.uploads.join(format!("{id}.zip"))).unwrap();
    let mut z = zip::ZipWriter::new(f);
    let opts = zip::write::SimpleFileOptions::default();
    for (name, body) in files {
        let n = match top {
            Some(t) => format!("{t}/{name}"),
            None => name.to_string(),
        };
        z.start_file(n, opts).unwrap();
        z.write_all(body.as_bytes()).unwrap();
    }
    z.finish().unwrap();
    id
}

fn rand_byte() -> usize {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    N.fetch_add(5, Ordering::SeqCst) + std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos() as usize
}

async fn deploy(agent: &Arc<Agent>, name: &str, upload: String) -> (ReleaseInfo, String) {
    let r = handle(AgentCommand::Deploy { name: name.into(), upload, commit: None }, agent).await;
    let AgentResponse::Release { release } = r else { panic!("{r:?}") };
    let t = Instant::now();
    loop {
        let r = handle(AgentCommand::DeployStatus { name: name.into(), release: release.id.clone() }, agent).await;
        let AgentResponse::Deploy { progress } = r else { panic!("{r:?}") };
        if progress.release.state != ReleaseState::Running {
            return (progress.release, progress.log);
        }
        assert!(t.elapsed() < Duration::from_secs(120), "deploy hung: {}", progress.log);
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn get(port: u16) -> String {
    use std::io::Read;
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(s, "GET / HTTP/1.0\r\n\r\n").unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    out.split("\r\n\r\n").nth(1).unwrap_or("").to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn node_deploy_switch_rollback_env_remove() {
    let (_d, agent, host) = setup();
    let p = port_base();
    let spec = node_spec("shop", p, "node server.js");
    sites::apply_site(agent.host.as_ref(), &agent.paths, &spec).unwrap();
    let home = agent.paths.home_root.join("np_shop");
    assert!(home.join("shared/.env").exists());
    assert!(std::fs::read_to_string(agent.paths.nginx_conf_dir.join("np-shop.conf")).unwrap().contains(&format!("proxy_pass http://127.0.0.1:{p};")));

    // env before first deploy
    let r = handle(AgentCommand::SetEnv { name: "shop".into(), vars: vec![("GREETING".into(), "hi \"there\"".into())] }, &agent).await;
    assert!(matches!(r, AgentResponse::Done { .. }), "{r:?}");

    // v1, zipped GitHub-style inside a top folder
    let up = make_zip(&agent.paths, &[("server.js", SERVER_JS), ("version.txt", "v1")], Some("shop-main"));
    let (r1, log) = deploy(&agent, "shop", up).await;
    assert_eq!(r1.state, ReleaseState::Ok, "{log}");
    assert!(log.contains("==> Health check"), "{log}");
    let body = get(p);
    assert!(body.contains("\"v\":\"v1\""), "{body}");
    assert!(body.contains("hi \\\"there\\\""), "{body}");
    assert!(body.contains("\"installed\":true"), "{body}");
    assert!(std::fs::read_link(home.join("current")).unwrap().ends_with(&r1.id));
    assert!(home.join("releases").join(&r1.id).join(".env").exists());

    // v2 goes to slot b, nginx switches, slot a stops
    let up = make_zip(&agent.paths, &[("server.js", SERVER_JS), ("version.txt", "v2")], None);
    let (r2, log) = deploy(&agent, "shop", up).await;
    assert_eq!(r2.state, ReleaseState::Ok, "{log}");
    assert!(get(p + 1).contains("\"v\":\"v2\""));
    assert!(std::net::TcpStream::connect(("127.0.0.1", p)).is_err(), "old slot still running");
    assert!(std::fs::read_to_string(agent.paths.nginx_conf_dir.join("np-shop.conf")).unwrap().contains(&format!("127.0.0.1:{};", p + 1)));
    let rel = apps::list_releases(&agent.paths, "shop").unwrap();
    assert_eq!(rel.iter().filter(|r| r.live).count(), 1);
    assert!(rel[0].live && rel[0].id == r2.id);

    // a broken release fails the health check and leaves v2 serving
    let up = make_zip(&agent.paths, &[("server.js", "process.exit(1)"), ("version.txt", "v3")], None);
    let (r3, log) = deploy(&agent, "shop", up).await;
    assert_eq!(r3.state, ReleaseState::Failed, "{log}");
    assert!(r3.message.contains("stopped"), "{}", r3.message);
    assert!(get(p + 1).contains("\"v\":\"v2\""));
    assert!(!home.join("releases").join(&r3.id).exists());

    // rollback to v1
    let r = handle(AgentCommand::Rollback { name: "shop".into(), release: r1.id.clone() }, &agent).await;
    assert!(matches!(r, AgentResponse::Done { .. }), "{r:?}");
    assert!(get(p).contains("\"v\":\"v1\""));
    let r = handle(AgentCommand::Rollback { name: "shop".into(), release: r3.id.clone() }, &agent).await;
    assert!(matches!(r, AgentResponse::Error { .. }), "failed release must not be restorable");

    // delete: never the live one; an old good one and a failed one go for good
    let del = |id: &str| AgentCommand::DeleteRelease { name: "shop".into(), release: id.into() };
    let r = handle(del(&r1.id), &agent).await;
    assert!(matches!(&r, AgentResponse::Error { message } if message.contains("live")), "{r:?}");
    assert!(home.join("releases").join(&r1.id).exists());
    assert!(home.join("releases").join(&r2.id).exists());
    let r = handle(del(&r2.id), &agent).await;
    assert!(matches!(r, AgentResponse::Done { .. }), "{r:?}");
    assert!(!home.join("releases").join(&r2.id).exists());
    let r = handle(del(&r3.id), &agent).await;
    assert!(matches!(r, AgentResponse::Done { .. }), "{r:?}");
    let AgentResponse::Releases { releases } = handle(AgentCommand::ListReleases { name: "shop".into() }, &agent).await else { panic!() };
    assert!(releases.iter().all(|x| x.id != r2.id && x.id != r3.id), "{releases:?}");
    let r = handle(AgentCommand::Rollback { name: "shop".into(), release: r2.id.clone() }, &agent).await;
    assert!(matches!(r, AgentResponse::Error { .. }), "a deleted release cannot be restored");
    let r = handle(del("../x"), &agent).await;
    assert!(matches!(r, AgentResponse::Error { .. }), "{r:?}");
    assert!(get(p).contains("\"v\":\"v1\""), "the live app keeps running");

    // status, stop, start, logs
    let AgentResponse::App { app } = handle(AgentCommand::AppStatus { name: "shop".into() }, &agent).await else { panic!() };
    assert_eq!(app.state, ServiceState::Active);
    assert_eq!(app.port, Some(p));
    handle(AgentCommand::AppControl { name: "shop".into(), action: AppAction::Stop }, &agent).await;
    let AgentResponse::App { app } = handle(AgentCommand::AppStatus { name: "shop".into() }, &agent).await else { panic!() };
    assert_eq!(app.state, ServiceState::Inactive);
    handle(AgentCommand::AppControl { name: "shop".into(), action: AppAction::Start }, &agent).await;
    let t = Instant::now();
    while std::net::TcpStream::connect(("127.0.0.1", p)).is_err() && t.elapsed() < Duration::from_secs(10) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(get(p).contains("v1"));
    let AgentResponse::Logs { .. } = handle(AgentCommand::AppLogs { name: "shop".into(), lines: 50 }, &agent).await else { panic!() };

    // limits: drop-in rewritten and applied to the running unit without a restart
    let mut s2 = sites::load_specs(&agent.paths).into_iter().find(|s| s.name == "shop").unwrap();
    let mut l = nanopanel_core::limits::ResourceLimits::preset(nanopanel_core::limits::Preset::Tiny);
    l.memory_mb = 128;
    s2.limits = Some(l);
    sites::apply_site(agent.host.as_ref(), &agent.paths, &s2).unwrap();
    let d = std::fs::read_to_string(agent.paths.systemd_dir.join("np-shop-a.service.d/50-limits.conf")).unwrap();
    assert!(d.contains("MemoryMax=128M"), "{d}");
    let calls = host.calls.lock().unwrap().clone();
    assert!(calls.iter().any(|c| c.starts_with("Systemctl set-property --runtime np-shop-a.service MemoryMax=128M")), "{calls:?}");
    let AgentResponse::Usage { usage } = handle(AgentCommand::ResourceUsage { name: "shop".into(), refresh_disk: true }, &agent).await else { panic!() };
    assert_eq!(usage.source, "processes");
    assert!(usage.disk_bytes.unwrap() > 0);
    assert!(usage.memory_bytes > 0);

    // env change restarts the app
    let r = handle(AgentCommand::SetEnv { name: "shop".into(), vars: vec![("GREETING".into(), "hello".into())] }, &agent).await;
    assert!(matches!(&r, AgentResponse::Done { message } if message.contains("restarted")), "{r:?}");
    let t = Instant::now();
    loop {
        if let Ok(b) = std::panic::catch_unwind(|| get(p)) {
            if b.contains("\"greeting\":\"hello\"") {
                break;
            }
        }
        assert!(t.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let AgentResponse::Env { vars } = handle(AgentCommand::GetEnv { name: "shop".into() }, &agent).await else { panic!() };
    assert_eq!(vars, vec![("GREETING".to_string(), "hello".to_string())]);

    // remove stops everything
    let r = handle(AgentCommand::RemoveSite { name: "shop".into() }, &agent).await;
    assert!(matches!(r, AgentResponse::Done { .. }), "{r:?}");
    assert!(!agent.paths.systemd_dir.join("np-shop-a.service").exists());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(std::net::TcpStream::connect(("127.0.0.1", p)).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn node_bot_runs_without_a_port() {
    let (_d, agent, _host) = setup();
    let mut spec = node_spec("nbot", 29980, "node bot.js");
    spec.kind = SiteKind::Bot;
    spec.domains = vec![];
    spec.app.as_mut().unwrap().install_cmd = String::new();
    spec.app.as_mut().unwrap().health_path = "/".into();
    sites::apply_site(agent.host.as_ref(), &agent.paths, &spec).unwrap();
    assert!(!agent.paths.nginx_conf_dir.join("np-nbot.conf").exists(), "bots have no web config");
    let bot = "console.log('node bot online', process.version);\nsetInterval(() => {}, 1000);\n";
    let up = make_zip(&agent.paths, &[("bot.js", bot)], None);
    let (r, log) = deploy(&agent, "nbot", up).await;
    assert_eq!(r.state, ReleaseState::Ok, "{log}");
    assert!(log.contains("Running after 5 seconds"), "{log}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let AgentResponse::Logs { text } = handle(AgentCommand::AppLogs { name: "nbot".into(), lines: 50 }, &agent).await else { panic!() };
    assert!(text.contains("node bot online"), "{text}");
    let unit = std::fs::read_to_string(agent.paths.systemd_dir.join("np-nbot-a.service")).unwrap();
    assert!(!unit.contains("PORT=") && unit.contains("NODE_ENV=production"), "{unit}");
}

#[tokio::test(flavor = "multi_thread")]
async fn python_bot_runs_in_venv() {
    if !std::path::Path::new("/usr/bin/python3").exists() {
        return;
    }
    let (_d, agent, _host) = setup();
    let spec = SiteSpec {
        name: "bot1".into(),
        kind: SiteKind::Bot,
        domains: vec![],
        www_redirect: false,
        php: None,
        upload_mb: 64,
        max_exec_secs: 60, php_memory_mb: 256,
        ssl: false,
        app: Some(AppSpec {
            node: None,
            install_cmd: String::new(),
            build_cmd: String::new(),
            start_cmd: "python bot.py".into(),
            port_a: 29990,
            port_b: 29991,
            health_path: "/".into(),
            worker_cmd: String::new(),
            scheduler_cmd: String::new(),
            active: Slot::A,
        }),
        limits: None,
        container: None,
    };
    sites::apply_site(agent.host.as_ref(), &agent.paths, &spec).unwrap();
    let dropin = std::fs::read_to_string(agent.paths.systemd_dir.join("np-bot1-a.service.d/50-limits.conf")).unwrap();
    assert!(dropin.contains("MemoryMax=256M"), "bots default to Tiny: {dropin}");
    assert!(!agent.paths.nginx_conf_dir.join("np-bot1.conf").exists(), "bots have no web config");
    let bot = "import sys, time\nprint('bot started from', sys.prefix, flush=True)\nwhile True:\n    time.sleep(1)\n";
    let up = make_zip(&agent.paths, &[("bot.py", bot)], None);
    let (r, log) = deploy(&agent, "bot1", up).await;
    assert_eq!(r.state, ReleaseState::Ok, "{log}");
    assert!(log.contains("Running after 5 seconds"));
    tokio::time::sleep(Duration::from_millis(500)).await;
    let AgentResponse::Logs { text } = handle(AgentCommand::AppLogs { name: "bot1".into(), lines: 50 }, &agent).await else { panic!() };
    assert!(text.contains("bot started from") && text.contains(".venv"), "{text}");

    // a second deploy replaces the bot in the same slot (never two at once)
    let up = make_zip(&agent.paths, &[("bot.py", bot)], None);
    let (r2, log) = deploy(&agent, "bot1", up).await;
    assert_eq!(r2.state, ReleaseState::Ok, "{log}");
    assert!(log.contains("Stopping the running bot"));
    let s = sites::load_specs(&agent.paths).into_iter().find(|s| s.name == "bot1").unwrap();
    assert_eq!(s.app.unwrap().active, Slot::A);
}

#[test]
fn unzip_rejects_unsafe_archives() {
    let d = tempfile::tempdir().unwrap();
    let paths = temp_paths(d.path(), false);
    let h = FakeHost::with_paths(false, &paths);
    let dest = d.path().join("out");
    std::fs::create_dir(&dest).unwrap();
    let write = |entries: &dyn Fn(&mut zip::ZipWriter<std::fs::File>)| {
        let p = d.path().join("t.zip");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
        entries(&mut z);
        z.finish().unwrap();
        p
    };
    let o = zip::write::SimpleFileOptions::default();
    let p = write(&|z| {
        z.start_file("../evil.txt", o).unwrap();
        z.write_all(b"x").unwrap();
    });
    assert!(apps::unzip(&h, &p, &dest, 0, 0).is_err());
    assert!(!d.path().join("evil.txt").exists());
    let p = write(&|z| {
        z.add_symlink("link", "/etc/passwd", o).unwrap();
    });
    assert!(apps::unzip(&h, &p, &dest, 0, 0).unwrap_err().contains("symlink"));
    let p = write(&|z| {
        z.start_file("/abs.txt", o).unwrap();
        z.write_all(b"x").unwrap();
    });
    // absolute names are made relative or rejected, never written outside
    let _ = apps::unzip(&h, &p, &dest, 0, 0);
    assert!(!std::path::Path::new("/abs.txt").exists());
    std::fs::write(d.path().join("t.zip"), b"not a zip").unwrap();
    assert!(apps::unzip(&h, &d.path().join("t.zip"), &dest, 0, 0).unwrap_err().contains("zip"));
}

// ---------------------------------------------------------------- Rust apps

fn rust_spec(name: &str, port: u16, worker: &str) -> SiteSpec {
    let mut s = node_spec(name, port, "./laravel-store serve --port {port}");
    s.kind = SiteKind::Rust;
    let a = s.app.as_mut().unwrap();
    a.node = None;
    a.install_cmd = String::new();
    a.health_path = "/".into();
    a.worker_cmd = worker.into();
    s
}

/// A stand-in for a compiled program: a `#!` script that serves HTTP on
/// SERVER_PORT, or (as `queue:work`) writes a marker and keeps running.
const FAKE_BIN: &str = r#"#!/usr/bin/python3
import os, sys, time, http.server
if len(sys.argv) > 1 and sys.argv[1] in ("queue:work", "schedule:work"):
    open("worker.ran", "a").write(os.environ.get("GREETING", "") + "\n")
    while True:
        time.sleep(1)
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = ("host=" + os.environ["SERVER_HOST"] + " port=" + os.environ["SERVER_PORT"] + " v=" + open("version.txt").read().strip()).encode()
        self.send_response(200)
        self.end_headers()
        self.wfile.write(body)
    def log_message(self, *a):
        pass
http.server.HTTPServer((os.environ["SERVER_HOST"], int(os.environ["SERVER_PORT"])), H).serve_forever()
"#;

#[tokio::test(flavor = "multi_thread")]
async fn rust_app_runs_binary_with_queue_worker() {
    if !std::path::Path::new("/usr/bin/python3").exists() {
        return;
    }
    let (_d, agent, _host) = setup();
    let p = port_base() + 6;
    let spec = rust_spec("rshop", p, "./laravel-store queue:work");
    sites::apply_site(agent.host.as_ref(), &agent.paths, &spec).unwrap();
    assert!(std::fs::read_to_string(agent.paths.nginx_conf_dir.join("np-rshop.conf")).unwrap().contains(&format!("proxy_pass http://127.0.0.1:{p};")));
    handle(AgentCommand::SetEnv { name: "rshop".into(), vars: vec![("GREETING".into(), "one".into())] }, &agent).await;

    // the zip has no executable bit (made on Windows): the agent must fix that
    let up = make_zip(&agent.paths, &[("laravel-store", FAKE_BIN), ("version.txt", "v1")], None);
    let (r1, log) = deploy(&agent, "rshop", up).await;
    assert_eq!(r1.state, ReleaseState::Ok, "{log}");
    assert!(log.contains("Rust app"), "{log}");
    assert!(log.contains("==> Worker") && log.contains("The worker is running"), "{log}");
    let body = get(p);
    assert!(body.contains(&format!("host=127.0.0.1 port={p} v=v1")), "{body}");
    use std::os::unix::fs::PermissionsExt;
    let rel = agent.paths.home_root.join("np_rshop/releases").join(&r1.id);
    assert!(std::fs::metadata(rel.join("laravel-store")).unwrap().permissions().mode() & 0o100 != 0);

    // the worker is its own unit, pointing at this release
    let wu = std::fs::read_to_string(agent.paths.systemd_dir.join("np-rshop-worker.service")).unwrap();
    assert!(wu.contains(&format!("/releases/{}/laravel-store\" \"queue:work\"", r1.id)), "{wu}");
    assert!(std::fs::read_to_string(agent.paths.systemd_dir.join("np-rshop-worker.service.d/50-limits.conf")).unwrap().contains("MemoryMax"));
    let t = Instant::now();
    while !rel.join("worker.ran").exists() {
        assert!(t.elapsed() < Duration::from_secs(10), "worker never ran");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(std::fs::read_to_string(rel.join("worker.ran")).unwrap().trim(), "one");
    let AgentResponse::App { app } = handle(AgentCommand::AppStatus { name: "rshop".into() }, &agent).await else { panic!() };
    assert_eq!(app.state, ServiceState::Active);
    assert_eq!(app.worker, Some(ServiceState::Active));

    // SERVER_PORT / SERVER_HOST are set by the panel
    let r = handle(AgentCommand::SetEnv { name: "rshop".into(), vars: vec![("SERVER_PORT".into(), "80".into())] }, &agent).await;
    assert!(matches!(r, AgentResponse::Error { .. }), "{r:?}");

    // stop and start take the worker along
    handle(AgentCommand::AppControl { name: "rshop".into(), action: AppAction::Stop }, &agent).await;
    let AgentResponse::App { app } = handle(AgentCommand::AppStatus { name: "rshop".into() }, &agent).await else { panic!() };
    assert_eq!((app.state, app.worker), (ServiceState::Inactive, Some(ServiceState::Inactive)));
    handle(AgentCommand::AppControl { name: "rshop".into(), action: AppAction::Start }, &agent).await;
    let AgentResponse::App { app } = handle(AgentCommand::AppStatus { name: "rshop".into() }, &agent).await else { panic!() };
    assert_eq!(app.worker, Some(ServiceState::Active));

    // the next release moves the worker to the new folder
    let up = make_zip(&agent.paths, &[("laravel-store", FAKE_BIN), ("version.txt", "v2")], None);
    let (r2, log) = deploy(&agent, "rshop", up).await;
    assert_eq!(r2.state, ReleaseState::Ok, "{log}");
    assert!(get(p + 1).contains("v=v2"));
    let wu = std::fs::read_to_string(agent.paths.systemd_dir.join("np-rshop-worker.service")).unwrap();
    assert!(wu.contains(&format!("/releases/{}/", r2.id)) && !wu.contains(&r1.id), "{wu}");

    // a spec without a worker removes the unit on the next deploy
    let mut s2 = sites::load_specs(&agent.paths).into_iter().find(|s| s.name == "rshop").unwrap();
    s2.app.as_mut().unwrap().worker_cmd = String::new();
    sites::apply_site(agent.host.as_ref(), &agent.paths, &s2).unwrap();
    let up = make_zip(&agent.paths, &[("laravel-store", FAKE_BIN), ("version.txt", "v3")], None);
    let (r3, log) = deploy(&agent, "rshop", up).await;
    assert_eq!(r3.state, ReleaseState::Ok, "{log}");
    assert!(!agent.paths.systemd_dir.join("np-rshop-worker.service").exists());
    let AgentResponse::App { app } = handle(AgentCommand::AppStatus { name: "rshop".into() }, &agent).await else { panic!() };
    assert_eq!(app.worker, None);

    // removing the site removes the worker unit too
    let r = handle(AgentCommand::RemoveSite { name: "rshop".into() }, &agent).await;
    assert!(matches!(r, AgentResponse::Done { .. }), "{r:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn rust_deploy_rejects_wrong_programs() {
    let (_d, agent, _host) = setup();
    let p = port_base() + 8;
    sites::apply_site(agent.host.as_ref(), &agent.paths, &rust_spec("rbad", p, "")).unwrap();
    // a Windows build
    let up = make_zip(&agent.paths, &[("laravel-store", "MZ\u{90} this is an exe")], None);
    let (r, log) = deploy(&agent, "rbad", up).await;
    assert_eq!(r.state, ReleaseState::Failed, "{log}");
    assert!(log.contains("Windows program"), "{log}");
    // not a program at all
    let up = make_zip(&agent.paths, &[("laravel-store", "just some text")], None);
    let (r, log) = deploy(&agent, "rbad", up).await;
    assert_eq!(r.state, ReleaseState::Failed, "{log}");
    assert!(log.contains("not a Linux program"), "{log}");
    // the program is missing from the zip
    let up = make_zip(&agent.paths, &[("readme.txt", "hi")], None);
    let (r, log) = deploy(&agent, "rbad", up).await;
    assert_eq!(r.state, ReleaseState::Failed, "{log}");
    assert!(log.contains("was not found in the upload"), "{log}");
    // nothing was started, nginx still has no live release
    assert!(!agent.paths.systemd_dir.join("np-rbad-worker.service").exists());
}

#[test]
fn program_header_checks() {
    use nanopanel_root_agent::apps::check_program_header as chk;
    let mut elf = vec![0x7f, b'E', b'L', b'F'];
    elf.resize(20, 0);
    let (good, other) = if cfg!(target_arch = "aarch64") { (0xB7u8, 0x3Eu8) } else { (0x3Eu8, 0xB7u8) };
    elf[18] = good;
    assert!(chk(&elf, "./app").is_ok());
    elf[18] = other;
    assert!(chk(&elf, "./app").unwrap_err().contains("another CPU"));
    assert!(chk(b"#!/bin/sh\necho", "./start.sh").is_ok());
    assert!(chk(b"MZ\x90\x00", "./app.exe").unwrap_err().contains("Windows"));
    assert!(chk(&[0xCF, 0xFA, 0xED, 0xFE, 0, 0], "./app").unwrap_err().contains("macOS"));
    assert!(chk(b"", "./app").is_err());
    assert!(chk(b"\x7fELF", "./app").is_err(), "a truncated header is refused");
}

// ------------------------------------------------ Rust: build on the server

#[test]
fn rust_download_and_memory_rules() {
    let (file, url) = apps::rust_download("1.100.1", "x86_64-unknown-linux-gnu").unwrap();
    assert_eq!(file, "rust-1.100.1-x86_64-unknown-linux-gnu.tar.xz");
    assert_eq!(url, "https://static.rust-lang.org/dist/rust-1.100.1-x86_64-unknown-linux-gnu.tar.xz");
    for bad in ["1.0/../x", "", "a b", "1.0;id"] {
        assert!(apps::rust_download(bad, "x86_64-unknown-linux-gnu").is_err(), "{bad:?}");
        assert!(apps::rust_download("1.100.1", bad).is_err(), "{bad:?}");
    }
    let info = "MemTotal: 4000000 kB\nMemAvailable: 1048576 kB\nSwapFree: 1048576 kB\n";
    assert_eq!(apps::free_memory_mb(info), Some(2048));
    assert!(apps::check_build_memory(info, 2048).is_ok());
    let err = apps::check_build_memory(info, 4096).unwrap_err();
    assert!(err.contains("2048 MB free") && err.contains("4096 MB needed") && err.contains("swap"), "{err}");
    // no readable meminfo: do not block
    assert!(apps::check_build_memory("", 4096).is_ok());
}

/// A stand-in for the real Rust toolchain: `cargo install --path . --root . --locked`
/// copies prog.py to bin/laravel-store and leaves a mark in CARGO_TARGET_DIR.
fn fake_toolchain(paths: &Paths) {
    use std::os::unix::fs::PermissionsExt;
    let bin = paths.runtimes.join("rust/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let cargo = "#!/bin/sh\n[ \"$1\" = install ] || exit 2\nif [ -f link.flag ]; then mkdir -p bin && ln -s /bin/sh bin/laravel-store; else mkdir -p bin && cp prog.py bin/laravel-store && chmod +x bin/laravel-store || exit 3; fi\nmkdir -p \"$CARGO_TARGET_DIR\" && echo \"$CARGO_HOME\" > \"$CARGO_TARGET_DIR/built\"\n";
    for (n, body) in [("cargo", cargo), ("rustc", "#!/bin/sh\n")] {
        std::fs::write(bin.join(n), body).unwrap();
        std::fs::set_permissions(bin.join(n), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn rust_builds_on_the_server_with_worker_and_scheduler() {
    if !std::path::Path::new("/usr/bin/python3").exists() || !std::path::Path::new("/usr/bin/cc").exists() {
        return;
    }
    std::env::set_var("NANOPANEL_MIN_BUILD_MB", "1");
    let (_d, agent, _host) = setup();
    fake_toolchain(&agent.paths);
    let p = port_base() + 10;
    let mut spec = rust_spec("rsrc", p, "./bin/laravel-store queue:work");
    {
        let a = spec.app.as_mut().unwrap();
        a.build_cmd = "cargo install --path . --root . --locked".into();
        a.start_cmd = "./bin/laravel-store serve --port {port}".into();
        a.scheduler_cmd = "./bin/laravel-store schedule:work".into();
    }
    sites::apply_site(agent.host.as_ref(), &agent.paths, &spec).unwrap();
    // the zip is a GitHub-style source tree: no program in it, only source
    let up = make_zip(&agent.paths, &[("prog.py", FAKE_BIN), ("version.txt", "v1"), ("Cargo.toml", "[package]\nname = \"laravel-store\"\n")], Some("repo-main"));
    let (r, log) = deploy(&agent, "rsrc", up).await;
    assert_eq!(r.state, ReleaseState::Ok, "{log}");
    assert!(log.contains("Rust toolchain is installed"), "{log}");
    assert!(log.contains("==> Build") && log.contains("$ cargo install --path . --root . --locked"), "{log}");
    assert!(log.contains("./bin/laravel-store was built"), "{log}");
    assert!(get(p).contains("v=v1"));
    // the crates and compiled files live in the site's home, not in the release
    let home = agent.paths.home_root.join("np_rsrc");
    let built = std::fs::read_to_string(home.join("shared/cargo-target/built")).unwrap();
    assert_eq!(built.trim(), home.join(".cargo").to_string_lossy());
    // worker and scheduler are separate services running the new program
    let AgentResponse::App { app } = handle(AgentCommand::AppStatus { name: "rsrc".into() }, &agent).await else { panic!() };
    assert_eq!((app.worker, app.scheduler), (Some(ServiceState::Active), Some(ServiceState::Active)));
    let su = std::fs::read_to_string(agent.paths.systemd_dir.join("np-rsrc-scheduler.service")).unwrap();
    assert!(su.contains("\"schedule:work\"") && su.contains("np-rsrc-scheduler"), "{su}");
    // stop takes both along
    handle(AgentCommand::AppControl { name: "rsrc".into(), action: AppAction::Stop }, &agent).await;
    let AgentResponse::App { app } = handle(AgentCommand::AppStatus { name: "rsrc".into() }, &agent).await else { panic!() };
    assert_eq!((app.worker, app.scheduler), (Some(ServiceState::Inactive), Some(ServiceState::Inactive)));
    handle(AgentCommand::AppControl { name: "rsrc".into(), action: AppAction::Start }, &agent).await;

    // a build that fails keeps the live release
    let up = make_zip(&agent.paths, &[("version.txt", "v2")], None);
    let (r2, log) = deploy(&agent, "rsrc", up).await;
    assert_eq!(r2.state, ReleaseState::Failed, "{log}");
    assert!(get(p).contains("v=v1"));
    // a build that leaves a link to a program outside the release is refused
    let up = make_zip(&agent.paths, &[("prog.py", FAKE_BIN), ("link.flag", "x"), ("version.txt", "v2b")], None);
    let (rl, log) = deploy(&agent, "rsrc", up).await;
    assert_eq!(rl.state, ReleaseState::Failed, "{log}");
    assert!(log.contains("points outside the release"), "{log}");
    assert!(get(p).contains("v=v1"));
    // a build that does not create the start program is named in plain words
    let mut s2 = sites::load_specs(&agent.paths).into_iter().find(|s| s.name == "rsrc").unwrap();
    s2.app.as_mut().unwrap().start_cmd = "./bin/other serve --port {port}".into();
    sites::apply_site(agent.host.as_ref(), &agent.paths, &s2).unwrap();
    let up = make_zip(&agent.paths, &[("prog.py", FAKE_BIN), ("version.txt", "v3")], None);
    let (r3, log) = deploy(&agent, "rsrc", up).await;
    assert_eq!(r3.state, ReleaseState::Failed, "{log}");
    assert!(log.contains("./bin/other was not created by the build"), "{log}");
    // the next deploy without a scheduler command removes that service
    let mut s3 = sites::load_specs(&agent.paths).into_iter().find(|s| s.name == "rsrc").unwrap();
    {
        let a = s3.app.as_mut().unwrap();
        a.start_cmd = "./bin/laravel-store serve --port {port}".into();
        a.scheduler_cmd = String::new();
    }
    sites::apply_site(agent.host.as_ref(), &agent.paths, &s3).unwrap();
    let up = make_zip(&agent.paths, &[("prog.py", FAKE_BIN), ("version.txt", "v4")], None);
    let (r4, log) = deploy(&agent, "rsrc", up).await;
    assert_eq!(r4.state, ReleaseState::Ok, "{log}");
    assert!(!agent.paths.systemd_dir.join("np-rsrc-scheduler.service").exists());
    handle(AgentCommand::RemoveSite { name: "rsrc".into() }, &agent).await;
    assert!(!agent.paths.systemd_dir.join("np-rsrc-worker.service").exists());
}
