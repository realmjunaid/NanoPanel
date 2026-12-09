//! Redis: server setup, and per-project access (ACL user + key prefix).
//! Passwords are generated here, kept encrypted, and only their SHA-256
//! goes to the agent's ACL file. WordPress also gets the object cache.

use axum::extract::{Path, State};
use axum::Json;
use nanopanel_core::protocol::{AgentCommand, AgentResponse};
use nanopanel_core::redis::{self as rd, RedisStatus};
use nanopanel_core::site::SiteKind;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::agent_client::call_api;
use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::routes::sites;
use crate::state::AppState;

pub async fn status(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<RedisStatus>> {
    match call_api(&st.cfg.agent_socket, &AgentCommand::RedisStatus).await? {
        AgentResponse::Redis { info } => Ok(Json(info)),
        _ => Err(ApiError::internal("unexpected agent answer")),
    }
}

#[derive(Deserialize)]
pub struct SetupReq {
    max_mb: u32,
}

pub async fn setup(State(st): State<AppState>, user: AuthUser, Json(req): Json<SetupReq>) -> ApiResult<Json<RedisStatus>> {
    rd::check_max_mb(req.max_mb)?;
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::SetupRedis { max_mb: req.max_mb }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "redis.setup", target: "", ip: &user.ip, ok: r.is_ok(), detail: &format!("{} MB", req.max_mb) }).await;
    r?;
    status(State(st), user).await
}

#[derive(Serialize)]
pub struct SiteRedis {
    pub enabled: bool,
    pub host: &'static str,
    pub port: u16,
    pub username: String,
    pub prefix: String,
    /// WordPress gets the object cache plugin wired up.
    pub wordpress: bool,
    /// Only right after turning it on or when asked for.
    pub password: Option<String>,
}

async fn secret(st: &AppState, name: &str) -> ApiResult<(i64, Option<String>, SiteKind)> {
    let (id, v) = sites::load_pub(st, name).await?;
    let row: (Option<Vec<u8>>,) = sqlx::query_as("SELECT redis_enc FROM sites WHERE id = ?").bind(id).fetch_one(&st.db).await?;
    let pw = match row.0 {
        Some(enc) => Some(String::from_utf8(st.secrets.open(&enc)?).map_err(ApiError::internal)?),
        None => None,
    };
    Ok((id, pw, v.kind))
}

fn view(name: &str, kind: SiteKind, enabled: bool, password: Option<String>) -> SiteRedis {
    SiteRedis { enabled, host: "127.0.0.1", port: rd::PORT, username: rd::user_for(name), prefix: rd::prefix_for(name), wordpress: kind == SiteKind::Wordpress, password }
}

pub async fn get_site(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>) -> ApiResult<Json<SiteRedis>> {
    let (_, pw, kind) = secret(&st, &name).await?;
    Ok(Json(view(&name, kind, pw.is_some(), None)))
}

fn gen() -> String {
    use rand::Rng;
    const SET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    let mut r = rand::rngs::OsRng;
    (0..40).map(|_| SET[r.gen_range(0..SET.len())] as char).collect()
}

#[derive(Serialize)]
pub struct Enabled {
    #[serde(flatten)]
    pub redis: SiteRedis,
    pub message: String,
}

pub async fn enable(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>) -> ApiResult<Json<Enabled>> {
    let (id, old, kind) = secret(&st, &name).await?;
    let had = old.is_some();
    let password = old.unwrap_or_else(gen);
    let hash = hex::encode(Sha256::digest(password.as_bytes()));
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::SetRedisSite { site: name.clone(), password_hash: Some(hash) }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "redis.enable", target: &name, ip: &user.ip, ok: r.is_ok(), detail: "" }).await;
    r?;
    if let Err(e) = sqlx::query("UPDATE sites SET redis_enc = ? WHERE id = ?").bind(st.secrets.seal(password.as_bytes())).bind(id).execute(&st.db).await {
        let revert = had.then(|| hex::encode(Sha256::digest(password.as_bytes())));
        let _ = call_api(&st.cfg.agent_socket, &AgentCommand::SetRedisSite { site: name.clone(), password_hash: revert }).await;
        return Err(e.into());
    }
    let mut message = format!("Redis is on. Keys must start with {}.", rd::prefix_for(&name));
    if kind == SiteKind::Wordpress {
        let wp = call_api(&st.cfg.agent_socket, &AgentCommand::WpRedis { site: name.clone(), password: Some(password.clone()) }).await;
        audit::record(&st.db, Entry { actor: &user.username, action: "redis.wordpress", target: &name, ip: &user.ip, ok: wp.is_ok(), detail: "on" }).await;
        message = match wp {
            Ok(AgentResponse::Done { message }) => message,
            Ok(_) => message,
            Err(e) => format!("Redis access is ready, but WordPress was not changed: {}", e.message),
        };
    }
    Ok(Json(Enabled { redis: view(&name, kind, true, Some(password)), message }))
}

pub async fn reveal(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>) -> ApiResult<Json<SiteRedis>> {
    let (_, pw, kind) = secret(&st, &name).await?;
    let pw = pw.ok_or_else(|| ApiError::bad_request("Redis is off for this project."))?;
    audit::record(&st.db, Entry { actor: &user.username, action: "redis.password.view", target: &name, ip: &user.ip, ok: true, detail: "" }).await;
    Ok(Json(view(&name, kind, true, Some(pw))))
}

pub async fn disable(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>) -> ApiResult<Json<SiteRedis>> {
    let (id, _, kind) = secret(&st, &name).await?;
    if kind == SiteKind::Wordpress {
        // best effort: a site without WordPress installed has nothing to undo
        let _ = call_api(&st.cfg.agent_socket, &AgentCommand::WpRedis { site: name.clone(), password: None }).await;
    }
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::SetRedisSite { site: name.clone(), password_hash: None }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "redis.disable", target: &name, ip: &user.ip, ok: r.is_ok(), detail: "" }).await;
    r?;
    sqlx::query("UPDATE sites SET redis_enc = NULL WHERE id = ?").bind(id).execute(&st.db).await?;
    Ok(Json(view(&name, kind, false, None)))
}
