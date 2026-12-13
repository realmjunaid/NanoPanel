//! WordPress: one-click install and WP-CLI tools. WP-CLI runs as the site
//! user with the site's own PHP (lsphp CLI). Passwords go through stdin
//! (`--prompt`), never on the command line.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use nanopanel_core::db::{self, WpAction};
use nanopanel_core::site::{self, SiteKind, SiteSpec};

use crate::host::{Host, Prog, RunSpec};
use crate::sites::{self, Paths, R};

pub const WP_CLI_VERSION: &str = "2.12.0";

fn io<E: std::fmt::Display>(ctx: &str) -> impl FnOnce(E) -> String + '_ {
    move |e| format!("{ctx}: {e}")
}

fn wp_cli_path(paths: &Paths) -> PathBuf {
    paths.runtimes.join("wp-cli.phar")
}

fn php_cli(paths: &Paths, spec: &SiteSpec) -> R<PathBuf> {
    let v = spec.php.ok_or("this site has no PHP")?;
    let p = paths.ols_root.join(v.lsphp()).join("bin/php");
    // the test sandbox fakes lsphp and only has bin/lsphp
    let fallback = paths.ols_root.join(v.lsphp()).join("bin/lsphp");
    if p.exists() {
        Ok(p)
    } else if fallback.exists() {
        Ok(fallback)
    } else {
        Err(format!("PHP {} CLI not found. Run: sudo apt-get install {}", v.label(), v.lsphp()))
    }
}

/// Download WP-CLI from GitHub and check it against the published SHA-512.
pub fn ensure_wp_cli(host: &dyn Host, paths: &Paths) -> R<PathBuf> {
    let dest = wp_cli_path(paths);
    if dest.exists() {
        return Ok(dest);
    }
    fs::create_dir_all(&paths.runtimes).map_err(io("runtimes dir"))?;
    let base = format!("https://github.com/wp-cli/wp-cli/releases/download/v{WP_CLI_VERSION}/wp-cli-{WP_CLI_VERSION}.phar");
    let tmp = paths.runtimes.join(".wp-cli.phar.download");
    let sum = paths.runtimes.join(".wp-cli.phar.sha512");
    let tmp_s = tmp.to_string_lossy().into_owned();
    let sum_s = sum.to_string_lossy().into_owned();
    let r = (|| -> R<()> {
        for (url, out) in [(base.clone(), &tmp_s), (format!("{base}.sha512"), &sum_s)] {
            let o = host.run(Prog::Curl, &["-fsSL", "--proto", "=https", "--max-time", "120", "-o", out, &url]).map_err(io("curl"))?;
            if !o.ok {
                return Err(format!("could not download WP-CLI: {}", o.stderr.trim()));
            }
        }
        let want = fs::read_to_string(&sum).map_err(io("read checksum"))?;
        let want = want.split_whitespace().next().unwrap_or("").to_lowercase();
        let o = host.run(Prog::Sha512sum, &[&tmp_s]).map_err(io("sha512sum"))?;
        let got = o.stdout.split_whitespace().next().unwrap_or("").to_lowercase();
        if want.len() != 128 || got != want {
            return Err("WP-CLI checksum mismatch: not installed".into());
        }
        fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o755)).map_err(io("chmod"))?;
        fs::rename(&tmp, &dest).map_err(io("install WP-CLI"))?;
        Ok(())
    })();
    let _ = fs::remove_file(&tmp);
    let _ = fs::remove_file(&sum);
    r.map(|_| dest)
}

fn spec_of(paths: &Paths, name: &str) -> R<SiteSpec> {
    site::site_name(name).map_err(|e| e.to_string())?;
    let spec = sites::load_specs(paths).into_iter().find(|s| s.name == name).ok_or("site not found")?;
    if spec.kind != SiteKind::Wordpress {
        return Err("this is not a WordPress site".into());
    }
    Ok(spec)
}

/// Run `php wp-cli.phar <args>` as the site user in the docroot; returns the output.
fn wp(host: &dyn Host, paths: &Paths, spec: &SiteSpec, args: &[&str], stdin: Option<String>) -> R<(bool, String)> {
    let php = php_cli(paths, spec)?;
    let cli = ensure_wp_cli(host, paths)?;
    let home = paths.home_root.join(spec.linux_user());
    let docroot = home.join(spec.kind.docroot());
    let mut argv = vec![php.to_string_lossy().into_owned(), cli.to_string_lossy().into_owned()];
    argv.extend(args.iter().map(|a| a.to_string()));
    argv.push("--no-color".into());
    let env = vec![("WP_CLI_CACHE_DIR".to_string(), home.join("tmp/wp-cli-cache").to_string_lossy().into_owned())];
    run_captured(host, paths, spec, argv, docroot, env, stdin)
}

/// "Clear cache & reload": WordPress's object cache (Redis too), the
/// LiteSpeed Cache plugin's pages when it is active, then reload OpenLiteSpeed
/// so OPcache forgets PHP files changed by hand or by an update.
pub fn clear_cache(host: &dyn Host, paths: &Paths, spec: &SiteSpec) -> R<String> {
    let last = |out: &str| out.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
    let mut done = vec!["object cache flushed"];
    match wp(host, paths, spec, &["cache", "flush"], None) {
        Ok((true, _)) => {}
        Ok((false, out)) | Err(out) => return Err(format!("wp cache flush failed: {}", last(&out))),
    }
    if matches!(wp(host, paths, spec, &["plugin", "is-active", "litespeed-cache"], None), Ok((true, _))) {
        match wp(host, paths, spec, &["litespeed-purge", "all"], None) {
            Ok((true, _)) => done.push("LiteSpeed Cache pages purged"),
            _ => done.push("LiteSpeed Cache could not be purged"),
        }
    }
    sites::restart_ols(host, paths)?;
    done.push("PHP reloaded");
    Ok(format!("Done: {}.", done.join(", ")))
}

/// Run a program as the site user (memory/CPU capped, 10 minutes max) and
/// return (ok, the last 32 KB of its output). The output file lives in a
/// root-only folder, never in the site user's folders.
pub(crate) fn run_captured(
    host: &dyn Host,
    paths: &Paths,
    spec: &SiteSpec,
    argv: Vec<String>,
    cwd: PathBuf,
    extra_env: Vec<(String, String)>,
    stdin: Option<String>,
) -> R<(bool, String)> {
    let (uid, gid) = host.user_ids(&spec.linux_user()).ok_or("site user not found")?;
    let home = paths.home_root.join(spec.linux_user());
    fs::create_dir_all(&paths.deploy_logs).map_err(io("log dir"))?;
    let log = paths.deploy_logs.join(format!("run-{}-{}.log", spec.name, random_salt().chars().filter(|c| c.is_ascii_alphanumeric()).take(12).collect::<String>()));
    let _ = fs::remove_file(&log);
    let mut env = vec![
        ("PATH".to_string(), "/usr/local/bin:/usr/bin:/bin".to_string()),
        ("HOME".to_string(), home.to_string_lossy().into_owned()),
    ];
    env.extend(extra_env);
    let ok = host
        .run_as(
            &RunSpec {
                uid,
                gid,
                home: home.clone(),
                cwd,
                argv,
                env,
                env_file: None,
                memory_mb: 512,
                cpu_percent: 100,
                timeout_secs: 600,
                read_only: vec![paths.runtimes.clone(), paths.ols_root.clone()],
                stdin,
            },
            &log,
        )
        .map_err(io("run"))?;
    let mut out = String::new();
    if let Ok(mut f) = fs::File::open(&log) {
        let _ = f.read_to_string(&mut out);
    }
    let _ = fs::remove_file(&log);
    let max = 32 * 1024;
    if out.len() > max {
        let mut i = out.len() - max;
        while !out.is_char_boundary(i) {
            i += 1;
        }
        out = out[i..].to_string();
    }
    Ok((ok, out.trim().to_string()))
}

pub(crate) fn php_cli_pub(paths: &Paths, spec: &SiteSpec) -> R<PathBuf> {
    php_cli(paths, spec)
}

fn random_salt() -> String {
    const CH: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789!#%()*+,-./:;<=>?@[]^_{|}~";
    let mut b = [0u8; 64];
    if let Ok(mut f) = fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut b);
    }
    b.iter().map(|x| CH[*x as usize % CH.len()] as char).collect()
}

#[allow(clippy::too_many_arguments)]
pub fn install(
    host: &dyn Host,
    paths: &Paths,
    name: &str,
    dbname: &str,
    password: &str,
    url: &str,
    title: &str,
    admin_user: &str,
    admin_email: &str,
    admin_password: &str,
) -> R<String> {
    let spec = spec_of(paths, name)?;
    db::db_name(name, dbname).map_err(|e| e.to_string())?;
    db::db_password(password).map_err(|e| e.to_string())?;
    db::wp_title(title).map_err(|e| e.to_string())?;
    db::wp_user(admin_user).map_err(|e| e.to_string())?;
    db::wp_password(admin_password).map_err(|e| e.to_string())?;
    nanopanel_core::validate::email(admin_email).map_err(|e| e.to_string())?;
    if !(url.starts_with("http://") || url.starts_with("https://")) || url.len() > 300 || url.chars().any(|c| c.is_control() || c == ' ') {
        return Err("invalid site URL".into());
    }
    let (uid, _) = host.user_ids(&spec.linux_user()).ok_or("site user not found")?;
    let home = paths.home_root.join(spec.linux_user());
    let docroot = home.join(spec.kind.docroot());
    if docroot.join("wp-config.php").exists() || docroot.join("wp-settings.php").exists() {
        return Err("WordPress is already installed here".into());
    }
    // only our placeholder may be there
    let others: Vec<String> = fs::read_dir(&docroot)
        .map_err(io("docroot"))?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n != "index.html")
        .collect();
    if !others.is_empty() {
        return Err(format!("the site folder is not empty ({}). Delete the files first or restore a backup.", others.join(", ")));
    }
    let placeholder = docroot.join("index.html");
    let saved_index = fs::read(&placeholder).ok();
    if placeholder.exists() {
        fs::remove_file(&placeholder).map_err(io("remove placeholder"))?;
    }
    // a failed download or core install must not leave wp-settings.php behind,
    // or the next attempt is refused as "already installed"
    let finish = (|| -> R<String> {
        let (ok, out) = wp(host, paths, &spec, &["core", "download", "--locale=en_US"], None)?;
        if !ok {
            return Err(format!("downloading WordPress failed: {}", last_lines(&out, 3)));
        }
        let salts: [String; 8] = std::array::from_fn(|_| random_salt());
        let cfg = docroot.join("wp-config.php");
        let rel = format!("{}/wp-config.php", spec.kind.docroot());
        crate::fsops::write_beneath(&home, &rel, &db::render_wp_config(dbname, password, &salts), 0o640).map_err(io("write wp-config.php"))?;
        let web_gid = host.group_gid("nogroup").unwrap_or(uid);
        host.chown(&cfg, uid, web_gid).map_err(io("chown"))?;

        let url_arg = format!("--url={url}");
        let title_arg = format!("--title={title}");
        let user_arg = format!("--admin_user={admin_user}");
        let email_arg = format!("--admin_email={admin_email}");
        let (ok, out) = wp(
            host,
            paths,
            &spec,
            &["core", "install", &url_arg, &title_arg, &user_arg, &email_arg, "--skip-email", "--prompt=admin_password"],
            Some(format!("{admin_password}\n")),
        )?;
        if !ok {
            // WP-CLI logs the prompted password back on stdout
            return Err(format!("WordPress install failed: {}", last_lines(&out.replace(admin_password, "*****"), 3)));
        }
        let (ok, _) = wp(host, paths, &spec, &["plugin", "install", "litespeed-cache", "--activate"], None)?;
        let cache = if ok { " LiteSpeed Cache is active." } else { " (LiteSpeed Cache could not be installed; add it later from the WordPress admin.)" };
        Ok(format!("WordPress is installed. Sign in at {url}/wp-admin as {admin_user}.{cache}"))
    })();
    if finish.is_err() {
        clear_docroot(&docroot);
        if let Some(bytes) = saved_index {
            if fs::write(&placeholder, bytes).is_ok() {
                let _ = host.chown(&placeholder, uid, host.group_gid("nogroup").unwrap_or(uid));
            }
        }
    }
    finish
}

/// Remove everything in `docroot` without following symlinks.
fn clear_docroot(docroot: &Path) {
    let Ok(rd) = fs::read_dir(docroot) else { return };
    for ent in rd.flatten() {
        let p = ent.path();
        let Ok(meta) = fs::symlink_metadata(&p) else { continue };
        if meta.file_type().is_symlink() || meta.is_file() {
            let _ = fs::remove_file(&p);
        } else {
            let _ = fs::remove_dir_all(&p);
        }
    }
}

fn last_lines(s: &str, n: usize) -> String {
    let v: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    v[v.len().saturating_sub(n)..].join(" | ")
}

pub fn cli(host: &dyn Host, paths: &Paths, name: &str, action: &WpAction) -> R<String> {
    let spec = spec_of(paths, name)?;
    action.validate().map_err(|e| e.to_string())?;
    let docroot = paths.home_root.join(spec.linux_user()).join(spec.kind.docroot());
    if !docroot.join("wp-config.php").exists() {
        return Err("WordPress is not installed on this site".into());
    }
    let (ok, out) = match action {
        WpAction::Info => wp(host, paths, &spec, &["core", "version"], None)?,
        WpAction::SearchReplace { from, to, dry_run } => {
            let mut args = vec!["search-replace", from.as_str(), to.as_str(), "--all-tables-with-prefix", "--precise", "--skip-columns=guid", "--report-changed-only"];
            if *dry_run {
                args.push("--dry-run");
            }
            wp(host, paths, &spec, &args, None)?
        }
        WpAction::CoreUpdate => wp(host, paths, &spec, &["core", "update"], None)?,
        WpAction::PluginUpdateAll => wp(host, paths, &spec, &["plugin", "update", "--all"], None)?,
        WpAction::ResetPassword { user, password } => {
            let (ok, out) = wp(host, paths, &spec, &["user", "update", user.as_str(), "--prompt=user_pass"], Some(format!("{password}\n")))?;
            (ok, out.replace(password, "*****"))
        }
        WpAction::ListAdmins => wp(host, paths, &spec, &["user", "list", "--role=administrator", "--field=user_login"], None)?,
    };
    if !ok {
        return Err(if out.is_empty() { "WP-CLI failed".into() } else { last_lines(&out, 6) });
    }
    Ok(if out.is_empty() { "Done.".into() } else { out })
}

pub fn wp_config_exists(paths: &Paths, spec: &SiteSpec) -> bool {
    Path::new(&paths.home_root.join(spec.linux_user()).join(spec.kind.docroot()).join("wp-config.php")).exists()
}

/// Run WP-CLI for a WordPress site; returns (ok, last lines of output).
pub(crate) fn wp_run(host: &dyn Host, paths: &Paths, name: &str, args: &[&str]) -> R<(bool, String)> {
    let spec = spec_of(paths, name)?;
    let (ok, out) = wp(host, paths, &spec, args, None)?;
    Ok((ok, last_lines(&out, 4)))
}


/// Seconds a one-time sign-in link stays valid.
pub const LOGIN_TTL_SECS: u64 = 60;
const LOGIN_PLUGIN: &str = include_str!("wp_login.php");

/// Arm a one-time sign-in: install the small must-use plugin (as the site
/// user) and store `sha256(token)|user|expiry` in a WordPress option.
pub fn arm_login(host: &dyn Host, paths: &Paths, name: &str, user: &str, token_hash: &str) -> R<String> {
    let spec = spec_of(paths, name)?;
    db::wp_user(user).map_err(|e| e.to_string())?;
    if token_hash.len() != 64 || !token_hash.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) {
        return Err("bad token".into());
    }
    let home = paths.home_root.join(spec.linux_user());
    let docroot = spec.kind.docroot();
    if !home.join(docroot).join("wp-config.php").exists() {
        return Err("WordPress is not installed on this site".into());
    }
    let (uid, gid) = host.user_ids(&spec.linux_user()).ok_or("site user not found")?;
    let mu = format!("{docroot}/wp-content/mu-plugins");
    for dir in [format!("{docroot}/wp-content"), mu.clone()] {
        if home.join(&dir).is_dir() {
            continue;
        }
        let o = host
            .fsop(uid, gid, &home, &nanopanel_core::files::FileOp::Mkdir { path: dir.clone() }, crate::host::Input::None, None)
            .map_err(|e| format!("file helper: {e}"))?;
        if !o.ok {
            return Err(format!("{dir}: {}", o.stderr.trim()));
        }
    }
    let plugin = format!("{mu}/nanopanel-login.php");
    let current = crate::redis::user_read(host, name, &home, &plugin).unwrap_or_default();
    if current != LOGIN_PLUGIN {
        crate::redis::user_write(host, name, &home, &plugin, LOGIN_PLUGIN)?;
    }
    // the plugin itself refuses users without manage_options
    let expires = now_secs() + LOGIN_TTL_SECS;
    let value = format!("{token_hash}|{user}|{expires}");
    let (ok, out) = wp(host, paths, &spec, &["option", "update", "nanopanel_login", &value, "--autoload=no"], None)?;
    if !ok {
        return Err(if out.is_empty() { "WP-CLI failed".into() } else { last_lines(&out, 4) });
    }
    Ok("ready".into())
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}
