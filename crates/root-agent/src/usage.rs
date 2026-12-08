//! Live resource use of a project: cgroup v2 files for app units, otherwise
//! a sum over the processes of the site's Linux user. Disk use is a walk of
//! the site folder (st_blocks, symlinks not followed), cached.

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use nanopanel_core::app;
use nanopanel_core::protocol::ResourceUsage;
use nanopanel_core::site;

use crate::host::Host;
use crate::sites::{self, Paths, R};

const DISK_CACHE_SECS: i64 = 600;
const SAMPLE: Duration = Duration::from_millis(500);

#[derive(Default)]
pub struct DiskCache(Mutex<HashMap<String, (u64, i64)>>);

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn read_u64(p: &Path) -> Option<u64> {
    fs::read_to_string(p).ok()?.trim().parse().ok()
}

pub(crate) fn keyed(p: &Path, key: &str) -> Option<u64> {
    fs::read_to_string(p).ok()?.lines().find_map(|l| {
        let (k, v) = l.split_once(' ')?;
        (k == key).then(|| v.trim().parse().ok()).flatten()
    })
}

/// Size on disk of everything under `dir`.
pub fn disk_bytes(dir: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(m) = fs::symlink_metadata(e.path()) else { continue };
            total += m.blocks() * 512;
            if m.is_dir() {
                stack.push(e.path());
            }
        }
    }
    total
}

/// Sum over processes owned by `uid`: (rss bytes, threads, cpu ticks).
pub(crate) fn proc_sample(uid: u32) -> (u64, u64, u64) {
    let (mut rss, mut threads, mut ticks) = (0, 0, 0);
    let Ok(rd) = fs::read_dir("/proc") else { return (0, 0, 0) };
    for e in rd.flatten() {
        let name = e.file_name();
        let Some(pid) = name.to_str().filter(|s| s.chars().all(|c| c.is_ascii_digit())) else { continue };
        let Ok(status) = fs::read_to_string(format!("/proc/{pid}/status")) else { continue };
        let owner = status.lines().find(|l| l.starts_with("Uid:")).and_then(|l| l.split_whitespace().nth(1)).and_then(|u| u.parse::<u32>().ok());
        if owner != Some(uid) {
            continue;
        }
        for l in status.lines() {
            if let Some(v) = l.strip_prefix("VmRSS:") {
                rss += v.trim().trim_end_matches("kB").trim().parse::<u64>().unwrap_or(0) * 1024;
            } else if let Some(v) = l.strip_prefix("Threads:") {
                threads += v.trim().parse::<u64>().unwrap_or(0);
            }
        }
        if let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) {
            // fields after the ")" of the command name; utime and stime are 14 and 15
            if let Some(rest) = stat.rsplit_once(')').map(|x| x.1) {
                let f: Vec<&str> = rest.split_whitespace().collect();
                ticks += f.get(11).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) + f.get(12).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            }
        }
    }
    (rss, threads, ticks)
}

pub fn usage(host: &dyn Host, paths: &Paths, cache: &DiskCache, name: &str, refresh_disk: bool) -> R<ResourceUsage> {
    site::site_name(name).map_err(|e| e.to_string())?;
    let spec = sites::load_specs(paths).into_iter().find(|s| s.name == name).ok_or("site not found")?;
    let mut u = ResourceUsage::default();

    let cg = spec.app.as_ref().map(|a| paths.cgroup_root.join(app::unit_name(name, a.active))).filter(|p| p.join("memory.current").exists());
    if let Some(cg) = cg {
        u.source = "cgroup".into();
        let current = read_u64(&cg.join("memory.current")).unwrap_or(0);
        // like `docker stats`: leave out page cache the kernel can drop
        let cache_bytes = keyed(&cg.join("memory.stat"), "inactive_file").unwrap_or(0);
        u.memory_bytes = current.saturating_sub(cache_bytes);
        u.tasks = read_u64(&cg.join("pids.current")).unwrap_or(0);
        u.oom_kills = keyed(&cg.join("memory.events"), "oom_kill").unwrap_or(0);
        let a = keyed(&cg.join("cpu.stat"), "usage_usec").unwrap_or(0);
        std::thread::sleep(SAMPLE);
        let b = keyed(&cg.join("cpu.stat"), "usage_usec").unwrap_or(a);
        u.cpu_throttled_usec = keyed(&cg.join("cpu.stat"), "throttled_usec").unwrap_or(0);
        u.cpu_percent = (b.saturating_sub(a)) as f64 / SAMPLE.as_micros() as f64 * 100.0;
    } else if let Some((uid, _)) = host.user_ids(&spec.linux_user()) {
        u.source = "processes".into();
        let (_, _, t1) = proc_sample(uid);
        std::thread::sleep(SAMPLE);
        let (rss, threads, t2) = proc_sample(uid);
        let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as f64;
        u.memory_bytes = rss;
        u.tasks = threads;
        u.cpu_percent = (t2.saturating_sub(t1)) as f64 / hz / SAMPLE.as_secs_f64() * 100.0;
    }
    u.cpu_percent = (u.cpu_percent * 10.0).round() / 10.0;

    let (bytes, at) = cached_disk(paths, cache, name, &spec.linux_user(), refresh_disk);
    u.disk_bytes = Some(bytes);
    u.disk_checked_at = Some(at);
    Ok(u)
}

/// Disk use of the site's home folder, measured at most every 10 minutes.
pub(crate) fn cached_disk(paths: &Paths, cache: &DiskCache, name: &str, user: &str, refresh: bool) -> (u64, i64) {
    let cached = cache.0.lock().unwrap().get(name).copied();
    match cached {
        Some((b, t)) if !refresh && now() - t < DISK_CACHE_SECS => (b, t),
        _ => {
            let b = disk_bytes(&paths.home_root.join(user));
            let t = now();
            cache.0.lock().unwrap().insert(name.to_string(), (b, t));
            (b, t)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_walk_counts_files_not_symlink_targets() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a"), vec![1u8; 100_000]).unwrap();
        fs::create_dir(d.path().join("sub")).unwrap();
        fs::write(d.path().join("sub/b"), vec![1u8; 50_000]).unwrap();
        std::os::unix::fs::symlink("/usr", d.path().join("link")).unwrap();
        let n = disk_bytes(d.path());
        assert!((150_000..400_000).contains(&n), "{n}");
    }

    #[test]
    fn keyed_files() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("cpu.stat"), "usage_usec 1234\nuser_usec 1000\nthrottled_usec 77\n").unwrap();
        assert_eq!(keyed(&d.path().join("cpu.stat"), "throttled_usec"), Some(77));
        assert_eq!(keyed(&d.path().join("cpu.stat"), "nope"), None);
    }
}
