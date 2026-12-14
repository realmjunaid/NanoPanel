//! File manager and log viewer: thin wrappers over the agent, which runs
//! file operations as the site user below the site's home.

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;
use nanopanel_core::files::{FileEntry, FileOp};
use nanopanel_core::protocol::{AgentCommand, AgentResponse, LogSource};
use serde::{Deserialize, Serialize};

use crate::agent_client::call_api;
use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::routes::apps::save_upload;
use crate::routes::sites;
use crate::state::AppState;

pub const MAX_FILE_UPLOAD: u64 = 1024 * 1024 * 1024;

fn unexpected() -> ApiError {
    ApiError::internal("unexpected agent answer")
}

/// A safe name for Content-Disposition.
fn attachment_name(path: &str) -> String {
    let base = path.rsplit('/').next().unwrap_or("download");
    let s: String = base.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
    if s.is_empty() || s.starts_with('.') && s.len() == 1 {
        "download".into()
    } else {
        s
    }
}

/// Stream a file the agent left in the uploads folder, then remove it.
pub(crate) async fn send_file(st: &AppState, file: &str, size: u64, name: &str, ctype: &str) -> ApiResult<Response> {
    if file.contains('/') || file.starts_with('.') || file.len() > 80 {
        return Err(unexpected());
    }
    let path = st.cfg.uploads().join(file);
    let f = tokio::fs::File::open(&path).await.map_err(ApiError::internal)?;
    let _ = tokio::fs::remove_file(&path).await;
    let body = Body::from_stream(tokio_util::io::ReaderStream::new(f));
    Ok((
        [
            (header::CONTENT_TYPE, ctype.to_string()),
            (header::CONTENT_LENGTH, size.to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\"")),
            (header::CACHE_CONTROL, "no-store".to_string()),
            (header::HeaderName::from_static("x-content-type-options"), "nosniff".to_string()),
        ],
        body,
    )
        .into_response())
}

/// The file manager works on a normal project or a container project (both
/// have a home folder and their own Linux user; the agent confines every
/// operation to that folder and runs it as that user).
async fn project(st: &AppState, name: &str) -> ApiResult<()> {
    match sites::load_pub(st, name).await {
        Ok(_) => Ok(()),
        Err(e) if e.status == axum::http::StatusCode::NOT_FOUND => {
            nanopanel_core::site::site_name(name).map_err(|_| ApiError::not_found())?;
            sqlx::query_scalar::<_, i64>("SELECT id FROM containers WHERE name = ?").bind(name).fetch_optional(&st.db).await?.map(|_| ()).ok_or_else(ApiError::not_found)
        }
        Err(e) => Err(e),
    }
}

async fn files_call(st: &AppState, name: &str, op: FileOp) -> ApiResult<AgentResponse> {
    op.validate()?;
    call_api(&st.cfg.agent_socket, &AgentCommand::Files { name: name.to_string(), op }).await
}

#[derive(Deserialize)]
pub struct PathQuery {
    #[serde(default)]
    pub path: String,
}

pub async fn list(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>, Query(q): Query<PathQuery>) -> ApiResult<Json<Vec<FileEntry>>> {
    project(&st, &name).await?;
    match files_call(&st, &name, FileOp::List { path: q.path }).await? {
        AgentResponse::Entries { entries } => Ok(Json(entries)),
        _ => Err(unexpected()),
    }
}

#[derive(Serialize)]
pub struct TextResp {
    pub text: String,
}

pub async fn read(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>, Query(q): Query<PathQuery>) -> ApiResult<Json<TextResp>> {
    project(&st, &name).await?;
    match files_call(&st, &name, FileOp::Read { path: q.path }).await? {
        AgentResponse::Text { text } => Ok(Json(TextResp { text })),
        _ => Err(unexpected()),
    }
}

pub async fn download(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Query(q): Query<PathQuery>) -> ApiResult<Response> {
    project(&st, &name).await?;
    let r = files_call(&st, &name, FileOp::Download { path: q.path.clone() }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "file.download", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &q.path }).await;
    match r? {
        AgentResponse::File { file, size } => send_file(&st, &file, size, &attachment_name(&q.path), "application/octet-stream").await,
        _ => Err(unexpected()),
    }
}

/// Upload or save a file: the raw request body becomes the file at `path`.
pub async fn upload(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Query(q): Query<PathQuery>, body: Body) -> ApiResult<Json<serde_json::Value>> {
    project(&st, &name).await?;
    nanopanel_core::files::rel_name(&q.path)?;
    let (id, mut guard, size) = save_upload(&st, body, "put", MAX_FILE_UPLOAD, "The file is larger than 1 GB.").await?;
    let r = files_call(&st, &name, FileOp::Write { path: q.path.clone(), upload: id }).await;
    // the agent removes the upload either way
    guard.0 = None;
    audit::record(&st.db, Entry { actor: &user.username, action: "file.write", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &format!("{} ({} bytes)", q.path, size) }).await;
    // e.g. "Saved. Laravel's cached settings were refreshed."
    let message = match r? {
        AgentResponse::Done { message } => message,
        _ => "Saved.".into(),
    };
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}

/// The file list joins a folder and an empty name as `folder/`. That means
/// "this folder" (extract here); drop one trailing slash so the path rules accept it.
fn trim_trailing_slash(p: &mut String) {
    if p.len() > 1 && p.ends_with('/') && !p.ends_with("//") {
        p.pop();
    }
}

fn normalize_paths(op: &mut FileOp) {
    let one = trim_trailing_slash;
    match op {
        FileOp::List { path } | FileOp::Read { path } | FileOp::Write { path, .. } | FileOp::Mkdir { path } | FileOp::Create { path } | FileOp::Download { path } | FileOp::Chmod { path, .. } => one(path),
        FileOp::Rename { from, to } => {
            one(from);
            one(to);
        }
        FileOp::Delete { paths } => paths.iter_mut().for_each(one),
        FileOp::Zip { paths, dest } => {
            paths.iter_mut().for_each(one);
            one(dest);
        }
        FileOp::Unzip { path, dest } => {
            one(path);
            one(dest);
        }
    }
}

/// mkdir, create, rename, delete, chmod, zip, unzip.
pub async fn op(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(op): Json<FileOp>) -> ApiResult<Json<serde_json::Value>> {
    project(&st, &name).await?;
    let mut op = op;
    normalize_paths(&mut op);
    if !op.mutates() || matches!(op, FileOp::Write { .. }) {
        return Err(ApiError::bad_request("Use the list, read, upload or download routes for this."));
    }
    let detail = serde_json::to_string(&op).unwrap_or_default();
    let detail: String = detail.chars().take(300).collect();
    let r = files_call(&st, &name, op).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "file.op", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &detail }).await;
    r?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

// ---- logs ----

#[derive(Deserialize)]
pub struct LogQuery {
    pub source: String,
    pub id: Option<u32>,
    pub lines: Option<u32>,
    pub filter: Option<String>,
}

fn source(q: &LogQuery) -> ApiResult<LogSource> {
    Ok(match q.source.as_str() {
        "nginx_access" => LogSource::NginxAccess,
        "nginx_error" => LogSource::NginxError,
        "php_error" => LogSource::PhpError,
        "php_access" => LogSource::PhpAccess,
        "app" => LogSource::App,
        "cron" => LogSource::Cron { id: q.id.ok_or_else(|| ApiError::bad_request("Choose a cron job."))? },
        _ => return Err(ApiError::bad_request("Unknown log.")),
    })
}

pub async fn read_log(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>, Query(q): Query<LogQuery>) -> ApiResult<Json<TextResp>> {
    sites::load_pub(&st, &name).await?;
    let src = source(&q)?;
    let cmd = AgentCommand::ReadLog { name, source: src, lines: q.lines.unwrap_or(200), filter: q.filter.clone().filter(|f| !f.is_empty()) };
    match call_api(&st.cfg.agent_socket, &cmd).await? {
        AgentResponse::Text { text } => Ok(Json(TextResp { text })),
        _ => Err(unexpected()),
    }
}

pub async fn download_log(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>, Query(q): Query<LogQuery>) -> ApiResult<Response> {
    sites::load_pub(&st, &name).await?;
    let src = source(&q)?;
    let label = match &src {
        LogSource::Cron { id } => format!("cron-{id}"),
        _ => q.source.replace('_', "-"),
    };
    match call_api(&st.cfg.agent_socket, &AgentCommand::DownloadLog { name: name.clone(), source: src }).await? {
        AgentResponse::File { file, size } => send_file(&st, &file, size, &format!("{name}-{label}.log"), "text/plain; charset=utf-8").await,
        _ => Err(unexpected()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_here_drops_the_trailing_slash() {
        let mut op = FileOp::Unzip { path: "public/pack.zip".into(), dest: "public/".into() };
        normalize_paths(&mut op);
        assert_eq!(op, FileOp::Unzip { path: "public/pack.zip".into(), dest: "public".into() });
        assert!(op.validate().is_ok());
        let mut rooted = FileOp::Unzip { path: "pack.zip".into(), dest: String::new() };
        normalize_paths(&mut rooted);
        assert!(rooted.validate().is_ok());
    }
}
