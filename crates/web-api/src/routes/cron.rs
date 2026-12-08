//! Cron jobs per project, kept in the panel database and written by the
//! agent as systemd timers.

use axum::extract::{Path, State};
use axum::Json;
use nanopanel_core::cron::{self, CronJob, CronRun};
use nanopanel_core::protocol::{AgentCommand, AgentResponse};
use serde::{Deserialize, Serialize};

use crate::agent_client::call_api;
use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::routes::sites;
use crate::state::AppState;

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[derive(sqlx::FromRow)]
struct Row {
    job_id: i64,
    schedule: String,
    command: String,
    enabled: bool,
    timeout_secs: i64,
}

async fn jobs(st: &AppState, site_id: i64) -> ApiResult<Vec<CronJob>> {
    let rows: Vec<Row> = sqlx::query_as("SELECT job_id, schedule, command, enabled, timeout_secs FROM cron_jobs WHERE site_id = ? ORDER BY job_id").bind(site_id).fetch_all(&st.db).await?;
    Ok(rows.into_iter().map(|r| CronJob { id: r.job_id as u32, schedule: r.schedule, command: r.command, enabled: r.enabled, timeout_secs: r.timeout_secs as u32 }).collect())
}

/// Write the stored jobs to the agent.
pub(crate) async fn sync(st: &AppState, name: &str, site_id: i64) -> ApiResult<()> {
    let jobs = jobs(st, site_id).await?;
    call_api(&st.cfg.agent_socket, &AgentCommand::SetCronJobs { name: name.to_string(), jobs }).await.map(|_| ())
}

/// Re-render the timers (new limits) when the project has any.
pub(crate) async fn resync_if_any(st: &AppState, name: &str, site_id: i64) {
    let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM cron_jobs WHERE site_id = ?").bind(site_id).fetch_one(&st.db).await.unwrap_or((0,));
    if n > 0 {
        if let Err(e) = sync(st, name, site_id).await {
            tracing::warn!(name, "cron resync failed: {}", e.message);
        }
    }
}

#[derive(Serialize)]
pub struct JobView {
    #[serde(flatten)]
    pub job: CronJob,
    #[serde(flatten)]
    pub run: CronRun,
}

pub async fn list(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>) -> ApiResult<Json<Vec<JobView>>> {
    let (id, _) = sites::load_pub(&st, &name).await?;
    let jobs = jobs(&st, id).await?;
    let runs = if jobs.is_empty() {
        vec![]
    } else {
        match call_api(&st.cfg.agent_socket, &AgentCommand::CronStatus { name, ids: jobs.iter().map(|j| j.id).collect() }).await {
            Ok(AgentResponse::CronRuns { runs }) => runs,
            _ => vec![],
        }
    };
    Ok(Json(
        jobs.into_iter()
            .map(|j| {
                let run = runs.iter().find(|r| r.id == j.id).cloned().unwrap_or(CronRun { id: j.id, ..Default::default() });
                JobView { job: j, run }
            })
            .collect(),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobReq {
    pub schedule: String,
    pub command: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default = "hour")]
    pub timeout_secs: u32,
}
fn yes() -> bool {
    true
}
fn hour() -> u32 {
    3600
}

/// Store a change, push all jobs to the agent, undo the change if that fails.
async fn change(st: &AppState, name: &str, site_id: i64, apply: impl std::future::Future<Output = ApiResult<()>>, undo: impl std::future::Future<Output = ApiResult<()>>) -> ApiResult<()> {
    apply.await?;
    if let Err(e) = sync(st, name, site_id).await {
        undo.await?;
        let _ = sync(st, name, site_id).await;
        return Err(e);
    }
    Ok(())
}

pub async fn create(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(req): Json<JobReq>) -> ApiResult<Json<serde_json::Value>> {
    let (id, _) = sites::load_pub(&st, &name).await?;
    let existing = jobs(&st, id).await?;
    if existing.len() >= cron::MAX_JOBS {
        return Err(ApiError::bad_request("At most 50 cron jobs per project."));
    }
    let job_id = (1..=9999u32).find(|n| !existing.iter().any(|j| j.id == *n)).unwrap_or(9999);
    let job = CronJob { id: job_id, schedule: req.schedule.trim().to_string(), command: req.command.trim().to_string(), enabled: req.enabled, timeout_secs: req.timeout_secs };
    job.validate()?;
    let db = st.db.clone();
    let j2 = job.clone();
    let r = change(
        &st,
        &name,
        id,
        async {
            sqlx::query("INSERT INTO cron_jobs (site_id, job_id, schedule, command, enabled, timeout_secs, created_at) VALUES (?, ?, ?, ?, ?, ?, ?)")
                .bind(id)
                .bind(j2.id as i64)
                .bind(&j2.schedule)
                .bind(&j2.command)
                .bind(j2.enabled)
                .bind(j2.timeout_secs as i64)
                .bind(now())
                .execute(&db)
                .await?;
            Ok(())
        },
        async {
            sqlx::query("DELETE FROM cron_jobs WHERE site_id = ? AND job_id = ?").bind(id).bind(job_id as i64).execute(&st.db).await?;
            Ok(())
        },
    )
    .await;
    audit::record(&st.db, Entry { actor: &user.username, action: "cron.create", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &format!("{} {}", job.schedule, job.command) }).await;
    r?;
    Ok(Json(serde_json::json!({ "ok": true, "id": job_id })))
}

pub async fn update(State(st): State<AppState>, user: AuthUser, Path((name, job_id)): Path<(String, u32)>, Json(req): Json<JobReq>) -> ApiResult<Json<serde_json::Value>> {
    let (id, _) = sites::load_pub(&st, &name).await?;
    let old = jobs(&st, id).await?.into_iter().find(|j| j.id == job_id).ok_or_else(ApiError::not_found)?;
    let job = CronJob { id: job_id, schedule: req.schedule.trim().to_string(), command: req.command.trim().to_string(), enabled: req.enabled, timeout_secs: req.timeout_secs };
    job.validate()?;
    let set = |j: CronJob| {
        let db = st.db.clone();
        async move {
            sqlx::query("UPDATE cron_jobs SET schedule = ?, command = ?, enabled = ?, timeout_secs = ? WHERE site_id = ? AND job_id = ?")
                .bind(&j.schedule)
                .bind(&j.command)
                .bind(j.enabled)
                .bind(j.timeout_secs as i64)
                .bind(id)
                .bind(j.id as i64)
                .execute(&db)
                .await?;
            Ok(())
        }
    };
    let r = change(&st, &name, id, set(job.clone()), set(old)).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "cron.update", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &format!("#{job_id} {} {}{}", job.schedule, job.command, if job.enabled { "" } else { " (paused)" }) }).await;
    r?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn delete(State(st): State<AppState>, user: AuthUser, Path((name, job_id)): Path<(String, u32)>) -> ApiResult<Json<serde_json::Value>> {
    let (id, _) = sites::load_pub(&st, &name).await?;
    let old = jobs(&st, id).await?.into_iter().find(|j| j.id == job_id).ok_or_else(ApiError::not_found)?;
    let db = st.db.clone();
    let r = change(
        &st,
        &name,
        id,
        async {
            sqlx::query("DELETE FROM cron_jobs WHERE site_id = ? AND job_id = ?").bind(id).bind(job_id as i64).execute(&db).await?;
            Ok(())
        },
        async {
            sqlx::query("INSERT INTO cron_jobs (site_id, job_id, schedule, command, enabled, timeout_secs, created_at) VALUES (?, ?, ?, ?, ?, ?, ?)")
                .bind(id)
                .bind(old.id as i64)
                .bind(&old.schedule)
                .bind(&old.command)
                .bind(old.enabled)
                .bind(old.timeout_secs as i64)
                .bind(now())
                .execute(&st.db)
                .await?;
            Ok(())
        },
    )
    .await;
    audit::record(&st.db, Entry { actor: &user.username, action: "cron.delete", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &format!("#{job_id}") }).await;
    r?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn run(State(st): State<AppState>, user: AuthUser, Path((name, job_id)): Path<(String, u32)>) -> ApiResult<Json<serde_json::Value>> {
    sites::load_pub(&st, &name).await?;
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::RunCronJob { name: name.clone(), id: job_id }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "cron.run", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &format!("#{job_id}") }).await;
    let message = match r? {
        AgentResponse::Done { message } => message,
        _ => String::new(),
    };
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}
