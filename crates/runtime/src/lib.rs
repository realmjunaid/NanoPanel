//! Container runtime interface and its rootless Podman implementation.
//!
//! Every project runs as its own Linux user. Containers are defined as
//! Quadlet unit files that the root agent writes to a root-owned folder
//! (`/etc/containers/systemd/users/<uid>/`), so neither the project nor the
//! web panel can change them. Podman itself is only ever started inside the
//! project user's own systemd manager (`systemd-run --user -M <user>@`):
//! never as root and never inside the root agent's cgroup.
//!
//! The runtime does not spawn processes itself: it asks an [`Exec`] (the
//! root agent's `Host`) to do so, which keeps it testable and keeps every
//! command a fixed program with separate arguments.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub type R<T> = Result<T, String>;

/// The Linux user a project's containers run as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectUser {
    pub name: String,
    pub uid: u32,
}

#[derive(Debug, Clone, Default)]
pub struct Out {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Runs commands for the runtime. Implemented by the root agent.
pub trait Exec: Send + Sync {
    /// Run `argv` (absolute program path first) inside the project user's
    /// own systemd manager, waiting at most `timeout_secs`.
    fn user_run(&self, user: &ProjectUser, argv: &[&str], timeout_secs: u64) -> std::io::Result<Out>;
    /// `systemctl --user -M <user>@ <args>`.
    fn user_systemctl(&self, user: &ProjectUser, args: &[&str]) -> std::io::Result<Out>;
}

/// One generated definition file (Quadlet `.container`, `.network`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitFile {
    pub name: String,
    pub content: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ContainerStats {
    pub name: String,
    pub memory_bytes: u64,
    pub memory_limit_bytes: u64,
    pub cpu_percent: f64,
    pub pids: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerInfo {
    pub name: String,
    pub image: String,
    /// created, running, exited, ...
    pub status: String,
    pub running: bool,
    pub exit_code: i64,
    pub oom_killed: bool,
    pub restarts: u64,
    pub started_at: String,
    /// healthy, unhealthy, starting or "" (no health check)
    pub health: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerEvent {
    /// RFC 3339 as Podman prints it.
    pub time: String,
    pub container: String,
    /// start, died, oom, restart, ...
    pub status: String,
}

/// What a container runtime must offer. One project = one user = one set
/// of definitions; services are the unit names without the suffix.
pub trait ContainerRuntime {
    /// Short name shown in the UI, such as "podman".
    fn name(&self) -> &'static str;
    /// Whether the runtime binary is installed on this server.
    fn is_installed(&self) -> bool;
    /// Replace the project's definitions with `units` and reload.
    fn create(&self, user: &ProjectUser, units: &[UnitFile]) -> R<()>;
    fn start(&self, user: &ProjectUser, services: &[String]) -> R<()>;
    fn stop(&self, user: &ProjectUser, services: &[String]) -> R<()>;
    fn restart(&self, user: &ProjectUser, services: &[String]) -> R<()>;
    /// Stop everything and delete the definitions.
    fn remove(&self, user: &ProjectUser, services: &[String]) -> R<()>;
    fn logs(&self, user: &ProjectUser, container: &str, lines: u32) -> R<String>;
    fn stats(&self, user: &ProjectUser) -> R<Vec<ContainerStats>>;
    fn pull(&self, user: &ProjectUser, image: &str) -> R<()>;
    /// Build `context` (a folder of the project) into image `tag`.
    fn build(&self, user: &ProjectUser, context: &Path, dockerfile: Option<&str>, tag: &str) -> R<String>;
    fn inspect(&self, user: &ProjectUser, container: &str) -> R<ContainerInfo>;
    /// Container events of the last `since_secs` seconds.
    fn events(&self, user: &ProjectUser, since_secs: u64) -> R<Vec<ContainerEvent>>;
}

pub const PODMAN: &str = "/usr/bin/podman";

/// Rootless Podman with Quadlet definitions.
pub struct Podman<'a> {
    pub exec: &'a dyn Exec,
    /// `/etc/containers/systemd/users` (one folder per uid below it).
    pub quadlet_root: PathBuf,
    /// Where the podman binary is looked for (`/usr/bin/podman`).
    pub binary: PathBuf,
}

/// Unit names the panel generates: `np-<name>.container|network`.
pub fn valid_unit_name(n: &str) -> bool {
    let Some((stem, ext)) = n.rsplit_once('.') else { return false };
    let Some(rest) = stem.strip_prefix("np-") else { return false };
    matches!(ext, "container" | "network")
        && (1..=40).contains(&rest.len())
        && rest.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !rest.starts_with('-')
}

/// A service name as used for `np-<service>.service`.
pub fn valid_service(n: &str) -> bool {
    (1..=40).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') && !n.starts_with('-')
}

/// Container and image references accepted on the command line.
pub fn valid_container(n: &str) -> bool {
    (1..=64).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.') && !n.starts_with(['-', '.'])
}

pub fn valid_image(n: &str) -> bool {
    (1..=255).contains(&n.len())
        && n.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./:@".contains(&b))
        && !n.starts_with(['-', '.', '/'])
        && !n.contains("..")
}

fn unit_of(service: &str) -> String {
    format!("np-{service}.service")
}

fn err_line(o: &Out) -> String {
    let t = if o.stderr.trim().is_empty() { &o.stdout } else { &o.stderr };
    t.lines().map(str::trim).filter(|l| !l.is_empty() && !l.contains("is not a shared mount")).take(3).collect::<Vec<_>>().join(" | ").chars().take(500).collect()
}

fn check_services(services: &[String]) -> R<()> {
    if services.is_empty() {
        return Err("no services".into());
    }
    match services.iter().find(|s| !valid_service(s)) {
        Some(s) => Err(format!("bad service name: {s}")),
        None => Ok(()),
    }
}

impl Podman<'_> {
    pub fn user_dir(&self, user: &ProjectUser) -> PathBuf {
        self.quadlet_root.join(user.uid.to_string())
    }

    fn systemctl(&self, user: &ProjectUser, verb: &str, services: &[String]) -> R<()> {
        check_services(services)?;
        let units: Vec<String> = services.iter().map(|s| unit_of(s)).collect();
        let mut args = vec![verb];
        args.extend(units.iter().map(String::as_str));
        let o = self.exec.user_systemctl(user, &args).map_err(|e| format!("systemctl: {e}"))?;
        if !o.ok {
            return Err(format!("{verb} failed: {}", err_line(&o)));
        }
        Ok(())
    }

    fn podman(&self, user: &ProjectUser, args: &[&str], timeout: u64) -> R<Out> {
        let bin = self.binary.to_string_lossy().into_owned();
        let mut argv = vec![bin.as_str()];
        argv.extend_from_slice(args);
        self.exec.user_run(user, &argv, timeout).map_err(|e| format!("podman: {e}"))
    }

    fn reload(&self, user: &ProjectUser) -> R<()> {
        let o = self.exec.user_systemctl(user, &["daemon-reload"]).map_err(|e| format!("systemctl: {e}"))?;
        if !o.ok {
            return Err(format!("reloading the project's services failed: {}", err_line(&o)));
        }
        Ok(())
    }
}

fn write_file(p: &Path, content: &str) -> R<()> {
    let tmp = p.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o644).custom_flags(libc::O_NOFOLLOW).open(&tmp).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    f.set_permissions(fs::Permissions::from_mode(0o644)).map_err(|e| e.to_string())?;
    f.write_all(content.as_bytes()).map_err(|e| e.to_string())?;
    f.sync_all().map_err(|e| e.to_string())?;
    fs::rename(&tmp, p).map_err(|e| format!("rename: {e}"))
}

impl ContainerRuntime for Podman<'_> {
    fn name(&self) -> &'static str {
        "podman"
    }

    fn is_installed(&self) -> bool {
        self.binary.exists()
    }

    fn create(&self, user: &ProjectUser, units: &[UnitFile]) -> R<()> {
        if let Some(u) = units.iter().find(|u| !valid_unit_name(&u.name)) {
            return Err(format!("bad unit name: {}", u.name));
        }
        let dir = self.user_dir(user);
        if let Ok(m) = fs::symlink_metadata(&dir) {
            if !m.is_dir() || m.file_type().is_symlink() {
                return Err(format!("{} is not a folder", dir.display()));
            }
        }
        fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
        // drop definitions that are no longer wanted
        let keep: Vec<&str> = units.iter().map(|u| u.name.as_str()).collect();
        if let Ok(rd) = fs::read_dir(&dir) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                if valid_unit_name(&n) && !keep.contains(&n.as_str()) {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
        for u in units {
            write_file(&dir.join(&u.name), &u.content)?;
        }
        self.reload(user)
    }

    fn start(&self, user: &ProjectUser, services: &[String]) -> R<()> {
        self.systemctl(user, "start", services)
    }

    fn stop(&self, user: &ProjectUser, services: &[String]) -> R<()> {
        self.systemctl(user, "stop", services)
    }

    fn restart(&self, user: &ProjectUser, services: &[String]) -> R<()> {
        self.systemctl(user, "restart", services)
    }

    fn remove(&self, user: &ProjectUser, services: &[String]) -> R<()> {
        if !services.is_empty() {
            // best effort: the user may already be half removed
            let _ = self.systemctl(user, "stop", services);
        }
        let dir = self.user_dir(user);
        if let Ok(m) = fs::symlink_metadata(&dir) {
            if m.is_dir() && !m.file_type().is_symlink() {
                fs::remove_dir_all(&dir).map_err(|e| format!("remove {}: {e}", dir.display()))?;
            }
        }
        let _ = self.reload(user);
        Ok(())
    }

    fn logs(&self, user: &ProjectUser, container: &str, lines: u32) -> R<String> {
        if !valid_container(container) {
            return Err("bad container name".into());
        }
        let n = lines.clamp(1, 5000).to_string();
        let o = self.podman(user, &["logs", "--tail", &n, "--timestamps", container], 30)?;
        if !o.ok {
            return Err(format!("logs: {}", err_line(&o)));
        }
        // podman logs prints the container's stderr on our stderr
        let mut t = o.stdout;
        if !o.stderr.trim().is_empty() {
            let extra: String = o.stderr.lines().filter(|l| !l.contains("is not a shared mount")).map(|l| format!("{l}\n")).collect();
            t.push_str(&extra);
        }
        Ok(t)
    }

    fn stats(&self, user: &ProjectUser) -> R<Vec<ContainerStats>> {
        let o = self.podman(user, &["stats", "--no-stream", "--no-reset", "--format", "json"], 60)?;
        if !o.ok {
            return Err(format!("stats: {}", err_line(&o)));
        }
        parse_stats(&o.stdout)
    }

    fn pull(&self, user: &ProjectUser, image: &str) -> R<()> {
        if !valid_image(image) {
            return Err("bad image name".into());
        }
        let o = self.podman(user, &["pull", "--quiet", image], 1800)?;
        if !o.ok {
            return Err(format!("pulling {image} failed: {}", err_line(&o)));
        }
        Ok(())
    }

    fn build(&self, user: &ProjectUser, context: &Path, dockerfile: Option<&str>, tag: &str) -> R<String> {
        if !valid_image(tag) {
            return Err("bad image tag".into());
        }
        let ctx = context.to_string_lossy().into_owned();
        let mut args = vec!["build", "--pull=missing", "--tag", tag];
        let df;
        if let Some(d) = dockerfile {
            df = context.join(d).to_string_lossy().into_owned();
            args.extend(["--file", df.as_str()]);
        }
        args.push(ctx.as_str());
        let o = self.podman(user, &args, 3600)?;
        let log = format!("{}{}", o.stdout, o.stderr);
        if !o.ok {
            return Err(format!("building {tag} failed: {}", tail(&log, 15)));
        }
        Ok(tail(&log, 40))
    }

    fn inspect(&self, user: &ProjectUser, container: &str) -> R<ContainerInfo> {
        if !valid_container(container) {
            return Err("bad container name".into());
        }
        let o = self.podman(user, &["inspect", "--type", "container", "--format", "json", container], 30)?;
        if !o.ok {
            return Err(format!("inspect: {}", err_line(&o)));
        }
        parse_inspect(&o.stdout)
    }

    fn events(&self, user: &ProjectUser, since_secs: u64) -> R<Vec<ContainerEvent>> {
        let since = format!("{}s", since_secs.clamp(1, 30 * 86400));
        let o = self.podman(user, &["events", "--stream=false", "--since", &since, "--format", "json", "--filter", "type=container"], 60)?;
        if !o.ok {
            return Err(format!("events: {}", err_line(&o)));
        }
        Ok(parse_events(&o.stdout))
    }
}

fn tail(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// "139.3kB", "67.11MB", "1.5GiB" -> bytes.
pub fn parse_size(s: &str) -> u64 {
    let s = s.trim();
    let split = s.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let v: f64 = num.parse().unwrap_or(0.0);
    let m: f64 = match unit.trim() {
        "" | "B" => 1.0,
        "kB" | "KB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        "KiB" => 1024.0,
        "MiB" => 1024.0 * 1024.0,
        "GiB" => 1024.0 * 1024.0 * 1024.0,
        _ => 0.0,
    };
    (v * m) as u64
}

pub fn parse_stats(json: &str) -> R<Vec<ContainerStats>> {
    #[derive(Deserialize)]
    struct S {
        name: String,
        #[serde(default)]
        cpu_percent: String,
        #[serde(default)]
        mem_usage: String,
        #[serde(default)]
        pids: String,
    }
    let t = json.trim();
    if t.is_empty() || t == "null" {
        return Ok(vec![]);
    }
    let v: Vec<S> = serde_json::from_str(t).map_err(|e| format!("bad stats output: {e}"))?;
    Ok(v.into_iter()
        .map(|s| {
            let (used, limit) = s.mem_usage.split_once('/').unwrap_or((&s.mem_usage, ""));
            ContainerStats {
                name: s.name,
                memory_bytes: parse_size(used),
                memory_limit_bytes: parse_size(limit),
                cpu_percent: s.cpu_percent.trim_end_matches('%').trim().parse().unwrap_or(0.0),
                pids: s.pids.trim().parse().unwrap_or(0),
            }
        })
        .collect())
}

pub fn parse_inspect(json: &str) -> R<ContainerInfo> {
    let v: serde_json::Value = serde_json::from_str(json.trim()).map_err(|e| format!("bad inspect output: {e}"))?;
    let c = v.get(0).ok_or("container not found")?;
    let st = &c["State"];
    let s = |v: &serde_json::Value| v.as_str().unwrap_or("").to_string();
    Ok(ContainerInfo {
        name: s(&c["Name"]),
        image: s(&c["ImageName"]),
        status: s(&st["Status"]),
        running: st["Running"].as_bool().unwrap_or(false),
        exit_code: st["ExitCode"].as_i64().unwrap_or(0),
        oom_killed: st["OOMKilled"].as_bool().unwrap_or(false),
        restarts: c["RestartCount"].as_u64().unwrap_or(0),
        started_at: s(&st["StartedAt"]),
        health: s(&st["Health"]["Status"]),
    })
}

/// One JSON object per line.
pub fn parse_events(out: &str) -> Vec<ContainerEvent> {
    out.lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l.trim()).ok())
        .map(|v| ContainerEvent {
            time: v["Time"].as_str().unwrap_or("").to_string(),
            container: v["Name"].as_str().unwrap_or("").to_string(),
            status: v["Status"].as_str().unwrap_or("").to_string(),
        })
        .filter(|e| !e.container.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Fake {
        calls: Mutex<Vec<String>>,
        reply: Mutex<Option<Out>>,
    }
    impl Exec for Fake {
        fn user_run(&self, user: &ProjectUser, argv: &[&str], t: u64) -> std::io::Result<Out> {
            self.calls.lock().unwrap().push(format!("run[{}:{t}] {}", user.name, argv.join(" ")));
            Ok(self.reply.lock().unwrap().clone().unwrap_or(Out { ok: true, ..Default::default() }))
        }
        fn user_systemctl(&self, user: &ProjectUser, args: &[&str]) -> std::io::Result<Out> {
            self.calls.lock().unwrap().push(format!("systemctl[{}] {}", user.name, args.join(" ")));
            Ok(Out { ok: true, ..Default::default() })
        }
    }

    fn user() -> ProjectUser {
        ProjectUser { name: "np-demo".into(), uid: 1500 }
    }

    #[test]
    fn names_are_whitelisted() {
        assert!(valid_unit_name("np-web.container"));
        assert!(valid_unit_name("np-net.network"));
        assert!(!valid_unit_name("web.container"));
        assert!(!valid_unit_name("np-../x.container"));
        assert!(!valid_unit_name("np-web.service"));
        assert!(!valid_unit_name("np-.container"));
        assert!(valid_service("db") && !valid_service("Db") && !valid_service("a b") && !valid_service("-x"));
        assert!(valid_image("docker.io/library/alpine:3.20"));
        assert!(valid_image("ghcr.io/x/y@sha256:abc"));
        assert!(!valid_image("--privileged"));
        assert!(!valid_image("a b"));
        assert!(!valid_image("../x"));
        assert!(!valid_container("-x") && valid_container("web"));
    }

    #[test]
    fn create_writes_root_owned_definitions_and_prunes_old_ones() {
        let d = tempfile::tempdir().unwrap();
        let f = Fake::default();
        let p = Podman { exec: &f, quadlet_root: d.path().into(), binary: "/usr/bin/podman".into() };
        let u = user();
        p.create(&u, &[UnitFile { name: "np-a.container".into(), content: "[Container]\n".into() }, UnitFile { name: "np-b.container".into(), content: "x".into() }]).unwrap();
        p.create(&u, &[UnitFile { name: "np-a.container".into(), content: "[Container]\nImage=x\n".into() }]).unwrap();
        let dir = d.path().join("1500");
        assert!(dir.join("np-a.container").exists());
        assert!(!dir.join("np-b.container").exists());
        assert_eq!(fs::read_to_string(dir.join("np-a.container")).unwrap(), "[Container]\nImage=x\n");
        let calls = f.calls.lock().unwrap();
        assert_eq!(calls.iter().filter(|c| c.ends_with("daemon-reload")).count(), 2);
        assert!(p.create(&u, &[UnitFile { name: "../../evil.container".into(), content: String::new() }]).is_err());
    }

    #[test]
    fn create_refuses_a_symlinked_folder() {
        let d = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(other.path(), d.path().join("1500")).unwrap();
        let f = Fake::default();
        let p = Podman { exec: &f, quadlet_root: d.path().into(), binary: "/usr/bin/podman".into() };
        assert!(p.create(&user(), &[UnitFile { name: "np-a.container".into(), content: String::new() }]).is_err());
        assert!(fs::read_dir(other.path()).unwrap().next().is_none());
    }

    #[test]
    fn lifecycle_goes_through_the_users_systemd() {
        let f = Fake::default();
        let p = Podman { exec: &f, quadlet_root: "/nonexistent".into(), binary: "/usr/bin/podman".into() };
        let u = user();
        p.start(&u, &["web".into(), "db".into()]).unwrap();
        p.restart(&u, &["web".into()]).unwrap();
        assert!(p.stop(&u, &["bad name".into()]).is_err());
        p.pull(&u, "docker.io/library/alpine:3.20").unwrap();
        assert!(p.pull(&u, "--help").is_err());
        let calls = f.calls.lock().unwrap();
        assert_eq!(calls[0], "systemctl[np-demo] start np-web.service np-db.service");
        assert_eq!(calls[1], "systemctl[np-demo] restart np-web.service");
        assert_eq!(calls[2], "run[np-demo:1800] /usr/bin/podman pull --quiet docker.io/library/alpine:3.20");
    }

    #[test]
    fn parses_podman_output() {
        let s = parse_stats(r#"[{"id":"f0","name":"web","cpu_percent":"12.50%","mem_usage":"139.3kB / 67.11MB","pids":"2"}]"#).unwrap();
        assert_eq!(s[0].name, "web");
        assert_eq!(s[0].memory_bytes, 139_300);
        assert_eq!(s[0].memory_limit_bytes, 67_110_000);
        assert_eq!(s[0].pids, 2);
        assert!((s[0].cpu_percent - 12.5).abs() < 1e-9);
        assert!(parse_stats("").unwrap().is_empty());
        assert_eq!(parse_size("1.5GiB"), 1_610_612_736);

        let i = parse_inspect(r#"[{"Name":"web","ImageName":"docker.io/library/alpine:3.20","State":{"Status":"exited","Running":false,"OOMKilled":true,"ExitCode":137,"StartedAt":"x","Health":{"Status":""}},"RestartCount":3}]"#).unwrap();
        assert!(i.oom_killed && !i.running && i.exit_code == 137 && i.restarts == 3);
        assert!(parse_inspect("[]").is_err());

        let e = parse_events("{\"Name\":\"web\",\"Status\":\"died\",\"Time\":\"2026-12-11T07:21:32+06:00\"}\nnot json\n{\"Name\":\"web\",\"Status\":\"start\",\"Time\":\"t\"}\n");
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].status, "died");
    }
}
