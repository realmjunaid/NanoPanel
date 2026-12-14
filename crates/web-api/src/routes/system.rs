//! Server page: firewall, fail2ban, swap, OS updates, journal size and
//! service restarts. Also a daily check that alerts on pending security
//! updates and a needed reboot.

use axum::extract::{Path, Query, State};
use axum::Json;
use nanopanel_core::protocol::{AgentCommand, AgentResponse, ManagedService};
use nanopanel_core::system::{Fail2banStatus, FirewallConfig, FirewallStatus, JournalStatus, OpenPort, ServiceAction, SwapStatus, UpdatesStatus};
use serde::{Deserialize, Serialize};

use crate::agent_client::{call, call_api};
use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::config::Cidr;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::telegram;

fn unexpected() -> ApiError {
    ApiError::internal("unexpected agent answer")
}

/// Tailscale gives devices addresses in 100.64.0.0/10.
const TAILSCALE: &str = "100.64.0.0/10";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FirewallReq {
    #[serde(default)]
    pub panel_from: Vec<String>,
    #[serde(default)]
    pub tailscale: bool,
    #[serde(default)]
    pub extra: Vec<OpenPort>,
}

#[derive(Serialize)]
pub struct FirewallView {
    pub status: FirewallStatus,
    /// What the panel last applied (None: never set from the panel).
    pub config: Option<FirewallReq>,
    pub panel_port: u16,
    /// The address this browser comes from, to put in the list.
    pub your_ip: String,
}

async fn saved_firewall(st: &AppState) -> Option<FirewallReq> {
    let row: Option<(Option<String>,)> = sqlx::query_as("SELECT value FROM settings WHERE key = 'firewall'").fetch_optional(&st.db).await.ok()?;
    serde_json::from_str(&row?.0?).ok()
}

async fn firewall_view(st: &AppState, ip: &str) -> ApiResult<FirewallView> {
    let status = match call_api(&st.cfg.agent_socket, &AgentCommand::FirewallStatus).await? {
        AgentResponse::Firewall { info } => info,
        _ => return Err(unexpected()),
    };
    Ok(FirewallView { status, config: saved_firewall(st).await, panel_port: st.cfg.listen.port(), your_ip: ip.to_string() })
}

pub async fn get_firewall(State(st): State<AppState>, u: AuthUser) -> ApiResult<Json<FirewallView>> {
    Ok(Json(firewall_view(&st, &u.ip).await?))
}

/// Refuses a list that would lock out the browser making the change.
pub fn locks_out(req: &FirewallReq, ip: &str) -> Option<String> {
    if req.panel_from.is_empty() {
        return None;
    }
    let Ok(addr) = ip.parse::<std::net::IpAddr>() else { return None };
    if addr.is_loopback() {
        return None;
    }
    let mut nets: Vec<String> = req.panel_from.clone();
    if req.tailscale {
        nets.push(TAILSCALE.into());
    }
    let covered = nets.iter().filter_map(|n| Cidr::parse(n).ok()).any(|c| c.contains(addr));
    (!covered).then(|| format!("Your address {ip} is not in the list, so this change would lock you out of the panel. Add it first."))
}

pub async fn put_firewall(State(st): State<AppState>, user: AuthUser, Json(mut req): Json<FirewallReq>) -> ApiResult<Json<FirewallView>> {
    req.panel_from = req.panel_from.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    if let Some(m) = locks_out(&req, &user.ip) {
        return Err(ApiError::bad_request(m));
    }
    let config = FirewallConfig { panel_port: st.cfg.listen.port(), panel_from: req.panel_from.clone(), tailscale: req.tailscale, extra: req.extra.clone() };
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::SetFirewall { config }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "server.firewall", target: "", ip: &user.ip, ok: r.is_ok(), detail: r.as_ref().err().map(|e| e.message.as_str()).unwrap_or("") }).await;
    r?;
    let json = serde_json::to_string(&req).map_err(ApiError::internal)?;
    sqlx::query("INSERT INTO settings (key, value) VALUES ('firewall', ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value").bind(json).execute(&st.db).await?;
    Ok(Json(firewall_view(&st, &user.ip).await?))
}

pub async fn get_fail2ban(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<Fail2banStatus>> {
    match call_api(&st.cfg.agent_socket, &AgentCommand::Fail2banStatus).await? {
        AgentResponse::Fail2ban { info } => Ok(Json(info)),
        _ => Err(unexpected()),
    }
}

pub async fn setup_fail2ban(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<Fail2banStatus>> {
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::SetupFail2ban { panel_port: st.cfg.listen.port(), brute_force: None }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "server.fail2ban", target: "", ip: &user.ip, ok: r.is_ok(), detail: "" }).await;
    r?;
    get_fail2ban(State(st), user).await
}

#[derive(Deserialize)]
pub struct UnbanReq {
    jail: String,
    ip: String,
}

pub async fn unban(State(st): State<AppState>, user: AuthUser, Json(req): Json<UnbanReq>) -> ApiResult<Json<Fail2banStatus>> {
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::Unban { jail: req.jail.clone(), ip: req.ip.clone() }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "server.unban", target: &req.jail, ip: &user.ip, ok: r.is_ok(), detail: &req.ip }).await;
    r?;
    get_fail2ban(State(st), user).await
}

pub async fn get_swap(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<SwapStatus>> {
    match call_api(&st.cfg.agent_socket, &AgentCommand::SwapStatus).await? {
        AgentResponse::Swap { info } => Ok(Json(info)),
        _ => Err(unexpected()),
    }
}

#[derive(Deserialize)]
pub struct SwapReq {
    size_mb: u32,
    swappiness: u32,
}

pub async fn put_swap(State(st): State<AppState>, user: AuthUser, Json(req): Json<SwapReq>) -> ApiResult<Json<SwapStatus>> {
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::SetSwap { size_mb: req.size_mb, swappiness: req.swappiness }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "server.swap", target: "", ip: &user.ip, ok: r.is_ok(), detail: &format!("{} MB", req.size_mb) }).await;
    r?;
    get_swap(State(st), user).await
}

#[derive(Deserialize)]
pub struct UpdatesQuery {
    #[serde(default)]
    refresh: bool,
}

pub async fn get_updates(State(st): State<AppState>, _u: AuthUser, Query(q): Query<UpdatesQuery>) -> ApiResult<Json<UpdatesStatus>> {
    match call_api(&st.cfg.agent_socket, &AgentCommand::UpdatesStatus { refresh: q.refresh }).await? {
        AgentResponse::Updates { info } => Ok(Json(info)),
        _ => Err(unexpected()),
    }
}

#[derive(Deserialize)]
pub struct AutoReq {
    enabled: bool,
}

pub async fn put_updates(State(st): State<AppState>, user: AuthUser, Json(req): Json<AutoReq>) -> ApiResult<Json<UpdatesStatus>> {
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::SetAutoUpdates { enabled: req.enabled }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "server.auto_updates", target: "", ip: &user.ip, ok: r.is_ok(), detail: if req.enabled { "on" } else { "off" } }).await;
    r?;
    get_updates(State(st), user, Query(UpdatesQuery { refresh: false })).await
}

pub async fn get_journal(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<JournalStatus>> {
    match call_api(&st.cfg.agent_socket, &AgentCommand::JournalStatus).await? {
        AgentResponse::Journal { info } => Ok(Json(info)),
        _ => Err(unexpected()),
    }
}

#[derive(Deserialize)]
pub struct JournalReq {
    max_mb: u32,
    #[serde(default)]
    vacuum: bool,
}

pub async fn put_journal(State(st): State<AppState>, user: AuthUser, Json(req): Json<JournalReq>) -> ApiResult<Json<JournalStatus>> {
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::SetJournal { max_mb: req.max_mb, vacuum: req.vacuum }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "server.journal", target: "", ip: &user.ip, ok: r.is_ok(), detail: &format!("{} MB", req.max_mb) }).await;
    r?;
    get_journal(State(st), user).await
}

pub async fn service_action(State(st): State<AppState>, user: AuthUser, Path((service, action)): Path<(String, String)>) -> ApiResult<Json<serde_json::Value>> {
    let service: ManagedService = serde_json::from_value(serde_json::Value::String(service)).map_err(|_| ApiError::not_found())?;
    let action: ServiceAction = serde_json::from_value(serde_json::Value::String(action)).map_err(|_| ApiError::not_found())?;
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::ServiceControl { service, action }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "server.service", target: service.unit(), ip: &user.ip, ok: r.is_ok(), detail: &format!("{action:?}") }).await;
    match r? {
        AgentResponse::Done { message } => Ok(Json(serde_json::json!({ "message": message }))),
        _ => Err(unexpected()),
    }
}

/// Once a day: pending security updates (when they do not install by
/// themselves) and a reboot the server needs.
pub async fn daily_check(st: &AppState) {
    let Ok(AgentResponse::Updates { info }) = call(&st.cfg.agent_socket, &AgentCommand::UpdatesStatus { refresh: false }).await else { return };
    if info.security > 0 && !info.auto_enabled {
        telegram::alert(st, format!("{} security update(s) are waiting. Turn on automatic updates on the Server page, or run apt upgrade.", info.security));
    }
    if info.reboot_required {
        telegram::alert(st, "The server needs a reboot to finish installing updates.".into());
    }
}

/// One-click install of OpenLiteSpeed, a PHP version, Python or a Node.js
/// version (Services page). Audit-logged and reported to Telegram.
pub async fn install_component(State(st): State<AppState>, user: AuthUser, Json(c): Json<nanopanel_core::protocol::Component>) -> ApiResult<Json<serde_json::Value>> {
    use nanopanel_core::protocol::Component;
    let what = match c {
        Component::OpenLiteSpeed => "OpenLiteSpeed".to_string(),
        Component::Php { version } => format!("PHP {}", version.label()),
        Component::Python => "Python 3".to_string(),
        Component::Node { version } => format!("Node.js {}", version.major()),
    };
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::InstallComponent { component: c }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "server.install", target: &what, ip: &user.ip, ok: r.is_ok(), detail: "" }).await;
    let message = match r? {
        AgentResponse::Done { message } => message,
        _ => format!("{what} is installed."),
    };
    telegram::alert(&st, format!("Installed {what} on the server."));
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}

/// Projects and databases that need `c`; uninstalling is refused while any do.
async fn in_use(st: &AppState, c: nanopanel_core::protocol::Removable) -> ApiResult<Vec<String>> {
    use nanopanel_core::protocol::Removable;
    let names = |sql: &'static str| async move {
        let rows: Vec<(String,)> = sqlx::query_as(sql).fetch_all(&st.db).await?;
        ApiResult::Ok(rows.into_iter().map(|r| r.0).collect::<Vec<_>>())
    };
    Ok(match c {
        Removable::OpenLiteSpeed => names("SELECT name FROM sites WHERE kind IN ('wordpress', 'laravel') ORDER BY name").await?,
        Removable::Php { version } => {
            let rows: Vec<(String,)> = sqlx::query_as("SELECT name FROM sites WHERE php_version = ? ORDER BY name").bind(version.label()).fetch_all(&st.db).await?;
            rows.into_iter().map(|r| r.0).collect()
        }
        Removable::Node { version } => {
            let rows: Vec<(String, String)> = sqlx::query_as("SELECT name, app_json FROM sites WHERE app_json IS NOT NULL ORDER BY name").fetch_all(&st.db).await?;
            rows.into_iter()
                .filter(|(_, j)| serde_json::from_str::<nanopanel_core::app::AppSpec>(j).is_ok_and(|a| a.node == Some(version)))
                .map(|(n, _)| n)
                .collect()
        }
        Removable::PythonTools => names("SELECT name FROM sites WHERE kind IN ('python', 'bot') ORDER BY name").await?,
        Removable::Postgresql => names("SELECT name FROM standalone_databases WHERE engine = 'postgres' ORDER BY name").await?,
        Removable::Redis => names("SELECT name FROM sites WHERE redis_enc IS NOT NULL ORDER BY name").await?,
        Removable::Fail2ban | Removable::Clamav => vec![],
    })
}

/// Remove server software from the Services page. Refused while a project
/// or database uses it. Audit-logged and reported to Telegram.
pub async fn uninstall_component(State(st): State<AppState>, user: AuthUser, Json(c): Json<nanopanel_core::protocol::Removable>) -> ApiResult<Json<serde_json::Value>> {
    let what = c.label();
    let users = in_use(&st, c).await?;
    if !users.is_empty() {
        audit::record(&st.db, Entry { actor: &user.username, action: "server.uninstall", target: &what, ip: &user.ip, ok: false, detail: "in use" }).await;
        return Err(ApiError::bad_request(format!("{what} is in use by: {}. Delete those or move them to another version first.", users.join(", "))));
    }
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::UninstallComponent { component: c }).await;
    let detail = r.as_ref().err().map(|e| e.message.clone()).unwrap_or_default();
    audit::record(&st.db, Entry { actor: &user.username, action: "server.uninstall", target: &what, ip: &user.ip, ok: r.is_ok(), detail: &detail }).await;
    let message = match r? {
        AgentResponse::Done { message } => message,
        _ => format!("{what} was removed."),
    };
    telegram::alert(&st, format!("Removed {what} from the server ({}).", user.username));
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lockout_guard() {
        let r = |l: &[&str], ts: bool| FirewallReq { panel_from: l.iter().map(|s| s.to_string()).collect(), tailscale: ts, extra: vec![] };
        assert!(locks_out(&r(&[], false), "203.0.113.9").is_none());
        assert!(locks_out(&r(&["203.0.113.0/24"], false), "203.0.113.9").is_none());
        assert!(locks_out(&r(&["198.51.100.1"], false), "203.0.113.9").is_some());
        assert!(locks_out(&r(&["198.51.100.1"], true), "100.101.102.103").is_none());
        assert!(locks_out(&r(&["198.51.100.1"], false), "127.0.0.1").is_none());
    }
}
