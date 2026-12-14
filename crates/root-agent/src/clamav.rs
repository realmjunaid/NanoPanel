//! ClamAV antivirus from the Services page: install (apt), on/off for
//! clamd and freshclam together, status, and scanning one project folder.

use std::fs;
use std::io::Read;

use nanopanel_core::clamav::{self as cv, ClamavStatus, ScanResult};
use nanopanel_core::site::site_name;

use crate::host::{Host, Prog};
use crate::pkg;
use crate::sites::{Paths, R};
use crate::system::run_ok;

/// clamd is socket-activated on Debian/Ubuntu: the socket must go off with
/// it, or the next connection starts it again.
const SOCKET_UNIT: &str = "clamav-daemon.socket";

pub fn installed(host: &dyn Host) -> bool {
    !pkg::installed(host, "clamav-daemon").is_empty()
}

fn unit(host: &dyn Host, unit: &str) -> (bool, Option<u64>) {
    match host.run(Prog::Systemctl, &["show", "-p", "ActiveState,MemoryCurrent", unit]) {
        Ok(o) if o.ok => cv::parse_show(&o.stdout),
        _ => (false, None),
    }
}

/// Newest signature file (highest version) in the database folder.
fn db_info(paths: &Paths) -> Option<(String, u32)> {
    let mut best: Option<(String, u32)> = None;
    for name in ["daily.cld", "daily.cvd", "main.cld", "main.cvd"] {
        let p = paths.clamav_db.join(name);
        if fs::symlink_metadata(&p).map(|m| !m.is_file()).unwrap_or(true) {
            continue;
        }
        let mut head = [0u8; 512];
        let Ok(mut f) = fs::File::open(&p) else { continue };
        let n = f.read(&mut head).unwrap_or(0);
        if let Some(h) = cv::parse_db_header(&head[..n]) {
            if best.as_ref().is_none_or(|b| h.1 > b.1) {
                best = Some(h);
            }
        }
    }
    best
}

fn mem_available(paths: &Paths) -> Option<u64> {
    cv::mem_available_mb(&fs::read_to_string(&paths.meminfo).ok()?)
}

pub fn status(host: &dyn Host, paths: &Paths) -> ClamavStatus {
    let mut s = ClamavStatus { need_mb: cv::NEED_MB, mem_available_mb: mem_available(paths), ..Default::default() };
    if !installed(host) {
        return s;
    }
    s.installed = true;
    (s.running, s.memory_bytes) = unit(host, cv::DAEMON_UNIT);
    if !s.running {
        s.memory_bytes = None;
    }
    s.freshclam_running = unit(host, cv::FRESHCLAM_UNIT).0;
    if let Some((d, v)) = db_info(paths) {
        s.db_date = Some(d);
        s.db_version = Some(v);
    }
    s
}

/// Refuse to start clamd when it would push sites out of memory.
fn check_memory(paths: &Paths) -> R<()> {
    match mem_available(paths) {
        Some(m) if m < cv::NEED_MB => Err(format!(
            "Not enough free memory to turn ClamAV on: it needs about {} MB and only {m} MB is free. Add swap on the Server page or stop something else first.",
            cv::NEED_MB
        )),
        _ => Ok(()),
    }
}

/// `ConcurrentDatabaseReload no` in clamd.conf (see `tune_clamd_conf`).
fn tune(paths: &Paths) -> R<()> {
    let f = paths.etc.join("clamav/clamd.conf");
    let Ok(text) = fs::read_to_string(&f) else { return Ok(()) };
    let new = cv::tune_clamd_conf(&text);
    if new != text {
        crate::sites::write_atomic(&f, &new, 0o644)?;
    }
    Ok(())
}

/// clamd does not start without signatures: fetch them once in the foreground.
fn ensure_db(host: &dyn Host, paths: &Paths) -> R<()> {
    if db_info(paths).is_some() {
        return Ok(());
    }
    // the freshclam service holds a lock while it runs
    let _ = host.run(Prog::Systemctl, &["stop", cv::FRESHCLAM_UNIT]);
    run_ok(host, Prog::Freshclam, &["--quiet", "--stdout"], "downloading the virus signatures (freshclam)")?;
    if db_info(paths).is_none() {
        return Err("freshclam finished but no virus signatures were saved. Try again in a few minutes.".into());
    }
    Ok(())
}

fn turn_on(host: &dyn Host, paths: &Paths) -> R<()> {
    tune(paths)?;
    ensure_db(host, paths)?;
    run_ok(host, Prog::Systemctl, &["enable", "--now", cv::FRESHCLAM_UNIT], "starting freshclam")?;
    let _ = host.run(Prog::Systemctl, &["enable", SOCKET_UNIT]);
    run_ok(host, Prog::Systemctl, &["enable", "--now", cv::DAEMON_UNIT], "starting clamd")?;
    Ok(())
}

fn turn_off(host: &dyn Host) -> R<()> {
    let _ = host.run(Prog::Systemctl, &["disable", "--now", SOCKET_UNIT]);
    run_ok(host, Prog::Systemctl, &["disable", "--now", cv::DAEMON_UNIT], "stopping clamd")?;
    run_ok(host, Prog::Systemctl, &["disable", "--now", cv::FRESHCLAM_UNIT], "stopping freshclam")?;
    Ok(())
}

/// Install the packages and the signatures. clamd is turned on only when
/// there is enough free memory; otherwise everything is left off.
pub fn setup(host: &dyn Host, paths: &Paths) -> R<String> {
    if !installed(host) {
        pkg::update(host, paths)?;
        pkg::install(host, &cv::PACKAGES, "ClamAV")?;
    }
    if let Err(e) = check_memory(paths) {
        turn_off(host)?;
        return Ok(format!("ClamAV is installed but left off. {e}"));
    }
    turn_on(host, paths)?;
    Ok("ClamAV is installed and running. clamd takes about a minute to load the signatures.".into())
}

pub fn power(host: &dyn Host, paths: &Paths, on: bool) -> R<String> {
    if !installed(host) {
        return Err("ClamAV is not installed.".into());
    }
    if on {
        if !unit(host, cv::DAEMON_UNIT).0 {
            check_memory(paths)?;
        }
        turn_on(host, paths)?;
        Ok("ClamAV is on. clamd takes about a minute to load the signatures.".into())
    } else {
        turn_off(host)?;
        Ok("ClamAV is off (scanner and signature updates). Its memory is free again.".into())
    }
}

/// Scan a project's home folder. clamdscan opens the files itself and
/// passes them to clamd (`--fdpass`), so clamd needs no access to them.
/// It runs through systemd-run, outside the agent's own mount namespace
/// (PrivateTmp): clamd's AppArmor profile refuses files passed from another
/// namespace ("Not a regular file"). Low CPU and disk priority, so sites
/// stay fast during a scan.
pub fn scan(host: &dyn Host, paths: &Paths, site: &str) -> R<ScanResult> {
    site_name(site).map_err(|e| e.to_string())?;
    if !installed(host) || !unit(host, cv::DAEMON_UNIT).0 {
        return Err("Turn ClamAV on first: scans use the running scanner.".into());
    }
    let home = paths.home(site);
    if !fs::symlink_metadata(&home).map(|m| m.is_dir()).unwrap_or(false) {
        return Err(format!("{site} has no folder on this server."));
    }
    let root = home.to_string_lossy().to_string();
    let o = host
        .run(Prog::SystemdRun, &["--quiet", "--wait", "--pipe", "--collect", "-p", "Nice=15", "-p", "IOSchedulingClass=idle", Prog::Clamdscan.path(), "--fdpass", "--infected", "--stdout", &root])
        .map_err(|e| format!("clamdscan: {e}"))?;
    let r = cv::parse_scan(site, &root, &o.stdout);
    // exit 1 = something found; 2 = some files could not be read. Without
    // the summary the scan itself did not run.
    if !o.stdout.contains("SCAN SUMMARY") && r.infected.is_empty() {
        let msg = [o.stdout.trim(), o.stderr.trim()].into_iter().flat_map(str::lines).find(|l| l.contains("ERROR") || l.contains("rror")).unwrap_or("the scan failed").to_string();
        return Err(format!("Scan of {site} failed: {msg}"));
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{temp_paths, FakeHost};

    fn calls(h: &FakeHost, prefix: &str) -> Vec<String> {
        h.calls.lock().unwrap().iter().filter(|c| c.starts_with(prefix)).cloned().collect()
    }

    #[test]
    fn install_on_off_and_status() {
        let d = tempfile::tempdir().unwrap();
        let paths = temp_paths(d.path(), false);
        let h = FakeHost::with_paths(false, &paths);
        fs::create_dir_all(paths.etc.join("clamav")).unwrap();
        fs::write(paths.etc.join("clamav/clamd.conf"), "LocalSocket /run/clamav/clamd.ctl\nConcurrentDatabaseReload yes\n").unwrap();
        fs::create_dir_all(paths.meminfo.parent().unwrap()).unwrap();
        fs::write(&paths.meminfo, "MemTotal: 4000000 kB\nMemAvailable: 3000000 kB\n").unwrap();

        let s = status(&h, &paths);
        assert!(!s.installed && !s.running && s.need_mb == cv::NEED_MB && s.mem_available_mb == Some(2929));
        assert!(power(&h, &paths, true).unwrap_err().contains("not installed"));

        let m = setup(&h, &paths).unwrap();
        assert!(m.contains("running"), "{m}");
        assert_eq!(calls(&h, "AptGet install"), vec!["AptGet install -y -q clamav clamav-daemon clamdscan"]);
        assert_eq!(calls(&h, "Freshclam").len(), 1);
        assert!(fs::read_to_string(paths.etc.join("clamav/clamd.conf")).unwrap().contains("ConcurrentDatabaseReload no\n"));
        let s = status(&h, &paths);
        assert!(s.installed && s.running && s.freshclam_running);
        assert!(s.memory_bytes.is_some() && s.db_version.is_some() && s.db_date.is_some());

        // off stops both, and the socket
        power(&h, &paths, false).unwrap();
        let s = status(&h, &paths);
        assert!(s.installed && !s.running && !s.freshclam_running && s.memory_bytes.is_none());
        assert!(calls(&h, "Systemctl disable --now clamav-daemon.socket").len() == 1);

        // on again: signatures are there, no second download
        power(&h, &paths, true).unwrap();
        assert!(status(&h, &paths).running);
        assert_eq!(calls(&h, "Freshclam").len(), 1);
    }

    #[test]
    fn home_and_services_controls_use_the_same_switch() {
        use nanopanel_core::{protocol::ManagedService, system::ServiceAction};
        let d = tempfile::tempdir().unwrap();
        let paths = temp_paths(d.path(), false);
        let h = FakeHost::with_paths(false, &paths);
        fs::create_dir_all(paths.meminfo.parent().unwrap()).unwrap();
        fs::write(&paths.meminfo, "MemAvailable: 3000000 kB\n").unwrap();
        let ctl = |a| crate::system::service_control(&h, &paths, ManagedService::Clamav, a);
        assert!(ManagedService::Clamav.can_toggle() && ManagedService::ALL.contains(&ManagedService::Clamav));
        assert_eq!(ManagedService::Clamav.unit(), cv::DAEMON_UNIT);
        assert!(ctl(ServiceAction::Start).unwrap_err().contains("not installed"));
        setup(&h, &paths).unwrap();
        // stop also stops freshclam and the socket, like the Services switch
        assert!(ctl(ServiceAction::Stop).unwrap().contains("off"));
        assert!(!status(&h, &paths).running && !status(&h, &paths).freshclam_running);
        assert!(ctl(ServiceAction::Start).unwrap().contains("on"));
        assert!(status(&h, &paths).running && status(&h, &paths).freshclam_running);
    }

    #[test]
    fn not_turned_on_without_memory() {
        let d = tempfile::tempdir().unwrap();
        let paths = temp_paths(d.path(), false);
        let h = FakeHost::with_paths(false, &paths);
        fs::create_dir_all(paths.meminfo.parent().unwrap()).unwrap();
        fs::write(&paths.meminfo, "MemAvailable: 512000 kB\n").unwrap();
        let m = setup(&h, &paths).unwrap();
        assert!(m.contains("left off") && m.contains("500 MB"), "{m}");
        assert!(!status(&h, &paths).running);
        let e = power(&h, &paths, true).unwrap_err();
        assert!(e.contains("Not enough free memory"), "{e}");
        assert!(!status(&h, &paths).running);
        // turning off always works
        power(&h, &paths, false).unwrap();
    }

    #[test]
    fn scan_a_project() {
        let d = tempfile::tempdir().unwrap();
        let paths = temp_paths(d.path(), false);
        let h = FakeHost::with_paths(false, &paths);
        assert!(scan(&h, &paths, "blog").unwrap_err().contains("Turn ClamAV on"));
        setup(&h, &paths).unwrap();
        // bad names never reach clamdscan
        for bad in ["../etc", "a b", "x;rm", ""] {
            assert!(scan(&h, &paths, bad).is_err(), "{bad}");
        }
        assert!(scan(&h, &paths, "nosite").unwrap_err().contains("no folder"));
        let home = paths.home("blog");
        fs::create_dir_all(home.join("public")).unwrap();
        fs::write(home.join("public/index.php"), "<?php echo 1;").unwrap();
        let r = scan(&h, &paths, "blog").unwrap();
        assert!(r.infected.is_empty());
        fs::write(home.join("public/eicar.com"), crate::testing::EICAR).unwrap();
        let r = scan(&h, &paths, "blog").unwrap();
        assert_eq!(r.infected, vec!["public/eicar.com (Eicar-Signature)"]);
        assert_eq!(calls(&h, "SystemdRun --quiet --wait --pipe --collect -p Nice=15 -p IOSchedulingClass=idle /usr/bin/clamdscan --fdpass --infected --stdout").len(), 2);
    }
}
