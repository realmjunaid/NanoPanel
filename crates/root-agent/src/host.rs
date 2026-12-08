//! Everything the agent does to the operating system goes through `Host`,
//! so tests can swap in a fake. Programs are a fixed enum with absolute
//! paths; arguments are passed separately, never through a shell.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prog {
    Nginx,
    Systemctl,
    Useradd,
    Userdel,
    Pkill,
    Tar,
    Lswsctrl,
    Openlitespeed,
    Certbot,
    Openssl,
    SystemdRun,
    Journalctl,
    Curl,
    Sha256sum,
    Python3,
}

impl Prog {
    pub fn path(self) -> &'static str {
        match self {
            Prog::Nginx => "/usr/sbin/nginx",
            Prog::Systemctl => "/usr/bin/systemctl",
            Prog::Useradd => "/usr/sbin/useradd",
            Prog::Userdel => "/usr/sbin/userdel",
            Prog::Pkill => "/usr/bin/pkill",
            Prog::Tar => "/usr/bin/tar",
            Prog::Lswsctrl => "/usr/local/lsws/bin/lswsctrl",
            Prog::Openlitespeed => "/usr/local/lsws/bin/openlitespeed",
            Prog::Certbot => "/usr/bin/certbot",
            Prog::Openssl => "/usr/bin/openssl",
            Prog::SystemdRun => "/usr/bin/systemd-run",
            Prog::Journalctl => "/usr/bin/journalctl",
            Prog::Curl => "/usr/bin/curl",
            Prog::Sha256sum => "/usr/bin/sha256sum",
            Prog::Python3 => "/usr/bin/python3",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct CmdOut {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

/// A command run as a site user (install/build steps of a deploy).
#[derive(Debug, Clone)]
pub struct RunSpec {
    pub uid: u32,
    pub gid: u32,
    pub home: PathBuf,
    pub cwd: PathBuf,
    /// Absolute program path first.
    pub argv: Vec<String>,
    /// Non-secret variables only (they are visible in the process list).
    pub env: Vec<(String, String)>,
    /// Secrets come from here (the app's .env).
    pub env_file: Option<PathBuf>,
    pub memory_mb: u32,
    pub cpu_percent: u32,
    pub timeout_secs: u64,
    /// Read-only paths the command may use (runtimes).
    pub read_only: Vec<PathBuf>,
}

pub trait Host: Send + Sync + 'static {
    /// Run `spec` as the site user, appending stdout and stderr to `log`.
    /// Returns whether it exited with success.
    fn run_as(&self, spec: &RunSpec, log: &Path) -> std::io::Result<bool>;
    fn run(&self, prog: Prog, args: &[&str]) -> std::io::Result<CmdOut>;
    /// (uid, gid) of a user.
    fn user_ids(&self, user: &str) -> Option<(u32, u32)>;
    fn group_gid(&self, group: &str) -> Option<u32>;
    fn chown(&self, path: &Path, uid: u32, gid: u32) -> std::io::Result<()>;
    fn exists(&self, prog: Prog) -> bool {
        Path::new(prog.path()).exists()
    }
}

pub struct RealHost;

fn open_log(log: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(log)
}

impl Host for RealHost {
    fn run_as(&self, spec: &RunSpec, log: &Path) -> std::io::Result<bool> {
        let f = open_log(log)?;
        let mut c = Command::new(Prog::SystemdRun.path());
        c.args(["--quiet", "--wait", "--pipe", "--collect", "--service-type=exec"])
            .arg(format!("--uid={}", spec.uid))
            .arg(format!("--gid={}", spec.gid))
            .arg(format!("--property=WorkingDirectory={}", spec.cwd.display()))
            .arg(format!("--property=MemoryMax={}M", spec.memory_mb))
            .arg("--property=MemorySwapMax=0")
            .arg(format!("--property=CPUQuota={}%", spec.cpu_percent))
            .arg(format!("--property=RuntimeMaxSec={}", spec.timeout_secs))
            .arg("--property=TasksMax=512")
            .arg("--property=NoNewPrivileges=yes")
            .arg("--property=PrivateTmp=yes")
            .arg("--property=PrivateDevices=yes")
            .arg("--property=ProtectSystem=strict")
            .arg("--property=ProtectHome=tmpfs")
            .arg(format!("--property=BindPaths={}", spec.home.display()));
        for ro in &spec.read_only {
            if ro.exists() {
                c.arg(format!("--property=ReadOnlyPaths={}", ro.display()));
            }
        }
        if let Some(f) = &spec.env_file {
            c.arg(format!("--property=EnvironmentFile=-{}", f.display()));
        }
        for (k, v) in &spec.env {
            c.arg(format!("--setenv={k}={v}"));
        }
        c.arg("--").args(&spec.argv);
        let status = c
            .env_clear()
            .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
            .stdin(std::process::Stdio::null())
            .stdout(f.try_clone()?)
            .stderr(f)
            .status()?;
        Ok(status.success())
    }

    fn run(&self, prog: Prog, args: &[&str]) -> std::io::Result<CmdOut> {
        let out = Command::new(prog.path())
            .args(args)
            .env_clear()
            .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
            .env("LANG", "C.UTF-8")
            .output()?;
        Ok(CmdOut {
            ok: out.status.success(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }

    fn user_ids(&self, user: &str) -> Option<(u32, u32)> {
        crate::lookup_user(user)
    }

    fn group_gid(&self, group: &str) -> Option<u32> {
        let c = CString::new(group).ok()?;
        // SAFETY: getgrnam returns static storage or null.
        let g = unsafe { libc::getgrnam(c.as_ptr()) };
        if g.is_null() { None } else { Some(unsafe { (*g).gr_gid }) }
    }

    fn chown(&self, path: &Path, uid: u32, gid: u32) -> std::io::Result<()> {
        let c = CString::new(path.as_os_str().as_bytes()).map_err(std::io::Error::other)?;
        // lchown: never follow a symlink planted by a site user
        let rc = unsafe { libc::lchown(c.as_ptr(), uid, gid) };
        if rc == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
    }
}
