//! Security page, root side: fail2ban settings and jails, the Nginx shield
//! (real visitor IP behind Cloudflare, rate limits, bad bots, banned IPs),
//! the WAF (ModSecurity + OWASP CRS, per site), SSH (port with automatic
//! rollback, password login, root's keys) and the events behind alerts.
//!
//! Settings live in /etc/nanopanel/security.json (root only). Every config
//! change is written, tested (`nginx -t`, `sshd -t`) and rolled back when
//! the test or the restart fails.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nanopanel_core::security::{
    self as sec, BruteForce, SecurityEvent, SecurityInfo, SecuritySettings, SshConf, SshKey, SshPending, SshStatus, WafMode, WafStatus, WebShield,
};
use nanopanel_core::site::SiteKind;
use nanopanel_core::system as sys;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::host::{Host, Prog};
use crate::sites::{nginx_test_and_reload, restore, snapshot, Paths, R};
use crate::system::{run_ok, write_conf};

/// How long a new SSH port waits for "Confirm" before the old port comes back.
pub const SSH_CONFIRM_SECS: u64 = 600;

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// True on the real server (not the test sandbox): checks that need a real
/// sshd or network only run here.
fn real(paths: &Paths) -> bool {
    paths.etc == Path::new("/etc")
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Store {
    #[serde(default)]
    settings: SecuritySettings,
    #[serde(default)]
    waf: BTreeMap<String, WafMode>,
    #[serde(default)]
    pending: Option<SshPending>,
}

fn store_path(paths: &Paths) -> PathBuf {
    paths.etc.join("nanopanel/security.json")
}

fn load(paths: &Paths) -> Store {
    fs::read_to_string(store_path(paths)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save(paths: &Paths, s: &Store) -> R<()> {
    let t = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    write_conf(&store_path(paths), &t, 0o600)
}

pub fn sec_dir(paths: &Paths) -> PathBuf {
    paths.nginx_conf_dir.parent().unwrap_or(&paths.etc).join("nanopanel-security")
}

fn http_conf(paths: &Paths) -> PathBuf {
    paths.nginx_conf_dir.join("00-nanopanel-security.conf")
}

fn shield_conf(paths: &Paths) -> PathBuf {
    sec_dir(paths).join("all/10-shield.conf")
}

fn waf_conf(paths: &Paths, name: &str) -> PathBuf {
    sec_dir(paths).join(format!("sites/{name}.conf"))
}

fn banned_json(paths: &Paths) -> PathBuf {
    sec_dir(paths).join("banned.json")
}

fn events_file(paths: &Paths) -> PathBuf {
    paths.deploy_logs.parent().unwrap_or(&paths.etc).join("security-events.jsonl")
}

fn agent_bin(paths: &Paths) -> String {
    paths.bin_dir.join("nanopanel-agent").to_string_lossy().into_owned()
}

/// Serializes the CLI (`f2b`, run by fail2ban) and the agent around the
/// banned list and the events file.
fn lock(paths: &Paths) -> Option<fs::File> {
    let d = sec_dir(paths);
    fs::create_dir_all(&d).ok()?;
    let f = fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(d.join(".lock")).ok()?;
    use std::os::fd::AsRawFd;
    (unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } == 0).then_some(f)
}

// ---------------- Nginx shield ----------------

fn banned_set(paths: &Paths) -> BTreeMap<String, BTreeSet<String>> {
    fs::read_to_string(banned_json(paths)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn write_banned(paths: &Paths, b: &BTreeMap<String, BTreeSet<String>>) -> R<()> {
    let d = sec_dir(paths);
    write_conf(&banned_json(paths), &serde_json::to_string(b).map_err(|e| e.to_string())?, 0o600)?;
    let ips: BTreeSet<String> = b.keys().cloned().collect();
    write_conf(&d.join("banned.list"), &sec::banned_list(&ips), 0o644)
}

/// The files every site config needs: written when missing or out of date.
pub fn ensure_nginx(paths: &Paths) -> R<()> {
    let w = load(paths).settings.web;
    let want = [(http_conf(paths), sec::nginx_http_conf(&w)), (shield_conf(paths), sec::nginx_site_rules(&w))];
    for (f, text) in want {
        if snapshot(&f).as_deref() != Some(text.as_str()) {
            write_conf(&f, &text, 0o644)?;
        }
    }
    if !sec_dir(paths).join("banned.list").exists() {
        write_banned(paths, &banned_set(paths))?;
    }
    fs::create_dir_all(sec_dir(paths).join("sites")).map_err(|e| format!("security folder: {e}"))?;
    Ok(())
}

/// Site configs written before the Security page have no security include,
/// so the shield and the WAF would skip them. Rewrite those (the same
/// render as any site save), test once, and put every file back on failure.
/// Returns how many sites were upgraded.
pub fn upgrade_sites(host: &dyn Host, paths: &Paths) -> R<usize> {
    let stale: Vec<_> = crate::sites::load_specs(paths)
        .into_iter()
        .filter(|s| s.kind.is_web() && !s.domains.is_empty())
        .filter(|s| snapshot(&paths.nginx_conf(&s.name)).is_some_and(|t| !t.contains(sec::NGINX_SEC_DIR)))
        .collect();
    if stale.is_empty() {
        return Ok(0);
    }
    crate::sites::ensure_common_nginx_pub(paths)?;
    let mut old = vec![];
    for s in &stale {
        let f = paths.nginx_conf(&s.name);
        old.push((f.clone(), snapshot(&f)));
        let paused = crate::traffic::is_paused(paths, &s.name);
        crate::sites::write_atomic(&f, &nanopanel_core::site::render_nginx_as(s, paused), 0o644)?;
    }
    if let Err(e) = nginx_test_and_reload(host) {
        for (f, o) in old {
            restore(&f, o);
        }
        let _ = nginx_test_and_reload(host);
        return Err(e);
    }
    Ok(stale.len())
}

pub fn set_web(host: &dyn Host, paths: &Paths, w: &WebShield) -> R<String> {
    w.validate().map_err(|e| e.to_string())?;
    let files = [http_conf(paths), shield_conf(paths)];
    let old: Vec<_> = files.iter().map(|f| snapshot(f)).collect();
    let mut st = load(paths);
    let prev = st.settings.web.clone();
    st.settings.web = w.clone();
    save(paths, &st)?;
    let r = ensure_nginx(paths).and_then(|_| nginx_test_and_reload(host));
    if let Err(e) = r {
        for (f, o) in files.iter().zip(old) {
            restore(f, o);
        }
        st.settings.web = prev;
        let _ = save(paths, &st);
        let _ = nginx_test_and_reload(host);
        return Err(e);
    }
    upgrade_sites(host, paths)?;
    Ok("Web protection saved.".into())
}

// ---------------- fail2ban ----------------

pub fn setup_fail2ban(host: &dyn Host, paths: &Paths, panel_port: u16, bf: Option<&BruteForce>) -> R<String> {
    if panel_port == 0 {
        return Err("bad panel port".into());
    }
    let mut st = load(paths);
    if let Some(bf) = bf {
        bf.validate().map_err(|e| e.to_string())?;
        st.settings.brute_force = bf.clone();
        save(paths, &st)?;
    }
    if !host.exists(Prog::Fail2banClient) {
        run_ok(host, Prog::AptGet, &["install", "-y", "-q", "fail2ban"], "install fail2ban")?;
    }
    write_fail2ban(paths, panel_port, &st.settings.brute_force)?;
    run_ok(host, Prog::Systemctl, &["enable", "fail2ban"], "enable fail2ban")?;
    run_ok(host, Prog::Systemctl, &["restart", "fail2ban"], "restart fail2ban")?;
    Ok("Brute-force protection is on: SSH, panel sign-ins, WordPress logins, floods and scanners.".into())
}

fn write_fail2ban(paths: &Paths, panel_port: u16, bf: &BruteForce) -> R<()> {
    let f = paths.etc.join("fail2ban");
    let ports = ssh_ports(paths);
    write_conf(&f.join("jail.d/nanopanel.local"), &sec::jail_conf(panel_port, &ports, bf), 0o644)?;
    write_conf(&f.join("filter.d/nanopanel.conf"), sec::PANEL_FILTER, 0o644)?;
    write_conf(&f.join("filter.d/nanopanel-wordpress.conf"), sec::WP_FILTER, 0o644)?;
    write_conf(&f.join("filter.d/nanopanel-flood.conf"), sec::FLOOD_FILTER, 0o644)?;
    write_conf(&f.join("filter.d/nanopanel-scan.conf"), sec::SCAN_FILTER, 0o644)?;
    write_conf(&f.join("action.d/nanopanel.conf"), &sec::notify_action(&agent_bin(paths)), 0o644)
}

/// After an SSH port change: the sshd jail watches the new ports. Only when
/// fail2ban was set up by the panel.
fn refresh_fail2ban(host: &dyn Host, paths: &Paths) {
    let jail = paths.etc.join("fail2ban/jail.d/nanopanel.local");
    let Ok(text) = fs::read_to_string(&jail) else { return };
    let panel_port = text
        .split("[nanopanel]")
        .nth(1)
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("port = ")?.trim().parse().ok()))
        .unwrap_or(8443);
    if write_fail2ban(paths, panel_port, &load(paths).settings.brute_force).is_ok() {
        let _ = host.run(Prog::Systemctl, &["try-restart", "fail2ban"]);
    }
}

/// `nanopanel-agent f2b ban|unban <jail> <ip>`, run by fail2ban as root.
pub fn f2b_cli(host: &dyn Host, paths: &Paths, args: &[String]) -> R<String> {
    let (op, jail, ip) = match args {
        [op, jail, ip] => (op.as_str(), jail.as_str(), ip.as_str()),
        _ => return Err("usage: nanopanel-agent f2b ban|unban <jail> <ip>".into()),
    };
    sys::jail_name(jail).map_err(|e| e.to_string())?;
    let ip: IpAddr = ip.parse().map_err(|_| "not an IP address".to_string())?;
    let _l = lock(paths);
    if op == "ban" {
        let ev = SecurityEvent::Ban { jail: jail.into(), ip: ip.to_string(), ts: now() };
        append_event(paths, &ev);
    } else if op != "unban" {
        return Err("ban or unban".into());
    }
    if !sec::WEB_JAILS.contains(&jail) {
        return Ok(format!("{op} {ip} ({jail})"));
    }
    let mut b = banned_set(paths);
    let before = b.clone();
    if op == "ban" {
        b.entry(ip.to_string()).or_default().insert(jail.into());
    } else if let Some(j) = b.get_mut(&ip.to_string()) {
        j.remove(jail);
        if j.is_empty() {
            b.remove(&ip.to_string());
        }
    }
    if b == before {
        return Ok(format!("{op} {ip} ({jail}): no change"));
    }
    let list = sec_dir(paths).join("banned.list");
    let old = snapshot(&list);
    write_banned(paths, &b)?;
    if let Err(e) = nginx_test_and_reload(host) {
        restore(&list, old);
        let _ = write_conf(&banned_json(paths), &serde_json::to_string(&before).unwrap_or_default(), 0o600);
        return Err(e);
    }
    Ok(format!("{op} {ip} ({jail}) in Nginx"))
}

fn append_event(paths: &Paths, ev: &SecurityEvent) {
    let f = events_file(paths);
    if let Some(d) = f.parent() {
        let _ = fs::create_dir_all(d);
    }
    // keep the file small if the panel is not reading it
    if fs::metadata(&f).map(|m| m.len() > 1_000_000).unwrap_or(false) {
        let _ = fs::remove_file(&f);
    }
    if let Ok(mut o) = fs::OpenOptions::new().create(true).append(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&f) {
        let _ = writeln!(o, "{}", serde_json::to_string(ev).unwrap_or_default());
    }
}

/// Last SSH login time read from the journal (microseconds).
static SSH_SEEN: Mutex<Option<u64>> = Mutex::new(None);

/// New bans (from the events file) and SSH logins (from the journal) since
/// the last call. The first call only marks where to start.
pub fn take_events(host: &dyn Host, paths: &Paths) -> Vec<SecurityEvent> {
    let mut out = vec![];
    if let Some(text) = tick(host, paths) {
        out.push(SecurityEvent::Notice { text, ts: now() });
    }
    {
        let _l = lock(paths);
        let f = events_file(paths);
        if let Ok(t) = fs::read_to_string(&f) {
            out.extend(t.lines().filter_map(|l| serde_json::from_str::<SecurityEvent>(l).ok()).take(500));
            let _ = fs::remove_file(&f);
        }
    }
    let mut seen = SSH_SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let since = match *seen {
        Some(us) => us,
        None => {
            *seen = Some(now() * 1_000_000);
            return out;
        }
    };
    let s = format!("@{}", since / 1_000_000);
    let Ok(o) = host.run(Prog::Journalctl, &["-t", "sshd", "-t", "sshd-session", "--since", &s, "-o", "json", "-q", "--no-pager"]) else { return out };
    let mut last = since;
    for l in o.stdout.lines().take(5000) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(l) else { continue };
        let ts: u64 = v["__REALTIME_TIMESTAMP"].as_str().and_then(|t| t.parse().ok()).unwrap_or(0);
        if ts <= since {
            continue;
        }
        last = last.max(ts);
        if let Some((user, ip, method)) = v["MESSAGE"].as_str().and_then(sec::parse_ssh_accept) {
            out.push(SecurityEvent::SshLogin { user, ip, method, ts: ts / 1_000_000 });
        }
    }
    *seen = Some(last);
    out
}

// ---------------- SSH ----------------

fn sshd_dropin(paths: &Paths) -> PathBuf {
    paths.etc.join("ssh/sshd_config.d/00-nanopanel.conf")
}

fn authorized_keys(paths: &Paths) -> PathBuf {
    paths.etc.parent().unwrap_or(Path::new("/")).join("root/.ssh/authorized_keys")
}

/// Ports sshd listens on: `sshd -T` on the server, else the config files.
pub fn ssh_ports(paths: &Paths) -> Vec<u16> {
    let c = sec::parse_sshd_conf(&fs::read_to_string(sshd_dropin(paths)).unwrap_or_default());
    if !c.ports.is_empty() {
        return c.ports;
    }
    vec![crate::system::ssh_port(paths)]
}

fn fingerprint(blob: &[u8]) -> String {
    format!("SHA256:{}", sec::b64_encode_nopad(&Sha256::digest(blob)))
}

/// Keys in root's authorized_keys (lines with options are listed too).
fn read_keys(paths: &Paths) -> Vec<(String, SshKey)> {
    let text = fs::read_to_string(authorized_keys(paths)).unwrap_or_default();
    let mut v = vec![];
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        // skip leading options (`from="..." ssh-ed25519 AAAA...`)
        let words: Vec<&str> = t.split_whitespace().collect();
        let Some(i) = words.iter().position(|w| w.starts_with("ssh-") || w.starts_with("ecdsa-") || w.starts_with("sk-")) else { continue };
        let Some(blob) = words.get(i + 1).and_then(|b| sec::b64_decode(b)) else { continue };
        let comment: String = words.get(i + 2..).map(|c| c.join(" ")).unwrap_or_default().chars().filter(|c| !c.is_control()).take(100).collect();
        v.push((line.to_string(), SshKey { kind: words[i].to_string(), comment, fingerprint: fingerprint(&blob) }));
    }
    v
}

pub fn ssh_status(host: &dyn Host, paths: &Paths) -> SshStatus {
    let (mut ports, mut pw, mut root) = (ssh_ports(paths), true, "prohibit-password".to_string());
    if real(paths) {
        if let Ok(o) = host.run(Prog::Sshd, &["-T"]) {
            if o.ok && o.stdout.contains("port ") {
                (ports, pw, root) = sec::parse_sshd_t(&o.stdout);
            }
        }
    } else if let Some(p) = sec::parse_sshd_conf(&fs::read_to_string(sshd_dropin(paths)).unwrap_or_default()).password_login {
        pw = p;
        if !p {
            root = "prohibit-password".into();
        }
    }
    SshStatus { ports, password_login: pw, root_login: root, keys: read_keys(paths).into_iter().map(|k| k.1).collect(), pending: load(paths).pending }
}

/// Write the sshd drop-in, test it, restart sshd; restore on any failure.
fn apply_sshd(host: &dyn Host, paths: &Paths, c: &SshConf) -> R<()> {
    let f = sshd_dropin(paths);
    let old = snapshot(&f);
    // a `Port` line in the main file would keep that port open too
    let main = paths.etc.join("ssh/sshd_config");
    let main_old = snapshot(&main);
    if !c.ports.is_empty() {
        if let Some(t) = &main_old {
            if t.lines().any(|l| l.trim_start().to_ascii_lowercase().starts_with("port ")) {
                let fixed: String = t
                    .lines()
                    .map(|l| if l.trim_start().to_ascii_lowercase().starts_with("port ") { format!("#{l}  # moved to sshd_config.d/00-nanopanel.conf\n") } else { format!("{l}\n") })
                    .collect();
                write_conf(&main, &fixed, 0o644)?;
            }
        }
    }
    let undo = |host: &dyn Host| {
        restore(&f, old.clone());
        restore(&main, main_old.clone());
        let _ = restart_sshd(host);
    };
    write_conf(&f, &sec::render_sshd(c), 0o644)?;
    let t = host.run(Prog::Sshd, &["-t"]).map_err(|e| format!("sshd -t: {e}"))?;
    if !t.ok {
        undo(host);
        return Err(format!("sshd rejected the change: {}", t.stderr.lines().next().unwrap_or("").chars().take(200).collect::<String>()));
    }
    if let Err(e) = restart_sshd(host) {
        undo(host);
        return Err(e);
    }
    Ok(())
}

/// Ubuntu 24.04 starts sshd from ssh.socket, whose ports come from
/// sshd_config through a generator: reload systemd, restart the socket.
/// Restarting ssh.service keeps open sessions (KillMode=process).
fn restart_sshd(host: &dyn Host) -> R<()> {
    let socket = host.run(Prog::Systemctl, &["is-active", "--quiet", "ssh.socket"]).map(|o| o.ok).unwrap_or(false);
    if socket {
        run_ok(host, Prog::Systemctl, &["daemon-reload"], "systemctl daemon-reload")?;
        run_ok(host, Prog::Systemctl, &["restart", "ssh.socket"], "restart ssh.socket")?;
        let _ = host.run(Prog::Systemctl, &["try-restart", "ssh.service"]);
    } else {
        run_ok(host, Prog::Systemctl, &["restart", "ssh.service"], "restart ssh")?;
    }
    Ok(())
}

/// sshd answers on `port` (its banner starts with "SSH-").
fn ssh_answers(port: u16) -> bool {
    let Ok(mut s) = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(3)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let mut b = [0u8; 4];
    s.read_exact(&mut b).is_ok() && &b == b"SSH-"
}

fn ufw_active(host: &dyn Host) -> bool {
    host.run(Prog::Ufw, &["status"]).map(|o| o.stdout.lines().any(|l| l.trim() == "Status: active")).unwrap_or(false)
}

/// Step 1: listen on the old and the new port, open the new one in the
/// firewall. The old port comes back by itself unless confirmed in time.
pub fn ssh_set_port(host: &dyn Host, paths: &Paths, port: u16, panel_port: u16) -> R<SshStatus> {
    sec::ssh_port_ok(port, panel_port).map_err(|e| e.to_string())?;
    let mut st = load(paths);
    if st.pending.is_some() {
        return Err("Confirm or cancel the port change you started first.".into());
    }
    let cur = ssh_status(host, paths).ports;
    if cur.contains(&port) {
        return Err(format!("SSH already listens on port {port}."));
    }
    let &[old] = cur.as_slice() else { return Err(format!("SSH listens on several ports ({cur:?}); set one port in sshd_config first.")) };
    if real(paths) && TcpListener::bind(("0.0.0.0", port)).is_err() {
        return Err(format!("Port {port} is already in use by another program."));
    }
    if ufw_active(host) {
        run_ok(host, Prog::Ufw, &["limit", &format!("{port}/tcp")], "open the new port")?;
    }
    let mut c = sec::parse_sshd_conf(&fs::read_to_string(sshd_dropin(paths)).unwrap_or_default());
    c.ports = vec![old, port];
    if let Err(e) = apply_sshd(host, paths, &c) {
        if ufw_active(host) {
            let _ = host.run(Prog::Ufw, &["delete", "limit", &format!("{port}/tcp")]);
        }
        return Err(e);
    }
    if real(paths) && !ssh_answers(port) {
        c.ports = vec![old];
        let _ = apply_sshd(host, paths, &c);
        return Err(format!("sshd did not answer on port {port}; nothing was changed."));
    }
    st.pending = Some(SshPending { old_port: old, new_port: port, deadline: now() + SSH_CONFIRM_SECS });
    save(paths, &st)?;
    refresh_fail2ban(host, paths);
    Ok(ssh_status(host, paths))
}

/// Step 2: keep only the new port.
pub fn ssh_confirm_port(host: &dyn Host, paths: &Paths) -> R<SshStatus> {
    let mut st = load(paths);
    let p = st.pending.clone().ok_or("No port change is waiting.")?;
    let mut c = sec::parse_sshd_conf(&fs::read_to_string(sshd_dropin(paths)).unwrap_or_default());
    c.ports = vec![p.new_port];
    apply_sshd(host, paths, &c)?;
    if ufw_active(host) {
        let _ = host.run(Prog::Ufw, &["delete", "limit", &format!("{}/tcp", p.old_port)]);
    }
    st.pending = None;
    save(paths, &st)?;
    refresh_fail2ban(host, paths);
    Ok(ssh_status(host, paths))
}

/// Cancel, or the time ran out: back to the old port only.
pub fn ssh_cancel_port(host: &dyn Host, paths: &Paths) -> R<SshStatus> {
    let mut st = load(paths);
    let p = st.pending.clone().ok_or("No port change is waiting.")?;
    let mut c = sec::parse_sshd_conf(&fs::read_to_string(sshd_dropin(paths)).unwrap_or_default());
    c.ports = if p.old_port == 22 && c.password_login.is_none() { vec![] } else { vec![p.old_port] };
    apply_sshd(host, paths, &c)?;
    if ufw_active(host) {
        let _ = host.run(Prog::Ufw, &["delete", "limit", &format!("{}/tcp", p.new_port)]);
    }
    st.pending = None;
    save(paths, &st)?;
    refresh_fail2ban(host, paths);
    Ok(ssh_status(host, paths))
}

/// Called often (every metrics sample) and at agent start: rolls back a
/// port change nobody confirmed. Returns a note when it did.
pub fn tick(host: &dyn Host, paths: &Paths) -> Option<String> {
    let p = load(paths).pending?;
    if now() < p.deadline {
        return None;
    }
    Some(match ssh_cancel_port(host, paths) {
        Ok(_) => format!("SSH port change to {} was not confirmed in time; SSH is back on port {}.", p.new_port, p.old_port),
        Err(e) => format!("SSH port rollback failed: {e}"),
    })
}

pub fn ssh_set_password(host: &dyn Host, paths: &Paths, enabled: bool) -> R<SshStatus> {
    if !enabled && read_keys(paths).is_empty() {
        return Err("Add an SSH key for root first: with password login off and no key, nobody could log in over SSH.".into());
    }
    let mut c = sec::parse_sshd_conf(&fs::read_to_string(sshd_dropin(paths)).unwrap_or_default());
    c.password_login = Some(enabled);
    apply_sshd(host, paths, &c)?;
    Ok(ssh_status(host, paths))
}

fn write_keys(paths: &Paths, lines: &[String]) -> R<()> {
    let f = authorized_keys(paths);
    if let Some(d) = f.parent() {
        if !d.exists() {
            fs::create_dir_all(d).map_err(|e| format!(".ssh folder: {e}"))?;
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(d, fs::Permissions::from_mode(0o700));
        }
    }
    let mut text = lines.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    write_conf(&f, &text, 0o600)
}

pub fn ssh_add_key(host: &dyn Host, paths: &Paths, key: &str) -> R<SshStatus> {
    let (kind, blob, comment) = sec::parse_public_key(key).map_err(|e| e.to_string())?;
    let fp = fingerprint(&blob);
    let keys = read_keys(paths);
    if keys.iter().any(|k| k.1.fingerprint == fp) {
        return Err("This key is already there.".into());
    }
    if keys.len() >= 50 {
        return Err("50 keys at most.".into());
    }
    let mut lines: Vec<String> = fs::read_to_string(authorized_keys(paths)).unwrap_or_default().lines().map(String::from).collect();
    let b64 = key.split_whitespace().nth(1).unwrap_or("");
    lines.push(format!("{kind} {b64} {comment}").trim_end().to_string());
    write_keys(paths, &lines)?;
    Ok(ssh_status(host, paths))
}

pub fn ssh_remove_key(host: &dyn Host, paths: &Paths, fp: &str) -> R<SshStatus> {
    let keys = read_keys(paths);
    if !keys.iter().any(|k| k.1.fingerprint == fp) {
        return Err("No such key.".into());
    }
    let left = keys.iter().filter(|k| k.1.fingerprint != fp).count();
    if left == 0 && !ssh_status(host, paths).password_login {
        return Err("This is the last key and password login is off: removing it would lock everyone out. Turn password login on first.".into());
    }
    let drop: BTreeSet<&str> = keys.iter().filter(|k| k.1.fingerprint == fp).map(|k| k.0.as_str()).collect();
    let lines: Vec<String> = fs::read_to_string(authorized_keys(paths)).unwrap_or_default().lines().filter(|l| !drop.contains(l)).map(String::from).collect();
    write_keys(paths, &lines)?;
    Ok(ssh_status(host, paths))
}

// ---------------- WAF ----------------

const WAF_PACKAGES: &[&str] = &["libnginx-mod-http-modsecurity", "modsecurity-crs"];

pub fn waf_status(paths: &Paths) -> WafStatus {
    let st = load(paths);
    WafStatus {
        installed: sec_dir(paths).join("modsec/detect.conf").exists() || sec_dir(paths).join("modsec/main.conf").exists(),
        sites: st.waf.into_iter().filter(|(_, m)| *m != WafMode::Off).collect(),
    }
}

fn install_waf(host: &dyn Host, paths: &Paths) -> R<()> {
    let mut args = vec!["install", "-y", "-q"];
    args.extend(WAF_PACKAGES);
    run_ok(host, Prog::AptGet, &args, "install ModSecurity")?;
    if real(paths) && !Path::new("/etc/modsecurity/crs/crs-setup.conf").exists() {
        return Err("The OWASP rule set did not install (/etc/modsecurity/crs/crs-setup.conf is missing).".into());
    }
    write_waf_rules(paths)
}

/// The four rules files (Watch/Block, plain/WordPress); also upgrades the
/// single main.conf of the first 0.3.2 build.
fn write_waf_rules(paths: &Paths) -> R<()> {
    let d = sec_dir(paths).join("modsec");
    for mode in [WafMode::Detect, WafMode::On] {
        for wp in [false, true] {
            let f = d.join(sec::modsec_file(mode, wp).unwrap());
            let text = sec::modsec_main(mode, wp);
            if snapshot(&f).as_deref() != Some(text.as_str()) {
                write_conf(&f, &text, 0o644)?;
            }
        }
    }
    Ok(())
}

pub fn set_waf(host: &dyn Host, paths: &Paths, name: &str, mode: WafMode) -> R<String> {
    nanopanel_core::site::site_name(name).map_err(|e| e.to_string())?;
    let spec = crate::sites::load_specs(paths).into_iter().find(|s| s.name == name).ok_or("project not found")?;
    if !spec.kind.is_web() || spec.domains.is_empty() {
        return Err("The WAF is for websites with a domain.".into());
    }
    if mode != WafMode::Off && !waf_status(paths).installed {
        install_waf(host, paths)?;
    }
    if waf_status(paths).installed {
        write_waf_rules(paths)?;
    }
    upgrade_sites(host, paths)?;
    let f = waf_conf(paths, name);
    let old = snapshot(&f);
    match sec::waf_site_conf(mode, spec.kind == SiteKind::Wordpress) {
        Some(t) => write_conf(&f, &t, 0o644)?,
        None => {
            let _ = fs::remove_file(&f);
        }
    }
    if let Err(e) = nginx_test_and_reload(host) {
        restore(&f, old);
        let _ = nginx_test_and_reload(host);
        return Err(e);
    }
    let mut st = load(paths);
    if mode == WafMode::Off {
        st.waf.remove(name);
    } else {
        st.waf.insert(name.to_string(), mode);
    }
    save(paths, &st)?;
    Ok(match mode {
        WafMode::Off => format!("WAF off for {name}."),
        WafMode::Detect => format!("WAF watching {name}: it logs attacks to /var/log/nginx/np-modsec-audit.log and blocks nothing yet."),
        WafMode::On => format!("WAF blocking attacks on {name}."),
    })
}

/// A deleted site leaves no WAF file or setting behind.
pub fn forget_site(_host: &dyn Host, paths: &Paths, name: &str) {
    let _ = fs::remove_file(waf_conf(paths, name));
    let mut st = load(paths);
    if st.waf.remove(name).is_some() {
        let _ = save(paths, &st);
    }
}

// ---------------- everything at once ----------------

pub fn status(host: &dyn Host, paths: &Paths) -> SecurityInfo {
    SecurityInfo { settings: load(paths).settings, ssh: ssh_status(host, paths), waf: waf_status(paths) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{temp_paths, FakeHost};

    fn setup() -> (tempfile::TempDir, Paths, FakeHost) {
        let d = tempfile::tempdir().unwrap();
        let p = temp_paths(d.path(), false);
        fs::create_dir_all(p.etc.join("ssh")).unwrap();
        fs::write(p.etc.join("ssh/sshd_config"), "Include /etc/ssh/sshd_config.d/*.conf\nPort 22\nPasswordAuthentication yes\n").unwrap();
        (d, p, FakeHost::default())
    }

    const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGyL9BjEn8bXHQ7c3EzTxkRZ8L8o4YvZ0sP4m1Yq2J9k me@laptop";

    #[test]
    fn web_shield_writes_and_rolls_back() {
        let (_d, p, h) = setup();
        let w = WebShield { cloudflare_real_ip: true, rate_limit: true, ..Default::default() };
        set_web(&h, &p, &w).unwrap();
        assert!(fs::read_to_string(http_conf(&p)).unwrap().contains("real_ip_header CF-Connecting-IP;"));
        assert!(fs::read_to_string(shield_conf(&p)).unwrap().contains("limit_req zone=np_req"));
        assert_eq!(status(&h, &p).settings.web, w);
        // nginx refuses: everything goes back
        *h.nginx_fails.lock().unwrap() = true;
        assert!(set_web(&h, &p, &WebShield::default()).is_err());
        assert!(fs::read_to_string(http_conf(&p)).unwrap().contains("real_ip_header"));
        assert_eq!(status(&h, &p).settings.web, w);
        assert!(set_web(&h, &p, &WebShield { requests_per_second: 0, ..w }).is_err());
    }

    #[test]
    fn old_site_configs_get_the_security_include() {
        let (_d, p, h) = setup();
        let spec = nanopanel_core::site::SiteSpec {
            name: "blog".into(),
            kind: SiteKind::Static,
            domains: vec!["blog.example.com".into()],
            www_redirect: false,
            php: None,
            upload_mb: 64,
            max_exec_secs: 60,
            php_memory_mb: 256,
            ssl: false,
            app: None,
            limits: None,
            container: None,
        };
        crate::sites::save_spec(&p, &spec).unwrap();
        fs::create_dir_all(&p.nginx_conf_dir).unwrap();
        let conf = p.nginx_conf("blog");
        fs::write(&conf, "server { listen 80; server_name blog.example.com; }\n").unwrap();
        // nginx refuses: the old config stays
        *h.nginx_fails.lock().unwrap() = true;
        assert!(upgrade_sites(&h, &p).is_err());
        assert!(!fs::read_to_string(&conf).unwrap().contains(sec::NGINX_SEC_DIR));
        *h.nginx_fails.lock().unwrap() = false;
        assert_eq!(upgrade_sites(&h, &p), Ok(1));
        let t = fs::read_to_string(&conf).unwrap();
        assert!(t.contains("nanopanel-security/all/*.conf") && t.contains("server_name blog.example.com"));
        assert!(http_conf(&p).exists());
        // already done: nothing to do
        assert_eq!(upgrade_sites(&h, &p), Ok(0));
    }

    #[test]
    fn fail2ban_jails_and_ban_cli() {
        let (_d, p, h) = setup();
        let bf = BruteForce { ban_minutes: 30, ..Default::default() };
        setup_fail2ban(&h, &p, 8443, Some(&bf)).unwrap();
        let j = fs::read_to_string(p.etc.join("fail2ban/jail.d/nanopanel.local")).unwrap();
        assert!(j.contains("bantime = 30m") && j.contains("[nanopanel-scan]"));
        assert!(fs::read_to_string(p.etc.join("fail2ban/action.d/nanopanel.conf")).unwrap().contains("f2b ban <name> <ip>"));
        ensure_nginx(&p).unwrap();
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        f2b_cli(&h, &p, &a(&["ban", "nanopanel-scan", "203.0.113.9"])).unwrap();
        f2b_cli(&h, &p, &a(&["ban", "sshd", "198.51.100.7"])).unwrap();
        let list = fs::read_to_string(sec_dir(&p).join("banned.list")).unwrap();
        assert!(list.contains("203.0.113.9 1;") && !list.contains("198.51.100.7"), "{list}");
        // both bans are events for alerts, read once
        let ev = take_events(&h, &p);
        assert_eq!(ev.len(), 2);
        assert!(take_events(&h, &p).is_empty());
        f2b_cli(&h, &p, &a(&["unban", "nanopanel-scan", "203.0.113.9"])).unwrap();
        assert!(!fs::read_to_string(sec_dir(&p).join("banned.list")).unwrap().contains("203.0.113.9"));
        assert!(f2b_cli(&h, &p, &a(&["ban", "nanopanel-scan", "1.2.3.4;id"])).is_err());
        assert!(f2b_cli(&h, &p, &a(&["ban", "../x", "1.2.3.4"])).is_err());
    }

    #[test]
    fn ssh_port_change_confirm_and_timeout() {
        let (_d, p, h) = setup();
        let s = ssh_set_port(&h, &p, 2222, 8443).unwrap();
        assert_eq!(s.ports, vec![22, 2222]);
        assert!(s.pending.is_some());
        // the main file's Port line is commented out, the drop-in has both
        assert!(fs::read_to_string(p.etc.join("ssh/sshd_config")).unwrap().contains("#Port 22"));
        assert!(ssh_set_port(&h, &p, 2200, 8443).is_err());
        let s = ssh_confirm_port(&h, &p).unwrap();
        assert_eq!((s.ports, s.pending), (vec![2222], None));
        // a change nobody confirms rolls back on its own
        ssh_set_port(&h, &p, 2200, 8443).unwrap();
        let mut st = load(&p);
        st.pending.as_mut().unwrap().deadline = 1;
        save(&p, &st).unwrap();
        assert!(tick(&h, &p).unwrap().contains("back on port 2222"));
        let s = ssh_status(&h, &p);
        assert_eq!((s.ports, s.pending), (vec![2222], None));
        assert!(tick(&h, &p).is_none());
        assert!(ssh_set_port(&h, &p, 8443, 8443).is_err());
        assert!(ssh_set_port(&h, &p, 3306, 8443).is_err());
    }

    #[test]
    fn password_login_needs_a_key() {
        let (_d, p, h) = setup();
        assert!(ssh_set_password(&h, &p, false).unwrap_err().contains("Add an SSH key"));
        let s = ssh_add_key(&h, &p, KEY).unwrap();
        assert_eq!(s.keys.len(), 1);
        assert_eq!(s.keys[0].comment, "me@laptop");
        assert!(s.keys[0].fingerprint.starts_with("SHA256:"));
        assert!(ssh_add_key(&h, &p, KEY).is_err());
        assert!(ssh_add_key(&h, &p, "command=\"x\" ssh-ed25519 AAAA").is_err());
        let s = ssh_set_password(&h, &p, false).unwrap();
        assert!(!s.password_login);
        assert!(fs::read_to_string(sshd_dropin(&p)).unwrap().contains("PasswordAuthentication no"));
        let fp = s.keys[0].fingerprint.clone();
        assert!(ssh_remove_key(&h, &p, &fp).unwrap_err().contains("last key"));
        ssh_set_password(&h, &p, true).unwrap();
        assert!(ssh_remove_key(&h, &p, &fp).unwrap().keys.is_empty());
        // the key line written back is the same key
        ssh_add_key(&h, &p, KEY).unwrap();
        assert_eq!(fs::read_to_string(authorized_keys(&p)).unwrap().trim(), KEY);
    }
}
