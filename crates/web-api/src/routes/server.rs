use axum::extract::{Query, State};
use axum::Json;
use nanopanel_core::protocol::{AgentCommand, AgentResponse, ManagedService, ServiceState};
use serde::{Deserialize, Serialize};

use crate::audit::Row;
use crate::auth::AuthUser;
use crate::error::ApiResult;
use crate::state::AppState;
use crate::stats::ServerStats;

pub async fn stats(State(st): State<AppState>, _u: AuthUser) -> Json<ServerStats> {
    Json(st.stats.snapshot())
}

#[derive(Serialize)]
pub struct ServiceInfo {
    pub service: ManagedService,
    pub label: &'static str,
    pub state: ServiceState,
}

#[derive(Serialize)]
pub struct ServicesResp {
    pub agent_ok: bool,
    pub services: Vec<ServiceInfo>,
}

pub async fn services(State(st): State<AppState>, _u: AuthUser) -> Json<ServicesResp> {
    let mut out = Vec::new();
    let agent_ok = matches!(
        crate::agent_client::call(&st.cfg.agent_socket, &AgentCommand::Ping).await,
        Ok(AgentResponse::Pong { .. })
    );
    for s in ManagedService::ALL {
        let state = if agent_ok {
            match crate::agent_client::call(&st.cfg.agent_socket, &AgentCommand::ServiceStatus { service: s }).await {
                Ok(AgentResponse::ServiceStatus { state, .. }) => state,
                _ => ServiceState::Unknown,
            }
        } else {
            ServiceState::Unknown
        };
        out.push(ServiceInfo { service: s, label: s.label(), state });
    }
    Json(ServicesResp { agent_ok, services: out })
}

#[derive(Deserialize)]
pub struct AuditQuery {
    pub limit: Option<i64>,
    pub before: Option<i64>,
    pub action: Option<String>,
}

pub async fn audit_log(State(st): State<AppState>, _u: AuthUser, Query(q): Query<AuditQuery>) -> ApiResult<Json<Vec<Row>>> {
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let before = q.before.unwrap_or(i64::MAX);
    let action = q.action.unwrap_or_default();
    let prefix = format!("{}%", action.replace(['%', '_'], ""));
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, ts, actor, action, target, ip, ok, detail FROM audit_log
         WHERE id < ? AND action LIKE ? ORDER BY id DESC LIMIT ?",
    )
    .bind(before)
    .bind(prefix)
    .bind(limit)
    .fetch_all(&st.db)
    .await?;
    Ok(Json(rows))
}
