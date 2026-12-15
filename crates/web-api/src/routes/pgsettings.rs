//! The PostgreSQL page: live status, settings, connection limit, restart,
//! stopping a query, slow log. Same shape as `mariadb.rs`.

use axum::extract::State;
use axum::Json;
use nanopanel_core::mariadb::DB_LIMIT;
use nanopanel_core::pgsettings::{PgInfo, PgSettings};
use nanopanel_core::protocol::{AgentCommand, AgentResponse};
use serde::{Deserialize, Serialize};

use crate::agent_client::call_api;
use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::routes::mariadb::{message, record_changes, slow_text, LimitReq};
use crate::state::AppState;

#[derive(Serialize)]
pub struct Page {
    #[serde(flatten)]
    pub info: PgInfo,
    /// PostgreSQL databases made in this panel (one per seller).
    pub panel_databases: usize,
    pub panel_names: Vec<String>,
}

async fn load(st: &AppState) -> ApiResult<PgInfo> {
    match call_api(&st.cfg.agent_socket, &AgentCommand::PgInfo).await? {
        AgentResponse::Postgres { info } => Ok(*info),
        _ => Err(ApiError::internal("unexpected agent answer")),
    }
}

async fn panel_databases(st: &AppState) -> ApiResult<Vec<String>> {
    let rows: Vec<(String,)> = sqlx::query_as("SELECT name FROM standalone_databases WHERE engine = 'postgres' ORDER BY name").fetch_all(&st.db).await?;
    Ok(rows.into_iter().map(|r| r.0).collect())
}

pub async fn page(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<Page>> {
    let panel_names = panel_databases(&st).await?;
    Ok(Json(Page { info: load(&st).await?, panel_databases: panel_names.len(), panel_names }))
}

pub async fn save(State(st): State<AppState>, user: AuthUser, Json(new): Json<PgSettings>) -> ApiResult<Json<serde_json::Value>> {
    new.validate()?;
    let old = load(&st).await?;
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::SetPg { settings: new.clone() }).await;
    let live = old.live.as_ref().filter(|_| !old.complete).map(|l| l.values.as_slice());
    record_changes(&st, &user, "postgresql", old.settings.changes(&new), live, &new.pairs(), r.is_ok()).await;
    Ok(message(r?))
}

pub async fn set_limit(State(st): State<AppState>, user: AuthUser, Json(req): Json<LimitReq>) -> ApiResult<Json<serde_json::Value>> {
    DB_LIMIT.check("Connections per database", req.limit)?;
    let old = load(&st).await?.db_limit;
    let dbs = panel_databases(&st).await?;
    let detail = format!("{old} -> {} on {} database(s)", req.limit, dbs.len());
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::SetPgLimit { limit: req.limit, dbs }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "postgresql.settings", target: "connection_limit", ip: &user.ip, ok: r.is_ok(), detail: &detail }).await;
    Ok(message(r?))
}

pub async fn restart(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<serde_json::Value>> {
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::RestartPg).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "postgresql.restart", target: "postgresql", ip: &user.ip, ok: r.is_ok(), detail: "" }).await;
    Ok(message(r?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KillReq {
    pub db: String,
    pub pid: u32,
}

/// Only for a database made in this panel.
pub async fn kill(State(st): State<AppState>, user: AuthUser, Json(req): Json<KillReq>) -> ApiResult<Json<serde_json::Value>> {
    if !panel_databases(&st).await?.contains(&req.db) {
        return Err(ApiError::bad_request("That database was not made in this panel."));
    }
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::PgKill { db: req.db.clone(), pid: req.pid }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "postgresql.kill", target: &req.db, ip: &user.ip, ok: r.is_ok(), detail: &format!("pid {}", req.pid) }).await;
    Ok(message(r?))
}

pub async fn slow_log(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<serde_json::Value>> {
    slow_text(&st, AgentCommand::PgSlowLog).await
}
