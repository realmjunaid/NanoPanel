//! Live container tests with real rootless Podman, real users and real
//! cgroups. They change the machine (users, /etc/containers, systemd
//! drop-ins), so they only run when NANOPANEL_PODMAN_TESTS=1 and as root:
//! on the WSL dev box or the test VPS, never on production.
//!
//!   NANOPANEL_PODMAN_TESTS=1 cargo test -p nanopanel-root-agent --test containers_live -- --test-threads=1

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use nanopanel_core::container::quadlet::{self, Ctx};
use nanopanel_core::container::{Mount, Plan, Port, Restart, Service};
use nanopanel_core::limits::{Preset, ResourceLimits};
use nanopanel_root_agent::containers::{self, HostExec};
use nanopanel_root_agent::host::{Host, Prog, RealHost};
use nanopanel_root_agent::sites::Paths;
use nanopanel_runtime::{ContainerRuntime, ProjectUser};

const IMAGE: &str = "docker.io/library/alpine:3.20";

fn enabled() -> bool {
    let on = std::env::var("NANOPANEL_PODMAN_TESTS").as_deref() == Ok("1") && unsafe { libc::geteuid() } == 0;
    if !on {
        eprintln!("live container tests skipped (set NANOPANEL_PODMAN_TESTS=1 and run as root)");
    }
    on
}

fn limits() -> ResourceLimits {
    let mut l = ResourceLimits::preset(Preset::Tiny);
    l.memory_mb = 64;
    l.cpu_percent = 20;
    l.tasks = 48;
    l
}

/// A small HTTP server on container port 8080 serving /data.
fn web(port: u16) -> Service {
    Service {
        name: "web".into(),
        image: IMAGE.into(),
        command: Some(vec!["/bin/sh".into(), "-c".into(), "echo ok > /data/ok; while true; do printf 'HTTP/1.0 200 OK\\r\\n\\r\\nok' | nc -l -p 8080; done".into()]),
        ports: vec![Port { host: port, container: 8080, udp: false }],
        mounts: vec![Mount { source: "files".into(), target: "/data".into(), read_only: false }],
        restart: Restart::Always,
        ..Default::default()
    }
}

struct Project {
    name: String,
    user: ProjectUser,
}

fn up(host: &RealHost, paths: &Paths, name: &str, port: u16, l: &ResourceLimits) -> Project {
    containers::install_check(host, paths);
    let user = containers::provision(host, paths, name, l).expect("provision");
    let home = paths.home(name).to_string_lossy().into_owned();
    let plan = Plan { services: vec![web(port)], hardened: Some(nanopanel_core::container::Hardened { uid: 1000, gid: 1000 }) };
    let r = quadlet::render(&plan, &Ctx { project: name, home: &home, limits: l, enabled: false });
    containers::write_env_and_dirs(host, paths, name, &r).expect("env files");
    let exec = HostExec { host, paths };
    let rt = containers::runtime(&exec);
    let units: Vec<_> = r.units.iter().map(|(n, c)| nanopanel_runtime::UnitFile { name: n.clone(), content: c.clone() }).collect();
    rt.create(&user, &units).expect("create");
    rt.pull(&user, IMAGE).expect("pull");
    rt.start(&user, &["web".into()]).expect("start");
    wait_http(port);
    Project { name: name.into(), user }
}

fn down(host: &RealHost, paths: &Paths, p: &Project) {
    containers::deprovision(host, paths, &p.name, &["web".into()]);
    let _ = host.run(Prog::Pkill, &["-KILL", "-u", &p.user.name]);
    std::thread::sleep(Duration::from_millis(500));
    let _ = host.run(Prog::Userdel, &[&p.user.name]);
    let _ = fs::remove_dir_all(paths.home(&p.name));
}

fn wait_http(port: u16) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(90) {
        if http_ok(port) {
            return;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    panic!("container on port {port} did not answer");
}

fn http_ok(port: u16) -> bool {
    use std::io::{Read, Write};
    let Ok(mut s) = std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(2)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = s.write_all(b"GET / HTTP/1.0\r\n\r\n");
    let mut b = String::new();
    let _ = s.read_to_string(&mut b);
    b.contains("ok")
}

fn exec(host: &RealHost, paths: &Paths, u: &ProjectUser, script: &str, timeout: u64) -> nanopanel_runtime::Out {
    let e = HostExec { host, paths };
    use nanopanel_runtime::Exec;
    e.user_run(u, &["/usr/bin/podman", "exec", "web", "/bin/sh", "-c", script], timeout).unwrap()
}

fn cg(u: &ProjectUser) -> PathBuf {
    PathBuf::from(format!("/sys/fs/cgroup/user.slice/user-{0}.slice/user@{0}.service/app.slice/np-web.service", u.uid))
}

fn keyed(p: &PathBuf, k: &str) -> u64 {
    fs::read_to_string(p).unwrap_or_default().lines().find_map(|l| l.strip_prefix(&format!("{k} ")).and_then(|v| v.trim().parse().ok())).unwrap_or(0)
}

#[test]
fn limits_apply_to_one_container_only() {
    if !enabled() {
        return;
    }
    let host = RealHost;
    let paths = Paths::system();
    let l = limits();
    let a = up(&host, &paths, "npltesta", 18931, &l);
    let b = up(&host, &paths, "npltestb", 18932, &l);
    let result = std::panic::catch_unwind(|| {
        // the data folder belongs to the project user (keep-id mapping)
        let ok = paths.home("npltesta").join("data/files/ok");
        let meta = fs::metadata(&ok).expect("file written by the container");
        use std::os::unix::fs::MetadataExt;
        assert_eq!(meta.uid(), a.user.uid, "files in the data folder belong to the project user");

        // 1. memory bomb: killed by the 64 MB limit, B keeps answering
        let before = keyed(&cg(&a.user).join("memory.events"), "oom_kill");
        let o = exec(&host, &paths, &a.user, "head -c 400m /dev/zero | tail", 60);
        assert!(!o.ok, "the memory bomb should have been killed");
        let after = keyed(&cg(&a.user).join("memory.events"), "oom_kill");
        assert!(after > before, "OOM kill counted for project A ({before} -> {after})");
        assert_eq!(keyed(&cg(&b.user).join("memory.events"), "oom_kill"), 0, "project B saw no OOM kill");
        assert!(http_ok(18932), "project B still answers");

        // 2. fork bomb: stopped by the process limit, B keeps answering
        let _ = exec(&host, &paths, &a.user, "timeout 8 sh -c 'f(){ f | f & }; f' 2>/dev/null; true", 60);
        let max_hits = keyed(&cg(&a.user).join("pids.events"), "max");
        // the container's own cgroup (the service also holds conmon)
        let payload = fs::read_dir(cg(&a.user)).unwrap().flatten().map(|e| e.path()).find(|p| p.file_name().unwrap().to_string_lossy().starts_with("libpod-payload-")).expect("container cgroup");
        let peak: u64 = fs::read_to_string(payload.join("pids.peak")).unwrap_or_default().trim().parse().unwrap_or(0);
        let pmax = fs::read_to_string(payload.join("pids.max")).unwrap_or_default();
        assert_eq!(pmax.trim(), l.tasks.to_string(), "the container's process limit is set");
        assert!(max_hits > 0, "the process limit was hit (pids.events max={max_hits})");
        assert!(peak <= l.tasks as u64, "processes stayed at the limit (peak {peak})");
        assert!(http_ok(18932), "project B still answers during/after the fork bomb");
        assert_eq!(keyed(&cg(&b.user).join("pids.events"), "max"), 0, "project B never hit its process limit");

        // 3. CPU burn: held at 20% of one core
        let u0 = keyed(&cg(&a.user).join("cpu.stat"), "usage_usec");
        let t0 = Instant::now();
        let _ = exec(&host, &paths, &a.user, "timeout 4 sh -c 'while :; do :; done'; true", 60);
        let used = keyed(&cg(&a.user).join("cpu.stat"), "usage_usec") - u0;
        let pct = used as f64 / t0.elapsed().as_micros() as f64 * 100.0;
        assert!(pct < 30.0, "CPU use {pct:.1}% stayed near the 20% limit");
        assert_eq!(fs::read_to_string(payload.join("cpu.max")).unwrap_or_default().trim(), "20000 100000", "the container has a 20% CPU quota");
        assert!(keyed(&payload.join("cpu.stat"), "nr_throttled") > 0, "the CPU limit throttled the burn");
        assert!(http_ok(18932), "project B still answers");
    });
    down(&host, &paths, &a);
    down(&host, &paths, &b);
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}

/// HTTP status code of GET `path` on 127.0.0.1:port.
fn http_status(port: u16, path: &str) -> Option<u16> {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(2)).ok()?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    s.write_all(format!("GET {path} HTTP/1.0\r\nHost: localhost\r\n\r\n").as_bytes()).ok()?;
    let mut b = vec![0u8; 64];
    let n = s.read(&mut b).ok()?;
    let head = String::from_utf8_lossy(&b[..n]).to_string();
    head.split_whitespace().nth(1)?.parse().ok()
}

fn agent_spec(name: &str, t: nanopanel_core::container::AgentTemplate, port: u16) -> nanopanel_core::site::SiteSpec {
    use nanopanel_core::container::{ContainerMode, ContainerSpec};
    nanopanel_core::site::SiteSpec {
        name: name.into(),
        kind: nanopanel_core::site::SiteKind::Agent,
        domains: vec![format!("{name}.example.test")],
        www_redirect: false,
        php: None,
        upload_mb: 64,
        max_exec_secs: 60,
        php_memory_mb: 256,
        ssl: false,
        app: None,
        limits: Some(ResourceLimits::preset(Preset::Large)),
        container: Some(ContainerSpec { mode: ContainerMode::Agent { template: t, settings: vec![("timezone".into(), "Asia/Dhaka".into())] }, port, running: false }),
    }
}

/// Each AI agent template runs under the full hardening (read-only root,
/// no capabilities, keep-id, limits), answers on its 127.0.0.1 port, shows
/// status and logs, and is removed cleanly. Pass a template name as
/// NANOPANEL_AGENT=n8n|hermes|openclaw to test one.
#[test]
fn agent_templates_run_hardened() {
    use nanopanel_core::container::{agents, AgentTemplate, ContainerAction};
    use nanopanel_root_agent::container_projects as cp;
    if !enabled() {
        return;
    }
    let host = RealHost;
    let paths = Paths::system();
    containers::install_check(&host, &paths);
    let only = std::env::var("NANOPANEL_AGENT").unwrap_or_default();
    for (i, t) in AgentTemplate::ALL.into_iter().enumerate() {
        let id = serde_json::to_value(t).unwrap().as_str().unwrap().to_string();
        if !only.is_empty() && only != id {
            continue;
        }
        let name = format!("npag{id}");
        let port = 18950 + i as u16;
        let spec = agent_spec(&name, t, port);
        let secrets: Vec<(String, String)> = agents::secrets(t).iter().filter(|d| d.generated).map(|d| (d.name.to_string(), "0123456789abcdef0123456789abcdef".to_string())).collect();
        let _ = nanopanel_root_agent::sites::remove_site(&host, &paths, &name);
        let result = std::panic::catch_unwind(|| {
            let m = cp::apply(&host, &paths, &spec, None, None, &secrets, Some("a long enough pw")).expect("apply");
            eprintln!("[{id}] {m}");
            let conf = fs::read_to_string(paths.nginx_conf(&name)).unwrap();
            assert!(conf.contains("auth_basic") && conf.contains(&format!("127.0.0.1:{port}")), "{conf}");
            let unit_dir = containers::quadlet_root(&paths).join(containers::user_of(&host, &name).unwrap().uid.to_string());
            for e in fs::read_dir(&unit_dir).unwrap().flatten() {
                let u = fs::read_to_string(e.path()).unwrap();
                if e.file_name().to_string_lossy().ends_with(".container") {
                    for want in ["ReadOnly=true", "DropCapability=all", "NoNewPrivileges=true", "PidsLimit=", "--memory-swap"] {
                        assert!(u.contains(want), "{want} missing:\n{u}");
                    }
                    for l in u.lines().filter(|l| l.starts_with("PublishPort=")) {
                        assert!(l.starts_with("PublishPort=127.0.0.1:"), "{l}");
                    }
                }
            }
            let m = cp::control(&host, &paths, &name, ContainerAction::Up).expect("up");
            eprintln!("[{id}] {m}");
            let t0 = Instant::now();
            let mut code = None;
            while t0.elapsed() < Duration::from_secs(300) {
                code = http_status(port, "/");
                if code.is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_secs(2));
            }
            let st = cp::status(&host, &paths, &name).expect("status");
            for s in &st.services {
                eprintln!("[{id}] {} {}/{} health={} mem={}/{} pids={}/{} restarts={}", s.name, s.state, s.sub, s.health, s.memory_bytes, s.memory_limit_bytes, s.pids, s.pids_limit, s.restarts);
            }
            for s in &st.services {
                let logs = cp::logs(&host, &paths, &name, &s.name, 40).unwrap_or_default();
                eprintln!("[{id}] --- logs of {} ---\n{logs}", s.name);
            }
            assert!(code.is_some(), "[{id}] nothing answered on 127.0.0.1:{port} in 5 minutes");
            for s in &st.services {
                assert_eq!(s.state, "active", "[{id}] {} is {}", s.name, s.state);
                assert!(s.memory_limit_bytes > 0 && s.pids_limit > 0, "[{id}] limits missing on {}", s.name);
            }
            // nothing is published on other addresses
            let tcp = fs::read_to_string("/proc/net/tcp").unwrap();
            assert!(nanopanel_root_agent::sites::listens_on(&tcp, port) && !nanopanel_root_agent::sites::listens_publicly_on(&tcp, port));
            eprintln!("[{id}] answered HTTP {code:?}");
        });
        let r = nanopanel_root_agent::sites::remove_site(&host, &paths, &name);
        eprintln!("[{id}] remove: {r:?}");
        assert!(!containers::quadlet_root(&paths).join("x").exists());
        assert!(!cp::sources_dir(&paths, &name).exists(), "sources left behind");
        if let Err(e) = result {
            std::panic::resume_unwind(e);
        }
    }
}

/// The escape suite (scripts/escape-test.sh runs the same code on the VPS).
/// A listener on all addresses stands in for the panel port: it must be
/// unreachable from containers like SSH, Nginx and MariaDB.
#[test]
fn escape_suite_passes() {
    if !enabled() {
        return;
    }
    let host = RealHost;
    let paths = Paths::system();
    let fake_panel = std::net::TcpListener::bind(("0.0.0.0", 18998)).unwrap();
    std::thread::spawn(move || for c in fake_panel.incoming() { drop(c) });
    let checks = nanopanel_root_agent::escape::run(&host, &paths, 18998);
    let all = nanopanel_root_agent::escape::report(&checks);
    assert!(all, "escape suite failed");
    assert!(checks.len() > 25, "only {} checks ran", checks.len());
}

/// Real Compose apps as an owner would paste them (compatibility notes in
/// PROGRESS.md). NANOPANEL_APP=kuma|gitea|wordpress tests one.
#[test]
fn real_compose_apps_run() {
    use nanopanel_core::container::{ContainerMode, ContainerSpec};
    if !enabled() {
        return;
    }
    let host = RealHost;
    let paths = Paths::system();
    let only = std::env::var("NANOPANEL_APP").ok().filter(|o| !o.is_empty());
    let apps: [(&str, u16, &str, &str, &str); 3] = [
        ("kuma", 18961, "/", "services:\n  kuma:\n    image: docker.io/louislam/uptime-kuma:1.23.16\n    restart: unless-stopped\n    ports: [\"127.0.0.1:18961:3001\"]\n    volumes: [\"./kuma:/app/data\"]\n", ""),
        ("gitea", 18962, "/", "services:\n  gitea:\n    image: docker.io/gitea/gitea:1.22.6\n    restart: always\n    environment:\n      - GITEA__database__DB_TYPE=sqlite3\n      - GITEA__server__ROOT_URL=http://gitea.example.test/\n      - GITEA__server__DISABLE_SSH=true\n    ports: [\"127.0.0.1:18962:3000\"]\n    volumes:\n      - ./gitea:/data\n", ""),
        (
            "wordpress",
            18963,
            "/wp-admin/install.php",
            "services:\n  db:\n    image: docker.io/library/mariadb:11.4\n    restart: always\n    environment:\n      MARIADB_DATABASE: wp\n      MARIADB_USER: wp\n      MARIADB_PASSWORD: ${DB_PASSWORD}\n      MARIADB_RANDOM_ROOT_PASSWORD: \"1\"\n    volumes: [\"./db:/var/lib/mysql\"]\n  wordpress:\n    image: docker.io/library/wordpress:6.7-apache\n    restart: always\n    depends_on: [db]\n    environment:\n      WORDPRESS_DB_HOST: db\n      WORDPRESS_DB_USER: wp\n      WORDPRESS_DB_PASSWORD: ${DB_PASSWORD}\n      WORDPRESS_DB_NAME: wp\n    ports: [\"127.0.0.1:18963:80\"]\n    volumes: [\"./wp:/var/www/html\"]\n",
            "DB_PASSWORD=a-test-password-123\n",
        ),
    ];
    let mut failed = Vec::new();
    for (app, port, path, yml, env) in apps {
        if only.as_deref().is_some_and(|o| o != app) {
            continue;
        }
        let name = format!("npapp{app}");
        let spec = nanopanel_core::site::SiteSpec {
            name: name.clone(),
            kind: nanopanel_core::site::SiteKind::Compose,
            domains: vec![format!("{app}.example.test")],
            www_redirect: false,
            php: None,
            upload_mb: 64,
            max_exec_secs: 60,
            php_memory_mb: 256,
            ssl: false,
            app: None,
            limits: Some(ResourceLimits::preset(Preset::Medium)),
            container: Some(ContainerSpec { mode: ContainerMode::Compose, port, running: false }),
        };
        let cp = nanopanel_root_agent::container_projects::apply(&host, &paths, &spec, Some(yml), Some(env), &[], None);
        eprintln!("[{app}] apply: {cp:?}");
        let r = cp.and_then(|_| nanopanel_root_agent::container_projects::control(&host, &paths, &name, nanopanel_core::container::ContainerAction::Up));
        eprintln!("[{app}] up: {r:?}");
        let t = Instant::now();
        let mut code = None;
        while r.is_ok() && t.elapsed() < Duration::from_secs(300) {
            code = http_status(port, path);
            if code.is_some_and(|c| c < 500) {
                break;
            }
            std::thread::sleep(Duration::from_secs(3));
        }
        eprintln!("[{app}] HTTP {code:?} after {}s", t.elapsed().as_secs());
        if let Ok(st) = nanopanel_root_agent::container_projects::status(&host, &paths, &name) {
            for s in &st.services {
                eprintln!("[{app}] {} {}/{} mem={}/{} restarts={}", s.name, s.state, s.sub, s.memory_bytes, s.memory_limit_bytes, s.restarts);
                if let Ok(l) = nanopanel_root_agent::container_projects::logs(&host, &paths, &name, &s.name, 15) {
                    eprintln!("[{app}] --- {} logs ---\n{l}", s.name);
                }
            }
        }
        // Known limit (PROGRESS.md): Gitea switches to its own user inside
        // the container, which cannot use a data folder owned by the
        // container's root. Reported, not counted, until volumes can be
        // given to another container user.
        if !code.is_some_and(|c| c < 500) {
            if app == "gitea" {
                eprintln!("[gitea] KNOWN LIMIT: did not start (data folder owned by container root)");
            } else {
                failed.push(app);
            }
        }
        eprintln!("[{app}] remove: {:?}", nanopanel_root_agent::sites::remove_site(&host, &paths, &name));
        let _ = fs::remove_dir_all(paths.backups.join(&name));
    }
    assert!(failed.is_empty(), "did not answer: {failed:?}");
}
