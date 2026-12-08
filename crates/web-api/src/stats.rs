//! Server statistics from /proc and statvfs. No external commands.

use std::sync::Mutex;

use serde::Serialize;

#[derive(Debug, Clone, Default, Serialize)]
pub struct ServerStats {
    pub hostname: String,
    pub os: String,
    pub kernel: String,
    pub cpu_cores: usize,
    pub cpu_percent: f64,
    pub load: [f64; 3],
    pub mem_total: u64,
    pub mem_used: u64,
    pub swap_total: u64,
    pub swap_used: u64,
    pub disk_total: u64,
    pub disk_used: u64,
    pub uptime_secs: u64,
}

#[derive(Default)]
struct CpuSample {
    idle: u64,
    total: u64,
    percent: f64,
}

pub struct StatsSampler {
    cpu: Mutex<CpuSample>,
}

impl StatsSampler {
    pub fn new() -> StatsSampler {
        StatsSampler { cpu: Mutex::new(CpuSample::default()) }
    }

    /// Called every few seconds by a background task.
    pub fn sample_cpu(&self) {
        if let Some((idle, total)) = read_cpu_times() {
            let mut c = self.cpu.lock().unwrap();
            if c.total > 0 && total > c.total {
                let dt = (total - c.total) as f64;
                let di = idle.saturating_sub(c.idle) as f64;
                c.percent = ((1.0 - di / dt) * 100.0).clamp(0.0, 100.0);
            }
            c.idle = idle;
            c.total = total;
        }
    }

    pub fn snapshot(&self) -> ServerStats {
        let mem = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let m = parse_meminfo(&mem);
        let (disk_total, disk_used) = disk_usage("/").unwrap_or((0, 0));
        ServerStats {
            hostname: read_trim("/proc/sys/kernel/hostname"),
            os: os_name(),
            kernel: read_trim("/proc/sys/kernel/osrelease"),
            cpu_cores: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
            cpu_percent: (self.cpu.lock().unwrap().percent * 10.0).round() / 10.0,
            load: parse_loadavg(&std::fs::read_to_string("/proc/loadavg").unwrap_or_default()),
            mem_total: m.0,
            mem_used: m.0.saturating_sub(m.1),
            swap_total: m.2,
            swap_used: m.2.saturating_sub(m.3),
            disk_total,
            disk_used,
            uptime_secs: std::fs::read_to_string("/proc/uptime")
                .ok()
                .and_then(|s| s.split_whitespace().next().and_then(|x| x.parse::<f64>().ok()))
                .unwrap_or(0.0) as u64,
        }
    }
}

impl Default for StatsSampler {
    fn default() -> Self { Self::new() }
}

fn read_trim(p: &str) -> String {
    std::fs::read_to_string(p).map(|s| s.trim().to_string()).unwrap_or_default()
}

fn os_name() -> String {
    let s = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    s.lines()
        .find_map(|l| l.strip_prefix("PRETTY_NAME="))
        .map(|v| v.trim_matches('"').to_string())
        .unwrap_or_else(|| "Linux".into())
}

pub fn read_cpu_times() -> Option<(u64, u64)> {
    let s = std::fs::read_to_string("/proc/stat").ok()?;
    parse_cpu_line(s.lines().next()?)
}

/// Returns (idle incl. iowait, total) jiffies from the `cpu` line.
pub fn parse_cpu_line(line: &str) -> Option<(u64, u64)> {
    let mut it = line.split_whitespace();
    if it.next()? != "cpu" {
        return None;
    }
    let v: Vec<u64> = it.take(8).filter_map(|x| x.parse().ok()).collect();
    if v.len() < 5 {
        return None;
    }
    let idle = v[3] + v[4];
    Some((idle, v.iter().sum()))
}

/// Returns (mem_total, mem_available, swap_total, swap_free) in bytes.
pub fn parse_meminfo(s: &str) -> (u64, u64, u64, u64) {
    let get = |k: &str| -> u64 {
        s.lines()
            .find_map(|l| l.strip_prefix(k))
            .and_then(|r| r.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
            .unwrap_or(0)
            * 1024
    };
    (get("MemTotal:"), get("MemAvailable:"), get("SwapTotal:"), get("SwapFree:"))
}

pub fn parse_loadavg(s: &str) -> [f64; 3] {
    let v: Vec<f64> = s.split_whitespace().take(3).filter_map(|x| x.parse().ok()).collect();
    [v.first().copied().unwrap_or(0.0), v.get(1).copied().unwrap_or(0.0), v.get(2).copied().unwrap_or(0.0)]
}

pub fn disk_usage(path: &str) -> Option<(u64, u64)> {
    let c = std::ffi::CString::new(path).ok()?;
    // SAFETY: zeroed statvfs is valid; c is a valid C string.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let frsize = st.f_frsize as u64;
    let total = st.f_blocks as u64 * frsize;
    let free = st.f_bfree as u64 * frsize;
    Some((total, total.saturating_sub(free)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsers() {
        assert_eq!(parse_cpu_line("cpu  100 0 50 800 50 0 0 0 0 0"), Some((850, 1000)));
        assert_eq!(parse_cpu_line("cpu0 1 2 3 4 5"), None);
        let (t, a, st, sf) = parse_meminfo("MemTotal:  2048 kB\nMemFree: 1 kB\nMemAvailable: 1024 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n");
        assert_eq!((t, a, st, sf), (2048 * 1024, 1024 * 1024, 0, 0));
        assert_eq!(parse_loadavg("0.50 0.25 0.10 1/100 1234"), [0.5, 0.25, 0.1]);
    }

    #[test]
    fn snapshot_reads_real_system() {
        let s = StatsSampler::new();
        s.sample_cpu();
        let snap = s.snapshot();
        assert!(snap.mem_total > 0);
        assert!(snap.disk_total > 0);
        assert!(snap.cpu_cores >= 1);
    }
}

/// Bytes received and sent by all interfaces except loopback.
pub fn read_net_bytes() -> Option<(u64, u64)> {
    Some(parse_net_dev(&std::fs::read_to_string("/proc/net/dev").ok()?))
}

pub fn parse_net_dev(s: &str) -> (u64, u64) {
    let (mut rx, mut tx) = (0, 0);
    for l in s.lines().skip(2) {
        let Some((iface, rest)) = l.split_once(':') else { continue };
        if iface.trim() == "lo" {
            continue;
        }
        let f: Vec<u64> = rest.split_whitespace().filter_map(|x| x.parse().ok()).collect();
        if f.len() >= 9 {
            rx += f[0];
            tx += f[8];
        }
    }
    (rx, tx)
}

#[cfg(test)]
mod net_tests {
    #[test]
    fn net_dev() {
        let s = "Inter-|   Receive |  Transmit\n face |bytes packets errs drop fifo frame compressed multicast|bytes\n    lo: 500 5 0 0 0 0 0 0 500 5 0 0 0 0 0 0\n  eth0: 1000 10 0 0 0 0 0 0 2000 20 0 0 0 0 0 0\n";
        assert_eq!(super::parse_net_dev(s), (1000, 2000));
    }
}
