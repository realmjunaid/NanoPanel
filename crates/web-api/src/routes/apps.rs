//! Node / Python / bot apps: zip upload and deploy, deploy progress,
//! releases and rollback, start/stop/restart, logs, environment variables.

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::Json;
use http_body_util::BodyExt;
use nanopanel_core::protocol::{AgentCommand, AgentResponse, AppAction, AppRunState, DeployProgress, ReleaseInfo, ReleaseState};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;

use crate::agent_client::call_api;
use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::routes::sites::{self, AppReq, SiteView};
use nanopanel_core::site::SiteKind;
use crate::state::AppState;
use crate::telegram;

pub const MAX_UPLOAD: u64 = 500 * 1024 * 1024;

async fn app_site(st: &AppState, name: &str) -> ApiResult<(i64, SiteView)> {
    let (id, v) = sites::load_pub(st, name).await?;
    if !v.kind.is_app() {
        return Err(ApiError::bad_request("This project is not an app."));
    }
    Ok((id, v))
}

/// Apps, Laravel and static sites: the projects with deploys and releases.
async fn deploy_site(st: &AppState, name: &str) -> ApiResult<(i64, SiteView)> {
    let (id, v) = sites::load_pub(st, name).await?;
    if !v.kind.is_app() && v.kind != SiteKind::Laravel && v.kind != SiteKind::Static {
        return Err(ApiError::bad_request("Deploys are for Laravel, static, Node.js, Python, Rust and bot projects."));
    }
    Ok((id, v))
}

fn unexpected() -> ApiError {
    ApiError::internal("unexpected agent answer")
}

/// Change the commands of an app. Applied on the next deploy.
pub async fn update_app(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(req): Json<AppReq>) -> ApiResult<Json<SiteView>> {
    let (id, v) = app_site(&st, &name).await?;
    let old = v.app.clone().ok_or_else(|| ApiError::internal("app settings missing"))?;
    let mut spec = sites::spec_pub(&v);
    spec.app = Some(req.into_spec(old.port_a, old.port_b, old.active));
    spec.validate()?;
    sites::apply(&st, &spec).await?;
    sites::save_app(&st, id, &spec.app).await?;
    let a = spec.app.as_ref().unwrap();
    let mut detail = format!("start: {}", a.start_cmd);
    if !a.worker_cmd.is_empty() {
        detail += &format!("; worker: {}", a.worker_cmd);
    }
    if !a.scheduler_cmd.is_empty() {
        detail += &format!("; scheduler: {}", a.scheduler_cmd);
    }
    audit::record(&st.db, Entry { actor: &user.username, action: "app.settings", target: &name, ip: &user.ip, ok: true, detail: &detail }).await;
    Ok(Json(sites::load_pub(&st, &name).await?.1))
}

/// Remove an upload file when the agent could not take it.
pub(crate) struct UploadGuard(pub Option<std::path::PathBuf>);
impl Drop for UploadGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Stream a raw request body into `<uploads>/<id>.<ext>` (0600). Returns the id, a guard
/// that removes the file unless disarmed, and the size.
pub(crate) async fn save_upload(st: &AppState, body: Body, ext: &str, max: u64, too_big: &str) -> ApiResult<(String, UploadGuard, u64)> {
    let dir = st.cfg.uploads();
    tokio::fs::create_dir_all(&dir).await.map_err(ApiError::internal)?;
    let id = crate::crypto::random_token(32);
    let path = dir.join(format!("{id}.{ext}"));
    let guard = UploadGuard(Some(path.clone()));
    let mut f = tokio::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path).await.map_err(ApiError::internal)?;
    let mut body = body;
    let mut size: u64 = 0;
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|_| ApiError::bad_request("The upload was interrupted."))?;
        if let Ok(data) = frame.into_data() {
            size += data.len() as u64;
            if size > max {
                return Err(ApiError::bad_request(too_big));
            }
            f.write_all(&data).await.map_err(ApiError::internal)?;
        }
    }
    f.flush().await.map_err(ApiError::internal)?;
    Ok((id, guard, size))
}

/// Upload a zip (raw request body) and start a deploy.
pub async fn deploy(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, body: Body) -> ApiResult<Json<ReleaseInfo>> {
    deploy_site(&st, &name).await?;
    let (id, mut guard, size) = save_upload(&st, body, "zip", MAX_UPLOAD, "The zip is larger than 500 MB.").await?;
    if size < 22 {
        return Err(ApiError::bad_request("Upload a .zip file of your project."));
    }
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::Deploy { name: name.clone(), upload: id, commit: None }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "app.deploy", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &format!("zip {:.1} MB", size as f64 / 1e6) }).await;
    let release = match r? {
        AgentResponse::Release { release } => release,
        _ => return Err(unexpected()),
    };
    // the agent owns the file now and removes it when done
    guard.0 = None;
    watch_deploy(st.clone(), name, release.id.clone());
    Ok(Json(release))
}

/// Follow a deploy in the background and alert when it fails.
pub(crate) fn watch_deploy(st: AppState, name: String, release: String) {
    tokio::spawn(async move {
        let start = std::time::Instant::now();
        while start.elapsed() < std::time::Duration::from_secs(3 * 3600) {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            let r = crate::agent_client::call(&st.cfg.agent_socket, &AgentCommand::DeployStatus { name: name.clone(), release: release.clone() }).await;
            let Ok(AgentResponse::Deploy { progress }) = r else { continue };
            match progress.release.state {
                ReleaseState::Running => continue,
                ReleaseState::Ok => {
                    audit::record(&st.db, Entry { actor: "system", action: "app.deploy.done", target: &name, ip: "", ok: true, detail: &release }).await;
                }
                ReleaseState::Failed => {
                    audit::record(&st.db, Entry { actor: "system", action: "app.deploy.done", target: &name, ip: "", ok: false, detail: &progress.release.message }).await;
                    telegram::alert(&st, format!("Deploy of {name} failed: {}. The previous version keeps running.", progress.release.message));
                }
            }
            return;
        }
    });
}

pub async fn deploy_status(State(st): State<AppState>, _u: AuthUser, Path((name, release)): Path<(String, String)>) -> ApiResult<Json<DeployProgress>> {
    deploy_site(&st, &name).await?;
    match call_api(&st.cfg.agent_socket, &AgentCommand::DeployStatus { name, release }).await? {
        AgentResponse::Deploy { progress } => Ok(Json(progress)),
        _ => Err(unexpected()),
    }
}

pub async fn releases(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>) -> ApiResult<Json<Vec<ReleaseInfo>>> {
    deploy_site(&st, &name).await?;
    match call_api(&st.cfg.agent_socket, &AgentCommand::ListReleases { name }).await? {
        AgentResponse::Releases { releases } => Ok(Json(releases)),
        _ => Err(unexpected()),
    }
}

pub async fn rollback(State(st): State<AppState>, user: AuthUser, Path((name, release)): Path<(String, String)>) -> ApiResult<Json<serde_json::Value>> {
    deploy_site(&st, &name).await?;
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::Rollback { name: name.clone(), release: release.clone() }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "app.rollback", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &release }).await;
    let message = match r? {
        AgentResponse::Done { message } => message,
        _ => String::new(),
    };
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}

/// "Clear cache & reload" on a Laravel or WordPress project.
pub async fn clear_cache(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    let (_, v) = sites::load_pub(&st, &name).await?;
    if v.kind != SiteKind::Laravel && v.kind != SiteKind::Wordpress {
        return Err(ApiError::bad_request("Clear cache & reload is for Laravel and WordPress projects."));
    }
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::ClearCache { name: name.clone() }).await;
    let why = r.as_ref().err().map(|e| e.message.clone()).unwrap_or_default();
    audit::record(&st.db, Entry { actor: &user.username, action: "site.clear_cache", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &why }).await;
    let message = match r? {
        AgentResponse::Done { message } => message,
        _ => return Err(unexpected()),
    };
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}

pub async fn delete_release(State(st): State<AppState>, user: AuthUser, Path((name, release)): Path<(String, String)>) -> ApiResult<Json<serde_json::Value>> {
    deploy_site(&st, &name).await?;
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::DeleteRelease { name: name.clone(), release: release.clone() }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "app.release.delete", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &release }).await;
    let message = match r? {
        AgentResponse::Done { message } => message,
        _ => String::new(),
    };
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}

pub async fn status(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>) -> ApiResult<Json<AppRunState>> {
    app_site(&st, &name).await?;
    match call_api(&st.cfg.agent_socket, &AgentCommand::AppStatus { name }).await? {
        AgentResponse::App { app } => Ok(Json(app)),
        _ => Err(unexpected()),
    }
}

pub async fn control(State(st): State<AppState>, user: AuthUser, Path((name, action)): Path<(String, String)>) -> ApiResult<Json<serde_json::Value>> {
    app_site(&st, &name).await?;
    let action = match action.as_str() {
        "start" => AppAction::Start,
        "stop" => AppAction::Stop,
        "restart" => AppAction::Restart,
        _ => return Err(ApiError::not_found()),
    };
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::AppControl { name: name.clone(), action }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "app.control", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &format!("{action:?}").to_lowercase() }).await;
    let message = match r? {
        AgentResponse::Done { message } => message,
        _ => String::new(),
    };
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}

#[derive(Deserialize)]
pub struct LogsQuery {
    pub lines: Option<u32>,
}

#[derive(Serialize)]
pub struct LogsResp {
    pub text: String,
}

pub async fn logs(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>, Query(q): Query<LogsQuery>) -> ApiResult<Json<LogsResp>> {
    app_site(&st, &name).await?;
    match call_api(&st.cfg.agent_socket, &AgentCommand::AppLogs { name, lines: q.lines.unwrap_or(200) }).await? {
        AgentResponse::Logs { text } => Ok(Json(LogsResp { text })),
        _ => Err(unexpected()),
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvVar {
    pub key: String,
    pub value: String,
}

pub async fn get_env(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>) -> ApiResult<Json<Vec<EnvVar>>> {
    app_site(&st, &name).await?;
    match call_api(&st.cfg.agent_socket, &AgentCommand::GetEnv { name }).await? {
        AgentResponse::Env { vars } => Ok(Json(vars.into_iter().map(|(key, value)| EnvVar { key, value }).collect())),
        _ => Err(unexpected()),
    }
}

pub async fn put_env(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(vars): Json<Vec<EnvVar>>) -> ApiResult<Json<serde_json::Value>> {
    app_site(&st, &name).await?;
    let mut list = Vec::new();
    for v in vars {
        let k = v.key.trim().to_string();
        nanopanel_core::app::env_key(&k)?;
        list.push((k, v.value));
    }
    let keys = list.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(", ");
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::SetEnv { name: name.clone(), vars: list }).await;
    // names only: values are secrets
    audit::record(&st.db, Entry { actor: &user.username, action: "app.env", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &keys }).await;
    let message = match r? {
        AgentResponse::Done { message } => message,
        _ => String::new(),
    };
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeReq {
    pub version: nanopanel_core::app::NodeVersion,
}

pub async fn install_node(State(st): State<AppState>, user: AuthUser, Json(req): Json<NodeReq>) -> ApiResult<Json<serde_json::Value>> {
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::InstallNode { version: req.version }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "runtime.node", target: &req.version.major().to_string(), ip: &user.ip, ok: r.is_ok(), detail: "" }).await;
    let message = match r? {
        AgentResponse::Done { message } => message,
        _ => String::new(),
    };
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}
