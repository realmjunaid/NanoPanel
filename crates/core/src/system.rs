//! Server housekeeping: firewall (UFW), fail2ban, swap, OS updates, journal
//! size. Types shared by the panel and the root agent, plus the parsers and
//! rule planning that can be tested without a server.

use std::collections::BTreeSet;
use std::net::IpAddr;

use serde::{Deserialize, Serialize};

use crate::validate::ValidationError;

fn other(m: &str) -> ValidationError {
    ValidationError::Other(m.into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Proto {
    Tcp,
    Udp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenPort {
    pub port: u16,
    pub proto: Proto,
    #[serde(default)]
    pub note: String,
}

/// What the firewall should allow in. Web (80, 443) and SSH are always open;
/// SSH is rate limited.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirewallConfig {
    pub panel_port: u16,
    /// Addresses or networks allowed to reach the panel port; empty = anyone.
    #[serde(default)]
    pub panel_from: Vec<String>,
    /// Allow everything that arrives over Tailscale.
    #[serde(default)]
    pub tailscale: bool,
    #[serde(default)]
    pub extra: Vec<OpenPort>,
}

/// `1.2.3.4`, `1.2.3.0/24`, `2001:db8::/32`
pub fn cidr(s: &str) -> Result<(), ValidationError> {
    let (ip, prefix) = match s.split_once('/') {
        Some((a, p)) => (a, Some(p)),
        None => (s, None),
    };
    let ip: IpAddr = ip.parse().map_err(|_| other(&format!("{s} is not an IP address or network")))?;
    if let Some(p) = prefix {
        let max = if ip.is_ipv4() { 32 } else { 128 };
        let p: u8 = p.parse().map_err(|_| other(&format!("{s} has a bad prefix")))?;
        if p > max || p < 8 {
            return Err(other(&format!("{s} has a bad prefix")));
        }
    }
    Ok(())
}

impl FirewallConfig {
    pub fn validate(&self, ssh_ports: &[u16]) -> Result<(), ValidationError> {
        if self.panel_port == 0 {
            return Err(other("bad panel port"));
        }
        if self.panel_from.len() > 20 || self.extra.len() > 20 {
            return Err(other("Too many rules (20 at most)."));
        }
        for c in &self.panel_from {
            cidr(c)?;
        }
        for p in &self.extra {
            if p.port == 0 || [80, 443, self.panel_port].contains(&p.port) || ssh_ports.contains(&p.port) {
                return Err(other(&format!("Port {} cannot be added here.", p.port)));
            }
            if p.note.len() > 60 || p.note.chars().any(|c| c.is_control()) {
                return Err(other("Note is too long."));
            }
        }
        Ok(())
    }

    /// Rules in the form `ufw show added` prints them.
    pub fn ufw_rules(&self, ssh_ports: &[u16]) -> Vec<String> {
        let mut r = vec!["ufw allow 80/tcp".to_string(), "ufw allow 443/tcp".to_string()];
        r.extend(ssh_ports.iter().map(|p| format!("ufw limit {p}/tcp")));
        if self.panel_from.is_empty() {
            r.push(format!("ufw allow {}/tcp", self.panel_port));
        } else {
            for c in &self.panel_from {
                r.push(format!("ufw allow from {c} to any port {} proto tcp", self.panel_port));
            }
        }
        if self.tailscale {
            r.push("ufw allow in on tailscale0".into());
        }
        for p in &self.extra {
            let proto = match p.proto {
                Proto::Tcp => "tcp",
                Proto::Udp => "udp",
            };
            r.push(format!("ufw allow {}/{proto}", p.port));
        }
        r
    }
}

/// Rules to add and to delete so that exactly `wanted` remain. Adds come
/// first, so SSH is never closed in between.
pub fn plan_ufw(show_added: &str, wanted: &[String]) -> (Vec<String>, Vec<String>) {
    let have: BTreeSet<String> = show_added.lines().map(str::trim).filter(|l| l.starts_with("ufw ")).map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect();
    let want: BTreeSet<String> = wanted.iter().cloned().collect();
    let add = wanted.iter().filter(|r| !have.contains(*r)).cloned().collect();
    let del = have.iter().filter(|r| !want.contains(*r)).cloned().collect();
    (add, del)
}

/// SSH port from sshd_config text (first `Port`), 22 by default.
pub fn ssh_port(sshd_config: &str) -> u16 {
    sshd_config
        .lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .find_map(|l| {
            let mut it = l.split_whitespace();
            (it.next()?.eq_ignore_ascii_case("port")).then(|| it.next()?.parse().ok()).flatten()
        })
        .unwrap_or(22)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirewallStatus {
    pub installed: bool,
    pub active: bool,
    pub ssh_port: u16,
    /// As `ufw show added` lists them.
    pub rules: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Jail {
    pub name: String,
    pub currently_failed: u64,
    pub total_banned: u64,
    pub banned: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fail2banStatus {
    pub installed: bool,
    pub running: bool,
    pub jails: Vec<Jail>,
}

/// `fail2ban-client status` -> jail names.
pub fn parse_jail_list(s: &str) -> Vec<String> {
    s.lines()
        .find_map(|l| l.split_once("Jail list:").map(|x| x.1))
        .map(|v| v.split(',').map(|j| j.trim().to_string()).filter(|j| !j.is_empty()).collect())
        .unwrap_or_default()
}

/// `fail2ban-client status <jail>`
pub fn parse_jail(name: &str, s: &str) -> Jail {
    let val = |key: &str| s.lines().find_map(|l| l.split_once(key).map(|x| x.1.trim().to_string()));
    Jail {
        name: name.into(),
        currently_failed: val("Currently failed:").and_then(|v| v.parse().ok()).unwrap_or(0),
        total_banned: val("Total banned:").and_then(|v| v.parse().ok()).unwrap_or(0),
        banned: val("Banned IP list:").map(|v| v.split_whitespace().filter(|x| x.parse::<IpAddr>().is_ok()).map(String::from).collect()).unwrap_or_default(),
    }
}

pub fn jail_name(s: &str) -> Result<(), ValidationError> {
    if s.is_empty() || s.len() > 40 || !s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(other("bad jail name"));
    }
    Ok(())
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwapStatus {
    pub total_bytes: u64,
    pub used_bytes: u64,
    /// Size of the swap file NanoPanel manages, when it is on.
    pub panel_swap_bytes: Option<u64>,
    /// Other swap devices or files (made outside the panel).
    pub other: Vec<String>,
    pub swappiness: u32,
    pub disk_free_bytes: u64,
}

/// /proc/swaps -> (name, size bytes, used bytes)
pub fn parse_swaps(s: &str) -> Vec<(String, u64, u64)> {
    s.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            Some((f.first()?.to_string(), f.get(2)?.parse::<u64>().ok()? * 1024, f.get(3)?.parse::<u64>().ok()? * 1024))
        })
        .collect()
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdatesStatus {
    pub auto_enabled: bool,
    pub unattended_installed: bool,
    pub pending: u32,
    pub security: u32,
    /// Up to 100 package names, security ones first.
    pub packages: Vec<String>,
    pub reboot_required: bool,
    pub reboot_packages: Vec<String>,
    /// When the package lists were last refreshed.
    pub checked_at: Option<i64>,
}

/// `apt-get -s upgrade` -> (all, security, names)
pub fn parse_apt_sim(s: &str) -> (u32, u32, Vec<String>) {
    let mut sec = vec![];
    let mut rest = vec![];
    for l in s.lines().filter(|l| l.starts_with("Inst ")) {
        let name = l.split_whitespace().nth(1).unwrap_or("").to_string();
        if l.contains("-security") {
            sec.push(name);
        } else {
            rest.push(name);
        }
    }
    let (n, s_n) = ((sec.len() + rest.len()) as u32, sec.len() as u32);
    sec.extend(rest);
    sec.truncate(100);
    (n, s_n, sec)
}

/// Contents of /etc/apt/apt.conf.d/20auto-upgrades.
pub fn auto_upgrades_conf(on: bool) -> String {
    let v = if on { 1 } else { 0 };
    format!("// Managed by NanoPanel\nAPT::Periodic::Update-Package-Lists \"1\";\nAPT::Periodic::Unattended-Upgrade \"{v}\";\n")
}

pub fn auto_upgrades_on(conf: &str) -> bool {
    conf.lines().any(|l| {
        let l = l.trim();
        !l.starts_with("//") && l.starts_with("APT::Periodic::Unattended-Upgrade") && l.contains("\"1\"")
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalStatus {
    pub disk_bytes: u64,
    /// Limit set by NanoPanel (SystemMaxUse), in MB.
    pub max_mb: Option<u32>,
}

/// "Archived and active journals take up 56.0M in the file system."
pub fn parse_journal_usage(s: &str) -> u64 {
    let Some(rest) = s.split("take up ").nth(1) else { return 0 };
    let tok = rest.split_whitespace().next().unwrap_or("");
    let (num, unit) = tok.split_at(tok.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(tok.len()));
    let n: f64 = num.parse().unwrap_or(0.0);
    let m = match unit {
        "K" => 1024.0,
        "M" => 1024.0 * 1024.0,
        "G" => 1024.0 * 1024.0 * 1024.0,
        "T" => 1024f64.powi(4),
        _ => 1.0,
    };
    (n * m) as u64
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceAction {
    Restart,
    Reload,
    /// Enable and start (stays on after a reboot).
    Start,
    /// Stop and disable (stays off after a reboot).
    Stop,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> FirewallConfig {
        FirewallConfig { panel_port: 8443, panel_from: vec!["203.0.113.7".into(), "10.0.0.0/8".into()], tailscale: true, extra: vec![OpenPort { port: 51820, proto: Proto::Udp, note: "wireguard".into() }] }
    }

    #[test]
    fn firewall_rules_and_plan() {
        let c = cfg();
        c.validate(&[22]).unwrap();
        let r = c.ufw_rules(&[2222]);
        assert_eq!(r[2], "ufw limit 2222/tcp");
        assert!(r.contains(&"ufw allow from 10.0.0.0/8 to any port 8443 proto tcp".to_string()));
        assert!(r.contains(&"ufw allow in on tailscale0".to_string()));
        assert!(r.contains(&"ufw allow 51820/udp".to_string()));
        let shown = "Added user rules (see 'ufw status' for running firewall):\nufw allow 80/tcp\nufw allow  22/tcp\nufw allow 3306/tcp\nufw limit 2222/tcp\n";
        let (add, del) = plan_ufw(shown, &r);
        assert!(!add.contains(&"ufw allow 80/tcp".to_string()));
        assert!(add.contains(&"ufw allow 443/tcp".to_string()));
        assert_eq!(del, vec!["ufw allow 22/tcp".to_string(), "ufw allow 3306/tcp".to_string()]);
        let mut bad = cfg();
        bad.panel_from = vec!["1.2.3.4; rm -rf /".into()];
        assert!(bad.validate(&[22]).is_err());
        let mut bad = cfg();
        bad.extra[0].port = 22;
        assert!(bad.validate(&[22]).is_err());
        assert!(cidr("1.2.3.0/33").is_err());
        assert!(cidr("2001:db8::/32").is_ok());
        assert_eq!(ssh_port("# Port 1\nPort 2222\n"), 2222);
        assert_eq!(ssh_port("PermitRootLogin no\n"), 22);
    }

    #[test]
    fn parsers() {
        assert_eq!(parse_jail_list("Status\n|- Number of jail:\t2\n`- Jail list:\tsshd, nanopanel\n"), vec!["sshd", "nanopanel"]);
        let j = parse_jail("sshd", "Status for the jail: sshd\n|- Filter\n|  |- Currently failed:\t3\n|  |- Total failed:\t9\n`- Actions\n   |- Currently banned:\t2\n   |- Total banned:\t7\n   `- Banned IP list:\t1.2.3.4 2001:db8::1 junk\n");
        assert_eq!((j.currently_failed, j.total_banned, j.banned.len()), (3, 7, 2));
        let sw = parse_swaps("Filename\tType\tSize\tUsed\tPriority\n/swap.nanopanel file 1048572 1024 -2\n");
        assert_eq!(sw, vec![("/swap.nanopanel".into(), 1048572 * 1024, 1024 * 1024)]);
        let (n, s, names) = parse_apt_sim("Reading...\nInst libc6 [2.39-0ubuntu8] (2.39-0ubuntu8.4 Ubuntu:24.04/noble-security [amd64])\nInst vim [2:9.1] (2:9.1.1 Ubuntu:24.04/noble-updates [amd64])\nConf libc6\n");
        assert_eq!((n, s, names[0].as_str()), (2, 1, "libc6"));
        assert!(auto_upgrades_on(&auto_upgrades_conf(true)));
        assert!(!auto_upgrades_on(&auto_upgrades_conf(false)));
        assert!(!auto_upgrades_on("// APT::Periodic::Unattended-Upgrade \"1\";"));
        assert_eq!(parse_journal_usage("Archived and active journals take up 56.0M in the file system."), 56 * 1024 * 1024);
    }
}
