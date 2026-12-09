//! Copy a site's files and databases: into a new site (clone, staging), or
//! from a staging copy back onto its live site (push).
//!
//! Files are read with tar as root from the root-owned home folder (tar
//! stores links as links, never follows them) and prepared in a root-only
//! scratch folder, where ownership is moved over to the target's user before
//! the folder is put in place. Files the live site keeps on a push are read
//! with openat2 (no symlinks) after its folder was moved into that scratch.

use std::fs;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

use nanopanel_core::clone::{self as cl, CloneMode, DbCopy};
use nanopanel_core::redis as rd;
use nanopanel_core::site::{BackupReason, SiteKind, SiteSpec};

use crate::host::{Host, Prog};
use crate::sites::{self, Paths, R};

fn io<E: std::fmt::Display>(what: &'static str) -> impl Fn(E) -> String {
    move |e| format!("{what}: {e}")
}

fn first_line(s: &str) -> String {
    s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(300).collect()
}

/// Files a live site keeps when a staging copy is pushed onto it.
fn kept_files(kind: SiteKind) -> &'static [&'static str] {
    match kind {
        SiteKind::Wordpress => &["wp-config.php", "wp-content/object-cache.php", ".user.ini"],
        SiteKind::Laravel => &[".env"],
        _ => &[],
    }
}

/// Give everything owned by the source user (uid/gid) to the target user.
fn remap_tree(host: &dyn Host, dir: &Path, from: (u32, u32), to: (u32, u32)) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(m) = fs::symlink_metadata(&d) else { continue };
        let fix = |p: &Path, m: &fs::Metadata| {
            let uid = if m.uid() == from.0 { to.0 } else { u32::MAX };
            let gid = if m.gid() == from.1 { to.1 } else { u32::MAX };
            if uid != u32::MAX || gid != u32::MAX {
                let _ = host.chown(p, uid, gid);
            }
        };
        fix(&d, &m);
        if !m.is_dir() {
            continue;
        }
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(m) = fs::symlink_metadata(&p) else { continue };
            if m.is_dir() {
                stack.push(p);
            } else {
                fix(&p, &m);
            }
        }
    }
}

/// Read a kept file from the moved-away old folder: no symlinks anywhere.
fn read_kept(old: &Path, rel: &str) -> Option<(Vec<u8>, u32)> {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(old).ok()?;
    let fd = crate::fsops::open_beneath(dir.as_raw_fd(), rel, libc::O_RDONLY, 0).ok()?;
    let mut f = fs::File::from(fd);
    let m = f.metadata().ok()?;
    if !m.is_file() || m.len() > 4 * 1024 * 1024 {
        return None;
    }
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    Some((buf, m.mode() & 0o777))
}

struct Scratch(std::path::PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn clone_site(host: &dyn Host, paths: &Paths, from: &str, to: &SiteSpec, dbs: &[DbCopy], mode: CloneMode) -> R<String> {
    cl::validate_copies(from, &to.name, dbs, mode).map_err(|e| e.to_string())?;
    let specs = sites::load_specs(paths);
    let src = specs.iter().find(|s| s.name == from).cloned().ok_or("project to copy not found")?;
    if !cl::can_clone(src.kind) {
        return Err("Only static, WordPress and Laravel projects can be copied. Deploy apps again instead.".into());
    }
    let target = match mode {
        CloneMode::New => {
            to.validate().map_err(|e| e.to_string())?;
            if to.kind != src.kind {
                return Err("a copy must be the same kind of project".into());
            }
            if specs.iter().any(|s| s.name == to.name) {
                return Err(format!("project {} already exists", to.name));
            }
            to.clone()
        }
        CloneMode::Push => specs.iter().find(|s| s.name == to.name).cloned().ok_or("live project not found")?,
    };
    if target.kind != src.kind {
        return Err("a copy must be the same kind of project".into());
    }
    if !dbs.is_empty() {
        crate::databases::require_running(host)?;
    }
    match mode {
        CloneMode::New => {
            sites::apply_site(host, paths, &target)?;
            let r = copy(host, paths, &src, &target, dbs, mode);
            if r.is_err() {
                // leave nothing half made
                let _ = sites::remove_site(host, paths, &target.name);
                for d in dbs {
                    let _ = crate::databases::sql(host, &format!("DROP DATABASE IF EXISTS `{0}`; DROP USER IF EXISTS '{0}'@'localhost';", d.to));
                }
            }
            r
        }
        CloneMode::Push => {
            let live = crate::databases::site_databases(host, &target.name).unwrap_or_default();
            if let Some(d) = dbs.iter().find(|d| !live.contains(&d.to)) {
                return Err(format!("the live project has no database {}", d.to));
            }
            sites::create_backup(host, paths, &target.name, BackupReason::PreChange)?;
            copy(host, paths, &src, &target, dbs, mode)
        }
    }
}

fn copy(host: &dyn Host, paths: &Paths, src: &SiteSpec, dst: &SiteSpec, dbs: &[DbCopy], mode: CloneMode) -> R<String> {
    let content = cl::content_dir(src.kind);
    let src_ids = host.user_ids(&src.linux_user()).ok_or("source user not found")?;
    let dst_ids = host.user_ids(&dst.linux_user()).ok_or("target user not found")?;
    let scratch = paths.home_root.join(format!(".np-copy-{}", dst.name));
    let _ = fs::remove_dir_all(&scratch);
    fs::create_dir(&scratch).map_err(io("scratch folder"))?;
    fs::set_permissions(&scratch, fs::Permissions::from_mode(0o700)).map_err(io("scratch folder"))?;
    let scratch = Scratch(scratch);
    let s = scratch.0.to_string_lossy().into_owned();

    // 1. the source files, into <scratch>/new
    let archive = format!("{s}/files.tar");
    let member = format!("{}/{content}", src.linux_user());
    let home_root = paths.home_root.to_string_lossy().into_owned();
    let o = host
        .run(
            Prog::Tar,
            &[
                "--create", "--file", &archive, "--directory", &home_root,
                "--exclude=*/wp-content/cache/*", "--exclude=*/storage/framework/cache/*", "--exclude=*/storage/logs/*",
                "--exclude=node_modules", "--warning=no-file-changed", &member,
            ],
        )
        .map_err(io("tar"))?;
    if !o.ok {
        return Err(format!("reading the files failed: {}", first_line(&o.stderr)));
    }
    fs::create_dir(scratch.0.join("x")).map_err(io("scratch folder"))?;
    let o = host.run(Prog::Tar, &["--extract", "--file", &archive, "--directory", &format!("{s}/x"), "--same-permissions"]).map_err(io("tar"))?;
    let _ = fs::remove_file(&archive);
    if !o.ok {
        return Err(format!("copying the files failed: {}", first_line(&o.stderr)));
    }
    let new = scratch.0.join("new");
    let got = scratch.0.join("x").join(src.linux_user()).join(content);
    match fs::symlink_metadata(&got) {
        Ok(m) if m.is_dir() => fs::rename(&got, &new).map_err(io("prepare files"))?,
        _ => return Err(format!("{content} of {} is not a folder", src.name)),
    }
    remap_tree(host, &new, src_ids, dst_ids);

    // 2. swap it in; the live site's own settings files stay
    let place = paths.home(&dst.name).join(content);
    let old = scratch.0.join("old");
    if fs::symlink_metadata(&place).is_ok() {
        fs::rename(&place, &old).map_err(io("move current files"))?;
    }
    if mode == CloneMode::Push {
        for rel in kept_files(dst.kind) {
            if let Some((bytes, m)) = read_kept(&old, rel) {
                let p = new.join(rel);
                if let Some(d) = p.parent() {
                    if !d.is_dir() {
                        continue;
                    }
                }
                let _ = fs::remove_file(&p);
                let written = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&p)
                    .and_then(|mut f| f.write_all(&bytes))
                    .and_then(|_| fs::set_permissions(&p, fs::Permissions::from_mode(m)));
                if written.is_ok() {
                    let gid = if rel == &"wp-config.php" { host.group_gid("nogroup").unwrap_or(dst_ids.1) } else { dst_ids.1 };
                    let _ = host.chown(&p, dst_ids.0, gid);
                }
            }
        }
    }
    if let Err(e) = fs::rename(&new, &place) {
        if old.exists() {
            let _ = fs::rename(&old, &place);
        }
        return Err(format!("putting the files in place failed: {e}"));
    }

    // 3. databases
    for d in dbs {
        let gz = scratch.0.join(format!("{}.sql.gz", d.from));
        crate::databases::dump(host, &d.from, &gz)?;
        match mode {
            CloneMode::New => {
                crate::databases::create(host, paths, &dst.name, &d.to, &d.password)?;
            }
            CloneMode::Push => crate::databases::recreate(host, &d.to)?,
        }
        crate::databases::load_dump(host, &d.to, &gz, &scratch.0)?;
        let _ = fs::remove_file(&gz);
    }

    // 4. point the copy at its own database and address
    let home = paths.home(&dst.name);
    let mut notes = Vec::new();
    match (dst.kind, mode) {
        (SiteKind::Wordpress, CloneMode::New) => {
            let rel = format!("{content}/wp-config.php");
            if home.join(&rel).exists() {
                let mut text = rd::strip_block(&crate::redis::user_read(host, &dst.name, &home, &rel)?);
                if let Some(d) = dbs.first() {
                    for (k, v) in [("DB_NAME", d.to.as_str()), ("DB_USER", d.to.as_str()), ("DB_PASSWORD", d.password.as_str())] {
                        if let Some(t) = rd::set_php_define(&text, k, v) {
                            text = t;
                        }
                    }
                }
                crate::redis::user_write(host, &dst.name, &home, &rel, &text)?;
                let _ = fs::remove_file(home.join(content).join("wp-content/object-cache.php"));
            }
        }
        (SiteKind::Laravel, CloneMode::New) => {
            let rel = format!("{content}/.env");
            if home.join(&rel).exists() {
                let mut text = crate::redis::user_read(host, &dst.name, &home, &rel)?;
                if let Some(d) = dbs.first() {
                    for (k, v) in [("DB_DATABASE", d.to.as_str()), ("DB_USERNAME", d.to.as_str()), ("DB_PASSWORD", d.password.as_str())] {
                        text = rd::set_env(&text, k, v);
                    }
                }
                text = rd::set_env(&text, "APP_URL", &format!("{}://{}", if dst.ssl { "https" } else { "http" }, dst.primary()));
                // never the source's Redis login
                if rd::get_env(&text, "REDIS_USERNAME").as_deref() == Some(rd::user_for(&src.name).as_str()) {
                    for k in ["REDIS_USERNAME", "REDIS_PASSWORD", "REDIS_PREFIX"] {
                        text = rd::set_env(&text, k, "");
                    }
                    notes.push("Redis settings were cleared in .env");
                }
                crate::redis::user_write(host, &dst.name, &home, &rel, &text)?;
            }
        }
        _ => {}
    }
    if dst.kind == SiteKind::Wordpress && !dbs.is_empty() && crate::wordpress::wp_config_exists(paths, dst) {
        let mut ok = true;
        let mut froms = src.all_hosts();
        froms.sort_by_key(|h| std::cmp::Reverse(h.len()));
        for from in froms {
            let to = if from == src.primary() {
                dst.primary().to_string()
            } else if src.www_domain().as_deref() == Some(from.as_str()) {
                dst.www_domain().unwrap_or_else(|| dst.primary().to_string())
            } else if dst.all_hosts().iter().any(|h| h == &from) {
                from.clone()
            } else {
                dst.primary().to_string()
            };
            if from == to {
                continue;
            }
            let (a, b) = (format!("//{from}"), format!("//{to}"));
            ok &= crate::wordpress::wp_run(host, paths, &dst.name, &["search-replace", &a, &b, "--all-tables-with-prefix", "--precise", "--skip-columns=guid"])?.0;
        }
        let (from_s, to_s) = if dst.ssl { ("http://", "https://") } else { ("https://", "http://") };
        for host_name in dst.all_hosts() {
            let (a, b) = (format!("{from_s}{host_name}"), format!("{to_s}{host_name}"));
            ok &= crate::wordpress::wp_run(host, paths, &dst.name, &["search-replace", &a, &b, "--all-tables-with-prefix", "--precise", "--skip-columns=guid"])?.0;
        }
        let _ = crate::wordpress::wp_run(host, paths, &dst.name, &["cache", "flush"]);
        if !ok {
            notes.push("the address change in the database did not finish; run search-replace in the WordPress tab");
        }
    }
    let what = match mode {
        CloneMode::New => format!("{} is a copy of {}", dst.name, src.name),
        CloneMode::Push => format!("{} now has the files{} of {}. The state before was saved as a backup", dst.name, if dbs.is_empty() { "" } else { " and database" }, src.name),
    };
    let extra = if notes.is_empty() { String::new() } else { format!(" Note: {}.", notes.join("; ")) };
    Ok(format!("{what}.{extra}"))
}
