//! Site lifecycle: users, folders, Nginx/OLS config with test-and-rollback,
//! and local backups.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use nanopanel_core::protocol::{BackupInfo, CertInfo, CertMethod, WebStack};
use nanopanel_core::site::{self, BackupReason, PhpVersion, SiteKind, SiteSpec};

use crate::host::{CmdOut, Host, Prog};

/// Filesystem locations. `Paths::system()` in production, temp dirs in tests.
#[derive(Debug, Clone)]
pub struct Paths {
    pub nginx_conf_dir: PathBuf,
    pub ols_root: PathBuf,
    pub home_root: PathBuf,
    pub backups: PathBuf,
    pub state: PathBuf,
    pub letsencrypt_live: PathBuf,
    pub acme_webroot: PathBuf,
    pub cloudflare_ini: PathBuf,
    pub systemd_dir: PathBuf,
    pub runtimes: PathBuf,
    /// Zip uploads written by the web panel.
    pub uploads: PathBuf,
    pub deploy_logs: PathBuf,
    /// cgroup v2 folder of system services.
    pub cgroup_root: PathBuf,
    pub mariadb_conf: PathBuf,
    /// /etc/postgresql (one folder per major version)
    pub pg_conf: PathBuf,
    pub nginx_logs: PathBuf,
    /// Root of system configuration (/etc): fstab, logrotate.d, sysctl.d, apt, fail2ban, ssh.
    pub etc: PathBuf,
    pub swapfile: PathBuf,
    /// /run (reboot-required marker).
    pub run_dir: PathBuf,
    /// Where the panel's binaries are installed.
    pub bin_dir: PathBuf,
    /// Self-update state: previous binaries, pending marker, last result.
    pub update_dir: PathBuf,
    /// /proc/net (tcp, tcp6): which ports are listening.
    pub proc_net: PathBuf,
    /// PostgreSQL data (/var/lib/postgresql).
    pub pg_data: PathBuf,
    /// cgroup v2 root (/sys/fs/cgroup): user slices of container projects.
    pub cgroup_fs: PathBuf,
    /// /proc/sys (AppArmor user namespace restriction).
    pub proc_sys: PathBuf,
    /// ClamAV signatures (/var/lib/clamav).
    pub clamav_db: PathBuf,
    /// /proc/meminfo (free memory before turning ClamAV on).
    pub meminfo: PathBuf,
    pub mariadb_slow_log: PathBuf,
    /// PostgreSQL's logs (/var/log/postgresql).
    pub pg_logs: PathBuf,
}

impl Paths {
    pub fn system() -> Paths {
        Paths {
            nginx_conf_dir: "/etc/nginx/conf.d".into(),
            ols_root: "/usr/local/lsws".into(),
            home_root: site::HOME_ROOT.into(),
            backups: "/var/backups/nanopanel".into(),
            state: "/etc/nanopanel/sites".into(),
            letsencrypt_live: site::LETSENCRYPT_LIVE.into(),
            acme_webroot: site::ACME_WEBROOT.into(),
            cloudflare_ini: "/etc/nanopanel/cloudflare.ini".into(),
            systemd_dir: "/etc/systemd/system".into(),
            runtimes: nanopanel_core::app::RUNTIMES_DIR.into(),
            uploads: "/var/lib/nanopanel/uploads".into(),
            deploy_logs: "/var/log/nanopanel/deploys".into(),
            cgroup_root: "/sys/fs/cgroup/system.slice".into(),
            mariadb_conf: "/etc/mysql/mariadb.conf.d".into(),
            pg_conf: "/etc/postgresql".into(),
            nginx_logs: "/var/log/nginx".into(),
            etc: "/etc".into(),
            swapfile: "/swap.nanopanel".into(),
            run_dir: "/run".into(),
            bin_dir: "/usr/local/bin".into(),
            update_dir: "/opt/nanopanel/update".into(),
            proc_net: "/proc/net".into(),
            pg_data: "/var/lib/postgresql".into(),
            cgroup_fs: "/sys/fs/cgroup".into(),
            proc_sys: "/proc/sys".into(),
            clamav_db: "/var/lib/clamav".into(),
            meminfo: "/proc/meminfo".into(),
            mariadb_slow_log: nanopanel_core::mariadb::SLOW_LOG_FILE.into(),
            pg_logs: "/var/log/postgresql".into(),
        }
    }
    pub fn nginx_conf(&self, name: &str) -> PathBuf {
        self.nginx_conf_dir.join(format!("np-{name}.conf"))
    }
    fn ols_main(&self) -> PathBuf {
        self.ols_root.join("conf/httpd_config.conf")
    }
    fn ols_vhost_dir(&self, name: &str) -> PathBuf {
        self.ols_root.join(format!("conf/vhosts/np_{name}"))
    }
    pub fn home(&self, name: &str) -> PathBuf {
        self.home_root.join(site::linux_user_for(name))
    }
    fn state_file(&self, name: &str) -> PathBuf {
        self.state.join(format!("{name}.json"))
    }
    pub(crate) fn backup_dir(&self, name: &str) -> PathBuf {
        self.backups.join(name)
    }
}

pub type R<T> = Result<T, String>;

fn io<E: std::fmt::Display>(ctx: &str) -> impl FnOnce(E) -> String + '_ {
    move |e| format!("{ctx}: {e}")
}

/// Write a file atomically (temp file + rename) with the given mode.
/// Write `path` atomically with exactly `mode`. The mode is set with fchmod
/// after creating the file: the agent runs with UMask=0077, which would
/// otherwise turn 0644 into 0600 (PostgreSQL then could not read its config).
pub fn write_atomic(path: &Path, content: &str, mode: u32) -> R<()> {
    let dir = path.parent().ok_or("bad path")?;
    fs::create_dir_all(dir).map_err(io("create dir"))?;
    let tmp = dir.join(format!(".{}.tmp", path.file_name().unwrap().to_string_lossy()));
    let _ = fs::remove_file(&tmp);
    let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp).map_err(io("write temp file"))?;
    f.set_permissions(fs::Permissions::from_mode(mode)).map_err(io("chmod temp file"))?;
    f.write_all(content.as_bytes()).map_err(io("write temp file"))?;
    f.sync_all().map_err(io("sync"))?;
    fs::rename(&tmp, path).map_err(io("rename"))?;
    Ok(())
}

/// Previous content of a file, to roll back to.
pub(crate) fn snapshot(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

pub(crate) fn restore(path: &Path, old: Option<String>) {
    match old {
        Some(c) => {
            let _ = write_atomic(path, &c, 0o644);
        }
        None => {
            let _ = fs::remove_file(path);
        }
    }
}

fn first_lines(s: &str, n: usize) -> String {
    s.lines().filter(|l| !l.trim().is_empty()).take(n).collect::<Vec<_>>().join(" | ")
}

/// `openlitespeed -t` exits non-zero for the stock Example vhost's uid/gid
/// warnings, even though the server keeps running. Those lines are not a
/// rejected config. Anything else is.
fn ols_config_rejected(t: &CmdOut) -> Option<String> {
    if t.ok {
        return None;
    }
    let text = format!("{}\n{}", t.stderr, t.stdout);
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let harmless = !lines.is_empty()
        && lines.iter().all(|l| {
            let u = l.to_ascii_lowercase();
            u.contains("[warn]") && u.contains("example") && (u.contains("uid") || u.contains("gid"))
        });
    if harmless { None } else { Some(first_lines(&text, 3)) }
}

pub fn load_specs(paths: &Paths) -> Vec<SiteSpec> {
    let mut v = Vec::new();
    if let Ok(rd) = fs::read_dir(&paths.state) {
        for e in rd.flatten() {
            if e.path().extension().map(|x| x == "json").unwrap_or(false) {
                if let Ok(t) = fs::read_to_string(e.path()) {
                    if let Ok(s) = serde_json::from_str::<SiteSpec>(&t) {
                        if s.validate().is_ok() {
                            v.push(s);
                        }
                    }
                }
            }
        }
    }
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

pub fn web_stack(host: &dyn Host, paths: &Paths) -> WebStack {
    WebStack {
        nginx: host.exists(Prog::Nginx),
        openlitespeed: host.exists(Prog::Lswsctrl),
        php: PhpVersion::ALL
            .into_iter()
            .filter(|v| paths.ols_root.join(v.lsphp()).join("bin/lsphp").exists())
            .collect(),
        node: crate::apps::installed_node(paths),
        python: host.exists(Prog::Python3),
    }
}

/// The group the web server reads files with.
pub(crate) fn web_group(kind: SiteKind) -> Option<&'static str> {
    match kind {
        _ if kind.is_php() => Some("nogroup"),
        SiteKind::Static => Some("www-data"),
        // apps are reached through a port; the web server reads no files
        _ => None,
    }
}

fn ensure_user(host: &dyn Host, spec: &SiteSpec) -> R<(u32, u32)> {
    let user = spec.linux_user();
    if let Some(ids) = host.user_ids(&user) {
        return Ok(ids);
    }
    let home = spec.home();
    let out = host
        .run(Prog::Useradd, &["--home-dir", &home, "--no-create-home", "--shell", "/usr/sbin/nologin", "--user-group", &user])
        .map_err(io("useradd"))?;
    if !out.ok {
        return Err(format!("could not create Linux user {user}: {}", first_lines(&out.stderr, 2)));
    }
    host.user_ids(&user).ok_or_else(|| format!("user {user} was not created"))
}

fn ensure_dirs(host: &dyn Host, paths: &Paths, spec: &SiteSpec, uid: u32, gid: u32) -> R<()> {
    let home = paths.home(&spec.name);
    let web_gid = web_group(spec.kind).and_then(|g| host.group_gid(g)).unwrap_or(gid);
    if let Ok(m) = fs::symlink_metadata(&home) {
        if m.file_type().is_symlink() || !m.is_dir() {
            return Err(format!("{} exists and is not a folder", home.display()));
        }
    }
    // home: owner rwx, web server group can enter (x) and read (r)
    mkdir(host, &home, uid, web_gid, 0o750)?;
    if spec.kind.is_app() {
        for d in ["releases", "shared", "logs"] {
            mkdir(host, &home.join(d), uid, gid, 0o750)?;
        }
        mkdir(host, &home.join("tmp"), uid, gid, 0o700)?;
        let env = home.join("shared/.env");
        if fs::symlink_metadata(&env).is_err() {
            write_atomic(&env, "# Managed by NanoPanel\n", 0o600)?;
            host.chown(&env, uid, gid).map_err(io("chown"))?;
        }
        return Ok(());
    }
    let docroot = home.join(spec.kind.docroot());
    if spec.kind == SiteKind::Laravel {
        mkdir(host, &home.join("app"), uid, web_gid, 0o2750)?;
    }
    // setgid so new files keep the web server group
    mkdir(host, &docroot, uid, web_gid, 0o2750)?;
    mkdir(host, &home.join("logs"), uid, gid, 0o750)?;
    mkdir(host, &home.join("tmp"), uid, gid, 0o700)?;
    let empty = fs::read_dir(&docroot).map(|mut d| d.next().is_none()).unwrap_or(true);
    if empty {
        let index = docroot.join("index.html");
        write_atomic(&index, &site::placeholder_html(spec), 0o640)?;
        host.chown(&index, uid, web_gid).map_err(io("chown"))?;
    }
    Ok(())
}

pub(crate) fn mkdir(host: &dyn Host, p: &Path, uid: u32, gid: u32, mode: u32) -> R<()> {
    match fs::symlink_metadata(p) {
        Ok(m) if m.file_type().is_symlink() => return Err(format!("{} is a symlink", p.display())),
        Ok(_) => {}
        Err(_) => fs::create_dir(p).map_err(io("create folder"))?,
    }
    host.chown(p, uid, gid).map_err(io("chown"))?;
    fs::set_permissions(p, fs::Permissions::from_mode(mode)).map_err(io("chmod"))?;
    Ok(())
}

/// Write (or for bots, remove) the Nginx config of `spec`.
pub(crate) fn apply_nginx_for(host: &dyn Host, paths: &Paths, spec: &SiteSpec) -> R<()> {
    // a container project without a domain has no Nginx site (yet)
    let paused = crate::traffic::is_paused(paths, &spec.name);
    let content = (spec.kind.is_web() && !spec.domains.is_empty()).then(|| site::render_nginx_as(spec, paused));
    apply_nginx(host, paths, &paths.nginx_conf(&spec.name), content.as_deref())
}

pub(crate) fn save_spec(paths: &Paths, spec: &SiteSpec) -> R<()> {
    fs::create_dir_all(&paths.state).map_err(io("state dir"))?;
    let _ = fs::set_permissions(&paths.state, fs::Permissions::from_mode(0o700));
    write_atomic(&paths.state_file(&spec.name), &serde_json::to_string_pretty(spec).unwrap(), 0o600)
}

pub(crate) fn ensure_common_nginx_pub(paths: &Paths) -> R<()> {
    ensure_common_nginx(paths)
}

fn ensure_common_nginx(paths: &Paths) -> R<()> {
    let f = paths.nginx_conf_dir.join("00-nanopanel-common.conf");
    if snapshot(&f).as_deref() != Some(site::NGINX_COMMON) {
        write_atomic(&f, site::NGINX_COMMON, 0o644)?;
    }
    // the maps and includes every site config now uses
    crate::security::ensure_nginx(paths)
}

pub(crate) fn nginx_test_and_reload(host: &dyn Host) -> R<()> {
    let t = host.run(Prog::Nginx, &["-t", "-q"]).map_err(io("nginx -t"))?;
    if !t.ok {
        return Err(format!("Nginx rejected the config: {}", first_lines(&t.stderr, 3)));
    }
    let r = host.run(Prog::Systemctl, &["reload", "nginx.service"]).map_err(io("reload nginx"))?;
    if !r.ok {
        return Err(format!("Nginx reload failed: {}", first_lines(&r.stderr, 2)));
    }
    Ok(())
}

/// Apply the Nginx config for a site, rolling back if the test fails.
fn apply_nginx(host: &dyn Host, paths: &Paths, conf: &Path, content: Option<&str>) -> R<()> {
    let old = snapshot(conf);
    match content {
        Some(c) => write_atomic(conf, c, 0o644)?,
        None => {
            let _ = fs::remove_file(conf);
        }
    }
    if let Err(e) = nginx_test_and_reload(host) {
        restore(conf, old);
        let _ = nginx_test_and_reload(host);
        return Err(e);
    }
    let _ = paths;
    Ok(())
}

/// Rewrite the OLS managed section and vhost files for `sites`, test, restart;
/// roll back every touched file on failure.
fn apply_ols(host: &dyn Host, paths: &Paths, sites: &[SiteSpec], removed: Option<&str>) -> R<()> {
    let main = paths.ols_main();
    let old_main = snapshot(&main).ok_or("OpenLiteSpeed config not found. Install it with: sudo ./scripts/install.sh --with-ols")?;
    let mut touched: Vec<(PathBuf, Option<String>)> = vec![(main.clone(), Some(old_main.clone()))];
    let lsadm = host.user_ids("lsadm");
    let result = (|| -> R<()> {
        for s in sites.iter().filter(|s| s.kind.is_php()) {
            let f = paths.ols_vhost_dir(&s.name).join("vhconf.conf");
            touched.push((f.clone(), snapshot(&f)));
            write_atomic(&f, &site::render_ols_vhost(s), 0o640)?;
            if let Some((uid, gid)) = lsadm {
                let _ = host.chown(&f, uid, gid);
                let _ = host.chown(f.parent().unwrap(), uid, gid);
            }
        }
        let section = site::render_ols_section(sites);
        // Drop the stock Example vhost on every apply. Its docroot is root-owned,
        // so `openlitespeed -t` exits non-zero and a resource save would roll back.
        let base = crate::components::lockdown_ols_conf(&old_main);
        write_atomic(&main, &site::splice_ols_section(&base, &section), 0o640)?;
        if let Some((uid, gid)) = lsadm {
            let _ = host.chown(&main, uid, gid);
        }
        let t = host.run(Prog::Openlitespeed, &["-t"]).map_err(io("openlitespeed -t"))?;
        if let Some(why) = ols_config_rejected(&t) {
            return Err(format!("OpenLiteSpeed rejected the config: {why}"));
        }
        restart_ols(host, paths)
    })();
    match result {
        Ok(()) => {
            if let Some(name) = removed {
                let _ = fs::remove_dir_all(paths.ols_vhost_dir(name));
            }
            Ok(())
        }
        Err(e) => {
            for (p, old) in touched {
                restore(&p, old);
            }
            let _ = host.run(Prog::Systemctl, &["reload", OLS_UNIT]);
            Err(e)
        }
    }
}

/// Lines of /proc/net/tcp and tcp6 that LISTEN on `port`: their local address in hex.
fn listeners(proc_text: &str, port: u16) -> impl Iterator<Item = &str> {
    let want = format!("{port:04X}");
    proc_text.lines().filter_map(move |l| {
        let mut w = l.split_whitespace();
        let (_sl, local, _rem, st) = (w.next()?, w.next()?, w.next()?, w.next()?);
        let (addr, p) = local.split_once(':')?;
        (st == "0A" && p == want).then_some(addr)
    })
}

/// Something listens on `port` (any address).
pub fn listens_on(proc_text: &str, port: u16) -> bool {
    listeners(proc_text, port).next().is_some()
}

/// Something listens on `port` on an address other than loopback.
pub fn listens_publicly_on(proc_text: &str, port: u16) -> bool {
    listeners(proc_text, port).any(|addr| match addr.len() {
        // IPv4: the address bytes in memory order, 127.x.x.x is loopback
        8 => u32::from_str_radix(addr, 16).map(|x| x.to_le_bytes()[0] != 127).unwrap_or(true),
        // IPv6: ::1, and ::ffff:127.x.x.x (mapped), are loopback
        32 => {
            let a = addr.to_ascii_uppercase();
            !(a == "00000000000000000000000001000000" || (a.starts_with("0000000000000000FFFF0000") && a.ends_with("7F")))
        }
        _ => true,
    })
}

fn proc_tcp(paths: &Paths) -> String {
    let mut t = fs::read_to_string(paths.proc_net.join("tcp")).unwrap_or_default();
    t += &fs::read_to_string(paths.proc_net.join("tcp6")).unwrap_or_default();
    t
}

/// OpenLiteSpeed's systemd unit (`lsws.service` is an alias).
pub const OLS_UNIT: &str = "lshttpd.service";
/// OpenLiteSpeed's WebAdmin port; must stay on 127.0.0.1.
const OLS_ADMIN_PORT: u16 = 7080;

fn ols_public(paths: &Paths) -> bool {
    let t = proc_tcp(paths);
    listens_publicly_on(&t, site::OLS_PORT) || listens_publicly_on(&t, OLS_ADMIN_PORT)
}

/// Load a changed OpenLiteSpeed config. Always through systemd, never by
/// running `lswsctrl` here: the agent has a private /tmp, so lswsctrl cannot
/// see OpenLiteSpeed's pid file (/tmp/lshttpd), thinks it is down and starts
/// a second copy, which dies on "address already in use" while the old one
/// keeps serving the old config (new sites answer 404). A graceful reload
/// first; a full restart when it fails or a public listener is left over.
pub fn restart_ols(host: &dyn Host, paths: &Paths) -> R<()> {
    let r = host.run(Prog::Systemctl, &["reload", OLS_UNIT]).map_err(io("systemctl"))?;
    if r.ok && !ols_public(paths) {
        return Ok(());
    }
    full_restart_ols(host, paths)
}

fn full_restart_ols(host: &dyn Host, paths: &Paths) -> R<()> {
    let r = host.run(Prog::Systemctl, &["restart", OLS_UNIT]).map_err(io("systemctl"))?;
    if !r.ok {
        return Err(format!("OpenLiteSpeed did not start: {}", first_lines(&r.stderr, 2)));
    }
    for _ in 0..20 {
        if !ols_public(paths) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    Err(format!(
        "OpenLiteSpeed still listens on port {} or {OLS_ADMIN_PORT} for every address. Run `sudo systemctl restart lsws` and check /usr/local/lsws/conf/httpd_config.conf for a listener other than NanoPanel.",
        site::OLS_PORT
    ))
}

/// The running OpenLiteSpeed started before its config last changed, so it
/// may be serving an old config. Unknown (no systemd answer) counts as no.
fn ols_older_than_config(host: &dyn Host, paths: &Paths) -> bool {
    let Ok(o) = host.run(Prog::Systemctl, &["show", "--timestamp=unix", "-p", "ActiveEnterTimestamp", "--value", OLS_UNIT]) else { return false };
    let Some(started) = o.stdout.trim().strip_prefix('@').and_then(|s| s.split('.').next()?.parse::<u64>().ok()) else { return false };
    let changed = fs::metadata(paths.ols_main()).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
    changed.is_some_and(|c| c.as_secs() > started)
}

/// The managed section on disk differs from what this panel writes (a config
/// from an older panel, e.g. allowSymbolLink 0 before v0.4.1).
fn ols_section_stale(paths: &Paths) -> bool {
    let Ok(conf) = fs::read_to_string(paths.ols_main()) else { return false };
    let want = site::render_ols_section(&load_specs(paths));
    site::managed_ols_section(&conf).is_some_and(|have| have != want.trim_end())
}

/// At agent start: when OpenLiteSpeed still listens on 8088 or 7080 for every
/// address, runs a config older than the one on disk (servers where earlier
/// versions' restarts silently failed), or its managed section was written by
/// an older panel, rewrite its config and restart it fully. Returns whether it had to.
pub fn secure_ols_on_start(host: &dyn Host, paths: &Paths) -> R<bool> {
    if !host.exists(Prog::Lswsctrl) || (!ols_public(paths) && !ols_older_than_config(host, paths) && !ols_section_stale(paths)) {
        return Ok(false);
    }
    crate::components::lock_admin(paths)?;
    apply_ols(host, paths, &load_specs(paths), None)?;
    full_restart_ols(host, paths)?;
    Ok(true)
}

/// At agent start: HTTPS sites written by versions before the DNS check
/// get their Nginx config written again (validated, swapped, reloaded), so
/// the check works through a proxy that forces HTTPS. Returns the names.
pub fn add_dns_probe_on_start(host: &dyn Host, paths: &Paths) -> Vec<String> {
    let mut done = Vec::new();
    for spec in load_specs(paths).into_iter().filter(|s| s.ssl) {
        let Ok(conf) = fs::read_to_string(paths.nginx_conf(&spec.name)) else { continue };
        if conf.contains(site::DNS_PROBE_LOCATION) || !conf.contains("listen 443") {
            continue;
        }
        if apply_site(host, paths, &spec).is_ok() {
            done.push(spec.name);
        }
    }
    done
}

pub fn apply_site(host: &dyn Host, paths: &Paths, spec: &SiteSpec) -> R<String> {
    spec.validate().map_err(|e| e.to_string())?;
    let mut all = load_specs(paths);
    let previous = all.iter().find(|s| s.name == spec.name).cloned();
    if let Some(p) = &previous {
        if p.kind != spec.kind {
            return Err("the project type cannot be changed".into());
        }
    }
    // the live slot belongs to the agent, not to the caller
    let mut spec = spec.clone();
    if let (Some(a), Some(prev)) = (spec.app.as_mut(), previous.as_ref().and_then(|p| p.app.as_ref())) {
        a.active = prev.active;
        if (a.port_a, a.port_b) != (prev.port_a, prev.port_b) {
            return Err("app ports cannot be changed".into());
        }
    }
    let spec = &spec;
    // one domain belongs to one site only
    for other in all.iter().filter(|s| s.name != spec.name) {
        for h in spec.all_hosts() {
            if other.all_hosts().contains(&h) {
                return Err(format!("{h} is already used by site {}", other.name));
            }
        }
    }
    let stack = web_stack(host, paths);
    if !stack.nginx {
        return Err("Nginx is not installed. Run: sudo ./scripts/install.sh".into());
    }
    if spec.kind.is_container() {
        // created by ApplyContainer; here only the domain, HTTPS or limits change
        let prev = previous.as_ref().ok_or("container projects are created from the Containers page")?;
        let mut spec = spec.clone();
        if let (Some(c), Some(p)) = (spec.container.as_mut(), prev.container.as_ref()) {
            if c.mode != p.mode || c.port != p.port {
                return Err("use the container settings to change this project".into());
            }
            c.running = p.running;
        }
        ensure_common_nginx(paths)?;
        apply_nginx_for(host, paths, &spec)?;
        let user = crate::containers::user_of(host, &spec.name)?;
        crate::containers::set_limits(host, paths, user.uid, &spec.limits())?;
        save_spec(paths, &spec)?;
        if prev.ssl != spec.ssl || prev.domains != spec.domains || prev.limits != spec.limits {
            crate::container_projects::refresh(host, paths, &spec)?;
        }
        return Ok(format!("Project {} is configured.", spec.name));
    }
    if spec.kind.is_php() {
        if !stack.openlitespeed {
            return Err("OpenLiteSpeed is not installed. Run: sudo ./scripts/install.sh --with-ols".into());
        }
        let v = spec.php.unwrap();
        if !stack.php.contains(&v) {
            return Err(format!("PHP {} is not installed. Run: sudo apt-get install {}", v.label(), v.lsphp()));
        }
    }
    let (uid, gid) = ensure_user(host, spec)?;
    ensure_dirs(host, paths, spec, uid, gid)?;
    crate::system::write_logrotate(paths, &spec.name, &paths.home(&spec.name), &spec.linux_user())?;

    ensure_common_nginx(paths)?;
    apply_nginx_for(host, paths, spec)?;

    let was_php = previous.as_ref().map(|p| p.kind.is_php()).unwrap_or(false);
    if spec.kind.is_php() || was_php {
        all.retain(|s| s.name != spec.name);
        all.push(spec.clone());
        if let Err(e) = apply_ols(host, paths, &all, (!spec.kind.is_php()).then_some(spec.name.as_str())) {
            // put Nginx back the way it was
            let _ = apply_nginx(host, paths, &paths.nginx_conf(&spec.name), previous.as_ref().map(site::render_nginx).as_deref());
            return Err(e);
        }
    }
    if spec.kind.is_app() {
        crate::apps::apply_limits(host, paths, spec)?;
    }
    save_spec(paths, spec)?;
    Ok(format!("Site {} is configured.", spec.name))
}

pub fn remove_site(host: &dyn Host, paths: &Paths, name: &str) -> R<String> {
    site::site_name(name).map_err(|e| e.to_string())?;
    let all = load_specs(paths);
    let spec = all.iter().find(|s| s.name == name).cloned().ok_or("site not found")?;
    // The owner's choice: a delete leaves nothing of the project on the
    // server (no backup first, local backups removed too). Copies already
    // sent to remote backup storage are not on the server and stay there.
    if spec.kind.is_container() {
        crate::container_projects::stop_all(host, paths, &spec);
    }

    apply_nginx(host, paths, &paths.nginx_conf(name), None)?;
    let _ = fs::remove_file(paths.state.join(format!("{name}.paused")));
    crate::security::forget_site(host, paths, name);
    if spec.kind.is_php() {
        let rest: Vec<SiteSpec> = all.into_iter().filter(|s| s.name != name).collect();
        apply_ols(host, paths, &rest, Some(name))?;
    }
    if spec.kind.is_app() {
        crate::apps::remove_units(host, paths, name);
    }
    if spec.kind.is_container() {
        crate::container_projects::remove(host, paths, &spec);
    }
    crate::files::remove_cron(host, paths, name);
    crate::databases::drop_all(host, name);
    crate::redis::forget_site(host, paths, name);
    let user = spec.linux_user();
    let _ = host.run(Prog::Pkill, &["-KILL", "-u", &user]);
    if host.user_ids(&user).is_some() {
        let out = host.run(Prog::Userdel, &[&user]).map_err(io("userdel"))?;
        if !out.ok {
            return Err(format!("could not remove user {user}: {}", first_lines(&out.stderr, 2)));
        }
    }
    let home = paths.home(name);
    if let Ok(m) = fs::symlink_metadata(&home) {
        if m.is_dir() && !m.file_type().is_symlink() {
            fs::remove_dir_all(&home).map_err(io("remove files"))?;
        }
    }
    let _ = fs::remove_file(paths.state_file(name));
    if spec.kind.is_container() {
        // the project user is gone: drop its uid from the outbound firewall
        let _ = crate::netguard::apply(host, paths);
    }
    let _ = fs::remove_file(crate::system::logrotate_path(paths, name));
    if spec.ssl || paths.letsencrypt_live.join(spec.cert_name()).exists() {
        let _ = host.run(Prog::Certbot, &["delete", "--non-interactive", "--cert-name", &spec.cert_name()]);
    }
    // its local backups and Nginx logs (rotated ones too)
    let bdir = paths.backup_dir(name);
    if fs::symlink_metadata(&bdir).map(|m| m.is_dir()).unwrap_or(false) {
        fs::remove_dir_all(&bdir).map_err(io("remove backups"))?;
    }
    remove_prefixed(&paths.nginx_logs, &format!("np-{name}."));
    Ok(format!("{name} was deleted from the server with all its files, databases and backups."))
}

/// Remove the plain files in `dir` whose name starts with `prefix` (never
/// following symlinks, never descending into folders).
pub(crate) fn remove_prefixed(dir: &Path, prefix: &str) {
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let plain = e.file_type().map(|t| t.is_file() || t.is_symlink()).unwrap_or(false);
            if plain && e.file_name().to_string_lossy().starts_with(prefix) {
                let _ = fs::remove_file(e.path());
            }
        }
    }
}

pub(crate) fn stamp(ts: i64) -> String {
    // UTC YYYYMMDD-HHMMSS without external crates
    let days = ts.div_euclid(86400);
    let secs = ts.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}", secs / 3600, (secs % 3600) / 60, secs % 60)
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub(crate) fn parse_stamp(date: &str, time: &str) -> i64 {
    let n = |s: &str| s.parse::<i64>().unwrap_or(0);
    let days = days_from_civil(n(&date[0..4]), n(&date[4..6]) as u32, n(&date[6..8]) as u32);
    days * 86400 + n(&time[0..2]) * 3600 + n(&time[2..4]) * 60 + n(&time[4..6])
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub(crate) fn info_for(dir: &Path, file: &str) -> Option<BackupInfo> {
    let meta = fs::symlink_metadata(dir.join(file)).ok()?;
    if !meta.is_file() {
        return None;
    }
    let stem = file.strip_suffix(".tar.gz")?;
    let parts: Vec<&str> = stem.rsplitn(4, '-').collect(); // reason, time, date, name
    Some(BackupInfo {
        file: file.to_string(),
        size: meta.len(),
        created_at: parse_stamp(parts.get(2)?, parts.get(1)?),
        reason: BackupReason::parse(parts.first()?)?,
    })
}

pub fn create_backup(host: &dyn Host, paths: &Paths, name: &str, reason: BackupReason) -> R<BackupInfo> {
    site::site_name(name).map_err(|e| e.to_string())?;
    let home = paths.home(name);
    if !home.is_dir() {
        return Err("site files not found".into());
    }
    let dir = paths.backup_dir(name);
    fs::create_dir_all(&dir).map_err(io("backup dir"))?;
    let _ = fs::set_permissions(&paths.backups, fs::Permissions::from_mode(0o700));
    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    let mut ts = now();
    let mut file = format!("{name}-{}-{}.tar.gz", stamp(ts), reason.tag());
    while dir.join(&file).exists() {
        ts += 1;
        file = format!("{name}-{}-{}.tar.gz", stamp(ts), reason.tag());
    }
    let tmp = dir.join(format!(".{file}.part"));
    let user = site::linux_user_for(name);
    // container projects: a running one is stopped while its files are
    // copied (scheduled and manual backups; delete and restore stop it first)
    let spec = load_specs(paths).into_iter().find(|s| s.name == name && s.container.is_some());
    let _paused = match (&spec, reason) {
        (Some(s), BackupReason::Manual | BackupReason::Scheduled) => crate::container_projects::pause(host, paths, s),
        _ => None,
    };
    let home_root = paths.home_root.to_string_lossy().into_owned();
    let tmp_s = tmp.to_string_lossy().into_owned();
    // database dumps go in as np-db/<db>.sql.gz next to the files
    let dbdir = dir.join(format!(".db-{}", stamp(ts)));
    let _ = fs::remove_dir_all(&dbdir);
    fs::create_dir(&dbdir).map_err(io("dump dir"))?;
    let dumped = crate::databases::dump_for_backup(host, name, &dbdir);
    let dbdir_s = dbdir.to_string_lossy().into_owned();
    let mut args = vec![
        "--create", "--gzip", "--file", &tmp_s, "--directory", &home_root,
        "--exclude=node_modules", "--exclude=.cache", "--exclude=*/tmp/*",
        "--exclude=*/wp-content/cache/*", "--exclude=*/storage/framework/cache/*",
        // container projects: images and container layers are downloaded
        // again; env files hold secrets the panel keeps encrypted
        "--exclude=*/.local/share/containers", "--exclude=*/.config/nanopanel/env",
        "--warning=no-file-changed", "--warning=no-file-ignored",
        &user,
    ];
    if matches!(dumped, Ok(n) if n > 0) {
        args.extend(["--directory", &dbdir_s, "np-db"]);
    }
    let out = host.run(Prog::Tar, &args).map_err(io("tar"));
    let _ = fs::remove_dir_all(&dbdir);
    if let Err(e) = dumped {
        let _ = fs::remove_file(&tmp);
        return Err(format!("backup failed: {e}"));
    }
    let out = out?;
    if !out.ok {
        let _ = fs::remove_file(&tmp);
        return Err(format!("backup failed: {}", first_lines(&out.stderr, 2)));
    }
    let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    fs::rename(&tmp, dir.join(&file)).map_err(io("rename backup"))?;
    info_for(&dir, &file).ok_or_else(|| "backup written but unreadable".into())
}

/// A site name, or the folder of the panel's own backups.
pub(crate) fn backup_owner(name: &str) -> R<()> {
    if name == nanopanel_core::backup::PANEL_DIR {
        return Ok(());
    }
    site::site_name(name).map_err(|e| e.to_string())
}

pub fn list_backups(paths: &Paths, name: &str) -> R<Vec<BackupInfo>> {
    backup_owner(name)?;
    let dir = paths.backup_dir(name);
    let mut v: Vec<BackupInfo> = match fs::read_dir(&dir) {
        Ok(rd) => rd
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|f| site::backup_file_name(f, name).is_ok())
            .filter_map(|f| info_for(&dir, &f))
            .collect(),
        Err(_) => vec![],
    };
    v.sort_by(|a, b| b.file.cmp(&a.file));
    Ok(v)
}

pub(crate) fn checked_backup(paths: &Paths, name: &str, file: &str) -> R<PathBuf> {
    backup_owner(name)?;
    site::backup_file_name(file, name).map_err(|e| e.to_string())?;
    let p = paths.backup_dir(name).join(file);
    let m = fs::symlink_metadata(&p).map_err(|_| "backup not found".to_string())?;
    if !m.is_file() {
        return Err("backup not found".into());
    }
    Ok(p)
}

pub fn delete_backup(paths: &Paths, name: &str, file: &str) -> R<String> {
    let p = checked_backup(paths, name, file)?;
    fs::remove_file(p).map_err(io("delete backup"))?;
    Ok("Backup deleted.".into())
}

/// lchown everything below `dir` (links are not followed); gid u32::MAX keeps the group.
/// Give a restored tree to the site user. A backup archive may have been
/// crafted (anyone with the public key can encrypt one), so anything that
/// is not a file, folder or symlink (device nodes, fifos, sockets) is
/// deleted, and setuid/setgid bits are cleared.
pub(crate) fn chown_tree(host: &dyn Host, dir: &Path, uid: u32, gid: u32) {
    use std::os::unix::fs::FileTypeExt;
    let mut stack = vec![dir.to_path_buf()];
    let _ = host.chown(dir, uid, gid);
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(m) = fs::symlink_metadata(&p) else { continue };
            let ft = m.file_type();
            if ft.is_block_device() || ft.is_char_device() || ft.is_fifo() || ft.is_socket() {
                let _ = fs::remove_file(&p);
                continue;
            }
            let _ = host.chown(&p, uid, gid);
            if !ft.is_symlink() && m.permissions().mode() & 0o6000 != 0 {
                let _ = fs::set_permissions(&p, fs::Permissions::from_mode(m.permissions().mode() & 0o1777));
            }
            if ft.is_dir() {
                stack.push(p);
            }
        }
    }
}

pub fn restore_backup(host: &dyn Host, paths: &Paths, name: &str, file: &str) -> R<String> {
    let archive = checked_backup(paths, name, file)?;
    let spec = load_specs(paths).into_iter().find(|s| s.name == name).ok_or("site not found")?;
    // on a new server (disaster recovery) there may be nothing to save yet
    let had_files = paths.home(name).is_dir();
    if spec.container.is_some() {
        crate::container_projects::stop_all(host, paths, &spec);
    }
    if had_files {
        create_backup(host, paths, name, BackupReason::PreRestore)?;
    }

    let user = spec.linux_user();
    let staging = paths.home_root.join(format!(".np-restore-{name}"));
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir(&staging).map_err(io("staging"))?;
    fs::set_permissions(&staging, fs::Permissions::from_mode(0o700)).map_err(io("staging"))?;
    let a = archive.to_string_lossy().into_owned();
    let s = staging.to_string_lossy().into_owned();
    let out = host
        .run(Prog::Tar, &["--extract", "--gzip", "--file", &a, "--directory", &s, "--no-overwrite-dir", &user])
        .map_err(io("tar"))?;
    let extracted = staging.join(&user);
    if !out.ok || !extracted.is_dir() {
        let _ = fs::remove_dir_all(&staging);
        return Err(format!("restore failed, nothing was changed: {}", first_lines(&out.stderr, 2)));
    }
    // databases, when the backup has them (older backups do not)
    let _ = host.run(Prog::Tar, &["--extract", "--gzip", "--file", &a, "--directory", &s, "--wildcards", "np-db/*"]);
    // user ids differ on another server: the files belong to this site's
    // user. Groups are kept (the web server groups have fixed ids). Done
    // while the tree is still in the root-only staging folder.
    // Container projects restored on the same server keep their owners:
    // files of container users belong to the project's subordinate ids.
    let same_owner = spec.container.is_some() && fs::metadata(&extracted).ok().map(|m| m.uid()) == host.user_ids(&user).map(|u| u.0);
    if let (Some((uid, _)), false) = (host.user_ids(&user), same_owner) {
        chown_tree(host, &extracted, uid, u32::MAX);
    }
    let home = paths.home(name);
    let old = paths.home_root.join(format!(".np-old-{name}-{}", now()));
    if had_files {
        fs::rename(&home, &old).map_err(io("move current files"))?;
    }
    if let Err(e) = fs::rename(&extracted, &home) {
        let _ = fs::rename(&old, &home);
        let _ = fs::remove_dir_all(&staging);
        return Err(format!("restore failed, nothing was changed: {e}"));
    }
    let started = if spec.container.is_some() { crate::container_projects::after_restore(host, paths, &spec, &old) } else { Ok(()) };
    let _ = fs::remove_dir_all(&old);
    if let Err(e) = started {
        let _ = fs::remove_dir_all(&staging);
        return Err(format!("files were restored, but the project did not start again: {e}"));
    }
    let dbs = crate::databases::restore_from_backup(host, name, &staging);
    let _ = fs::remove_dir_all(&staging);
    let dbs = dbs.map_err(|e| format!("files were restored, but: {e}"))?;
    let extra = if dbs > 0 { format!(" and {dbs} database(s)") } else { String::new() };
    Ok(format!("Restored {file}{extra}. The state before the restore was saved as a backup."))
}

// ---------------- SSL ----------------

pub fn issue_cert(
    host: &dyn Host,
    paths: &Paths,
    name: &str,
    method: CertMethod,
    email: Option<&str>,
    cloudflare_token: Option<&str>,
    skip_hosts: &[String],
) -> R<String> {
    site::site_name(name).map_err(|e| e.to_string())?;
    let mut spec = load_specs(paths).into_iter().find(|s| s.name == name).ok_or("site not found")?;
    // Hosts with no DNS record yet (usually www of a subdomain) may be left out.
    // Only the site's own extra hosts can be: never the primary domain.
    let all = spec.all_hosts();
    for s in skip_hosts {
        if !all.contains(s) || s == spec.primary() {
            return Err(format!("{s} cannot be left out of the certificate"));
        }
    }
    let hosts: Vec<String> = all.into_iter().filter(|h| !skip_hosts.contains(h)).collect();
    if !host.exists(Prog::Certbot) {
        return Err("certbot is not installed. Run: sudo ./scripts/install.sh".into());
    }
    if let Some(e) = email {
        nanopanel_core::validate::email(e).map_err(|e| e.to_string())?;
    }
    let cert = spec.cert_name();
    let mut args: Vec<String> = vec![
        "certonly".into(), "--non-interactive".into(), "--agree-tos".into(),
        "--cert-name".into(), cert.clone(), "--keep-until-expiring".into(),
    ];
    match email {
        Some(e) => args.extend(["--email".into(), e.to_string()]),
        None => args.push("--register-unsafely-without-email".into()),
    }
    match method {
        CertMethod::Http => {
            fs::create_dir_all(paths.acme_webroot.join(".well-known/acme-challenge")).map_err(io("acme webroot"))?;
            let _ = fs::set_permissions(&paths.acme_webroot, fs::Permissions::from_mode(0o755));
            // make sure Nginx serves the challenge folder for every host first
            apply_site(host, paths, &spec)?;
            args.extend(["--webroot".into(), "-w".into(), paths.acme_webroot.to_string_lossy().into_owned()]);
        }
        CertMethod::Cloudflare => {
            let token = cloudflare_token.ok_or("Save a Cloudflare API token in Settings first.")?;
            nanopanel_core::validate::cloudflare_token(token).map_err(|e| e.to_string())?;
            if let Some(dir) = paths.cloudflare_ini.parent() {
                fs::create_dir_all(dir).map_err(io("config dir"))?;
            }
            // kept on disk (root only) because `certbot renew` needs it later
            write_atomic(&paths.cloudflare_ini, &format!("dns_cloudflare_api_token = {token}\n"), 0o600)?;
            args.extend([
                "--dns-cloudflare".into(),
                "--dns-cloudflare-credentials".into(),
                paths.cloudflare_ini.to_string_lossy().into_owned(),
                "--dns-cloudflare-propagation-seconds".into(),
                "30".into(),
            ]);
        }
    }
    for h in &hosts {
        args.extend(["-d".into(), h.clone()]);
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = host.run(Prog::Certbot, &refs).map_err(io("certbot"))?;
    if !out.ok {
        let msg = format!("{}\n{}", out.stderr, out.stdout);
        let detail: Vec<&str> = msg
            .lines()
            .filter(|l| l.contains("Detail:") || l.contains("Error") || l.contains("Type:") || l.contains("Domain:"))
            .take(3)
            .collect();
        return Err(format!(
            "Let's Encrypt did not issue the certificate: {}",
            if detail.is_empty() { first_lines(&msg, 3) } else { detail.join(" | ") }
        ));
    }
    spec.ssl = true;
    apply_site(host, paths, &spec)?;
    Ok(format!("HTTPS is on for {}.", hosts.join(", ")))
}

pub fn cert_status(host: &dyn Host, paths: &Paths, name: &str) -> R<CertInfo> {
    site::site_name(name).map_err(|e| e.to_string())?;
    let pem = paths.letsencrypt_live.join(format!("np-{name}")).join("fullchain.pem");
    if !pem.exists() {
        return Ok(CertInfo { exists: false, not_after: None, names: vec![] });
    }
    let p = pem.to_string_lossy().into_owned();
    let out = host
        .run(Prog::Openssl, &["x509", "-in", &p, "-noout", "-enddate", "-dateopt", "iso_8601", "-ext", "subjectAltName"])
        .map_err(io("openssl"))?;
    if !out.ok {
        return Err(format!("could not read certificate: {}", first_lines(&out.stderr, 2)));
    }
    Ok(parse_cert_text(&out.stdout))
}

fn panel_nginx_conf(paths: &Paths) -> PathBuf {
    paths.nginx_conf_dir.join("00-nanopanel-panel.conf")
}

/// Write or remove the Nginx vhost that exposes the panel on a domain.
pub fn apply_panel_domain(host: &dyn Host, paths: &Paths, domain: Option<&str>, panel_port: u16, ssl: bool) -> R<String> {
    if !(1024..=65535).contains(&panel_port) {
        return Err("panel port must be between 1024 and 65535".into());
    }
    ensure_common_nginx(paths)?;
    let conf = panel_nginx_conf(paths);
    match domain {
        None => {
            apply_nginx(host, paths, &conf, None)?;
            let _ = host.run(Prog::Certbot, &["delete", "--non-interactive", "--cert-name", site::PANEL_CERT_NAME]);
            Ok("Panel domain removed.".into())
        }
        Some(d) => {
            let d = d.trim().to_ascii_lowercase();
            nanopanel_core::validate::domain(&d).map_err(|e| e.to_string())?;
            let content = site::render_panel_nginx(&d, panel_port, ssl);
            apply_nginx(host, paths, &conf, Some(&content))?;
            if ssl {
                Ok(format!("Panel is available at https://{d}."))
            } else {
                Ok(format!("Domain {d} is ready. Point DNS here, then enable HTTPS."))
            }
        }
    }
}

pub fn issue_panel_cert(
    host: &dyn Host,
    paths: &Paths,
    domain: &str,
    panel_port: u16,
    method: CertMethod,
    email: Option<&str>,
    cloudflare_token: Option<&str>,
) -> R<String> {
    let domain = domain.trim().to_ascii_lowercase();
    nanopanel_core::validate::domain(&domain).map_err(|e| e.to_string())?;
    if !(1024..=65535).contains(&panel_port) {
        return Err("panel port must be between 1024 and 65535".into());
    }
    if !host.exists(Prog::Certbot) {
        return Err("certbot is not installed. Run: sudo ./scripts/install.sh".into());
    }
    if let Some(e) = email {
        nanopanel_core::validate::email(e).map_err(|e| e.to_string())?;
    }
    let mut args: Vec<String> = vec![
        "certonly".into(),
        "--non-interactive".into(),
        "--agree-tos".into(),
        "--cert-name".into(),
        site::PANEL_CERT_NAME.into(),
        "--keep-until-expiring".into(),
    ];
    match email {
        Some(e) => args.extend(["--email".into(), e.to_string()]),
        None => args.push("--register-unsafely-without-email".into()),
    }
    match method {
        CertMethod::Http => {
            fs::create_dir_all(paths.acme_webroot.join(".well-known/acme-challenge")).map_err(io("acme webroot"))?;
            let _ = fs::set_permissions(&paths.acme_webroot, fs::Permissions::from_mode(0o755));
            apply_panel_domain(host, paths, Some(&domain), panel_port, false)?;
            args.extend(["--webroot".into(), "-w".into(), paths.acme_webroot.to_string_lossy().into_owned()]);
        }
        CertMethod::Cloudflare => {
            let token = cloudflare_token.ok_or("Save a Cloudflare API token in Settings first.")?;
            nanopanel_core::validate::cloudflare_token(token).map_err(|e| e.to_string())?;
            if let Some(dir) = paths.cloudflare_ini.parent() {
                fs::create_dir_all(dir).map_err(io("config dir"))?;
            }
            write_atomic(&paths.cloudflare_ini, &format!("dns_cloudflare_api_token = {token}\n"), 0o600)?;
            args.extend([
                "--dns-cloudflare".into(),
                "--dns-cloudflare-credentials".into(),
                paths.cloudflare_ini.to_string_lossy().into_owned(),
                "--dns-cloudflare-propagation-seconds".into(),
                "30".into(),
            ]);
        }
    }
    args.extend(["-d".into(), domain.clone()]);
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = host.run(Prog::Certbot, &refs).map_err(io("certbot"))?;
    if !out.ok {
        let msg = format!("{}\n{}", out.stderr, out.stdout);
        let detail: Vec<&str> = msg
            .lines()
            .filter(|l| l.contains("Detail:") || l.contains("Error") || l.contains("Type:") || l.contains("Domain:"))
            .take(3)
            .collect();
        return Err(format!(
            "Let's Encrypt did not issue the certificate: {}",
            if detail.is_empty() { first_lines(&msg, 3) } else { detail.join(" | ") }
        ));
    }
    apply_panel_domain(host, paths, Some(&domain), panel_port, true)?;
    Ok(format!("HTTPS is on for {domain}. Open https://{domain}"))
}

pub fn panel_cert_status(host: &dyn Host, paths: &Paths) -> R<CertInfo> {
    let pem = paths.letsencrypt_live.join(site::PANEL_CERT_NAME).join("fullchain.pem");
    if !pem.exists() {
        return Ok(CertInfo { exists: false, not_after: None, names: vec![] });
    }
    let p = pem.to_string_lossy().into_owned();
    let out = host
        .run(Prog::Openssl, &["x509", "-in", &p, "-noout", "-enddate", "-dateopt", "iso_8601", "-ext", "subjectAltName"])
        .map_err(io("openssl"))?;
    if !out.ok {
        return Err(format!("could not read certificate: {}", first_lines(&out.stderr, 2)));
    }
    Ok(parse_cert_text(&out.stdout))
}

/// Parse `openssl x509 -enddate -dateopt iso_8601 -ext subjectAltName` output.
pub fn parse_cert_text(s: &str) -> CertInfo {
    let mut not_after = None;
    let mut names = Vec::new();
    for line in s.lines() {
        let l = line.trim();
        if let Some(d) = l.strip_prefix("notAfter=") {
            // 2027-03-09 12:00:00Z
            let d = d.trim().trim_end_matches('Z');
            if let Some((date, time)) = d.split_once(' ') {
                let date: String = date.chars().filter(|c| c.is_ascii_digit()).collect();
                let time: String = time.chars().filter(|c| c.is_ascii_digit()).collect();
                if date.len() == 8 && time.len() == 6 {
                    not_after = Some(parse_stamp(&date, &time));
                }
            }
        }
        for part in l.split(',') {
            if let Some(n) = part.trim().strip_prefix("DNS:") {
                names.push(n.trim().to_string());
            }
        }
    }
    CertInfo { exists: true, not_after, names }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cert_text() {
        let c = parse_cert_text("notAfter=2027-03-09 12:00:00Z\nX509v3 Subject Alternative Name: \n    DNS:example.com, DNS:www.example.com\n");
        assert_eq!(c.names, vec!["example.com", "www.example.com"]);
        assert_eq!(stamp(c.not_after.unwrap()), "20270309-120000");
    }

    #[test]
    fn stamps_roundtrip() {
        let ts = 1_796_779_323; // 2026-12-09
        let s = stamp(ts);
        assert_eq!(s.len(), 15);
        let (d, t) = s.split_once('-').unwrap();
        assert_eq!(parse_stamp(d, t), ts);
        assert_eq!(stamp(0), "19700101-000000");
    }

    #[test]
    fn proc_net_listeners() {
        use super::{listens_on, listens_publicly_on};
        let h = "  sl  local_address rem_address   st tx_queue\n";
        let line = |local: &str, st: &str| format!("{h}   0: {local} 00000000:0000 {st} 00000000:00000000 00:00000000 00000000     0        0 1\n");
        // 0.0.0.0:8088 listening
        assert!(listens_publicly_on(&line("00000000:1F98", "0A"), 8088));
        // 127.0.0.1:8088 listening: fine
        let lo = line("0100007F:1F98", "0A");
        assert!(listens_on(&lo, 8088) && !listens_publicly_on(&lo, 8088));
        // an established connection from port 8088 is not a listener
        assert!(!listens_on(&line("00000000:1F98", "01"), 8088));
        // other port
        assert!(!listens_on(&line("00000000:0050", "0A"), 8088));
        // IPv6: :: is public, ::1 and ::ffff:127.0.0.1 are not
        assert!(listens_publicly_on(&line("00000000000000000000000000000000:1F98", "0A"), 8088));
        assert!(!listens_publicly_on(&line("00000000000000000000000001000000:1F98", "0A"), 8088));
        assert!(!listens_publicly_on(&line("0000000000000000FFFF00000100007F:1F98", "0A"), 8088));
        assert!(!listens_on("garbage\n\n", 8088));
    }

    #[test]
    fn example_vhost_warnings_do_not_reject_the_config() {
        let warn = "[WARN] [22219] [config:server:vhosts:vhost:Example] Uid of /usr/local/lsws/Example/html/ is 0, smaller than minimum requirement 11, use server uid!\n[WARN] [22219] [config:server:vhosts:vhost:Example] Gid of /usr/local/lsws/Example/html/ is 65534, smaller than minimum requirement 10, use server gid!\n";
        assert!(ols_config_rejected(&CmdOut { ok: false, stdout: String::new(), stderr: warn.into() }).is_none());
        assert!(ols_config_rejected(&CmdOut { ok: true, stdout: String::new(), stderr: "ERROR something".into() }).is_none());
        let bad = ols_config_rejected(&CmdOut { ok: false, stdout: String::new(), stderr: "[ERROR] unknown listener\n".into() }).unwrap();
        assert!(bad.contains("unknown listener"), "{bad}");
    }
}

#[cfg(test)]
mod chown_tree_tests {
    #[test]
    fn strips_special_files_and_setuid() {
        use std::os::unix::fs::PermissionsExt;
        let t = std::env::temp_dir().join(format!("np-ct-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        std::fs::create_dir_all(t.join("a")).unwrap();
        std::fs::write(t.join("a/x"), "x").unwrap();
        std::fs::set_permissions(t.join("a/x"), std::fs::Permissions::from_mode(0o4755)).unwrap();
        let fifo = std::ffi::CString::new(t.join("a/p").to_string_lossy().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o644) }, 0);
        let host = crate::testing::FakeHost::new(false);
        super::chown_tree(&host, &t, 1000, u32::MAX);
        assert!(!t.join("a/p").exists());
        assert_eq!(std::fs::metadata(t.join("a/x")).unwrap().permissions().mode() & 0o7777, 0o755);
        let _ = std::fs::remove_dir_all(&t);
    }
}

/// Name prefix of the DNS check files in the ACME webroot.
pub const DNS_PROBE_PREFIX: &str = "nanopanel-probe-";

/// Write a one-time DNS check file (see AgentCommand::WriteDnsProbe) and
/// remove ones older than ten minutes. The token is random, so a server that
/// merely copies this one's answers cannot pass the check for long.
pub fn write_dns_probe(paths: &Paths) -> Result<String, String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let dir = paths.acme_webroot.join(".well-known/acme-challenge");
    fs::create_dir_all(&dir).map_err(io("acme webroot"))?;
    let _ = fs::set_permissions(&paths.acme_webroot, fs::Permissions::from_mode(0o755));
    if let Ok(rd) = fs::read_dir(&dir) {
        for e in rd.flatten() {
            let old = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|d| d.as_secs() > 600);
            if old && e.file_name().to_string_lossy().starts_with(DNS_PROBE_PREFIX) {
                let _ = fs::remove_file(e.path());
            }
        }
    }
    let token = crate::files::random_hex(16);
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .custom_flags(libc::O_NOFOLLOW)
        .open(dir.join(format!("{DNS_PROBE_PREFIX}{token}")))
        .map_err(io("dns check file"))?;
    f.write_all(token.as_bytes()).map_err(io("dns check file"))?;
    Ok(token)
}
