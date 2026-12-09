//! One-click install of server software from the Services page:
//! OpenLiteSpeed, PHP versions, Python, Node.js. Same steps as
//! `scripts/install.sh --with-ols`, so a server set up either way ends the same.

use std::fs;

use nanopanel_core::protocol::Component;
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
    let admin = paths.ols_root.join("admin/conf/admin_config.conf");
    if let Ok(text) = fs::read_to_string(&admin) {
        sites::write_atomic(&admin, &lockdown_admin_conf(&text), 0o640)?;
    }
    let _ = host.run(Prog::Systemctl, &["enable", "lsws"]);
    let o = host.run(Prog::Lswsctrl, &["restart"]).map_err(|e| format!("lswsctrl: {e}"))?;
    if !o.ok {
        return Err(format!("OpenLiteSpeed did not start: {}", o.stderr.trim()));
    }
    Ok("OpenLiteSpeed is installed, listens on 127.0.0.1 only and sits behind Nginx. Install a PHP version next.".into())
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
    let _ = host.run(Prog::Lswsctrl, &["restart"]);
    let _ = paths;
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

#[cfg(test)]
mod tests {
    use super::*;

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
