//! Panel self-update. The panel downloads a release and checks its SHA-256;
//! the agent checks it again, accepts only an archive holding exactly the
//! two binaries and VERSION, keeps the current binaries, swaps the new ones
//! in (rename, so a running binary is never half written), and restarts
//! both services a few seconds later.
//!
//! The new agent waits for the new panel to report in (`UpdateHealthy`).
//! If it does not within the health window, the previous binaries go back.

use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use nanopanel_core::update::{self as up, Pending, UpdateResult, UpdateState};
use sha2::{Digest, Sha256};

use crate::host::{Host, Prog};
use crate::sites::{Paths, R};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn pending_file(paths: &Paths) -> PathBuf {
    paths.update_dir.join("pending.json")
}
fn last_file(paths: &Paths) -> PathBuf {
    paths.update_dir.join("last.json")
}
fn previous_dir(paths: &Paths) -> PathBuf {
    paths.update_dir.join("previous")
}

fn read_json<T: serde::de::DeserializeOwned>(p: &Path) -> Option<T> {
    serde_json::from_str(&fs::read_to_string(p).ok()?).ok()
}

fn write_json<T: serde::Serialize>(p: &Path, v: &T) -> R<()> {
    crate::system::write_conf(p, &serde_json::to_string_pretty(v).map_err(|e| e.to_string())?, 0o600)
}

fn set_last(paths: &Paths, from: &str, to: &str, ok: bool, message: &str) {
    let _ = write_json(&last_file(paths), &UpdateResult { from: from.into(), to: to.into(), ok, message: message.into(), at: now() });
}

fn previous_version(paths: &Paths) -> Option<String> {
    let v = fs::read_to_string(previous_dir(paths).join("VERSION")).ok()?;
    let v = v.trim().to_string();
    let complete = up::BINARIES.iter().all(|b| previous_dir(paths).join(b).is_file());
    (up::parse_version(&v).is_some() && complete).then_some(v)
}

pub fn status(paths: &Paths) -> UpdateState {
    UpdateState { agent_version: VERSION.into(), pending: read_json(&pending_file(paths)), last: read_json(&last_file(paths)), previous: previous_version(paths) }
}

fn sha256_file(f: &mut fs::File) -> R<String> {
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("read release: {e}"))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// `tar --list --verbose` lines: only the three files (and `./`) allowed.
pub fn check_listing(listing: &str) -> R<()> {
    let mut seen = Vec::new();
    for l in listing.lines().filter(|l| !l.trim().is_empty()) {
        let kind = l.chars().next().unwrap_or('?');
        let name = l.split_whitespace().last().unwrap_or("");
        let name = name.strip_prefix("./").unwrap_or(name);
        if name.is_empty() && kind == 'd' {
            continue;
        }
        if kind != '-' || !up::FILES.contains(&name) || seen.contains(&name.to_string()) {
            return Err(format!("the release holds an unexpected entry: {}", l.trim()));
        }
        seen.push(name.to_string());
    }
    if seen.len() != up::FILES.len() {
        return Err(format!("the release must hold {}", up::FILES.join(", ")));
    }
    Ok(())
}

fn is_elf(p: &Path) -> bool {
    let mut b = [0u8; 4];
    fs::File::open(p).and_then(|mut f| f.read_exact(&mut b)).is_ok() && b == *b"\x7fELF"
}

/// Copy `src` to `<bin_dir>/<name>` through a temporary name and a rename.
fn install(host: &dyn Host, src: &Path, bin_dir: &Path, name: &str) -> R<()> {
    fs::create_dir_all(bin_dir).map_err(|e| format!("bin folder: {e}"))?;
    let tmp = bin_dir.join(format!(".{name}.np-new"));
    let _ = fs::remove_file(&tmp);
    fs::copy(src, &tmp).map_err(|e| format!("copy {name}: {e}"))?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755)).map_err(|e| format!("chmod {name}: {e}"))?;
    let _ = host.chown(&tmp, 0, 0);
    fs::rename(&tmp, bin_dir.join(name)).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("install {name}: {e}")
    })
}

fn schedule_restart(host: &dyn Host) -> R<()> {
    let unit = format!("--unit=nanopanel-restart-{}", now());
    crate::system::run_ok(
        host,
        Prog::SystemdRun,
        &["--on-active=3", &unit, "--collect", "/usr/bin/systemctl", "restart", "nanopanel-agent.service", "nanopanel.service"],
        "schedule restart",
    )
    .map(|_| ())
}

// ---------------- service file repair ----------------

/// Settings that older `nanopanel-agent.service` files carry and that stop the
/// agent from doing its job on a real server:
/// - `RestrictSUIDSGID=yes` makes systemd refuse `chmod` with the setgid bit,
///   which PHP project folders (2750) need ("chmod: Operation not permitted");
/// - `ProtectKernelTunables=yes` makes /proc/sys read-only, so the swap
///   setting (`sysctl -w vm.swappiness`) fails.
///
/// Project and cron services keep their own `RestrictSUIDSGID=yes`; this only
/// concerns the root agent.
const OLD_UNIT_LINES: [&str; 2] = ["RestrictSUIDSGID=yes", "ProtectKernelTunables=yes"];
const UNIT_FILE: &str = "nanopanel-agent.service";
const UNIT_DROPIN_DIR: &str = "nanopanel-agent.service.d";
const UNIT_DROPIN: &str = "10-nanopanel.conf";
const UNIT_DROPIN_TEXT: &str = "# Managed by NanoPanel: the agent must set the setgid bit on project folders and write kernel settings.\n[Service]\nRestrictSUIDSGID=no\nProtectKernelTunables=no\n";

/// Does this service file still carry a setting the agent cannot work with?
pub fn unit_needs_repair(text: &str) -> bool {
    text.lines().any(|l| OLD_UNIT_LINES.contains(&l.trim()))
}

/// Write a systemd drop-in that switches those two settings off, when the
/// installed service file has them. Updates replace only the programs, not
/// the service file, so servers installed with v0.1.x get repaired here the
/// first time the new agent starts. Returns true when something changed
/// (the agent then restarts itself, once: the drop-in is there afterwards).
pub fn repair_unit(host: &dyn Host, paths: &Paths) -> R<bool> {
    let unit = paths.systemd_dir.join(UNIT_FILE);
    let Ok(text) = fs::read_to_string(&unit) else { return Ok(false) };
    let dir = paths.systemd_dir.join(UNIT_DROPIN_DIR);
    let dropin = dir.join(UNIT_DROPIN);
    if !unit_needs_repair(&text) || fs::read_to_string(&dropin).map(|t| t == UNIT_DROPIN_TEXT).unwrap_or(false) {
        return Ok(false);
    }
    if fs::symlink_metadata(&dir).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
        return Err(format!("{} is a symlink", dir.display()));
    }
    fs::create_dir_all(&dir).map_err(|e| format!("service folder: {e}"))?;
    crate::sites::write_atomic(&dropin, UNIT_DROPIN_TEXT, 0o644)?;
    crate::system::run_ok(host, Prog::Systemctl, &["daemon-reload"], "systemctl daemon-reload")?;
    let unit_name = format!("--unit=nanopanel-agent-repair-{}", now());
    crate::system::run_ok(host, Prog::SystemdRun, &["--on-active=2", &unit_name, "--collect", "/usr/bin/systemctl", "restart", UNIT_FILE], "schedule agent restart")?;
    Ok(true)
}

pub fn apply(host: &dyn Host, paths: &Paths, upload: &str, sha256: &str, version: &str) -> R<String> {
    if upload.len() != 64 || !upload.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)) {
        return Err("invalid upload id".into());
    }
    up::check_sha256(sha256).map_err(|e| e.to_string())?;
    up::parse_version(version).ok_or("invalid version")?;
    if !up::is_newer(version, VERSION) {
        return Err(format!("{version} is not newer than the installed {VERSION}"));
    }
    if let Some(p) = read_json::<Pending>(&pending_file(paths)) {
        if now() - p.at < up::HEALTH_WINDOW_SECS as i64 + 60 {
            return Err(format!("an update to {} is still being checked; try again in a few minutes", p.to));
        }
    }
    let (mut f, path) = crate::files::open_upload(paths, &format!("{upload}.update"))?;
    let r = (|| -> R<String> {
        if f.metadata().map(|m| m.len()).unwrap_or(0) > up::MAX_BYTES {
            return Err("the release is too large".into());
        }
        if sha256_file(&mut f)? != sha256 {
            return Err("checksum mismatch: the download is damaged or was changed. Nothing was installed.".into());
        }
        fs::create_dir_all(&paths.update_dir).map_err(|e| format!("update folder: {e}"))?;
        let _ = fs::set_permissions(&paths.update_dir, fs::Permissions::from_mode(0o700));
        let a = path.to_string_lossy().into_owned();
        let listing = crate::system::run_ok(host, Prog::Tar, &["--list", "--verbose", "--gzip", "--file", &a], "read release")?;
        check_listing(&listing)?;
        let new = paths.update_dir.join("new");
        let _ = fs::remove_dir_all(&new);
        fs::create_dir(&new).map_err(|e| format!("update folder: {e}"))?;
        let n = new.to_string_lossy().into_owned();
        crate::system::run_ok(host, Prog::Tar, &["--extract", "--gzip", "--file", &a, "--directory", &n, "--no-same-owner"], "unpack release")?;
        let got = fs::read_to_string(new.join("VERSION")).unwrap_or_default();
        if got.trim() != version {
            return Err(format!("the release says it is {}, not {version}", got.trim()));
        }
        for b in up::BINARIES {
            let p = new.join(b);
            let m = fs::symlink_metadata(&p).map_err(|_| format!("{b} is missing"))?;
            if !m.is_file() || !is_elf(&p) {
                return Err(format!("{b} in the release is not a Linux program"));
            }
        }
        // keep what runs now, for rolling back
        let prev = previous_dir(paths);
        let have_current = up::BINARIES.iter().all(|b| paths.bin_dir.join(b).is_file());
        if have_current {
            let tmp_prev = paths.update_dir.join("previous.new");
            let _ = fs::remove_dir_all(&tmp_prev);
            fs::create_dir(&tmp_prev).map_err(|e| format!("update folder: {e}"))?;
            for b in up::BINARIES {
                fs::copy(paths.bin_dir.join(b), tmp_prev.join(b)).map_err(|e| format!("keep {b}: {e}"))?;
            }
            fs::write(tmp_prev.join("VERSION"), format!("{VERSION}\n")).map_err(|e| format!("keep version: {e}"))?;
            let _ = fs::remove_dir_all(&prev);
            fs::rename(&tmp_prev, &prev).map_err(|e| format!("keep previous: {e}"))?;
        }
        for b in up::BINARIES {
            install(host, &new.join(b), &paths.bin_dir, b)?;
        }
        let _ = fs::remove_dir_all(&new);
        write_json(&pending_file(paths), &Pending { from: VERSION.into(), to: version.into(), at: now() })?;
        schedule_restart(host)?;
        Ok(format!(
            "Installed {version}. The panel restarts in a few seconds.{}",
            if have_current { format!(" If it does not come back within {} seconds, {VERSION} is put back.", up::HEALTH_WINDOW_SECS) } else { String::new() }
        ))
    })();
    let _ = fs::remove_file(&path);
    if let Err(e) = &r {
        set_last(paths, VERSION, version, false, e);
    }
    r
}

pub fn healthy(paths: &Paths, version: &str) -> R<String> {
    match read_json::<Pending>(&pending_file(paths)) {
        Some(p) if p.to == version => {
            let _ = fs::remove_file(pending_file(paths));
            set_last(paths, &p.from, &p.to, true, &format!("Updated from {} to {}.", p.from, p.to));
            Ok(format!("Update to {version} confirmed."))
        }
        _ => Ok("No update was waiting.".into()),
    }
}

/// Put the kept binaries back and restart. `reason` None: asked for by the admin.
pub fn rollback(host: &dyn Host, paths: &Paths, reason: Option<&str>) -> R<String> {
    let prev = previous_version(paths).ok_or("there is no previous version to go back to")?;
    for b in up::BINARIES {
        install(host, &previous_dir(paths).join(b), &paths.bin_dir, b)?;
    }
    let from = read_json::<Pending>(&pending_file(paths)).map(|p| p.to).unwrap_or_else(|| VERSION.to_string());
    let _ = fs::remove_file(pending_file(paths));
    let msg = match reason {
        Some(r) => format!("Went back to {prev}: {r}"),
        None => format!("Went back to {prev} as asked."),
    };
    set_last(paths, &from, &prev, reason.is_none(), &msg);
    schedule_restart(host)?;
    Ok(format!("{msg} The panel restarts in a few seconds."))
}

/// At agent start: if an update to this version is waiting, give the panel
/// `window` to report in, else roll back.
pub fn on_start(host: Arc<dyn Host>, paths: Paths, window: Duration) {
    let Some(p) = read_json::<Pending>(&pending_file(&paths)) else { return };
    if p.to != VERSION {
        // this is not the version that was installed: it did not take
        let _ = fs::remove_file(pending_file(&paths));
        set_last(&paths, &p.from, &p.to, false, &format!("{} was installed, but {VERSION} is running.", p.to));
        return;
    }
    tokio::spawn(async move {
        tokio::time::sleep(window).await;
        let still = read_json::<Pending>(&pending_file(&paths)).is_some_and(|q| q == p);
        if still {
            let reason = format!("the panel did not start on {} within {} seconds", p.to, window.as_secs());
            tracing::error!("{reason}; rolling back");
            let _ = tokio::task::spawn_blocking(move || rollback(host.as_ref(), &paths, Some(&reason))).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_rules() {
        let ok = "drwxr-xr-x a/a 0 2026-01-01 00:00 ./\n-rwxr-xr-x a/a 9 2026-01-01 00:00 ./nanopanel\n-rwxr-xr-x a/a 9 2026-01-01 00:00 ./nanopanel-agent\n-rw-r--r-- a/a 6 2026-01-01 00:00 ./VERSION\n";
        assert!(check_listing(ok).is_ok());
        assert!(check_listing(&ok.replace("./VERSION", "../VERSION")).is_err());
        assert!(check_listing(&format!("{ok}-rw-r--r-- a/a 6 2026-01-01 00:00 extra\n")).is_err());
        assert!(check_listing(&ok.replace("-rwxr-xr-x a/a 9 2026-01-01 00:00 ./nanopanel\n", "lrwxrwxrwx a/a 0 2026-01-01 00:00 ./nanopanel -> /etc/shadow\n")).is_err());
        assert!(check_listing("-rw-r--r-- a/a 6 2026-01-01 00:00 VERSION\n").is_err());
    }
}
