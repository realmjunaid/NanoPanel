//! A fake `Host` for tests: records commands, fakes users and service
//! tests, runs the real `tar`. Not used by the real agent.

use std::collections::{HashMap, HashSet};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::host::{spawn_io, CmdOut, Host, Input, Prog, RunSpec};
use crate::sites::Paths;

#[derive(Default)]
pub struct FakeHost {
    /// Simulate container project users (e2e sandbox): `np_*` users get
    /// their own uid even when the tests run as root, their systemd starts
    /// (a bus file appears), and `systemctl --user` keeps unit states.
    pub fake_containers: bool,
    pub user_units: Mutex<HashSet<String>>,
    pub run_dir: Mutex<Option<PathBuf>>,
    pub users: Mutex<HashSet<String>>,
    pub calls: Mutex<Vec<String>>,
    pub nginx_fails: Mutex<bool>,
    pub ols_fails: Mutex<bool>,
    pub certbot_fails: Mutex<bool>,
    pub ols: bool,
    /// Where fake certbot writes certificates.
    pub live: Mutex<Option<PathBuf>>,
    /// Fake systemd: unit files are read from here and run as plain processes.
    pub units_dir: Mutex<Option<PathBuf>>,
    pub journal_dir: Mutex<Option<PathBuf>>,
    pub children: Mutex<HashMap<String, Child>>,
    pub enabled: Mutex<HashSet<String>>,
    /// Programs under these folders are not run by `run_as` (fake lsphp).
    pub fake_prefixes: Mutex<Vec<PathBuf>>,
    /// stdin given to faked `run_as` calls, for assertions.
    pub stdins: Mutex<Vec<String>>,
    /// OpenLiteSpeed counts as installed while this file exists (e2e sandbox).
    pub ols_marker: Option<PathBuf>,
    /// chown is real for files here (the panel's uploads folder), a no-op elsewhere.
    pub real_chown_dir: Option<PathBuf>,
    /// Fake /proc/net: `lswsctrl stop` removes port 8088 listeners from its tcp file.
    pub proc_net: Mutex<Option<PathBuf>>,
    /// `lswsctrl stop` leaves the port 8088 listener in place (a stuck server).
    pub ols_socket_sticks: Mutex<bool>,
    /// Fake dpkg: installed package names, answered by `dpkg-query -W <glob>`.
    pub packages: Mutex<Vec<String>>,
    /// `pg_dumpall` fails.
    pub pg_dumpall_fails: Mutex<bool>,
    /// When systemd says OpenLiteSpeed last started (unix seconds); None: unknown.
    pub ols_started: Mutex<Option<u64>>,
    /// Fake PostgreSQL: Some(answers?) instead of a real local psql.
    pub pg_running: Mutex<Option<bool>>,
    /// systemd units whose start/restart fails.
    pub failing_units: Mutex<Vec<String>>,
    /// Running system units outside np-* (ClamAV): enable/disable --now, show.
    pub sys_units: Mutex<HashSet<String>>,
    /// Fake freshclam writes a signature file here.
    pub clamav_db: Mutex<Option<PathBuf>>,
    /// `systemctl <action> mariadb.service` runs this script with the action
    /// and our cnf (tests against a real MariaDB). Set from
    /// NANOPANEL_TEST_MARIADB_CTL.
    pub mariadb_ctl: Mutex<Option<PathBuf>>,
    pub mariadb_cnf: Mutex<Option<PathBuf>>,
    /// This statement in SQL from stdin is replaced by one that fails.
    pub mariadb_fail_on: Mutex<Option<String>>,
    /// Runs psql/pg_dump in a real test PostgreSQL and loads our conf there.
    /// Set from NANOPANEL_TEST_PG.
    pub pg_script: Mutex<Option<PathBuf>>,
    pub pg_conf_file: Mutex<Option<PathBuf>>,
    pub pg_fail_on: Mutex<Option<String>>,
    /// `apt-get install` of this package fails.
    pub apt_fails_on: Mutex<Option<String>>,
}

/// The standard antivirus test file; fake clamdscan reports files containing it.
pub const EICAR: &str = "X5O!P%@AP[4\\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*";

impl Drop for FakeHost {
    fn drop(&mut self) {
        for (_, mut c) in self.children.lock().unwrap().drain() {
            kill_tree(&mut c);
        }
    }
}

fn kill_tree(c: &mut Child) {
    // processes are started in their own group
    unsafe {
        libc::kill(-(c.id() as i32), libc::SIGTERM);
    }
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(3) {
        if let Ok(Some(_)) = c.try_wait() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    unsafe {
        libc::kill(-(c.id() as i32), libc::SIGKILL);
    }
    let _ = c.wait();
}

/// Undo systemd quoting of one ExecStart line.
fn unit_words(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut inq = false;
    let mut chars = line.chars().peekable();
    let mut in_word = false;
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                inq = !inq;
                in_word = true;
            }
            '\\' if inq => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            '$' if chars.peek() == Some(&'$') => {
                chars.next();
                cur.push('$');
            }
            '%' if chars.peek() == Some(&'%') => {
                chars.next();
                cur.push('%');
            }
            ' ' if !inq => {
                if in_word {
                    out.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            _ => {
                cur.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        out.push(cur);
    }
    out
}

impl FakeHost {
    pub fn new(ols: bool) -> FakeHost {
        let h = FakeHost::default();
        let mut h = h;
        h.ols = ols;
        h
    }
    pub fn with_paths(ols: bool, paths: &Paths) -> FakeHost {
        let h = FakeHost::new(ols);
        *h.live.lock().unwrap() = Some(paths.letsencrypt_live.clone());
        *h.units_dir.lock().unwrap() = Some(paths.systemd_dir.clone());
        *h.journal_dir.lock().unwrap() = Some(paths.deploy_logs.parent().unwrap().join("journal"));
        *h.fake_prefixes.lock().unwrap() = vec![paths.ols_root.clone()];
        *h.proc_net.lock().unwrap() = Some(paths.proc_net.clone());
        *h.run_dir.lock().unwrap() = Some(paths.run_dir.clone());
        *h.clamav_db.lock().unwrap() = Some(paths.clamav_db.clone());
        *h.mariadb_ctl.lock().unwrap() = std::env::var_os("NANOPANEL_TEST_MARIADB_CTL").map(PathBuf::from);
        *h.mariadb_cnf.lock().unwrap() = Some(paths.mariadb_conf.join("90-nanopanel.cnf"));
        *h.pg_script.lock().unwrap() = std::env::var_os("NANOPANEL_TEST_PG").map(PathBuf::from);
        *h.pg_conf_file.lock().unwrap() = Some(paths.pg_conf.join("16/main/conf.d/90-nanopanel.conf"));
        let mut h = h;
        h.real_chown_dir = Some(paths.uploads.clone());
        h
    }

    fn unit_alive(&self, unit: &str) -> bool {
        let mut ch = self.children.lock().unwrap();
        match ch.get_mut(unit) {
            Some(c) => matches!(c.try_wait(), Ok(None)),
            None => false,
        }
    }

    fn stop_unit(&self, unit: &str) {
        if let Some(mut c) = self.children.lock().unwrap().remove(unit) {
            kill_tree(&mut c);
        }
    }

    fn start_unit(&self, unit: &str) -> std::io::Result<bool> {
        if unit.ends_with(".timer") {
            // timers only fire on a real systemd; tests start the service directly
            return Ok(true);
        }
        self.stop_unit(unit);
        let dir = self.units_dir.lock().unwrap().clone().expect("FakeHost::with_paths");
        let text = std::fs::read_to_string(dir.join(unit))?;
        let mut env: Vec<(String, String)> = Vec::new();
        let mut cwd = PathBuf::from("/");
        let mut exec = Vec::new();
        for line in text.lines() {
            if let Some(v) = line.strip_prefix("Environment=") {
                if let Some((k, v)) = v.split_once('=') {
                    env.push((k.into(), v.into()));
                }
            } else if let Some(v) = line.strip_prefix("EnvironmentFile=") {
                let f = v.trim_start_matches('-');
                env.extend(crate::apps::parse_env(&std::fs::read_to_string(f).unwrap_or_default()));
            } else if let Some(v) = line.strip_prefix("WorkingDirectory=") {
                cwd = v.into();
            } else if let Some(v) = line.strip_prefix("ExecStart=") {
                exec = unit_words(v);
            }
        }
        let jdir = self.journal_dir.lock().unwrap().clone().unwrap();
        std::fs::create_dir_all(&jdir)?;
        let log = std::fs::OpenOptions::new().create(true).append(true).open(jdir.join(format!("{unit}.log")))?;
        use std::os::unix::process::CommandExt;
        let child = Command::new(&exec[0])
            .args(&exec[1..])
            .env_clear()
            .envs(env)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .process_group(0)
            .spawn()?;
        self.children.lock().unwrap().insert(unit.to_string(), child);
        Ok(true)
    }

    fn fake_systemctl(&self, args: &[&str]) -> std::io::Result<CmdOut> {
        let ok = |b: bool| Ok(CmdOut { ok: b, stdout: String::new(), stderr: if b { String::new() } else { "failed".into() } });
        let units: Vec<&str> = args.iter().copied().filter(|a| a.starts_with("np-")).collect();
        let now = args.contains(&"--now");
        match args.first().copied() {
            Some("restart") | Some("start") => {
                for u in &units {
                    if !self.start_unit(u)? {
                        return ok(false);
                    }
                }
                ok(true)
            }
            Some("stop") => {
                units.iter().for_each(|u| self.stop_unit(u));
                ok(true)
            }
            Some("enable") => {
                for u in &units {
                    self.enabled.lock().unwrap().insert(u.to_string());
                    if now && !self.unit_alive(u) {
                        self.start_unit(u)?;
                    }
                }
                ok(true)
            }
            Some("disable") => {
                for u in &units {
                    self.enabled.lock().unwrap().remove(*u);
                    if now {
                        self.stop_unit(u);
                    }
                }
                ok(true)
            }
            Some("is-active") => ok(units.first().map(|u| self.unit_alive(u)).unwrap_or(false)),
            Some("show") => {
                let u = units.first().copied().unwrap_or("");
                let alive = self.unit_alive(u);
                Ok(CmdOut {
                    ok: true,
                    stdout: format!("ActiveState={}\nMemoryCurrent={}\nActiveEnterTimestamp=\n", if alive { "active" } else { "inactive" }, if alive { "12345678" } else { "[not set]" }),
                    stderr: String::new(),
                })
            }
            _ => ok(true),
        }
    }

    fn fake_journal(&self, args: &[&str]) -> std::io::Result<CmdOut> {
        let Some(jdir) = self.journal_dir.lock().unwrap().clone() else {
            return Ok(CmdOut { ok: true, stdout: String::new(), stderr: String::new() });
        };
        let mut text = String::new();
        for w in args.windows(2).filter(|w| w[0] == "-u") {
            text += &std::fs::read_to_string(jdir.join(format!("{}.log", w[1]))).unwrap_or_default();
        }
        Ok(CmdOut { ok: true, stdout: text, stderr: String::new() })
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
    /// Runs the command directly as the current user, with a timeout.
    fn run_io(&self, prog: Prog, args: &[&str], input: Input, stdout: Option<&Path>) -> std::io::Result<CmdOut> {
        self.calls.lock().unwrap().push(format!("{prog:?} {}", args.join(" ")));
        match prog {
            Prog::Journalctl => {
                let o = self.fake_journal(args)?;
                if let Some(p) = stdout {
                    std::fs::write(p, &o.stdout)?;
                }
                Ok(o)
            }
            Prog::Setpriv if args.contains(&"/usr/bin/psql") && self.pg_running.lock().unwrap().is_some() => {
                let ok = self.pg_running.lock().unwrap().unwrap();
                Ok(CmdOut { ok, stdout: if ok { "16.4
".into() } else { String::new() }, stderr: if ok { String::new() } else { "psql: error: connection to server failed".into() } })
            }
            Prog::Setpriv if args.iter().any(|a| *a == "/usr/bin/pg_dumpall") => {
                let ok = !*self.pg_dumpall_fails.lock().unwrap();
                Ok(CmdOut { ok, stdout: String::new(), stderr: if ok { String::new() } else { "pg_dumpall: error: connection failed".into() } })
            }
            Prog::Setpriv if self.pg_script.lock().unwrap().is_some() && args.iter().any(|a| *a == "/usr/bin/psql" || *a == "/usr/bin/pg_dump") => {
                let script = self.pg_script.lock().unwrap().clone().unwrap();
                let script = script.to_string_lossy();
                let conf = self.pg_conf_file.lock().unwrap().clone().unwrap_or_default();
                let i = args.iter().position(|a| *a == "/usr/bin/psql" || *a == "/usr/bin/pg_dump").unwrap();
                let mut a = vec![args[i].trim_start_matches("/usr/bin/")];
                a.extend(&args[i + 1..]);
                let env = [("PATH", "/usr/bin:/bin"), ("LANG", "C.UTF-8")];
                let Input::Text(t) = input else { return spawn_io(&script, &a, input, stdout, &env) };
                if t.contains("pg_file_settings") || t.contains("pg_reload_conf") {
                    std::process::Command::new(&*script).arg("sync").arg(conf).output()?;
                }
                let t = match self.pg_fail_on.lock().unwrap().as_deref() {
                    Some(bad) => t.replace(bad, "SELECT no_such_function()"),
                    None => t.to_string(),
                };
                spawn_io(&script, &a, Input::Text(&t), stdout, &env)
            }
            // psql and pg_dump as another user (the tests run as root against a real local PostgreSQL)
            // pg_restore only turns an archive into SQL: the real one, also next to a test server
            Prog::Setpriv if args.iter().any(|a| *a == "/usr/bin/psql" || *a == "/usr/bin/pg_dump" || a.ends_with("/pg_restore")) => {
                spawn_io(prog.path(), args, input, stdout, &[("PATH", "/usr/bin:/bin"), ("LANG", "C.UTF-8")])
            }
            Prog::Openssl => spawn_io(prog.path(), args, input, stdout, &[("PATH", "/usr/bin:/bin")]),
            Prog::Mariadb | Prog::MariadbDump | Prog::Gzip | Prog::Sha512sum | Prog::Sha256sum | Prog::Curl => {
                let bad = self.mariadb_fail_on.lock().unwrap().clone();
                if let (Prog::Mariadb, Some(bad), Input::Text(t)) = (prog, bad, &input) {
                    let t = t.replace(&bad, "SET GLOBAL no_such_variable");
                    return spawn_io(prog.path(), args, Input::Text(&t), stdout, &[("PATH", "/usr/bin:/bin")]);
                }
                spawn_io(prog.path(), args, input, stdout, &[("PATH", "/usr/bin:/bin"), ("LANG", "C.UTF-8")])
            }
            _ => Ok(CmdOut { ok: true, ..Default::default() }),
        }
    }

    fn run_as(&self, spec: &RunSpec, log: &Path) -> std::io::Result<bool> {
        self.calls.lock().unwrap().push(format!("run_as {}", spec.argv.join(" ")));
        if let Some(t) = &spec.stdin {
            self.stdins.lock().unwrap().push(t.clone());
        }
        if self.fake_prefixes.lock().unwrap().iter().any(|p| spec.argv[0].starts_with(&*p.to_string_lossy())) {
            std::fs::OpenOptions::new().create(true).append(true).open(log)?;
            return Ok(true);
        }
        let f = std::fs::OpenOptions::new().create(true).append(true).open(log)?;
        let mut env = spec.env.clone();
        if let Some(ef) = &spec.env_file {
            env.extend(crate::apps::parse_env(&std::fs::read_to_string(ef).unwrap_or_default()));
        }
        use std::os::unix::process::CommandExt;
        let mut c = Command::new(&spec.argv[0])
            .args(&spec.argv[1..])
            .env_clear()
            .envs(env)
            .current_dir(&spec.cwd)
            .stdin(if spec.stdin.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(f.try_clone()?)
            .stderr(f)
            .process_group(0)
            .spawn()?;
        if let (Some(t), Some(mut si)) = (spec.stdin.clone(), c.stdin.take()) {
            use std::io::Write;
            std::thread::spawn(move || {
                let _ = si.write_all(t.as_bytes());
            });
        }
        let t = Instant::now();
        loop {
            if let Some(st) = c.try_wait()? {
                return Ok(st.success());
            }
            if t.elapsed() > Duration::from_secs(spec.timeout_secs) {
                kill_tree(&mut c);
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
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
            Prog::Systemctl if self.fake_containers && args.first() == Some(&"--user") => {
                let units: Vec<String> = args.iter().filter(|a| a.starts_with("np-")).map(|a| format!("{}:{a}", args[2])).collect();
                let mut set = self.user_units.lock().unwrap();
                match args.get(3).copied() {
                    Some("start") | Some("restart") => units.into_iter().for_each(|u| { set.insert(u); }),
                    Some("stop") => units.iter().for_each(|u| { set.remove(u); }),
                    Some("show") => {
                        let on = units.first().is_some_and(|u| set.contains(u));
                        return Ok(CmdOut { ok: true, stdout: format!("ActiveState={}\nSubState={}\nNRestarts=0\n", if on { "active" } else { "inactive" }, if on { "running" } else { "dead" }), stderr: String::new() });
                    }
                    _ => {}
                }
                ok(true)
            }
            Prog::Systemctl if self.fake_containers && args.len() == 2 && args[0] == "start" && args[1].starts_with("user@") => {
                if let (Some(dir), Some(uid)) = (self.run_dir.lock().unwrap().clone(), args[1].strip_prefix("user@").and_then(|u| u.strip_suffix(".service"))) {
                    let d = dir.join("user").join(uid);
                    std::fs::create_dir_all(&d)?;
                    std::fs::write(d.join("bus"), "")?;
                }
                ok(true)
            }
            Prog::Systemctl if self.fake_containers && args.first() == Some(&"is-active") && args.iter().any(|a| a.starts_with("podman.")) => ok(false),
            Prog::AptGet if args.first() == Some(&"install") && self.apt_fails_on.lock().unwrap().as_deref().is_some_and(|p| args.contains(&p)) => {
                Ok(CmdOut { ok: false, stdout: String::new(), stderr: "E: Unable to locate package".into() })
            }
            Prog::AptGet if self.fake_containers && args.first() == Some(&"install") => {
                let mut p = self.packages.lock().unwrap();
                for a in args.iter().skip(1).filter(|a| !a.starts_with('-')) {
                    if !p.iter().any(|x| x == a) {
                        p.push(a.to_string());
                    }
                }
                ok(true)
            }
            Prog::Systemctl if args.iter().any(|a| a.starts_with("np-")) => self.fake_systemctl(args),
            Prog::Systemctl if args.iter().any(|a| a.starts_with("clamav-")) => {
                let units: Vec<String> = args.iter().filter(|a| a.ends_with(".service")).map(|a| a.to_string()).collect();
                let now = args.contains(&"--now");
                let mut set = self.sys_units.lock().unwrap();
                match args.first().copied() {
                    Some("enable") if now => units.into_iter().for_each(|u| { set.insert(u); }),
                    Some("start") | Some("restart") => units.into_iter().for_each(|u| { set.insert(u); }),
                    Some("disable") if now => units.iter().for_each(|u| { set.remove(u); }),
                    Some("stop") => units.iter().for_each(|u| { set.remove(u); }),
                    Some("show") => {
                        let on = units.first().is_some_and(|u| set.contains(u));
                        return Ok(CmdOut { ok: true, stdout: format!("ActiveState={}\nMemoryCurrent={}\n", if on { "active" } else { "inactive" }, if on { "1048576000" } else { "[not set]" }), stderr: String::new() });
                    }
                    _ => {}
                }
                ok(true)
            }
            Prog::AptGet if args.first() == Some(&"install") && args.contains(&"clamav-daemon") => {
                let mut p = self.packages.lock().unwrap();
                for a in args.iter().skip(1).filter(|a| !a.starts_with('-')) {
                    if !p.iter().any(|x| x == a) {
                        p.push(a.to_string());
                    }
                }
                ok(true)
            }
            Prog::Freshclam => {
                if let Some(dir) = self.clamav_db.lock().unwrap().clone() {
                    std::fs::create_dir_all(&dir)?;
                    std::fs::write(dir.join("daily.cvd"), "ClamAV-VDB:14 Dec 2026 08-21 +0000:27484:2071234:90:x:y:z:1\0")?;
                }
                ok(true)
            }
            Prog::SystemdRun if args.contains(&"/usr/bin/clamdscan") => {
                fn walk(d: &Path, out: &mut String) {
                    let Ok(rd) = std::fs::read_dir(d) else { return };
                    for e in rd.flatten() {
                        let p = e.path();
                        let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
                        if m.is_dir() {
                            walk(&p, out);
                        } else if m.is_file() && std::fs::read_to_string(&p).is_ok_and(|t| t.contains("EICAR-STANDARD-ANTIVIRUS-TEST-FILE")) {
                            *out += &format!("{}: Eicar-Signature FOUND\n", p.display());
                        }
                    }
                }
                let mut out = String::new();
                walk(Path::new(args.last().copied().unwrap_or("")), &mut out);
                let found = out.lines().count();
                out += &format!("\n----------- SCAN SUMMARY -----------\nInfected files: {found}\nTotal errors: 0\n");
                Ok(CmdOut { ok: found == 0, stdout: out, stderr: String::new() })
            }
            Prog::Journalctl => self.fake_journal(args),
            Prog::Mariadb | Prog::MariadbDump | Prog::Gzip | Prog::Sha512sum => {
                let o = std::process::Command::new(prog.path()).args(args).output()?;
                Ok(CmdOut { ok: o.status.success(), stdout: String::from_utf8_lossy(&o.stdout).into(), stderr: String::from_utf8_lossy(&o.stderr).into() })
            }
            Prog::Curl | Prog::Sha256sum => {
                let o = std::process::Command::new(prog.path()).args(args).output()?;
                Ok(CmdOut { ok: o.status.success(), stdout: String::from_utf8_lossy(&o.stdout).into(), stderr: String::from_utf8_lossy(&o.stderr).into() })
            }
            Prog::Openlitespeed => ok(!*self.ols_fails.lock().unwrap()),
            Prog::DpkgQuery => {
                let pat = args.last().copied().unwrap_or("");
                // one `*` anywhere, like the dpkg globs the agent uses
                let hit = |n: &str| match pat.split_once('*') {
                    Some((pre, suf)) => n.len() >= pre.len() + suf.len() && n.starts_with(pre) && n.ends_with(suf),
                    None => n == pat,
                };
                let out: String = self.packages.lock().unwrap().iter().filter(|n| hit(n)).map(|n| format!("{n} installed
")).collect();
                Ok(CmdOut { ok: true, stdout: out, stderr: String::new() })
            }
            Prog::AptGet if args.first() == Some(&"purge") => {
                self.packages.lock().unwrap().retain(|n| !args[3..].contains(&n.as_str()));
                ok(true)
            }
            Prog::Systemctl if args.last().is_some_and(|u| self.failing_units.lock().unwrap().iter().any(|f| f == u)) => {
                Ok(CmdOut { ok: false, stdout: String::new(), stderr: "Job failed because the control process exited with error code.".into() })
            }
            Prog::Systemctl if args.len() == 2 && args[0] == "restart" && args[1].starts_with("postgresql@") && self.pg_script.lock().unwrap().is_some() => {
                let script = self.pg_script.lock().unwrap().clone().unwrap();
                let conf = self.pg_conf_file.lock().unwrap().clone().unwrap_or_default();
                let o = std::process::Command::new(script).arg(args[0]).arg(conf).output()?;
                Ok(CmdOut { ok: o.status.success(), stdout: String::new(), stderr: String::from_utf8_lossy(&o.stderr).into() })
            }
            Prog::Systemctl if args == ["restart", "mariadb.service"] && self.mariadb_ctl.lock().unwrap().is_some() => {
                let ctl = self.mariadb_ctl.lock().unwrap().clone().unwrap();
                let cnf = self.mariadb_cnf.lock().unwrap().clone().unwrap_or_default();
                let o = std::process::Command::new(ctl).arg(args[0]).arg(cnf).output()?;
                Ok(CmdOut { ok: o.status.success(), stdout: String::from_utf8_lossy(&o.stdout).into(), stderr: String::from_utf8_lossy(&o.stderr).into() })
            }
            Prog::Systemctl if args == ["restart", "lshttpd.service"] => {
                // a full restart closes OpenLiteSpeed's old 8088 and 7080 sockets
                if let (Some(dir), false) = (self.proc_net.lock().unwrap().clone(), *self.ols_socket_sticks.lock().unwrap()) {
                    for f in ["tcp", "tcp6"] {
                        if let Ok(t) = std::fs::read_to_string(dir.join(f)) {
                            let kept: String = t.lines().filter(|l| !l.contains(":1F98 ") && !l.contains(":1BA8 ")).map(|l| format!("{l}\n")).collect();
                            std::fs::write(dir.join(f), kept)?;
                        }
                    }
                }
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                *self.ols_started.lock().unwrap() = Some(now);
                ok(true)
            }
            Prog::Systemctl if args.first() == Some(&"show") && args.last() == Some(&"lshttpd.service") => {
                let out = self.ols_started.lock().unwrap().map(|t| format!("@{t}\n")).unwrap_or_default();
                Ok(CmdOut { ok: true, stdout: out, stderr: String::new() })
            }
            Prog::Certbot => self.fake_certbot(args),
            Prog::Openssl => {
                let o = std::process::Command::new("openssl").args(args).output()?;
                Ok(CmdOut { ok: o.status.success(), stdout: String::from_utf8_lossy(&o.stdout).into(), stderr: String::from_utf8_lossy(&o.stderr).into() })
            }
            Prog::Tar | Prog::Cp => {
                let o = std::process::Command::new(prog.path()).args(args).output()?;
                Ok(CmdOut { ok: o.status.success(), stdout: String::from_utf8_lossy(&o.stdout).into(), stderr: String::from_utf8_lossy(&o.stderr).into() })
            }
            _ => ok(true),
        }
    }
    fn run_env(&self, prog: Prog, args: &[&str], env: &[(String, String)]) -> std::io::Result<CmdOut> {
        self.calls.lock().unwrap().push(format!("{prog:?} {}", args.join(" ")));
        match prog {
            // the real rclone; tests use its local-folder backend
            Prog::Rclone => {
                let o = std::process::Command::new(prog.path()).args(args).env_clear().env("PATH", "/usr/bin:/bin").env("HOME", std::env::temp_dir()).envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str()))).output()?;
                Ok(CmdOut { ok: o.status.success(), stdout: String::from_utf8_lossy(&o.stdout).into(), stderr: String::from_utf8_lossy(&o.stderr).into() })
            }
            // the real redis-cli; the redis test starts its own server
            Prog::RedisCli => {
                let o = std::process::Command::new(prog.path()).args(args).env_clear().env("PATH", "/usr/bin:/bin").envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str()))).output()?;
                Ok(CmdOut { ok: o.status.success(), stdout: String::from_utf8_lossy(&o.stdout).into(), stderr: String::from_utf8_lossy(&o.stderr).into() })
            }
            _ => self.run(prog, args),
        }
    }
    fn user_ids(&self, user: &str) -> Option<(u32, u32)> {
        if user == "nobody" {
            // the PostgreSQL import runs as the real nobody user
            let c = std::ffi::CString::new(user).ok()?;
            let pw = unsafe { libc::getpwnam(c.as_ptr()) };
            return (!pw.is_null()).then(|| unsafe { ((*pw).pw_uid, (*pw).pw_gid) });
        }
        if self.fake_containers && user.starts_with("np_") && self.users.lock().unwrap().contains(user) && unsafe { libc::getuid() } == 0 {
            // a stable fake uid per user: container projects refuse uid 0
            let n = 61000 + user.bytes().fold(0u32, |a, b| (a.wrapping_mul(31).wrapping_add(b as u32)) % 4000);
            return Some((n, n));
        }
        self.users.lock().unwrap().contains(user).then(|| unsafe { (libc::getuid(), libc::getgid()) })
    }
    fn group_gid(&self, _: &str) -> Option<u32> {
        Some(unsafe { libc::getgid() })
    }
    fn fsop(&self, _uid: u32, _gid: u32, root: &Path, op: &nanopanel_core::files::FileOp, input: Input, stdout: Option<&Path>) -> std::io::Result<CmdOut> {
        self.calls.lock().unwrap().push(format!("fsop {}", serde_json::to_string(op).unwrap()));
        let mut inp: Box<dyn std::io::Read> = match input {
            Input::None => Box::new(std::io::empty()),
            Input::Text(t) => Box::new(std::io::Cursor::new(t.as_bytes().to_vec())),
            Input::File(p) => Box::new(std::fs::File::open(p)?),
            Input::Handle(f) => Box::new(f.try_clone()?),
        };
        let mut buf = Vec::new();
        let r = match stdout {
            Some(p) => {
                let mut f = std::fs::File::create(p)?;
                crate::fsops::execute(root, op, &mut inp, &mut f)
            }
            None => crate::fsops::execute(root, op, &mut inp, &mut buf),
        };
        Ok(CmdOut { ok: r.is_ok(), stdout: String::from_utf8_lossy(&buf).into_owned(), stderr: r.err().unwrap_or_default() })
    }
    fn chown(&self, p: &Path, uid: u32, gid: u32) -> std::io::Result<()> {
        let pg_import = p.file_name().is_some_and(|n| n == "pgpass") && p.parent().and_then(|d| d.file_name()).is_some_and(|n| n.to_string_lossy().starts_with("np-pgimport-"));
        if pg_import {
            return std::os::unix::fs::lchown(p, Some(uid), Some(gid));
        }
        match &self.real_chown_dir {
            Some(d) if p.starts_with(d) => std::os::unix::fs::lchown(p, Some(uid), Some(gid)),
            _ => Ok(()),
        }
    }
    fn exists(&self, p: Prog) -> bool {
        match p {
            Prog::Lswsctrl => self.ols || self.ols_marker.as_ref().is_some_and(|m| m.exists()),
            Prog::Python3 | Prog::Mariadb | Prog::MariadbDump => Path::new(p.path()).exists(),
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
        systemd_dir: p("systemd"),
        runtimes: p("runtimes"),
        uploads: p("uploads"),
        deploy_logs: p("log/deploys"),
        cgroup_root: p("cgroup"),
        mariadb_conf: p("mysql/conf.d"),
        pg_conf: p("postgresql"),
        nginx_logs: p("log/nginx"),
        etc: p("etc"),
        swapfile: p("swap.nanopanel"),
        run_dir: p("run"),
        bin_dir: p("bin"),
        update_dir: p("update"),
        proc_net: p("proc/net"),
        pg_data: p("pg_data"),
        cgroup_fs: p("sys/fs/cgroup"),
        proc_sys: p("proc/sys"),
        clamav_db: p("var/lib/clamav"),
        meminfo: p("proc/meminfo"),
        mariadb_slow_log: p("log/mysql/mariadb-slow.log"),
        pg_logs: p("log/postgresql"),
    };
    std::fs::create_dir_all(&paths.uploads).unwrap();
    std::fs::create_dir_all(&paths.home_root).unwrap();
    if ols {
        std::fs::create_dir_all(paths.ols_root.join("conf")).unwrap();
        std::fs::write(paths.ols_root.join("conf/httpd_config.conf"), "serverName test\n").unwrap();
        std::fs::create_dir_all(paths.ols_root.join("lsphp83/bin")).unwrap();
        std::fs::write(paths.ols_root.join("lsphp83/bin/lsphp"), "").unwrap();
    }
    paths
}

/// Test only: make the machine's own `node` look like every managed runtime.
pub fn link_system_node(paths: &Paths) {
    let Ok(o) = Command::new("sh").args(["-c", "command -v node"]).output() else { return };
    let bin = String::from_utf8_lossy(&o.stdout).trim().to_string();
    if bin.is_empty() {
        return;
    }
    let real = std::fs::canonicalize(&bin).unwrap_or_else(|_| PathBuf::from(&bin));
    let Some(prefix) = real.parent().and_then(|b| b.parent()) else { return };
    std::fs::create_dir_all(&paths.runtimes).unwrap();
    for v in nanopanel_core::app::NodeVersion::ALL {
        let d = paths.runtimes.join(v.dir_name());
        if std::fs::symlink_metadata(&d).is_err() {
            let _ = std::os::unix::fs::symlink(prefix, &d);
        }
    }
}
