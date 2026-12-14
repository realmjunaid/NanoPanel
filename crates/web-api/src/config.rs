use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default = "default_listen")]
    pub listen: SocketAddr,
    #[serde(default = "default_data_dir")]
    pub data_dir: PathBuf,
    #[serde(default = "default_agent_socket")]
    pub agent_socket: PathBuf,
    #[serde(default = "default_cert")]
    pub tls_cert: PathBuf,
    #[serde(default = "default_key")]
    pub tls_key: PathBuf,
    /// Serve plain HTTP. Only for local development and automated tests.
    #[serde(default)]
    pub insecure_http: bool,
    /// Optional IP allowlist (CIDR). Empty means rely on the firewall/Tailscale.
    #[serde(default)]
    pub allowed_ips: Vec<String>,
    /// Public IPs of this server, for DNS checks. Detected when empty.
    #[serde(default)]
    pub public_ips: Vec<std::net::IpAddr>,
    /// Request a Let's Encrypt certificate on its own when a project gets a
    /// temporary sslip.io domain (default on; tests and the e2e sandbox turn it off).
    #[serde(default)]
    pub temp_domain_ssl: Option<bool>,
    /// Where deploy zips are stored for the agent. Default: <data_dir>/uploads.
    #[serde(default)]
    pub uploads_dir: Option<PathBuf>,
    /// GitHub REST API base URL (tests point it at a stand-in).
    #[serde(default)]
    pub github_api: Option<String>,
    /// Where this configuration was read from (for the panel's own backup).
    #[serde(skip)]
    pub config_path: Option<PathBuf>,
    /// Seconds between monitoring samples (default 30).
    #[serde(default)]
    pub metrics_interval_secs: Option<u64>,
    /// Pretend the server has this much RAM (tests only).
    #[serde(default)]
    pub ram_mb_override: Option<u64>,
}

fn default_listen() -> SocketAddr { "0.0.0.0:8443".parse().unwrap() }
fn default_data_dir() -> PathBuf { nanopanel_core::paths::DATA_DIR.into() }
fn default_agent_socket() -> PathBuf { nanopanel_core::paths::AGENT_SOCKET.into() }
fn default_cert() -> PathBuf { "/etc/nanopanel/tls/cert.pem".into() }
fn default_key() -> PathBuf { "/etc/nanopanel/tls/key.pem".into() }

impl Config {
    pub fn load(path: &std::path::Path) -> anyhow::Result<Config> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| anyhow::anyhow!("cannot read config {}: {e}", path.display()))?;
        let cfg: Config = toml::from_str(&text)?;
        cfg.allowlist()?; // validate early
        Ok(cfg)
    }

    pub fn for_tests(data_dir: PathBuf) -> Config {
        Config {
            listen: "127.0.0.1:0".parse().unwrap(),
            agent_socket: data_dir.join("agent.sock"),
            data_dir,
            tls_cert: PathBuf::new(),
            tls_key: PathBuf::new(),
            insecure_http: true,
            allowed_ips: vec![],
            public_ips: vec![],
            temp_domain_ssl: Some(false),
            uploads_dir: None,
            ram_mb_override: None,
            github_api: None,
            metrics_interval_secs: None,
            config_path: None,
        }
    }

    pub fn allowlist(&self) -> anyhow::Result<Vec<Cidr>> {
        self.allowed_ips.iter().map(|s| Cidr::parse(s)).collect()
    }

    pub fn uploads(&self) -> PathBuf { self.uploads_dir.clone().unwrap_or_else(|| self.data_dir.join("uploads")) }
    pub fn db_path(&self) -> PathBuf { self.data_dir.join("nanopanel.db") }
    pub fn master_key_path(&self) -> PathBuf { self.data_dir.join("master.key") }
    pub fn setup_token_path(&self) -> PathBuf { self.data_dir.join("setup-token") }
}

/// An IPv4 or IPv6 network in CIDR form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cidr {
    net: IpAddr,
    prefix: u8,
}

impl Cidr {
    pub fn parse(s: &str) -> anyhow::Result<Cidr> {
        let (ip, prefix) = match s.split_once('/') {
            Some((ip, p)) => (ip, Some(p)),
            None => (s, None),
        };
        let net: IpAddr = ip.trim().parse().map_err(|_| anyhow::anyhow!("invalid IP in allowlist: {s}"))?;
        let max = if net.is_ipv4() { 32 } else { 128 };
        let prefix = match prefix {
            Some(p) => p.trim().parse::<u8>().ok().filter(|p| *p <= max)
                .ok_or_else(|| anyhow::anyhow!("invalid prefix in allowlist: {s}"))?,
            None => max,
        };
        Ok(Cidr { net, prefix })
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        let ip = match ip {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
            v4 => v4,
        };
        match (self.net, ip) {
            (IpAddr::V4(n), IpAddr::V4(a)) => {
                let mask = if self.prefix == 0 { 0 } else { u32::MAX << (32 - self.prefix) };
                (u32::from(n) & mask) == (u32::from(a) & mask)
            }
            (IpAddr::V6(n), IpAddr::V6(a)) => {
                let mask = if self.prefix == 0 { 0 } else { u128::MAX << (128 - self.prefix) };
                (u128::from(n) & mask) == (u128::from(a) & mask)
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cidr() {
        let c = Cidr::parse("100.64.0.0/10").unwrap();
        assert!(c.contains("100.100.1.2".parse().unwrap()));
        assert!(!c.contains("8.8.8.8".parse().unwrap()));
        assert!(c.contains("::ffff:100.64.0.1".parse().unwrap()));
        let one = Cidr::parse("203.0.113.7").unwrap();
        assert!(one.contains("203.0.113.7".parse().unwrap()));
        assert!(!one.contains("203.0.113.8".parse().unwrap()));
        assert!(Cidr::parse("fd7a:115c:a1e0::/48").unwrap().contains("fd7a:115c:a1e0::1".parse().unwrap()));
        assert!(Cidr::parse("1.2.3.4/33").is_err());
        assert!(Cidr::parse("nonsense").is_err());
    }
}
