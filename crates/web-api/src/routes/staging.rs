//! Clone a project, make a staging copy, push a staging copy to live.

use axum::extract::{Path, State};
use axum::Json;
use nanopanel_core::clone::{self as cl, CloneMode, DbCopy};
use nanopanel_core::protocol::{AgentCommand, AgentResponse};
use nanopanel_core::site::{self, SiteSpec};
use serde::Deserialize;

use crate::agent_client::call_api;
use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::routes::databases::gen_password;
use crate::routes::sites::{self, SiteView};
use crate::state::AppState;
use crate::telegram;

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloneReq {
    pub name: String,
    pub domain: String,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct StagingReq {
    #[serde(default)]
    pub domain: Option<String>,
}

async fn db_names(st: &AppState, site_id: i64) -> ApiResult<Vec<String>> {
    let rows: Vec<(String,)> = sqlx::query_as("SELECT name FROM databases WHERE site_id = ? ORDER BY id").bind(site_id).fetch_all(&st.db).await?;
    Ok(rows.into_iter().map(|r| r.0).collect())
}

async fn make_copy(st: &AppState, user: &AuthUser, from: &str, name: &str, domain: &str, staging: bool) -> ApiResult<SiteView> {
    let (src_id, src) = sites::load_pub(st, from).await?;
    if !cl::can_clone(src.kind) {
        return Err(ApiError::bad_request("Only static, WordPress and Laravel projects can be copied.").hint("Deploy an app to a new project instead."));
    }
    if src.staging_of.is_some() && staging {
        return Err(ApiError::bad_request("This is already a staging copy."));
    }
    let name = name.trim().to_string();
    site::site_name(&name)?;
    let exists: Option<(i64,)> = sqlx::query_as("SELECT id FROM sites WHERE name = ?").bind(&name).fetch_optional(&st.db).await?;
    if exists.is_some() {
        return Err(ApiError::bad_request(format!("A project named {name} already exists.")));
    }
    let base = sites::spec_pub(&src);
    let spec = SiteSpec {
        name: name.clone(),
        domains: vec![domain.trim().to_lowercase()],
        www_redirect: false,
        ssl: false,
        ..base
    };
    spec.validate()?;
    sites::check_domains_free(st, &spec).await?;
    let mut copies = Vec::new();
    for db in db_names(st, src_id).await? {
        let to = cl::map_db(from, &name, &db).ok_or_else(|| ApiError::bad_request(format!("Database {db} cannot be renamed for {name}.")))?;
        copies.push(DbCopy { from: db, to, password: gen_password() });
    }
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::CloneSite { from: from.to_string(), to: spec.clone(), dbs: copies.clone(), mode: CloneMode::New }).await;
    let action = if staging { "site.staging" } else { "site.clone" };
    audit::record(&st.db, Entry { actor: &user.username, action, target: &name, ip: &user.ip, ok: r.is_ok(), detail: &format!("from {from}, {}", spec.primary()) }).await;
    r?;
    let t = now();
    let mut tx = st.db.begin().await?;
    // a copy goes in the same folder as its source
    let id = sqlx::query("INSERT INTO sites (name, kind, php_version, www_redirect, upload_mb, max_exec_secs, php_memory_mb, created_at, updated_at, app_json, limits_json, staging_of, folder_id) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,(SELECT folder_id FROM sites WHERE id = ?))")
        .bind(&spec.name)
        .bind(sites::kind_str(spec.kind))
        .bind(sites::php_str(spec.php))
        .bind(spec.www_redirect)
        .bind(spec.upload_mb as i64)
        .bind(spec.max_exec_secs as i64)
        .bind(spec.php_memory_mb as i64)
        .bind(t)
        .bind(t)
        .bind(None::<String>)
        .bind(spec.limits.as_ref().map(|l| serde_json::to_string(l).unwrap()))
        .bind(staging.then_some(src_id))
        .bind(src_id)
        .execute(&mut *tx)
        .await?
        .last_insert_rowid();
    sqlx::query("INSERT INTO domains (site_id, domain, is_primary, created_at) VALUES (?,?,1,?)").bind(id).bind(spec.primary()).bind(t).execute(&mut *tx).await?;
    for c in &copies {
        sqlx::query("INSERT INTO databases (site_id, name, password_enc, created_at) VALUES (?, ?, ?, ?)")
            .bind(id)
            .bind(&c.to)
            .bind(st.secrets.seal(c.password.as_bytes()))
            .bind(t)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(sites::load_pub(st, &name).await?.1)
}

pub async fn clone(State(st): State<AppState>, user: AuthUser, Path(from): Path<String>, Json(req): Json<CloneReq>) -> ApiResult<Json<SiteView>> {
    Ok(Json(make_copy(&st, &user, &from, &req.name, &req.domain, false).await?))
}

pub async fn staging(State(st): State<AppState>, user: AuthUser, Path(from): Path<String>, Json(req): Json<StagingReq>) -> ApiResult<Json<SiteView>> {
    let (_, src) = sites::load_pub(&st, &from).await?;
    let domain = req.domain.unwrap_or_else(|| format!("staging.{}", src.primary_domain.trim_start_matches("www.")));
    Ok(Json(make_copy(&st, &user, &from, &cl::staging_name(&from), &domain, true).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PushReq {
    /// The live project's name, typed to confirm.
    pub confirm: String,
}

pub async fn push(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(req): Json<PushReq>) -> ApiResult<Json<serde_json::Value>> {
    let (stg_id, stg) = sites::load_pub(&st, &name).await?;
    let live = stg.staging_of.clone().ok_or_else(|| ApiError::bad_request("This project is not a staging copy."))?;
    if req.confirm != live {
        return Err(ApiError::bad_request(format!("Type {live} to confirm.")));
    }
    let (live_id, live_view) = sites::load_pub(&st, &live).await?;
    let live_dbs = db_names(&st, live_id).await?;
    let mut copies = Vec::new();
    for db in db_names(&st, stg_id).await? {
        if let Some(to) = cl::map_db(&name, &live, &db) {
            if live_dbs.contains(&to) {
                copies.push(DbCopy { from: db, to, password: String::new() });
            }
        }
    }
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::CloneSite { from: name.clone(), to: sites::spec_pub(&live_view), dbs: copies.clone(), mode: CloneMode::Push }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "site.push", target: &live, ip: &user.ip, ok: r.is_ok(), detail: &format!("from {name}, {} database(s)", copies.len()) }).await;
    let message = match r? {
        AgentResponse::Done { message } => message,
        _ => String::new(),
    };
    telegram::alert(&st, format!("Staging {name} was pushed to {live} by {}. A backup of {live} was taken first.", user.username));
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}
