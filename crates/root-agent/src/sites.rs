//! Site lifecycle: users, folders, Nginx/OLS config with test-and-rollback,
//! and local backups.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use nanopanel_core::protocol::{BackupInfo, WebStack};
use nanopanel_core::site::{self, BackupReason, PhpVersion, SiteKind, SiteSpec};

use crate::host::{Host, Prog};

/// Filesystem locations. `Paths::system()` in production, temp dirs in tests.
#[derive(Debug, Clone)]
pub struct Paths {
    pub nginx_conf_dir: PathBuf,
    pub ols_root: PathBuf,
    pub home_root: PathBuf,
    pub backups: PathBuf,
    pub state: PathBuf,
}

impl Paths {
    pub fn system() -> Paths {
        Paths {
            nginx_conf_dir: "/etc/nginx/conf.d".into(),
            ols_root: "/usr/local/lsws".into(),
            home_root: site::HOME_ROOT.into(),
            backups: "/var/backups/nanopanel".into(),
            state: "/etc/nanopanel/sites".into(),
        }
    }
    fn nginx_conf(&self, name: &str) -> PathBuf {
        self.nginx_conf_dir.join(format!("np-{name}.conf"))
    }
    fn ols_main(&self) -> PathBuf {
        self.ols_root.join("conf/httpd_config.conf")
    }
    fn ols_vhost_dir(&self, name: &str) -> PathBuf {
        self.ols_root.join(format!("conf/vhosts/np_{name}"))
    }
    fn home(&self, name: &str) -> PathBuf {
        self.home_root.join(site::linux_user_for(name))
    }
    fn state_file(&self, name: &str) -> PathBuf {
        self.state.join(format!("{name}.json"))
    }
    fn backup_dir(&self, name: &str) -> PathBuf {
        self.backups.join(name)
    }
}

pub type R<T> = Result<T, String>;

fn io<E: std::fmt::Display>(ctx: &str) -> impl FnOnce(E) -> String + '_ {
    move |e| format!("{ctx}: {e}")
}

/// Write a file atomically (temp file + rename) with the given mode.
fn write_atomic(path: &Path, content: &str, mode: u32) -> R<()> {
    let dir = path.parent().ok_or("bad path")?;
    fs::create_dir_all(dir).map_err(io("create dir"))?;
    let tmp = dir.join(format!(".{}.tmp", path.file_name().unwrap().to_string_lossy()));
    let _ = fs::remove_file(&tmp);
    let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp).map_err(io("write temp file"))?;
    f.write_all(content.as_bytes()).map_err(io("write temp file"))?;
    f.sync_all().map_err(io("sync"))?;
    fs::rename(&tmp, path).map_err(io("rename"))?;
    Ok(())
}

/// Previous content of a file, to roll back to.
fn snapshot(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

fn restore(path: &Path, old: Option<String>) {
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
    }
}

/// The group the web server reads files with.
fn web_group(kind: SiteKind) -> &'static str {
    if kind.is_php() { "nogroup" } else { "www-data" }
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
    let web_gid = host.group_gid(web_group(spec.kind)).unwrap_or(gid);
    if let Ok(m) = fs::symlink_metadata(&home) {
        if m.file_type().is_symlink() || !m.is_dir() {
            return Err(format!("{} exists and is not a folder", home.display()));
        }
    }
    // home: owner rwx, web server group can enter (x) and read (r)
    mkdir(host, &home, uid, web_gid, 0o750)?;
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

fn mkdir(host: &dyn Host, p: &Path, uid: u32, gid: u32, mode: u32) -> R<()> {
    match fs::symlink_metadata(p) {
        Ok(m) if m.file_type().is_symlink() => return Err(format!("{} is a symlink", p.display())),
        Ok(_) => {}
        Err(_) => fs::create_dir(p).map_err(io("create folder"))?,
    }
    host.chown(p, uid, gid).map_err(io("chown"))?;
    fs::set_permissions(p, fs::Permissions::from_mode(mode)).map_err(io("chmod"))?;
    Ok(())
}

fn nginx_test_and_reload(host: &dyn Host) -> R<()> {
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
        write_atomic(&main, &site::splice_ols_section(&old_main, &section), 0o640)?;
        if let Some((uid, gid)) = lsadm {
            let _ = host.chown(&main, uid, gid);
        }
        let t = host.run(Prog::Openlitespeed, &["-t"]).map_err(io("openlitespeed -t"))?;
        if !t.ok {
            return Err(format!("OpenLiteSpeed rejected the config: {}", first_lines(&format!("{}\n{}", t.stderr, t.stdout), 3)));
        }
        let r = host.run(Prog::Lswsctrl, &["restart"]).map_err(io("lswsctrl"))?;
        if !r.ok {
            return Err(format!("OpenLiteSpeed restart failed: {}", first_lines(&r.stderr, 2)));
        }
        Ok(())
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
            let _ = host.run(Prog::Lswsctrl, &["restart"]);
            Err(e)
        }
    }
}

pub fn apply_site(host: &dyn Host, paths: &Paths, spec: &SiteSpec) -> R<String> {
    spec.validate().map_err(|e| e.to_string())?;
    let mut all = load_specs(paths);
    let previous = all.iter().find(|s| s.name == spec.name).cloned();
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

    apply_nginx(host, paths, &paths.nginx_conf(&spec.name), Some(&site::render_nginx(spec)))?;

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
    fs::create_dir_all(&paths.state).map_err(io("state dir"))?;
    let _ = fs::set_permissions(&paths.state, fs::Permissions::from_mode(0o700));
    write_atomic(&paths.state_file(&spec.name), &serde_json::to_string_pretty(spec).unwrap(), 0o600)?;
    Ok(format!("Site {} is configured.", spec.name))
}

pub fn remove_site(host: &dyn Host, paths: &Paths, name: &str) -> R<String> {
    site::site_name(name).map_err(|e| e.to_string())?;
    let all = load_specs(paths);
    let spec = all.iter().find(|s| s.name == name).cloned().ok_or("site not found")?;
    // safety net: always back up first
    create_backup(host, paths, name, BackupReason::PreDelete)?;

    apply_nginx(host, paths, &paths.nginx_conf(name), None)?;
    if spec.kind.is_php() {
        let rest: Vec<SiteSpec> = all.into_iter().filter(|s| s.name != name).collect();
        apply_ols(host, paths, &rest, Some(name))?;
    }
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
    Ok(format!("Site {name} was removed. Its backups were kept."))
}

fn stamp(ts: i64) -> String {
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

fn parse_stamp(date: &str, time: &str) -> i64 {
    let n = |s: &str| s.parse::<i64>().unwrap_or(0);
    let days = days_from_civil(n(&date[0..4]), n(&date[4..6]) as u32, n(&date[6..8]) as u32);
    days * 86400 + n(&time[0..2]) * 3600 + n(&time[2..4]) * 60 + n(&time[4..6])
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn info_for(dir: &Path, file: &str) -> Option<BackupInfo> {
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
    let home_root = paths.home_root.to_string_lossy().into_owned();
    let tmp_s = tmp.to_string_lossy().into_owned();
    let out = host
        .run(
            Prog::Tar,
            &[
                "--create", "--gzip", "--file", &tmp_s, "--directory", &home_root,
                "--exclude=node_modules", "--exclude=.cache", "--exclude=*/tmp/*",
                "--exclude=*/wp-content/cache/*", "--exclude=*/storage/framework/cache/*",
                "--warning=no-file-changed",
                &user,
            ],
        )
        .map_err(io("tar"))?;
    if !out.ok {
        let _ = fs::remove_file(&tmp);
        return Err(format!("backup failed: {}", first_lines(&out.stderr, 2)));
    }
    let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    fs::rename(&tmp, dir.join(&file)).map_err(io("rename backup"))?;
    info_for(&dir, &file).ok_or_else(|| "backup written but unreadable".into())
}

pub fn list_backups(paths: &Paths, name: &str) -> R<Vec<BackupInfo>> {
    site::site_name(name).map_err(|e| e.to_string())?;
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

fn checked_backup(paths: &Paths, name: &str, file: &str) -> R<PathBuf> {
    site::site_name(name).map_err(|e| e.to_string())?;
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

pub fn restore_backup(host: &dyn Host, paths: &Paths, name: &str, file: &str) -> R<String> {
    let archive = checked_backup(paths, name, file)?;
    let spec = load_specs(paths).into_iter().find(|s| s.name == name).ok_or("site not found")?;
    create_backup(host, paths, name, BackupReason::PreRestore)?;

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
    let home = paths.home(name);
    let old = paths.home_root.join(format!(".np-old-{name}-{}", now()));
    fs::rename(&home, &old).map_err(io("move current files"))?;
    if let Err(e) = fs::rename(&extracted, &home) {
        let _ = fs::rename(&old, &home);
        let _ = fs::remove_dir_all(&staging);
        return Err(format!("restore failed, nothing was changed: {e}"));
    }
    let _ = fs::remove_dir_all(&old);
    let _ = fs::remove_dir_all(&staging);
    Ok(format!("Restored {file}. The state before the restore was saved as a backup."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_roundtrip() {
        let ts = 1_796_779_323; // 2026-12-09
        let s = stamp(ts);
        assert_eq!(s.len(), 15);
        let (d, t) = s.split_once('-').unwrap();
        assert_eq!(parse_stamp(d, t), ts);
        assert_eq!(stamp(0), "19700101-000000");
    }
}
