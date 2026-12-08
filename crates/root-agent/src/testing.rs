//! A fake `Host` for tests: records commands, fakes users and service
//! tests, runs the real `tar`. Not used by the real agent.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::host::{CmdOut, Host, Prog};
use crate::sites::Paths;

#[derive(Default)]
pub struct FakeHost {
    pub users: Mutex<HashSet<String>>,
    pub calls: Mutex<Vec<String>>,
    pub nginx_fails: Mutex<bool>,
    pub ols_fails: Mutex<bool>,
    pub ols: bool,
}

impl FakeHost {
    pub fn new(ols: bool) -> FakeHost {
        FakeHost { ols, ..Default::default() }
    }
}

impl Host for FakeHost {
    fn run(&self, prog: Prog, args: &[&str]) -> std::io::Result<CmdOut> {
        self.calls.lock().unwrap().push(format!("{prog:?} {}", args.join(" ")));
        let ok = |b: bool| {
            Ok(CmdOut { ok: b, stdout: String::new(), stderr: if b { String::new() } else { "simulated failure".into() } })
        };
        match prog {
            Prog::Useradd => {
                self.users.lock().unwrap().insert(args.last().unwrap().to_string());
                ok(true)
            }
            Prog::Userdel => {
                self.users.lock().unwrap().remove(args[0]);
                ok(true)
            }
            Prog::Nginx if args.contains(&"-t") => ok(!*self.nginx_fails.lock().unwrap()),
            Prog::Openlitespeed => ok(!*self.ols_fails.lock().unwrap()),
            Prog::Tar => {
                let o = std::process::Command::new("tar").args(args).output()?;
                Ok(CmdOut { ok: o.status.success(), stdout: String::new(), stderr: String::from_utf8_lossy(&o.stderr).into() })
            }
            _ => ok(true),
        }
    }
    fn user_ids(&self, user: &str) -> Option<(u32, u32)> {
        self.users.lock().unwrap().contains(user).then(|| unsafe { (libc::getuid(), libc::getgid()) })
    }
    fn group_gid(&self, _: &str) -> Option<u32> {
        Some(unsafe { libc::getgid() })
    }
    fn chown(&self, _: &Path, _: u32, _: u32) -> std::io::Result<()> {
        Ok(())
    }
    fn exists(&self, p: Prog) -> bool {
        match p {
            Prog::Lswsctrl => self.ols,
            _ => true,
        }
    }
}

/// Paths under `root`, with an OLS install (lsphp83) when `ols` is true.
pub fn temp_paths(root: &Path, ols: bool) -> Paths {
    let p = |x: &str| -> PathBuf { root.join(x) };
    let paths = Paths { nginx_conf_dir: p("nginx"), ols_root: p("lsws"), home_root: p("home"), backups: p("backups"), state: p("state") };
    std::fs::create_dir_all(&paths.home_root).unwrap();
    if ols {
        std::fs::create_dir_all(paths.ols_root.join("conf")).unwrap();
        std::fs::write(paths.ols_root.join("conf/httpd_config.conf"), "serverName test\n").unwrap();
        std::fs::create_dir_all(paths.ols_root.join("lsphp83/bin")).unwrap();
        std::fs::write(paths.ols_root.join("lsphp83/bin/lsphp"), "").unwrap();
    }
    paths
}
