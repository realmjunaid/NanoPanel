//! Off-server backups: where they go (S3-compatible storage, Google Drive or
//! a folder such as a mounted volume), how rclone is configured for it, and
//! when scheduled backups are due. Archives are encrypted with age before
//! they leave the server.

use serde::{Deserialize, Serialize};

use crate::validate::ValidationError;

/// Folder name of the panel's own backups (site names cannot contain `_`).
pub const PANEL_DIR: &str = "_panel";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum S3Provider {
    Aws,
    Cloudflare,
    Backblaze,
    Wasabi,
    Other,
}

impl S3Provider {
    /// rclone's `provider` option.
    pub fn rclone(self) -> &'static str {
        match self {
            S3Provider::Aws => "AWS",
            S3Provider::Cloudflare => "Cloudflare",
            S3Provider::Backblaze | S3Provider::Other => "Other",
            S3Provider::Wasabi => "Wasabi",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RemoteKind {
    S3 {
        provider: S3Provider,
        /// Empty for AWS.
        #[serde(default)]
        endpoint: String,
        #[serde(default)]
        region: String,
        bucket: String,
        access_key: String,
        secret_key: String,
    },
    /// Token JSON from `rclone authorize "drive"` on the admin's computer.
    Drive {
        token: String,
        #[serde(default)]
        folder_id: String,
    },
    /// A folder on this server, meant for a mounted volume or network disk.
    Folder { path: String },
}

/// Everything the agent needs for one remote operation. `identity` (the age
/// private key) is only sent for downloads and restore tests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteDest {
    pub kind: RemoteKind,
    /// Folder inside the bucket/drive, such as `nanopanel/vps1`.
    #[serde(default)]
    pub prefix: String,
    pub recipient: String,
    #[serde(default)]
    pub identity: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum RemoteOp {
    /// Write, list and delete a small test file.
    Test,
    /// Encrypt a local backup and copy it to the remote.
    Upload { site: String, file: String },
    List { site: String },
    /// Copy back and decrypt into the local backup folder.
    Download { site: String, file: String },
    Delete { site: String, file: String },
    /// Restore test: download, decrypt and read the whole archive.
    Verify { site: String, file: String },
    /// Delete the oldest remote backups of a site beyond `keep`.
    Prune { site: String, keep: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteFile {
    /// Name without the `.age` suffix, like the local backup.
    pub file: String,
    pub size: u64,
    pub created_at: i64,
}

fn other(m: &str) -> ValidationError {
    ValidationError::Other(m.into())
}

fn plain(s: &str, field: &str, max: usize, extra: &str) -> Result<(), ValidationError> {
    if s.len() > max || !s.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(c)) {
        return Err(other(&format!("{field} has characters that are not allowed")));
    }
    Ok(())
}

/// `nanopanel/vps-1`: letters, digits, `-`, `_`, `.`, joined by `/`.
pub fn prefix(s: &str) -> Result<(), ValidationError> {
    if s.is_empty() {
        return Ok(());
    }
    if s.len() > 100 || s.starts_with('/') || s.ends_with('/') || s.split('/').any(|p| p.is_empty() || p == "." || p == "..") {
        return Err(other("Folder must look like nanopanel/server1"));
    }
    plain(s, "Folder", 100, "-_./")
}

impl RemoteDest {
    pub fn validate(&self) -> Result<(), ValidationError> {
        prefix(&self.prefix)?;
        if !self.recipient.starts_with("age1") {
            return Err(other("bad encryption key"));
        }
        plain(&self.recipient, "Key", 100, "")?;
        if let Some(i) = &self.identity {
            if !i.starts_with("AGE-SECRET-KEY-1") {
                return Err(other("bad encryption key"));
            }
            plain(i, "Key", 120, "-")?;
        }
        match &self.kind {
            RemoteKind::S3 { endpoint, region, bucket, access_key, secret_key, provider } => {
                if !(3..=63).contains(&bucket.len()) || !bucket.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '.') {
                    return Err(other("Bucket names are 3-63 lowercase letters, digits, - and ."));
                }
                if access_key.is_empty() || secret_key.is_empty() {
                    return Err(other("Enter the access key and the secret key."));
                }
                plain(access_key, "Access key", 128, "")?;
                plain(secret_key, "Secret key", 128, "+/=")?;
                plain(region, "Region", 40, "-")?;
                if *provider != S3Provider::Aws {
                    let host = endpoint.strip_prefix("https://").ok_or_else(|| other("The endpoint must start with https://"))?;
                    if host.is_empty() {
                        return Err(other("Enter the endpoint URL."));
                    }
                    plain(host, "Endpoint", 200, "-.:")?;
                } else if !endpoint.is_empty() {
                    return Err(other("Leave the endpoint empty for AWS."));
                }
            }
            RemoteKind::Drive { token, folder_id } => {
                let v: serde_json::Value = serde_json::from_str(token).map_err(|_| other("Paste the whole token printed by rclone authorize."))?;
                if !v.get("access_token").is_some_and(|x| x.is_string()) || !v.get("refresh_token").is_some_and(|x| x.is_string()) {
                    return Err(other("Paste the whole token printed by rclone authorize."));
                }
                if token.len() > 4096 || token.contains('\n') {
                    return Err(other("Token is too long."));
                }
                plain(folder_id, "Folder id", 100, "-_")?;
            }
            RemoteKind::Folder { path } => {
                if !path.starts_with('/') || path.len() > 200 || path.split('/').skip(1).any(|p| p.is_empty() || p == "." || p == "..") {
                    return Err(other("Folder must be an absolute path like /mnt/backup"));
                }
                plain(path, "Folder", 200, "-_./")?;
                let allowed = ["/mnt/", "/media/", "/srv/", "/backup"];
                if !allowed.iter().any(|a| path.starts_with(a)) {
                    return Err(other("Use a folder under /mnt, /media, /srv or /backup (a mounted disk)."));
                }
            }
        }
        Ok(())
    }

    /// rclone configuration as environment variables for the remote `np`,
    /// so secrets never appear on a command line or in a file.
    pub fn rclone_env(&self) -> Vec<(String, String)> {
        let mut e = vec![];
        let mut set = |k: &str, v: &str| e.push((format!("RCLONE_CONFIG_NP_{k}"), v.to_string()));
        match &self.kind {
            RemoteKind::S3 { provider, endpoint, region, access_key, secret_key, .. } => {
                set("TYPE", "s3");
                set("PROVIDER", provider.rclone());
                set("ACCESS_KEY_ID", access_key);
                set("SECRET_ACCESS_KEY", secret_key);
                set("NO_CHECK_BUCKET", "true");
                if !region.is_empty() {
                    set("REGION", region);
                }
                if !endpoint.is_empty() {
                    set("ENDPOINT", endpoint);
                }
            }
            RemoteKind::Drive { token, folder_id } => {
                set("TYPE", "drive");
                set("SCOPE", "drive.file");
                set("TOKEN", token);
                if !folder_id.is_empty() {
                    set("ROOT_FOLDER_ID", folder_id);
                }
            }
            RemoteKind::Folder { .. } => set("TYPE", "local"),
        }
        e
    }

    /// `np:<bucket or folder>/<prefix>/<dir>`
    pub fn remote_dir(&self, dir: &str) -> String {
        let base = match &self.kind {
            RemoteKind::S3 { bucket, .. } => bucket.clone(),
            RemoteKind::Drive { .. } => String::new(),
            RemoteKind::Folder { path } => path.clone(),
        };
        let parts: Vec<&str> = [base.as_str(), self.prefix.as_str(), dir].into_iter().filter(|p| !p.is_empty()).collect();
        format!("np:{}", parts.join("/"))
    }

    /// Text shown in the panel, without secrets.
    pub fn describe(&self) -> String {
        let p = if self.prefix.is_empty() { String::new() } else { format!("/{}", self.prefix) };
        match &self.kind {
            RemoteKind::S3 { bucket, .. } => format!("s3://{bucket}{p}"),
            RemoteKind::Drive { .. } => format!("Google Drive{p}"),
            RemoteKind::Folder { path } => format!("{path}{p}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Frequency {
    Off,
    Daily,
    Weekly,
}

/// When scheduled backups run. Times are UTC; the browser shows local time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    pub frequency: Frequency,
    /// 0-23
    pub hour: u8,
    /// 0 = Sunday .. 6 = Saturday, for weekly
    pub weekday: u8,
}

impl Schedule {
    pub fn validate(&self) -> Result<(), ValidationError> {
        if self.hour > 23 || self.weekday > 6 {
            return Err(other("bad schedule time"));
        }
        Ok(())
    }

    /// The latest time at or before `now` when a backup should have started.
    pub fn last_slot(&self, now: i64) -> Option<i64> {
        let day = now.div_euclid(86_400) * 86_400;
        let mut t = day + self.hour as i64 * 3600;
        if t > now {
            t -= 86_400;
        }
        match self.frequency {
            Frequency::Off => None,
            Frequency::Daily => Some(t),
            Frequency::Weekly => {
                // 1970-01-01 was a Thursday (4)
                for _ in 0..7 {
                    if (t.div_euclid(86_400) + 4).rem_euclid(7) == self.weekday as i64 {
                        return Some(t);
                    }
                    t -= 86_400;
                }
                None
            }
        }
    }

    /// Due when the last slot is after the last run (and not older than a
    /// day, so a long outage does not start every missed run at once).
    pub fn due(&self, now: i64, last_run: Option<i64>) -> bool {
        match self.last_slot(now) {
            Some(slot) => last_run.is_none_or(|r| r < slot) && now - slot < 86_400,
            None => false,
        }
    }

    pub fn next_slot(&self, now: i64) -> Option<i64> {
        let step = if self.frequency == Frequency::Weekly { 7 * 86_400 } else { 86_400 };
        self.last_slot(now).map(|s| s + step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s3() -> RemoteDest {
        RemoteDest {
            kind: RemoteKind::S3 { provider: S3Provider::Cloudflare, endpoint: "https://abc.r2.cloudflarestorage.com".into(), region: "auto".into(), bucket: "my-backups".into(), access_key: "AKIA123".into(), secret_key: "abc/def+ghi=".into() },
            prefix: "nanopanel/vps1".into(),
            recipient: "age1qqqq".into(),
            identity: None,
        }
    }

    #[test]
    fn validation() {
        s3().validate().unwrap();
        let mut d = s3();
        d.prefix = "../etc".into();
        assert!(d.validate().is_err());
        d.prefix = "a//b".into();
        assert!(d.validate().is_err());
        let mut d = s3();
        if let RemoteKind::S3 { endpoint, .. } = &mut d.kind {
            *endpoint = "http://x".into();
        }
        assert!(d.validate().is_err());
        let mut d = s3();
        if let RemoteKind::S3 { secret_key, .. } = &mut d.kind {
            *secret_key = "a b".into();
        }
        assert!(d.validate().is_err());
        let f = |p: &str| RemoteDest { kind: RemoteKind::Folder { path: p.into() }, prefix: String::new(), recipient: "age1x".into(), identity: None }.validate();
        assert!(f("/mnt/backup").is_ok());
        assert!(f("/etc").is_err());
        assert!(f("/mnt/../etc").is_err());
        assert!(f("mnt/x").is_err());
        let d = |t: &str| RemoteDest { kind: RemoteKind::Drive { token: t.into(), folder_id: String::new() }, prefix: String::new(), recipient: "age1x".into(), identity: None }.validate();
        assert!(d(r#"{"access_token":"a","refresh_token":"b","expiry":"x"}"#).is_ok());
        assert!(d("nope").is_err());
        assert!(d(r#"{"access_token":"a"}"#).is_err());
    }

    #[test]
    fn rclone_settings() {
        let e = s3().rclone_env();
        assert!(e.contains(&("RCLONE_CONFIG_NP_TYPE".into(), "s3".into())));
        assert!(e.contains(&("RCLONE_CONFIG_NP_PROVIDER".into(), "Cloudflare".into())));
        assert!(e.contains(&("RCLONE_CONFIG_NP_SECRET_ACCESS_KEY".into(), "abc/def+ghi=".into())));
        assert_eq!(s3().remote_dir("shop"), "np:my-backups/nanopanel/vps1/shop");
        let f = RemoteDest { kind: RemoteKind::Folder { path: "/mnt/b".into() }, prefix: String::new(), recipient: "age1x".into(), identity: None };
        assert_eq!(f.remote_dir("_panel"), "np:/mnt/b/_panel");
        assert_eq!(s3().describe(), "s3://my-backups/nanopanel/vps1");
    }

    #[test]
    fn schedules() {
        // 2026-12-09 is a Wednesday (3)
        let wed_10 = 1_796_774_400 + 10 * 3600;
        assert_eq!((wed_10 / 86_400 + 4) % 7, 3);
        let daily3 = Schedule { frequency: Frequency::Daily, hour: 3, weekday: 0 };
        let slot = daily3.last_slot(wed_10).unwrap();
        assert_eq!(slot, wed_10 - 7 * 3600);
        assert!(daily3.due(wed_10, None));
        assert!(daily3.due(wed_10, Some(slot - 60)));
        assert!(!daily3.due(wed_10, Some(slot + 60)));
        let daily22 = Schedule { hour: 22, ..daily3 };
        assert_eq!(daily22.last_slot(wed_10).unwrap(), wed_10 - 12 * 3600);
        let mon = Schedule { frequency: Frequency::Weekly, hour: 3, weekday: 1 };
        assert_eq!(mon.last_slot(wed_10).unwrap(), wed_10 - 2 * 86_400 - 7 * 3600);
        // missed by more than a day: wait for the next slot
        assert!(!mon.due(wed_10, None));
        assert_eq!(mon.next_slot(wed_10).unwrap(), wed_10 + 5 * 86_400 - 7 * 3600);
        assert!(!Schedule { frequency: Frequency::Off, hour: 0, weekday: 0 }.due(wed_10, None));
    }
}
