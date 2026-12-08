//! Server IP detection and DNS checks.

use std::net::IpAddr;
use std::time::Duration;

use serde::Serialize;

/// Global (non-private, non-loopback) addresses of local interfaces.
pub fn local_public_ips() -> Vec<IpAddr> {
    let mut out = Vec::new();
    let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills a linked list we free below.
    if unsafe { libc::getifaddrs(&mut ifap) } != 0 {
        return out;
    }
    let mut cur = ifap;
    while !cur.is_null() {
        let ifa = unsafe { &*cur };
        if !ifa.ifa_addr.is_null() {
            let fam = unsafe { (*ifa.ifa_addr).sa_family } as i32;
            if fam == libc::AF_INET {
                let sa = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in) };
                out.push(IpAddr::from(u32::from_be(sa.sin_addr.s_addr).to_be_bytes()));
            } else if fam == libc::AF_INET6 {
                let sa = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in6) };
                out.push(IpAddr::from(sa.sin6_addr.s6_addr));
            }
        }
        cur = ifa.ifa_next;
    }
    unsafe { libc::freeifaddrs(ifap) };
    out.retain(is_global);
    out.sort();
    out.dedup();
    out
}

pub fn is_global(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_private() || v.is_loopback() || v.is_link_local() || v.is_unspecified()
                || (o[0] == 100 && (64..128).contains(&o[1])) // CGNAT / Tailscale
                || v.is_documentation())
        }
        IpAddr::V6(v) => {
            let s = v.segments();
            !(v.is_loopback() || v.is_unspecified() || (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xffc0) == 0xfe80)
        }
    }
}

#[derive(Debug, Serialize)]
pub struct DnsResult {
    pub host: String,
    pub addresses: Vec<IpAddr>,
    /// true when at least one address is this server and none point elsewhere.
    pub points_here: bool,
}

pub async fn check(host: &str, server: &[IpAddr]) -> DnsResult {
    let lookup = tokio::net::lookup_host((host, 80));
    let mut addresses: Vec<IpAddr> = match tokio::time::timeout(Duration::from_secs(5), lookup).await {
        Ok(Ok(it)) => it.map(|a| a.ip()).collect(),
        _ => vec![],
    };
    addresses.sort();
    addresses.dedup();
    let points_here = !addresses.is_empty() && addresses.iter().all(|a| server.contains(a));
    DnsResult { host: host.to_string(), addresses, points_here }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn global_filter() {
        assert!(is_global(&"203.0.114.1".parse().unwrap()));
        assert!(is_global(&"8.8.8.8".parse().unwrap()));
        for ip in ["10.0.0.1", "192.168.1.1", "127.0.0.1", "100.100.1.1", "169.254.1.1", "::1", "fd00::1", "fe80::1"] {
            assert!(!is_global(&ip.parse().unwrap()), "{ip}");
        }
    }
}
