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
    Mariadb,
    MariadbDump,
    Gzip,
    AptGet,
    DpkgQuery,
    Sha512sum,
    Setpriv,
    Rclone,
    Ufw,
    Fail2banClient,
    Fallocate,
    Mkswap,
    Swapon,
    Swapoff,
    Sysctl,
    UnattendedUpgrade,
    RedisCli,
    Cp,
    Bash,
    Loginctl,
    Usermod,
    Nft,
    ApparmorParser,
    Ip,
    Podman,
    Sshd,
    Freshclam,
    Clamdscan,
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
            Prog::Mariadb => "/usr/bin/mariadb",
            Prog::MariadbDump => "/usr/bin/mariadb-dump",
            Prog::Gzip => "/usr/bin/gzip",
            Prog::AptGet => "/usr/bin/apt-get",
            Prog::DpkgQuery => "/usr/bin/dpkg-query",
            Prog::Sha512sum => "/usr/bin/sha512sum",
            Prog::Setpriv => "/usr/bin/setpriv",
            Prog::Rclone => "/usr/bin/rclone",
            Prog::Ufw => "/usr/sbin/ufw",
            Prog::Fail2banClient => "/usr/bin/fail2ban-client",
            Prog::Fallocate => "/usr/bin/fallocate",
            Prog::Mkswap => "/usr/sbin/mkswap",
            Prog::Swapon => "/usr/sbin/swapon",
            Prog::Swapoff => "/usr/sbin/swapoff",
            Prog::Sysctl => "/usr/sbin/sysctl",
            Prog::UnattendedUpgrade => "/usr/bin/unattended-upgrade",
            Prog::RedisCli => "/usr/bin/redis-cli",
            Prog::Cp => "/usr/bin/cp",
            Prog::Bash => "/usr/bin/bash",
            Prog::Loginctl => "/usr/bin/loginctl",
            Prog::Usermod => "/usr/sbin/usermod",
            Prog::Nft => "/usr/sbin/nft",
            Prog::ApparmorParser => "/usr/sbin/apparmor_parser",
            Prog::Ip => "/usr/sbin/ip",
            Prog::Podman => "/usr/bin/podman",
            Prog::Sshd => "/usr/sbin/sshd",
            Prog::Freshclam => "/usr/bin/freshclam",
            Prog::Clamdscan => "/usr/bin/clamdscan",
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
    /// Text fed to the command's stdin (e.g. a password for `--prompt`).
    pub stdin: Option<String>,
}

/// Where a command's stdin comes from.
pub enum Input<'a> {
    None,
    Text(&'a str),
    File(&'a Path),
    /// An already opened file (opened with O_NOFOLLOW by the caller).
    Handle(&'a std::fs::File),
}

pub trait Host: Send + Sync + 'static {
    /// Like `run`, with stdin from text or a file and stdout optionally
    /// written to a file (for dumps and imports that do not fit in memory).
    fn run_io(&self, prog: Prog, args: &[&str], input: Input, stdout: Option<&Path>) -> std::io::Result<CmdOut>;
    /// Run `spec` as the site user, appending stdout and stderr to `log`.
    /// Returns whether it exited with success.
    fn run_as(&self, spec: &RunSpec, log: &Path) -> std::io::Result<bool>;
    fn run(&self, prog: Prog, args: &[&str]) -> std::io::Result<CmdOut>;
    /// `run` with extra environment variables (secrets that must not be
    /// seen in the process list).
    fn run_env(&self, prog: Prog, args: &[&str], env: &[(String, String)]) -> std::io::Result<CmdOut>;
    /// (uid, gid) of a user.
    fn user_ids(&self, user: &str) -> Option<(u32, u32)>;
    fn group_gid(&self, group: &str) -> Option<u32>;
    fn chown(&self, path: &Path, uid: u32, gid: u32) -> std::io::Result<()>;
    /// Run a file manager operation as uid/gid, confined below `root`.
    /// `input` feeds Write; output goes to `stdout` (a file) or into CmdOut.
    fn fsop(&self, uid: u32, gid: u32, root: &Path, op: &nanopanel_core::files::FileOp, input: Input, stdout: Option<&Path>) -> std::io::Result<CmdOut>;
    fn exists(&self, prog: Prog) -> bool {
        Path::new(prog.path()).exists()
    }
}

pub struct RealHost;

fn open_log(log: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().create(true).append(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(log)
}

/// Shared by RealHost and FakeHost: spawn with stdin/stdout plumbing.
pub fn spawn_io(path: &str, args: &[&str], input: Input, stdout: Option<&Path>, env: &[(&str, &str)]) -> std::io::Result<CmdOut> {
    use std::io::Write;
    use std::process::Stdio;
    let mut c = Command::new(path);
    c.args(args).env_clear();
    for (k, v) in env {
        c.env(k, v);
    }
    c.stdin(match input {
        Input::None => Stdio::null(),
        Input::Text(_) => Stdio::piped(),
        Input::File(f) => Stdio::from(std::fs::File::open(f)?),
        Input::Handle(f) => Stdio::from(f.try_clone()?),
    });
    match stdout {
        Some(p) => {
            use std::os::unix::fs::OpenOptionsExt;
            let f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(p)?;
            c.stdout(Stdio::from(f));
        }
        None => {
            c.stdout(Stdio::piped());
        }
    }
    c.stderr(Stdio::piped());
    let mut child = c.spawn()?;
    if let Input::Text(t) = input {
        let mut si = child.stdin.take().unwrap();
        let t = t.to_string();
        // write from a thread so a full stdout pipe cannot deadlock us
        std::thread::spawn(move || {
            let _ = si.write_all(t.as_bytes());
        });
    }
    let out = child.wait_with_output()?;
    Ok(CmdOut {
        ok: out.status.success(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

/// Package tools (apt, dpkg scripts, repository scripts) must create files
/// other users can read: apt's `_apt` user reads repository keys, services
/// read their config. The agent itself keeps UMask=0077.
pub fn uses_package_umask(prog: Prog) -> bool {
    matches!(prog, Prog::AptGet | Prog::Bash | Prog::UnattendedUpgrade)
}

fn package_umask(c: &mut Command, prog: Prog) {
    if uses_package_umask(prog) {
        use std::os::unix::process::CommandExt;
        // SAFETY: umask is async-signal-safe and touches only the child.
        unsafe {
            c.pre_exec(|| {
                libc::umask(0o022);
                Ok(())
            });
        }
    }
}

const SYS_ENV: [(&str, &str); 3] = [("PATH", "/usr/sbin:/usr/bin:/sbin:/bin"), ("LANG", "C.UTF-8"), ("DEBIAN_FRONTEND", "noninteractive")];

impl Host for RealHost {
    fn fsop(&self, uid: u32, gid: u32, root: &Path, op: &nanopanel_core::files::FileOp, input: Input, stdout: Option<&Path>) -> std::io::Result<CmdOut> {
        if uid == 0 {
            return Err(std::io::Error::other("file operations never run as root"));
        }
        let exe = std::env::current_exe()?;
        let op = serde_json::to_string(op).map_err(std::io::Error::other)?;
        let (u, g) = (format!("--reuid={uid}"), format!("--regid={gid}"));
        let root = root.to_string_lossy();
        let exe = exe.to_string_lossy();
        let args = [u.as_str(), g.as_str(), "--clear-groups", "--no-new-privs", &exe, "fsop", &root, &op];
        spawn_io(Prog::Setpriv.path(), &args, input, stdout, &[("PATH", "/usr/bin:/bin"), ("LANG", "C.UTF-8")])
    }
    fn run_io(&self, prog: Prog, args: &[&str], input: Input, stdout: Option<&Path>) -> std::io::Result<CmdOut> {
        spawn_io(prog.path(), args, input, stdout, &SYS_ENV)
    }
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
        let mut child = c
            .env_clear()
            .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
            .stdin(if spec.stdin.is_some() { std::process::Stdio::piped() } else { std::process::Stdio::null() })
            .stdout(f.try_clone()?)
            .stderr(f)
            .spawn()?;
        if let (Some(t), Some(mut si)) = (spec.stdin.clone(), child.stdin.take()) {
            use std::io::Write;
            std::thread::spawn(move || {
                let _ = si.write_all(t.as_bytes());
            });
        }
        Ok(child.wait()?.success())
    }

    fn run_env(&self, prog: Prog, args: &[&str], env: &[(String, String)]) -> std::io::Result<CmdOut> {
        let mut c = Command::new(prog.path());
        c.args(args).env_clear().envs(SYS_ENV).env("HOME", "/root").envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        package_umask(&mut c, prog);
        let out = c.output()?;
        Ok(CmdOut {
            ok: out.status.success(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }
    fn run(&self, prog: Prog, args: &[&str]) -> std::io::Result<CmdOut> {
        let mut c = Command::new(prog.path());
        c.args(args).env_clear().envs(SYS_ENV);
        package_umask(&mut c, prog);
        let out = c.output()?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_tools_run_with_umask_022() {
        // bash (repository scripts) and apt get 022, whatever the agent's
        // own mask (0077 in production), so apt's _apt user can read keys
        let o = RealHost.run(Prog::Bash, &["-c", "umask"]).unwrap();
        assert_eq!(o.stdout.trim(), "0022");
        assert!(uses_package_umask(Prog::AptGet) && !uses_package_umask(Prog::Tar));
    }
}
