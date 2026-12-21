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

// ---- PostgreSQL apt repository: newer client tools only ----------------

/// File name (without extension) of the source and pin files the panel writes.
pub const PGDG_NAME: &str = "nanopanel-pgdg";
/// The repository's signing key, shipped by Ubuntu's postgresql-common.
pub const PGDG_KEY: &str = "/usr/share/postgresql-common/pgdg/apt.postgresql.org.asc";

/// The source list and the pin file.
pub fn pgdg_files(paths: &Paths) -> (PathBuf, PathBuf) {
    (paths.etc.join(format!("apt/sources.list.d/{PGDG_NAME}.sources")), paths.etc.join(format!("apt/preferences.d/{PGDG_NAME}.pref")))
}

/// The OS release's codename (`noble`), from os-release.
pub fn codename(paths: &Paths) -> R<String> {
    let text = fs::read_to_string(paths.etc.join("os-release")).map_err(|e| format!("os-release: {e}"))?;
    let c = text
        .lines()
        .find_map(|l| l.strip_prefix("VERSION_CODENAME="))
        .map(|v| v.trim().trim_matches('"').to_string())
        .unwrap_or_default();
    if c.is_empty() || c.len() > 20 || !c.bytes().all(|b| b.is_ascii_lowercase()) {
        return Err("could not tell this system's release codename".into());
    }
    Ok(c)
}

pub fn pgdg_source(codename: &str) -> String {
    format!("# Managed by NanoPanel: newer PostgreSQL client tools (see {PGDG_NAME}.pref)\nTypes: deb\nURIs: https://apt.postgresql.org/pub/repos/apt\nSuites: {codename}-pgdg\nComponents: main\nSigned-By: {PGDG_KEY}\n")
}

/// The PostgreSQL major version the release itself ships (`postgresql`).
pub fn distro_pg_major(codename: &str) -> Option<u32> {
    match codename {
        "jammy" => Some(14),
        "bookworm" => Some(15),
        "noble" => Some(16),
        "trixie" => Some(17),
        _ => None,
    }
}

/// Newer major versions the panel installs from the PostgreSQL repository.
pub const PGDG_MAJORS: &[u32] = &[17, 18];

/// The versions offered on the Services page: the release's own, then the
/// newer ones from the PostgreSQL repository. Empty on an unknown release
/// (then only the release's `postgresql` package is installed).
pub fn pg_versions(paths: &Paths) -> Vec<u32> {
    let Some(own) = codename(paths).ok().and_then(|c| distro_pg_major(&c)) else { return vec![] };
    let mut v = vec![own];
    v.extend(PGDG_MAJORS.iter().copied().filter(|m| *m > own));
    v
}

/// Every package of the repository is blocked except the named major
/// versions and what they need, so nothing else (not the `postgresql`
/// package, not the release's own version) comes from it.
pub fn pgdg_pin(majors: &[u32]) -> String {
    let mut pkgs: Vec<String> = Vec::new();
    for m in majors {
        pkgs.push(format!("postgresql-{m}"));
        pkgs.push(format!("postgresql-client-{m}"));
    }
    pkgs.extend(["libpq5", "postgresql-client-common", "postgresql-common", "postgresql-common-dev"].map(String::from));
    format!(
        "# Managed by NanoPanel: from the PostgreSQL repository only these packages.\n# Every other PostgreSQL package stays the one of this release.\nPackage: *\nPin: origin apt.postgresql.org\nPin-Priority: -1\n\nPackage: {}\nPin: origin apt.postgresql.org\nPin-Priority: 500\n",
        pkgs.join(" ")
    )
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
