//! Container projects (rootless Podman): the typed model the root agent
//! turns into Quadlet unit files. Two project types use it:
//!
//! - **Compose app**: the owner's compose.yml is parsed and validated
//!   (fail closed, see `compose`) into a [`Plan`].
//! - **AI agent**: a fixed template (see `agents`) plus a few allowlisted
//!   fields becomes a [`Plan`]. No YAML is accepted.
//!
//! Rendering (`quadlet`) always adds the limits and the hardening, so
//! nothing the owner types can remove them.

pub mod agents;
pub mod compose;
pub mod export;
pub mod nginx;
pub mod quadlet;

use serde::{Deserialize, Serialize};

use crate::limits::ResourceLimits;
use crate::validate::ValidationError;

/// Ports a container project may not publish (panel defaults, OLS, databases).
pub const RESERVED_PORTS: &[u16] = &[3306, 5432, 6379, 7080, 8088, 8443, 11211];

/// The folder (below the project home) holding all persistent data. It is
/// the only host folder a container ever sees.
pub const DATA_DIR: &str = "data";

/// Public resolvers the project network forwards to: the host's own
/// resolver (127.0.0.53) is unreachable from containers on purpose.
pub const DNS_SERVERS: &[&str] = &["1.1.1.1", "9.9.9.9"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentTemplate {
    Hermes,
    Openclaw,
    N8n,
}

impl AgentTemplate {
    pub const ALL: [AgentTemplate; 3] = [AgentTemplate::Hermes, AgentTemplate::Openclaw, AgentTemplate::N8n];
    pub fn label(self) -> &'static str {
        match self {
            AgentTemplate::Hermes => "Hermes Agent",
            AgentTemplate::Openclaw => "OpenClaw",
            AgentTemplate::N8n => "n8n",
        }
    }
}

/// How the project's containers are defined.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ContainerMode {
    /// The validated compose file is stored by the agent next to the state.
    Compose,
    Agent {
        template: AgentTemplate,
        /// Non-secret settings, only names the template allows.
        #[serde(default)]
        settings: Vec<(String, String)>,
    },
}

/// Stored in the project's `SiteSpec`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContainerSpec {
    pub mode: ContainerMode,
    /// Port on 127.0.0.1 that Nginx proxies the domain to.
    pub port: u16,
    /// Started now and at boot ("Up"); false after "Down".
    #[serde(default)]
    pub running: bool,
}

impl ContainerSpec {
    pub fn validate(&self) -> Result<(), ValidationError> {
        host_port(self.port)?;
        if let ContainerMode::Agent { template, settings } = &self.mode {
            agents::check_settings(*template, settings)?;
        }
        Ok(())
    }
}

/// Whether the server can run containers, and what is missing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeStatus {
    /// Podman and every helper package are installed.
    pub installed: bool,
    pub version: String,
    /// Packages still missing.
    pub missing: Vec<String>,
    /// Root Podman's API socket is off (it must be).
    pub root_api_off: bool,
    /// The systemd drop-in that hands memory/cpu/pids/io limits to project
    /// users is in place.
    pub delegation: bool,
    /// Controllers a project user actually got (from a running project).
    pub delegated_controllers: Vec<String>,
    /// Ubuntu's AppArmor restriction on unprivileged user namespaces is on.
    pub userns_restricted: bool,
    /// Rootless Podman may create user namespaces (an AppArmor profile
    /// allows it, or there is no restriction).
    pub userns_allowed: bool,
    /// The outbound firewall for container users is loaded.
    pub firewall: bool,
    /// Plain-language problems; empty when everything is ready.
    pub problems: Vec<String>,
}

/// Buttons of a container project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContainerAction {
    /// Start everything, and at every boot.
    Up,
    /// Stop everything, and not at boot.
    Down,
    Restart,
    /// Download the images again (same pinned tags), then restart.
    Pull,
    /// Build the services that have a build folder, then restart.
    Rebuild,
    /// Backup, download new images, restart, check health; on failure go
    /// back to the previous images and the backup.
    Update,
}

/// Live state of one container (service).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ServiceStatus {
    pub name: String,
    /// active, activating, deactivating, failed, inactive
    pub state: String,
    /// systemd sub state (running, exited, auto-restart, ...)
    pub sub: String,
    /// healthy, unhealthy, starting or "" (no health check / not running)
    pub health: String,
    pub restarts: u64,
    pub memory_bytes: u64,
    pub memory_limit_bytes: u64,
    pub cpu_percent: f64,
    pub cpu_limit_percent: u32,
    pub pids: u64,
    pub pids_limit: u64,
    pub oom_kills: u64,
    pub cpu_throttled_usec: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectStatus {
    /// "Up" was pressed (starts at boot).
    pub running: bool,
    pub services: Vec<ServiceStatus>,
    pub disk_bytes: u64,
}

/// A port a container may publish on 127.0.0.1.
pub fn host_port(p: u16) -> Result<(), ValidationError> {
    if p < 1024 {
        return Err(ValidationError::Other(format!("port {p} is below 1024; use 1024-65535")));
    }
    if RESERVED_PORTS.contains(&p) {
        return Err(ValidationError::Other(format!("port {p} is used by the server itself; pick another")));
    }
    Ok(())
}

/// Limits a container project must have: no "unlimited" RAM, CPU or processes.
pub fn check_limits(l: &ResourceLimits) -> Result<(), ValidationError> {
    l.validate()?;
    if l.memory_mb == 0 || l.cpu_percent == 0 || l.tasks == 0 {
        return Err(ValidationError::Other("containers always need a RAM, CPU and process limit; choose a preset other than Unlimited".into()));
    }
    Ok(())
}

/// One container of a project, already validated.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Service {
    /// `[a-z0-9-]`, also the container name other services resolve.
    pub name: String,
    pub image: String,
    /// Build context below the data folder (Rebuild button).
    pub build: Option<Build>,
    pub command: Option<Vec<String>>,
    pub entrypoint: Option<Vec<String>>,
    pub env: Vec<(String, String)>,
    /// Env files below the data folder (compose `env_file`).
    pub env_files: Vec<String>,
    pub ports: Vec<Port>,
    pub mounts: Vec<Mount>,
    pub tmpfs: Vec<String>,
    pub depends_on: Vec<String>,
    /// Dependencies that must have finished successfully first (compose
    /// `condition: service_completed_successfully`), like a migration.
    pub after_completed: Vec<String>,
    /// Dependencies that must report healthy first (`service_healthy`).
    pub after_healthy: Vec<String>,
    pub user: Option<String>,
    pub working_dir: Option<String>,
    pub read_only: bool,
    /// Capabilities to drop (`ALL` drops every one).
    pub cap_drop: Vec<String>,
    pub restart: Restart,
    pub health: Option<Health>,
    pub stop_grace_secs: Option<u32>,
    pub shm_size_mb: Option<u32>,
    pub init: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Build {
    /// Relative to the data folder ("" = the data folder).
    pub context: String,
    pub dockerfile: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Port {
    /// Always published on 127.0.0.1.
    pub host: u16,
    pub container: u16,
    pub udp: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    /// Relative to the data folder, never empty, no `..`.
    pub source: String,
    pub target: String,
    pub read_only: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Restart {
    No,
    Always,
    #[default]
    OnFailure,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Health {
    /// Exec form (`CMD`) or one shell string (`CMD-SHELL`).
    pub test: HealthTest,
    pub interval_secs: u32,
    pub timeout_secs: u32,
    pub retries: u32,
    pub start_period_secs: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HealthTest {
    Exec(Vec<String>),
    Shell(String),
}

/// Everything to run one project.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Plan {
    pub services: Vec<Service>,
    /// Extra hardening (AI agents): read-only root, all capabilities
    /// dropped, keep-id user mapping.
    pub hardened: Option<Hardened>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hardened {
    /// The uid/gid the image's process runs as; the project user is mapped
    /// to it, so files in the data folder belong to the project user.
    pub uid: u32,
    pub gid: u32,
}

impl Plan {
    pub fn service_names(&self) -> Vec<String> {
        self.services.iter().map(|s| s.name.clone()).collect()
    }
    /// Every host port the plan publishes.
    pub fn host_ports(&self) -> Vec<u16> {
        self.services.iter().flat_map(|s| s.ports.iter().map(|p| p.host)).collect()
    }
}

/// `[a-z0-9-]`, 1-40, used for unit and container names.
pub fn service_name(s: &str) -> Result<(), ValidationError> {
    if !(1..=40).contains(&s.len()) || !s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') || s.starts_with('-') {
        return Err(ValidationError::Other(format!(
            "service name '{}' must be 1-40 lowercase letters, digits or '-'",
            s.chars().take(60).collect::<String>()
        )));
    }
    Ok(())
}

/// An image reference: registry/name:tag or @digest.
pub fn image_ref(s: &str) -> Result<(), ValidationError> {
    let ok = (1..=255).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./:@".contains(&b))
        && !s.starts_with(['-', '.', '/'])
        && !s.contains("..");
    if !ok {
        return Err(ValidationError::Other(format!("'{}' is not a valid image name", s.chars().take(80).collect::<String>())));
    }
    Ok(())
}

/// Environment variable name.
pub fn env_key(k: &str) -> Result<(), ValidationError> {
    let mut b = k.bytes();
    let first_ok = matches!(b.next(), Some(c) if c.is_ascii_alphabetic() || c == b'_');
    if !first_ok || k.len() > 128 || !k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'.' || c == b'-') {
        return Err(ValidationError::Other(format!("'{}' is not a valid environment variable name", k.chars().take(60).collect::<String>())));
    }
    Ok(())
}

/// Environment value: one line, at most 32 KB.
pub fn env_value(k: &str, v: &str) -> Result<(), ValidationError> {
    if v.len() > 32 * 1024 || v.contains(['\n', '\r', '\0']) {
        return Err(ValidationError::Other(format!("the value of {k} must be one line (at most 32 KB)")));
    }
    Ok(())
}

/// A path inside the container: absolute, no `..`, plain characters, not a
/// kernel file system.
pub fn container_path(p: &str) -> Result<(), ValidationError> {
    let bad = || ValidationError::Other(format!("'{}' is not an allowed path inside the container", p.chars().take(80).collect::<String>()));
    if !p.starts_with('/') || p.len() > 255 || p == "/" {
        return Err(bad());
    }
    if !p.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-@+".contains(&b)) || p.split('/').any(|c| c == "..") {
        return Err(bad());
    }
    for k in ["/proc", "/sys", "/dev"] {
        if p == k || p.starts_with(&format!("{k}/")) {
            return Err(bad());
        }
    }
    Ok(())
}

/// A path relative to the project's data folder: no `..`, no absolute
/// paths, plain characters. Returns it without `./` and trailing `/`.
pub fn data_path(p: &str) -> Result<String, ValidationError> {
    let bad = |why: &str| ValidationError::Other(format!("'{}' {why}", p.chars().take(80).collect::<String>()));
    if p.starts_with('/') || p.starts_with('~') {
        return Err(bad("is a path on the server; only folders inside the project's data folder may be mounted (write it as ./folder)"));
    }
    let mut parts = Vec::new();
    for c in p.split('/') {
        match c {
            "" | "." => {}
            ".." => return Err(bad("leaves the project's data folder ('..' is not allowed)")),
            c if c.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-@+".contains(&b)) && c.len() <= 100 => parts.push(c),
            _ => return Err(bad("contains characters that are not allowed")),
        }
    }
    if parts.len() > 16 {
        return Err(bad("is nested too deeply"));
    }
    Ok(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_paths_stay_inside() {
        assert_eq!(data_path("./uploads/").unwrap(), "uploads");
        assert_eq!(data_path("a/./b").unwrap(), "a/b");
        assert_eq!(data_path(".").unwrap(), "");
        for p in ["/etc", "../x", "a/../../b", "~/x", "a b", "a;b", "/var/run/docker.sock"] {
            assert!(data_path(p).is_err(), "{p}");
        }
    }

    #[test]
    fn container_paths() {
        assert!(container_path("/var/lib/data").is_ok());
        for p in ["/", "relative", "/proc", "/sys/fs", "/dev/sda", "/a/../b", "/a b", "/x$y"] {
            assert!(container_path(p).is_err(), "{p}");
        }
    }

    #[test]
    fn ports_and_limits() {
        assert!(host_port(80).is_err());
        assert!(host_port(3306).is_err());
        assert!(host_port(18080).is_ok());
        let mut l = ResourceLimits::preset(crate::limits::Preset::Unlimited);
        assert!(check_limits(&l).is_err());
        l = ResourceLimits::preset(crate::limits::Preset::Small);
        assert!(check_limits(&l).is_ok());
    }

    #[test]
    fn names() {
        assert!(service_name("web-1").is_ok());
        assert!(service_name("Web").is_err());
        assert!(service_name("a/b").is_err());
        assert!(image_ref("docker.io/n8nio/n8n:1.0.0").is_ok());
        assert!(image_ref("--privileged").is_err());
        assert!(env_key("API_KEY").is_ok());
        assert!(env_key("1X").is_err());
        assert!(env_key("A=B").is_err());
        assert!(env_value("K", "a\nb").is_err());
    }
}
