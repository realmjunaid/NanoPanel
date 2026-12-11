//! Debian/Ubuntu package handling (apt): the one place that knows about
//! apt's folders, so another distro can be added later.
//!
//! The agent runs with UMask=0077. Repository keys and lists written under
//! that mask are unreadable for apt's `_apt` user, and then every later
//! `apt-get update` fails. Package commands therefore run with umask 022
//! (see host.rs), and `update` repairs such files before it runs.

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::host::{Host, Prog};
use crate::sites::{Paths, R};

/// Folders holding apt sources and public repository keys.
fn source_dirs(paths: &Paths) -> [PathBuf; 3] {
    [paths.etc.join("apt/sources.list.d"), paths.etc.join("apt/trusted.gpg.d"), paths.etc.join("apt/keyrings")]
}

fn is_source_file(p: &Path) -> bool {
    matches!(p.extension().and_then(|e| e.to_str()), Some("list" | "sources" | "gpg" | "asc"))
}

/// Make root-owned apt sources and keys world-readable (they hold no
/// secrets). Symlinks and files owned by others are left alone. Returns the
/// files changed.
pub fn repair_sources(paths: &Paths) -> Vec<PathBuf> {
    let mut fixed = Vec::new();
    for dir in source_dirs(paths) {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(m) = fs::symlink_metadata(&p) else { continue };
            if !m.file_type().is_file() || !is_source_file(&p) || m.uid() != 0 {
                continue;
            }
            let mode = m.mode() & 0o7777;
            if mode & 0o044 != 0o044 {
                let new = (mode | 0o644) & 0o755;
                if fs::set_permissions(&p, fs::Permissions::from_mode(new)).is_ok() {
                    fixed.push(p);
                }
            }
        }
    }
    fixed
}

/// The names of all apt source and key files now present.
pub fn snapshot(paths: &Paths) -> BTreeSet<PathBuf> {
    let mut s = BTreeSet::new();
    for dir in source_dirs(paths) {
        if let Ok(rd) = fs::read_dir(&dir) {
            s.extend(rd.flatten().map(|e| e.path()).filter(|p| is_source_file(p)));
        }
    }
    s
}

/// Remove the source and key files that appeared since `before`, so a
/// repository that does not work cannot break later installs.
pub fn remove_added(paths: &Paths, before: &BTreeSet<PathBuf>) -> Vec<PathBuf> {
    let added: Vec<PathBuf> = snapshot(paths).difference(before).cloned().collect();
    for p in &added {
        let _ = fs::remove_file(p);
    }
    added
}

/// The most useful line of apt's error output: the first `E:` line, then the
/// first `W:` line, then whatever came first.
pub fn apt_error(stderr: &str, stdout: &str) -> String {
    let text = if stderr.trim().is_empty() { stdout } else { stderr };
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let pick = lines
        .iter()
        .find(|l| l.starts_with("E:"))
        .or_else(|| lines.iter().find(|l| l.starts_with("W:")))
        .or(lines.first())
        .copied()
        .unwrap_or("");
    pick.chars().take(400).collect()
}

/// `apt-get update`, after repairing unreadable sources.
pub fn update(host: &dyn Host, paths: &Paths) -> R<()> {
    repair_sources(paths);
    let o = host.run(Prog::AptGet, &["update", "-q"]).map_err(|e| format!("apt-get: {e}"))?;
    if !o.ok {
        return Err(format!("apt-get update failed: {}", apt_error(&o.stderr, &o.stdout)));
    }
    Ok(())
}

/// `apt-get install -y` of the given packages; `what` names them in errors.
pub fn install(host: &dyn Host, pkgs: &[&str], what: &str) -> R<()> {
    let mut args = vec!["install", "-y", "-q"];
    args.extend_from_slice(pkgs);
    let o = host.run(Prog::AptGet, &args).map_err(|e| format!("apt-get: {e}"))?;
    if !o.ok {
        return Err(format!("installing {what} failed: {}", apt_error(&o.stderr, &o.stdout)));
    }
    Ok(())
}

/// Installed packages whose name matches a dpkg glob such as `lsphp83*`.
pub fn installed(host: &dyn Host, pattern: &str) -> Vec<String> {
    let Ok(o) = host.run(Prog::DpkgQuery, &["-W", "-f=${Package} ${db:Status-Status}
", pattern]) else { return vec![] };
    o.stdout
        .lines()
        .filter_map(|l| l.split_once(' '))
        .filter(|(_, st)| st.trim() == "installed")
        .map(|(name, _)| name.to_string())
        .collect()
}

/// `apt-get purge -y` of exact package names, then autoremove of what they
/// pulled in. `what` names them in errors.
pub fn purge(host: &dyn Host, pkgs: &[String], what: &str) -> R<()> {
    if pkgs.is_empty() {
        return Ok(());
    }
    let mut args = vec!["purge", "-y", "-q"];
    args.extend(pkgs.iter().map(String::as_str));
    let o = host.run(Prog::AptGet, &args).map_err(|e| format!("apt-get: {e}"))?;
    if !o.ok {
        return Err(format!("removing {what} failed: {}", apt_error(&o.stderr, &o.stdout)));
    }
    let _ = host.run(Prog::AptGet, &["autoremove", "--purge", "-y", "-q"]);
    Ok(())
}

/// Remove apt source and key files whose name contains `needle` (a
/// repository added for software that is removed now).
pub fn remove_sources_named(paths: &Paths, needle: &str) -> Vec<PathBuf> {
    let mut gone = Vec::new();
    for p in snapshot(paths) {
        if p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.contains(needle)) && fs::remove_file(&p).is_ok() {
            gone.push(p);
        }
    }
    gone
}

// ---- Ubuntu specifics of the container runtime ------------------------

/// Packages for rootless Podman on Ubuntu 24.04. netavark needs iptables
/// inside each project's network namespace; uidmap gives newuidmap;
/// dbus-user-session gives each project user its own bus.
pub const PODMAN_PACKAGES: &[&str] = &[
    "podman", "crun", "netavark", "aardvark-dns", "passt", "slirp4netns", "uidmap", "iptables", "nftables", "dbus-user-session", "catatonit",
];

/// Root Podman's API socket would let anyone who reaches it run root
/// containers. The panel never uses it: it stays off.
pub const ROOT_PODMAN_UNITS: &[&str] = &["podman.socket", "podman.service", "podman-restart.service", "podman-auto-update.timer"];

/// Ubuntu 24.04 blocks unprivileged user namespaces unless an AppArmor
/// profile allows them for the program (sysctl
/// kernel.apparmor_restrict_unprivileged_userns=1). The protection stays on:
/// this profile allows user namespaces for the podman binary only.
pub const APPARMOR_PROFILE_NAME: &str = "nanopanel-podman";
pub const APPARMOR_PROFILE: &str = "# Managed by NanoPanel: lets rootless Podman create user namespaces\n# while kernel.apparmor_restrict_unprivileged_userns stays on.\nabi <abi/4.0>,\ninclude <tunables/global>\n\nprofile nanopanel-podman /usr/bin/podman flags=(unconfined) {\n  userns,\n\n  include if exists <local/nanopanel-podman>\n}\n";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_error_line() {
        let e = "W: http://x/Release.gpg: The key(s) ... not readable by user '_apt'\nE: The repository 'x noble Release' is not signed.\n";
        assert!(apt_error(e, "").starts_with("E: The repository"));
        assert!(apt_error("", "W: only a warning\n").starts_with("W: only"));
        assert_eq!(apt_error("plain\n", ""), "plain");
    }

    #[test]
    fn repairs_unreadable_keys_and_rolls_back_new_repos() {
        let dir = tempfile::tempdir().unwrap();
        let paths = crate::testing::temp_paths(dir.path(), false);
        let keys = paths.etc.join("apt/trusted.gpg.d");
        let lists = paths.etc.join("apt/sources.list.d");
        fs::create_dir_all(&keys).unwrap();
        fs::create_dir_all(&lists).unwrap();
        fs::write(lists.join("ubuntu.list"), "deb x").unwrap();
        fs::set_permissions(lists.join("ubuntu.list"), fs::Permissions::from_mode(0o644)).unwrap();
        let before = snapshot(&paths);

        // what LiteSpeed's script leaves behind under the agent's UMask=0077
        let key = keys.join("lst_debian_repo.gpg");
        fs::write(&key, "key").unwrap();
        fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(lists.join("lst_debian_repo.list"), "deb y").unwrap();
        fs::set_permissions(lists.join("lst_debian_repo.list"), fs::Permissions::from_mode(0o644)).unwrap();
        let other = keys.join("notes.txt");
        fs::write(&other, "x").unwrap();
        fs::set_permissions(&other, fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink("/etc/shadow", keys.join("evil.gpg")).unwrap();

        let me = unsafe { libc::geteuid() };
        let fixed = repair_sources(&paths);
        if me == 0 {
            assert_eq!(fixed, vec![key.clone()]);
            assert_eq!(fs::metadata(&key).unwrap().mode() & 0o777, 0o644);
        }
        // only apt files: other files and symlinks are left alone
        assert_eq!(fs::metadata(&other).unwrap().mode() & 0o777, 0o600);
        assert!(fs::symlink_metadata(keys.join("evil.gpg")).unwrap().file_type().is_symlink());

        let mut removed = remove_added(&paths, &before);
        removed.sort();
        assert_eq!(removed, vec![lists.join("lst_debian_repo.list"), keys.join("evil.gpg"), key.clone()].into_iter().collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>());
        assert!(lists.join("ubuntu.list").exists() && !key.exists());
    }
}
