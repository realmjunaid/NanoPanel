//! Deploys of Laravel sites, from a zip upload or a GitHub download.
//!
//! The live code stays in `~/app` (OpenLiteSpeed serves `app/public`). A
//! deploy builds the new code in `~/releases/<id>`: unpack, copy the live
//! `.env`, `composer install`, back up the database, `artisan migrate`.
//! Only then the folders are swapped: `storage/` moves from the live tree to
//! the new one, `app` becomes `releases/<old id>` and the new tree becomes
//! `app`. If any step before the swap fails, the live site is untouched.
//! A kept old tree can be swapped back in (rollback).

use std::fs;
use std::io::Read;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use nanopanel_core::protocol::{ReleaseInfo, ReleaseState};
use nanopanel_core::site::SiteSpec;

use crate::apps::{self, Log};
use crate::host::{Host, Prog, RunSpec};
use crate::sites::{self, Paths, R};
use crate::Agent;

/// Pinned Composer release, checked against its published SHA-256.
pub const COMPOSER_VERSION: &str = "2.11.4";
const COMPOSER_SHA256: &str = "564e8ef1c09f08d3e3244b652e61379ee5153a8ea014debce0490ac9f81ec8de";
const ENV_MAX: u64 = 1024 * 1024;

fn io<E: std::fmt::Display>(ctx: &str) -> impl FnOnce(E) -> String + '_ {
    move |e| format!("{ctx}: {e}")
}

/// Where the pinned composer.phar lives (root-owned, read-only for sites).
pub fn composer_path(paths: &Paths) -> PathBuf {
    paths.runtimes.join("composer").join(format!("composer-{COMPOSER_VERSION}.phar"))
}

/// Download the pinned Composer once and verify its checksum.
fn ensure_composer(host: &dyn Host, paths: &Paths, log: &Log) -> R<PathBuf> {
    let dest = composer_path(paths);
    if matches!(fs::symlink_metadata(&dest), Ok(m) if m.is_file()) {
        return Ok(dest);
    }
    let dir = dest.parent().unwrap().to_path_buf();
    fs::create_dir_all(&dir).map_err(io("composer dir"))?;
    let _ = fs::set_permissions(&paths.runtimes, fs::Permissions::from_mode(0o755));
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).map_err(io("chmod composer dir"))?;
    let tmp = dir.join(".download.phar");
    let _ = fs::remove_file(&tmp);
    let tmp_s = tmp.to_string_lossy().into_owned();
    let url = format!("https://getcomposer.org/download/{COMPOSER_VERSION}/composer.phar");
    log.line(&format!("Composer is not installed yet; downloading {url}"));
    let o = host.run(Prog::Curl, &["-fsSL", "--proto", "=https", "--max-time", "300", "-o", &tmp_s, &url]).map_err(io("curl"))?;
    if !o.ok {
        let _ = fs::remove_file(&tmp);
        return Err(format!("could not download Composer: {}", o.stderr.trim()));
    }
    let o = host.run(Prog::Sha256sum, &[&tmp_s]).map_err(io("sha256sum"))?;
    let got = o.stdout.split_whitespace().next().unwrap_or("");
    if !o.ok || !got.eq_ignore_ascii_case(COMPOSER_SHA256) {
        let _ = fs::remove_file(&tmp);
        return Err("checksum mismatch: the Composer download was not installed".into());
    }
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o644)).map_err(io("chmod composer"))?;
    fs::rename(&tmp, &dest).map_err(io("install composer"))?;
    log.line(&format!("Composer {COMPOSER_VERSION} installed (checksum OK)"));
    Ok(dest)
}

/// Read a regular file (never through a symlink), at most `max` bytes.
fn read_plain(p: &Path, max: u64) -> R<Option<Vec<u8>>> {
    let f = match fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(p) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", p.display())),
    };
    let m = f.metadata().map_err(io("stat"))?;
    if !m.is_file() {
        return Err(format!("{} is not a regular file", p.display()));
    }
    if m.len() > max {
        return Err(format!("{} is too large", p.display()));
    }
    let mut b = Vec::new();
    f.take(max).read_to_end(&mut b).map_err(io("read"))?;
    Ok(Some(b))
}

/// Write `data` as `p` (replacing a file, never following a symlink), 0600, owned by uid:gid.
fn write_owned(host: &dyn Host, p: &Path, data: &[u8], uid: u32, gid: u32) -> R<()> {
    if let Ok(m) = fs::symlink_metadata(p) {
        if m.is_dir() {
            return Err(format!("{} is a folder", p.display()));
        }
        fs::remove_file(p).map_err(io("replace file"))?;
    }
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o600)
        .open(p)
        .map_err(|e| format!("write {}: {e}", p.display()))?;
    std::io::Write::write_all(&mut f, data).map_err(io("write"))?;
    host.chown(p, uid, gid).map_err(io("chown"))
}

/// Give the tree to the site user and the web server group; folders get setgid
/// so files PHP creates later keep the group. Files get group read set here:
/// the agent runs with umask 0077, so they were written 0600 and the web
/// server answered 403 for CSS and JS (found on the real VPS). The caller sets
/// .env back to 0600.
pub(crate) fn hand_over(host: &dyn Host, dir: &Path, uid: u32, web_gid: u32) -> R<()> {
    apps::chown_tree(host, dir, uid, web_gid)?;
    fn setgid_dirs(dir: &Path) -> R<()> {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o2750)).map_err(io("chmod"))?;
        for e in fs::read_dir(dir).map_err(io("read folder"))? {
            let e = e.map_err(io("read folder"))?;
            let t = e.file_type().map_err(io("stat"))?;
            if t.is_dir() {
                setgid_dirs(&e.path())?;
            } else if t.is_file() {
                let mode = e.metadata().map_err(io("stat"))?.permissions().mode() & 0o777;
                let exec = if mode & 0o100 != 0 { 0o010 } else { 0 };
                let want = (mode | 0o640 | exec) & 0o750;
                if want != mode {
                    fs::set_permissions(e.path(), fs::Permissions::from_mode(want)).map_err(io("chmod"))?;
                }
            }
        }
        Ok(())
    }
    setgid_dirs(dir)
}

struct Build<'a> {
    host: &'a dyn Host,
    paths: &'a Paths,
    spec: &'a SiteSpec,
    uid: u32,
    gid: u32,
    php: PathBuf,
}

impl Build<'_> {
    fn home(&self) -> PathBuf {
        apps::home(self.paths, &self.spec.name)
    }
    /// Run PHP (artisan or composer) as the site user in `cwd`.
    fn php(&self, args: &[&str], cwd: &Path, log: &Log, shown: &str) -> R<()> {
        let mut argv = vec![self.php.to_string_lossy().into_owned()];
        argv.extend(args.iter().map(|s| s.to_string()));
        log.line(&format!("$ {shown}"));
        let home = self.home().to_string_lossy().into_owned();
        let bin = self.php.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let limits = self.spec.limits();
        let ok = self
            .host
            .run_as(
                &RunSpec {
                    uid: self.uid,
                    gid: self.gid,
                    home: self.home(),
                    cwd: cwd.to_path_buf(),
                    argv,
                    env: vec![
                        ("PATH".into(), format!("{bin}:/usr/local/bin:/usr/bin:/bin")),
                        ("HOME".into(), home.clone()),
                        ("COMPOSER_HOME".into(), format!("{home}/.composer")),
                        ("COMPOSER_NO_INTERACTION".into(), "1".into()),
                        ("LANG".into(), "C.UTF-8".into()),
                    ],
                    env_file: None,
                    memory_mb: limits.build_memory_mb,
                    cpu_percent: limits.build_cpu_percent,
                    timeout_secs: limits.build_timeout_secs as u64,
                    read_only: vec![self.paths.runtimes.clone()],
                    stdin: None,
                },
                &log.0,
            )
            .map_err(io("run"))?;
        if !ok {
            return Err(format!("`{shown}` failed. See the log above."));
        }
        Ok(())
    }
}

/// The database to back up before `migrate`, from the new tree's .env.
enum DbPlan {
    Mysql(String),
    Sqlite,
    Other(String),
    None,
}

fn db_plan(site: &str, env: &[(String, String)]) -> R<DbPlan> {
    let get = |k: &str| env.iter().rev().find(|(n, _)| n == k).map(|(_, v)| v.trim().to_string());
    let conn = get("DB_CONNECTION").unwrap_or_default().to_ascii_lowercase();
    match conn.as_str() {
        "mysql" | "mariadb" => {
            let db = get("DB_DATABASE").unwrap_or_default();
            if nanopanel_core::db::db_name(site, &db).is_err() && nanopanel_core::db::db_name(nanopanel_core::db::STANDALONE, &db).is_err() {
                return Err(format!(
                    "DB_DATABASE in .env is `{db}`; it must be a database of this panel (like {site}_main or sa_name) so it can be backed up before migrating"
                ));
            }
            Ok(DbPlan::Mysql(db))
        }
        "sqlite" => Ok(DbPlan::Sqlite),
        "" => Ok(DbPlan::None),
        other => Ok(DbPlan::Other(other.to_string())),
    }
}

/// Live release id, or a new record for the code that was there before
/// the first deploy (uploaded with the file manager).
pub(crate) fn live_id(paths: &Paths, name: &str) -> R<String> {
    let mut list = apps::load_releases(paths, name);
    if let Some(r) = list.iter().find(|r| r.live) {
        return Ok(r.id.clone());
    }
    let mut ts = apps::now() - 1;
    let mut id = sites::stamp(ts);
    while list.iter().any(|r| r.id == id) || apps::releases_dir(paths, name).join(&id).exists() {
        ts -= 1;
        id = sites::stamp(ts);
    }
    list.push(ReleaseInfo {
        id: id.clone(),
        created_at: ts,
        state: ReleaseState::Ok,
        message: "Code before the first deploy".into(),
        live: true,
        commit: None,
    });
    apps::save_releases(paths, name, &list)?;
    Ok(id)
}

/// Make `releases/<id>` the live `app`, carrying the live storage/ over.
fn swap_in(paths: &Paths, name: &str, id: &str, log: &Log) -> R<()> {
    swap_live(paths, name, id, "app", Some("storage"), log)
}

/// Make `releases/<id>` the live folder `live_dir` of the site (`app` for
/// Laravel, `public` for a static site). The folder that was live moves to
/// `releases/<its id>` and stays for a rollback. `carry` is a folder of the
/// live tree (Laravel's storage/) that moves along to the new one.
pub(crate) fn swap_live(paths: &Paths, name: &str, id: &str, live_dir: &str, carry: Option<&str>, log: &Log) -> R<()> {
    let home = apps::home(paths, name);
    let app = home.join(live_dir);
    let new = apps::releases_dir(paths, name).join(id);
    if !apps::is_real_dir(&new) {
        return Err("the new release folder is missing".into());
    }
    let had_app = match fs::symlink_metadata(&app) {
        Ok(m) if m.is_dir() && !m.file_type().is_symlink() => true,
        Ok(_) => return Err(format!("{} is not a folder", app.display())),
        Err(_) => false,
    };
    let old_id = if had_app { Some(live_id(paths, name)?) } else { None };
    if let Some(old) = &old_id {
        if apps::releases_dir(paths, name).join(old).exists() {
            return Err(format!("releases/{old} already exists"));
        }
    }
    // storage/ holds uploads, sessions and logs: it moves with the live site
    let live_storage = carry.map(|c| app.join(c));
    let new_storage = carry.map(|c| new.join(c));
    let mut moved_storage = false;
    if let (true, Some(live_storage), Some(new_storage)) = (had_app, &live_storage, &new_storage) {
        if apps::is_real_dir(live_storage) {
            match fs::symlink_metadata(new_storage) {
                Ok(m) if m.is_dir() && !m.file_type().is_symlink() => fs::remove_dir_all(new_storage).map_err(io("replace storage"))?,
                Ok(_) => fs::remove_file(new_storage).map_err(io("replace storage"))?,
                Err(_) => {}
            }
            fs::rename(live_storage, new_storage).map_err(io("move storage"))?;
            moved_storage = true;
            log.line(&format!("{}/ carried over from the live site", carry.unwrap_or_default()));
        }
    }
    let undo_storage = |moved: bool| {
        if let (true, Some(live_storage), Some(new_storage)) = (moved, &live_storage, &new_storage) {
            let _ = fs::rename(new_storage, live_storage);
        }
    };
    if let Some(old) = &old_id {
        if let Err(e) = fs::rename(&app, apps::releases_dir(paths, name).join(old)) {
            undo_storage(moved_storage);
            return Err(format!("move the live code aside: {e}"));
        }
    }
    if let Err(e) = fs::rename(&new, &app) {
        if let Some(old) = &old_id {
            let _ = fs::rename(apps::releases_dir(paths, name).join(old), &app);
        }
        undo_storage(moved_storage);
        return Err(format!("switch to the new code: {e}"));
    }
    let mut list = apps::load_releases(paths, name);
    for r in list.iter_mut() {
        r.live = r.id == id;
    }
    apps::save_releases(paths, name, &list)?;
    log.line(&format!("Live: release {id}"));
    Ok(())
}

/// After the swap: cache config/routes/views from the final path, reload PHP.
/// Failures here only warn: the site already runs the new code.
fn after_swap(b: &Build, log: &Log) {
    let app = b.home().join("app");
    if let Err(e) = b.php(&["artisan", "optimize", "--no-interaction"], &app, log, "php artisan optimize") {
        log.line(&format!("Warning: {e} The site runs without the caches."));
    }
    if let Err(e) = sites::restart_ols(b.host, b.paths) {
        log.line(&format!("Warning: reloading OpenLiteSpeed failed: {e}"));
    }
}

pub(crate) fn ids(agent: &Agent, spec: &SiteSpec) -> R<(u32, u32, u32)> {
    let (uid, gid) = agent.host.user_ids(&spec.linux_user()).ok_or("site user not found")?;
    let web_gid = sites::web_group(spec.kind).and_then(|g| agent.host.group_gid(g)).unwrap_or(gid);
    Ok((uid, gid, web_gid))
}

pub(crate) fn run(agent: &Arc<Agent>, spec: &SiteSpec, id: &str, zip: &Path, log: &Log) -> R<()> {
    let (host, paths) = (agent.host.as_ref(), &agent.paths);
    let (uid, gid, web_gid) = ids(agent, spec)?;
    let step = |s: &str| {
        log.step(s);
        apps::update_release(paths, &spec.name, id, |r| r.message = s.to_string());
    };
    let home = apps::home(paths, &spec.name);

    step("Unpack");
    let rels = apps::releases_dir(paths, &spec.name);
    sites::mkdir(host, &rels, uid, gid, 0o750)?;
    let new = rels.join(id);
    // root-only while root writes, handed over after
    sites::mkdir(host, &new, 0, 0, 0o700)?;
    let bytes = apps::unzip(host, zip, &new, 0, 0)?;
    log.line(&format!("Unpacked {:.1} MB", bytes as f64 / 1e6));
    if !matches!(fs::symlink_metadata(new.join("artisan")), Ok(m) if m.is_file()) {
        return Err("there is no `artisan` file at the top of the code; is this a Laravel project?".into());
    }
    // the live .env wins; an uploaded one is used only when the site has none yet
    let dotenv = new.join(".env");
    match read_plain(&home.join("app/.env"), ENV_MAX)? {
        Some(live) => {
            if fs::symlink_metadata(&dotenv).is_ok() {
                log.line("Note: the code has its own .env; the live site's .env is used instead.");
            }
            write_owned(host, &dotenv, &live, uid, web_gid)?;
        }
        None => {
            if read_plain(&dotenv, ENV_MAX)?.is_none() {
                return Err("this site has no .env yet. Create it in the Environment tab (APP_KEY, database), then deploy again.".into());
            }
            log.line("Using the .env from the code (the site had none).");
        }
    }
    // public/storage → storage/app/public, relative so it survives the swap
    let link = new.join("public/storage");
    if apps::is_real_dir(&new.join("public")) && fs::symlink_metadata(&link).is_err() {
        std::os::unix::fs::symlink("../storage/app/public", &link).map_err(io("storage link"))?;
    }
    hand_over(host, &new, uid, web_gid)?;
    let _ = fs::set_permissions(&dotenv, fs::Permissions::from_mode(0o600));

    step("Runtime");
    let php = crate::wordpress::php_cli_pub(paths, spec)?;
    log.line(&format!("PHP: {}", php.display()));
    let composer = ensure_composer(host, paths, log)?;
    if !Path::new("/usr/bin/unzip").exists() {
        // Composer unpacks packages faster and more reliably with unzip
        if crate::pkg::install(host, &["unzip"], "unzip").is_ok() {
            log.line("Installed unzip for Composer");
        }
    }
    let b = Build { host, paths, spec, uid, gid, php };

    let has_composer_json = matches!(fs::symlink_metadata(new.join("composer.json")), Ok(m) if m.is_file());
    if has_composer_json {
        step("Install");
        let c = composer.to_string_lossy().into_owned();
        b.php(
            &[&c, "install", "--no-dev", "--optimize-autoloader", "--no-interaction", "--no-progress", "--prefer-dist"],
            &new,
            log,
            "composer install --no-dev --optimize-autoloader",
        )?;
    } else {
        log.line("No composer.json; skipping composer install.");
    }

    step("Backup");
    let env = apps::parse_env(&String::from_utf8_lossy(&read_plain(&dotenv, ENV_MAX)?.unwrap_or_default()));
    match db_plan(&spec.name, &env)? {
        DbPlan::Mysql(db) => {
            let f = crate::databases::backup_dump(host, paths, &spec.name, &db, "predeploy")
                .map_err(|e| format!("database backup failed, so nothing was changed: {e}"))?;
            log.line(&format!("Database {db} backed up to {}", f.display()));
        }
        DbPlan::Sqlite => {
            // the SQLite file lives in the code tree: start from the live copy
            let src = home.join("app/database/database.sqlite");
            if let Some(data) = read_plain(&src, 4 * 1024 * 1024 * 1024)? {
                let dst = new.join("database/database.sqlite");
                if apps::is_real_dir(&new.join("database")) {
                    write_owned(host, &dst, &data, uid, web_gid)?;
                    log.line("SQLite database copied from the live site (the old copy stays with the previous release)");
                }
            }
        }
        DbPlan::Other(c) => log.line(&format!("DB_CONNECTION={c}: no automatic backup; take one in Databases if needed.")),
        DbPlan::None => log.line("No DB_CONNECTION in .env; no database to back up."),
    }

    step("Migrate");
    b.php(&["artisan", "migrate", "--force", "--no-interaction"], &new, log, "php artisan migrate --force")?;

    step("Switch");
    {
        // no backup restore or site change may run during the swap
        let _g = agent.lock.blocking_lock();
        swap_in(paths, &spec.name, id, log)?;
    }

    step("Optimize");
    after_swap(&b, log);
    Ok(())
}

/// Swap a kept release back in. The live .env goes with it.
pub fn rollback(agent: &Arc<Agent>, spec: &SiteSpec, id: &str) -> R<String> {
    let paths = &agent.paths;
    let (uid, gid, web_gid) = ids(agent, spec)?;
    let log = Log(apps::log_file(paths, &spec.name, id));
    log.line(&format!("\n==> Rollback to {id}"));
    let home = apps::home(paths, &spec.name);
    let target = apps::releases_dir(paths, &spec.name).join(id);
    if let Some(live) = read_plain(&home.join("app/.env"), ENV_MAX)? {
        write_owned(agent.host.as_ref(), &target.join(".env"), &live, uid, web_gid)?;
    }
    // the agent lock is already held for rollbacks
    swap_in(paths, &spec.name, id, &log)?;
    let php = crate::wordpress::php_cli_pub(paths, spec)?;
    let b = Build { host: agent.host.as_ref(), paths, spec, uid, gid, php };
    after_swap(&b, &log);
    Ok(format!("Release {id} is live again. The database was not rolled back; restore its backup from Backups if needed."))
}

/// After the .env was saved: a cached config (from a deploy or `artisan
/// optimize`) would keep the old values, so rebuild it. If the new .env does
/// not load, drop the cache so Laravel reads the file directly.
pub fn refresh_config(host: &dyn Host, paths: &Paths, spec: &SiteSpec) -> String {
    let app = apps::home(paths, &spec.name).join("app");
    if !matches!(fs::symlink_metadata(app.join("bootstrap/cache/config.php")), Ok(m) if m.is_file()) {
        return "Saved.".into();
    }
    let Ok(php) = crate::wordpress::php_cli_pub(paths, spec) else {
        return "Saved. Run `php artisan config:clear` so Laravel uses the new values.".into();
    };
    let run = |cmd: &str| {
        let argv = vec![php.to_string_lossy().into_owned(), "artisan".into(), cmd.into()];
        crate::wordpress::run_captured(host, paths, spec, argv, app.clone(), vec![], None)
    };
    match run("config:cache") {
        Ok((true, _)) => "Saved. Laravel's cached settings were refreshed.".into(),
        Ok((false, out)) | Err(out) => {
            let _ = run("config:clear");
            let why = out.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
            format!("Saved, but Laravel could not load the new .env, so its settings cache was cleared: {why}")
        }
    }
}

fn last_line(out: &str) -> String {
    out.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string()
}

/// "Clear cache & reload" on the project page, for Laravel and WordPress.
pub fn clear_cache_site(host: &dyn Host, paths: &Paths, name: &str) -> R<String> {
    nanopanel_core::site::site_name(name).map_err(|e| e.to_string())?;
    let spec = sites::load_specs(paths).into_iter().find(|s| s.name == name).ok_or("project not found")?;
    match spec.kind {
        nanopanel_core::site::SiteKind::Laravel => clear_cache(host, paths, &spec),
        nanopanel_core::site::SiteKind::Wordpress => crate::wordpress::clear_cache(host, paths, &spec),
        _ => Err("Clear cache & reload is for Laravel and WordPress projects.".into()),
    }
}

/// Laravel: drop every cache (config, routes, views, events, app cache),
/// build them again like a deploy does, then reload OpenLiteSpeed so OPcache
/// forgets PHP files edited by hand.
pub fn clear_cache(host: &dyn Host, paths: &Paths, spec: &SiteSpec) -> R<String> {
    let app = apps::home(paths, &spec.name).join("app");
    if !app.join("artisan").is_file() {
        return Err("There is no Laravel app here yet. Deploy it first.".into());
    }
    let php = crate::wordpress::php_cli_pub(paths, spec)?;
    let run = |cmd: &str| {
        let argv = vec![php.to_string_lossy().into_owned(), "artisan".into(), cmd.into(), "--no-interaction".into()];
        crate::wordpress::run_captured(host, paths, spec, argv, app.clone(), vec![], None)
    };
    match run("optimize:clear") {
        Ok((true, _)) => {}
        Ok((false, out)) | Err(out) => return Err(format!("php artisan optimize:clear failed: {}", last_line(&out))),
    }
    let warn = match run("optimize") {
        Ok((true, _)) => None,
        Ok((false, out)) | Err(out) => {
            // a half-built cache is worse than none
            let _ = run("optimize:clear");
            Some(last_line(&out))
        }
    };
    sites::restart_ols(host, paths)?;
    Ok(match warn {
        None => "Laravel's caches were cleared and built again, and PHP was reloaded.".into(),
        Some(w) => format!("Caches cleared and PHP reloaded. Building the caches again failed, so the site runs without them: {w}"),
    })
}

#[cfg(test)]
mod tests {

    #[test]
    fn hand_over_makes_files_readable_for_the_web_server() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("rel");
        fs::create_dir_all(root.join("public/build")).unwrap();
        for (f, m) in [("public/build/app.css", 0o600), ("artisan", 0o700), ("public/index.php", 0o666)] {
            fs::write(root.join(f), "x").unwrap();
            fs::set_permissions(root.join(f), fs::Permissions::from_mode(m)).unwrap();
        }
        hand_over(&crate::testing::FakeHost::default(), &root, 0, 0).unwrap();
        let mode = |f: &str| fs::metadata(root.join(f)).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode("public/build/app.css"), 0o640);
        assert_eq!(mode("artisan"), 0o750);
        assert_eq!(mode("public/index.php"), 0o640);
        assert_eq!(mode("public/build"), 0o2750);
    }

    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    #[test]
    fn db_plan_accepts_only_panel_databases() {
        assert!(matches!(db_plan("shop", &env(&[("DB_CONNECTION", "mysql"), ("DB_DATABASE", "shop_main")])), Ok(DbPlan::Mysql(d)) if d == "shop_main"));
        assert!(matches!(db_plan("shop", &env(&[("DB_CONNECTION", "mariadb"), ("DB_DATABASE", "sa_store")])), Ok(DbPlan::Mysql(_))));
        for bad in ["mysql", "other_main", "shop_main;drop", "../x", "shop_", "--all-databases"] {
            assert!(db_plan("shop", &env(&[("DB_CONNECTION", "mysql"), ("DB_DATABASE", bad)])).is_err(), "{bad}");
        }
        assert!(matches!(db_plan("shop", &env(&[("DB_CONNECTION", "sqlite")])), Ok(DbPlan::Sqlite)));
        assert!(matches!(db_plan("shop", &env(&[("DB_CONNECTION", "pgsql")])), Ok(DbPlan::Other(_))));
        assert!(matches!(db_plan("shop", &env(&[])), Ok(DbPlan::None)));
    }

    #[test]
    fn read_plain_refuses_symlinks() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("secret"), "x").unwrap();
        std::os::unix::fs::symlink(d.path().join("secret"), d.path().join(".env")).unwrap();
        assert!(read_plain(&d.path().join(".env"), 100).is_err());
        assert!(read_plain(&d.path().join("missing"), 100).unwrap().is_none());
        assert_eq!(read_plain(&d.path().join("secret"), 100).unwrap().unwrap(), b"x");
    }
}
