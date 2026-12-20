//! Node / Python / bot apps: zip deploys into releases, blue/green systemd
//! units, health checks, rollback, service control, logs, env vars, and
//! Node.js runtime installs.
//!
//! Layout of an app site:
//!   /home/np_<name>/releases/<id>/   one folder per deploy (owned by the site user)
//!   /home/np_<name>/shared/.env      environment variables (0600)
//!   /home/np_<name>/shared/data/     SQLite and other files kept across deploys
//!   /home/np_<name>/current          symlink to the live release
//!   /etc/systemd/system/np-<name>-{a,b}.service
//!
//! Each release gets `data` → `../../shared/data` (like a Dokploy volume), so
//! bot databases and similar folders survive GitHub redeploys.

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use nanopanel_core::app::{self, AppSpec, NodeVersion, Slot, UnitCtx};
use nanopanel_core::protocol::{AppAction, AppRunState, DeployProgress, ReleaseInfo, ReleaseState, ServiceState};
use nanopanel_core::site::{self, SiteKind, SiteSpec};

use crate::host::{Host, Prog, RunSpec};
use crate::sites::{self, Paths, R};
use crate::Agent;

const KEEP_RELEASES: usize = 5;
const MAX_UPLOAD: u64 = 500 * 1024 * 1024;
const MAX_UNPACKED: u64 = 2 * 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 50_000;
const LOG_TAIL: usize = 32 * 1024;
const HEALTH_TIMEOUT: Duration = Duration::from_secs(60);
/// Release-relative folders remounted from `shared/` on every deploy.
const PERSISTENT_DIRS: &[&str] = &["data"];

fn io<E: std::fmt::Display>(ctx: &str) -> impl FnOnce(E) -> String + '_ {
    move |e| format!("{ctx}: {e}")
}

pub(crate) fn home(paths: &Paths, name: &str) -> PathBuf {
    paths.home_root.join(site::linux_user_for(name))
}
pub(crate) fn releases_dir(paths: &Paths, name: &str) -> PathBuf {
    home(paths, name).join("releases")
}
fn env_file(paths: &Paths, name: &str) -> PathBuf {
    home(paths, name).join("shared/.env")
}
fn releases_file(paths: &Paths, name: &str) -> PathBuf {
    paths.state.join(format!("{name}.releases.json"))
}
pub(crate) fn log_file(paths: &Paths, name: &str, id: &str) -> PathBuf {
    paths.deploy_logs.join(format!("{name}-{id}.log"))
}
fn unit_path(paths: &Paths, name: &str, slot: Slot) -> PathBuf {
    paths.systemd_dir.join(app::unit_name(name, slot))
}
fn aux_unit_path(paths: &Paths, unit: &str) -> PathBuf {
    paths.systemd_dir.join(unit)
}

/// The background services next to the app: (role, unit name, command).
/// A role with an empty command has no service.
fn aux_roles(app: &AppSpec, name: &str) -> [(&'static str, String, String); 2] {
    [
        ("worker", app::worker_unit_name(name), app.worker_cmd.trim().to_string()),
        ("scheduler", app::scheduler_unit_name(name), app.scheduler_cmd.trim().to_string()),
    ]
}

fn unit_state(host: &dyn Host, unit: &str) -> ServiceState {
    host.run(Prog::Systemctl, &["is-active", unit])
        .map(|o| match (o.ok, o.stdout.trim()) {
            (true, _) => ServiceState::Active,
            (_, "failed") => ServiceState::Failed,
            (_, "activating") => ServiceState::Activating,
            _ => ServiceState::Inactive,
        })
        .unwrap_or(ServiceState::Unknown)
}

/// First bytes of a program must be a Linux program for this machine (or a
/// `#!` script). Gives a plain message for the usual mistakes (a Windows or
/// macOS build, or the wrong CPU) instead of a start failure in systemd.
pub fn check_program_header(head: &[u8], label: &str) -> R<()> {
    if head.starts_with(b"#!") {
        return Ok(());
    }
    if head.starts_with(b"MZ") {
        return Err(format!("{label} is a Windows program (.exe). Build it for Linux (x86_64-unknown-linux-gnu)."));
    }
    if head.len() >= 4 && matches!(&head[..4], [0xCF, 0xFA, 0xED, 0xFE] | [0xCA, 0xFE, 0xBA, 0xBE] | [0xFE, 0xED, 0xFA, 0xCF]) {
        return Err(format!("{label} is a macOS program. Build it for Linux."));
    }
    if head.len() < 20 || &head[..4] != b"\x7fELF" {
        return Err(format!("{label} is not a Linux program (expected an ELF binary)."));
    }
    let machine = u16::from_le_bytes([head[18], head[19]]);
    let (want, name) = if cfg!(target_arch = "aarch64") { (0xB7, "aarch64") } else { (0x3E, "x86_64") };
    if machine != want {
        return Err(format!("{label} was built for another CPU. This server is {name}."));
    }
    Ok(())
}

/// Rust apps ship a compiled program: check it and make it executable.
/// Runs as root on the unpacked, root-only release folder.
fn prepare_programs(app: &AppSpec, rel: &Path, log: &Log) -> R<()> {
    for (what, cmd) in [("start program", &app.start_cmd), ("worker program", &app.worker_cmd), ("scheduler program", &app.scheduler_cmd)] {
        if cmd.trim().is_empty() {
            continue;
        }
        let words = app::command_words(cmd)?;
        let Some(local) = words[0].strip_prefix("./") else {
            return Err(format!("the {what} must be a file of your upload, like ./laravel-store"));
        };
        let p = rel.join(local);
        let meta = fs::symlink_metadata(&p).map_err(|_| format!("{} was not found in the upload", words[0]))?;
        if !meta.is_file() {
            return Err(format!("{} is not a file", words[0]));
        }
        let mut head = [0u8; 20];
        let n = fs::File::open(&p).and_then(|mut f| f.read(&mut head)).map_err(io("read program"))?;
        check_program_header(&head[..n], &words[0])?;
        fs::set_permissions(&p, fs::Permissions::from_mode(0o750)).map_err(io("chmod program"))?;
        log.line(&format!("{} is ready ({})", words[0], what));
    }
    Ok(())
}

fn release_id(s: &str) -> R<()> {
    let ok = s.len() == 15
        && s.chars().enumerate().all(|(i, c)| if i == 8 { c == '-' } else { c.is_ascii_digit() });
    if ok { Ok(()) } else { Err("invalid release id".into()) }
}

pub fn load_releases(paths: &Paths, name: &str) -> Vec<ReleaseInfo> {
    fs::read_to_string(releases_file(paths, name))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub(crate) fn save_releases(paths: &Paths, name: &str, list: &[ReleaseInfo]) -> R<()> {
    sites::write_atomic(&releases_file(paths, name), &serde_json::to_string_pretty(list).unwrap(), 0o600)
}

pub(crate) fn update_release(paths: &Paths, name: &str, id: &str, f: impl FnOnce(&mut ReleaseInfo)) {
    let mut list = load_releases(paths, name);
    if let Some(r) = list.iter_mut().find(|r| r.id == id) {
        f(r);
    }
    let _ = save_releases(paths, name, &list);
}

fn app_spec(paths: &Paths, name: &str) -> R<SiteSpec> {
    site::site_name(name).map_err(|e| e.to_string())?;
    let spec = sites::load_specs(paths).into_iter().find(|s| s.name == name).ok_or("site not found")?;
    if !spec.kind.is_app() || spec.app.is_none() {
        return Err("this project is not an app".into());
    }
    Ok(spec)
}

/// An app, a Laravel site or a static site: the projects that have deploys and releases.
fn deploy_spec(paths: &Paths, name: &str) -> R<SiteSpec> {
    site::site_name(name).map_err(|e| e.to_string())?;
    let spec = sites::load_specs(paths).into_iter().find(|s| s.name == name).ok_or("site not found")?;
    if spec.kind == SiteKind::Laravel || spec.kind == SiteKind::Static || (spec.kind.is_app() && spec.app.is_some()) {
        Ok(spec)
    } else {
        Err("this project has no deploys".into())
    }
}

/// Appends lines to a deploy log.
pub(crate) struct Log(pub(crate) PathBuf);

impl Log {
    pub(crate) fn line(&self, msg: &str) {
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).mode(0o600).open(&self.0) {
            let _ = writeln!(f, "{msg}");
        }
    }
    pub(crate) fn step(&self, msg: &str) {
        self.line(&format!("\n==> {msg}"));
    }
}

fn tail(path: &Path, max: usize) -> String {
    let data = fs::read(path).unwrap_or_default();
    let start = data.len().saturating_sub(max);
    let s = String::from_utf8_lossy(&data[start..]).into_owned();
    if start > 0 {
        // drop the partial first line
        s.split_once('\n').map(|(_, r)| r.to_string()).unwrap_or(s)
    } else {
        s
    }
}

// ---------------------------------------------------------------- unzip

/// Extract `zip` into `dest` safely: no absolute paths, no `..`, no
/// symlinks, bounded size and entry count. A single top-level folder
/// (as in GitHub downloads) is stripped.
#[allow(clippy::needless_range_loop)]
pub fn unzip(host: &dyn Host, zip_path: &Path, dest: &Path, uid: u32, gid: u32) -> R<u64> {
    let f = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(zip_path)
        .map_err(io("open upload"))?;
    let meta = f.metadata().map_err(io("upload"))?;
    if !meta.is_file() || meta.len() > MAX_UPLOAD {
        return Err("the upload is missing or larger than 500 MB".into());
    }
    let mut z = zip::ZipArchive::new(f).map_err(|e| format!("not a valid zip file: {e}"))?;
    if z.len() > MAX_ENTRIES {
        return Err(format!("the zip has more than {MAX_ENTRIES} files"));
    }
    // find a common top-level folder
    let mut names = Vec::new();
    for i in 0..z.len() {
        let e = z.by_index(i).map_err(io("read zip"))?;
        if e.is_symlink() {
            return Err(format!("the zip contains a symlink ({}); symlinks are not allowed", e.name().unwrap_or_default()));
        }
        let p = e.enclosed_name().ok_or_else(|| format!("unsafe path in zip: {}", e.name().unwrap_or_default()))?;
        names.push((p, e.is_dir()));
    }
    let first: Option<std::ffi::OsString> = names.first().and_then(|(p, _)| p.components().next()).map(|c| c.as_os_str().to_owned());
    let strip = match &first {
        Some(top) => names.iter().all(|(p, d)| {
            let mut c = p.components();
            c.next().map(|x| x.as_os_str() == top.as_os_str()).unwrap_or(false) && (c.next().is_some() || *d)
        }),
        None => false,
    };
    let mut total: u64 = 0;
    for i in 0..z.len() {
        let mut e = z.by_index(i).map_err(io("read zip"))?;
        let mut rel = names[i].0.clone();
        if strip {
            rel = rel.components().skip(1).collect();
        }
        if rel.as_os_str().is_empty() {
            continue;
        }
        let out = dest.join(&rel);
        if e.is_dir() {
            mkdirs(host, dest, &rel, uid, gid)?;
            continue;
        }
        if let Some(parent) = rel.parent() {
            mkdirs(host, dest, parent, uid, gid)?;
        }
        let exec = e.unix_mode().map(|m| m & 0o111 != 0).unwrap_or(false);
        let mut w = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(libc::O_NOFOLLOW)
            .mode(if exec { 0o750 } else { 0o640 })
            .open(&out)
            .map_err(|err| format!("write {}: {err}", rel.display()))?;
        let budget = MAX_UNPACKED.saturating_sub(total);
        let n = std::io::copy(&mut (&mut e).take(budget + 1), &mut w).map_err(io("unpack"))?;
        total += n;
        if total > MAX_UNPACKED {
            return Err("the zip unpacks to more than 2 GB".into());
        }
        host.chown(&out, uid, gid).map_err(io("chown"))?;
    }
    Ok(total)
}

/// lchown everything below `dir` (children first, `dir` last). Never follows symlinks.
pub(crate) fn chown_tree(host: &dyn Host, dir: &Path, uid: u32, gid: u32) -> R<()> {
    let rd = fs::read_dir(dir).map_err(io("read folder"))?;
    for e in rd {
        let e = e.map_err(io("read folder"))?;
        let ft = e.file_type().map_err(io("stat"))?;
        if ft.is_dir() {
            chown_tree(host, &e.path(), uid, gid)?;
        } else {
            host.chown(&e.path(), uid, gid).map_err(io("chown"))?;
        }
    }
    host.chown(dir, uid, gid).map_err(io("chown"))
}

fn mkdirs(host: &dyn Host, base: &Path, rel: &Path, uid: u32, gid: u32) -> R<()> {
    let mut cur = base.to_path_buf();
    for c in rel.components() {
        cur.push(c);
        match fs::symlink_metadata(&cur) {
            Ok(m) if m.is_dir() && !m.file_type().is_symlink() => continue,
            Ok(_) => return Err(format!("{} is not a folder", cur.display())),
            Err(_) => {
                fs::create_dir(&cur).map_err(io("create folder"))?;
                fs::set_permissions(&cur, fs::Permissions::from_mode(0o750)).map_err(io("chmod"))?;
                host.chown(&cur, uid, gid).map_err(io("chown"))?;
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- runtimes

fn node_dir(paths: &Paths, v: NodeVersion) -> PathBuf {
    paths.runtimes.join(v.dir_name())
}

pub fn installed_node(paths: &Paths) -> Vec<NodeVersion> {
    NodeVersion::ALL.into_iter().filter(|v| node_dir(paths, *v).join("bin/node").exists()).collect()
}

fn node_arch() -> R<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Ok("x64"),
        "aarch64" => Ok("arm64"),
        other => Err(format!("Node.js downloads are not available for {other}")),
    }
}

/// Download the newest release of a Node.js major line from nodejs.org,
/// check it against SHASUMS256.txt, and unpack it into the runtimes folder.
/// App users run Node.js from here: the folder must be world-readable. The
/// agent's UMask=0077 makes the staging folder it unpacks into 0700, and that
/// folder becomes this one; apps then failed to start ("permission denied").
fn open_runtime(dir: &Path) -> R<()> {
    fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).map_err(io("chmod runtime"))
}

fn rust_triple() -> R<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Ok("x86_64-unknown-linux-gnu"),
        "aarch64" => Ok("aarch64-unknown-linux-gnu"),
        other => Err(format!("Rust downloads are not available for {other}")),
    }
}

/// File name and URL of the standalone Rust installer for a version.
pub fn rust_download(version: &str, triple: &str) -> R<(String, String)> {
    let ok = |s: &str| !s.is_empty() && s.len() <= 60 && s.chars().all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c));
    if !ok(version) || !ok(triple) {
        return Err("invalid Rust version".into());
    }
    let file = format!("rust-{version}-{triple}.tar.xz");
    let url = format!("https://static.rust-lang.org/dist/{file}");
    Ok((file, url))
}

fn rust_installed(paths: &Paths) -> bool {
    paths.runtimes.join("rust/bin/cargo").exists() && paths.runtimes.join("rust/bin/rustc").exists()
}

/// Download the Rust toolchain from static.rust-lang.org (checked against its
/// published SHA-256) and install only rustc, cargo and the standard library
/// into `<runtimes>/rust`. Apps build from there; it is read-only for them.
pub fn install_rust(host: &dyn Host, paths: &Paths, log: Option<&Path>) -> R<String> {
    let say = |m: &str| {
        if let Some(l) = log {
            Log(l.to_path_buf()).line(m);
        }
    };
    let dir = paths.runtimes.join("rust");
    if rust_installed(paths) {
        open_runtime(&dir)?;
        return Ok("Rust is already installed.".into());
    }
    let triple = rust_triple()?;
    let (file, url) = rust_download(app::RUST_TOOLCHAIN, triple)?;
    fs::create_dir_all(&paths.runtimes).map_err(io("runtimes dir"))?;
    let _ = fs::set_permissions(&paths.runtimes, fs::Permissions::from_mode(0o755));
    let work = paths.runtimes.join(".download-rust");
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).map_err(io("download dir"))?;
    let result = (|| -> R<String> {
        let sum_path = work.join("rust.sha256");
        let sum_s = sum_path.to_string_lossy().into_owned();
        say(&format!("Downloading {url}.sha256"));
        let o = host
            .run(Prog::Curl, &["-fsSL", "--proto", "=https", "--max-time", "60", "-o", &sum_s, &format!("{url}.sha256")])
            .map_err(io("curl"))?;
        if !o.ok {
            return Err(format!("could not reach static.rust-lang.org: {}", o.stderr.trim()));
        }
        let sums = fs::read_to_string(&sum_path).map_err(io("read checksum"))?;
        let hash = sums.split_whitespace().next().unwrap_or("");
        if hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err("unexpected checksum file from static.rust-lang.org".into());
        }
        let tarball = work.join(&file);
        let tar_s = tarball.to_string_lossy().into_owned();
        say(&format!("Downloading {file} (about 300 MB)"));
        let o = host.run(Prog::Curl, &["-fsSL", "--proto", "=https", "--max-time", "1800", "-o", &tar_s, &url]).map_err(io("curl"))?;
        if !o.ok {
            return Err(format!("download failed: {}", o.stderr.trim()));
        }
        let o = host.run(Prog::Sha256sum, &[&tar_s]).map_err(io("sha256sum"))?;
        let got = o.stdout.split_whitespace().next().unwrap_or("");
        if !o.ok || !got.eq_ignore_ascii_case(hash) {
            return Err("checksum mismatch: the Rust download was not installed".into());
        }
        say("Checksum OK");
        let stage = work.join("src");
        fs::create_dir_all(&stage).map_err(io("stage dir"))?;
        let stage_s = stage.to_string_lossy().into_owned();
        let o = host.run(Prog::Tar, &["-xJf", &tar_s, "-C", &stage_s, "--strip-components=1", "--no-same-owner"]).map_err(io("tar"))?;
        if !o.ok {
            return Err(format!("unpack failed: {}", o.stderr.trim()));
        }
        let prefix = work.join("out");
        let prefix_arg = format!("--prefix={}", prefix.to_string_lossy());
        let comps = format!("--components=rustc,cargo,rust-std-{triple}");
        let installer = stage.join("install.sh").to_string_lossy().into_owned();
        say("Installing rustc, cargo and the standard library");
        let o = host.run(Prog::Bash, &[&installer, &prefix_arg, "--disable-ldconfig", &comps]).map_err(io("install.sh"))?;
        if !o.ok {
            return Err(format!("install failed: {}", o.stderr.trim()));
        }
        fs::rename(&prefix, &dir).map_err(io("install runtime"))?;
        open_runtime(&dir)?;
        Ok(format!("Installed Rust {}.", app::RUST_TOOLCHAIN))
    })();
    let _ = fs::remove_dir_all(&work);
    result
}

/// Free memory (RAM that can be used right now plus free swap) in MB, from /proc/meminfo text.
pub fn free_memory_mb(meminfo: &str) -> Option<u64> {
    let kb = |key: &str| meminfo.lines().find_map(|l| l.strip_prefix(key)?.trim().trim_end_matches("kB").trim().parse::<u64>().ok());
    Some((kb("MemAvailable:")? + kb("SwapFree:").unwrap_or(0)) / 1024)
}

/// Building Rust needs gigabytes. Refuse early, with the way out, rather than
/// let the kernel kill the compiler halfway.
pub fn check_build_memory(meminfo: &str, need_mb: u64) -> R<()> {
    match free_memory_mb(meminfo) {
        Some(have) if have < need_mb => Err(format!(
            "not enough free memory to build on the server: {have} MB free, about {need_mb} MB needed. Build on your computer and upload the zip, or add swap in Settings, or stop other apps for the build."
        )),
        _ => Ok(()),
    }
}

/// Before a source build: toolchain, C linker and memory.
fn prepare_rust_build(host: &dyn Host, paths: &Paths, spec: &SiteSpec, log: &Log) -> R<()> {
    if !Path::new("/usr/bin/cc").exists() && !Path::new("/bin/cc").exists() {
        return Err("a C compiler is needed to build Rust apps. Run: sudo apt-get install build-essential".into());
    }
    // NANOPANEL_MIN_BUILD_MB lets the owner lower the bar on a server with swap
    let need = std::env::var("NANOPANEL_MIN_BUILD_MB").ok().and_then(|v| v.parse().ok()).unwrap_or(2048);
    check_build_memory(&fs::read_to_string("/proc/meminfo").unwrap_or_default(), need)?;
    if rust_installed(paths) {
        log.line(&format!("Rust toolchain is installed ({})", app::RUST_TOOLCHAIN));
    } else {
        log.line("Rust is not installed yet; installing it (first time only, a few minutes)");
        install_rust(host, paths, Some(&log.0))?;
    }
    log.line(&format!("Building {} on the server: the first build takes several minutes, later ones reuse the cache", spec.name));
    Ok(())
}

/// After a source build: the programs must exist inside the release, be real
/// Linux programs, and not reach outside it through a link.
fn check_built_programs(app: &AppSpec, rel: &Path, log: &Log) -> R<()> {
    let base = fs::canonicalize(rel).map_err(io("release folder"))?;
    for (what, cmd) in [("start program", &app.start_cmd), ("worker program", &app.worker_cmd), ("scheduler program", &app.scheduler_cmd)] {
        if cmd.trim().is_empty() {
            continue;
        }
        let words = app::command_words(cmd)?;
        let Some(local) = words[0].strip_prefix("./") else {
            return Err(format!("the {what} must be a file of your project, like ./bin/laravel-store"));
        };
        let p = rel.join(local);
        let real = fs::canonicalize(&p).map_err(|_| format!("{} was not created by the build. Check the build command and the start command.", words[0]))?;
        if !real.starts_with(&base) {
            return Err(format!("{} points outside the release", words[0]));
        }
        let mut f = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&p).map_err(|_| format!("{} is not a plain file", words[0]))?;
        let mut head = [0u8; 20];
        let n = f.read(&mut head).map_err(io("read program"))?;
        check_program_header(&head[..n], &words[0])?;
        log.line(&format!("{} was built ({what})", words[0]));
    }
    Ok(())
}

pub fn install_node(host: &dyn Host, paths: &Paths, v: NodeVersion, log: Option<&Path>) -> R<String> {
    let say = |m: &str| {
        if let Some(l) = log {
            Log(l.to_path_buf()).line(m);
        }
    };
    let dir = node_dir(paths, v);
    if dir.join("bin/node").exists() {
        // repairs runtimes installed before v0.2.2 as root-only (0700)
        open_runtime(&dir)?;
        return Ok(format!("Node.js {} is already installed.", v.major()));
    }
    let arch = node_arch()?;
    fs::create_dir_all(&paths.runtimes).map_err(io("runtimes dir"))?;
    let _ = fs::set_permissions(&paths.runtimes, fs::Permissions::from_mode(0o755));
    let base = format!("https://nodejs.org/dist/latest-v{}.x", v.major());
    let work = paths.runtimes.join(format!(".download-{}", v.major()));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).map_err(io("download dir"))?;
    let result = (|| -> R<String> {
        let sums_path = work.join("SHASUMS256.txt");
        let sums_s = sums_path.to_string_lossy().into_owned();
        say(&format!("Downloading {base}/SHASUMS256.txt"));
        let o = host
            .run(Prog::Curl, &["-fsSL", "--proto", "=https", "--max-time", "60", "-o", &sums_s, &format!("{base}/SHASUMS256.txt")])
            .map_err(io("curl"))?;
        if !o.ok {
            return Err(format!("could not reach nodejs.org: {}", o.stderr.trim()));
        }
        let sums = fs::read_to_string(&sums_path).map_err(io("read checksums"))?;
        let suffix = format!("-linux-{arch}.tar.xz");
        let (hash, file) = sums
            .lines()
            .filter_map(|l| l.split_once("  "))
            .find(|(_, f)| f.starts_with("node-v") && f.ends_with(&suffix))
            .ok_or("no Linux download found in SHASUMS256.txt")?;
        if hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit())
            || !file.chars().all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c))
        {
            return Err("unexpected SHASUMS256.txt format".into());
        }
        let tarball = work.join(file);
        let tar_s = tarball.to_string_lossy().into_owned();
        say(&format!("Downloading {file}"));
        let o = host
            .run(Prog::Curl, &["-fsSL", "--proto", "=https", "--max-time", "600", "-o", &tar_s, &format!("{base}/{file}")])
            .map_err(io("curl"))?;
        if !o.ok {
            return Err(format!("download failed: {}", o.stderr.trim()));
        }
        let o = host.run(Prog::Sha256sum, &[&tar_s]).map_err(io("sha256sum"))?;
        let got = o.stdout.split_whitespace().next().unwrap_or("");
        if !o.ok || !got.eq_ignore_ascii_case(hash) {
            return Err("checksum mismatch: the Node.js download was not installed".into());
        }
        say("Checksum OK");
        let stage = work.join("node");
        fs::create_dir_all(&stage).map_err(io("stage dir"))?;
        let stage_s = stage.to_string_lossy().into_owned();
        let o = host
            .run(Prog::Tar, &["-xJf", &tar_s, "-C", &stage_s, "--strip-components=1", "--no-same-owner"])
            .map_err(io("tar"))?;
        if !o.ok {
            return Err(format!("unpack failed: {}", o.stderr.trim()));
        }
        fs::rename(&stage, &dir).map_err(io("install runtime"))?;
        open_runtime(&dir)?;
        Ok(format!("Installed Node.js {} ({}).", v.major(), file.trim_end_matches(&suffix).trim_start_matches("node-")))
    })();
    let _ = fs::remove_dir_all(&work);
    result
}

// ---------------------------------------------------------------- env

pub fn parse_env(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let k = k.trim().to_string();
        let v = v.trim();
        let v = if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
            let inner = &v[1..v.len() - 1];
            let mut s = String::new();
            let mut esc = false;
            for c in inner.chars() {
                if esc {
                    s.push(c);
                    esc = false;
                } else if c == '\\' {
                    esc = true;
                } else {
                    s.push(c);
                }
            }
            s
        } else {
            v.to_string()
        };
        out.push((k, v));
    }
    out
}

pub fn get_env(paths: &Paths, name: &str) -> R<Vec<(String, String)>> {
    app_spec(paths, name)?;
    Ok(parse_env(&fs::read_to_string(env_file(paths, name)).unwrap_or_default()))
}

pub fn set_env(host: &dyn Host, paths: &Paths, name: &str, vars: &[(String, String)]) -> R<String> {
    let spec = app_spec(paths, name)?;
    if vars.len() > 200 {
        return Err("too many variables (max 200)".into());
    }
    let mut seen = std::collections::HashSet::new();
    for (k, _) in vars {
        if !seen.insert(k) {
            return Err(format!("{k} is set twice"));
        }
        // systemd EnvironmentFile= overrides Environment=, so these would
        // replace the port, bind address, search path, or home the unit sets.
        if matches!(k.as_str(), "PORT" | "HOST" | "PATH" | "HOME") {
            return Err(format!("{k} is reserved; the panel sets it for the app"));
        }
        if spec.kind == SiteKind::Rust && matches!(k.as_str(), "SERVER_HOST" | "SERVER_PORT") {
            return Err(format!("{k} is reserved; the panel sets it for the app"));
        }
    }
    let text = app::render_env(vars).map_err(|e| e.to_string())?;
    if text.len() > 48 * 1024 {
        return Err("variables are too large (max 48 KB)".into());
    }
    let (uid, gid) = host.user_ids(&spec.linux_user()).ok_or("site user not found")?;
    let f = env_file(paths, name);
    sites::write_atomic(&f, &text, 0o600)?;
    host.chown(&f, uid, gid).map_err(io("chown"))?;
    if live_release(paths, name).is_some() && unit_active(host, &app::unit_name(name, spec.app.as_ref().unwrap().active)) {
        let unit = app::unit_name(name, spec.app.as_ref().unwrap().active);
        let o = host.run(Prog::Systemctl, &["restart", &unit]).map_err(io("systemctl"))?;
        if !o.ok {
            return Err(format!("saved, but the app did not restart: {}", o.stderr.trim()));
        }
        for (role, unit, _) in aux_roles(spec.app.as_ref().unwrap(), name) {
            if aux_unit_path(paths, &unit).exists() && unit_active(host, &unit) {
                let o = host.run(Prog::Systemctl, &["restart", &unit]).map_err(io("systemctl"))?;
                if !o.ok {
                    return Err(format!("saved, but the {role} did not restart: {}", o.stderr.trim()));
                }
            }
        }
        return Ok("Saved. The app was restarted.".into());
    }
    Ok("Saved.".into())
}

// ---------------------------------------------------------------- deploy

pub(crate) fn live_release(paths: &Paths, name: &str) -> Option<ReleaseInfo> {
    load_releases(paths, name).into_iter().find(|r| r.live)
}

fn unit_active(host: &dyn Host, unit: &str) -> bool {
    host.run(Prog::Systemctl, &["is-active", "--quiet", unit]).map(|o| o.ok).unwrap_or(false)
}

/// Resolve the program of a command to an absolute path.
fn resolve(words: &[String], rel: &Path, search: &str) -> R<Vec<String>> {
    let prog = &words[0];
    let path = if let Some(local) = prog.strip_prefix("./") {
        let p = rel.join(local);
        if !p.is_file() {
            return Err(format!("{prog} was not found in the upload"));
        }
        p
    } else {
        search
            .split(':')
            .map(|d| Path::new(d).join(prog))
            .find(|p| p.is_file() && fs::metadata(p).map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false))
            .ok_or_else(|| format!("program {prog:?} was not found (searched {search})"))?
    };
    let mut out = vec![path.to_string_lossy().into_owned()];
    out.extend(words[1..].iter().cloned());
    Ok(out)
}

struct Ctx<'a> {
    host: &'a dyn Host,
    paths: &'a Paths,
    spec: &'a SiteSpec,
    app: &'a AppSpec,
    uid: u32,
    gid: u32,
}

impl Ctx<'_> {
    fn home(&self) -> PathBuf {
        home(self.paths, &self.spec.name)
    }
    /// Rust builds keep their crates and compiled files in the site's home, so
    /// the next deploy only rebuilds what changed.
    fn build_env(&self) -> Vec<(String, String)> {
        if self.spec.kind != SiteKind::Rust {
            return vec![];
        }
        let h = self.home();
        vec![
            ("CARGO_HOME".into(), h.join(".cargo").to_string_lossy().into_owned()),
            ("CARGO_TARGET_DIR".into(), h.join("shared/cargo-target").to_string_lossy().into_owned()),
            ("CARGO_TERM_COLOR".into(), "never".into()),
        ]
    }
    fn search_path(&self, rel: &Path) -> String {
        app::app_path(self.app, &rel.to_string_lossy(), &self.paths.runtimes.to_string_lossy())
    }
    /// Run an install/build command as the site user.
    fn run(&self, cmd: &str, rel: &Path, log: &Log) -> R<()> {
        let words = app::command_words(cmd)?;
        if words.iter().any(|w| w.contains(app::PORT_TOKEN)) {
            return Err("{port} can only be used in the start command".into());
        }
        let search = self.search_path(rel);
        let argv = resolve(&words, rel, &search)?;
        log.line(&format!("$ {cmd}"));
        let limits = self.spec.limits();
        let spec = RunSpec {
            uid: self.uid,
            gid: self.gid,
            home: self.home(),
            cwd: rel.to_path_buf(),
            argv,
            env: vec![
                ("PATH".into(), search),
                ("HOME".into(), self.home().to_string_lossy().into_owned()),
                ("LANG".into(), "C.UTF-8".into()),
                ("CI".into(), "true".into()),
            ]
            .into_iter()
            .chain(self.build_env())
            .collect(),
            env_file: Some(env_file(self.paths, &self.spec.name)),
            memory_mb: limits.build_memory_mb,
            cpu_percent: limits.build_cpu_percent,
            timeout_secs: limits.build_timeout_secs as u64,
            read_only: vec![self.paths.runtimes.clone()],
            stdin: None,
        };
        let ok = self.host.run_as(&spec, &log.0).map_err(io("run"))?;
        if !ok {
            return Err(format!("`{cmd}` failed. See the log above."));
        }
        Ok(())
    }

    fn write_unit(&self, slot: Slot, rel: &Path) -> R<()> {
        let words = app::command_words(&self.app.start_cmd)?;
        let argv = resolve(&words, rel, &self.search_path(rel))?;
        let home = self.home().to_string_lossy().into_owned();
        let runtimes = self.paths.runtimes.to_string_lossy().into_owned();
        let workdir = rel.to_string_lossy().into_owned();
        let unit = app::render_unit(
            &self.spec.name,
            self.spec.kind,
            self.app,
            slot,
            &argv,
            &UnitCtx { home: &home, runtimes: &runtimes, workdir: &workdir },
        );
        fs::create_dir_all(&self.paths.systemd_dir).map_err(io("systemd dir"))?;
        write_dropins(self.paths, self.spec)?;
        sites::write_atomic(&unit_path(self.paths, &self.spec.name, slot), &unit, 0o644)?;
        let o = self.host.run(Prog::Systemctl, &["daemon-reload"]).map_err(io("systemctl"))?;
        if !o.ok {
            return Err(format!("systemctl daemon-reload failed: {}", o.stderr.trim()));
        }
        Ok(())
    }

    fn systemctl(&self, args: &[&str]) -> R<()> {
        let o = self.host.run(Prog::Systemctl, args).map_err(io("systemctl"))?;
        if !o.ok {
            return Err(format!("systemctl {} failed: {}", args.join(" "), o.stderr.trim()));
        }
        Ok(())
    }
}

/// Start (or remove) the worker and the scheduler so they run the live release.
/// A problem here never fails the deploy: traffic is already switched.
fn sync_aux(ctx: &Ctx, id: &str, log: &Log) {
    let name = &ctx.spec.name;
    for (role, unit, cmd) in aux_roles(ctx.app, name) {
        let path = aux_unit_path(ctx.paths, &unit);
        if cmd.is_empty() {
            if path.exists() {
                let _ = ctx.host.run(Prog::Systemctl, &["disable", "--now", "--quiet", &unit]);
                let _ = fs::remove_file(&path);
                let _ = fs::remove_dir_all(ctx.paths.systemd_dir.join(format!("{unit}.d")));
                let _ = ctx.host.run(Prog::Systemctl, &["daemon-reload"]);
                log.line(&format!("The {role} was removed (no {role} command)"));
            }
            continue;
        }
        log.step(if role == "worker" { "Worker" } else { "Scheduler" });
        let rel = releases_dir(ctx.paths, name).join(id);
        let r = (|| -> R<()> {
            let words = app::command_words(&cmd)?;
            let argv = resolve(&words, &rel, &ctx.search_path(&rel))?;
            let home = ctx.home().to_string_lossy().into_owned();
            let runtimes = ctx.paths.runtimes.to_string_lossy().into_owned();
            let workdir = rel.to_string_lossy().into_owned();
            let text = app::render_aux_unit(name, ctx.spec.kind, ctx.app, &argv, &UnitCtx { home: &home, runtimes: &runtimes, workdir: &workdir }, role);
            write_dropins(ctx.paths, ctx.spec)?;
            sites::write_atomic(&path, &text, 0o644)?;
            ctx.systemctl(&["daemon-reload"])?;
            ctx.systemctl(&["enable", "--quiet", &unit])?;
            ctx.systemctl(&["restart", &unit])
        })();
        match r {
            Ok(()) => log.line(&format!("The {role} is running: {cmd}")),
            Err(e) => log.line(&format!("The {role} could not be started: {e}")),
        }
    }
}

/// Plain HTTP GET to 127.0.0.1; any status below 500 counts as healthy.
fn http_ok(port: u16, path: &str) -> Result<u16, String> {
    use std::net::{SocketAddr, TcpStream};
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(5))).ok();
    s.set_write_timeout(Some(Duration::from_secs(5))).ok();
    write!(s, "GET {path} HTTP/1.0\r\nHost: localhost\r\nUser-Agent: NanoPanel-health\r\n\r\n").map_err(|e| e.to_string())?;
    let mut buf = [0u8; 64];
    let n = s.read(&mut buf).map_err(|e| e.to_string())?;
    let line = String::from_utf8_lossy(&buf[..n]);
    let code: u16 = line.split_whitespace().nth(1).and_then(|c| c.parse().ok()).ok_or("not an HTTP response")?;
    if code < 500 { Ok(code) } else { Err(format!("HTTP {code}")) }
}

/// Start `release` in a free slot, check it, switch traffic, stop the old one.
fn activate(lock: Option<&tokio::sync::Mutex<()>>, ctx: &Ctx, id: &str, log: &Log) -> R<()> {
    let name = &ctx.spec.name;
    let rel = releases_dir(ctx.paths, name).join(id);
    let had_live = live_release(ctx.paths, name).is_some();
    let old = ctx.app.active;
    let new = if had_live && ctx.spec.kind.is_web() { old.other() } else { old };
    let new_unit = app::unit_name(name, new);
    let old_unit = app::unit_name(name, old);

    log.step(&format!("Start (slot {}{})", new.tag(), if ctx.spec.kind.is_web() { format!(", port {}", ctx.app.port(new)) } else { String::new() }));
    ctx.write_unit(new, &rel)?;
    if !ctx.spec.kind.is_web() && had_live {
        // a bot must not run twice (both would poll the same token)
        log.line("Stopping the running bot");
        ctx.systemctl(&["stop", &old_unit])?;
    }
    let restore_old = |reason: String| -> String {
        let _ = ctx.host.run(Prog::Systemctl, &["stop", &new_unit]);
        if !ctx.spec.kind.is_web() && had_live {
            log.line("Starting the previous release again");
            // previous unit file still points at the previous release unless same slot: re-render it
            if let Some(prev) = live_release(ctx.paths, name) {
                let _ = ctx.write_unit(old, &releases_dir(ctx.paths, name).join(&prev.id));
            }
            let _ = ctx.host.run(Prog::Systemctl, &["start", &old_unit]);
        }
        reason
    };
    ctx.systemctl(&["restart", &new_unit]).map_err(&restore_old)?;

    log.step("Health check");
    if ctx.spec.kind.is_web() {
        let port = ctx.app.port(new);
        let started = Instant::now();
        let mut last;
        loop {
            match http_ok(port, &ctx.app.health_path) {
                Ok(code) => {
                    log.line(&format!("GET {} -> {code} on port {port}", ctx.app.health_path));
                    break;
                }
                Err(e) => last = e,
            }
            if !unit_active(ctx.host, &new_unit) && started.elapsed() > Duration::from_secs(3) {
                return Err(restore_old(format!("the app stopped right after starting ({last}). Check the start command and the logs.")));
            }
            if started.elapsed() > HEALTH_TIMEOUT {
                return Err(restore_old(format!(
                    "the app did not answer on port {port} within {}s ({last}). It must listen on the PORT environment variable.",
                    HEALTH_TIMEOUT.as_secs()
                )));
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    } else {
        std::thread::sleep(Duration::from_secs(5));
        if !unit_active(ctx.host, &new_unit) {
            return Err(restore_old("the bot stopped within 5 seconds. Check the logs.".into()));
        }
        log.line("Running after 5 seconds");
    }

    log.step("Switch traffic");
    // prepare the current link before nginx moves, so a failure here still has the old version
    let cur = ctx.home().join("current");
    let tmp = ctx.home().join(".current.tmp");
    let _ = fs::remove_file(&tmp);
    if fs::symlink_metadata(&cur).map(|m| m.is_dir() && !m.file_type().is_symlink()).unwrap_or(false) {
        return Err(restore_old("current is a folder; remove it".into()));
    }
    if let Err(e) = std::os::unix::fs::symlink(format!("releases/{id}"), &tmp) {
        return Err(restore_old(format!("symlink: {e}")));
    }
    let _ = ctx.host.chown(&tmp, ctx.uid, ctx.gid);
    // nginx and site state change under the global lock
    let _g = lock.map(|l| l.blocking_lock());
    let mut spec = sites::load_specs(ctx.paths).into_iter().find(|s| &s.name == name).ok_or_else(|| {
        let _ = fs::remove_file(&tmp);
        restore_old("site was removed".into())
    })?;
    if let Some(a) = spec.app.as_mut() {
        a.active = new;
    }
    if spec.kind.is_web() {
        if let Err(e) = sites::apply_nginx_for(ctx.host, ctx.paths, &spec) {
            let _ = fs::remove_file(&tmp);
            return Err(restore_old(e));
        }
        log.line(&format!("Nginx now sends traffic to port {}", ctx.app.port(new)));
    }
    if let Err(e) = sites::save_spec(ctx.paths, &spec) {
        // nginx already points at the new slot; put it back before stopping that slot
        if ctx.spec.kind.is_web() {
            let _ = sites::apply_nginx_for(ctx.host, ctx.paths, ctx.spec);
        }
        let _ = fs::remove_file(&tmp);
        return Err(restore_old(e));
    }
    let _ = ctx.host.run(Prog::Systemctl, &["enable", "--quiet", &new_unit]);
    if had_live && new != old {
        let _ = ctx.host.run(Prog::Systemctl, &["disable", "--now", "--quiet", &old_unit]);
        log.line(&format!("Stopped slot {}", old.tag()));
    }
    // current -> live release. Traffic is already here, so a link error must not fail the deploy.
    if let Err(e) = fs::rename(&tmp, &cur) {
        log.line(&format!("could not update the current link: {e}"));
    }
    let mut list = load_releases(ctx.paths, name);
    for r in list.iter_mut() {
        r.live = r.id == id;
    }
    // traffic is already on this release; losing the bookkeeping write must not fail the deploy
    if let Err(e) = save_releases(ctx.paths, name, &list) {
        log.line(&format!("could not record the live release: {e}"));
    }
    sync_aux(ctx, id, log);
    Ok(())
}

/// Release id the `current` symlink points at, if it is one of ours.
fn current_release_id(paths: &Paths, name: &str) -> Option<String> {
    let target = fs::read_link(home(paths, name).join("current")).ok()?;
    let id = target.file_name()?.to_str()?;
    release_id(id).ok().map(|_| id.to_string())
}

/// True when this release is already what the site is serving, so a later
/// error must not delete its files. A unit that is merely starting does not count:
/// the live flag and the `current` link are set only after traffic has moved.
fn release_is_serving(paths: &Paths, name: &str, id: &str) -> bool {
    current_release_id(paths, name).as_deref() == Some(id) || load_releases(paths, name).iter().any(|r| r.id == id && r.live)
}

/// Remove old releases beyond the newest KEEP_RELEASES successful ones
/// (never the live one). Failed records have no files; they must not use up
/// the slots or the previous good release is deleted and cannot be restored.
fn prune(paths: &Paths, name: &str) {
    let mut list = load_releases(paths, name);
    list.sort_by(|a, b| b.id.cmp(&a.id));
    let mut kept_ok = 0;
    let mut kept_failed = 0;
    let mut out = Vec::new();
    for r in list {
        let keep = if r.live || r.state == ReleaseState::Running {
            true
        } else if r.state == ReleaseState::Ok {
            let keep = kept_ok < KEEP_RELEASES;
            if keep {
                kept_ok += 1;
            }
            keep
        } else {
            let keep = kept_failed < KEEP_RELEASES;
            if keep {
                kept_failed += 1;
            }
            keep
        };
        if keep {
            out.push(r);
        } else {
            let _ = fs::remove_dir_all(releases_dir(paths, name).join(&r.id));
            let _ = fs::remove_file(log_file(paths, name, &r.id));
        }
    }
    let _ = save_releases(paths, name, &out);
}

pub(crate) fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Check the upload, create the release record, and run the deploy in a
/// background thread. Called with the agent lock held.
pub fn start_deploy(agent: &Arc<Agent>, name: &str, upload: &str, commit: Option<nanopanel_core::git::CommitRef>) -> R<ReleaseInfo> {
    let paths = &agent.paths;
    let spec = deploy_spec(paths, name)?;
    if let Some(c) = &commit {
        c.validate().map_err(|e| e.to_string())?;
    }
    if upload.len() != 64 || !upload.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()) {
        return Err("invalid upload id".into());
    }
    let zip = paths.uploads.join(format!("{upload}.zip"));
    let m = fs::symlink_metadata(&zip).map_err(|_| "upload not found".to_string())?;
    if !m.is_file() {
        return Err("upload not found".into());
    }
    {
        let mut running = agent.deploys.lock().unwrap();
        if running.contains(name) {
            return Err("a deploy is already running for this project".into());
        }
        running.insert(name.to_string());
    }
    let mut ts = now();
    let mut id = sites::stamp(ts);
    let mut list = load_releases(paths, name);
    while list.iter().any(|r| r.id == id) || releases_dir(paths, name).join(&id).exists() {
        ts += 1;
        id = sites::stamp(ts);
    }
    let info = ReleaseInfo { id: id.clone(), created_at: ts, state: ReleaseState::Running, message: "Queued".into(), live: false, commit };
    list.insert(0, info.clone());
    if let Err(e) = fs::create_dir_all(&paths.deploy_logs).map_err(io("log dir")).and_then(|_| save_releases(paths, name, &list)) {
        agent.deploys.lock().unwrap().remove(name);
        return Err(e);
    }
    let _ = fs::set_permissions(&paths.deploy_logs, fs::Permissions::from_mode(0o700));
    let a = agent.clone();
    let n = name.to_string();
    std::thread::spawn(move || {
        let log = Log(log_file(&a.paths, &n, &id));
        log.line(&format!("Deploy {id} of {n}"));
        let res = if spec.kind == SiteKind::Laravel {
            crate::laravel_deploy::run(&a, &spec, &id, &zip, &log)
        } else if spec.kind == SiteKind::Static {
            crate::static_deploy::run(&a, &spec, &id, &zip, &log)
        } else {
            run_deploy(&a, &spec, &id, &zip, &log)
        };
        let _ = fs::remove_file(&zip);
        match &res {
            Ok(()) => {
                log.line("\nDeploy finished.");
                update_release(&a.paths, &n, &id, |r| {
                    r.state = ReleaseState::Ok;
                    r.message = "Live".into();
                });
                prune(&a.paths, &n);
            }
            Err(e) => {
                log.line(&format!("\nDeploy failed: {e}"));
                if release_is_serving(&a.paths, &n, &id) {
                    // traffic already moved; deleting the folder would take the site down
                    log.line("The new release is already in service; it was left in place.");
                    let mut list = load_releases(&a.paths, &n);
                    for r in list.iter_mut() {
                        if r.id == id {
                            r.state = ReleaseState::Ok;
                            r.message = "Live".into();
                        }
                        r.live = r.id == id;
                    }
                    let _ = save_releases(&a.paths, &n, &list);
                } else {
                    update_release(&a.paths, &n, &id, |r| {
                        r.state = ReleaseState::Failed;
                        r.message = e.clone();
                    });
                    // free the space; the log stays
                    let _ = fs::remove_dir_all(releases_dir(&a.paths, &n).join(&id));
                }
            }
        }
        a.deploys.lock().unwrap().remove(&n);
    });
    Ok(info)
}

fn dir_is_empty(p: &Path) -> R<bool> {
    Ok(fs::read_dir(p).map_err(io("read shared"))?.next().is_none())
}

pub(crate) fn is_real_dir(p: &Path) -> bool {
    matches!(fs::symlink_metadata(p), Ok(m) if m.is_dir() && !m.file_type().is_symlink())
}

/// Move `from` to `to`. Same-filesystem rename first; copy+delete if needed.
fn move_dir(from: &Path, to: &Path) -> R<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
            copy_dir_nofollow(from, to)?;
            fs::remove_dir_all(from).map_err(io("remove seeded folder"))
        }
        Err(e) => Err(format!("keep persistent folder: {e}")),
    }
}

fn refuse_bad_entries(dir: &Path) -> R<()> {
    for ent in fs::read_dir(dir).map_err(io("read release data"))? {
        let ent = ent.map_err(io("read release data"))?;
        let path = ent.path();
        let meta = fs::symlink_metadata(&path).map_err(io("stat release data"))?;
        let name = ent.file_name();
        if meta.file_type().is_symlink() {
            return Err(format!("refusing to keep symlink in data/ ({})", name.to_string_lossy()));
        } else if meta.is_dir() {
            refuse_bad_entries(&path)?;
        } else if !meta.is_file() {
            return Err(format!("refusing special file in data/ ({})", name.to_string_lossy()));
        }
    }
    Ok(())
}

/// Copy a directory tree without following symlinks (zip cannot plant links into shared/).
fn copy_dir_nofollow(from: &Path, to: &Path) -> R<()> {
    refuse_bad_entries(from)?;
    fs::create_dir_all(to).map_err(io("create shared data"))?;
    for ent in fs::read_dir(from).map_err(io("read release data"))? {
        let ent = ent.map_err(io("read release data"))?;
        let path = ent.path();
        let meta = fs::symlink_metadata(&path).map_err(io("stat release data"))?;
        let dest = to.join(ent.file_name());
        if meta.is_dir() {
            copy_dir_nofollow(&path, &dest)?;
        } else {
            fs::copy(&path, &dest).map_err(io("copy into shared data"))?;
        }
    }
    Ok(())
}

/// Drop whatever occupies `path` so a fresh symlink can be created.
fn clear_for_link(path: &Path, label: &str) -> R<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("stat {label}: {e}")),
        Ok(meta) if meta.file_type().is_symlink() || meta.is_file() => {
            fs::remove_file(path).map_err(|e| format!("remove old {label}: {e}"))
        }
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path).map_err(|e| format!("replace release {label}: {e}")),
        Ok(_) => Err(format!("{label} is a special file; remove it before deploying")),
    }
}

/// Replace `path` with a relative symlink via a temp name (same pattern as `current`).
fn atomic_symlink(link: &Path, path: &Path) -> R<()> {
    let tmp = path.with_file_name(format!(".{}.link.tmp", path.file_name().and_then(|s| s.to_str()).unwrap_or("persist")));
    let _ = fs::remove_file(&tmp);
    std::os::unix::fs::symlink(link, &tmp).map_err(io("link persistent folder"))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("link persistent folder: {e}")
    })
}

/// First seed goes through `shared/.<dir>.seeding` so a crash cannot leave a half-written `shared/data`.
fn seed_shared(from: &Path, shared: &Path, staging: &Path, dir: &str, log: &Log) -> R<()> {
    refuse_bad_entries(from)?;
    if staging.exists() {
        fs::remove_dir_all(staging).map_err(io("clear leftover seed"))?;
    }
    move_dir(from, staging)?;
    if is_real_dir(shared) {
        if !dir_is_empty(shared)? {
            // Lost the race to another deploy; keep the winner and drop the seed.
            let _ = fs::remove_dir_all(staging);
            log.line(&format!("Keeping existing shared/{dir}"));
            return Ok(());
        }
        fs::remove_dir(shared).map_err(io("clear empty shared data"))?;
    } else if let Ok(meta) = fs::symlink_metadata(shared) {
        if meta.file_type().is_symlink() || meta.is_file() {
            return Err(format!("shared/{dir} must be a folder"));
        }
    }
    fs::rename(staging, shared).map_err(|e| {
        let msg = format!("finish seeding shared/{dir}: {e}");
        // Leave staging in place for the next deploy to clean up / retry.
        msg
    })?;
    log.line(&format!("Seeded shared/{dir} from this release"));
    Ok(())
}

/// Keep `data/` (and other `PERSISTENT_DIRS`) in `shared/` across deploys.
/// First deploy: move the release folder into `shared` when it is empty.
/// Later deploys: the shared copy wins; the release only gets a symlink.
fn link_persistent(host: &dyn Host, paths: &Paths, name: &str, rel: &Path, uid: u32, gid: u32, log: &Log) -> R<()> {
    let shared_root = home(paths, name).join("shared");
    sites::mkdir(host, &shared_root, uid, gid, 0o750)?;
    for dir in PERSISTENT_DIRS {
        if dir.is_empty()
            || !dir.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
        {
            return Err(format!("invalid persistent folder name: {dir}"));
        }
        let shared = shared_root.join(dir);
        let staging = shared_root.join(format!(".{dir}.seeding"));
        // Resume after a crashed seed: promote leftover staging if shared is missing/empty.
        if is_real_dir(&staging) {
            if !is_real_dir(&shared) || dir_is_empty(&shared)? {
                if is_real_dir(&shared) {
                    let _ = fs::remove_dir(&shared);
                }
                fs::rename(&staging, &shared).map_err(io("recover seeded data"))?;
                log.line(&format!("Recovered shared/{dir} from a previous deploy"));
            } else {
                let _ = fs::remove_dir_all(&staging);
            }
        }
        if let Ok(meta) = fs::symlink_metadata(&shared) {
            if meta.file_type().is_symlink() {
                return Err(format!("shared/{dir} is a symlink; remove it before deploying"));
            }
            if meta.is_file() {
                return Err(format!("shared/{dir} is a file; it must be a folder"));
            }
        }
        let target = rel.join(dir);
        if let Ok(meta) = fs::symlink_metadata(&target) {
            if meta.file_type().is_symlink() {
                fs::remove_file(&target).map_err(io("remove old data link"))?;
            } else if meta.is_file() {
                return Err(format!("{dir} in the release must be a folder to keep across deploys"));
            } else if meta.is_dir() {
                let shared_ready = is_real_dir(&shared);
                let shared_empty = !shared_ready || dir_is_empty(&shared)?;
                if shared_empty {
                    seed_shared(&target, &shared, &staging, dir, log)?;
                } else {
                    fs::remove_dir_all(&target).map_err(io("replace release data"))?;
                    log.line(&format!("Keeping existing shared/{dir}"));
                }
            }
        }
        if !is_real_dir(&shared) {
            sites::mkdir(host, &shared, uid, gid, 0o750)?;
        }
        clear_for_link(&target, dir)?;
        let link = PathBuf::from("../../shared").join(dir);
        atomic_symlink(&link, &target)?;
        host.chown(&target, uid, gid).map_err(io("chown data link"))?;
        // Confirm the release path resolves into shared/ (catches a wrong relative link).
        let got = fs::canonicalize(&target).map_err(io("resolve data link"))?;
        let want = fs::canonicalize(&shared).map_err(io("resolve shared data"))?;
        if got != want {
            return Err(format!("persistent {dir}/ link points at {}, expected {}", got.display(), want.display()));
        }
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o750)).map_err(io("chmod shared data"))?;
        chown_tree(host, &shared, uid, gid)?;
        log.line(&format!("Persistent {dir}/ → shared/{dir}"));
    }
    Ok(())
}

fn run_deploy(agent: &Arc<Agent>, spec: &SiteSpec, id: &str, zip: &Path, log: &Log) -> R<()> {
    let (host, paths) = (agent.host.as_ref(), &agent.paths);
    let app = spec.app.as_ref().unwrap();
    let (uid, gid) = host.user_ids(&spec.linux_user()).ok_or("site user not found")?;
    let ctx = Ctx { host, paths, spec, app, uid, gid };
    let step = |s: &str| {
        log.step(s);
        update_release(paths, &spec.name, id, |r| r.message = s.to_string());
    };

    step("Unpack");
    let rels = releases_dir(paths, &spec.name);
    sites::mkdir(host, &rels, uid, gid, 0o750)?;
    let rel = rels.join(id);
    // unpack as root into a root-only folder, so a running app of this user
    // cannot swap folders for symlinks while root writes; hand over after
    sites::mkdir(host, &rel, 0, 0, 0o700)?;
    let bytes = unzip(host, zip, &rel, 0, 0)?;
    log.line(&format!("Unpacked {:.1} MB", bytes as f64 / 1e6));
    // an upload ships the finished program; a source build creates it later
    let builds_here = spec.kind == SiteKind::Rust && !app.build_cmd.trim().is_empty();
    if spec.kind == SiteKind::Rust && !builds_here {
        prepare_programs(app, &rel, log)?;
    }
    let dotenv = rel.join(".env");
    if fs::symlink_metadata(&dotenv).is_err() {
        std::os::unix::fs::symlink(env_file(paths, &spec.name), &dotenv).map_err(io("link .env"))?;
    } else {
        log.line("Note: the upload has its own .env; the panel's variables are still set for the process.");
    }
    link_persistent(host, paths, &spec.name, &rel, uid, gid, log)?;
    chown_tree(host, &rel, uid, gid)?;
    fs::set_permissions(&rel, fs::Permissions::from_mode(0o750)).map_err(io("chmod"))?;

    step("Runtime");
    if builds_here {
        prepare_rust_build(host, paths, spec, log)?;
    } else if spec.kind == SiteKind::Rust {
        log.line("Rust app: the compiled program is run as it is (no runtime to install)");
    } else {
    match app.node {
        Some(v) => {
            if !node_dir(paths, v).join("bin/node").exists() {
                log.line(&format!("Node.js {} is not installed yet; installing it", v.major()));
                install_node(host, paths, v, Some(&log.0))?;
            }
            log.line(&format!("Node.js {}", v.major()));
        }
        None => {
            if !host.exists(Prog::Python3) {
                return Err("python3 is not installed. Run: sudo apt-get install python3 python3-venv".into());
            }
            let words = vec![Prog::Python3.path().to_string(), "-m".into(), "venv".into(), ".venv".into()];
            log.line("$ python3 -m venv .venv");
            let ok = host
                .run_as(
                    &RunSpec {
                        uid,
                        gid,
                        home: ctx.home(),
                        cwd: rel.clone(),
                        argv: words,
                        env: vec![("PATH".into(), "/usr/local/bin:/usr/bin:/bin".into()), ("HOME".into(), ctx.home().to_string_lossy().into_owned())],
                        env_file: None,
                        memory_mb: 512,
                        cpu_percent: 100,
                        timeout_secs: 300,
                        read_only: vec![],
                        stdin: None,
                    },
                    &log.0,
                )
                .map_err(io("venv"))?;
            if !ok {
                return Err("could not create the Python virtualenv. Run: sudo apt-get install python3-venv".into());
            }
        }
    }
    }
    if !app.install_cmd.trim().is_empty() {
        step("Install");
        ctx.run(&app.install_cmd, &rel, log)?;
    }
    if !app.build_cmd.trim().is_empty() {
        step("Build");
        ctx.run(&app.build_cmd, &rel, log)?;
    }
    if builds_here {
        check_built_programs(app, &rel, log)?;
    }
    step("Start");
    activate(Some(&agent.lock), &ctx, id, log)
}

pub fn deploy_status(paths: &Paths, name: &str, id: &str) -> R<DeployProgress> {
    site::site_name(name).map_err(|e| e.to_string())?;
    release_id(id)?;
    let release = load_releases(paths, name).into_iter().find(|r| r.id == id).ok_or("release not found")?;
    Ok(DeployProgress { release, log: tail(&log_file(paths, name, id), LOG_TAIL) })
}

pub fn list_releases(paths: &Paths, name: &str) -> R<Vec<ReleaseInfo>> {
    deploy_spec(paths, name)?;
    let mut l = load_releases(paths, name);
    l.sort_by(|a, b| b.id.cmp(&a.id));
    Ok(l)
}

pub fn rollback(agent: &Arc<Agent>, name: &str, id: &str) -> R<String> {
    let paths = &agent.paths;
    release_id(id)?;
    let spec = deploy_spec(paths, name)?;
    if agent.deploys.lock().unwrap().contains(name) {
        return Err("a deploy is running; wait for it to finish".into());
    }
    let r = load_releases(paths, name).into_iter().find(|r| r.id == id).ok_or("release not found")?;
    if r.state != ReleaseState::Ok || !releases_dir(paths, name).join(id).is_dir() {
        return Err("only a successful release that is still kept can be restored".into());
    }
    if r.live {
        return Err("this release is already live".into());
    }
    if spec.kind == SiteKind::Laravel {
        return crate::laravel_deploy::rollback(agent, &spec, id);
    }
    if spec.kind == SiteKind::Static {
        return crate::static_deploy::rollback(agent, &spec, id);
    }
    let (uid, gid) = agent.host.user_ids(&spec.linux_user()).ok_or("site user not found")?;
    let app = spec.app.clone().unwrap();
    let ctx = Ctx { host: agent.host.as_ref(), paths, spec: &spec, app: &app, uid, gid };
    let log = Log(log_file(paths, name, id));
    log.line(&format!("\n==> Rollback to {id}"));
    activate(None, &ctx, id, &log)?;
    Ok(format!("Release {id} is live again."))
}

/// Delete one kept release for good: its folder and its deploy log. The live
/// release, a deploy in progress and the release `current` points to are refused.
pub fn delete_release(agent: &Arc<Agent>, name: &str, id: &str) -> R<String> {
    let paths = &agent.paths;
    release_id(id)?;
    deploy_spec(paths, name)?;
    // hold the deploy lock so no deploy or prune runs at the same time
    {
        let mut d = agent.deploys.lock().unwrap();
        if d.contains(name) {
            return Err("a deploy is running; wait for it to finish".into());
        }
        d.insert(name.to_string());
    }
    let r = (|| -> R<String> {
        let mut list = load_releases(paths, name);
        let r = list.iter().find(|r| r.id == id).ok_or("release not found")?;
        if r.live || release_is_serving(paths, name, id) {
            return Err("this release is live; restore another release first".into());
        }
        if r.state == ReleaseState::Running {
            return Err("this release is still deploying".into());
        }
        let dir = releases_dir(paths, name).join(id);
        match fs::symlink_metadata(&dir) {
            Ok(m) if m.is_dir() => fs::remove_dir_all(&dir).map_err(|e| format!("delete release: {e}"))?,
            Ok(_) => fs::remove_file(&dir).map_err(|e| format!("delete release: {e}"))?,
            Err(_) => {}
        }
        let _ = fs::remove_file(log_file(paths, name, id));
        list.retain(|r| r.id != id);
        save_releases(paths, name, &list)?;
        Ok(format!("Release {id} deleted."))
    })();
    agent.deploys.lock().unwrap().remove(name);
    r
}

pub fn control(host: &dyn Host, paths: &Paths, name: &str, action: AppAction) -> R<String> {
    let spec = app_spec(paths, name)?;
    if live_release(paths, name).is_none() {
        return Err("deploy the app first".into());
    }
    let unit = app::unit_name(name, spec.app.as_ref().unwrap().active);
    let args: &[&str] = match action {
        AppAction::Start => &["enable", "--now", "--quiet", &unit],
        AppAction::Stop => &["disable", "--now", "--quiet", &unit],
        AppAction::Restart => &["restart", &unit],
    };
    let o = host.run(Prog::Systemctl, args).map_err(io("systemctl"))?;
    if !o.ok {
        return Err(format!("systemctl failed: {}", o.stderr.trim()));
    }
    for (role, unit, _) in aux_roles(spec.app.as_ref().unwrap(), name) {
        if !aux_unit_path(paths, &unit).exists() {
            continue;
        }
        let wargs: &[&str] = match action {
            AppAction::Start => &["enable", "--now", "--quiet", &unit],
            AppAction::Stop => &["disable", "--now", "--quiet", &unit],
            AppAction::Restart => &["restart", &unit],
        };
        let o = host.run(Prog::Systemctl, wargs).map_err(io("systemctl"))?;
        if !o.ok {
            return Err(format!("the app was changed but the {role} failed: {}", o.stderr.trim()));
        }
    }
    Ok(match action {
        AppAction::Start => "Started.",
        AppAction::Stop => "Stopped. It stays stopped after a reboot until you start it.",
        AppAction::Restart => "Restarted.",
    }
    .into())
}

pub fn status(host: &dyn Host, paths: &Paths, name: &str) -> R<AppRunState> {
    let spec = app_spec(paths, name)?;
    let app = spec.app.as_ref().unwrap();
    let live = live_release(paths, name);
    if live.is_none() {
        return Ok(AppRunState { state: ServiceState::Inactive, release: None, port: None, memory: None, since: None, worker: None, scheduler: None });
    }
    let unit = app::unit_name(name, app.active);
    let o = host
        .run(Prog::Systemctl, &["show", "--timestamp=unix", "-p", "ActiveState", "-p", "MemoryCurrent", "-p", "ActiveEnterTimestamp", &unit])
        .map_err(io("systemctl"))?;
    let mut state = ServiceState::Unknown;
    let (mut memory, mut since) = (None, None);
    for line in o.stdout.lines() {
        match line.split_once('=') {
            Some(("ActiveState", v)) => {
                state = match v {
                    "active" | "reloading" => ServiceState::Active,
                    "inactive" | "deactivating" => ServiceState::Inactive,
                    "failed" => ServiceState::Failed,
                    "activating" => ServiceState::Activating,
                    _ => ServiceState::Unknown,
                }
            }
            Some(("MemoryCurrent", v)) => memory = v.parse().ok(),
            Some(("ActiveEnterTimestamp", v)) => since = v.trim_start_matches('@').parse().ok().filter(|t| *t > 0),
            _ => {}
        }
    }
    Ok(AppRunState {
        state,
        release: live.map(|r| r.id),
        port: spec.kind.is_web().then(|| app.active_port()),
        memory,
        since,
        worker: aux_unit_path(paths, &app::worker_unit_name(name)).exists().then(|| unit_state(host, &app::worker_unit_name(name))),
        scheduler: aux_unit_path(paths, &app::scheduler_unit_name(name)).exists().then(|| unit_state(host, &app::scheduler_unit_name(name))),
    })
}

pub fn logs(host: &dyn Host, paths: &Paths, name: &str, lines: u32) -> R<String> {
    app_spec(paths, name)?;
    let n = lines.clamp(10, 2000).to_string();
    let a = app::unit_name(name, Slot::A);
    let b = app::unit_name(name, Slot::B);
    let w = app::worker_unit_name(name);
    let s = app::scheduler_unit_name(name);
    let o = host
        .run(Prog::Journalctl, &["-u", &a, "-u", &b, "-u", &w, "-u", &s, "-n", &n, "--no-pager", "--quiet", "-o", "short-iso"])
        .map_err(io("journalctl"))?;
    let t = o.stdout;
    let max = 56 * 1024;
    Ok(if t.len() > max {
        let mut start = t.len() - max;
        while !t.is_char_boundary(start) {
            start += 1;
        }
        t[start..].to_string()
    } else {
        t
    })
}

/// After an agent restart, deploys that were running are marked failed.
pub fn recover_interrupted(paths: &Paths) {
    for spec in sites::load_specs(paths).into_iter().filter(|s| s.kind.is_app()) {
        let mut list = load_releases(paths, &spec.name);
        let mut changed = false;
        let mut promoted: Option<String> = None;
        for r in list.iter_mut().filter(|r| r.state == ReleaseState::Running) {
            let serving = r.live || current_release_id(paths, &spec.name).as_deref() == Some(r.id.as_str());
            if serving {
                r.state = ReleaseState::Ok;
                r.message = "Live".into();
                promoted = Some(r.id.clone());
            } else {
                r.state = ReleaseState::Failed;
                r.message = "interrupted (the agent restarted)".into();
                let _ = fs::remove_dir_all(releases_dir(paths, &spec.name).join(&r.id));
            }
            changed = true;
        }
        if let Some(id) = promoted {
            for r in list.iter_mut() {
                r.live = r.id == id;
            }
        }
        if changed {
            let _ = save_releases(paths, &spec.name, &list);
        }
    }
}

fn write_dropins(paths: &Paths, spec: &SiteSpec) -> R<()> {
    let text = spec.limits().render_dropin();
    let mut units = vec![app::unit_name(&spec.name, Slot::A), app::unit_name(&spec.name, Slot::B)];
    if let Some(a) = spec.app.as_ref() {
        units.extend(aux_roles(a, &spec.name).into_iter().filter(|(_, _, c)| !c.is_empty()).map(|(_, u, _)| u));
    }
    for unit in units {
        let f = paths.systemd_dir.join(format!("{unit}.d/50-limits.conf"));
        sites::write_atomic(&f, &text, 0o644)?;
    }
    Ok(())
}

/// Write the limits drop-ins and apply them to the running app at once.
pub fn apply_limits(host: &dyn Host, paths: &Paths, spec: &SiteSpec) -> R<()> {
    write_dropins(paths, spec)?;
    let o = host.run(Prog::Systemctl, &["daemon-reload"]).map_err(io("systemctl"))?;
    if !o.ok {
        return Err(format!("systemctl daemon-reload failed: {}", o.stderr.trim()));
    }
    if live_release(paths, &spec.name).is_some() {
        let unit = app::unit_name(&spec.name, spec.app.as_ref().map(|a| a.active).unwrap_or_default());
        if unit_active(host, &unit) {
            let props = spec.limits().systemd_properties();
            let mut args = vec!["set-property", "--runtime", unit.as_str()];
            args.extend(props.iter().map(String::as_str));
            let o = host.run(Prog::Systemctl, &args).map_err(io("systemctl"))?;
            if !o.ok {
                return Err(format!("could not apply the limits: {}", o.stderr.trim()));
            }
        }
    }
    Ok(())
}

/// Stop and remove the units of an app site (when the site is removed).
pub fn remove_units(host: &dyn Host, paths: &Paths, name: &str) {
    for slot in [Slot::A, Slot::B] {
        let unit = app::unit_name(name, slot);
        let _ = host.run(Prog::Systemctl, &["disable", "--now", "--quiet", &unit]);
        let _ = fs::remove_file(unit_path(paths, name, slot));
        let _ = fs::remove_dir_all(paths.systemd_dir.join(format!("{unit}.d")));
    }
    for wu in [app::worker_unit_name(name), app::scheduler_unit_name(name)] {
        let _ = host.run(Prog::Systemctl, &["disable", "--now", "--quiet", &wu]);
        let _ = fs::remove_file(aux_unit_path(paths, &wu));
        let _ = fs::remove_dir_all(paths.systemd_dir.join(format!("{wu}.d")));
    }
    let _ = host.run(Prog::Systemctl, &["daemon-reload"]);
    let _ = fs::remove_file(releases_file(paths, name));
    if let Ok(rd) = fs::read_dir(&paths.deploy_logs) {
        let prefix = format!("{name}-");
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with(&prefix) {
                let _ = fs::remove_file(e.path());
            }
        }
    }
}

/// Run the owner's admin command (for example a password reset script) in
/// the live release, as the site user, with the app's environment file.
pub(crate) fn run_admin_command(host: &dyn Host, paths: &Paths, spec: &SiteSpec, cmd: &str, extra_env: Vec<(String, String)>, stdin: String) -> R<(bool, String)> {
    let app = spec.app.as_ref().ok_or("this project is not an app")?;
    let cur = home(paths, &spec.name).join("current");
    if !cur.is_dir() {
        return Err("deploy the app first".into());
    }
    let words = app::command_words(cmd)?;
    let cur_real = fs::canonicalize(&cur).map_err(io("current release"))?;
    if !cur_real.starts_with(home(paths, &spec.name)) {
        return Err("the live release is outside the project folder".into());
    }
    let search = app::app_path(app, &cur_real.to_string_lossy(), &paths.runtimes.to_string_lossy());
    let argv = resolve(&words, &cur_real, &search)?;
    let mut env = vec![("PATH".to_string(), search), ("LANG".to_string(), "C.UTF-8".to_string())];
    env.extend(extra_env);
    let (uid, gid) = host.user_ids(&spec.linux_user()).ok_or("site user not found")?;
    fs::create_dir_all(&paths.deploy_logs).map_err(io("log dir"))?;
    let log = paths.deploy_logs.join(format!("admin-{}-{}.log", spec.name, std::process::id()));
    let _ = fs::remove_file(&log);
    let mut full_env = vec![("HOME".to_string(), home(paths, &spec.name).to_string_lossy().into_owned())];
    full_env.extend(env);
    let ok = host
        .run_as(
            &RunSpec {
                uid,
                gid,
                home: home(paths, &spec.name),
                cwd: cur_real,
                argv,
                env: full_env,
                env_file: Some(env_file(paths, &spec.name)),
                memory_mb: 512,
                cpu_percent: 100,
                timeout_secs: 120,
                read_only: vec![paths.runtimes.clone()],
                stdin: Some(stdin),
            },
            &log,
        )
        .map_err(io("run"))?;
    let out = fs::read_to_string(&log).unwrap_or_default();
    let _ = fs::remove_file(&log);
    let tail: String = out.chars().rev().take(4000).collect::<Vec<_>>().into_iter().rev().collect();
    Ok((ok, tail.trim().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_roundtrip() {
        let vars = vec![("A".to_string(), "x \"y\" \\z".to_string()), ("B".to_string(), String::new())];
        let text = app::render_env(&vars).unwrap();
        assert_eq!(parse_env(&text), vars);
    }

    #[test]
    fn release_ids() {
        assert!(release_id("20261209-101500").is_ok());
        assert!(release_id("../../etc/passwd").is_err());
        assert!(release_id("20261209_101500").is_err());
    }

    #[test]
    fn node_runtime_is_readable_by_app_users() {
        let d = tempfile::tempdir().unwrap();
        let paths = crate::testing::temp_paths(d.path(), false);
        let host = crate::testing::FakeHost::with_paths(false, &paths);
        // installed by an older agent: root-only
        let dir = node_dir(&paths, NodeVersion::V22);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(dir.join("bin/node"), "").unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let m = install_node(&host, &paths, NodeVersion::V22, None).unwrap();
        assert!(m.contains("already installed"), "{m}");
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o755);
    }

    #[test]
    fn persistent_data_survives_a_second_link() {
        let d = tempfile::tempdir().unwrap();
        let paths = crate::testing::temp_paths(d.path(), false);
        let host = crate::testing::FakeHost::with_paths(false, &paths);
        let name = "bot";
        let home = home(&paths, name);
        std::fs::create_dir_all(home.join("shared")).unwrap();
        let log = Log(d.path().join("link.log"));
        let r1 = home.join("releases/20260101-000001");
        std::fs::create_dir_all(r1.join("data")).unwrap();
        std::fs::write(r1.join("data/post.db"), b"v1").unwrap();
        link_persistent(&host, &paths, name, &r1, 1000, 1000, &log).unwrap();
        assert!(r1.join("data").symlink_metadata().unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read(home.join("shared/data/post.db")).unwrap(), b"v1");

        let r2 = home.join("releases/20260101-000002");
        std::fs::create_dir_all(r2.join("data")).unwrap();
        std::fs::write(r2.join("data/post.db"), b"fresh-from-zip").unwrap();
        link_persistent(&host, &paths, name, &r2, 1000, 1000, &log).unwrap();
        assert_eq!(std::fs::read(home.join("shared/data/post.db")).unwrap(), b"v1", "shared data must win on redeploy");
        assert_eq!(std::fs::read(r2.join("data/post.db")).unwrap(), b"v1");
    }

    #[test]
    fn persistent_data_creates_empty_shared_when_zip_has_none() {
        let d = tempfile::tempdir().unwrap();
        let paths = crate::testing::temp_paths(d.path(), false);
        let host = crate::testing::FakeHost::with_paths(false, &paths);
        let name = "bot";
        let home = home(&paths, name);
        std::fs::create_dir_all(home.join("shared")).unwrap();
        let rel = home.join("releases/20260101-000001");
        std::fs::create_dir_all(&rel).unwrap();
        let log = Log(d.path().join("link2.log"));
        link_persistent(&host, &paths, name, &rel, 1000, 1000, &log).unwrap();
        assert!(home.join("shared/data").is_dir());
        assert!(rel.join("data").symlink_metadata().unwrap().file_type().is_symlink());
    }

    #[test]
    fn persistent_data_rejects_file_and_nested_symlink() {
        let d = tempfile::tempdir().unwrap();
        let paths = crate::testing::temp_paths(d.path(), false);
        let host = crate::testing::FakeHost::with_paths(false, &paths);
        let name = "bot";
        let home = home(&paths, name);
        std::fs::create_dir_all(home.join("shared")).unwrap();
        let log = Log(d.path().join("link3.log"));
        let rel = home.join("releases/20260101-000001");
        std::fs::create_dir_all(&rel).unwrap();
        std::fs::write(rel.join("data"), b"not-a-dir").unwrap();
        assert!(link_persistent(&host, &paths, name, &rel, 1000, 1000, &log).unwrap_err().contains("folder"));

        let rel2 = home.join("releases/20260101-000002");
        std::fs::create_dir_all(rel2.join("data")).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", rel2.join("data/evil")).unwrap();
        assert!(link_persistent(&host, &paths, name, &rel2, 1000, 1000, &log).unwrap_err().contains("symlink"));
    }

    #[test]
    fn persistent_data_recovers_crashed_seed_and_is_idempotent() {
        let d = tempfile::tempdir().unwrap();
        let paths = crate::testing::temp_paths(d.path(), false);
        let host = crate::testing::FakeHost::with_paths(false, &paths);
        let name = "bot";
        let home = home(&paths, name);
        std::fs::create_dir_all(home.join("shared")).unwrap();
        let log = Log(d.path().join("link4.log"));

        // Simulate a crash after staging but before rename into shared/data.
        std::fs::create_dir_all(home.join("shared/.data.seeding")).unwrap();
        std::fs::write(home.join("shared/.data.seeding/bot.db"), b"recovered").unwrap();

        let rel = home.join("releases/20260101-000001");
        std::fs::create_dir_all(&rel).unwrap();
        link_persistent(&host, &paths, name, &rel, 1000, 1000, &log).unwrap();
        assert_eq!(std::fs::read(home.join("shared/data/bot.db")).unwrap(), b"recovered");
        assert!(!home.join("shared/.data.seeding").exists());
        assert!(rel.join("data").symlink_metadata().unwrap().file_type().is_symlink());

        // Same release again must keep working (re-link).
        link_persistent(&host, &paths, name, &rel, 1000, 1000, &log).unwrap();
        assert_eq!(std::fs::read(rel.join("data/bot.db")).unwrap(), b"recovered");
    }

    #[test]
    fn persistent_data_seeds_after_empty_shared_placeholder() {
        let d = tempfile::tempdir().unwrap();
        let paths = crate::testing::temp_paths(d.path(), false);
        let host = crate::testing::FakeHost::with_paths(false, &paths);
        let name = "bot";
        let home = home(&paths, name);
        std::fs::create_dir_all(home.join("shared/data")).unwrap();
        let log = Log(d.path().join("link5.log"));
        let rel = home.join("releases/20260101-000001");
        std::fs::create_dir_all(rel.join("data")).unwrap();
        std::fs::write(rel.join("data/bot.db"), b"seed").unwrap();
        link_persistent(&host, &paths, name, &rel, 1000, 1000, &log).unwrap();
        assert_eq!(std::fs::read(home.join("shared/data/bot.db")).unwrap(), b"seed");
        assert_eq!(std::fs::read(rel.join("data/bot.db")).unwrap(), b"seed");
    }

    #[test]
    fn failed_deploys_do_not_drop_rollback_releases() {
        let d = tempfile::tempdir().unwrap();
        let paths = crate::testing::temp_paths(d.path(), false);
        let name = "shop";
        let mk = |id: &str, state: ReleaseState, live: bool| ReleaseInfo {
            id: id.into(),
            created_at: 0,
            state,
            message: String::new(),
            live,
            commit: None,
        };
        let mut list = vec![
            mk("20260101-000007", ReleaseState::Ok, true),
            mk("20260101-000001", ReleaseState::Ok, false),
        ];
        for i in 2..=6 {
            list.push(mk(&format!("20260101-00000{i}"), ReleaseState::Failed, false));
        }
        for r in &list {
            std::fs::create_dir_all(releases_dir(&paths, name).join(&r.id)).unwrap();
        }
        save_releases(&paths, name, &list).unwrap();
        prune(&paths, name);
        assert!(releases_dir(&paths, name).join("20260101-000001").is_dir(), "previous good release was deleted");
        assert!(releases_dir(&paths, name).join("20260101-000007").is_dir());
        let kept = load_releases(&paths, name);
        assert!(kept.iter().any(|r| r.id == "20260101-000001" && r.state == ReleaseState::Ok));
        assert!(kept.iter().any(|r| r.state == ReleaseState::Failed));
    }
}
