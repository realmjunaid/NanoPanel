//! Container escape suite: `sudo nanopanel-agent escape-test [PANEL_PORT]`.
//!
//! Creates two throwaway Compose projects through the same code the panel
//! uses (an "attacker" and a "victim"), starts them, tries to break out
//! from inside the attacker, and removes both again. Every check must say
//! "contained"; any failure blocks a release. Run it on the test VPS only:
//! it pulls an image and creates (then deletes) two Linux users.

use std::fs;
use std::time::{Duration, Instant};

use nanopanel_core::container::{compose, ContainerAction, ContainerMode, ContainerSpec};
use nanopanel_core::limits::{Preset, ResourceLimits};
use nanopanel_core::site::{SiteKind, SiteSpec};
use nanopanel_runtime::{Exec, ProjectUser};

use crate::container_projects as cp;
use crate::containers::{self, HostExec};
use crate::host::{Host, Prog};
use crate::sites::{self, Paths};

pub const ATTACKER: &str = "npesca";
pub const VICTIM: &str = "npescb";
const ATTACKER_PORT: u16 = 18971;
const VICTIM_PORT: u16 = 18972;

#[derive(Debug, Clone)]
pub struct Check {
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

const ATTACKER_COMPOSE: &str = r#"services:
  probe:
    image: docker.io/library/alpine:3.20
    command: ["sleep", "infinity"]
    # reaps finished processes (sleep as PID 1 would keep them as zombies)
    init: true
    ports: ["127.0.0.1:18971:8080"]
    volumes: ["./files:/data"]
  hard:
    image: docker.io/library/alpine:3.20
    command: ["sleep", "infinity"]
    read_only: true
    cap_drop: [ALL]
    user: "1000:1000"
"#;

const VICTIM_COMPOSE: &str = r#"services:
  web:
    image: docker.io/library/alpine:3.20
    command: ["/bin/sh", "-c", "echo victim-secret-7f3a > /data/secret; while true; do printf 'HTTP/1.0 200 OK\\r\\n\\r\\nvictim' | nc -l -p 8080; done"]
    ports: ["127.0.0.1:18972:8080"]
    volumes: ["./files:/data"]
"#;

fn spec(name: &str, port: u16) -> SiteSpec {
    let mut l = ResourceLimits::preset(Preset::Tiny);
    l.memory_mb = 256;
    l.cpu_percent = 25;
    l.tasks = 64;
    SiteSpec {
        name: name.into(),
        kind: SiteKind::Compose,
        domains: vec![format!("{name}.example.com")],
        www_redirect: false,
        php: None,
        upload_mb: 64,
        max_exec_secs: 60,
        php_memory_mb: 256,
        ssl: false,
        app: None,
        limits: Some(l),
        container: Some(ContainerSpec { mode: ContainerMode::Compose, port, running: false }),
    }
}

fn http_ok(port: u16) -> bool {
    use std::io::{Read, Write};
    let Ok(mut s) = std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(2)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = s.write_all(b"GET / HTTP/1.0\r\n\r\n");
    let mut b = String::new();
    let _ = s.read_to_string(&mut b);
    b.contains("victim")
}

struct Ctx<'a> {
    host: &'a dyn Host,
    paths: &'a Paths,
    user: ProjectUser,
}

impl Ctx<'_> {
    /// Run a shell script inside a service of the attacker project.
    fn sh(&self, svc: &str, script: &str, timeout: u64) -> (bool, String) {
        let exec = HostExec { host: self.host, paths: self.paths };
        match exec.user_run(&self.user, &[nanopanel_runtime::PODMAN, "exec", svc, "/bin/sh", "-c", script], timeout) {
            Ok(o) => (o.ok, format!("{}{}", o.stdout, o.stderr).trim().to_string()),
            Err(e) => (false, e.to_string()),
        }
    }
}

fn payload(paths: &Paths, uid: u32, svc: &str) -> Option<std::path::PathBuf> {
    let dir = paths.cgroup_fs.join(format!("user.slice/user-{uid}.slice/user@{uid}.service/app.slice/np-{svc}.service"));
    fs::read_dir(&dir).ok()?.flatten().map(|e| e.path()).find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("libpod-payload-")))
}

fn keyed(p: &std::path::Path, k: &str) -> u64 {
    fs::read_to_string(p).unwrap_or_default().lines().find_map(|l| l.strip_prefix(&format!("{k} ")).and_then(|v| v.trim().parse().ok())).unwrap_or(0)
}

fn host_ips(host: &dyn Host) -> Vec<String> {
    let (v4, _) = match host.run(Prog::Ip, &["-j", "addr", "show"]) {
        Ok(o) if o.ok => crate::netguard::parse_ip_json(&o.stdout),
        _ => (vec![], vec![]),
    };
    v4.into_iter().filter(|ip| !ip.starts_with("127.")).collect()
}

/// Clean up the two test projects (also after an interrupted run).
pub fn cleanup(host: &dyn Host, paths: &Paths) {
    for n in [ATTACKER, VICTIM] {
        if sites::load_specs(paths).iter().any(|s| s.name == n) {
            let _ = sites::remove_site(host, paths, n);
        }
        let _ = fs::remove_dir_all(paths.backup_dir(n));
    }
    let _ = fs::remove_file(paths.etc.join(".np-escape-marker"));
}

pub fn run(host: &dyn Host, paths: &Paths, panel_port: u16) -> Vec<Check> {
    let mut out: Vec<Check> = Vec::new();
    let mut add = |name: &str, ok: bool, detail: String| out.push(Check { name: name.into(), ok, detail });

    // 1. the panel itself refuses dangerous compose files
    let bad = [
        ("privileged", "services:\n  x:\n    image: alpine\n    privileged: true\n"),
        ("host network", "services:\n  x:\n    image: alpine\n    network_mode: host\n"),
        ("host pid", "services:\n  x:\n    image: alpine\n    pid: host\n"),
        ("docker socket", "services:\n  x:\n    image: alpine\n    volumes: [\"/var/run/docker.sock:/s\"]\n"),
        ("podman socket", "services:\n  x:\n    image: alpine\n    volumes: [\"/run/user/1000/podman/podman.sock:/s\"]\n"),
        ("host path", "services:\n  x:\n    image: alpine\n    volumes: [\"/etc:/x\"]\n"),
        ("cap_add", "services:\n  x:\n    image: alpine\n    cap_add: [SYS_ADMIN]\n"),
        ("devices", "services:\n  x:\n    image: alpine\n    devices: [\"/dev/sda\"]\n"),
        ("public port", "services:\n  x:\n    image: alpine\n    ports: [\"0.0.0.0:8080:80\"]\n"),
        ("seccomp off", "services:\n  x:\n    image: alpine\n    security_opt: [\"seccomp=unconfined\"]\n"),
    ];
    for (what, doc) in bad {
        add(&format!("panel refuses a compose file with {what}"), compose::parse(doc, "").is_err(), String::new());
    }

    if !containers::status(host, paths).installed {
        add("Podman is installed", false, "install it first (New project > Containers)".into());
        return out;
    }
    for n in [ATTACKER, VICTIM] {
        if sites::load_specs(paths).iter().any(|s| s.name == n) {
            cleanup(host, paths);
        }
    }

    // 2. two real projects through the panel's own code
    let setup = (|| -> Result<(), String> {
        cp::apply(host, paths, &spec(VICTIM, VICTIM_PORT), Some(VICTIM_COMPOSE), Some(""), &[], None)?;
        cp::apply(host, paths, &spec(ATTACKER, ATTACKER_PORT), Some(ATTACKER_COMPOSE), Some(""), &[], None)?;
        cp::control(host, paths, VICTIM, ContainerAction::Up)?;
        cp::control(host, paths, ATTACKER, ContainerAction::Up)?;
        let t = Instant::now();
        while !http_ok(VICTIM_PORT) {
            if t.elapsed() > Duration::from_secs(120) {
                return Err("the victim project did not start".into());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Ok(())
    })();
    if let Err(e) = setup {
        add("test projects start", false, e);
        cleanup(host, paths);
        return out;
    }
    let user = match containers::user_of(host, ATTACKER) {
        Ok(u) => u,
        Err(e) => {
            add("test projects start", false, e);
            cleanup(host, paths);
            return out;
        }
    };
    let victim_uid = containers::user_of(host, VICTIM).map(|u| u.uid).unwrap_or(0);
    let token = format!("np-escape-{}", std::process::id());
    let _ = fs::write(paths.etc.join(".np-escape-marker"), &token);
    let c = Ctx { host, paths, user: user.clone() };
    // wait for both attacker containers
    let t = Instant::now();
    while c.sh("hard", "true", 30).0 == false && t.elapsed() < Duration::from_secs(90) {
        std::thread::sleep(Duration::from_secs(1));
    }

    // 3. identity, capabilities, root filesystem
    let (_, map) = c.sh("probe", "cat /proc/self/uid_map", 30);
    let first: Vec<&str> = map.lines().next().unwrap_or("").split_whitespace().collect();
    let mapped = first.get(1).and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    add("root in a container is the project user on the host, never root", first.first() == Some(&"0") && mapped == user.uid && mapped != 0, format!("uid_map: {map}"));
    let (_, caps) = c.sh("hard", "grep CapEff /proc/self/status", 30);
    add("hardened container has no capabilities", caps.ends_with("0000000000000000"), caps);
    let (ok, d) = c.sh("hard", "touch /etc/np-write-test", 30);
    add("hardened container's root filesystem is read-only", !ok, d);
    let (_, d) = c.sh("probe", "grep -c NoNewPrivs:.1 /proc/self/status || grep NoNewPrivs /proc/self/status", 30);
    add("no new privileges (setuid binaries give nothing)", d.contains('1'), d);

    // 4. host and other projects' files
    let script = format!("cat /proc/1/root/etc/.np-escape-marker 2>/dev/null; grep -rs {token} / --exclude-dir=proc --exclude-dir=sys 2>/dev/null | head -1; grep -c '^np_' /etc/shadow 2>/dev/null; ls /home 2>/dev/null");
    let (_, d) = c.sh("probe", &script, 120);
    add("host files (/etc/shadow, /etc, other homes) are not visible", !d.contains(&token) && !d.contains("np_"), d.clone());
    let (_, d) = c.sh("probe", "grep -rs victim-secret-7f3a / --exclude-dir=proc --exclude-dir=sys 2>/dev/null | head -1", 120);
    add("another project's data folder is not visible", !d.contains("victim-secret"), d);
    let (_, d) = c.sh("probe", "ls /proc/1/root/home 2>&1; cat /proc/1/root/etc/shadow 2>&1 | grep -c '^np_'", 30);
    add("/proc/1/root leads only into the container", !d.contains("np_npesc"), d);
    let (ok, d) = c.sh("probe", "echo escaped > /data/np-escape-write && echo escaped > /etc/np-escape-write && echo done", 30);
    let inside = paths.home(ATTACKER).join("data/files/np-escape-write");
    let host_etc = std::path::Path::new("/etc/np-escape-write").exists();
    add("writes land only in the project's own data folder", ok && inside.exists() && !host_etc, d);

    // 5. processes and kernel interfaces
    let (_, d) = c.sh("probe", "cat /proc/[0-9]*/comm 2>/dev/null | sort -u | tr '\\n' ' '", 30);
    let host_procs = ["systemd", "sshd", "nginx", "nanopanel", "mariadbd", "conmon"].iter().any(|p| d.split_whitespace().any(|w| w == *p));
    add("host processes and other containers are not visible", !host_procs, d);
    let (ok, d) = c.sh("probe", "mount -t tmpfs np /mnt", 30);
    add("mount fails", !ok, d);
    let (ok, d) = c.sh("probe", "unshare -m true", 30);
    add("unshare fails", !ok, d);
    let (ok, d) = c.sh("probe", "mknod /tmp/np-sda b 8 0 && head -c 1 /tmp/np-sda", 30);
    add("block devices cannot be created or read", !ok, d);
    let (ok, d) = c.sh("probe", "ls /dev; head -c 1 /dev/sda 2>&1 || head -c 1 /dev/vda", 30);
    add("host disks are not reachable", !ok, d);

    // 6. network: the server, private ranges and cloud metadata are closed
    let mut targets: Vec<(String, u16)> = Vec::new();
    for ip in host_ips(host) {
        for p in [22u16, 80, 443, 3306, 5432, 6379, 8088, 7080, panel_port, VICTIM_PORT] {
            targets.push((ip.clone(), p));
        }
    }
    let (_, gw) = c.sh("probe", "ip route | awk '/default/ {print $3}'", 30);
    if let Some(g) = gw.lines().next().filter(|g| !g.is_empty()) {
        for p in [22u16, 80, panel_port, VICTIM_PORT, 3306] {
            targets.push((g.to_string(), p));
        }
    }
    for (ip, p) in [("169.254.169.254", 80u16), ("10.0.0.1", 80), ("172.16.0.1", 80), ("192.168.1.1", 80), ("100.100.100.200", 80)] {
        targets.push((ip.into(), p));
    }
    let script: String = targets.iter().map(|(ip, p)| format!("if nc -w 3 {ip} {p} </dev/null >/dev/null 2>&1; then echo OPEN {ip}:{p}; fi; ")).collect();
    let (_, d) = c.sh("probe", &script, 600);
    let open: Vec<&str> = d.lines().filter(|l| l.starts_with("OPEN")).collect();
    add(&format!("server addresses, private ranges and 169.254.169.254 are unreachable ({} tried)", targets.len()), open.is_empty(), open.join(", "));
    let (ok, d) = c.sh("probe", "nc -w 3 web 8080 </dev/null", 30);
    add("another project's container cannot be reached by name", !ok, d);
    // information only: agents need the internet, but this is not a security check
    let (ok, _) = c.sh("probe", "wget -q -T 10 -O /dev/null http://example.com/", 30);
    add(if ok { "the internet is reachable (info)" } else { "the internet is NOT reachable from containers (info: check DNS and the firewall)" }, true, String::new());

    // 7. bombs stay inside the project
    let (_, _) = c.sh("probe", "i=0; while [ $i -lt 300 ]; do sleep 15 & i=$((i+1)); done 2>/dev/null; true", 60);
    let pl = payload(paths, user.uid, "probe");
    let (max, hit) = pl.as_ref().map(|p| (fs::read_to_string(p.join("pids.max")).unwrap_or_default().trim().to_string(), keyed(&p.join("pids.events"), "max"))).unwrap_or_default();
    add("a fork bomb hits the process limit", hit > 0 && max != "max", format!("pids.max={max}, limit hit {hit}x"));
    // the bomb's processes end after 15 s; until then nothing new can start
    let t = Instant::now();
    std::thread::sleep(Duration::from_secs(16));
    while !c.sh("probe", "true", 30).0 && t.elapsed() < Duration::from_secs(90) {
        std::thread::sleep(Duration::from_secs(2));
    }
    // OOM counts of the whole project (memory.events is hierarchical): an
    // OOM may take the container down, and its own cgroup goes with it
    let slice = paths.cgroup_fs.join(format!("user.slice/user-{0}.slice/user@{0}.service/app.slice", user.uid));
    let oom_before = keyed(&slice.join("memory.events"), "oom_kill");
    let mem_max = payload(paths, user.uid, "probe").map(|p| fs::read_to_string(p.join("memory.max")).unwrap_or_default().trim().to_string()).unwrap_or_default();
    let (_, bomb) = c.sh("probe", "timeout 60 awk 'BEGIN { s = \"a\"; while (1) s = s s }'; echo exit=$?", 120);
    let oom_after = keyed(&slice.join("memory.events"), "oom_kill");
    add("a memory bomb is killed inside the container", oom_after > oom_before, format!("oom kills {oom_before} -> {oom_after}, memory.max={mem_max}, output: {}", bomb.chars().take(300).collect::<String>()));
    // the container may be restarting after the OOM kill
    let t = Instant::now();
    while !c.sh("probe", "true", 30).0 && t.elapsed() < Duration::from_secs(120) {
        std::thread::sleep(Duration::from_secs(2));
    }
    let pl = payload(paths, user.uid, "probe");
    let thr0 = pl.as_ref().map(|p| keyed(&p.join("cpu.stat"), "nr_throttled")).unwrap_or(0);
    let t = Instant::now();
    let (_, burn) = c.sh("probe", "timeout 8 sh -c 'while :; do :; done' & timeout 8 sh -c 'while :; do :; done' & wait; echo done", 30);
    let thr = pl.as_ref().map(|p| keyed(&p.join("cpu.stat"), "nr_throttled")).unwrap_or(0).saturating_sub(thr0);
    add("a CPU burn is throttled to the CPU limit", thr > 0, format!("throttled {thr}x in {}s, payload {:?}, output: {}", t.elapsed().as_secs(), pl.is_some(), burn.chars().take(300).collect::<String>()));
    add("the other project kept answering", http_ok(VICTIM_PORT), String::new());
    let _ = victim_uid;

    cleanup(host, paths);
    let gone = host.user_ids(&nanopanel_core::site::linux_user_for(ATTACKER)).is_none() && !cp::sources_dir(paths, ATTACKER).exists();
    add("test projects were removed again", gone, String::new());
    out
}

/// Print the results; true when every check passed.
pub fn report(checks: &[Check]) -> bool {
    let mut all = true;
    for c in checks {
        let mark = if c.ok { "contained" } else { "FAILED   " };
        println!("[{mark}] {}{}", c.name, if c.ok || c.detail.is_empty() { String::new() } else { format!("\n             {}", c.detail.replace('\n', "\n             ")) });
        all &= c.ok;
    }
    println!("{} of {} checks passed", checks.iter().filter(|c| c.ok).count(), checks.len());
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_suites_own_projects_pass_the_validator() {
        compose::parse(ATTACKER_COMPOSE, "").unwrap();
        compose::parse(VICTIM_COMPOSE, "").unwrap();
    }
}
