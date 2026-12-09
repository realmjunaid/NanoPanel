//! Panel self-update: the release manifest, version numbers, and what the
//! agent reports about updates and rollbacks.
//!
//! A release is a .tar.gz holding exactly `nanopanel`, `nanopanel-agent`
//! and `VERSION`. The manifest names it with its SHA-256.

use serde::{Deserialize, Serialize};

use crate::validate::ValidationError;

pub const FILES: [&str; 3] = ["nanopanel", "nanopanel-agent", "VERSION"];
pub const BINARIES: [&str; 2] = ["nanopanel", "nanopanel-agent"];
/// The largest release accepted.
pub const MAX_BYTES: u64 = 300 * 1024 * 1024;
/// Seconds the new panel has to report in before the agent rolls back.
pub const HEALTH_WINDOW_SECS: u64 = 120;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: String,
    /// The release archive; absolute or relative to the manifest URL.
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub notes: String,
}

/// `1.2.3` (an optional leading `v`), each part a number.
pub fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let v = v.trim().strip_prefix('v').unwrap_or(v.trim());
    let mut it = v.split('.');
    let p = |s: Option<&str>| -> Option<u64> {
        let s = s?;
        if s.is_empty() || s.len() > 9 || !s.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        s.parse().ok()
    };
    let r = (p(it.next())?, p(it.next())?, p(it.next())?);
    it.next().is_none().then_some(r)
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    matches!((parse_version(candidate), parse_version(current)), (Some(a), Some(b)) if a > b)
}

pub fn check_sha256(s: &str) -> Result<(), ValidationError> {
    if s.len() != 64 || !s.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)) {
        return Err(ValidationError::Other("checksum must be 64 lowercase hex characters".into()));
    }
    Ok(())
}

/// An update source: https only (plain http only to this machine, for tests).
pub fn check_url(u: &str) -> Result<(), ValidationError> {
    let ok_scheme = u.starts_with("https://") || u.starts_with("http://127.0.0.1:") || u.starts_with("http://localhost:");
    if !ok_scheme || u.len() > 500 || u.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(ValidationError::Other("the update address must start with https://".into()));
    }
    Ok(())
}

impl Manifest {
    pub fn validate(&self) -> Result<(), ValidationError> {
        parse_version(&self.version).ok_or_else(|| ValidationError::Other("the manifest has no valid version".into()))?;
        check_sha256(&self.sha256)?;
        if self.notes.len() > 20_000 {
            return Err(ValidationError::Other("release notes are too long".into()));
        }
        Ok(())
    }

    /// The archive URL, resolved against the manifest's own address.
    pub fn archive_url(&self, manifest_url: &str) -> Result<String, ValidationError> {
        let u = if self.url.contains("://") {
            self.url.clone()
        } else {
            if self.url.is_empty() || self.url.starts_with('/') || self.url.contains("..") {
                return Err(ValidationError::Other("invalid release address".into()));
            }
            let base = manifest_url.rsplit_once('/').map(|(b, _)| b).unwrap_or(manifest_url);
            format!("{base}/{}", self.url)
        };
        check_url(&u)?;
        Ok(u)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    pub from: String,
    pub to: String,
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateResult {
    pub from: String,
    pub to: String,
    pub ok: bool,
    pub message: String,
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateState {
    /// The agent's own version.
    pub agent_version: String,
    pub pending: Option<Pending>,
    pub last: Option<UpdateResult>,
    /// The version kept for rolling back, if any.
    pub previous: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("v1.20.3"), Some((1, 20, 3)));
        assert_eq!(parse_version("1.2"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
        assert_eq!(parse_version("1.2.x"), None);
        assert!(is_newer("0.2.0", "0.1.9"));
        assert!(is_newer("1.0.0", "0.99.99"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("junk", "0.1.0"));
    }

    #[test]
    fn manifest_checks() {
        let m = Manifest { version: "0.2.0".into(), url: "nanopanel-0.2.0.tar.gz".into(), sha256: "a".repeat(64), notes: String::new() };
        assert!(m.validate().is_ok());
        assert_eq!(m.archive_url("https://dl.example.com/np/latest.json").unwrap(), "https://dl.example.com/np/nanopanel-0.2.0.tar.gz");
        let bad = Manifest { url: "../x".into(), ..m.clone() };
        assert!(bad.archive_url("https://dl.example.com/np/latest.json").is_err());
        let http = Manifest { url: "http://evil.example.com/x.tar.gz".into(), ..m.clone() };
        assert!(http.archive_url("https://dl.example.com/latest.json").is_err());
        assert!(Manifest { sha256: "XYZ".into(), ..m.clone() }.validate().is_err());
        assert!(check_url("http://127.0.0.1:9000/m.json").is_ok());
        assert!(check_url("ftp://x").is_err());
        assert!(check_url("https://a b").is_err());
    }
}
