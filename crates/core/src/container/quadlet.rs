//! Quadlet unit files for a [`Plan`]. Pure text rendering: the root agent
//! writes the result to a root-owned folder. Limits and hardening are added
//! here for every container, whatever the plan says.

use super::{HealthTest, Plan, Restart, Service, DATA_DIR, DNS_SERVERS};
use crate::limits::ResourceLimits;

/// The project network's unit (file `np-net.network`).
pub const NETWORK_UNIT: &str = "np-net.network";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    /// (file name, content) for the Quadlet folder.
    pub units: Vec<(String, String)>,
    /// (service, content) of each service's env file (KEY=VALUE lines),
    /// written 0600 for the project user, outside the data folder.
    pub env_files: Vec<(String, String)>,
    /// Folders below the data folder to create before starting.
    pub dirs: Vec<String>,
}

pub struct Ctx<'a> {
    pub project: &'a str,
    /// The project home, e.g. /home/np-demo.
    pub home: &'a str,
    pub limits: &'a ResourceLimits,
    /// Start at boot.
    pub enabled: bool,
}

impl Ctx<'_> {
    pub fn data_dir(&self) -> String {
        format!("{}/{DATA_DIR}", self.home)
    }
    /// Env file of a service (in the home, never mounted into a container).
    pub fn env_file(&self, service: &str) -> String {
        format!("{}/.config/nanopanel/env/{service}.env", self.home)
    }
}

/// One word for a Quadlet `Exec=`/`PodmanArgs=` line. Quadlet copies words
/// to ExecStart, where systemd would expand `$VAR` and `%x`: escape both,
/// so the container gets exactly the text the owner wrote.
pub fn word(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '"' => o.push_str("\\\""),
            '$' => o.push_str("$$"),
            '%' => o.push_str("%%"),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn words(v: &[String]) -> String {
    v.iter().map(|w| word(w)).collect::<Vec<_>>().join(" ")
}

/// Image tag the Rebuild button builds a service into.
pub fn build_tag(project: &str, service: &str) -> String {
    format!("localhost/np-{project}-{service}:latest")
}

pub fn unit_file(service: &str) -> String {
    format!("np-{service}.container")
}

fn mb(v: u32) -> String {
    format!("{v}m")
}

/// The value written to the env file: podman reads `KEY=VALUE` literally.
pub fn env_file_text(env: &[(String, String)]) -> String {
    let mut s = String::from("# Managed by NanoPanel\n");
    for (k, v) in env {
        s += &format!("{k}={v}\n");
    }
    s
}

/// `user` names a numeric user other than root (`1000`, `1000:1000`).
fn runs_as_other_user(user: &str) -> bool {
    let uid = user.split(':').next().unwrap_or("");
    !uid.is_empty() && uid.bytes().all(|b| b.is_ascii_digit()) && uid.trim_start_matches('0') != ""
}

/// Podman, for `ExecStartPost` (Ubuntu's path).
const PODMAN: &str = "/usr/bin/podman";

fn container_unit(plan: &Plan, s: &Service, ctx: &Ctx) -> String {
    let l = ctx.limits;
    let data = ctx.data_dir();
    let mut u = format!("# Managed by NanoPanel. Do not edit: changes are overwritten.\n[Unit]\nDescription=NanoPanel {}: {}\n", ctx.project, s.name);
    for d in &s.depends_on {
        u += &format!("Requires=np-{d}.service\nAfter=np-{d}.service\n");
    }
    // a crash loop stops after 10 starts in 10 minutes (and is reported)
    u += "StartLimitIntervalSec=600\nStartLimitBurst=10\n\n[Container]\n";
    let image = if s.build.is_some() { build_tag(ctx.project, &s.name) } else { s.image.clone() };
    u += &format!("Image={image}\nContainerName={}\nNetwork={NETWORK_UNIT}\n", s.name);
    // never more privileges than the process started with
    u += "NoNewPrivileges=true\n";
    let drop_all = plan.hardened.is_some() || s.cap_drop.iter().any(|c| c == "ALL");
    if drop_all {
        u += "DropCapability=all\n";
    } else {
        for c in &s.cap_drop {
            u += &format!("DropCapability={c}\n");
        }
    }
    if let Some(h) = plan.hardened {
        u += &format!("ReadOnly=true\nUserNS=keep-id:uid={},gid={}\n", h.uid, h.gid);
    } else if s.read_only {
        u += "ReadOnly=true\n";
    }
    let mut tmpfs = s.tmpfs.clone();
    if plan.hardened.is_some() {
        for t in ["/tmp", "/run"] {
            if !tmpfs.iter().any(|x| x == t) {
                tmpfs.push(t.into());
            }
        }
    }
    for t in &tmpfs {
        u += &format!("Tmpfs={t}:rw,nosuid,nodev,size=64m\n");
    }
    u += &format!("PidsLimit={}\nUlimit=nofile={n}:{n}\nLogDriver=journald\n", l.tasks, n = l.nofile);
    for p in &s.ports {
        u += &format!("PublishPort=127.0.0.1:{}:{}/{}\n", p.host, p.container, if p.udp { "udp" } else { "tcp" });
    }
    // A compose service that runs as its own user inside the container
    // (`user: "1000:1000"`) gets its own folders handed to that user (`U`):
    // the folders belong to the container's root otherwise, and the app
    // cannot write them. Podman does this inside the project's own id
    // range; agents use keep-id instead.
    let own = plan.hardened.is_none() && s.user.as_deref().is_some_and(runs_as_other_user);
    for m in &s.mounts {
        let src = if m.source.is_empty() { data.clone() } else { format!("{data}/{}", m.source) };
        let chown = own && !m.read_only && !m.source.is_empty();
        u += &format!("Volume={src}:{}:nosuid,nodev{}{}\n", m.target, if m.read_only { ",ro" } else { "" }, if chown { ",U" } else { "" });
    }
    for f in &s.env_files {
        u += &format!("EnvironmentFile={data}/{f}\n");
    }
    u += &format!("EnvironmentFile={}\n", ctx.env_file(&s.name));
    if let Some(user) = &s.user {
        u += &format!("User={user}\n");
    }
    if let Some(h) = &s.health {
        let cmd = match &h.test {
            HealthTest::Exec(v) => serde_json::to_string(v).unwrap_or_default(),
            HealthTest::Shell(c) => c.clone(),
        };
        u += &format!(
            "HealthCmd={}\nHealthInterval={}s\nHealthTimeout={}s\nHealthRetries={}\nHealthStartPeriod={}s\n",
            cmd.replace('%', "%%").replace('$', "$$"),
            h.interval_secs,
            h.timeout_secs,
            h.retries,
            h.start_period_secs
        );
    }
    // limits: RAM without swap, CPU, plus what Quadlet has no key for
    let mut args = vec![format!("--memory={}", mb(l.memory_mb)), format!("--memory-swap={}", mb(l.memory_mb)), format!("--cpus={:.2}", l.cpu_percent as f64 / 100.0)];
    if let Some(e) = &s.entrypoint {
        args.push(format!("--entrypoint={}", serde_json::to_string(e).unwrap_or_default()));
    }
    if let Some(w) = &s.working_dir {
        args.push(format!("--workdir={w}"));
    }
    if let Some(m) = s.shm_size_mb {
        args.push(format!("--shm-size={m}m"));
    }
    if s.init {
        args.push("--init".into());
    }
    u += &format!("PodmanArgs={}\n", words(&args));
    if let Some(c) = &s.command {
        u += &format!("Exec={}\n", words(c));
    }
    u += "\n[Service]\n";
    // another service waits for this one to finish (a migration): a one-shot
    // run, so systemd starts the next only after it exited successfully
    let run_once = plan.services.iter().any(|o| o.after_completed.contains(&s.name));
    if run_once {
        u += "Type=oneshot\nRemainAfterExit=yes\n";
    }
    // another service waits for this one to be healthy: the start counts as
    // done only once its health check passes
    if s.health.is_some() && plan.services.iter().any(|o| o.after_healthy.contains(&s.name)) {
        u += &format!("ExecStartPost={PODMAN} wait --condition=healthy {}\n", s.name);
    }
    u += match s.restart {
        Restart::No => "Restart=no\n",
        Restart::Always if run_once => "Restart=on-failure\n",
        Restart::Always => "Restart=always\n",
        Restart::OnFailure => "Restart=on-failure\n",
    };
    u += "RestartSec=5\n# first start may pull the image\nTimeoutStartSec=900\n";
    if let Some(g) = s.stop_grace_secs {
        u += &format!("TimeoutStopSec={}\n", g + 10);
    }
    if ctx.enabled {
        u += "\n[Install]\nWantedBy=default.target\n";
    }
    u
}

/// The project's network: its own bridge, DNS by service name, upstream DNS
/// on the internet.
pub fn network_unit(project: &str) -> String {
    let mut u = format!("# Managed by NanoPanel. Do not edit: changes are overwritten.\n[Network]\nNetworkName=np-{project}\n");
    for d in DNS_SERVERS {
        u += &format!("DNS={d}\n");
    }
    u
}

pub fn render(plan: &Plan, ctx: &Ctx) -> Rendered {
    let mut units = vec![(NETWORK_UNIT.to_string(), network_unit(ctx.project))];
    let mut env_files = Vec::new();
    let mut dirs: Vec<String> = Vec::new();
    for s in &plan.services {
        units.push((unit_file(&s.name), container_unit(plan, s, ctx)));
        env_files.push((s.name.clone(), env_file_text(&s.env)));
        for m in &s.mounts {
            if !m.source.is_empty() && !dirs.contains(&m.source) {
                dirs.push(m.source.clone());
            }
        }
    }
    Rendered { units, env_files, dirs }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container::{Hardened, Health, Mount, Port};
    use crate::limits::{Preset, ResourceLimits};

    fn svc() -> Service {
        Service {
            name: "web".into(),
            image: "docker.io/library/alpine:3.20".into(),
            command: Some(vec!["/bin/sh".into(), "-c".into(), "echo \"$HOME\" 100% \\ done".into()]),
            env: vec![("A".into(), "x y".into())],
            ports: vec![Port { host: 18080, container: 80, udp: false }],
            mounts: vec![Mount { source: "files".into(), target: "/data".into(), read_only: false }],
            depends_on: vec!["db".into()],
            health: Some(Health { test: HealthTest::Shell("wget -q -O- http://127.0.0.1/ || exit 1".into()), interval_secs: 30, timeout_secs: 5, retries: 3, start_period_secs: 10 }),
            ..Default::default()
        }
    }

    #[test]
    fn every_container_gets_limits_and_no_new_privileges() {
        let l = ResourceLimits::preset(Preset::Small);
        let ctx = Ctx { project: "demo", home: "/home/np-demo", limits: &l, enabled: true };
        let r = render(&Plan { services: vec![svc()], hardened: None }, &ctx);
        assert_eq!(r.units[0].0, "np-net.network");
        assert!(r.units[0].1.contains("NetworkName=np-demo\nDNS=1.1.1.1\n"));
        let u = &r.units[1].1;
        assert_eq!(r.units[1].0, "np-web.container");
        for want in [
            "NoNewPrivileges=true",
            "PidsLimit=256",
            "Ulimit=nofile=16384:16384",
            "PublishPort=127.0.0.1:18080:80/tcp",
            "Volume=/home/np-demo/data/files:/data:nosuid,nodev\n",
            "EnvironmentFile=/home/np-demo/.config/nanopanel/env/web.env",
            "\"--memory=512m\" \"--memory-swap=512m\" \"--cpus=0.50\"",
            "Requires=np-db.service",
            "WantedBy=default.target",
            "LogDriver=journald",
        ] {
            assert!(u.contains(want), "missing {want} in\n{u}");
        }
        // $ and % reach the container literally
        assert!(u.contains(r#"Exec="/bin/sh" "-c" "echo \"$$HOME\" 100%% \\ done""#), "{u}");
        assert!(!u.contains("ReadOnly"));
        assert_eq!(r.env_files[0].1, "# Managed by NanoPanel\nA=x y\n");
        assert_eq!(r.dirs, vec!["files".to_string()]);
    }

    #[test]
    fn hardened_plans_drop_everything() {
        let l = ResourceLimits::preset(Preset::Tiny);
        let ctx = Ctx { project: "bot", home: "/home/np-bot", limits: &l, enabled: false };
        let r = render(&Plan { services: vec![svc()], hardened: Some(Hardened { uid: 1000, gid: 1000 }) }, &ctx);
        let u = &r.units[1].1;
        for want in ["DropCapability=all", "ReadOnly=true", "UserNS=keep-id:uid=1000,gid=1000", "Tmpfs=/tmp:rw,nosuid,nodev,size=64m", "Tmpfs=/run:", "\"--memory-swap=256m\""] {
            assert!(u.contains(want), "missing {want} in\n{u}");
        }
        assert!(!u.contains("[Install]"));
    }

    #[test]
    fn quadlet_accepts_the_files() {
        // runs where Podman is installed (WSL dev box, test VPS)
        let q = std::path::Path::new("/usr/libexec/podman/quadlet");
        if !q.exists() {
            eprintln!("quadlet not installed; skipped");
            return;
        }
        let l = ResourceLimits::preset(Preset::Small);
        let ctx = Ctx { project: "demo", home: "/home/np-demo", limits: &l, enabled: true };
        let mut db = svc();
        db.name = "db".into();
        db.depends_on.clear();
        let mut web = svc();
        web.entrypoint = Some(vec!["/bin/sh".into(), "-c".into()]);
        web.working_dir = Some("/app".into());
        web.init = true;
        let r = render(&Plan { services: vec![db, web], hardened: Some(Hardened { uid: 1000, gid: 1000 }) }, &ctx);
        let d = tempfile_dir();
        for (n, c) in &r.units {
            std::fs::write(d.join(n), c).unwrap();
        }
        let o = std::process::Command::new(q).arg("-dryrun").arg("-user").env("QUADLET_UNIT_DIRS", &d).output().unwrap();
        let out = String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr);
        let _ = std::fs::remove_dir_all(&d);
        assert!(o.status.success(), "{out}");
        assert!(!out.to_lowercase().contains("unsupported key"), "{out}");
        assert!(out.contains("--cap-drop=all") && out.contains("--read-only") && out.contains("--memory=512m"), "{out}");
        assert!(out.contains("echo \\\"$$HOME\\\" 100%% "), "{out}");
    }

    fn tempfile_dir() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("np-quadlet-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn waits_for_a_finished_migration_and_a_healthy_database() {
        let l = ResourceLimits::preset(Preset::Tiny);
        let ctx = Ctx { project: "rk", home: "/home/np-rk", limits: &l, enabled: true };
        let db = Service { name: "db".into(), depends_on: vec![], ..svc() };
        let migrate = Service { name: "migrate".into(), health: None, ports: vec![], depends_on: vec!["db".into()], after_healthy: vec!["db".into()], restart: Restart::Always, ..svc() };
        let api = Service { name: "api".into(), ports: vec![], depends_on: vec!["db".into(), "migrate".into()], after_completed: vec!["migrate".into()], after_healthy: vec!["db".into()], ..svc() };
        let r = render(&Plan { services: vec![db, migrate, api], hardened: None }, &ctx);
        let unit = |n: &str| r.units.iter().find(|(f, _)| f == &format!("np-{n}.container")).unwrap().1.clone();
        let (db, migrate, api) = (unit("db"), unit("migrate"), unit("api"));
        assert!(db.contains("ExecStartPost=/usr/bin/podman wait --condition=healthy db\n"), "{db}");
        assert!(!db.contains("Type=oneshot"));
        assert!(migrate.contains("Type=oneshot\nRemainAfterExit=yes\n") && migrate.contains("Restart=on-failure\n"), "{migrate}");
        assert!(!migrate.contains("ExecStartPost"), "no health check to wait for");
        assert!(api.contains("After=np-migrate.service") && !api.contains("Type=oneshot") && !api.contains("ExecStartPost"), "{api}");
    }

    #[test]
    fn a_service_with_its_own_user_gets_its_folders() {
        let l = ResourceLimits::preset(Preset::Tiny);
        let ctx = Ctx { project: "git", home: "/home/np-git", limits: &l, enabled: false };
        let mut s = svc();
        s.user = Some("1000:1000".into());
        s.mounts = vec![
            Mount { source: "gitea".into(), target: "/var/lib/gitea".into(), read_only: false },
            Mount { source: "conf".into(), target: "/etc/x".into(), read_only: true },
            Mount { source: "".into(), target: "/all".into(), read_only: false },
        ];
        let r = render(&Plan { services: vec![s.clone()], hardened: None }, &ctx);
        let u = &r.units[1].1;
        assert!(u.contains("/data/gitea:/var/lib/gitea:nosuid,nodev,U\n"), "{u}");
        assert!(u.contains(":/etc/x:nosuid,nodev,ro\n"), "{u}");
        assert!(u.contains("/data:/all:nosuid,nodev\n"), "{u}");
        for root in [None, Some("0:0"), Some("root"), Some("node")] {
            s.user = root.map(String::from);
            let r = render(&Plan { services: vec![s.clone()], hardened: None }, &ctx);
            assert!(!r.units[1].1.contains(",U"), "{root:?}");
        }
    }
}
