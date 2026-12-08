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
    pub certbot_fails: Mutex<bool>,
    pub ols: bool,
    /// Where fake certbot writes certificates.
    pub live: Mutex<Option<PathBuf>>,
}

impl FakeHost {
    pub fn new(ols: bool) -> FakeHost {
        FakeHost { ols, ..Default::default() }
    }
    pub fn with_paths(ols: bool, paths: &Paths) -> FakeHost {
        let h = FakeHost::new(ols);
        *h.live.lock().unwrap() = Some(paths.letsencrypt_live.clone());
        h
    }

    /// Fake `certbot certonly`: a real self-signed cert with the requested names.
    fn fake_certbot(&self, args: &[&str]) -> std::io::Result<CmdOut> {
        if args.first() == Some(&"delete") {
            return Ok(CmdOut { ok: true, ..Default::default() });
        }
        if *self.certbot_fails.lock().unwrap() {
            return Ok(CmdOut { ok: false, stdout: String::new(), stderr: "Type: unauthorized\nDetail: Invalid response from http://x/.well-known/acme-challenge/abc: 404".into() });
        }
        let pos = |flag: &str| args.iter().position(|a| *a == flag).map(|i| args[i + 1]);
        let name = pos("--cert-name").unwrap();
        let hosts: Vec<&str> = args.windows(2).filter(|w| w[0] == "-d").map(|w| w[1]).collect();
        let live = self.live.lock().unwrap().clone().expect("FakeHost::with_paths");
        let dir = live.join(name);
        std::fs::create_dir_all(&dir)?;
        let san = hosts.iter().map(|h| format!("DNS:{h}")).collect::<Vec<_>>().join(",");
        let o = std::process::Command::new("openssl")
            .args(["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-days", "90", "-subj"])
            .arg(format!("/CN={}", hosts[0]))
            .arg("-addext")
            .arg(format!("subjectAltName={san}"))
            .arg("-keyout")
            .arg(dir.join("privkey.pem"))
            .arg("-out")
            .arg(dir.join("fullchain.pem"))
            .output()?;
        Ok(CmdOut { ok: o.status.success(), stdout: String::new(), stderr: String::from_utf8_lossy(&o.stderr).into() })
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
            Prog::Certbot => self.fake_certbot(args),
            Prog::Openssl => {
                let o = std::process::Command::new("openssl").args(args).output()?;
                Ok(CmdOut { ok: o.status.success(), stdout: String::from_utf8_lossy(&o.stdout).into(), stderr: String::from_utf8_lossy(&o.stderr).into() })
            }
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
    let paths = Paths {
        nginx_conf_dir: p("nginx"),
        ols_root: p("lsws"),
        home_root: p("home"),
        backups: p("backups"),
        state: p("state"),
        letsencrypt_live: p("letsencrypt/live"),
        acme_webroot: p("acme"),
        cloudflare_ini: p("etc/cloudflare.ini"),
    };
    std::fs::create_dir_all(&paths.home_root).unwrap();
    if ols {
        std::fs::create_dir_all(paths.ols_root.join("conf")).unwrap();
        std::fs::write(paths.ols_root.join("conf/httpd_config.conf"), "serverName test\n").unwrap();
        std::fs::create_dir_all(paths.ols_root.join("lsphp83/bin")).unwrap();
        std::fs::write(paths.ols_root.join("lsphp83/bin/lsphp"), "").unwrap();
    }
    paths
}
