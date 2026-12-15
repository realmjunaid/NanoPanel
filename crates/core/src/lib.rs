//! Shared types for NanoPanel: product constants, validators and the
//! root-agent protocol. Nothing in here runs commands.

pub mod admin;
pub mod app;
pub mod backup;
pub mod clamav;
pub mod clone;
pub mod container;
pub mod cron;
pub mod db;
pub mod files;
pub mod git;
pub mod limits;
pub mod mariadb;
pub mod pgsettings;
pub mod protocol;
pub mod redis;
pub mod security;
pub mod site;
pub mod system;
pub mod update;
pub mod validate;

/// Product name. Change it here only.
pub const PRODUCT_NAME: &str = "NanoPanel";

/// Default paths used by the installer and both services.
pub mod paths {
    pub const CONFIG_DIR: &str = "/etc/nanopanel";
    pub const CONFIG_FILE: &str = "/etc/nanopanel/config.toml";
    pub const DATA_DIR: &str = "/var/lib/nanopanel";
    pub const AGENT_SOCKET: &str = "/run/nanopanel/agent.sock";
}
