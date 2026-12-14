//! ClamAV antivirus: the clamd daemon (scans) and freshclam (signature
//! updates). Parsers and text edits only; the agent runs the commands.

use serde::{Deserialize, Serialize};

/// Debian/Ubuntu units. Fixed strings.
pub const DAEMON_UNIT: &str = "clamav-daemon.service";
pub const FRESHCLAM_UNIT: &str = "clamav-freshclam.service";
pub const PACKAGES: [&str; 3] = ["clamav", "clamav-daemon", "clamdscan"];

/// clamd keeps the whole signature database in memory: about 1 GB.
/// It is only turned on when this much memory is free.
pub const NEED_MB: u64 = 1100;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClamavStatus {
    pub installed: bool,
    /// clamd (the scanner) is running.
    pub running: bool,
    /// freshclam (signature updates) is running.
    pub freshclam_running: bool,
    /// Build date of the newest signature file, as ClamAV writes it
    /// (e.g. "14 Dec 2026 08-21 +0000").
    pub db_date: Option<String>,
    pub db_version: Option<u32>,
    /// clamd's memory (systemd's MemoryCurrent).
    pub memory_bytes: Option<u64>,
    /// Free memory now (MemAvailable), for the warning before turning it on.
    pub mem_available_mb: Option<u64>,
    pub need_mb: u64,
}

/// Result of scanning one project folder with clamdscan.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanResult {
    pub site: String,
    pub infected: Vec<String>,
    pub errors: u32,
}

/// `ClamAV-VDB:<date>:<version>:...` header of a .cvd/.cld file.
pub fn parse_db_header(head: &[u8]) -> Option<(String, u32)> {
    let text = String::from_utf8_lossy(&head[..head.len().min(512)]);
    let rest = text.strip_prefix("ClamAV-VDB:")?;
    let mut f = rest.split(':');
    let date = f.next()?.trim().to_string();
    let version = f.next()?.trim().parse().ok()?;
    if date.is_empty() || date.len() > 40 || !date.chars().all(|c| c.is_ascii_alphanumeric() || " +-".contains(c)) {
        return None;
    }
    Some((date, version))
}

/// `ActiveState=` and `MemoryCurrent=` from `systemctl show`.
pub fn parse_show(text: &str) -> (bool, Option<u64>) {
    let mut active = false;
    let mut mem = None;
    for l in text.lines() {
        if let Some(v) = l.strip_prefix("ActiveState=") {
            active = matches!(v.trim(), "active" | "activating" | "reloading");
        } else if let Some(v) = l.strip_prefix("MemoryCurrent=") {
            mem = v.trim().parse().ok();
        }
    }
    (active, mem)
}

/// MemAvailable in MB from /proc/meminfo.
pub fn mem_available_mb(meminfo: &str) -> Option<u64> {
    meminfo.lines().find_map(|l| l.strip_prefix("MemAvailable:")?.trim().trim_end_matches("kB").trim().parse::<u64>().ok()).map(|kb| kb / 1024)
}

/// clamd.conf with `ConcurrentDatabaseReload no`: by default clamd loads the
/// new database next to the old one on every update, which needs twice the
/// memory for a moment. On a small server that can push sites out of RAM.
pub fn tune_clamd_conf(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 32);
    let mut found = false;
    for l in text.split_inclusive('\n') {
        if l.split_whitespace().next() == Some("ConcurrentDatabaseReload") {
            if !found {
                out += "ConcurrentDatabaseReload no\n";
                found = true;
            }
            continue;
        }
        out.push_str(l);
    }
    if !found {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out += "ConcurrentDatabaseReload no\n";
    }
    out
}

/// clamdscan output: `<path>: <name> FOUND` lines and `Total errors: N`.
/// Paths are shown relative to `root` so the audit log stays short.
pub fn parse_scan(site: &str, root: &str, out: &str) -> ScanResult {
    let mut r = ScanResult { site: site.to_string(), ..Default::default() };
    for l in out.lines() {
        if let Some(head) = l.strip_suffix(" FOUND") {
            let Some((path, sig)) = head.rsplit_once(": ") else { continue };
            let rel = path.strip_prefix(root).unwrap_or(path).trim_start_matches('/');
            r.infected.push(format!("{rel} ({sig})"));
        } else if let Some(n) = l.strip_prefix("Total errors:") {
            r.errors = n.trim().parse().unwrap_or(0);
        }
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_header() {
        let h = b"ClamAV-VDB:14 Dec 2026 08-21 +0000:27484:2071234:90:abc:sig:raynman:1734164460\0\0\0";
        assert_eq!(parse_db_header(h), Some(("14 Dec 2026 08-21 +0000".into(), 27484)));
        assert_eq!(parse_db_header(b"garbage"), None);
        assert_eq!(parse_db_header(b"ClamAV-VDB:<script>:1:"), None);
        assert_eq!(parse_db_header(b"ClamAV-VDB:14 Dec 2026:x:"), None);
    }

    #[test]
    fn show_and_meminfo() {
        assert_eq!(parse_show("ActiveState=active\nMemoryCurrent=1048576000\n"), (true, Some(1048576000)));
        assert_eq!(parse_show("ActiveState=inactive\nMemoryCurrent=[not set]\n"), (false, None));
        assert_eq!(mem_available_mb("MemTotal: 2048000 kB\nMemAvailable:    1536000 kB\n"), Some(1500));
        assert_eq!(mem_available_mb(""), None);
    }

    #[test]
    fn conf_tuning() {
        let c = "LocalSocket /run/clamav/clamd.ctl\nConcurrentDatabaseReload yes\nMaxThreads 12\n";
        let t = tune_clamd_conf(c);
        assert_eq!(t, "LocalSocket /run/clamav/clamd.ctl\nConcurrentDatabaseReload no\nMaxThreads 12\n");
        assert_eq!(tune_clamd_conf(&t), t);
        assert_eq!(tune_clamd_conf("A 1"), "A 1\nConcurrentDatabaseReload no\n");
    }

    #[test]
    fn scan_output() {
        let out = "/home/np_blog/public/x.php: Php.Webshell-1 FOUND\n/home/np_blog/public/a: b.txt: Eicar-Signature FOUND\n\n----------- SCAN SUMMARY -----------\nInfected files: 2\nTotal errors: 1\nTime: 1.2 sec\n";
        let r = parse_scan("blog", "/home/np_blog", out);
        assert_eq!(r.infected, vec!["public/x.php (Php.Webshell-1)", "public/a: b.txt (Eicar-Signature)"]);
        assert_eq!(r.errors, 1);
        assert!(parse_scan("blog", "/home/np_blog", "Infected files: 0\nTotal errors: 0\n").infected.is_empty());
    }
}
