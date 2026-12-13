//! File manager, cron jobs and log viewer for a project.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::PathBuf;

use nanopanel_core::cron::{self, CronCtx, CronJob, CronRun};
use nanopanel_core::files::{FileEntry, FileOp};
use nanopanel_core::protocol::LogSource;
use nanopanel_core::site::{self, SiteKind, SiteSpec};

use crate::host::{Host, Input, Prog};
use crate::sites::{self, Paths};

type R<T> = Result<T, String>;

fn io(what: &'static str) -> impl Fn(std::io::Error) -> String {
    move |e| format!("{what}: {e}")
}

pub(crate) fn random_hex(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    let _ = fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b));
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn spec_of(paths: &Paths, name: &str) -> R<SiteSpec> {
    site::site_name(name).map_err(|e| e.to_string())?;
    sites::load_specs(paths).into_iter().find(|s| s.name == name).ok_or_else(|| "site not found".to_string())
}

fn ids(host: &dyn Host, spec: &SiteSpec) -> R<(u32, u32)> {
    host.user_ids(&spec.linux_user()).ok_or_else(|| format!("Linux user {} is missing", spec.linux_user()))
}

pub enum FileResult {
    Entries(Vec<FileEntry>),
    Text(String),
    File { file: String, size: u64 },
    Done(String),
}

/// A file the panel wrote into the uploads folder, opened without following links.
pub(crate) fn open_upload(paths: &Paths, name: &str) -> R<(fs::File, PathBuf)> {
    let p = paths.uploads.join(name);
    let f = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&p).map_err(|_| "upload not found".to_string())?;
    if !f.metadata().map(|m| m.is_file()).unwrap_or(false) {
        return Err("upload not found".into());
    }
    Ok((f, p))
}

pub fn file_op(host: &dyn Host, paths: &Paths, name: &str, op: &FileOp) -> R<FileResult> {
    op.validate().map_err(|e| e.to_string())?;
    let spec = spec_of(paths, name)?;
    let (uid, gid) = ids(host, &spec)?;
    let home = paths.home(name);
    let fail = |o: crate::host::CmdOut| o.stderr.trim().lines().last().unwrap_or("the file operation failed").to_string();
    match op {
        FileOp::Write { upload, .. } => {
            let (f, p) = open_upload(paths, &format!("{upload}.put"))?;
            let o = host.fsop(uid, gid, &home, op, Input::Handle(&f), None);
            let _ = fs::remove_file(&p);
            let o = o.map_err(io("file helper"))?;
            if !o.ok {
                return Err(fail(o));
            }
            if let FileOp::Write { path, .. } = op {
                if spec.kind == nanopanel_core::site::SiteKind::Laravel && path.trim_matches('/') == "app/.env" {
                    return Ok(FileResult::Done(crate::laravel_deploy::refresh_config(host, paths, &spec)));
                }
            }
            Ok(FileResult::Done("Saved.".into()))
        }
        FileOp::Download { .. } => {
            let meta = fs::metadata(&paths.uploads).map_err(io("uploads folder"))?;
            let file = format!("download-{}", random_hex(16));
            let out = paths.uploads.join(&file);
            let o = host.fsop(uid, gid, &home, op, Input::None, Some(&out)).map_err(io("file helper"))?;
            if !o.ok {
                let _ = fs::remove_file(&out);
                return Err(fail(o));
            }
            host.chown(&out, meta.uid(), meta.gid()).map_err(io("chown"))?;
            let size = fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
            Ok(FileResult::File { file, size })
        }
        _ => {
            let o = host.fsop(uid, gid, &home, op, Input::None, None).map_err(io("file helper"))?;
            if !o.ok {
                return Err(fail(o));
            }
            Ok(match op {
                FileOp::List { .. } => FileResult::Entries(serde_json::from_str(&o.stdout).map_err(|e| format!("bad listing: {e}"))?),
                FileOp::Read { .. } => FileResult::Text(o.stdout),
                _ => FileResult::Done("Done.".into()),
            })
        }
    }
}

// ---- cron ----

fn cron_files(paths: &Paths, name: &str) -> Vec<PathBuf> {
    let prefix = format!("np-{name}-cron-");
    fs::read_dir(&paths.systemd_dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    let f = p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                    f.starts_with(&prefix) && (f.ends_with(".service") || f.ends_with(".timer"))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// What a job's command runs: `php` and `wp` map to the site's PHP.
fn cron_exec(host: &dyn Host, paths: &Paths, spec: &SiteSpec, words: Vec<String>) -> R<Vec<String>> {
    let php = spec.php.map(|v| paths.ols_root.join(v.lsphp()).join("bin/lsphp").to_string_lossy().into_owned());
    let mut w = words;
    match w[0].as_str() {
        "php" => w[0] = php.ok_or("php commands only work in PHP projects")?,
        "wp" => {
            let php = php.ok_or("wp commands only work in WordPress projects")?;
            let phar = crate::wordpress::ensure_wp_cli(host, paths)?;
            w[0] = phar.to_string_lossy().into_owned();
            w.insert(0, php);
        }
        _ => {}
    }
    Ok(w)
}

fn cron_ctx_parts(paths: &Paths, spec: &SiteSpec) -> (String, String, String, Vec<String>) {
    let home = paths.home(&spec.name).to_string_lossy().into_owned();
    let workdir = match spec.kind {
        SiteKind::Laravel => format!("{home}/app"),
        SiteKind::Static | SiteKind::Wordpress => format!("{home}/public"),
        _ => format!("{home}/current"),
    };
    let runtimes = paths.runtimes.to_string_lossy().into_owned();
    let path = match &spec.app {
        Some(a) => nanopanel_core::app::app_path(a, &workdir, &runtimes),
        None => "/usr/local/bin:/usr/bin:/bin".to_string(),
    };
    let mut ro = vec![runtimes];
    if spec.php.is_some() {
        ro.push(paths.ols_root.to_string_lossy().into_owned());
    }
    (home, workdir, path, ro)
}

/// Replace the project's cron timers with `jobs`.
pub fn set_cron(host: &dyn Host, paths: &Paths, name: &str, jobs: &[CronJob]) -> R<String> {
    let spec = spec_of(paths, name)?;
    if jobs.len() > cron::MAX_JOBS {
        return Err("at most 50 cron jobs per project".into());
    }
    let mut seen = std::collections::HashSet::new();
    for j in jobs {
        j.validate().map_err(|e| e.to_string())?;
        if !seen.insert(j.id) {
            return Err("duplicate job id".into());
        }
    }
    let (home, workdir, path, ro) = cron_ctx_parts(paths, &spec);
    let limits = spec.limits().systemd_properties();
    let user = spec.linux_user();
    let mut wanted = std::collections::HashSet::new();
    for j in jobs {
        let words = nanopanel_core::app::command_words(&j.command)?;
        let exec = cron_exec(host, paths, &spec, words)?;
        let base = cron::unit_base(name, j.id);
        let svc = cron::render_service(j, &CronCtx { site: name, user: &user, home: &home, workdir: &workdir, path: &path, exec: &exec, read_only: &ro, limits: &limits, env_file: spec.kind.is_app() });
        let tmr = cron::render_timer(j, name).map_err(|e| e.to_string())?;
        sites::write_atomic(&paths.systemd_dir.join(format!("{base}.service")), &svc, 0o644)?;
        sites::write_atomic(&paths.systemd_dir.join(format!("{base}.timer")), &tmr, 0o644)?;
        wanted.insert(format!("{base}.service"));
        wanted.insert(format!("{base}.timer"));
    }
    // stop and remove jobs that are gone
    for p in cron_files(paths, name) {
        let f = p.file_name().unwrap().to_string_lossy().into_owned();
        if !wanted.contains(&f) {
            if f.ends_with(".timer") {
                let _ = host.run(Prog::Systemctl, &["disable", "--now", "--quiet", &f]);
            } else {
                let _ = host.run(Prog::Systemctl, &["stop", "--quiet", &f]);
            }
            let _ = fs::remove_file(&p);
        }
    }
    let o = host.run(Prog::Systemctl, &["daemon-reload"]).map_err(io("systemctl"))?;
    if !o.ok {
        return Err(format!("systemctl daemon-reload failed: {}", o.stderr.trim()));
    }
    for j in jobs {
        let timer = format!("{}.timer", cron::unit_base(name, j.id));
        let args: &[&str] = if j.enabled { &["enable", "--now", "--quiet", &timer] } else { &["disable", "--now", "--quiet", &timer] };
        let o = host.run(Prog::Systemctl, args).map_err(io("systemctl"))?;
        if !o.ok {
            return Err(format!("could not switch {timer}: {}", o.stderr.trim()));
        }
    }
    Ok(format!("{} cron job(s) saved.", jobs.len()))
}

pub fn remove_cron(host: &dyn Host, paths: &Paths, name: &str) {
    let files = cron_files(paths, name);
    for p in &files {
        let f = p.file_name().unwrap().to_string_lossy().into_owned();
        let _ = host.run(Prog::Systemctl, &["disable", "--now", "--quiet", &f]);
        let _ = fs::remove_file(p);
    }
    if !files.is_empty() {
        let _ = host.run(Prog::Systemctl, &["daemon-reload"]);
    }
}

fn job_exists(paths: &Paths, name: &str, id: u32) -> R<String> {
    let svc = format!("{}.service", cron::unit_base(name, id));
    if !paths.systemd_dir.join(&svc).exists() {
        return Err("cron job not found".into());
    }
    Ok(svc)
}

pub fn run_cron(host: &dyn Host, paths: &Paths, name: &str, id: u32) -> R<String> {
    spec_of(paths, name)?;
    let svc = job_exists(paths, name, id)?;
    let o = host.run(Prog::Systemctl, &["start", "--no-block", &svc]).map_err(io("systemctl"))?;
    if !o.ok {
        return Err(format!("could not start the job: {}", o.stderr.trim()));
    }
    Ok("Started. See the job's log for output.".into())
}

/// systemd timestamps from `show --timestamp=unix` look like "@1700000000".
fn ts(v: &str) -> Option<i64> {
    v.trim().strip_prefix('@').and_then(|x| x.parse().ok()).filter(|x| *x > 0)
}

pub fn cron_status(host: &dyn Host, paths: &Paths, name: &str, ids: &[u32]) -> R<Vec<CronRun>> {
    spec_of(paths, name)?;
    let mut out = Vec::new();
    for &id in ids.iter().take(cron::MAX_JOBS) {
        let base = cron::unit_base(name, id);
        let mut run = CronRun { id, ..Default::default() };
        let get = |unit: &str, props: &str| -> std::collections::HashMap<String, String> {
            host.run(Prog::Systemctl, &["show", unit, "--timestamp=unix", "-p", props])
                .map(|o| o.stdout.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect())
                .unwrap_or_default()
        };
        let s = get(&format!("{base}.service"), "ActiveState,Result,ExecMainStartTimestamp");
        let t = get(&format!("{base}.timer"), "NextElapseUSecRealtime");
        run.last_run = s.get("ExecMainStartTimestamp").and_then(|v| ts(v));
        run.next_run = t.get("NextElapseUSecRealtime").and_then(|v| ts(v));
        run.last_result = match (s.get("ActiveState").map(String::as_str), s.get("Result").map(String::as_str)) {
            (Some("activating"), _) => "running".into(),
            (_, Some("success")) if run.last_run.is_some() => "success".into(),
            (_, Some(r)) if r != "success" && !r.is_empty() => "failed".into(),
            _ => String::new(),
        };
        out.push(run);
    }
    Ok(out)
}

// ---- logs ----

/// The last `lines` lines of the last 8 MB of a file, optionally only those
/// containing `filter`; at most 1 MB.
fn tail(f: &mut fs::File, lines: usize, filter: Option<&str>) -> std::io::Result<String> {
    let len = f.metadata()?.len();
    let start = len.saturating_sub(8 * 1024 * 1024);
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    f.take(8 * 1024 * 1024).read_to_end(&mut buf)?;
    let text = String::from_utf8_lossy(&buf);
    let mut it: Vec<&str> = text.lines().collect();
    if start > 0 && !it.is_empty() {
        it.remove(0); // partial first line
    }
    Ok(pick(it, lines, filter))
}

fn pick(all: Vec<&str>, lines: usize, filter: Option<&str>) -> String {
    let f = filter.map(str::to_lowercase);
    let sel: Vec<&str> = all.into_iter().filter(|l| f.as_ref().map(|f| l.to_lowercase().contains(f)).unwrap_or(true)).collect();
    let mut out = sel[sel.len().saturating_sub(lines)..].join("\n");
    if out.len() > 1024 * 1024 {
        let mut s = out.len() - 1024 * 1024;
        while !out.is_char_boundary(s) {
            s += 1;
        }
        out = out[s..].to_string();
    }
    out
}

/// Journal units for a source, or None when it is a file.
fn journal_units(name: &str, src: &LogSource) -> Option<Vec<String>> {
    match src {
        LogSource::App => Some(vec![nanopanel_core::app::unit_name(name, nanopanel_core::app::Slot::A), nanopanel_core::app::unit_name(name, nanopanel_core::app::Slot::B)]),
        LogSource::Cron { id } => Some(vec![format!("{}.service", cron::unit_base(name, *id))]),
        _ => None,
    }
}

/// Open a log file. Files in the site's home are opened below it without
/// following links (the site user controls that folder).
fn open_log(paths: &Paths, spec: &SiteSpec, src: &LogSource) -> R<fs::File> {
    let name = &spec.name;
    let missing = || "this log is empty or does not exist yet".to_string();
    match src {
        LogSource::NginxAccess | LogSource::NginxError => {
            let f = if *src == LogSource::NginxAccess { format!("np-{name}.access.log") } else { format!("np-{name}.error.log") };
            fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(paths.nginx_logs.join(f)).map_err(|_| missing())
        }
        LogSource::PhpError | LogSource::PhpAccess => {
            if !spec.kind.is_php() {
                return Err("only PHP projects have this log".into());
            }
            let rel = if *src == LogSource::PhpError { "logs/ols-error.log" } else { "logs/ols-access.log" };
            let home = fs::File::open(paths.home(name)).map_err(|_| missing())?;
            use std::os::fd::AsRawFd;
            let fd = crate::fsops::open_beneath(home.as_raw_fd(), rel, libc::O_RDONLY, 0).map_err(|_| missing())?;
            let f = fs::File::from(fd);
            if !f.metadata().map(|m| m.is_file()).unwrap_or(false) {
                return Err(missing());
            }
            Ok(f)
        }
        LogSource::App | LogSource::Cron { .. } => Err(missing()),
    }
}

fn check_source(spec: &SiteSpec, src: &LogSource) -> R<()> {
    match src {
        LogSource::App if !spec.kind.is_app() => Err("only apps have this log".into()),
        LogSource::NginxAccess | LogSource::NginxError if !spec.kind.is_web() => Err("bots have no web server log".into()),
        LogSource::PhpError | LogSource::PhpAccess if !spec.kind.is_php() => Err("only PHP projects have this log".into()),
        LogSource::Cron { id } if *id == 0 || *id > 9999 => Err("invalid cron job".into()),
        _ => Ok(()),
    }
}

pub fn read_log(host: &dyn Host, paths: &Paths, name: &str, src: &LogSource, lines: u32, filter: Option<&str>) -> R<String> {
    let spec = spec_of(paths, name)?;
    check_source(&spec, src)?;
    let lines = lines.clamp(10, 5000) as usize;
    if let Some(f) = filter {
        if f.len() > 200 || f.chars().any(|c| c.is_control()) {
            return Err("the search text must be one line, at most 200 characters".into());
        }
    }
    let filter = filter.filter(|f| !f.is_empty());
    if let Some(units) = journal_units(name, src) {
        // read more lines when filtering, then keep the matching ones
        let n = if filter.is_some() { 20000 } else { lines }.to_string();
        let mut args = Vec::new();
        for u in &units {
            args.extend(["-u", u.as_str()]);
        }
        args.extend(["-n", &n, "--no-pager", "--quiet", "-o", "short-iso"]);
        let o = host.run(Prog::Journalctl, &args).map_err(io("journalctl"))?;
        return Ok(pick(o.stdout.lines().collect(), lines, filter));
    }
    let mut f = match open_log(paths, &spec, src) {
        Ok(f) => f,
        Err(_) => return Ok(String::new()),
    };
    tail(&mut f, lines, filter).map_err(io("read log"))
}

/// Copy a whole log into the uploads folder for download.
pub fn download_log(host: &dyn Host, paths: &Paths, name: &str, src: &LogSource) -> R<(String, u64)> {
    let spec = spec_of(paths, name)?;
    check_source(&spec, src)?;
    let meta = fs::metadata(&paths.uploads).map_err(io("uploads folder"))?;
    let file = format!("log-{}", random_hex(16));
    let out = paths.uploads.join(&file);
    let r = (|| -> R<()> {
        if let Some(units) = journal_units(name, src) {
            let mut args = Vec::new();
            for u in &units {
                args.extend(["-u", u.as_str()]);
            }
            args.extend(["--no-pager", "--quiet", "-o", "short-iso"]);
            let o = host.run_io(Prog::Journalctl, &args, Input::None, Some(&out)).map_err(io("journalctl"))?;
            if !o.ok {
                return Err(format!("journalctl failed: {}", o.stderr.trim()));
            }
        } else {
            let mut f = open_log(paths, &spec, src)?;
            let mut w = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&out).map_err(io("log copy"))?;
            std::io::copy(&mut f, &mut w).map_err(io("log copy"))?;
        }
        Ok(())
    })();
    if let Err(e) = r {
        let _ = fs::remove_file(&out);
        return Err(e);
    }
    fs::set_permissions(&out, fs::Permissions::from_mode(0o600)).map_err(io("log copy"))?;
    host.chown(&out, meta.uid(), meta.gid()).map_err(io("chown"))?;
    Ok((file, fs::metadata(&out).map(|m| m.len()).unwrap_or(0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_filters_and_limits() {
        let all = vec!["a GET /", "b POST /x", "c GET /y", "d get /z"];
        assert_eq!(pick(all.clone(), 2, None), "c GET /y\nd get /z");
        assert_eq!(pick(all.clone(), 10, Some("get")), "a GET /\nc GET /y\nd get /z");
        assert_eq!(pick(all, 1, Some("post")), "b POST /x");
    }
}
