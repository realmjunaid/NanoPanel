//! The MariaDB page: live status, settings, connection limit, restart, slow log.

use axum::extract::State;
use axum::Json;
use nanopanel_core::mariadb::{MariadbInfo, MariadbSettings, DB_LIMIT};
use nanopanel_core::protocol::{AgentCommand, AgentResponse};
use serde::{Deserialize, Serialize};

use crate::agent_client::call_api;
use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

#[derive(Serialize)]
pub struct Page {
    #[serde(flatten)]
    pub info: MariadbInfo,
    /// MariaDB databases made in this panel (one per seller).
    pub panel_databases: usize,
}

async fn load(st: &AppState) -> ApiResult<MariadbInfo> {
    match call_api(&st.cfg.agent_socket, &AgentCommand::MariadbInfo).await? {
        AgentResponse::Mariadb { info } => Ok(*info),
        _ => Err(ApiError::internal("unexpected agent answer")),
    }
}

async fn panel_databases(st: &AppState) -> ApiResult<Vec<String>> {
    let rows: Vec<(String,)> = sqlx::query_as("SELECT name FROM databases UNION SELECT name FROM standalone_databases WHERE engine = 'mysql' ORDER BY 1").fetch_all(&st.db).await?;
    Ok(rows.into_iter().map(|r| r.0).collect())
}

pub(crate) fn message(r: AgentResponse) -> Json<serde_json::Value> {
    let m = match r {
        AgentResponse::Done { message } => message,
        _ => String::new(),
    };
    Json(serde_json::json!({ "ok": true, "message": m }))
}

/// One audit entry per changed setting. `live` is given when the settings are
/// written for the first time: then "old" is what the server really used.
pub(crate) async fn record_changes(st: &AppState, user: &AuthUser, server: &str, changes: Vec<(&str, String, String)>, live: Option<&[(String, String)]>, new: &[(&str, String)], ok: bool) {
    let changes = match live {
        Some(live) => live.iter().zip(new).filter(|(a, b)| a.1 != b.1).map(|(a, b)| (b.0, a.1.clone(), b.1.clone())).collect(),
        None => changes,
    };
    let action = format!("{server}.settings");
    if changes.is_empty() {
        audit::record(&st.db, Entry { actor: &user.username, action: &action, target: server, ip: &user.ip, ok, detail: "saved, nothing changed" }).await;
    }
    for (name, from, to) in changes {
        audit::record(&st.db, Entry { actor: &user.username, action: &action, target: name, ip: &user.ip, ok, detail: &format!("{from} -> {to}") }).await;
    }
}

pub(crate) async fn slow_text(st: &AppState, cmd: AgentCommand) -> ApiResult<Json<serde_json::Value>> {
    match call_api(&st.cfg.agent_socket, &cmd).await? {
        AgentResponse::Text { text } => Ok(Json(serde_json::json!({ "text": text }))),
        _ => Err(ApiError::internal("unexpected agent answer")),
    }
}

pub async fn page(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<Page>> {
    Ok(Json(Page { info: load(&st).await?, panel_databases: panel_databases(&st).await?.len() }))
}

pub async fn save(State(st): State<AppState>, user: AuthUser, Json(new): Json<MariadbSettings>) -> ApiResult<Json<serde_json::Value>> {
    new.validate()?;
    let old = load(&st).await?;
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::SetMariadb { settings: new.clone() }).await;
    let live = old.live.as_ref().filter(|_| !old.complete).map(|l| l.values.as_slice());
    record_changes(&st, &user, "mariadb", old.settings.changes(&new), live, &new.pairs(), r.is_ok()).await;
    Ok(message(r?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitReq {
    pub limit: u32,
}

pub async fn set_limit(State(st): State<AppState>, user: AuthUser, Json(req): Json<LimitReq>) -> ApiResult<Json<serde_json::Value>> {
    DB_LIMIT.check("Connections per database", req.limit)?;
    let old = load(&st).await?.db_limit;
    let dbs = panel_databases(&st).await?;
    let detail = format!("{old} -> {} on {} database(s)", req.limit, dbs.len());
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::SetMariadbLimit { limit: req.limit, dbs }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "mariadb.settings", target: "max_user_connections", ip: &user.ip, ok: r.is_ok(), detail: &detail }).await;
    Ok(message(r?))
}

pub async fn restart(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<serde_json::Value>> {
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::RestartMariadb).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "mariadb.restart", target: "mariadb", ip: &user.ip, ok: r.is_ok(), detail: "" }).await;
    Ok(message(r?))
}

pub async fn slow_log(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<serde_json::Value>> {
    slow_text(&st, AgentCommand::MariadbSlowLog).await
}
