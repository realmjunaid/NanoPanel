//! NanoPanel root agent: a small privileged daemon. It listens on a Unix
//! socket, accepts only connections from allowed UIDs (checked with
//! SO_PEERCRED), and runs only the typed commands in
//! `nanopanel_core::protocol::AgentCommand`. Commands are spawned with
//! separate arguments, never through a shell.

pub mod app_admin;
pub mod apps;
pub mod clamav;
pub mod laravel_deploy;
pub mod static_deploy;
pub mod clone;
pub mod components;
pub mod container_projects;
pub mod containers;
pub mod escape;
pub mod databases;
pub mod postgres;
pub mod files;
pub mod fsops;
pub mod host;
pub mod dbconf;
pub mod mariadb;
pub mod pgsettings;
pub mod metrics;
pub mod netguard;
pub mod pkg;
pub mod redis;
pub mod remote;
pub mod security;
pub mod sites;
pub mod system;
pub mod testing;
pub mod traffic;
pub mod update;
pub mod usage;
pub mod wordpress;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use nanopanel_core::protocol::{
    read_frame, write_frame_max, AgentCommand, FrameError, MAX_RESPONSE, AgentResponse, ManagedService, ServiceState,
};
use tokio::net::{UnixListener, UnixStream};
use tokio::process::Command;

/// Runs system commands. A trait so tests can replace systemctl.
pub trait SystemOps: Send + Sync + 'static {
    fn service_state(&self, service: ManagedService)
        -> std::pin::Pin<Box<dyn std::future::Future<Output = ServiceState> + Send + '_>>;
}

/// The real implementation, backed by `systemctl`.
pub struct Systemd;

impl SystemOps for Systemd {
    fn service_state(&self, service: ManagedService)
        -> std::pin::Pin<Box<dyn std::future::Future<Output = ServiceState> + Send + '_>> {
        Box::pin(async move {
            // PostgreSQL: the clusters, not the always-"active" umbrella unit
            let mut units = vec![service.unit().to_string()];
            if service == ManagedService::Postgresql {
                let c = postgres::cluster_units(&sites::Paths::system().pg_conf);
                if !c.is_empty() {
                    units = c;
                }
            }
            let mut states = Vec::new();
            for unit in &units {
                let out = Command::new("systemctl")
                    .arg("show")
                    .arg("--property=LoadState,ActiveState")
                    .arg("--value")
                    .arg(unit)
                    .env_clear()
                    .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
                    .output();
                states.push(match tokio::time::timeout(Duration::from_secs(5), out).await {
                    Ok(Ok(o)) => parse_systemctl_show(&String::from_utf8_lossy(&o.stdout)),
                    _ => ServiceState::Unknown,
                });
            }
            combine_states(&states)
        })
    }
}

/// One state for several units: active when any is, else the first problem.
pub fn combine_states(states: &[ServiceState]) -> ServiceState {
    if states.contains(&ServiceState::Active) {
        return ServiceState::Active;
    }
    for s in [ServiceState::Failed, ServiceState::Activating, ServiceState::Inactive, ServiceState::NotInstalled] {
        if states.contains(&s) {
            return s;
        }
    }
    ServiceState::Unknown
}

/// `systemctl show --value` prints LoadState then ActiveState, one per line.
pub fn parse_systemctl_show(out: &str) -> ServiceState {
    let mut lines = out.lines().map(str::trim);
    let load = lines.next().unwrap_or("");
    let active = lines.next().unwrap_or("");
    if load == "not-found" {
        return ServiceState::NotInstalled;
    }
    match active {
        "active" | "reloading" => ServiceState::Active,
        "inactive" | "deactivating" => ServiceState::Inactive,
        "failed" => ServiceState::Failed,
        "activating" => ServiceState::Activating,
        _ => ServiceState::Unknown,
    }
}

pub struct AgentConfig {
    pub socket: PathBuf,
    /// UIDs allowed to connect. Root (0) is always allowed.
    pub allowed_uids: Vec<u32>,
    /// Group that owns the socket (the panel's service group), if any.
    pub socket_gid: Option<u32>,
}

/// Everything a request handler needs.
pub struct Agent {
    pub ops: Arc<dyn SystemOps>,
    pub host: Arc<dyn host::Host>,
    pub paths: sites::Paths,
    /// Mutating commands run one at a time.
    pub lock: tokio::sync::Mutex<()>,
    /// Sites with a deploy running in the background.
    pub deploys: std::sync::Mutex<std::collections::HashSet<String>>,
    pub disk_cache: usage::DiskCache,
    pub log_cursors: metrics::LogCursors,
}

impl Agent {
    pub fn new(ops: Arc<dyn SystemOps>, host: Arc<dyn host::Host>, paths: sites::Paths) -> Arc<Agent> {
        Arc::new(Agent { ops, host, paths, lock: tokio::sync::Mutex::new(()), deploys: Default::default(), disk_cache: Default::default(), log_cursors: Default::default() })
    }
}

fn ssh(r: sites::R<nanopanel_core::security::SshStatus>) -> AgentResponse {
    match r {
        Ok(info) => AgentResponse::Ssh { info },
        Err(message) => AgentResponse::Error { message },
    }
}

fn done(r: sites::R<String>) -> AgentResponse {
    match r {
        Ok(message) => AgentResponse::Done { message },
        Err(message) => AgentResponse::Error { message },
    }
}

pub async fn handle(cmd: AgentCommand, agent: &Arc<Agent>) -> AgentResponse {
    match cmd {
        AgentCommand::Ping => AgentResponse::Pong { version: env!("CARGO_PKG_VERSION").to_string() },
        AgentCommand::ServiceStatus { service } => AgentResponse::ServiceStatus {
            service,
            state: agent.ops.service_state(service).await,
        },
        AgentCommand::WebStackStatus => AgentResponse::WebStack { stack: sites::web_stack(agent.host.as_ref(), &agent.paths) },
        AgentCommand::CertStatus { name } => match sites::cert_status(agent.host.as_ref(), &agent.paths, &name) {
            Ok(cert) => AgentResponse::Cert { cert },
            Err(message) => AgentResponse::Error { message },
        },
        AgentCommand::WriteDnsProbe => match sites::write_dns_probe(&agent.paths) {
            Ok(message) => AgentResponse::Done { message },
            Err(message) => AgentResponse::Error { message },
        },
        AgentCommand::PanelCertStatus => match sites::panel_cert_status(agent.host.as_ref(), &agent.paths) {
            Ok(cert) => AgentResponse::Cert { cert },
            Err(message) => AgentResponse::Error { message },
        },
        AgentCommand::ListBackups { name } => match sites::list_backups(&agent.paths, &name) {
            Ok(backups) => AgentResponse::Backups { backups },
            Err(message) => AgentResponse::Error { message },
        },
        AgentCommand::DeployStatus { name, release } => match apps::deploy_status(&agent.paths, &name, &release) {
            Ok(progress) => AgentResponse::Deploy { progress },
            Err(message) => AgentResponse::Error { message },
        },
        AgentCommand::ListReleases { name } => match apps::list_releases(&agent.paths, &name) {
            Ok(releases) => AgentResponse::Releases { releases },
            Err(message) => AgentResponse::Error { message },
        },
        AgentCommand::GetEnv { name } => match apps::get_env(&agent.paths, &name) {
            Ok(vars) => AgentResponse::Env { vars },
            Err(message) => AgentResponse::Error { message },
        },
        AgentCommand::AppStatus { name } => {
            let a = agent.clone();
            blocking(move || match apps::status(a.host.as_ref(), &a.paths, &name) {
                Ok(app) => AgentResponse::App { app },
                Err(message) => AgentResponse::Error { message },
            })
            .await
        }
        AgentCommand::ResourceUsage { name, refresh_disk } => {
            let a = agent.clone();
            blocking(move || match usage::usage(a.host.as_ref(), &a.paths, &a.disk_cache, &name, refresh_disk) {
                Ok(usage) => AgentResponse::Usage { usage },
                Err(message) => AgentResponse::Error { message },
            })
            .await
        }
        AgentCommand::MetricsSample => {
            let a = agent.clone();
            blocking(move || AgentResponse::Samples { samples: metrics::sample_all(a.host.as_ref(), &a.paths, &a.disk_cache, &a.log_cursors) }).await
        }
        AgentCommand::DbServerStatus => {
            let a = agent.clone();
            blocking(move || AgentResponse::DbServer { server: databases::server_status(a.host.as_ref()) }).await
        }
        AgentCommand::MariadbInfo => {
            let a = agent.clone();
            blocking(move || AgentResponse::Mariadb { info: Box::new(mariadb::info(a.host.as_ref(), &a.paths)) }).await
        }
        AgentCommand::MariadbSlowLog => {
            let a = agent.clone();
            blocking(move || match mariadb::slow_log(&a.paths) {
                Ok(text) => AgentResponse::Text { text },
                Err(message) => AgentResponse::Error { message },
            })
            .await
        }
        AgentCommand::PgInfo => {
            let a = agent.clone();
            blocking(move || AgentResponse::Postgres { info: Box::new(pgsettings::info(a.host.as_ref(), &a.paths)) }).await
        }
        AgentCommand::PgSlowLog => {
            let a = agent.clone();
            blocking(move || match pgsettings::slow_log(&a.paths) {
                Ok(text) => AgentResponse::Text { text },
                Err(message) => AgentResponse::Error { message },
            })
            .await
        }
        AgentCommand::PgServerStatus => {
            let a = agent.clone();
            blocking(move || AgentResponse::DbServer { server: postgres::server_status(a.host.as_ref(), &a.paths) }).await
        }
        AgentCommand::PgList => {
            let a = agent.clone();
            blocking(move || match postgres::list(a.host.as_ref()) {
                Ok(dbs) => AgentResponse::Databases { dbs },
                Err(message) => AgentResponse::Error { message },
            })
            .await
        }
        AgentCommand::PgTables { db } => {
            let a = agent.clone();
            blocking(move || match postgres::tables(a.host.as_ref(), &a.paths, &db) {
                Ok(tables) => AgentResponse::Tables { tables },
                Err(message) => AgentResponse::Error { message },
            })
            .await
        }
        AgentCommand::ListDatabases { site } => {
            let a = agent.clone();
            blocking(move || match databases::list(a.host.as_ref(), &a.paths, &site) {
                Ok(dbs) => AgentResponse::Databases { dbs },
                Err(message) => AgentResponse::Error { message },
            })
            .await
        }
        AgentCommand::DbTables { site, db } => {
            let a = agent.clone();
            blocking(move || match databases::tables(a.host.as_ref(), &a.paths, &site, &db) {
                Ok(tables) => AgentResponse::Tables { tables },
                Err(message) => AgentResponse::Error { message },
            })
            .await
        }
        AgentCommand::AppLogs { name, lines } => {
            let a = agent.clone();
            blocking(move || match apps::logs(a.host.as_ref(), &a.paths, &name, lines) {
                Ok(text) => AgentResponse::Logs { text },
                Err(message) => AgentResponse::Error { message },
            })
            .await
        }
        AgentCommand::Files { name, op } => {
            let a = agent.clone();
            blocking(move || match files::file_op(a.host.as_ref(), &a.paths, &name, &op) {
                Ok(files::FileResult::Entries(entries)) => AgentResponse::Entries { entries },
                Ok(files::FileResult::Text(text)) => AgentResponse::Text { text },
                Ok(files::FileResult::File { file, size }) => AgentResponse::File { file, size },
                Ok(files::FileResult::Done(message)) => AgentResponse::Done { message },
                Err(message) => AgentResponse::Error { message },
            })
            .await
        }
        AgentCommand::RunCronJob { name, id } => {
            let a = agent.clone();
            blocking(move || done(files::run_cron(a.host.as_ref(), &a.paths, &name, id))).await
        }
        AgentCommand::CronStatus { name, ids } => {
            let a = agent.clone();
            blocking(move || match files::cron_status(a.host.as_ref(), &a.paths, &name, &ids) {
                Ok(runs) => AgentResponse::CronRuns { runs },
                Err(message) => AgentResponse::Error { message },
            })
            .await
        }
        AgentCommand::ReadLog { name, source, lines, filter } => {
            let a = agent.clone();
            blocking(move || match files::read_log(a.host.as_ref(), &a.paths, &name, &source, lines, filter.as_deref()) {
                Ok(text) => AgentResponse::Text { text },
                Err(message) => AgentResponse::Error { message },
            })
            .await
        }
        AgentCommand::DownloadLog { name, source } => {
            let a = agent.clone();
            blocking(move || match files::download_log(a.host.as_ref(), &a.paths, &name, &source) {
                Ok((file, size)) => AgentResponse::File { file, size },
                Err(message) => AgentResponse::Error { message },
            })
            .await
        }
        AgentCommand::Remote { dest, op } => {
            let a = agent.clone();
            blocking(move || remote::remote(a.host.as_ref(), &a.paths, &dest, &op).unwrap_or_else(|message| AgentResponse::Error { message })).await
        }
        AgentCommand::FirewallStatus => {
            let a = agent.clone();
            blocking(move || AgentResponse::Firewall { info: system::firewall_status(a.host.as_ref(), &a.paths) }).await
        }
        AgentCommand::Fail2banStatus => {
            let a = agent.clone();
            blocking(move || AgentResponse::Fail2ban { info: system::fail2ban_status(a.host.as_ref()) }).await
        }
        AgentCommand::SwapStatus => {
            let a = agent.clone();
            blocking(move || AgentResponse::Swap { info: system::swap_status(&a.paths) }).await
        }
        AgentCommand::JournalStatus => {
            let a = agent.clone();
            blocking(move || AgentResponse::Journal { info: system::journal_status(a.host.as_ref(), &a.paths) }).await
        }
        AgentCommand::UpdatesStatus { refresh: false } => {
            let a = agent.clone();
            blocking(move || match system::updates_status(a.host.as_ref(), &a.paths, false) {
                Ok(info) => AgentResponse::Updates { info },
                Err(message) => AgentResponse::Error { message },
            })
            .await
        }
        AgentCommand::UpdateStatus => {
            let a = agent.clone();
            blocking(move || AgentResponse::Update { info: update::status(&a.paths) }).await
        }
        AgentCommand::UpdateHealthy { version } => {
            let a = agent.clone();
            blocking(move || done(update::healthy(&a.paths, &version))).await
        }
        AgentCommand::ClamavStatus => {
            let a = agent.clone();
            blocking(move || AgentResponse::Clamav { info: clamav::status(a.host.as_ref(), &a.paths) }).await
        }
        // long, and needs no package lock: runs beside other work
        AgentCommand::ClamavScan { site } => {
            let a = agent.clone();
            blocking(move || match clamav::scan(a.host.as_ref(), &a.paths, &site) {
                Ok(result) => AgentResponse::ClamavScan { result },
                Err(message) => AgentResponse::Error { message },
            })
            .await
        }
        AgentCommand::RedisStatus => {
            let a = agent.clone();
            blocking(move || AgentResponse::Redis { info: redis::status(a.host.as_ref(), &a.paths) }).await
        }
        AgentCommand::ContainerRuntimeStatus => {
            let a = agent.clone();
            blocking(move || AgentResponse::ContainerRuntime { info: containers::status(a.host.as_ref(), &a.paths) }).await
        }
        AgentCommand::ContainerStatus { name } => {
            let a = agent.clone();
            blocking(move || match container_projects::status(a.host.as_ref(), &a.paths, &name) {
                Ok(state) => AgentResponse::ContainerState { state },
                Err(message) => AgentResponse::Error { message },
            })
            .await
        }
        AgentCommand::ContainerLogs { name, service, lines } => {
            let a = agent.clone();
            blocking(move || match container_projects::logs(a.host.as_ref(), &a.paths, &name, &service, lines) {
                Ok(text) => AgentResponse::Text { text },
                Err(message) => AgentResponse::Error { message },
            })
            .await
        }
        // pulls and builds take minutes: not under the global lock (one
        // project action at a time has its own lock)
        AgentCommand::ContainerControl { name, action } => {
            let a = agent.clone();
            blocking(move || done(container_projects::control_locked(a.host.as_ref(), &a.paths, &name, action))).await
        }
        AgentCommand::TrafficPause { name, paused } => {
            let a = agent.clone();
            blocking(move || done(traffic::set_paused(a.host.as_ref(), &a.paths, &name, paused))).await
        }
        AgentCommand::SecurityStatus => {
            let a = agent.clone();
            blocking(move || AgentResponse::Security { info: security::status(a.host.as_ref(), &a.paths) }).await
        }
        AgentCommand::SecurityEvents => {
            let a = agent.clone();
            blocking(move || AgentResponse::SecurityEvents { events: security::take_events(a.host.as_ref(), &a.paths) }).await
        }
        AgentCommand::Unban { jail, ip } => {
            let a = agent.clone();
            blocking(move || done(system::unban(a.host.as_ref(), &jail, &ip))).await
        }
        AgentCommand::DownloadBackup { name, file } => {
            let a = agent.clone();
            blocking(move || match remote::download_backup(a.host.as_ref(), &a.paths, &name, &file) {
                Ok((file, size)) => AgentResponse::File { file, size },
                Err(message) => AgentResponse::Error { message },
            })
            .await
        }
        AgentCommand::PruneBackups { name, keep } => {
            let a = agent.clone();
            blocking(move || done(remote::prune_local(&a.paths, &name, keep))).await
        }
        AgentCommand::StorePanelBackup { upload, reason } => {
            let a = agent.clone();
            blocking(move || match remote::store_panel_backup(&a.paths, &upload, reason) {
                Ok(backup) => AgentResponse::Backup { backup },
                Err(message) => AgentResponse::Error { message },
            })
            .await
        }
        other => {
            let _guard = agent.lock.lock().await;
            let a = agent.clone();
            let res = tokio::task::spawn_blocking(move || {
                let (h, p) = (a.host.as_ref(), &a.paths);
                match other {
                    AgentCommand::ApplySite { spec } => done(sites::apply_site(h, p, &spec)),
                    AgentCommand::RemoveSite { name } if a.deploys.lock().unwrap().contains(&name) => {
                        AgentResponse::Error { message: "a deploy is running; wait for it to finish".into() }
                    }
                    AgentCommand::RemoveSite { name } => done(sites::remove_site(h, p, &name)),
                    AgentCommand::CreateBackup { name, reason } => match sites::create_backup(h, p, &name, reason) {
                        Ok(backup) => AgentResponse::Backup { backup },
                        Err(message) => AgentResponse::Error { message },
                    },
                    AgentCommand::RestoreBackup { name, file } => done(sites::restore_backup(h, p, &name, &file)),
                    AgentCommand::DeleteBackup { name, file } => done(sites::delete_backup(p, &name, &file)),
                    AgentCommand::IssueCert { name, method, email, cloudflare_token, skip_hosts } => {
                        done(sites::issue_cert(h, p, &name, method, email.as_deref(), cloudflare_token.as_deref(), &skip_hosts))
                    }
                    AgentCommand::ApplyPanelDomain { domain, panel_port, ssl } => {
                        done(sites::apply_panel_domain(h, p, domain.as_deref(), panel_port, ssl))
                    }
                    AgentCommand::IssuePanelCert { domain, panel_port, method, email, cloudflare_token } => done(sites::issue_panel_cert(
                        h,
                        p,
                        &domain,
                        panel_port,
                        method,
                        email.as_deref(),
                        cloudflare_token.as_deref(),
                    )),
                    AgentCommand::Deploy { name, upload, commit } => match apps::start_deploy(&a, &name, &upload, commit) {
                        Ok(release) => AgentResponse::Release { release },
                        Err(message) => AgentResponse::Error { message },
                    },
                    AgentCommand::Rollback { name, release } => done(apps::rollback(&a, &name, &release)),
                    AgentCommand::ClearCache { name } => done(laravel_deploy::clear_cache_site(h, p, &name)),
                    AgentCommand::DeleteRelease { name, release } => done(apps::delete_release(&a, &name, &release)),
                    AgentCommand::AppControl { name, action } => done(apps::control(h, p, &name, action)),
                    AgentCommand::SetEnv { name, vars } => done(apps::set_env(h, p, &name, &vars)),
                    AgentCommand::InstallNode { version } => done(apps::install_node(h, p, version, None)),
                    AgentCommand::InstallMariadb => done(databases::install_mariadb(h, p)),
                    AgentCommand::SetMariadb { settings } => done(mariadb::save(h, p, &settings)),
                    AgentCommand::SetMariadbLimit { limit, dbs } => done(mariadb::set_limit(h, p, limit, &dbs)),
                    AgentCommand::RestartMariadb => done(mariadb::restart(h, p)),
                    AgentCommand::InstallPostgres => done(postgres::install(h, p)),
                    AgentCommand::InstallPostgresVersion { version } => done(postgres::install_version(h, p, version)),
                    AgentCommand::InstallPgClient => done(postgres::install_newer_client(h, p)),
                    AgentCommand::SetPg { settings } => done(pgsettings::save(h, p, &settings)),
                    AgentCommand::SetPgLimit { limit, dbs } => done(pgsettings::set_limit(h, p, limit, &dbs)),
                    AgentCommand::RestartPg => done(pgsettings::restart(h, p)),
                    AgentCommand::PgKill { db, pid } => done(pgsettings::kill(h, p, &db, pid)),
                    AgentCommand::PgCreate { db, password } => done(postgres::create(h, p, &db, &password)),
                    AgentCommand::PgDrop { db } => done(postgres::drop(h, p, &db)),
                    AgentCommand::PgSetPassword { db, password } => done(postgres::set_password(h, p, &db, &password)),
                    AgentCommand::PgExport { db } => match postgres::export(h, p, &db) {
                        Ok((file, size)) => AgentResponse::File { file, size },
                        Err(message) => AgentResponse::Error { message },
                    },
                    AgentCommand::PgImport { db, password, upload } => done(postgres::import(h, p, &db, &password, &upload)),
                    AgentCommand::CreateDatabase { site, db, password } => done(databases::create(h, p, &site, &db, &password)),
                    AgentCommand::DropDatabase { site, db } => done(databases::drop(h, p, &site, &db)),
                    AgentCommand::SetDbPassword { site, db, password } => done(databases::set_password(h, p, &site, &db, &password)),
                    AgentCommand::ExportDatabase { site, db } => match databases::export(h, p, &site, &db) {
                        Ok((file, size)) => AgentResponse::File { file, size },
                        Err(message) => AgentResponse::Error { message },
                    },
                    AgentCommand::ImportDatabase { site, db, password, upload } => done(databases::import(h, p, &site, &db, &password, &upload)),
                    AgentCommand::InstallWordPress { name, db, password, url, title, admin_user, admin_email, admin_password } => {
                        done(wordpress::install(h, p, &name, &db, &password, &url, &title, &admin_user, &admin_email, &admin_password))
                    }
                    AgentCommand::WpCli { name, action } => done(wordpress::cli(h, p, &name, &action)),
                    AgentCommand::WpLogin { name, user, token_hash } => done(wordpress::arm_login(h, p, &name, &user, &token_hash)),
                    AgentCommand::AppAdmin { name, action } => done(app_admin::run(h, p, &name, &action)),
                    AgentCommand::InstallComponent { component } => done(components::install(h, p, component)),
                    AgentCommand::UninstallComponent { component } => done(components::uninstall(h, p, component)),
                    AgentCommand::SetCronJobs { name, jobs } => done(files::set_cron(h, p, &name, &jobs)),
                    AgentCommand::SetFirewall { config } => done(system::set_firewall(h, p, &config)),
                    AgentCommand::SetupFail2ban { panel_port, brute_force } => done(security::setup_fail2ban(h, p, panel_port, brute_force.as_ref())),
                    AgentCommand::SetWebShield { web } => done(security::set_web(h, p, &web)),
                    AgentCommand::SetWaf { name, mode } => done(security::set_waf(h, p, &name, mode)),
                    AgentCommand::SshSetPort { port, panel_port } => ssh(security::ssh_set_port(h, p, port, panel_port)),
                    AgentCommand::SshConfirmPort => ssh(security::ssh_confirm_port(h, p)),
                    AgentCommand::SshCancelPort => ssh(security::ssh_cancel_port(h, p)),
                    AgentCommand::SshSetPassword { enabled } => ssh(security::ssh_set_password(h, p, enabled)),
                    AgentCommand::SshAddKey { key } => ssh(security::ssh_add_key(h, p, &key)),
                    AgentCommand::SshRemoveKey { fingerprint } => ssh(security::ssh_remove_key(h, p, &fingerprint)),
                    AgentCommand::SetSwap { size_mb, swappiness } => done(system::set_swap(h, p, size_mb, swappiness)),
                    // apt-get update and installs hold the dpkg lock: one at a time
                    AgentCommand::UpdatesStatus { refresh } => match system::updates_status(h, p, refresh) {
                        Ok(info) => AgentResponse::Updates { info },
                        Err(message) => AgentResponse::Error { message },
                    },
                    AgentCommand::SetAutoUpdates { enabled } => done(system::set_auto_updates(h, p, enabled)),
                    AgentCommand::SetJournal { max_mb, vacuum } => done(system::set_journal(h, p, max_mb, vacuum)),
                    AgentCommand::SetupRedis { max_mb } => done(redis::setup(h, p, max_mb)),
                    AgentCommand::SetupClamav => done(clamav::setup(h, p)),
                    AgentCommand::ClamavPower { on } => done(clamav::power(h, p, on)),
                    AgentCommand::SetRedisSite { site, password_hash } => done(redis::set_site(h, p, &site, password_hash.as_deref())),
                    AgentCommand::WpRedis { site, password } => done(redis::wp_redis(h, p, &site, password.as_deref())),
                    AgentCommand::ApplyUpdate { upload, sha256, version } => done(update::apply(h, p, &upload, &sha256, &version)),
                    AgentCommand::RollbackUpdate => done(update::rollback(h, p, None)),
                    AgentCommand::CloneSite { from, to, dbs, mode } => done(clone::clone_site(h, p, &from, &to, &dbs, mode)),
                    AgentCommand::ServiceControl { service, action } => done(system::service_control(h, p, service, action)),
                    AgentCommand::InstallContainerRuntime => done(containers::install(h, p)),
                    AgentCommand::ApplyContainer { spec, compose_text, env_text, secrets, dashboard_password } => done(container_projects::apply_locked(h, p, &spec, compose_text.as_deref(), env_text.as_deref(), &secrets, dashboard_password.as_deref())),
                    _ => AgentResponse::Error { message: "unsupported".into() },
                }
            })
            .await;
            res.unwrap_or_else(|e| AgentResponse::Error { message: format!("internal error: {e}") })
        }
    }
}

async fn blocking(f: impl FnOnce() -> AgentResponse + Send + 'static) -> AgentResponse {
    tokio::task::spawn_blocking(f).await.unwrap_or_else(|e| AgentResponse::Error { message: format!("internal error: {e}") })
}

async fn serve_conn(mut stream: UnixStream, agent: Arc<Agent>) {
    // One request per connection, with a short deadline.
    let req = tokio::time::timeout(Duration::from_secs(10), read_frame::<_, AgentCommand>(&mut stream)).await;
    let resp = match req {
        Ok(Ok(cmd)) => {
            match &cmd {
                AgentCommand::IssueCert { name, method, .. } => tracing::info!(name, ?method, "agent command: issue_cert"),
                AgentCommand::IssuePanelCert { domain, method, .. } => tracing::info!(domain, ?method, "agent command: issue_panel_cert"),
                AgentCommand::CreateDatabase { site, db, .. } | AgentCommand::SetDbPassword { site, db, .. } | AgentCommand::ImportDatabase { site, db, .. } => {
                    tracing::info!(site, db, "agent command: database (password not logged)")
                }
                AgentCommand::InstallWordPress { name, .. } => tracing::info!(name, "agent command: install_wordpress"),
                AgentCommand::WpCli { name, .. } => tracing::info!(name, "agent command: wp_cli"),
                AgentCommand::Remote { op, .. } => tracing::info!(?op, "agent command: remote backup (settings not logged)"),
                AgentCommand::SetEnv { name, vars } => tracing::info!(name, count = vars.len(), "agent command: set_env (values not logged)"),
                other => tracing::info!(cmd = %other.redacted(), "agent command"),
            }
            handle(cmd, &agent).await
        }
        Ok(Err(e)) => AgentResponse::Error { message: format!("bad request: {e}") },
        Err(_) => AgentResponse::Error { message: "timeout".into() },
    };
    if let Err(FrameError::TooLarge(n)) = write_frame_max(&mut stream, &resp, MAX_RESPONSE).await {
        let message = format!("the answer is too large ({} KB)", n / 1024);
        let _ = write_frame_max(&mut stream, &AgentResponse::Error { message }, MAX_RESPONSE).await;
    }
}

pub fn bind(cfg: &AgentConfig) -> anyhow::Result<UnixListener> {
    if let Some(dir) = cfg.socket.parent() {
        std::fs::create_dir_all(dir)?;
    }
    remove_stale(&cfg.socket)?;
    let listener = UnixListener::bind(&cfg.socket)?;
    std::fs::set_permissions(&cfg.socket, std::fs::Permissions::from_mode(0o660))?;
    if let Some(gid) = cfg.socket_gid {
        chown(&cfg.socket, 0, gid)?;
        // the panel group must be able to traverse the socket directory
        if let Some(dir) = cfg.socket.parent() {
            chown(dir, 0, gid)?;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o750))?;
        }
    }
    Ok(listener)
}

pub async fn run(listener: UnixListener, allowed_uids: Vec<u32>, agent: Arc<Agent>) -> anyhow::Result<()> {
    loop {
        let (stream, _) = listener.accept().await?;
        let uid = match stream.peer_cred() {
            Ok(c) => c.uid(),
            Err(_) => continue,
        };
        if uid != 0 && !allowed_uids.contains(&uid) {
            tracing::warn!(uid, "rejected connection from unauthorized uid");
            drop(stream);
            continue;
        }
        tokio::spawn(serve_conn(stream, agent.clone()));
    }
}

fn remove_stale(p: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.file_type().is_symlink() || !m.is_dir() => std::fs::remove_file(p),
        Ok(_) => Err(std::io::Error::other("socket path is a directory")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn chown(p: &Path, uid: u32, gid: u32) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(std::io::Error::other)?;
    // SAFETY: c is a valid NUL-terminated path.
    let rc = unsafe { libc::chown(c.as_ptr(), uid, gid) };
    if rc == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// Look up a user's uid/gid by name via getpwnam.
pub fn lookup_user(name: &str) -> Option<(u32, u32)> {
    let c = std::ffi::CString::new(name).ok()?;
    // SAFETY: getpwnam returns a pointer to static storage or null.
    let pw = unsafe { libc::getpwnam(c.as_ptr()) };
    if pw.is_null() {
        return None;
    }
    // SAFETY: pw is non-null.
    unsafe { Some(((*pw).pw_uid, (*pw).pw_gid)) }
}
