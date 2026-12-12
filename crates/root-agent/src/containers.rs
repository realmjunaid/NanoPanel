//! Container projects: Podman install and checks, per-project user
//! provisioning (subuid/subgid, linger, data folder, limits), and the bridge
//! between the runtime crate and `Host`.
//!
//! Podman never runs as root here and never inside the agent's own cgroup:
//! every Podman command is started inside the project user's systemd
//! manager (`systemd-run --user -M <user>@`), which also means it is not
//! affected by the agent's NoNewPrivileges (newuidmap needs its setuid bit).

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nanopanel_core::container::{self, RuntimeStatus};
use nanopanel_core::limits::ResourceLimits;
use nanopanel_core::site;
use nanopanel_runtime::{Exec, Out, Podman, ProjectUser};

use crate::host::{Host, Prog};
use crate::pkg;
use crate::sites::{write_atomic, Paths, R};

/// Delegates the cgroup controllers limits need to every user's systemd.
pub const DELEGATE_DROPIN: &str = "# Managed by NanoPanel: project users may set memory, CPU, I/O and\n# process limits on their own containers (rootless Podman).\n[Service]\nDelegate=cpu cpuset io memory pids\n";

/// Controllers a project needs for its limits to work.
pub const NEEDED_CONTROLLERS: [&str; 3] = ["cpu", "memory", "pids"];

/// Size of each project's subordinate uid/gid range.
pub const SUBID_COUNT: u64 = 65536;
const SUBID_MIN: u64 = 100_000;

/// Runs runtime commands through the agent's `Host`.
pub struct HostExec<'a> {
    pub host: &'a dyn Host,
    pub paths: &'a Paths,
}

fn out(o: crate::host::CmdOut) -> Out {
    Out { ok: o.ok, stdout: o.stdout, stderr: o.stderr }
}

impl Exec for HostExec<'_> {
    fn user_run(&self, user: &ProjectUser, argv: &[&str], timeout_secs: u64) -> std::io::Result<Out> {
        let machine = format!("{}@", user.name);
        let home = format!("--setenv=HOME={}", self.paths.home_root.join(&user.name).display());
        let xdg = format!("--setenv=XDG_RUNTIME_DIR=/run/user/{}", user.uid);
        let max = format!("--property=RuntimeMaxSec={}", timeout_secs.max(5));
        let mut args = vec!["--user", "-M", machine.as_str(), "--wait", "--pipe", "--collect", "--quiet", home.as_str(), xdg.as_str(), max.as_str(), "--"];
        args.extend_from_slice(argv);
        self.host.run(Prog::SystemdRun, &args).map(out)
    }
    fn user_systemctl(&self, user: &ProjectUser, args: &[&str]) -> std::io::Result<Out> {
        let machine = format!("{}@", user.name);
        let mut a = vec!["--user", "-M", machine.as_str()];
        a.extend_from_slice(args);
        self.host.run(Prog::Systemctl, &a).map(out)
    }
}

pub fn quadlet_root(paths: &Paths) -> PathBuf {
    paths.etc.join("containers/systemd/users")
}

pub fn runtime<'a>(exec: &'a HostExec<'a>) -> Podman<'a> {
    Podman { exec, quadlet_root: quadlet_root(exec.paths), binary: PathBuf::from(nanopanel_runtime::PODMAN) }
}

fn delegate_dropin(paths: &Paths) -> PathBuf {
    paths.systemd_dir.join("user@.service.d/50-nanopanel-delegate.conf")
}

fn slice_dropin(paths: &Paths, uid: u32) -> PathBuf {
    paths.systemd_dir.join(format!("user-{uid}.slice.d/50-nanopanel-limits.conf"))
}

fn apparmor_profile(paths: &Paths) -> PathBuf {
    paths.etc.join("apparmor.d").join(pkg::APPARMOR_PROFILE_NAME)
}

fn first(o: &crate::host::CmdOut) -> String {
    let t = if o.stderr.trim().is_empty() { &o.stdout } else { &o.stderr };
    t.lines().map(str::trim).filter(|l| !l.is_empty()).take(2).collect::<Vec<_>>().join(" | ")
}

/// cgroup controllers the user's systemd manager got.
pub fn user_controllers(paths: &Paths, uid: u32) -> Vec<String> {
    let p = paths.cgroup_fs.join(format!("user.slice/user-{uid}.slice/user@{uid}.service/cgroup.controllers"));
    fs::read_to_string(p).map(|t| t.split_whitespace().map(String::from).collect()).unwrap_or_default()
}

pub fn userns_restricted(paths: &Paths) -> bool {
    fs::read_to_string(paths.proc_sys.join("kernel/apparmor_restrict_unprivileged_userns")).map(|v| v.trim() == "1").unwrap_or(false)
}

/// Some AppArmor profile attached to /usr/bin/podman grants `userns`
/// (Ubuntu's own, or NanoPanel's).
pub fn podman_profile_present(paths: &Paths) -> bool {
    let Ok(rd) = fs::read_dir(paths.etc.join("apparmor.d")) else { return false };
    rd.flatten().any(|e| {
        let Ok(m) = fs::symlink_metadata(e.path()) else { return false };
        m.is_file() && fs::read_to_string(e.path()).map(|t| t.contains("/usr/bin/podman") && t.contains("userns")).unwrap_or(false)
    })
}

pub fn firewall_loaded(host: &dyn Host) -> bool {
    host.run(Prog::Nft, &["list", "table", "inet", crate::netguard::TABLE]).map(|o| o.ok).unwrap_or(false)
}

pub fn status(host: &dyn Host, paths: &Paths) -> RuntimeStatus {
    let mut s = RuntimeStatus::default();
    let have: Vec<String> = pkg::PODMAN_PACKAGES.iter().filter(|p| !pkg::installed(host, p).is_empty()).map(|p| p.to_string()).collect();
    s.missing = pkg::PODMAN_PACKAGES.iter().filter(|p| !have.iter().any(|h| h == *p)).map(|p| p.to_string()).collect();
    s.installed = s.missing.is_empty() && host.exists(Prog::Podman);
    if let Ok(o) = host.run(Prog::DpkgQuery, &["-W", "-f=${Version}", "podman"]) {
        if o.ok {
            s.version = o.stdout.trim().to_string();
        }
    }
    let active = |u: &str| host.run(Prog::Systemctl, &["is-active", "--quiet", u]).map(|o| o.ok).unwrap_or(false);
    s.root_api_off = !active("podman.socket") && !active("podman.service");
    s.delegation = fs::read_to_string(delegate_dropin(paths)).map(|t| t == DELEGATE_DROPIN).unwrap_or(false);
    s.userns_restricted = userns_restricted(paths);
    s.userns_allowed = !s.userns_restricted || podman_profile_present(paths);
    s.firewall = firewall_loaded(host);
    if !s.installed {
        s.problems.push(if s.missing.is_empty() { "Podman is not installed".into() } else { format!("missing packages: {}", s.missing.join(", ")) });
    }
    if !s.root_api_off {
        s.problems.push("root Podman's API socket is running; it must be off".into());
    }
    if !s.delegation {
        s.problems.push("RAM, CPU and process limits are not handed to project users yet (systemd drop-in missing)".into());
    }
    if !s.userns_allowed {
        s.problems.push("Ubuntu's AppArmor blocks user namespaces and no profile allows them for Podman".into());
    }
    if !s.firewall {
        s.problems.push("the outbound firewall for containers is not loaded".into());
    }
    s
}

pub fn install(host: &dyn Host, paths: &Paths) -> R<String> {
    pkg::update(host, paths)?;
    pkg::install(host, pkg::PODMAN_PACKAGES, "Podman")?;
    // root Podman's API: off and masked
    for u in pkg::ROOT_PODMAN_UNITS {
        let _ = host.run(Prog::Systemctl, &["disable", "--now", u]);
    }
    for u in ["podman.socket", "podman.service"] {
        let _ = host.run(Prog::Systemctl, &["mask", u]);
    }
    write_atomic(&delegate_dropin(paths), DELEGATE_DROPIN, 0o644)?;
    let r = host.run(Prog::Systemctl, &["daemon-reload"]).map_err(|e| format!("systemctl: {e}"))?;
    if !r.ok {
        return Err(format!("systemctl daemon-reload failed: {}", first(&r)));
    }
    ensure_apparmor(host, paths)?;
    crate::netguard::apply(host, paths)?;
    let s = status(host, paths);
    if !s.problems.is_empty() {
        return Err(format!("Podman was installed, but: {}", s.problems.join("; ")));
    }
    Ok(format!("Podman {} is installed and ready for rootless containers.", s.version))
}

/// Allow user namespaces for /usr/bin/podman through AppArmor when Ubuntu
/// restricts them. The restriction itself is never turned off.
pub fn ensure_apparmor(host: &dyn Host, paths: &Paths) -> R<()> {
    if !userns_restricted(paths) || podman_profile_present(paths) && !apparmor_profile(paths).exists() {
        return Ok(());
    }
    let f = apparmor_profile(paths);
    write_atomic(&f, pkg::APPARMOR_PROFILE, 0o644)?;
    let fs_path = f.to_string_lossy().into_owned();
    let o = host.run(Prog::ApparmorParser, &["-r", "-W", &fs_path]).map_err(|e| format!("apparmor_parser: {e}"))?;
    if !o.ok {
        let _ = fs::remove_file(&f);
        return Err(format!("AppArmor did not accept the Podman profile: {}", first(&o)));
    }
    Ok(())
}

// ---- subordinate uid/gid ranges -------------------------------------------

/// (user, start, count) of /etc/subuid or /etc/subgid.
pub fn parse_subids(text: &str) -> Vec<(String, u64, u64)> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.trim().split(':');
            let (u, s, c) = (f.next()?, f.next()?.parse().ok()?, f.next()?.parse().ok()?);
            Some((u.to_string(), s, c))
        })
        .collect()
}

/// The first free, aligned range after every existing one.
pub fn next_range(entries: &[(String, u64, u64)]) -> u64 {
    let end = entries.iter().map(|(_, s, c)| s + c).max().unwrap_or(SUBID_MIN).max(SUBID_MIN);
    end.div_ceil(SUBID_COUNT) * SUBID_COUNT
}

/// The user's one range, if it exists and overlaps nobody else's.
pub fn own_range(entries: &[(String, u64, u64)], user: &str) -> Option<(u64, u64)> {
    let mine: Vec<&(String, u64, u64)> = entries.iter().filter(|e| e.0 == user).collect();
    let [(_, s, c)] = mine.as_slice() else { return None };
    let (s, c) = (*s, *c);
    if c < SUBID_COUNT || s < SUBID_MIN {
        return None;
    }
    let overlaps = entries.iter().any(|(u, os, oc)| u != user && *os < s + c && s < os + oc);
    (!overlaps).then_some((s, c))
}

/// Make sure `user` has exactly one unique range in /etc/subuid and
/// /etc/subgid (useradd normally gives one; this checks and repairs).
fn ensure_subids(host: &dyn Host, paths: &Paths, user: &str) -> R<()> {
    for (file, flag) in [("subuid", "--add-subuids"), ("subgid", "--add-subgids")] {
        let path = paths.etc.join(file);
        let text = fs::read_to_string(&path).unwrap_or_default();
        let entries = parse_subids(&text);
        if own_range(&entries, user).is_some() {
            continue;
        }
        if entries.iter().any(|e| e.0 == user) {
            // a bad or overlapping range: take it away, then give a new one
            let del = if file == "subuid" { "--del-subuids" } else { "--del-subgids" };
            for (_, s, c) in entries.iter().filter(|e| e.0 == user) {
                let r = format!("{s}-{}", s + c - 1);
                let _ = host.run(Prog::Usermod, &[del, &r, user]);
            }
        }
        let entries = parse_subids(&fs::read_to_string(&path).unwrap_or_default());
        let start = next_range(&entries);
        let r = format!("{start}-{}", start + SUBID_COUNT - 1);
        let o = host.run(Prog::Usermod, &[flag, &r, user]).map_err(|e| format!("usermod: {e}"))?;
        if !o.ok {
            return Err(format!("could not give {user} its own {file} range: {}", first(&o)));
        }
    }
    Ok(())
}

// ---- per-project user -----------------------------------------------------

/// systemd drop-in limiting everything the project user runs: the
/// containers' own limits plus a little room for conmon and podman.
pub fn slice_limits(l: &ResourceLimits) -> String {
    format!(
        "# Managed by NanoPanel: limits of one container project (all its containers together).\n[Slice]\nMemoryMax={}M\nMemorySwapMax=0\nCPUQuota={}%\nTasksMax={}\nIOWeight={}\n",
        l.memory_mb + 128,
        l.cpu_percent,
        l.tasks + 64,
        l.io_weight
    )
}

pub fn user_of(host: &dyn Host, name: &str) -> R<ProjectUser> {
    let user = site::linux_user_for(name);
    let (uid, _) = host.user_ids(&user).ok_or_else(|| format!("Linux user {user} does not exist"))?;
    Ok(ProjectUser { name: user, uid })
}

fn mkdir_owned(host: &dyn Host, p: &Path, uid: u32, gid: u32, mode: u32) -> R<()> {
    crate::sites::mkdir(host, p, uid, gid, mode)
}

/// Create (or repair) the project's Linux user: no shell, no sudo, home
/// 0700, its own subuid/subgid range, lingering systemd manager, the data
/// folder, and the project-wide limits.
pub fn provision(host: &dyn Host, paths: &Paths, name: &str, limits: &ResourceLimits) -> R<ProjectUser> {
    site::site_name(name).map_err(|e| e.to_string())?;
    container::check_limits(limits).map_err(|e| e.to_string())?;
    let user = site::linux_user_for(name);
    let home = paths.home(name);
    if host.user_ids(&user).is_none() {
        let h = home.to_string_lossy().into_owned();
        let o = host.run(Prog::Useradd, &["--home-dir", &h, "--no-create-home", "--shell", "/usr/sbin/nologin", "--user-group", &user]).map_err(|e| format!("useradd: {e}"))?;
        if !o.ok {
            return Err(format!("could not create Linux user {user}: {}", first(&o)));
        }
    }
    let (uid, gid) = host.user_ids(&user).ok_or_else(|| format!("user {user} was not created"))?;
    if uid == 0 {
        return Err("refusing to run containers as root".into());
    }
    if let Ok(m) = fs::symlink_metadata(&home) {
        if m.file_type().is_symlink() || !m.is_dir() {
            return Err(format!("{} exists and is not a folder", home.display()));
        }
    }
    mkdir_owned(host, &home, uid, gid, 0o700)?;
    mkdir_owned(host, &home.join(container::DATA_DIR), uid, gid, 0o700)?;
    mkdir_owned(host, &home.join(container::DATA_DIR).join("volumes"), uid, gid, 0o700)?;
    for d in [".config", ".config/nanopanel", ".config/nanopanel/env"] {
        mkdir_owned(host, &home.join(d), uid, gid, 0o700)?;
    }
    ensure_subids(host, paths, &user)?;
    // limits for the whole project, root-owned: the project cannot change them
    write_atomic(&slice_dropin(paths, uid), &slice_limits(limits), 0o644)?;
    let _ = host.run(Prog::Systemctl, &["daemon-reload"]);
    let o = host.run(Prog::Loginctl, &["enable-linger", &user]).map_err(|e| format!("loginctl: {e}"))?;
    if !o.ok {
        return Err(format!("could not keep {user}'s services running: {}", first(&o)));
    }
    let unit = format!("user@{uid}.service");
    let _ = host.run(Prog::Systemctl, &["start", &unit]);
    wait_for_manager(host, paths, uid)?;
    // a manager started before the delegation drop-in has no limits yet
    let ctl = user_controllers(paths, uid);
    if paths.cgroup_fs.join("cgroup.controllers").exists() && !NEEDED_CONTROLLERS.iter().all(|c| ctl.iter().any(|x| x == c)) {
        let _ = host.run(Prog::Systemctl, &["restart", &unit]);
        wait_for_manager(host, paths, uid)?;
        let ctl = user_controllers(paths, uid);
        if !NEEDED_CONTROLLERS.iter().all(|c| ctl.iter().any(|x| x == c)) {
            return Err(format!("{user} did not get the memory, cpu and pids controllers (has: {}); limits would not work", ctl.join(" ")));
        }
    }
    Ok(ProjectUser { name: user, uid })
}

fn wait_for_manager(host: &dyn Host, paths: &Paths, uid: u32) -> R<()> {
    let bus = paths.run_dir.join(format!("user/{uid}/bus"));
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(20) {
        if bus.exists() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let _ = host;
    Err("the project user's systemd did not start".into())
}

/// Apply new limits without recreating anything.
pub fn set_limits(host: &dyn Host, paths: &Paths, uid: u32, limits: &ResourceLimits) -> R<()> {
    container::check_limits(limits).map_err(|e| e.to_string())?;
    write_atomic(&slice_dropin(paths, uid), &slice_limits(limits), 0o644)?;
    let o = host.run(Prog::Systemctl, &["daemon-reload"]).map_err(|e| format!("systemctl: {e}"))?;
    if !o.ok {
        return Err(format!("systemctl daemon-reload failed: {}", first(&o)));
    }
    Ok(())
}

/// Stop everything of a container project and undo the user's setup.
/// The user and home are removed by `sites::remove_site`.
pub fn deprovision(host: &dyn Host, paths: &Paths, name: &str, services: &[String]) {
    let Ok(u) = user_of(host, name) else { return };
    let exec = HostExec { host, paths };
    use nanopanel_runtime::ContainerRuntime;
    let _ = runtime(&exec).remove(&u, services);
    let _ = host.run(Prog::Loginctl, &["disable-linger", &u.name]);
    let _ = host.run(Prog::Systemctl, &["stop", &format!("user@{}.service", u.uid)]);
    // logind stops a user's manager with a delay; if the uid is reused by
    // the next project before that, the late stop takes the new project's
    // containers down. End the user now and wait until logind forgot it.
    let uid = u.uid.to_string();
    let _ = host.run(Prog::Loginctl, &["terminate-user", &uid]);
    for _ in 0..30 {
        match host.run(Prog::Loginctl, &["show-user", &uid, "-p", "State", "--value"]) {
            Ok(o) if o.ok && !o.stdout.trim().is_empty() => std::thread::sleep(std::time::Duration::from_secs(1)),
            _ => break,
        }
    }
    if let Some(d) = slice_dropin(paths, u.uid).parent() {
        let _ = fs::remove_dir_all(d);
    }
    let _ = host.run(Prog::Systemctl, &["daemon-reload"]);
}

/// Write each service's env file (0600, project user, outside the data
/// folder) and create the data folders the mounts need. Every path is
/// created by the agent and checked not to be a symlink.
pub fn write_env_and_dirs(host: &dyn Host, paths: &Paths, name: &str, r: &container::quadlet::Rendered) -> R<()> {
    let user = site::linux_user_for(name);
    let (uid, gid) = host.user_ids(&user).ok_or_else(|| format!("Linux user {user} does not exist"))?;
    let home = paths.home(name);
    let env_dir = home.join(".config/nanopanel/env");
    for (svc, text) in &r.env_files {
        container::service_name(svc).map_err(|e| e.to_string())?;
        let f = env_dir.join(format!("{svc}.env"));
        if fs::symlink_metadata(&f).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
            fs::remove_file(&f).map_err(|e| e.to_string())?;
        }
        write_atomic(&f, text, 0o600)?;
        host.chown(&f, uid, gid).map_err(|e| format!("chown: {e}"))?;
    }
    // remove env files of services that are gone
    if let Ok(rd) = fs::read_dir(&env_dir) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if let Some(svc) = n.strip_suffix(".env") {
                if !r.env_files.iter().any(|(s, _)| s == svc) {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
    }
    let data = home.join(container::DATA_DIR);
    for d in &r.dirs {
        let rel = container::data_path(d).map_err(|e| e.to_string())?;
        let mut cur = data.clone();
        for part in rel.split('/').filter(|p| !p.is_empty()) {
            cur.push(part);
            match fs::symlink_metadata(&cur) {
                Ok(m) if m.file_type().is_symlink() => return Err(format!("{} is a symlink", cur.display())),
                // an existing file (a config file to mount) is fine
                Ok(_) => {}
                Err(_) => crate::sites::mkdir(host, &cur, uid, gid, 0o750)?,
            }
        }
    }
    Ok(())
}

/// Install the runtime unless it is ready already (live tests).
pub fn install_check(host: &dyn Host, paths: &Paths) {
    if !status(host, paths).problems.is_empty() {
        if let Err(e) = install(host, paths) {
            panic!("container runtime not ready: {e}");
        }
    }
}

#[allow(dead_code)]
fn chmod(p: &Path, mode: u32) -> R<()> {
    fs::set_permissions(p, fs::Permissions::from_mode(mode)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{temp_paths, FakeHost};

    #[test]
    fn subid_ranges_never_overlap() {
        let e = parse_subids("ubuntu:100000:65536\nnp_a:165536:65536\nbad line\nnp_b:200000:65536\n");
        assert_eq!(e.len(), 3);
        // np_b overlaps np_a: neither is "its own" range
        assert_eq!(own_range(&e, "np_a"), None);
        assert_eq!(own_range(&e, "np_b"), None);
        assert_eq!(own_range(&e, "ubuntu"), Some((100000, 65536)));
        let ok = parse_subids("ubuntu:100000:65536\nnp_a:165536:65536\n");
        assert_eq!(own_range(&ok, "np_a"), Some((165536, 65536)));
        assert_eq!(own_range(&e, "nobody"), None);
        let n = next_range(&e);
        assert_eq!(n % SUBID_COUNT, 0);
        assert!(e.iter().all(|(_, s, c)| n >= s + c));
        assert_eq!(next_range(&[]), 131072);
        // two ranges for one user are not "its own range"
        let e = parse_subids("np_a:165536:65536\nnp_a:231072:65536\n");
        assert_eq!(own_range(&e, "np_a"), None);
    }

    #[test]
    fn slice_limits_leave_room_for_podman_only() {
        let l = ResourceLimits::preset(nanopanel_core::limits::Preset::Small);
        let s = slice_limits(&l);
        assert!(s.contains("MemoryMax=640M\nMemorySwapMax=0\nCPUQuota=50%\nTasksMax=320\n"), "{s}");
    }

    #[test]
    fn runtime_commands_run_in_the_users_systemd() {
        let d = tempfile::tempdir().unwrap();
        let paths = temp_paths(d.path(), false);
        let h = FakeHost::new(false);
        let exec = HostExec { host: &h, paths: &paths };
        let u = ProjectUser { name: "np_demo".into(), uid: 1234 };
        exec.user_run(&u, &["/usr/bin/podman", "ps"], 30).unwrap();
        exec.user_systemctl(&u, &["start", "np-web.service"]).unwrap();
        let calls = h.calls.lock().unwrap();
        assert!(calls[0].starts_with("SystemdRun --user -M np_demo@ --wait --pipe --collect --quiet --setenv=HOME="), "{}", calls[0]);
        assert!(calls[0].contains("--setenv=XDG_RUNTIME_DIR=/run/user/1234 --property=RuntimeMaxSec=30 -- /usr/bin/podman ps"), "{}", calls[0]);
        assert_eq!(calls[1], "Systemctl --user -M np_demo@ start np-web.service");
    }

    #[test]
    fn apparmor_profile_only_when_needed_and_restriction_stays() {
        let d = tempfile::tempdir().unwrap();
        let paths = temp_paths(d.path(), false);
        let h = FakeHost::new(false);
        // no restriction: nothing written
        ensure_apparmor(&h, &paths).unwrap();
        assert!(!apparmor_profile(&paths).exists());
        fs::create_dir_all(paths.proc_sys.join("kernel")).unwrap();
        fs::write(paths.proc_sys.join("kernel/apparmor_restrict_unprivileged_userns"), "1\n").unwrap();
        ensure_apparmor(&h, &paths).unwrap();
        let p = fs::read_to_string(apparmor_profile(&paths)).unwrap();
        assert!(p.contains("profile nanopanel-podman /usr/bin/podman") && p.contains("userns,"));
        assert!(h.calls.lock().unwrap().iter().any(|c| c.starts_with("ApparmorParser -r -W")));
        // the sysctl is never touched
        assert!(!h.calls.lock().unwrap().iter().any(|c| c.contains("apparmor_restrict")));
        assert_eq!(fs::read_to_string(paths.proc_sys.join("kernel/apparmor_restrict_unprivileged_userns")).unwrap(), "1\n");
        let s = status(&h, &paths);
        assert!(s.userns_restricted && s.userns_allowed);
    }
}
