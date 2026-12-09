//! Redis for site caches: NanoPanel's settings file, the ACL file (one user
//! per site, limited to its key prefix) and WordPress wiring.

use std::fs;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use nanopanel_core::files::FileOp;
use nanopanel_core::redis::{self as rd, RedisStatus};
use nanopanel_core::site::{self, SiteKind};
use sha2::{Digest, Sha256};

use crate::host::{Host, Input, Prog};
use crate::sites::{self, Paths, R};
use crate::system::{run_ok, write_conf};

const UNIT: &str = "redis-server.service";

fn dir(paths: &Paths) -> PathBuf {
    paths.etc.join("redis")
}
fn main_conf(paths: &Paths) -> PathBuf {
    dir(paths).join("redis.conf")
}
fn our_conf(paths: &Paths) -> PathBuf {
    dir(paths).join("nanopanel.conf")
}
fn acl_file(paths: &Paths) -> PathBuf {
    dir(paths).join("nanopanel.acl")
}
fn admin_pass_file(paths: &Paths) -> PathBuf {
    dir(paths).join("nanopanel-admin.pass")
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn sha256_hex(s: &str) -> String {
    hex(&Sha256::digest(s.as_bytes()))
}

fn random_password() -> String {
    let mut b = [0u8; 24];
    if let Ok(mut f) = fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut b);
    }
    hex(&b)
}

fn admin_password(paths: &Paths) -> Option<String> {
    let s = fs::read_to_string(admin_pass_file(paths)).ok()?;
    let s = s.trim().to_string();
    rd::check_password(&s).ok().map(|_| s)
}

/// redis-cli as the admin user; the password goes in the environment.
fn cli(host: &dyn Host, paths: &Paths, args: &[&str]) -> R<String> {
    let pw = admin_password(paths).ok_or("Redis is not set up yet")?;
    let port = rd::PORT.to_string();
    let mut argv = vec!["-h", "127.0.0.1", "-p", &port, "--user", rd::ADMIN_USER, "--no-auth-warning"];
    argv.extend_from_slice(args);
    let o = host.run_env(Prog::RedisCli, &argv, &[("REDISCLI_AUTH".into(), pw)]).map_err(|e| format!("redis-cli: {e}"))?;
    let out = o.stdout.trim().to_string();
    if !o.ok || out.starts_with("ERR") || out.starts_with("(error)") || out.starts_with("WRONGPASS") || out.starts_with("NOPERM") {
        let msg = if out.is_empty() { o.stderr.trim().to_string() } else { out };
        return Err(format!("Redis: {}", msg.lines().next().unwrap_or("")));
    }
    Ok(out)
}

fn read_users(paths: &Paths) -> Vec<(String, String)> {
    rd::parse_acl(&fs::read_to_string(acl_file(paths)).unwrap_or_default())
}

fn write_acl(host: &dyn Host, paths: &Paths, users: &[(String, String)]) -> R<()> {
    let pw = admin_password(paths).ok_or("Redis is not set up yet")?;
    let text = rd::render_acl(&sha256_hex(&pw), users).map_err(|e| e.to_string())?;
    let f = acl_file(paths);
    write_conf(&f, &text, 0o640)?;
    // the redis server user reads it
    if let Some(g) = host.group_gid("redis") {
        let _ = host.chown(&f, 0, g);
    }
    Ok(())
}

fn configured(paths: &Paths) -> bool {
    let main = fs::read_to_string(main_conf(paths)).unwrap_or_default();
    let line = format!("include {}", our_conf(paths).display());
    main.lines().any(|l| l.trim() == line) && admin_password(paths).is_some() && acl_file(paths).exists()
}

pub fn status(host: &dyn Host, paths: &Paths) -> RedisStatus {
    let installed = main_conf(paths).exists();
    let configured = configured(paths);
    let max_mb = fs::read_to_string(our_conf(paths)).ok().and_then(|t| {
        t.lines().find_map(|l| l.trim().strip_prefix("maxmemory ")?.trim().strip_suffix("mb")?.parse().ok())
    });
    let mut s = RedisStatus { installed, configured, running: false, max_mb, used_bytes: None, version: None, sites: read_users(paths).into_iter().map(|u| u.0).collect() };
    if configured {
        if let Ok(info) = cli(host, paths, &["INFO", "server"]) {
            s.running = true;
            s.version = info.lines().find_map(|l| l.strip_prefix("redis_version:")).map(|v| v.trim().to_string());
        }
        if s.running {
            s.used_bytes = cli(host, paths, &["INFO", "memory"]).ok().and_then(|i| i.lines().find_map(|l| l.strip_prefix("used_memory:")?.trim().parse().ok()));
        }
    }
    s
}

/// Install Redis when missing, then take it over: default user off, admin
/// user, ACL file, memory cap, localhost only.
pub fn setup(host: &dyn Host, paths: &Paths, max_mb: u32) -> R<String> {
    rd::check_max_mb(max_mb).map_err(|e| e.to_string())?;
    if !main_conf(paths).exists() {
        run_ok(host, Prog::AptGet, &["update", "-q"], "apt-get update")?;
        run_ok(host, Prog::AptGet, &["install", "-y", "-q", "redis-server"], "installing Redis")?;
        if !main_conf(paths).exists() {
            return Err("Redis was installed but /etc/redis/redis.conf is missing".into());
        }
    }
    let pf = admin_pass_file(paths);
    if admin_password(paths).is_none() {
        let _ = fs::remove_file(&pf);
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&pf)
            .and_then(|mut f| std::io::Write::write_all(&mut f, format!("{}\n", random_password()).as_bytes()))
            .map_err(|e| format!("admin password: {e}"))?;
    }
    write_acl(host, paths, &read_users(paths))?;
    write_conf(&our_conf(paths), &rd::render_conf(&acl_file(paths).to_string_lossy(), max_mb), 0o644)?;
    let main = fs::read_to_string(main_conf(paths)).map_err(|e| format!("redis.conf: {e}"))?;
    let line = format!("include {}", our_conf(paths).display());
    if !main.lines().any(|l| l.trim() == line) {
        // last, so our settings win over the package defaults
        let mode = fs::metadata(main_conf(paths)).map(|m| m.mode() & 0o777).unwrap_or(0o640);
        let text = format!("{}{}\n# Added by NanoPanel\n{line}\n", main, if main.ends_with('\n') { "" } else { "\n" });
        write_conf(&main_conf(paths), &text, mode)?;
        if let (Some(g), Ok(m)) = (host.group_gid("redis"), fs::metadata(main_conf(paths))) {
            let _ = host.chown(&main_conf(paths), m.uid(), g);
        }
    }
    run_ok(host, Prog::Systemctl, &["enable", UNIT], "enable Redis")?;
    run_ok(host, Prog::Systemctl, &["restart", UNIT], "start Redis")?;
    Ok(format!("Redis is ready: localhost only, {max_mb} MB, a separate user and key prefix per project."))
}

/// Load the ACL file into the running server (restart if that fails).
fn reload(host: &dyn Host, paths: &Paths) -> R<()> {
    if cli(host, paths, &["ACL", "LOAD"]).is_ok() {
        return Ok(());
    }
    run_ok(host, Prog::Systemctl, &["restart", UNIT], "restart Redis").map(|_| ())
}

pub fn set_site(host: &dyn Host, paths: &Paths, name: &str, hash: Option<&str>) -> R<String> {
    site::site_name(name).map_err(|e| e.to_string())?;
    if !configured(paths) {
        return Err("Set up Redis on the Server page first.".into());
    }
    let mut users: Vec<(String, String)> = read_users(paths).into_iter().filter(|u| u.0 != name).collect();
    if let Some(h) = hash {
        rd::check_hash(h).map_err(|e| e.to_string())?;
        if !sites::load_specs(paths).iter().any(|s| s.name == name) {
            return Err("site not found".into());
        }
        users.push((name.to_string(), h.to_string()));
    }
    write_acl(host, paths, &users)?;
    reload(host, paths)?;
    if hash.is_none() {
        // drop the site's keys; selective, so other sites keep their cache
        let pattern = format!("{}*", rd::prefix_for(name));
        let script = "local n=0 local c='0' repeat local r=redis.call('SCAN',c,'MATCH',ARGV[1],'COUNT',1000) c=r[1] for _,k in ipairs(r[2]) do redis.call('UNLINK',k) n=n+1 end until c=='0' return n";
        let _ = cli(host, paths, &["EVAL", script, "0", &pattern]);
    }
    Ok(match hash {
        Some(_) => format!("Redis user {} can use keys starting with {}.", rd::user_for(name), rd::prefix_for(name)),
        None => "Redis access removed and the project's keys deleted.".into(),
    })
}

/// Remove a deleted site's Redis user (best effort).
pub fn forget_site(host: &dyn Host, paths: &Paths, name: &str) {
    if configured(paths) && read_users(paths).iter().any(|u| u.0 == name) {
        let _ = set_site(host, paths, name, None);
    }
}

/// wp-config.php relative to the site home.
fn wp_config(paths: &Paths, name: &str) -> R<String> {
    let spec = sites::load_specs(paths).into_iter().find(|s| s.name == name).ok_or("site not found")?;
    if spec.kind != SiteKind::Wordpress {
        return Err("Redis object cache is for WordPress projects; other projects use the connection details.".into());
    }
    Ok(format!("{}/wp-config.php", spec.kind.docroot()))
}

/// Read a text file of a site as the site user (confined to its home).
pub(crate) fn user_read(host: &dyn Host, name: &str, home: &Path, rel: &str) -> R<String> {
    let (uid, gid) = host.user_ids(&site::linux_user_for(name)).ok_or("site user not found")?;
    let o = host.fsop(uid, gid, home, &FileOp::Read { path: rel.into() }, Input::None, None).map_err(|e| format!("file helper: {e}"))?;
    if !o.ok {
        return Err(format!("{rel}: {}", o.stderr.trim()));
    }
    Ok(o.stdout)
}

/// Replace a text file of a site as the site user (mode kept).
pub(crate) fn user_write(host: &dyn Host, name: &str, home: &Path, rel: &str, text: &str) -> R<()> {
    let (uid, gid) = host.user_ids(&site::linux_user_for(name)).ok_or("site user not found")?;
    let op = FileOp::Write { path: rel.into(), upload: "0".repeat(64) };
    let o = host.fsop(uid, gid, home, &op, Input::Text(text), None).map_err(|e| format!("file helper: {e}"))?;
    if !o.ok {
        return Err(format!("{rel}: {}", o.stderr.trim()));
    }
    Ok(())
}

/// WordPress: write the settings block and turn the Redis Object Cache
/// plugin on, or take both away (password None).
pub fn wp_redis(host: &dyn Host, paths: &Paths, name: &str, password: Option<&str>) -> R<String> {
    site::site_name(name).map_err(|e| e.to_string())?;
    let rel = wp_config(paths, name)?;
    let home = paths.home(name);
    if !home.join(&rel).exists() {
        return Err("Install WordPress first.".into());
    }
    let text = user_read(host, name, &home, &rel)?;
    match password {
        Some(pw) => {
            if !read_users(paths).iter().any(|u| u.0 == name) {
                return Err("this project has no Redis user yet".into());
            }
            let block = rd::wp_block(name, pw).map_err(|e| e.to_string())?;
            let new = rd::insert_wp_block(&text, &block).ok_or("could not find where to add the settings in wp-config.php")?;
            user_write(host, name, &home, &rel, &new)?;
            let (ok, out) = crate::wordpress::wp_run(host, paths, name, &["plugin", "install", "redis-cache", "--activate"])?;
            if !ok {
                return Err(format!("installing the Redis Object Cache plugin failed: {out}"));
            }
            let (ok, out) = crate::wordpress::wp_run(host, paths, name, &["redis", "enable", "--force"])?;
            if !ok {
                return Err(format!("turning on the object cache failed: {out}"));
            }
            Ok("WordPress now caches objects in Redis.".into())
        }
        None => {
            let _ = crate::wordpress::wp_run(host, paths, name, &["redis", "disable"]);
            let _ = crate::wordpress::wp_run(host, paths, name, &["plugin", "deactivate", "redis-cache"]);
            let new = rd::strip_block(&text);
            if new != text {
                user_write(host, name, &home, &rel, &new)?;
            }
            Ok("The Redis object cache is off for this WordPress site.".into())
        }
    }
}
