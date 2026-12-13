//! Monitoring samples for every project, taken by the panel every 30 seconds.
//! CPU is reported as a cumulative counter so the panel can compute the
//! average over the whole interval without the agent sleeping. Traffic comes
//! from the site's Nginx access log, read from where the previous sample
//! stopped (a rotated or truncated log is read from the start).

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::sync::Mutex;

use nanopanel_core::app;
use nanopanel_core::protocol::{ServiceState, SiteSample};

use crate::host::{Host, Prog};
use crate::sites::{self, Paths};
use crate::usage::{self, DiskCache};

/// Most log bytes read for one site in one sample.
const MAX_READ: u64 = 32 * 1024 * 1024;

/// Where reading stopped in each site's access log: (inode, offset).
#[derive(Default)]
pub struct LogCursors(Mutex<HashMap<String, (u64, u64)>>);

#[derive(Debug, Default, PartialEq)]
pub struct Traffic {
    pub requests: u64,
    pub bytes_out: u64,
    pub errors_5xx: u64,
}

/// Counts lines in Nginx's default `combined` format:
/// `addr - user [time] "request" status bytes "referer" "agent"`.
pub fn count_traffic(text: &str, t: &mut Traffic) {
    for line in text.lines() {
        // the request may contain escaped quotes (\"), so find its closing quote
        let Some(start) = line.find('"') else { continue };
        let rest = &line[start + 1..];
        let mut end = None;
        let b = rest.as_bytes();
        let mut i = 0;
        while i < b.len() {
            match b[i] {
                b'\\' => i += 1,
                b'"' => {
                    end = Some(i);
                    break;
                }
                _ => {}
            }
            i += 1;
        }
        let Some(end) = end else { continue };
        let mut f = rest[end + 1..].split_whitespace();
        let Some(status) = f.next().and_then(|s| s.parse::<u16>().ok()) else { continue };
        t.requests += 1;
        t.bytes_out += f.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        if (500..600).contains(&status) {
            t.errors_5xx += 1;
        }
    }
}

/// New lines of the site's access log since the last call. The first call
/// for a site only remembers the end of the log.
pub fn read_traffic(paths: &Paths, cursors: &LogCursors, name: &str) -> Traffic {
    let mut t = Traffic::default();
    let path = paths.nginx_logs.join(format!("np-{name}.access.log"));
    let Ok(mut f) = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&path) else {
        return t;
    };
    let Ok(meta) = f.metadata() else { return t };
    if !meta.is_file() {
        return t;
    }
    let (ino, len) = (meta.ino(), meta.len());
    let mut map = cursors.0.lock().unwrap();
    let start = match map.get(name) {
        None => {
            map.insert(name.to_string(), (ino, len));
            return t;
        }
        Some(&(i, off)) if i == ino && off <= len => off,
        Some(_) => 0,
    };
    let want = (len - start).min(MAX_READ);
    let mut buf = Vec::with_capacity(want as usize);
    if f.seek(SeekFrom::Start(start)).is_err() || (&mut f).take(want).read_to_end(&mut buf).is_err() {
        return t;
    }
    // stop after the last whole line; a half-written one is read next time
    let used = if want == len - start { buf.iter().rposition(|&c| c == b'\n').map(|p| p + 1).unwrap_or(0) } else { buf.len() };
    count_traffic(&String::from_utf8_lossy(&buf[..used]), &mut t);
    map.insert(name.to_string(), (ino, start + used as u64));
    t
}

fn parse_state(v: &str) -> ServiceState {
    match v {
        "active" | "reloading" => ServiceState::Active,
        "inactive" | "deactivating" => ServiceState::Inactive,
        "failed" => ServiceState::Failed,
        "activating" => ServiceState::Activating,
        _ => ServiceState::Unknown,
    }
}

pub fn sample_all(host: &dyn Host, paths: &Paths, disk: &DiskCache, cursors: &LogCursors) -> Vec<SiteSample> {
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as u64;
    let mut out = Vec::new();
    let specs = sites::load_specs(paths);
    let uids: std::collections::HashMap<String, u32> = specs.iter().filter_map(|s| host.user_ids(&s.linux_user()).map(|(u, _)| (s.name.clone(), u))).collect();
    let counters = crate::traffic::sample(host, paths, &uids.values().copied().collect());
    for spec in specs {
        let mut s = SiteSample { name: spec.name.clone(), ..Default::default() };
        s.net_out = uids.get(&spec.name).and_then(|u| counters.get(u)).copied();
        if spec.container.is_some() {
            crate::container_projects::sample_into(host, paths, &spec, &mut s);
            s.disk_bytes = Some(usage::cached_disk(paths, disk, &spec.name, &spec.linux_user(), false).0);
            // a container project with a domain is served by Nginx too
            let t = read_traffic(paths, cursors, &spec.name);
            (s.requests, s.bytes_out, s.errors_5xx) = (t.requests, t.bytes_out, t.errors_5xx);
            out.push(s);
            continue;
        }
        let live = spec.app.as_ref().filter(|_| crate::apps::live_release(paths, &spec.name).is_some());
        let unit = spec.app.as_ref().map(|a| app::unit_name(&spec.name, a.active));
        let cg = unit.as_ref().map(|u| paths.cgroup_root.join(u)).filter(|p| p.join("memory.current").exists());
        if let Some(cg) = cg {
            let current = fs::read_to_string(cg.join("memory.current")).ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0);
            s.memory_bytes = current.saturating_sub(usage::keyed(&cg.join("memory.stat"), "inactive_file").unwrap_or(0));
            s.tasks = fs::read_to_string(cg.join("pids.current")).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0);
            s.cpu_usec = usage::keyed(&cg.join("cpu.stat"), "usage_usec").unwrap_or(0);
        } else if let Some((uid, _)) = host.user_ids(&spec.linux_user()) {
            let (rss, threads, ticks) = usage::proc_sample(uid);
            s.memory_bytes = rss;
            s.tasks = threads;
            s.cpu_usec = ticks * 1_000_000 / hz;
        }
        if let (Some(_), Some(unit)) = (live, unit.as_ref()) {
            if let Ok(o) = host.run(Prog::Systemctl, &["show", "--timestamp=unix", "-p", "ActiveState", "-p", "NRestarts", "-p", "ActiveEnterTimestamp", unit]) {
                let mut state = ServiceState::Unknown;
                for line in o.stdout.lines() {
                    match line.split_once('=') {
                        Some(("ActiveState", v)) => state = parse_state(v),
                        Some(("NRestarts", v)) => s.restarts = v.parse().unwrap_or(0),
                        Some(("ActiveEnterTimestamp", v)) => s.since = v.trim_start_matches('@').parse().ok().filter(|t| *t > 0),
                        _ => {}
                    }
                }
                s.app_state = Some(state);
            }
        }
        s.disk_bytes = Some(usage::cached_disk(paths, disk, &spec.name, &spec.linux_user(), false).0);
        if spec.kind.is_web() {
            let t = read_traffic(paths, cursors, &spec.name);
            (s.requests, s.bytes_out, s.errors_5xx) = (t.requests, t.bytes_out, t.errors_5xx);
        }
        out.push(s);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_combined_lines() {
        let log = concat!(
            "1.2.3.4 - - [08/Dec/2026:10:00:00 +0000] \"GET / HTTP/1.1\" 200 512 \"-\" \"curl/8\"\n",
            "1.2.3.4 - - [08/Dec/2026:10:00:01 +0000] \"GET /a\\\" b HTTP/1.1\" 502 100 \"-\" \"x\"\n",
            "1.2.3.4 - - [08/Dec/2026:10:00:02 +0000] \"-\" 400 0 \"-\" \"-\"\n",
            "garbage line\n",
        );
        let mut t = Traffic::default();
        count_traffic(log, &mut t);
        assert_eq!(t, Traffic { requests: 3, bytes_out: 612, errors_5xx: 1 });
    }
}
