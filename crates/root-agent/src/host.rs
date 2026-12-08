//! Everything the agent does to the operating system goes through `Host`,
//! so tests can swap in a fake. Programs are a fixed enum with absolute
//! paths; arguments are passed separately, never through a shell.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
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
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct CmdOut {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

pub trait Host: Send + Sync + 'static {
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

impl Host for RealHost {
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
