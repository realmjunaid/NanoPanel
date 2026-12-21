//! Root-agent protocol. web-api sends one `AgentCommand` per request
//! as a length-prefixed JSON frame over a Unix socket; the agent answers
//! with one `AgentResponse`. Every command is a typed enum variant:
//! there is no way to send a free-form command string.

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::app::NodeVersion;
use crate::cron::{CronJob, CronRun};
use crate::db::{DbInfo, DbServer, TableInfo, WpAction};
use crate::files::{FileEntry, FileOp};
use crate::git::CommitRef;
use crate::site::{BackupReason, PhpVersion, SiteSpec};

/// Largest command frame the agent accepts (64 KiB).
pub const MAX_FRAME: u32 = 64 * 1024;
/// Largest answer frame (file listings, editor content, log tails).
pub const MAX_RESPONSE: u32 = 4 * 1024 * 1024;

/// Services the agent may report on. Adding one is a code change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManagedService {
    Nginx,
    OpenLiteSpeed,
    Mariadb,
    Postgresql,
    NanoPanel,
    Redis,
    Fail2ban,
    Clamav,
}

impl ManagedService {
    pub const ALL: [ManagedService; 8] = [
        ManagedService::Nginx,
        ManagedService::OpenLiteSpeed,
        ManagedService::Mariadb,
        ManagedService::Postgresql,
        ManagedService::NanoPanel,
        ManagedService::Redis,
        ManagedService::Fail2ban,
        ManagedService::Clamav,
    ];

    /// May be stopped and started from the Services page. Nginx, MariaDB and
    /// the panel itself are needed by everything else.
    pub fn can_toggle(self) -> bool {
        matches!(self, ManagedService::OpenLiteSpeed | ManagedService::Postgresql | ManagedService::Redis | ManagedService::Fail2ban | ManagedService::Clamav)
    }

    /// The systemd unit name. Fixed strings only.
    pub fn unit(self) -> &'static str {
        match self {
            ManagedService::Nginx => "nginx.service",
            ManagedService::OpenLiteSpeed => "lshttpd.service",
            ManagedService::Mariadb => "mariadb.service",
            ManagedService::Postgresql => "postgresql.service",
            ManagedService::NanoPanel => "nanopanel.service",
            ManagedService::Redis => "redis-server.service",
            ManagedService::Fail2ban => "fail2ban.service",
            // the scanner; freshclam and the socket follow it (clamav::power)
            ManagedService::Clamav => "clamav-daemon.service",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ManagedService::Nginx => "Nginx",
            ManagedService::OpenLiteSpeed => "OpenLiteSpeed",
            ManagedService::Mariadb => "MariaDB",
            ManagedService::Postgresql => "PostgreSQL",
            ManagedService::NanoPanel => "NanoPanel",
            ManagedService::Redis => "Redis",
            ManagedService::Fail2ban => "Fail2ban",
            ManagedService::Clamav => "ClamAV",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentCommand {
    Ping,
    ServiceStatus { service: ManagedService },
    /// Which web components are installed.
    WebStackStatus,
    /// Create or update a site: Linux user, folders, Nginx and OLS config.
    ApplySite { spec: SiteSpec },
    /// Back up, then remove a site (config, user, files). Backups are kept.
    RemoveSite { name: String },
    CreateBackup { name: String, reason: BackupReason },
    ListBackups { name: String },
    /// Back up the current state, then restore `file`.
    RestoreBackup { name: String, file: String },
    DeleteBackup { name: String, file: String },
    /// Copy a local backup to `<uploads>/<file>` for the browser to download.
    DownloadBackup { name: String, file: String },
    /// Keep the newest `keep` scheduled backups of a site (or of the panel).
    PruneBackups { name: String, keep: u32 },
    /// Keep `<uploads>/<upload>.put` (the panel's own backup, a .tar.gz) in
    /// the backup folder as `_panel-<time>-<reason>.tar.gz`.
    StorePanelBackup { upload: String, reason: BackupReason },
    FirewallStatus,
    /// Make UFW allow exactly what the config says (plus web and SSH).
    SetFirewall { config: crate::system::FirewallConfig },
    Fail2banStatus,
    /// Install fail2ban with jails for SSH, panel logins and wp-login.
    SetupFail2ban {
        panel_port: u16,
        /// New brute-force settings; None keeps the saved ones.
        #[serde(default)]
        brute_force: Option<crate::security::BruteForce>,
    },
    SecurityStatus,
    SetWebShield { web: crate::security::WebShield },
    SshSetPort { port: u16, panel_port: u16 },
    SshConfirmPort,
    SshCancelPort,
    SshSetPassword { enabled: bool },
    SshAddKey { key: String },
    SshRemoveKey { fingerprint: String },
    SetWaf { name: String, mode: crate::security::WafMode },
    /// New bans and SSH logins since the last call (for alerts).
    SecurityEvents,
    Unban { jail: String, ip: String },
    SwapStatus,
    /// size_mb 0 removes NanoPanel's swap file.
    SetSwap { size_mb: u32, swappiness: u32 },
    UpdatesStatus { refresh: bool },
    SetAutoUpdates { enabled: bool },
    JournalStatus,
    SetJournal { max_mb: u32, vacuum: bool },
    ServiceControl { service: ManagedService, action: crate::system::ServiceAction },
    // Phase 12: Redis, clone and staging
    RedisStatus,
    /// Install Redis if needed and put NanoPanel's settings in place.
    SetupRedis { max_mb: u32 },
    /// Give a site a Redis user (SHA-256 of its password) or remove it (None).
    SetRedisSite { site: String, password_hash: Option<String> },
    /// Point WordPress at Redis (object cache plugin) or turn it off (None).
    WpRedis { site: String, password: Option<String> },
    // ClamAV antivirus (Services page)
    ClamavStatus,
    /// Install clamav and clamav-daemon, fetch the signatures, and turn the
    /// scanner on when there is enough free memory.
    SetupClamav,
    /// Turn clamd and freshclam on (enable --now) or off (disable --now).
    ClamavPower { on: bool },
    /// Scan one project's folder with clamdscan.
    ClamavScan { site: String },
    /// Copy a site's files and databases (see `clone::CloneMode`).
    CloneSite { from: String, to: SiteSpec, dbs: Vec<crate::clone::DbCopy>, mode: crate::clone::CloneMode },
    // Phase 13: self-update
    UpdateStatus,
    /// Install the release in `<uploads>/<upload>.update` (checked against
    /// `sha256` again), keep the current binaries, restart both services.
    ApplyUpdate { upload: String, sha256: String, version: String },
    /// The panel started fine on `version`: the update is kept.
    UpdateHealthy { version: String },
    /// Put the kept previous binaries back and restart.
    RollbackUpdate,
    /// Off-server copies through rclone, encrypted with age.
    Remote { dest: crate::backup::RemoteDest, op: crate::backup::RemoteOp },
    /// Get or renew the Let's Encrypt certificate for every host of the site,
    /// then switch the site to HTTPS.
    IssueCert {
        name: String,
        method: CertMethod,
        email: Option<String>,
        cloudflare_token: Option<String>,
        /// Extra hosts with no DNS record yet (for example www of a subdomain)
        /// to leave out. Never the primary domain.
        #[serde(default)]
        skip_hosts: Vec<String>,
    },
    CertStatus { name: String },
    /// A one-time file in the Let's Encrypt webroot, served by every site at
    /// /.well-known/acme-challenge/nanopanel-probe-<token>. The panel fetches
    /// it through a domain to prove the domain reaches this server (also
    /// behind a proxy such as Cloudflare). Answers Done with the token.
    WriteDnsProbe,
    /// Point Nginx at the panel on `panel_port`, or remove it when `domain` is None.
    ApplyPanelDomain {
        domain: Option<String>,
        panel_port: u16,
        #[serde(default)]
        ssl: bool,
    },
    /// Certificate for the panel's own domain, then switch Nginx to HTTPS.
    IssuePanelCert {
        domain: String,
        panel_port: u16,
        method: CertMethod,
        email: Option<String>,
        cloudflare_token: Option<String>,
    },
    PanelCertStatus,
    /// Start a deploy of an uploaded zip (`upload` is the 64-hex file id in
    /// the uploads folder). Runs in the background; poll with DeployStatus.
    Deploy {
        name: String,
        upload: String,
        /// Set when the zip came from GitHub.
        #[serde(default)]
        commit: Option<CommitRef>,
    },
    DeployStatus { name: String, release: String },
    ListReleases { name: String },
    /// Switch back to an earlier good release.
    Rollback { name: String, release: String },
    /// Laravel/WordPress: clear the app's caches and reload OpenLiteSpeed so
    /// PHP drops old code (OPcache).
    ClearCache { name: String },
    /// Delete a kept release that is not live (its files and log, for good).
    DeleteRelease { name: String, release: String },
    AppControl { name: String, action: AppAction },
    AppStatus { name: String },
    AppLogs { name: String, lines: u32 },
    GetEnv { name: String },
    /// Replace the app's environment variables and restart it if running.
    SetEnv { name: String, vars: Vec<(String, String)> },
    /// Download and verify a Node.js runtime from nodejs.org.
    InstallNode { version: NodeVersion },
    /// Live use of RAM, CPU, processes and disk. The disk size is cached
    /// for 10 minutes unless `refresh_disk`.
    ResourceUsage { name: String, refresh_disk: bool },
    /// One monitoring sample of every project: cumulative CPU time, RAM,
    /// app state and the Nginx traffic since the previous sample.
    MetricsSample,
    DbServerStatus,
    /// Settings, live numbers and sizes for the MariaDB page.
    MariadbInfo,
    /// Last lines of the slow query log.
    MariadbSlowLog,
    /// Write 90-nanopanel.cnf and apply it to the running server.
    SetMariadb { settings: crate::mariadb::MariadbSettings },
    /// Connections each database user may open: saved for new databases and
    /// set on the users of `dbs`.
    SetMariadbLimit { limit: u32, dbs: Vec<String> },
    /// Restart; a config it cannot start with is rolled back.
    RestartMariadb,
    /// apt-get install mariadb-server, tuned to the server's RAM.
    InstallMariadb,
    /// PostgreSQL (standalone databases only): status, install, and the same actions as for MariaDB.
    PgServerStatus,
    InstallPostgres,
    /// One major version (see DbServer::versions); a newer one comes from the
    /// PostgreSQL apt repository, pinned to that version's packages.
    InstallPostgresVersion { version: u32 },
    /// The newer PostgreSQL client tools (pg_restore) from the PostgreSQL apt
    /// repository, pinned so the server packages stay Ubuntu's.
    InstallPgClient,
    /// Settings, live numbers and sizes for the PostgreSQL page.
    PgInfo,
    /// Last slow queries from PostgreSQL's log.
    PgSlowLog,
    /// Write 90-nanopanel.conf and reload it.
    SetPg { settings: crate::pgsettings::PgSettings },
    /// CONNECTION LIMIT for new database roles and the roles of `dbs`.
    SetPgLimit { limit: u32, dbs: Vec<String> },
    /// Restart; a config it cannot start with is rolled back.
    RestartPg,
    /// Stop one query of a standalone database.
    PgKill { db: String, pid: u32 },
    PgCreate { db: String, password: String },
    PgDrop { db: String },
    PgList,
    PgTables { db: String },
    PgSetPassword { db: String, password: String },
    PgExport { db: String },
    PgImport { db: String, password: String, upload: String },
    /// Database and user of the same name, the user only gets that database.
    CreateDatabase { site: String, db: String, password: String },
    /// Dumps it to the site's backup folder first.
    DropDatabase { site: String, db: String },
    ListDatabases { site: String },
    DbTables { site: String, db: String },
    SetDbPassword { site: String, db: String, password: String },
    /// Writes `<uploads>/<file>` (.sql.gz) for the panel to send; answers with the file name.
    ExportDatabase { site: String, db: String },
    /// Import an uploaded .sql or .sql.gz as the database's own user, after a dump.
    ImportDatabase { site: String, db: String, password: String, upload: String },
    InstallWordPress {
        name: String,
        db: String,
        password: String,
        url: String,
        title: String,
        admin_user: String,
        admin_email: String,
        admin_password: String,
    },
    WpCli { name: String, action: WpAction },
    /// Arm a one-time WordPress sign-in for `user`: the panel keeps the
    /// token, the site only gets its SHA-256 (valid for LOGIN_TTL_SECS).
    WpLogin { name: String, user: String, token_hash: String },
    /// One-click install of a server component (Services page).
    InstallComponent { component: Component },
    /// Remove server software (Services page). The panel checks first that
    /// no project or database uses it.
    UninstallComponent { component: Removable },
    /// Admin sign-in / password reset for Laravel, Node and Python projects.
    AppAdmin { name: String, action: crate::admin::AdminAction },
    /// File manager, as the site user, below the site's home.
    Files { name: String, op: FileOp },
    /// Replace the project's cron jobs (systemd timers).
    SetCronJobs { name: String, jobs: Vec<CronJob> },
    RunCronJob { name: String, id: u32 },
    CronStatus { name: String, ids: Vec<u32> },
    /// Last lines of a log, optionally only lines containing `filter`.
    ReadLog { name: String, source: LogSource, lines: u32, filter: Option<String> },
    /// Copy a whole log to the uploads folder; answers with File.
    DownloadLog { name: String, source: LogSource },
    // Containers (rootless Podman)
    /// Is Podman installed and ready (packages, limits delegation, AppArmor, firewall)?
    ContainerRuntimeStatus,
    /// Install Podman and its helpers, turn off root Podman's API socket,
    /// delegate cgroup limits to project users, allow user namespaces for
    /// podman through AppArmor, load the outbound firewall.
    InstallContainerRuntime,
    /// Create or update a container project: Linux user, definitions,
    /// firewall, Nginx. Compose apps send their compose.yml and .env (checked
    /// again here); agents send only secrets for their template.
    ApplyContainer {
        spec: SiteSpec,
        #[serde(default)]
        compose_text: Option<String>,
        #[serde(default)]
        env_text: Option<String>,
        /// Secret settings of an AI agent (API keys, tokens).
        #[serde(default)]
        secrets: Vec<(String, String)>,
        /// Dashboard login of an AI agent (Nginx basic auth, user "admin").
        #[serde(default)]
        dashboard_password: Option<String>,
    },
    ContainerControl { name: String, action: crate::container::ContainerAction },
    ContainerStatus { name: String },
    /// Last lines of one service (container output and its start errors).
    ContainerLogs { name: String, service: String, lines: u32 },
    /// Pause a project that used up its monthly bandwidth (509 page, bot or
    /// containers stopped), or bring it back.
    TrafficPause { name: String, paused: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum LogSource {
    NginxAccess,
    NginxError,
    /// OpenLiteSpeed vhost logs of a PHP site.
    PhpError,
    PhpAccess,
    /// systemd journal of an app.
    App,
    Cron { id: u32 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ResourceUsage {
    /// "cgroup" (systemd unit of an app) or "processes" (sum over the site user's processes).
    pub source: String,
    pub memory_bytes: u64,
    pub cpu_percent: f64,
    pub tasks: u64,
    pub disk_bytes: Option<u64>,
    pub disk_checked_at: Option<i64>,
    /// Times the kernel killed the app for hitting the RAM limit (since start).
    pub oom_kills: u64,
    /// Time the app was held back by the CPU limit (since start).
    pub cpu_throttled_usec: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppAction {
    Start,
    Stop,
    Restart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseState {
    Running,
    Ok,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseInfo {
    /// YYYYMMDD-HHMMSS
    pub id: String,
    pub created_at: i64,
    pub state: ReleaseState,
    /// Step being run, or the error.
    pub message: String,
    /// Serving traffic now.
    #[serde(default)]
    pub live: bool,
    /// GitHub commit this release was built from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<CommitRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeployProgress {
    pub release: ReleaseInfo,
    /// Tail of the deploy log.
    pub log: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppRunState {
    pub state: ServiceState,
    pub release: Option<String>,
    pub port: Option<u16>,
    /// Main process memory use in bytes, when running.
    pub memory: Option<u64>,
    pub since: Option<i64>,
    /// State of the background worker, when the app has one.
    #[serde(default)]
    pub worker: Option<ServiceState>,
    #[serde(default)]
    pub scheduler: Option<ServiceState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CertMethod {
    /// HTTP-01 through the Nginx webroot.
    Http,
    /// DNS-01 through the Cloudflare API.
    Cloudflare,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertInfo {
    pub exists: bool,
    pub not_after: Option<i64>,
    pub names: Vec<String>,
}

/// Keys whose values never go to a log.
const SECRET_KEYS: &[&str] = &["password", "pass", "token", "secret", "hash", "key", "vars", "settings", "credentials", "content", "text"];

fn redact(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Object(m) => {
            for (k, val) in m.iter_mut() {
                let lk = k.to_ascii_lowercase();
                if SECRET_KEYS.iter().any(|s| lk.contains(s)) && !val.is_null() {
                    *val = serde_json::Value::String("***".into());
                } else {
                    redact(val);
                }
            }
        }
        serde_json::Value::Array(a) => a.iter_mut().for_each(redact),
        _ => {}
    }
}

/// Server software the Services page can install with one click.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "component", rename_all = "snake_case", deny_unknown_fields)]
pub enum Component {
    /// OpenLiteSpeed (for PHP sites), locked to 127.0.0.1 behind Nginx.
    #[serde(rename = "openlitespeed")]
    OpenLiteSpeed,
    /// One PHP version (lsphp) with the usual extensions.
    Php { version: PhpVersion },
    /// python3 with venv and pip.
    Python,
    /// One Node.js version (official build, checksum checked).
    Node { version: NodeVersion },
}

/// Server software the Services page can remove. Nginx, MariaDB and the
/// panel are not here on purpose, and neither is python3 itself (Ubuntu needs it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "component", rename_all = "snake_case", deny_unknown_fields)]
pub enum Removable {
    /// OpenLiteSpeed and every PHP version with it.
    #[serde(rename = "openlitespeed")]
    OpenLiteSpeed,
    Php { version: PhpVersion },
    Node { version: crate::app::NodeVersion },
    /// python3-venv and python3-pip (never python3).
    PythonTools,
    Postgresql,
    Redis,
    Fail2ban,
    Clamav,
}

impl Removable {
    pub fn label(self) -> String {
        match self {
            Removable::OpenLiteSpeed => "OpenLiteSpeed".into(),
            Removable::Php { version } => format!("PHP {}", version.label()),
            Removable::Node { version } => format!("Node.js {}", version.major()),
            Removable::PythonTools => "Python venv and pip".into(),
            Removable::Postgresql => "PostgreSQL".into(),
            Removable::Redis => "Redis".into(),
            Removable::Fail2ban => "Fail2ban".into(),
            Removable::Clamav => "ClamAV".into(),
        }
    }
}

impl AgentCommand {
    /// The command as JSON with every secret-looking value replaced by
    /// `***`, for the agent's log.
    pub fn redacted(&self) -> String {
        let mut v = serde_json::to_value(self).unwrap_or(serde_json::Value::Null);
        redact(&mut v);
        v.to_string()
    }

    /// How long the web panel waits for an answer.
    pub fn timeout_secs(&self) -> u64 {
        match self {
            AgentCommand::Ping | AgentCommand::ServiceStatus { .. } | AgentCommand::WebStackStatus
            | AgentCommand::ListBackups { .. } | AgentCommand::DeleteBackup { .. } | AgentCommand::CertStatus { .. }
            | AgentCommand::PanelCertStatus | AgentCommand::WriteDnsProbe => 15,
            AgentCommand::DeployStatus { .. } | AgentCommand::ListReleases { .. } | AgentCommand::AppStatus { .. }
            | AgentCommand::AppLogs { .. } | AgentCommand::GetEnv { .. } | AgentCommand::Deploy { .. } => 30,
            AgentCommand::ClearCache { .. } => 900,
            AgentCommand::AppControl { .. } | AgentCommand::SetEnv { .. } | AgentCommand::Rollback { .. } | AgentCommand::DeleteRelease { .. } => 180,
            AgentCommand::ResourceUsage { .. } | AgentCommand::MetricsSample => 120,
            AgentCommand::SetMariadb { .. } | AgentCommand::SetMariadbLimit { .. } | AgentCommand::SetPg { .. } | AgentCommand::SetPgLimit { .. } | AgentCommand::PgKill { .. } => 120,
            AgentCommand::RestartMariadb | AgentCommand::RestartPg => 600,
            AgentCommand::MariadbInfo | AgentCommand::MariadbSlowLog | AgentCommand::PgInfo | AgentCommand::PgSlowLog | AgentCommand::DbServerStatus | AgentCommand::ListDatabases { .. } | AgentCommand::DbTables { .. } | AgentCommand::PgServerStatus | AgentCommand::PgList | AgentCommand::PgTables { .. } => 30,
            AgentCommand::CreateDatabase { .. } | AgentCommand::SetDbPassword { .. } | AgentCommand::PgCreate { .. } | AgentCommand::PgSetPassword { .. } => 60,
            AgentCommand::InstallPostgres | AgentCommand::InstallPostgresVersion { .. } | AgentCommand::InstallPgClient | AgentCommand::InstallMariadb | AgentCommand::InstallWordPress { .. } | AgentCommand::WpCli { .. } => 900,
            AgentCommand::WpLogin { .. } | AgentCommand::AppAdmin { .. } => 660,
            AgentCommand::InstallComponent { .. } | AgentCommand::UninstallComponent { .. } => 1800,
            AgentCommand::DropDatabase { .. } | AgentCommand::ExportDatabase { .. } | AgentCommand::ImportDatabase { .. }
            | AgentCommand::PgDrop { .. } | AgentCommand::PgExport { .. } | AgentCommand::PgImport { .. } => 3600,
            AgentCommand::IssueCert { .. } | AgentCommand::IssuePanelCert { .. } | AgentCommand::InstallNode { .. } => 300,
            AgentCommand::Files { .. } | AgentCommand::DownloadLog { .. } => 1800,
            AgentCommand::SetCronJobs { .. } | AgentCommand::RunCronJob { .. } | AgentCommand::CronStatus { .. } | AgentCommand::ReadLog { .. } => 60,
            AgentCommand::ApplySite { .. } | AgentCommand::ApplyPanelDomain { .. } => 120,
            AgentCommand::RemoveSite { .. } | AgentCommand::CreateBackup { .. } | AgentCommand::RestoreBackup { .. }
            | AgentCommand::DownloadBackup { .. } | AgentCommand::StorePanelBackup { .. } => 3600,
            AgentCommand::PruneBackups { .. } => 60,
            AgentCommand::FirewallStatus | AgentCommand::Fail2banStatus | AgentCommand::SwapStatus | AgentCommand::JournalStatus
            | AgentCommand::Unban { .. } | AgentCommand::SetAutoUpdates { .. } => 30,
            AgentCommand::SetFirewall { .. } | AgentCommand::SetJournal { .. } | AgentCommand::ServiceControl { .. } => 120,
            AgentCommand::SetSwap { .. } => 600,
            AgentCommand::ContainerRuntimeStatus => 30,
            AgentCommand::InstallContainerRuntime => 1800,
            AgentCommand::ApplyContainer { .. } => 600,
            AgentCommand::ContainerControl { .. } | AgentCommand::TrafficPause { .. } => 3600,
            AgentCommand::ContainerStatus { .. } | AgentCommand::ContainerLogs { .. } => 60,
            AgentCommand::RedisStatus | AgentCommand::SetRedisSite { .. } => 30,
            AgentCommand::SetupRedis { .. } | AgentCommand::WpRedis { .. } => 900,
            AgentCommand::ClamavStatus => 30,
            AgentCommand::ClamavPower { .. } => 180,
            AgentCommand::SetupClamav => 1800,
            AgentCommand::ClamavScan { .. } => 3 * 3600,
            AgentCommand::CloneSite { .. } => 6 * 3600,
            AgentCommand::UpdateStatus | AgentCommand::UpdateHealthy { .. } => 15,
            AgentCommand::ApplyUpdate { .. } | AgentCommand::RollbackUpdate => 300,
            AgentCommand::SetupFail2ban { .. } | AgentCommand::UpdatesStatus { .. } => 900,
            AgentCommand::SecurityStatus | AgentCommand::SecurityEvents => 30,
            AgentCommand::SetWebShield { .. } | AgentCommand::SshSetPort { .. } | AgentCommand::SshConfirmPort | AgentCommand::SshCancelPort
            | AgentCommand::SshSetPassword { .. } | AgentCommand::SshAddKey { .. } | AgentCommand::SshRemoveKey { .. } => 120,
            AgentCommand::SetWaf { .. } => 900,
            AgentCommand::Remote { op, .. } => match op {
                crate::backup::RemoteOp::Upload { .. } | crate::backup::RemoteOp::Download { .. } | crate::backup::RemoteOp::Verify { .. } => 6 * 3600,
                _ => 180,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupInfo {
    pub file: String,
    pub size: u64,
    pub created_at: i64,
    pub reason: BackupReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebStack {
    pub nginx: bool,
    pub openlitespeed: bool,
    pub php: Vec<PhpVersion>,
    #[serde(default)]
    pub node: Vec<NodeVersion>,
    #[serde(default)]
    pub python: bool,
}

/// Monitoring sample of one project. Counters (`cpu_usec`, `restarts`) are
/// cumulative; traffic counts cover the time since the agent's previous sample.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SiteSample {
    pub name: String,
    pub cpu_usec: u64,
    pub memory_bytes: u64,
    pub tasks: u64,
    pub disk_bytes: Option<u64>,
    /// Apps with a live release only.
    pub app_state: Option<ServiceState>,
    /// Times systemd restarted the app unit after a crash.
    pub restarts: u64,
    /// When the app unit last started (unix time).
    pub since: Option<i64>,
    pub requests: u64,
    pub bytes_out: u64,
    pub errors_5xx: u64,
    /// Container projects: processes killed for running out of memory
    /// inside its containers (cumulative).
    #[serde(default)]
    pub oom_kills: u64,
    /// Container projects: CPU periods and how many of them were throttled
    /// by the CPU limit (cumulative).
    #[serde(default)]
    pub cpu_periods: u64,
    #[serde(default)]
    pub cpu_throttled: u64,
    /// Bytes the project's Linux user sent to other hosts (not loopback),
    /// cumulative since the counter was loaded; None if not counted.
    #[serde(default)]
    pub net_out: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceState {
    Active,
    Inactive,
    Failed,
    Activating,
    NotInstalled,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AgentResponse {
    Pong { version: String },
    ServiceStatus { service: ManagedService, state: ServiceState },
    WebStack { stack: WebStack },
    Done { message: String },
    Backup { backup: BackupInfo },
    Backups { backups: Vec<BackupInfo> },
    Cert { cert: CertInfo },
    Release { release: ReleaseInfo },
    Releases { releases: Vec<ReleaseInfo> },
    Deploy { progress: DeployProgress },
    App { app: AppRunState },
    Logs { text: String },
    Env { vars: Vec<(String, String)> },
    Usage { usage: ResourceUsage },
    Samples { samples: Vec<SiteSample> },
    RemoteFiles { files: Vec<crate::backup::RemoteFile> },
    Firewall { info: crate::system::FirewallStatus },
    Fail2ban { info: crate::system::Fail2banStatus },
    Security { info: crate::security::SecurityInfo },
    Ssh { info: crate::security::SshStatus },
    SecurityEvents { events: Vec<crate::security::SecurityEvent> },
    Swap { info: crate::system::SwapStatus },
    Updates { info: crate::system::UpdatesStatus },
    Journal { info: crate::system::JournalStatus },
    ContainerRuntime { info: crate::container::RuntimeStatus },
    ContainerState { state: crate::container::ProjectStatus },
    Redis { info: crate::redis::RedisStatus },
    Clamav { info: crate::clamav::ClamavStatus },
    ClamavScan { result: crate::clamav::ScanResult },
    Update { info: crate::update::UpdateState },
    DbServer { server: DbServer },
    Mariadb { info: Box<crate::mariadb::MariadbInfo> },
    Postgres { info: Box<crate::pgsettings::PgInfo> },
    Databases { dbs: Vec<DbInfo> },
    Tables { tables: Vec<TableInfo> },
    File { file: String, size: u64 },
    Entries { entries: Vec<FileEntry> },
    Text { text: String },
    CronRuns { runs: Vec<CronRun> },
    Error { message: String },
}

#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("frame too large ({0} bytes)")]
    TooLarge(u32),
    #[error("bad json: {0}")]
    Json(#[from] serde_json::Error),
}

pub async fn write_frame<W: AsyncWrite + Unpin, T: Serialize>(w: &mut W, v: &T) -> Result<(), FrameError> {
    write_frame_max(w, v, MAX_FRAME).await
}

pub async fn read_frame<R: AsyncRead + Unpin, T: for<'de> Deserialize<'de>>(r: &mut R) -> Result<T, FrameError> {
    read_frame_max(r, MAX_FRAME).await
}

pub async fn write_frame_max<W: AsyncWrite + Unpin, T: Serialize>(w: &mut W, v: &T, max: u32) -> Result<(), FrameError> {
    let body = serde_json::to_vec(v)?;
    let len = u32::try_from(body.len()).map_err(|_| FrameError::TooLarge(u32::MAX))?;
    if len > max {
        return Err(FrameError::TooLarge(len));
    }
    w.write_all(&len.to_be_bytes()).await?;
    w.write_all(&body).await?;
    w.flush().await?;
    Ok(())
}

pub async fn read_frame_max<R: AsyncRead + Unpin, T: for<'de> Deserialize<'de>>(r: &mut R, max: u32) -> Result<T, FrameError> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).await?;
    let len = u32::from_be_bytes(len);
    if len > max {
        return Err(FrameError::TooLarge(len));
    }
    let mut buf = vec![0u8; len as usize];
    r.read_exact(&mut buf).await?;
    Ok(serde_json::from_slice(&buf)?)
}

#[cfg(test)]
mod tests {
    #[test]
    fn redacted_hides_secrets() {
        let c = AgentCommand::CreateDatabase { site: "a".into(), db: "a_db".into(), password: "hunter2hunter2".into() };
        let r = c.redacted();
        assert!(!r.contains("hunter2"), "{r}");
        assert!(r.contains("a_db"), "{r}");
        let w = AgentCommand::WpRedis { site: "s".into(), password: Some("topsecretvalue".into()) };
        assert!(!w.redacted().contains("topsecretvalue"));
        let h = AgentCommand::SetRedisSite { site: "s".into(), password_hash: Some("abcdef".into()) };
        assert!(!h.redacted().contains("abcdef"));
    }
    use super::*;

    #[test]
    fn rejects_unknown_commands_and_fields() {
        assert!(serde_json::from_str::<AgentCommand>(r#"{"cmd":"exec","line":"rm -rf /"}"#).is_err());
        assert!(serde_json::from_str::<AgentCommand>(r#"{"cmd":"service_status","service":"sshd"}"#).is_err());
        assert!(serde_json::from_str::<AgentCommand>(r#"{"cmd":"service_status","service":"nginx","extra":1}"#).is_err());
        assert_eq!(
            serde_json::from_str::<AgentCommand>(r#"{"cmd":"service_status","service":"nginx"}"#).unwrap(),
            AgentCommand::ServiceStatus { service: ManagedService::Nginx }
        );
    }

    #[tokio::test]
    async fn frame_roundtrip_and_limit() {
        let (mut a, mut b) = tokio::io::duplex(1 << 20);
        write_frame(&mut a, &AgentCommand::Ping).await.unwrap();
        let got: AgentCommand = read_frame(&mut b).await.unwrap();
        assert_eq!(got, AgentCommand::Ping);

        // oversized length prefix is refused before allocating
        a.write_all(&(MAX_FRAME + 1).to_be_bytes()).await.unwrap();
        let err = read_frame::<_, AgentCommand>(&mut b).await.unwrap_err();
        assert!(matches!(err, FrameError::TooLarge(_)));
    }
}
