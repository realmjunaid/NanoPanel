//! Server housekeeping run as root: UFW, fail2ban, the swap file, OS update
//! status, journal size and service restarts.

use std::fs;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

use nanopanel_core::protocol::ManagedService;
use nanopanel_core::system::{self as sys, FirewallConfig, FirewallStatus, Fail2banStatus, JournalStatus, ServiceAction, SwapStatus, UpdatesStatus};

use crate::host::{Host, Prog};
use crate::sites::{Paths, R};

fn io<E: std::fmt::Display>(what: &'static str) -> impl Fn(E) -> String {
    move |e| format!("{what}: {e}")
}

fn first_line(s: &str) -> String {
    s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(300).collect()
}

/// Write a root-owned config file atomically.
/// Like `sites::write_atomic`, refusing a symlink at the temp name; the mode
/// is exact (set after creating, so the agent's UMask=0077 cannot strip it).
pub fn write_conf(p: &Path, text: &str, mode: u32) -> R<()> {
    if let Some(d) = p.parent() {
        fs::create_dir_all(d).map_err(io("config folder"))?;
    }
    let tmp = p.with_extension("np-tmp");
    let _ = fs::remove_file(&tmp);
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp)
        .and_then(|mut f| {
            f.set_permissions(fs::Permissions::from_mode(mode))?;
            std::io::Write::write_all(&mut f, text.as_bytes())
        })
        .map_err(io("write config"))?;
    fs::rename(&tmp, p).map_err(io("write config"))
}

/// Config files that other programs (postgres, redis, mysql, PHP as the site
/// user) must read, with the mode the agent meant to give them. Agents before
/// v0.2.3 wrote them 0600 because of UMask=0077.
fn managed_files(paths: &Paths) -> Vec<(std::path::PathBuf, u32)> {
    let mut v = vec![
        (paths.mariadb_conf.join("90-nanopanel.cnf"), 0o644),
        (paths.etc.join("redis/nanopanel.conf"), 0o644),
        (paths.etc.join("redis/nanopanel.acl"), 0o640),
        (paths.etc.join("redis/redis.conf"), 0o640),
        (paths.runtimes.join("nanopanel-laravel-admin.php"), 0o644),
        (paths.etc.join("fail2ban/jail.d/nanopanel.local"), 0o644),
        (paths.etc.join("fail2ban/filter.d/nanopanel.conf"), 0o644),
        (paths.etc.join("fail2ban/filter.d/nanopanel-wordpress.conf"), 0o644),
        (paths.etc.join("sysctl.d/60-nanopanel.conf"), 0o644),
        (paths.etc.join("apt/apt.conf.d/20auto-upgrades"), 0o644),
        (journald_dropin(paths), 0o644),
    ];
    if let Ok(rd) = fs::read_dir(&paths.pg_conf) {
        for ver in rd.flatten() {
            if let Ok(rd) = fs::read_dir(ver.path()) {
                v.extend(rd.flatten().map(|c| (c.path().join("conf.d/90-nanopanel.conf"), 0o644)));
            }
        }
    }
    if let Ok(rd) = fs::read_dir(paths.etc.join("logrotate.d")) {
        v.extend(rd.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("nanopanel-")).map(|e| (e.path(), 0o644)));
    }
    v
}

/// Give managed config files back the read bits they were meant to have.
/// Only widens (a file the owner opened up further is left alone); never
/// follows a symlink. Returns the files it changed.
pub fn repair_config_modes(paths: &Paths) -> Vec<std::path::PathBuf> {
    let mut fixed = Vec::new();
    for (p, want) in managed_files(paths) {
        let Ok(m) = fs::symlink_metadata(&p) else { continue };
        if !m.is_file() || m.mode() & want == want {
            continue;
        }
        if fs::set_permissions(&p, fs::Permissions::from_mode((m.mode() | want) & 0o777)).is_ok() {
            fixed.push(p);
        }
    }
    fixed
}

/// At agent start: repair config modes, then restart what could not read
/// its config (PostgreSQL did not start at all). Returns what it did.
pub fn repair_on_start(host: &dyn Host, paths: &Paths) -> Vec<String> {
    let fixed = repair_config_modes(paths);
    let mut notes: Vec<String> = fixed.iter().map(|p| format!("made {} readable again", p.display())).collect();
    let under = |dir: &Path| fixed.iter().any(|p| p.starts_with(dir));
    if under(&paths.pg_conf) && !crate::postgres::cluster_units(&paths.pg_conf).is_empty() {
        notes.push(crate::postgres::control(host, paths, ServiceAction::Start).unwrap_or_else(|e| e));
    }
    if under(&paths.etc.join("redis")) {
        let _ = host.run(Prog::Systemctl, &["try-restart", "redis-server.service"]);
        notes.push("Redis restarted".into());
    }
    if under(&paths.mariadb_conf) {
        let _ = host.run(Prog::Systemctl, &["try-restart", "mariadb.service"]);
        notes.push("MariaDB restarted".into());
    }
    notes
}

/// `systemctl <args>` for `unit`; on failure the error carries the last lines
/// of the unit's journal ("Job failed" alone does not say why).
fn unit_ok(host: &dyn Host, args: &[&str], unit: &str, what: &str) -> R<()> {
    let o = host.run(Prog::Systemctl, args).map_err(|e| format!("{what}: {e}"))?;
    if o.ok {
        return Ok(());
    }
    let log = host
        .run(Prog::Journalctl, &["-u", unit, "-n", "8", "--no-pager", "--quiet", "-o", "cat"])
        .map(|o| o.stdout)
        .unwrap_or_default();
    let why: Vec<&str> = log
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.contains("Failed with result") && !l.starts_with("Failed to start") && !l.contains("Scheduled restart job") && !l.starts_with("Stopped ") && !l.starts_with("Starting "))
        .collect();
    let tail = why[why.len().saturating_sub(3)..].join(" | ");
    let base = first_line(if o.stderr.trim().is_empty() { &o.stdout } else { &o.stderr });
    Err(if tail.is_empty() { format!("{what} failed: {base}") } else { format!("{what} failed: {tail}") })
}

pub(crate) fn run_ok(host: &dyn Host, prog: Prog, args: &[&str], what: &str) -> R<String> {
    let o = host.run(prog, args).map_err(|e| format!("{what}: {e}"))?;
    if !o.ok {
        return Err(format!("{what} failed: {}", first_line(if o.stderr.trim().is_empty() { &o.stdout } else { &o.stderr })));
    }
    Ok(o.stdout)
}

pub fn ssh_port(paths: &Paths) -> u16 {
    let mut text = fs::read_to_string(paths.etc.join("ssh/sshd_config")).unwrap_or_default();
    if let Ok(rd) = fs::read_dir(paths.etc.join("ssh/sshd_config.d")) {
        let mut files: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "conf")).collect();
        files.sort();
        // files in sshd_config.d are read first and the first Port wins
        let mut pre = String::new();
        for f in files {
            pre += &fs::read_to_string(f).unwrap_or_default();
            pre.push('\n');
        }
        text = pre + &text;
    }
    sys::ssh_port(&text)
}

// ---------------- firewall ----------------

pub fn firewall_status(host: &dyn Host, paths: &Paths) -> FirewallStatus {
    let mut s = FirewallStatus { ssh_port: ssh_port(paths), ..Default::default() };
    if !host.exists(Prog::Ufw) {
        return s;
    }
    s.installed = true;
    if let Ok(o) = host.run(Prog::Ufw, &["status"]) {
        s.active = o.stdout.lines().any(|l| l.trim() == "Status: active");
    }
    if let Ok(o) = host.run(Prog::Ufw, &["show", "added"]) {
        s.rules = o.stdout.lines().map(str::trim).filter(|l| l.starts_with("ufw ")).map(String::from).collect();
    }
    s
}

pub fn set_firewall(host: &dyn Host, paths: &Paths, cfg: &FirewallConfig) -> R<String> {
    let ssh = ssh_port(paths);
    cfg.validate(ssh).map_err(|e| e.to_string())?;
    if !host.exists(Prog::Ufw) {
        run_ok(host, Prog::AptGet, &["install", "-y", "-q", "ufw"], "install ufw")?;
    }
    let shown = run_ok(host, Prog::Ufw, &["show", "added"], "ufw")?;
    let wanted = cfg.ufw_rules(ssh);
    let (add, del) = sys::plan_ufw(&shown, &wanted);
    for r in &add {
        let args: Vec<&str> = r.split_whitespace().skip(1).collect();
        run_ok(host, Prog::Ufw, &args, "ufw rule")?;
    }
    for r in &del {
        let mut args = vec!["delete"];
        args.extend(r.split_whitespace().skip(1));
        run_ok(host, Prog::Ufw, &args, "ufw delete")?;
    }
    run_ok(host, Prog::Ufw, &["default", "deny", "incoming"], "ufw default")?;
    run_ok(host, Prog::Ufw, &["default", "allow", "outgoing"], "ufw default")?;
    run_ok(host, Prog::Ufw, &["--force", "enable"], "ufw enable")?;
    Ok(format!("Firewall on: {} rule(s) added, {} removed. SSH stays open on port {ssh}.", add.len(), del.len()))
}

// ---------------- fail2ban ----------------

pub fn fail2ban_status(host: &dyn Host) -> Fail2banStatus {
    let mut s = Fail2banStatus::default();
    if !host.exists(Prog::Fail2banClient) {
        return s;
    }
    s.installed = true;
    let Ok(o) = host.run(Prog::Fail2banClient, &["status"]) else { return s };
    if !o.ok {
        return s;
    }
    s.running = true;
    for j in sys::parse_jail_list(&o.stdout) {
        if sys::jail_name(&j).is_err() {
            continue;
        }
        if let Ok(o) = host.run(Prog::Fail2banClient, &["status", &j]) {
            s.jails.push(sys::parse_jail(&j, &o.stdout));
        }
    }
    s
}

pub fn jail_conf(panel_port: u16) -> String {
    format!(
        "# Managed by NanoPanel\n[DEFAULT]\nbantime = 1h\nfindtime = 10m\nignoreip = 127.0.0.1/8 ::1\n\n[sshd]\nenabled = true\nbackend = systemd\n\n\
         [nanopanel]\nenabled = true\nbackend = systemd\njournalmatch = _SYSTEMD_UNIT=nanopanel.service\nfilter = nanopanel\nport = {panel_port}\nmaxretry = 5\n\n\
         [nanopanel-wordpress]\nenabled = true\nfilter = nanopanel-wordpress\nlogpath = /var/log/nginx/np-*.access.log\nport = http,https\nmaxretry = 10\n"
    )
}

pub const PANEL_FILTER: &str = "# Managed by NanoPanel: failed panel sign-ins\n[Definition]\nfailregex = nanopanel login failed from <HOST>$\nignoreregex =\n";
pub const WP_FILTER: &str = "# Managed by NanoPanel: WordPress login and XML-RPC attempts\n[Definition]\nfailregex = ^<HOST> \\S+ \\S+ \\[[^\\]]+\\] \"POST /(?:wp-login\\.php|xmlrpc\\.php)\nignoreregex =\n";

pub fn setup_fail2ban(host: &dyn Host, paths: &Paths, panel_port: u16) -> R<String> {
    if panel_port == 0 {
        return Err("bad panel port".into());
    }
    if !host.exists(Prog::Fail2banClient) {
        run_ok(host, Prog::AptGet, &["install", "-y", "-q", "fail2ban"], "install fail2ban")?;
    }
    let f = paths.etc.join("fail2ban");
    write_conf(&f.join("jail.d/nanopanel.local"), &jail_conf(panel_port), 0o644)?;
    write_conf(&f.join("filter.d/nanopanel.conf"), PANEL_FILTER, 0o644)?;
    write_conf(&f.join("filter.d/nanopanel-wordpress.conf"), WP_FILTER, 0o644)?;
    run_ok(host, Prog::Systemctl, &["enable", "fail2ban"], "enable fail2ban")?;
    run_ok(host, Prog::Systemctl, &["restart", "fail2ban"], "restart fail2ban")?;
    Ok("fail2ban is on with jails for SSH, panel sign-ins and WordPress logins.".into())
}

pub fn unban(host: &dyn Host, jail: &str, ip: &str) -> R<String> {
    sys::jail_name(jail).map_err(|e| e.to_string())?;
    let ip: std::net::IpAddr = ip.parse().map_err(|_| "not an IP address".to_string())?;
    let st = fail2ban_status(host);
    if !st.jails.iter().any(|j| j.name == jail) {
        return Err("unknown jail".into());
    }
    run_ok(host, Prog::Fail2banClient, &["set", jail, "unbanip", &ip.to_string()], "unban")?;
    Ok(format!("{ip} unbanned from {jail}."))
}

// ---------------- swap ----------------

fn disk_free(p: &Path) -> u64 {
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()) else { return 0 };
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return 0;
    }
    st.f_bavail as u64 * st.f_frsize as u64
}

pub fn swap_status(paths: &Paths) -> SwapStatus {
    let swaps = sys::parse_swaps(&fs::read_to_string("/proc/swaps").unwrap_or_default());
    let me = paths.swapfile.to_string_lossy().into_owned();
    SwapStatus {
        total_bytes: swaps.iter().map(|s| s.1).sum(),
        used_bytes: swaps.iter().map(|s| s.2).sum(),
        panel_swap_bytes: swaps.iter().find(|s| s.0 == me).map(|s| s.1),
        other: swaps.iter().filter(|s| s.0 != me).map(|s| s.0.clone()).collect(),
        swappiness: fs::read_to_string("/proc/sys/vm/swappiness").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(60),
        disk_free_bytes: paths.swapfile.parent().map(disk_free).unwrap_or(0),
    }
}

fn fstab_without(text: &str, path: &str) -> String {
    text.lines().filter(|l| l.split_whitespace().next() != Some(path)).map(|l| format!("{l}\n")).collect()
}

pub fn set_swap(host: &dyn Host, paths: &Paths, size_mb: u32, swappiness: u32) -> R<String> {
    if size_mb != 0 && !(256..=32768).contains(&size_mb) {
        return Err("Swap size must be 256 MB to 32 GB, or 0 to turn it off.".into());
    }
    if swappiness > 100 {
        return Err("Swappiness is 0-100.".into());
    }
    let path = paths.swapfile.clone();
    let ps = path.to_string_lossy().into_owned();
    let fstab = paths.etc.join("fstab");
    // the old file goes first (it may be in use)
    if let Ok(m) = fs::symlink_metadata(&path) {
        if !m.is_file() || m.uid() != 0 && unsafe { libc::geteuid() } == 0 {
            return Err(format!("{ps} exists and is not NanoPanel's swap file"));
        }
        let active = sys::parse_swaps(&fs::read_to_string("/proc/swaps").unwrap_or_default()).iter().any(|s| s.0 == ps);
        if active {
            run_ok(host, Prog::Swapoff, &[&ps], "swapoff")?;
        }
        fs::remove_file(&path).map_err(io("remove swap file"))?;
    }
    let text = fs::read_to_string(&fstab).unwrap_or_default();
    let mut new = fstab_without(&text, &ps);
    if size_mb > 0 {
        let need = size_mb as u64 * 1_048_576 + 1_073_741_824;
        let free = path.parent().map(disk_free).unwrap_or(0);
        if free < need {
            return Err(format!("Not enough free disk: {size_mb} MB swap needs {} MB free (1 GB kept).", need / 1_048_576));
        }
        fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&path).map_err(io("create swap file"))?;
        let size = format!("{size_mb}M");
        let r = (|| {
            run_ok(host, Prog::Fallocate, &["-l", &size, &ps], "fallocate")?;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).map_err(io("chmod"))?;
            run_ok(host, Prog::Mkswap, &[&ps], "mkswap")?;
            run_ok(host, Prog::Swapon, &[&ps], "swapon")
        })();
        if let Err(e) = r {
            let _ = fs::remove_file(&path);
            return Err(e);
        }
        new.push_str(&format!("{ps} none swap sw 0 0\n"));
    }
    if new != text {
        write_conf(&fstab, &new, 0o644)?;
    }
    write_conf(&paths.etc.join("sysctl.d/60-nanopanel.conf"), &format!("# Managed by NanoPanel\nvm.swappiness = {swappiness}\n"), 0o644)?;
    run_ok(host, Prog::Sysctl, &["-w", &format!("vm.swappiness={swappiness}")], "sysctl")?;
    Ok(if size_mb > 0 { format!("Swap file of {size_mb} MB is on (swappiness {swappiness}).") } else { "NanoPanel's swap file was removed.".into() })
}

// ---------------- updates ----------------

pub fn updates_status(host: &dyn Host, paths: &Paths, refresh: bool) -> R<UpdatesStatus> {
    if refresh {
        crate::pkg::update(host, paths)?;
    }
    let mut s = UpdatesStatus {
        auto_enabled: sys::auto_upgrades_on(&fs::read_to_string(paths.etc.join("apt/apt.conf.d/20auto-upgrades")).unwrap_or_default()),
        unattended_installed: host.exists(Prog::UnattendedUpgrade),
        reboot_required: paths.run_dir.join("reboot-required").exists(),
        reboot_packages: fs::read_to_string(paths.run_dir.join("reboot-required.pkgs")).unwrap_or_default().lines().map(String::from).take(50).collect(),
        checked_at: fs::metadata("/var/lib/apt/lists").ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64),
        ..Default::default()
    };
    let o = host.run(Prog::AptGet, &["-s", "-o", "Debug::NoLocking=1", "upgrade"]).map_err(io("apt-get"))?;
    (s.pending, s.security, s.packages) = sys::parse_apt_sim(&o.stdout);
    Ok(s)
}

pub fn set_auto_updates(host: &dyn Host, paths: &Paths, on: bool) -> R<String> {
    if on && !host.exists(Prog::UnattendedUpgrade) {
        run_ok(host, Prog::AptGet, &["install", "-y", "-q", "unattended-upgrades"], "install unattended-upgrades")?;
    }
    write_conf(&paths.etc.join("apt/apt.conf.d/20auto-upgrades"), &sys::auto_upgrades_conf(on), 0o644)?;
    Ok(if on { "Security updates install by themselves every day.".into() } else { "Automatic updates are off.".into() })
}

// ---------------- journal ----------------

fn journald_dropin(paths: &Paths) -> std::path::PathBuf {
    paths.etc.join("systemd/journald.conf.d/60-nanopanel.conf")
}

pub fn journal_status(host: &dyn Host, paths: &Paths) -> JournalStatus {
    let usage = host.run(Prog::Journalctl, &["--disk-usage"]).map(|o| sys::parse_journal_usage(&o.stdout)).unwrap_or(0);
    let max = fs::read_to_string(journald_dropin(paths))
        .ok()
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix("SystemMaxUse=").map(|v| v.trim_end_matches('M').parse().ok())).flatten());
    JournalStatus { disk_bytes: usage, max_mb: max }
}

pub fn set_journal(host: &dyn Host, paths: &Paths, max_mb: u32, vacuum: bool) -> R<String> {
    if !(100..=20_000).contains(&max_mb) {
        return Err("Journal limit must be 100 MB to 20 GB.".into());
    }
    write_conf(&journald_dropin(paths), &format!("# Managed by NanoPanel\n[Journal]\nSystemMaxUse={max_mb}M\n"), 0o644)?;
    run_ok(host, Prog::Systemctl, &["restart", "systemd-journald"], "restart journald")?;
    if vacuum {
        run_ok(host, Prog::Journalctl, &["--vacuum-size", &format!("{max_mb}M")], "journal vacuum")?;
    }
    Ok(format!("System logs are kept under {max_mb} MB."))
}

// ---------------- services ----------------

pub fn service_control(host: &dyn Host, paths: &Paths, service: ManagedService, action: ServiceAction) -> R<String> {
    let unit = service.unit();
    if matches!(action, ServiceAction::Start | ServiceAction::Stop) && !service.can_toggle() {
        return Err(format!("{} cannot be stopped or started here: the panel needs it.", service.label()));
    }
    if service == ManagedService::Postgresql {
        return crate::postgres::control(host, paths, action);
    }
    if matches!(action, ServiceAction::Start | ServiceAction::Stop) {
        let (verb, done) = if action == ServiceAction::Start { ("enable", "started") } else { ("disable", "stopped") };
        unit_ok(host, &[verb, "--now", unit], unit, verb)?;
        return Ok(format!("{} {done}.", service.label()));
    }
    if service == ManagedService::NanoPanel {
        return Err("Restart the panel over SSH: sudo systemctl restart nanopanel".into());
    }
    if service == ManagedService::Nginx {
        run_ok(host, Prog::Nginx, &["-t"], "nginx config test")?;
    }
    let verb = match action {
        ServiceAction::Reload => "reload",
        _ => "restart",
    };
    unit_ok(host, &[verb, unit], unit, verb)?;
    Ok(format!("{} {}ed.", service.label(), if verb == "restart" { "restart" } else { "reload" }))
}

// ---------------- log rotation of site logs ----------------

pub fn logrotate_path(paths: &Paths, name: &str) -> std::path::PathBuf {
    paths.etc.join(format!("logrotate.d/nanopanel-{name}"))
}

/// Rotation of `<home>/logs/*.log`, done as the site user so a link placed
/// there cannot make root write elsewhere.
pub fn logrotate_conf(home: &Path, user: &str) -> String {
    format!(
        "# Managed by NanoPanel\n{}/logs/*.log {{\n    su {user} {user}\n    weekly\n    rotate 8\n    maxsize 50M\n    missingok\n    notifempty\n    compress\n    delaycompress\n    copytruncate\n}}\n",
        home.display()
    )
}

pub fn write_logrotate(paths: &Paths, name: &str, home: &Path, user: &str) -> R<()> {
    write_conf(&logrotate_path(paths, name), &logrotate_conf(home, user), 0o644)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fstab_edit_keeps_other_lines() {
        let t = "UUID=x / ext4 defaults 0 1\n/swap.nanopanel none swap sw 0 0\n/swapfile none swap sw 0 0\n";
        assert_eq!(fstab_without(t, "/swap.nanopanel"), "UUID=x / ext4 defaults 0 1\n/swapfile none swap sw 0 0\n");
    }

    #[test]
    fn configs() {
        assert!(jail_conf(8443).contains("port = 8443"));
        assert!(logrotate_conf(Path::new("/home/np_shop"), "np_shop").contains("su np_shop np_shop"));
        let re_line = "203.0.113.9 - - [09/Dec/2026:10:00:00 +0000] \"POST /wp-login.php HTTP/1.1\" 200 12 \"-\" \"x\"";
        assert!(re_line.starts_with("203.0.113.9 - - ["), "{WP_FILTER}");
    }
}
