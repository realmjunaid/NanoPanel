//! Outbound firewall for container projects (nftables).
//!
//! Rootless containers reach the network through processes (slirp4netns or
//! pasta, rootlessport) that run as the project's Linux user, so the host can
//! match their traffic by uid on the output hook. For those uids every new
//! connection to the server itself (its addresses, 127.0.0.0/8), to private
//! and link-local ranges and to the cloud metadata address is rejected;
//! normal internet traffic is allowed. Replies on connections Nginx opened
//! to a published 127.0.0.1 port still flow (established state).
//!
//! The table is separate from UFW's and is loaded at boot by its own
//! oneshot unit, before any user's containers can start.

use std::fs;
use std::path::PathBuf;

use crate::host::{Host, Prog};
use crate::sites::{write_atomic, Paths, R};

pub const TABLE: &str = "nanopanel_containers";
pub const UNIT: &str = "nanopanel-netguard.service";

/// Never reachable from a container (besides the server's own addresses).
pub const BLOCKED_V4: &[&str] = &[
    "0.0.0.0/8", "10.0.0.0/8", "100.64.0.0/10", "127.0.0.0/8", "169.254.0.0/16", "172.16.0.0/12", "192.0.0.0/24", "192.168.0.0/16",
    "198.18.0.0/15", "224.0.0.0/4", "240.0.0.0/4",
];
pub const BLOCKED_V6: &[&str] = &["::/127", "::ffff:0:0/96", "64:ff9b::/96", "64:ff9b:1::/48", "fc00::/7", "fe80::/10", "ff00::/8"];

pub fn rules_file(paths: &Paths) -> PathBuf {
    paths.etc.join("nanopanel/containers.nft")
}

/// Uids that have container definitions (one folder per uid).
pub fn container_uids(paths: &Paths) -> Vec<u32> {
    let mut v: Vec<u32> = fs::read_dir(crate::containers::quadlet_root(paths))
        .map(|rd| rd.flatten().filter_map(|e| e.file_name().to_str().and_then(|n| n.parse().ok())).filter(|u| *u != 0).collect())
        .unwrap_or_default();
    v.sort_unstable();
    v.dedup();
    v
}

/// The server's own addresses (`ip -j addr`), v4 and v6.
pub fn parse_ip_json(json: &str) -> (Vec<String>, Vec<String>) {
    let (mut v4, mut v6) = (Vec::new(), Vec::new());
    let Ok(serde_json::Value::Array(ifs)) = serde_json::from_str::<serde_json::Value>(json) else { return (v4, v6) };
    for i in ifs {
        for a in i["addr_info"].as_array().into_iter().flatten() {
            let Some(ip) = a["local"].as_str() else { continue };
            match a["family"].as_str() {
                Some("inet") if ip.parse::<std::net::Ipv4Addr>().is_ok() => v4.push(ip.to_string()),
                Some("inet6") if ip.parse::<std::net::Ipv6Addr>().is_ok() => v6.push(ip.to_string()),
                _ => {}
            }
        }
    }
    v4.sort();
    v4.dedup();
    v6.sort();
    v6.dedup();
    (v4, v6)
}

/// Nameservers of /etc/resolv.conf (v4, v6). The project user's own
/// `podman pull` resolves names through them (127.0.0.53 on Ubuntu), so
/// DNS (port 53, nothing else) to exactly these addresses stays open.
pub fn parse_resolv(text: &str) -> (Vec<String>, Vec<String>) {
    let (mut v4, mut v6) = (Vec::new(), Vec::new());
    for l in text.lines() {
        let mut w = l.split_whitespace();
        if w.next() != Some("nameserver") {
            continue;
        }
        let Some(ip) = w.next() else { continue };
        let ip = ip.split('%').next().unwrap_or("");
        if ip.parse::<std::net::Ipv4Addr>().is_ok() {
            v4.push(ip.to_string());
        } else if ip.parse::<std::net::Ipv6Addr>().is_ok() {
            v6.push(ip.to_string());
        }
    }
    v4.dedup();
    v6.dedup();
    (v4, v6)
}

pub fn ruleset(uids: &[u32], host4: &[String], host6: &[String], dns4: &[String], dns6: &[String]) -> String {
    let mut dns = String::new();
    if !dns4.is_empty() {
        dns += &format!("        ip daddr {{ {} }} meta l4proto {{ udp, tcp }} th dport 53 accept\n", dns4.join(", "));
    }
    if !dns6.is_empty() {
        dns += &format!("        ip6 daddr {{ {} }} meta l4proto {{ udp, tcp }} th dport 53 accept\n", dns6.join(", "));
    }
    let list = |v: Vec<String>| v.join(", ");
    let v4 = list(BLOCKED_V4.iter().map(|s| s.to_string()).chain(host4.iter().cloned()).collect());
    let v6 = list(BLOCKED_V6.iter().map(|s| s.to_string()).chain(host6.iter().cloned()).collect());
    let uid_set = if uids.is_empty() {
        "    set uids {\n        typeof meta skuid\n    }\n".to_string()
    } else {
        format!("    set uids {{\n        typeof meta skuid\n        elements = {{ {} }}\n    }}\n", uids.iter().map(u32::to_string).collect::<Vec<_>>().join(", "))
    };
    format!(
        "# Managed by NanoPanel: container projects may not reach the server or private networks.\n\
         table inet {TABLE}\n\
         delete table inet {TABLE}\n\
         table inet {TABLE} {{\n\
         {uid_set}\
         \x20   set blocked4 {{\n        type ipv4_addr\n        flags interval\n        auto-merge\n        elements = {{ {v4} }}\n    }}\n\
         \x20   set blocked6 {{\n        type ipv6_addr\n        flags interval\n        auto-merge\n        elements = {{ {v6} }}\n    }}\n\
         \x20   chain output {{\n\
         \x20       type filter hook output priority filter; policy accept;\n\
         \x20       meta skuid != @uids accept\n\
         \x20       ct state established,related accept\n\
         {dns}\
         \x20       ip daddr @blocked4 counter reject with icmp type admin-prohibited\n\
         \x20       ip6 daddr @blocked6 counter reject with icmpv6 type admin-prohibited\n\
         \x20   }}\n\
         }}\n"
    )
}

fn unit_text(file: &str) -> String {
    format!(
        "# Managed by NanoPanel\n[Unit]\nDescription=NanoPanel outbound firewall for container projects\nDefaultDependencies=no\nAfter=local-fs.target\nBefore=network-pre.target systemd-user-sessions.service\nWants=network-pre.target\n\n[Service]\nType=oneshot\nRemainAfterExit=yes\nExecStart=/usr/sbin/nft -f {file}\nExecStop=/usr/sbin/nft delete table inet {TABLE}\n\n[Install]\nWantedBy=multi-user.target\n"
    )
}

/// Write the rules for the current container users and load them.
/// Fails closed: if nft rejects the file, nothing is loaded and the error
/// is returned (containers then must not start).
pub fn apply(host: &dyn Host, paths: &Paths) -> R<()> {
    let (v4, v6) = match host.run(Prog::Ip, &["-j", "addr", "show"]) {
        Ok(o) if o.ok => parse_ip_json(&o.stdout),
        _ => (vec![], vec![]),
    };
    let (d4, d6) = parse_resolv(&fs::read_to_string(paths.etc.join("resolv.conf")).unwrap_or_default());
    let text = ruleset(&container_uids(paths), &v4, &v6, &d4, &d6);
    let f = rules_file(paths);
    let old = fs::read_to_string(&f).ok();
    write_atomic(&f, &text, 0o600)?;
    let fp = f.to_string_lossy().into_owned();
    let check = host.run(Prog::Nft, &["-c", "-f", &fp]).map_err(|e| format!("nft: {e}"))?;
    if !check.ok {
        match old {
            Some(o) => write_atomic(&f, &o, 0o600)?,
            None => {
                let _ = fs::remove_file(&f);
            }
        }
        return Err(format!("nftables rejected the container firewall: {}", check.stderr.lines().next().unwrap_or("")));
    }
    let load = host.run(Prog::Nft, &["-f", &fp]).map_err(|e| format!("nft: {e}"))?;
    if !load.ok {
        return Err(format!("loading the container firewall failed: {}", load.stderr.lines().next().unwrap_or("")));
    }
    let unit = paths.systemd_dir.join(UNIT);
    let want = unit_text(&fp);
    if fs::read_to_string(&unit).ok().as_deref() != Some(want.as_str()) {
        write_atomic(&unit, &want, 0o644)?;
        let _ = host.run(Prog::Systemctl, &["daemon-reload"]);
        let _ = host.run(Prog::Systemctl, &["enable", UNIT]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ip_json() {
        let j = r#"[{"ifname":"lo","addr_info":[{"family":"inet","local":"127.0.0.1"},{"family":"inet6","local":"::1"}]},{"ifname":"eth0","addr_info":[{"family":"inet","local":"203.0.113.7"},{"family":"inet6","local":"2001:db8::7"},{"family":"inet","local":"bad;"}]}]"#;
        let (v4, v6) = parse_ip_json(j);
        assert_eq!(v4, vec!["127.0.0.1", "203.0.113.7"]);
        assert_eq!(v6, vec!["2001:db8::7", "::1"]);
        assert_eq!(parse_ip_json("garbage"), (vec![], vec![]));
    }

    #[test]
    fn ruleset_blocks_the_server_and_private_ranges_for_container_uids_only() {
        let r = ruleset(&[1001, 1002], &["203.0.113.7".into()], &["2001:db8::7".into()], &["127.0.0.53".into()], &[]);
        for want in [
            "elements = { 1001, 1002 }",
            "meta skuid != @uids accept",
            "ct state established,related accept",
            "127.0.0.0/8",
            "169.254.0.0/16",
            "10.0.0.0/8",
            "172.16.0.0/12",
            "192.168.0.0/16",
            "100.64.0.0/10",
            "203.0.113.7",
            "fe80::/10",
            "fc00::/7",
            "2001:db8::7",
            "delete table inet nanopanel_containers",
        ] {
            assert!(r.contains(want), "missing {want}\n{r}");
        }
        assert!(!ruleset(&[], &[], &[], &[], &[]).contains("elements = {  }"));
    }

    #[test]
    fn only_dns_to_the_system_resolver_is_let_through() {
        let (d4, d6) = parse_resolv("# x\nnameserver 127.0.0.53\nnameserver fe80::1%eth0\nnameserver evil;drop\noptions edns0\n");
        assert_eq!(d4, vec!["127.0.0.53"]);
        assert_eq!(d6, vec!["fe80::1"]);
        let r = ruleset(&[1001], &[], &[], &d4, &d6);
        let dns = r.find("th dport 53 accept").unwrap();
        assert!(dns < r.find("reject").unwrap(), "DNS rule must come before the rejects");
        assert!(r.contains("ip daddr { 127.0.0.53 } meta l4proto { udp, tcp } th dport 53 accept"));
        assert!(!r.contains("dport 53 accept\n        ip daddr @blocked4 counter accept"));
    }

    #[test]
    fn nft_accepts_the_ruleset() {
        // syntax check with the real nft where it is installed (as root)
        let nft = std::path::Path::new("/usr/sbin/nft");
        if !nft.exists() || unsafe { libc::geteuid() } != 0 {
            eprintln!("nft not available; skipped");
            return;
        }
        for r in [ruleset(&[1001], &["203.0.113.7".into(), "10.1.2.3".into()], &["2001:db8::7".into()], &["127.0.0.53".into()], &["fd00::53".into()]), ruleset(&[], &[], &[], &[], &[])] {
            let d = tempfile::tempdir().unwrap();
            let f = d.path().join("r.nft");
            fs::write(&f, &r).unwrap();
            let o = std::process::Command::new(nft).arg("-c").arg("-f").arg(&f).output().unwrap();
            assert!(o.status.success(), "{}\n{r}", String::from_utf8_lossy(&o.stderr));
        }
    }
}
