//! One-click install of server software from the Services page:
//! OpenLiteSpeed, PHP versions, Python, Node.js. Same steps as
//! `scripts/install.sh --with-ols`, so a server set up either way ends the same.

use std::fs;

use nanopanel_core::protocol::{Component, Removable};
use nanopanel_core::site::PhpVersion;

use crate::host::{Host, Prog};
use crate::pkg;
use crate::sites::{self, Paths, R};

fn apt(host: &dyn Host, pkgs: &[&str]) -> R<()> {
    crate::pkg::install(host, pkgs, &pkgs.join(" "))
}

/// OpenLiteSpeed's main config, locked down for NanoPanel: no public
/// listener or example site, client IPs only from Nginx on 127.0.0.1.
pub fn lockdown_ols_conf(text: &str) -> String {
    let mut out = Vec::new();
    let mut skip = false;
    let mut in_acl = false;
    let mut have_proxy_header = false;
    for line in text.lines() {
        let t = line.trim_start();
        // `{` may sit on this line or the next. Skip until the block's closing `}` at column 0.
        let starts_block = |kw: &str, name: &str| {
            let mut w = t.split_whitespace();
            if w.next() != Some(kw) {
                return false;
            }
            let Some(raw) = w.next() else { return false };
            let block_name = raw.trim_end_matches('{');
            let extra = w.next();
            block_name == name && (extra.is_none() || extra == Some("{"))
        };
        if !skip && (starts_block("listener", "Default") || starts_block("virtualhost", "Example")) {
            skip = true;
            continue;
        }
        if skip {
            if line.starts_with('}') {
                skip = false;
            }
            continue;
        }
        if t.starts_with("useIpInProxyHeader") {
            have_proxy_header = true;
            out.push("useIpInProxyHeader        2".to_string());
            continue;
        }
        if t.starts_with("accessControl") {
            in_acl = true;
        }
        if in_acl {
            let mut w = t.split_whitespace();
            if w.next() == Some("allow") && w.next() == Some("ALL") && w.next().is_none() {
                let indent = &line[..line.len() - t.len()];
                out.push(format!("{indent}allow                   ALL, 127.0.0.1T"));
                continue;
            }
            if t.starts_with('}') {
                in_acl = false;
            }
        }
        out.push(line.to_string());
    }
    if !have_proxy_header {
        if let Some(i) = out.iter().position(|l| l.trim_start().starts_with("serverName")) {
            out.insert(i, "useIpInProxyHeader        2".to_string());
        } else {
            out.insert(0, "useIpInProxyHeader        2".to_string());
        }
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

/// The OLS admin console listens on 127.0.0.1 only.
pub fn lockdown_admin_conf(text: &str) -> String {
    text.lines()
        .map(|l| {
            let t = l.trim_start();
            if t.starts_with("address") && t.trim_end().ends_with("*:7080") {
                format!("{}address                 127.0.0.1:7080", &l[..l.len() - t.len()])
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

fn install_ols(host: &dyn Host, paths: &Paths) -> R<String> {
    if !host.exists(Prog::Lswsctrl) {
        // LiteSpeed's own repository script, as in install.sh; kept in a
        // root-only temp folder and run with bash (no shell string).
        let dir = paths.update_dir.join("ols-repo");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|e| format!("temp dir: {e}"))?;
        fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700)).map_err(|e| format!("temp dir: {e}"))?;
        let script = dir.join("repo.sh");
        let s = script.to_string_lossy().into_owned();
        let o = host.run(Prog::Curl, &["-fsSL", "--proto", "=https", "--max-time", "120", "-o", &s, "https://repo.litespeed.sh"]).map_err(|e| format!("curl: {e}"))?;
        if !o.ok {
            let _ = fs::remove_dir_all(&dir);
            return Err(format!("could not download the LiteSpeed repository script: {}", o.stderr.trim()));
        }
        let before = pkg::snapshot(paths);
        let o = host.run(Prog::Bash, &[&s]).map_err(|e| format!("bash: {e}"))?;
        let _ = fs::remove_dir_all(&dir);
        // the script may leave a key apt cannot read (see pkg.rs); then the
        // repository never loads and "openlitespeed" is not found
        let added = pkg::update(host, paths).and_then(|_| apt(host, &["openlitespeed"]));
        if let Err(e) = added {
            // take the repository out again, so other installs keep working
            pkg::remove_added(paths, &before);
            let _ = pkg::update(host, paths);
            let why = if o.ok { e } else { format!("adding the LiteSpeed repository failed: {}", pkg::apt_error(&o.stderr, &o.stdout)) };
            return Err(format!("{why}. The LiteSpeed repository was removed again, so other installs are not affected."));
        }
    }
    let conf = paths.ols_root.join("conf/httpd_config.conf");
    if let Ok(text) = fs::read_to_string(&conf) {
        let orig = paths.ols_root.join("conf/httpd_config.conf.nanopanel-orig");
        if !orig.exists() {
            let _ = fs::write(&orig, &text);
        }
        sites::write_atomic(&conf, &lockdown_ols_conf(&text), 0o640)?;
        if let Some((uid, _)) = host.user_ids("lsadm") {
            let gid = host.group_gid("nogroup").unwrap_or(0);
            let _ = host.chown(&conf, uid, gid);
        }
    }
    lock_admin(paths)?;
    let _ = host.run(Prog::Systemctl, &["enable", "lsws"]);
    sites::restart_ols(host, paths)?;
    Ok("OpenLiteSpeed is installed, listens on 127.0.0.1 only and sits behind Nginx. Install a PHP version next.".into())
}

/// Keep OpenLiteSpeed's WebAdmin (port 7080) on 127.0.0.1.
pub fn lock_admin(paths: &Paths) -> R<()> {
    let admin = paths.ols_root.join("admin/conf/admin_config.conf");
    if let Ok(text) = fs::read_to_string(&admin) {
        let locked = lockdown_admin_conf(&text);
        if locked != text {
            sites::write_atomic(&admin, &locked, 0o640)?;
        }
    }
    Ok(())
}

fn install_php(host: &dyn Host, paths: &Paths, v: PhpVersion) -> R<String> {
    if !host.exists(Prog::Lswsctrl) {
        return Err("install OpenLiteSpeed first".into());
    }
    let base = v.lsphp();
    apt(host, &[base, &format!("{base}-common"), &format!("{base}-mysql")])?;
    let mut missing = Vec::new();
    for ext in ["curl", "intl", "imagick", "redis"] {
        if apt(host, &[&format!("{base}-{ext}")]).is_err() {
            missing.push(ext);
        }
    }
    let _ = sites::restart_ols(host, paths);
    let extra = if missing.is_empty() { String::new() } else { format!(" (not available: {})", missing.join(", ")) };
    Ok(format!("PHP {} is installed{extra}.", v.label()))
}

pub fn install(host: &dyn Host, paths: &Paths, c: Component) -> R<String> {
    match c {
        Component::OpenLiteSpeed => {
            pkg::update(host, paths)?;
            install_ols(host, paths)
        }
        Component::Php { version } => {
            pkg::update(host, paths)?;
            install_php(host, paths, version)
        }
        Component::Python => {
            pkg::update(host, paths)?;
            apt(host, &["python3", "python3-venv", "python3-pip"])?;
            Ok("Python 3 with venv and pip is installed.".into())
        }
        Component::Node { version } => crate::apps::install_node(host, paths, version, None),
    }
}

/// Purge the installed packages matching each dpkg glob. Err when none is installed.
fn purge_matching(host: &dyn Host, globs: &[&str], what: &str) -> R<()> {
    let mut pkgs: Vec<String> = globs.iter().flat_map(|g| pkg::installed(host, g)).collect();
    pkgs.sort();
    pkgs.dedup();
    // never take Python itself: Ubuntu needs it
    pkgs.retain(|p| p != "python3" && !p.starts_with("python3.") || p.ends_with("-venv"));
    if pkgs.is_empty() {
        return Err(format!("{what} is not installed."));
    }
    pkg::purge(host, &pkgs, what)
}

/// Remove server software. The web panel has already checked that nothing
/// uses it; this only does the removal.
pub fn uninstall(host: &dyn Host, paths: &Paths, c: Removable) -> R<String> {
    let what = c.label();
    match c {
        Removable::OpenLiteSpeed => {
            let _ = host.run(Prog::Systemctl, &["disable", "--now", sites::OLS_UNIT]);
            purge_matching(host, &["openlitespeed", "lsphp*"], &what)?;
            let _ = fs::remove_dir_all(&paths.ols_root);
            pkg::remove_sources_named(paths, "lst_");
            Ok("OpenLiteSpeed and every PHP version were removed from the server.".into())
        }
        Removable::Php { version } => {
            purge_matching(host, &[&format!("{}*", version.lsphp())], &what)?;
            Ok(format!("{what} was removed from the server."))
        }
        Removable::Node { version } => {
            let dir = paths.runtimes.join(version.dir_name());
            if !dir.join("bin/node").exists() {
                return Err(format!("{what} is not installed."));
            }
            fs::remove_dir_all(&dir).map_err(|e| format!("removing {}: {e}", dir.display()))?;
            Ok(format!("{what} was removed from the server."))
        }
        Removable::PythonTools => {
            purge_matching(host, &["python3-venv", "python3-pip", "python3.*-venv"], &what)?;
            Ok("Python's venv and pip were removed. Python 3 itself stays: Ubuntu needs it.".into())
        }
        Removable::Postgresql => {
            let dump = crate::postgres::dump_everything(host, paths)?;
            let _ = host.run(Prog::Systemctl, &["disable", "--now", "postgresql.service"]);
            purge_matching(host, &["postgresql*"], &what)?;
            let _ = fs::remove_dir_all(&paths.pg_conf);
            let _ = fs::remove_dir_all(&paths.pg_data);
            // the repository of the newer client tools goes with it
            let (source, pin) = crate::pkg::pgdg_files(paths);
            let _ = fs::remove_file(source);
            let _ = fs::remove_file(pin);
            Ok(format!("PostgreSQL was removed from the server. A backup of every database was kept: {}", dump.display()))
        }
        Removable::Redis => {
            let _ = host.run(Prog::Systemctl, &["disable", "--now", "redis-server.service"]);
            purge_matching(host, &["redis-server", "redis-tools", "redis"], &what)?;
            let _ = fs::remove_dir_all(paths.etc.join("redis"));
            Ok("Redis was removed from the server.".into())
        }
        Removable::Fail2ban => {
            let _ = host.run(Prog::Systemctl, &["disable", "--now", "fail2ban.service"]);
            purge_matching(host, &["fail2ban"], &what)?;
            let f = paths.etc.join("fail2ban");
            for x in ["jail.d/nanopanel.local", "filter.d/nanopanel.conf", "filter.d/nanopanel-wordpress.conf"] {
                let _ = fs::remove_file(f.join(x));
            }
            Ok("Fail2ban was removed from the server.".into())
        }
        Removable::Clamav => {
            for u in ["clamav-daemon.socket", "clamav-daemon.service", "clamav-freshclam.service"] {
                let _ = host.run(Prog::Systemctl, &["disable", "--now", u]);
            }
            purge_matching(host, &["clamav*", "clamdscan", "libclamav*"], &what)?;
            let _ = fs::remove_dir_all(&paths.clamav_db);
            Ok("ClamAV was removed from the server, with its virus signatures.".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{temp_paths, FakeHost};

    fn purged(h: &FakeHost) -> Vec<String> {
        h.calls.lock().unwrap().iter().filter(|c| c.starts_with("AptGet purge")).cloned().collect()
    }

    #[test]
    fn uninstall_removes_only_what_was_asked() {
        let d = tempfile::tempdir().unwrap();
        let paths = temp_paths(d.path(), true);
        let h = FakeHost::with_paths(true, &paths);
        *h.packages.lock().unwrap() = ["openlitespeed", "lsphp83", "lsphp83-common", "lsphp83-mysql", "lsphp82", "lsphp82-common", "python3", "python3.12", "python3-venv", "python3.12-venv", "python3-pip", "redis-server", "redis-tools", "fail2ban", "clamav", "clamav-daemon", "clamav-base", "clamav-freshclam", "clamdscan", "libclamav12", "nginx", "mariadb-server"]
            .map(String::from)
            .to_vec();

        // one PHP version
        uninstall(&h, &paths, Removable::Php { version: PhpVersion::Php83 }).unwrap();
        assert_eq!(purged(&h), vec!["AptGet purge -y -q lsphp83 lsphp83-common lsphp83-mysql"]);
        assert!(uninstall(&h, &paths, Removable::Php { version: PhpVersion::Php83 }).unwrap_err().contains("not installed"));

        // Python: venv and pip only, never python3
        h.calls.lock().unwrap().clear();
        uninstall(&h, &paths, Removable::PythonTools).unwrap();
        let p = purged(&h);
        assert_eq!(p, vec!["AptGet purge -y -q python3-pip python3-venv python3.12-venv"], "{p:?}");
        assert!(h.packages.lock().unwrap().contains(&"python3".to_string()));

        // OpenLiteSpeed takes every PHP version and its repository with it
        let lists = paths.etc.join("apt/sources.list.d");
        fs::create_dir_all(&lists).unwrap();
        fs::write(lists.join("lst_debian_repo.list"), "deb x").unwrap();
        fs::write(lists.join("ubuntu.list"), "deb y").unwrap();
        h.calls.lock().unwrap().clear();
        uninstall(&h, &paths, Removable::OpenLiteSpeed).unwrap();
        assert_eq!(purged(&h), vec!["AptGet purge -y -q lsphp82 lsphp82-common openlitespeed"]);
        assert!(!paths.ols_root.exists());
        assert!(!lists.join("lst_debian_repo.list").exists() && lists.join("ubuntu.list").exists());

        // Redis and Fail2ban
        uninstall(&h, &paths, Removable::Redis).unwrap();
        uninstall(&h, &paths, Removable::Fail2ban).unwrap();
        fs::create_dir_all(&paths.clamav_db).unwrap();
        h.calls.lock().unwrap().clear();
        uninstall(&h, &paths, Removable::Clamav).unwrap();
        assert_eq!(purged(&h), vec!["AptGet purge -y -q clamav clamav-base clamav-daemon clamav-freshclam clamdscan libclamav12"]);
        assert!(!paths.clamav_db.exists());
        assert!(uninstall(&h, &paths, Removable::Clamav).unwrap_err().contains("not installed"));
        let left = h.packages.lock().unwrap().clone();
        assert_eq!(left, vec!["python3", "python3.12", "nginx", "mariadb-server"]);

        // Node.js: only that version's folder
        for v in ["node-22", "node-20"] {
            fs::create_dir_all(paths.runtimes.join(v).join("bin")).unwrap();
            fs::write(paths.runtimes.join(v).join("bin/node"), "").unwrap();
        }
        uninstall(&h, &paths, Removable::Node { version: nanopanel_core::app::NodeVersion::V22 }).unwrap();
        assert!(!paths.runtimes.join("node-22").exists() && paths.runtimes.join("node-20").exists());
        assert!(uninstall(&h, &paths, Removable::Node { version: nanopanel_core::app::NodeVersion::V18 }).is_err());
    }

    #[test]
    fn postgresql_is_not_removed_without_a_backup() {
        let d = tempfile::tempdir().unwrap();
        let paths = temp_paths(d.path(), false);
        let h = FakeHost::with_paths(false, &paths);
        *h.packages.lock().unwrap() = vec!["postgresql-16".into(), "postgresql-common".into()];
        *h.pg_dumpall_fails.lock().unwrap() = true;
        assert!(uninstall(&h, &paths, Removable::Postgresql).is_err());
        assert!(purged(&h).is_empty(), "nothing removed without a backup");
        assert_eq!(h.packages.lock().unwrap().len(), 2);
    }

    const STOCK: &str = "serverName                lsws\nuser                      nobody\n\naccessControl  {\n  allow                   ALL\n}\n\nlistener Default{\n  address                 *:8088\n  secure                  0\n}\n\nvirtualhost Example{\n  vhRoot                  Example/\n}\n\nlistener np_local {\n  address 127.0.0.1:8088\n}\n";

    #[test]
    fn ols_lockdown() {
        let s = lockdown_ols_conf(STOCK);
        assert!(!s.contains("*:8088") && !s.contains("Example"), "{s}");
        assert!(s.contains("listener np_local"));
        assert!(s.contains("allow                   ALL, 127.0.0.1T"));
        assert!(s.find("useIpInProxyHeader        2").unwrap() < s.find("serverName").unwrap());
        // running it twice changes nothing
        assert_eq!(lockdown_ols_conf(&s), s);
        let split = "virtualhost Example\n{\n  vhRoot                  Example/\n}\nlistener Default\n{\n  address                 *:8088\n}\nserverName                lsws\n";
        let split = lockdown_ols_conf(split);
        assert!(!split.contains("Example") && !split.contains("*:8088"), "{split}");
        assert!(split.contains("serverName"));
        let a = lockdown_admin_conf("listener adminListener{\n  address                 *:7080\n  secure 1\n}\n");
        assert!(a.contains("127.0.0.1:7080") && !a.contains("*:7080"));
    }
}
