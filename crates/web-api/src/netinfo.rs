//! Server IP detection and DNS checks.
//!
//! A cloud VPS usually has only a private address on its network card; the
//! public address is added later by the provider. When no global address is
//! on an interface, the panel asks Cloudflare (then ipify) what address the
//! internet sees. Name lookups go to Cloudflare DNS-over-HTTPS first, so a
//! broken resolver on the VPS cannot hide a record that already exists.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::{Duration, Instant};

use serde::Deserialize;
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
    /// true when every address is this server (and there is at least one).
    pub points_here: bool,
    /// The addresses are Cloudflare's (the orange-cloud proxy is on).
    pub cloudflare: bool,
    /// A test request through the domain came back from this server, so it
    /// reaches here through a proxy (only checked when `points_here` is false).
    pub reached: bool,
}

impl DnsResult {
    /// The domain leads to this server, directly or through a proxy.
    pub fn connected(&self) -> bool {
        self.points_here || self.reached
    }
}

/// Cloudflare's published ranges (cloudflare.com/ips).
const CLOUDFLARE: &[&str] = &[
    "173.245.48.0/20", "103.21.244.0/22", "103.22.200.0/22", "103.31.4.0/22", "141.101.64.0/18", "108.162.192.0/18",
    "190.93.240.0/20", "188.114.96.0/20", "197.234.240.0/22", "198.41.128.0/17", "162.158.0.0/15", "104.16.0.0/13",
    "104.24.0.0/14", "172.64.0.0/13", "131.0.72.0/22",
    "2400:cb00::/32", "2606:4700::/32", "2803:f800::/32", "2405:b500::/32", "2405:8100::/32", "2a06:98c0::/29", "2c0f:f248::/32",
];

pub fn is_cloudflare(ip: IpAddr) -> bool {
    CLOUDFLARE.iter().filter_map(|c| crate::config::Cidr::parse(c).ok()).any(|c| c.contains(ip))
}

/// Path of the agent's one-time check file (see AgentCommand::WriteDnsProbe).
pub fn probe_path(token: &str) -> String {
    format!("/.well-known/acme-challenge/nanopanel-probe-{token}")
}

/// Fetch `url` and compare the body with `token`. Redirects (http to https)
/// are followed; anything else, or no answer in a few seconds, is false.
pub async fn probe_url(http: &reqwest::Client, url: &str, token: &str) -> bool {
    let Ok(r) = http.get(url).timeout(Duration::from_secs(6)).send().await else { return false };
    if !r.status().is_success() {
        return false;
    }
    r.text().await.is_ok_and(|b| b.trim() == token)
}

fn normalize(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(v6)),
        v4 => v4,
    }
}

/// `ip=203.0.113.9` line from Cloudflare's `cdn-cgi/trace` body.
pub fn parse_trace_ip(body: &str) -> Option<IpAddr> {
    body.lines().find_map(|l| l.strip_prefix("ip=")).and_then(|s| parse_plain_ip(s))
}

/// A bare address, as ipify returns. Private and documentation ranges are dropped.
pub fn parse_plain_ip(body: &str) -> Option<IpAddr> {
    let ip: IpAddr = body.trim().parse().ok()?;
    let ip = normalize(ip);
    is_global(&ip).then_some(ip)
}

#[derive(Deserialize)]
struct DohResp {
    #[serde(rename = "Status")]
    status: u16,
    #[serde(rename = "Answer", default)]
    answer: Vec<DohAns>,
}

#[derive(Deserialize)]
struct DohAns {
    #[serde(rename = "type")]
    typ: u16,
    data: String,
}

/// Addresses from a DNS-over-HTTPS JSON body. `None` when the body is not that format.
/// Status 0 (and 3, NXDOMAIN) are answers; anything else is a failure.
pub fn parse_doh(body: &str) -> Option<Vec<IpAddr>> {
    let r: DohResp = serde_json::from_str(body).ok()?;
    if r.status != 0 && r.status != 3 {
        return None;
    }
    let mut ips: Vec<IpAddr> = r
        .answer
        .into_iter()
        .filter(|a| a.typ == 1 || a.typ == 28)
        .filter_map(|a| a.data.parse::<IpAddr>().ok().map(normalize))
        .collect();
    ips.sort();
    ips.dedup();
    Some(ips)
}

/// Every public address of this server. Configured ones win. Otherwise the
/// network card's addresses and the ones the internet sees are combined: a
/// VPS often has a public IPv6 on the card while its IPv4 is NAT, so using
/// only one source misses the address the A record points to.
pub fn combine_server_ips(configured: &[IpAddr], local: &[IpAddr], discovered: &[IpAddr]) -> Vec<IpAddr> {
    let mut out: Vec<IpAddr> = if configured.is_empty() {
        local.iter().chain(discovered).copied().map(normalize).filter(is_global).collect()
    } else {
        configured.iter().copied().map(normalize).collect()
    };
    out.sort();
    out.dedup();
    out
}

/// Which hosts an HTTP-checked certificate should leave out.
/// `Ok(skip)`: the primary points here, every other host points here or has
/// no record yet (those are skipped, e.g. www of a subdomain).
/// `Err(bad)`: hosts that block it, the primary without a record or any host
/// that points somewhere else.
pub fn cert_hosts(primary: &str, results: &[DnsResult]) -> Result<Vec<String>, Vec<String>> {
    let mut skip = Vec::new();
    let mut bad = Vec::new();
    for r in results.iter().filter(|r| !r.connected()) {
        if r.host == primary || !r.addresses.is_empty() {
            bad.push(r.host.clone());
        } else {
            skip.push(r.host.clone());
        }
    }
    if bad.is_empty() { Ok(skip) } else { Err(bad) }
}

pub fn points_here(addresses: &[IpAddr], server: &[IpAddr]) -> bool {
    let server: Vec<IpAddr> = server.iter().copied().map(normalize).collect();
    !addresses.is_empty() && addresses.iter().copied().map(normalize).all(|a| server.contains(&a))
}

const DOH: &str = "https://cloudflare-dns.com/dns-query";

async fn doh_type(http: &reqwest::Client, host: &str, qtype: &str) -> Option<Vec<IpAddr>> {
    let r = http
        .get(DOH)
        .header("accept", "application/dns-json")
        .query(&[("name", host), ("type", qtype)])
        .timeout(Duration::from_secs(4))
        .send()
        .await
        .ok()?;
    if !r.status().is_success() {
        return None;
    }
    parse_doh(&r.text().await.ok()?)
}

/// Resolve `host`. Cloudflare DoH when it answers; the system resolver otherwise.
pub async fn lookup(http: &reqwest::Client, host: &str) -> Vec<IpAddr> {
    let (a, aaaa) = tokio::join!(doh_type(http, host, "A"), doh_type(http, host, "AAAA"));
    if a.is_some() || aaaa.is_some() {
        let mut ips = a.unwrap_or_default();
        ips.extend(aaaa.unwrap_or_default());
        ips.sort();
        ips.dedup();
        return ips;
    }
    let lookup = tokio::net::lookup_host((host, 80));
    let mut addresses: Vec<IpAddr> = match tokio::time::timeout(Duration::from_secs(5), lookup).await {
        Ok(Ok(it)) => it.map(|a| normalize(a.ip())).collect(),
        _ => vec![],
    };
    addresses.sort();
    addresses.dedup();
    addresses
}

pub async fn check(http: &reqwest::Client, host: &str, server: &[IpAddr]) -> DnsResult {
    let addresses = lookup(http, host).await;
    let cloudflare = !addresses.is_empty() && addresses.iter().all(|a| is_cloudflare(*a));
    DnsResult { host: host.to_string(), points_here: points_here(&addresses, server), addresses, cloudflare, reached: false }
}

fn cached_public() -> Option<Vec<IpAddr>> {
    let guard = PUBLIC_IP.lock().ok()?;
    let (at, ips) = guard.as_ref()?;
    (at.elapsed() < Duration::from_secs(10 * 60)).then(|| ips.clone())
}

fn store_public(ips: &[IpAddr]) {
    if let Ok(mut g) = PUBLIC_IP.lock() {
        *g = Some((Instant::now(), ips.to_vec()));
    }
}

static PUBLIC_IP: std::sync::Mutex<Option<(Instant, Vec<IpAddr>)>> = std::sync::Mutex::new(None);

async fn read_ip(http: &reqwest::Client, url: &str, trace: bool) -> Option<IpAddr> {
    let body = http.get(url).timeout(Duration::from_secs(4)).send().await.ok()?.text().await.ok()?;
    if trace { parse_trace_ip(&body) } else { parse_plain_ip(&body) }
}

/// The address the internet sees over one address family. Binding the client
/// to 0.0.0.0 or :: makes it connect over that family only.
async fn discover_family(v6: bool) -> Option<IpAddr> {
    let bind: IpAddr = if v6 { Ipv6Addr::UNSPECIFIED.into() } else { Ipv4Addr::UNSPECIFIED.into() };
    let http = reqwest::Client::builder()
        .local_address(bind)
        .connect_timeout(Duration::from_secs(3))
        .build()
        .ok()?;
    let fallback = if v6 { "https://api6.ipify.org" } else { "https://api.ipify.org" };
    let ip = match read_ip(&http, "https://cloudflare.com/cdn-cgi/trace", true).await {
        Some(ip) => Some(ip),
        None => read_ip(&http, fallback, false).await,
    };
    ip.filter(|ip| ip.is_ipv6() == v6)
}

/// The IPv4 and IPv6 addresses the internet sees for this server.
pub async fn discover_public_ips() -> Vec<IpAddr> {
    if let Some(ips) = cached_public() {
        return ips;
    }
    let (v4, v6) = tokio::join!(discover_family(false), discover_family(true));
    let ips = v4.into_iter().chain(v6).collect::<Vec<_>>();
    if !ips.is_empty() {
        store_public(&ips);
    }
    ips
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

    #[test]
    fn public_ip_parsers_drop_private_and_garbage() {
        assert_eq!(parse_trace_ip("fl=1\nip=8.8.8.8\nts=1\n").unwrap(), "8.8.8.8".parse::<IpAddr>().unwrap());
        assert!(parse_trace_ip("ip=10.1.2.3\n").is_none());
        assert!(parse_trace_ip("no ip here").is_none());
        assert_eq!(parse_plain_ip("  1.1.1.1 \n").unwrap(), "1.1.1.1".parse::<IpAddr>().unwrap());
        assert!(parse_plain_ip("192.168.0.5").is_none());
        assert!(parse_plain_ip("not-an-ip").is_none());
    }

    #[test]
    fn doh_keeps_addresses_and_treats_nxdomain_as_empty() {
        let body = r#"{"Status":0,"Answer":[{"name":"a.example","type":5,"TTL":60,"data":"alias.example."},{"name":"a.example","type":1,"TTL":60,"data":"8.8.8.8"},{"name":"a.example","type":28,"TTL":60,"data":"2001:4860:4860::8888"}]}"#;
        let ips = parse_doh(body).unwrap();
        assert_eq!(ips, vec!["8.8.8.8".parse::<IpAddr>().unwrap(), "2001:4860:4860::8888".parse().unwrap()]);
        assert_eq!(parse_doh(r#"{"Status":3,"Answer":[]}"#).unwrap(), Vec::<IpAddr>::new());
        assert!(parse_doh("not json").is_none());
        assert!(parse_doh(r#"{"Status":2}"#).is_none());
    }

    #[test]
    fn www_without_a_record_does_not_block_the_certificate() {
        let here: IpAddr = "187.77.146.79".parse().unwrap();
        let r = |h: &str, a: Vec<IpAddr>, ok: bool| DnsResult { host: h.into(), addresses: a, points_here: ok, cloudflare: false, reached: false };
        let primary = "alhadi.example.com";
        // primary points here, www has no record: leave www out
        let res = [r(primary, vec![here], true), r("www.alhadi.example.com", vec![], false)];
        assert_eq!(cert_hosts(primary, &res), Ok(vec!["www.alhadi.example.com".to_string()]));
        // everything points here: nothing left out
        let res = [r(primary, vec![here], true), r("www.alhadi.example.com", vec![here], true)];
        assert_eq!(cert_hosts(primary, &res), Ok(vec![]));
        // primary without a record blocks
        let res = [r(primary, vec![], false)];
        assert_eq!(cert_hosts(primary, &res), Err(vec![primary.to_string()]));
        // a host pointing somewhere else blocks (Let's Encrypt would fail on it)
        let res = [r(primary, vec![here], true), r("shop.example.com", vec!["1.1.1.1".parse().unwrap()], false)];
        assert_eq!(cert_hosts(primary, &res), Err(vec!["shop.example.com".to_string()]));
    }

    #[test]
    fn cloudflare_addresses_are_recognised() {
        // the addresses seen for a real proxied domain
        for ip in ["104.21.58.194", "172.67.163.115", "2606:4700:3036::ac43:a373", "2606:4700:3037::6815:3ac2"] {
            assert!(is_cloudflare(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["187.77.146.79", "1.1.1.1", "8.8.8.8", "2a02:4780:5e:2a::1"] {
            assert!(!is_cloudflare(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn a_proxied_domain_that_reaches_here_does_not_block_the_certificate() {
        let cf: IpAddr = "104.21.58.194".parse().unwrap();
        let r = |reached: bool| DnsResult { host: "shop.example.com".into(), addresses: vec![cf], points_here: false, cloudflare: true, reached };
        assert_eq!(cert_hosts("shop.example.com", &[r(true)]), Ok(vec![]));
        // behind Cloudflare but the test request did not come back: blocked
        assert_eq!(cert_hosts("shop.example.com", &[r(false)]), Err(vec!["shop.example.com".to_string()]));
    }

    /// A tiny HTTP server answering every request with `status` and `body`.
    async fn serve(status: &'static str, body: &'static str) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut c, _)) = l.accept().await {
                let mut buf = [0u8; 2048];
                let _ = c.read(&mut buf).await;
                let resp = format!("HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                let _ = c.write_all(resp.as_bytes()).await;
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn the_test_request_must_return_the_same_token() {
        let http = reqwest::Client::new();
        let tok = "0123456789abcdef0123456789abcdef";
        assert_eq!(probe_path(tok), "/.well-known/acme-challenge/nanopanel-probe-0123456789abcdef0123456789abcdef");
        // this server answers with the token
        let here = serve("200 OK", "0123456789abcdef0123456789abcdef\n").await;
        assert!(probe_url(&http, &format!("{here}{}", probe_path(tok)), tok).await);
        // another server (a wrong origin behind the proxy) answers something else
        let other = serve("200 OK", "<html>someone else's site</html>").await;
        assert!(!probe_url(&http, &format!("{other}{}", probe_path(tok)), tok).await);
        // Cloudflare's error page when the origin is down
        let down = serve("521 Origin Down", "0123456789abcdef0123456789abcdef").await;
        assert!(!probe_url(&http, &format!("{down}{}", probe_path(tok)), tok).await);
        // nothing listening
        assert!(!probe_url(&http, "http://127.0.0.1:9/x", tok).await);
    }

    #[test]
    fn nat_ipv4_counts_when_the_card_has_only_ipv6() {
        // Seen on a real VPS: the card has a public IPv6, the public IPv4 is NAT,
        // and the web panel's sandbox may hide the card entirely.
        let v4: IpAddr = "187.77.146.79".parse().unwrap();
        let v6: IpAddr = "2a02:4780:1::5".parse().unwrap();
        let ips = combine_server_ips(&[], &[v6], &[v4, v6]);
        assert_eq!(ips, vec![v4, v6]);
        assert!(points_here(&[v4], &ips));
        // card unreadable, discovery found both families
        assert!(points_here(&[v4], &combine_server_ips(&[], &[], &[v6, v4])));
        // configured addresses still win
        let cfg: IpAddr = "8.8.8.8".parse().unwrap();
        assert_eq!(combine_server_ips(&[cfg], &[v6], &[v4]), vec![cfg]);
        // private and mapped forms are cleaned up
        let mapped: IpAddr = "::ffff:187.77.146.79".parse().unwrap();
        assert_eq!(combine_server_ips(&[], &["10.0.0.5".parse().unwrap()], &[mapped]), vec![v4]);
    }

    #[test]
    fn a_matching_address_counts_including_ipv4_mapped() {
        let server = vec!["8.8.8.8".parse::<IpAddr>().unwrap()];
        let mapped: IpAddr = "::ffff:8.8.8.8".parse().unwrap();
        assert!(points_here(&[mapped], &server));
        assert!(!points_here(&["1.1.1.1".parse().unwrap()], &server));
        assert!(!points_here(&[], &server));
        assert!(!points_here(&["8.8.8.8".parse().unwrap()], &[]));
    }
}
