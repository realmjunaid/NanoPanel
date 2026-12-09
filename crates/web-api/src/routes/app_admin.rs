//! Admin sign-in and password reset for Laravel, Node.js and Python
//! projects (WordPress has its own routes).

use axum::extract::{Path, State};
use axum::Json;
use nanopanel_core::admin::{self, AdminAction};
use nanopanel_core::protocol::{AgentCommand, AgentResponse};
use nanopanel_core::site::SiteKind;
use serde::Deserialize;

use crate::agent_client::call_api;
use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::routes::sites::{self, SiteView};
use crate::state::AppState;

async fn site(st: &AppState, name: &str) -> ApiResult<(i64, SiteView)> {
    let (id, v) = sites::load_pub(st, name).await?;
    if !matches!(v.kind, SiteKind::Laravel | SiteKind::Node | SiteKind::Python) {
        return Err(ApiError::bad_request("Admin sign-in is for Laravel, Node.js and Python projects (WordPress has its own tab)."));
    }
    Ok((id, v))
}

fn msg(r: AgentResponse) -> String {
    match r {
        AgentResponse::Done { message } => message,
        _ => String::new(),
    }
}

async fn reset_cmd(st: &AppState, id: i64) -> ApiResult<String> {
    let c: (String,) = sqlx::query_as("SELECT admin_reset_cmd FROM sites WHERE id = ?").bind(id).fetch_one(&st.db).await?;
    Ok(c.0)
}

pub async fn get(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    let (id, v) = site(&st, &name).await?;
    // Laravel: the users come from the app itself; a broken app just gives none
    let (users, users_error) = if v.kind == SiteKind::Laravel {
        match call_api(&st.cfg.agent_socket, &AgentCommand::AppAdmin { name: name.clone(), action: AdminAction::ListUsers }).await {
            Ok(r) => (msg(r).lines().map(|l| l.trim().to_string()).filter(|l| admin::admin_user(l).is_ok()).collect::<Vec<_>>(), None),
            Err(e) => (vec![], Some(e.message)),
        }
    } else {
        (vec![], None)
    };
    Ok(Json(serde_json::json!({
        "kind": v.kind,
        "users": users,
        "users_error": users_error,
        "reset_cmd": reset_cmd(&st, id).await?,
        "connector": admin::connector_snippet(v.kind),
        "login_path": admin::LOGIN_PATH,
        "ttl_secs": admin::LOGIN_TTL_SECS,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginReq {
    pub user: String,
}

pub async fn login(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(req): Json<LoginReq>) -> ApiResult<Json<serde_json::Value>> {
    use sha2::Digest;
    let (_, v) = site(&st, &name).await?;
    admin::admin_user(&req.user)?;
    if v.primary_domain.is_empty() {
        return Err(ApiError::bad_request("This project has no domain."));
    }
    let token = crate::crypto::random_token(32);
    let token_hash = hex::encode(sha2::Sha256::digest(token.as_bytes()));
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::AppAdmin { name: name.clone(), action: AdminAction::ArmLogin { user: req.user.clone(), token_hash } }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "app.admin_login", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &format!("as {}", req.user) }).await;
    r?;
    let scheme = if v.ssl { "https" } else { "http" };
    Ok(Json(serde_json::json!({ "url": format!("{scheme}://{}{}?token={token}", v.primary_domain, admin::LOGIN_PATH) })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PasswordReq {
    pub user: String,
    pub password: String,
}

pub async fn password(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(req): Json<PasswordReq>) -> ApiResult<Json<serde_json::Value>> {
    let (id, v) = site(&st, &name).await?;
    let command = if v.kind == SiteKind::Laravel { None } else { Some(reset_cmd(&st, id).await?).filter(|c| !c.is_empty()) };
    if v.kind != SiteKind::Laravel && command.is_none() {
        return Err(ApiError::bad_request("Set the password reset command for this app first."));
    }
    let action = AdminAction::ResetPassword { user: req.user.clone(), password: req.password, command };
    action.validate()?;
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::AppAdmin { name: name.clone(), action }).await;
    // never the password
    audit::record(&st.db, Entry { actor: &user.username, action: "app.admin_password", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &format!("user {}", req.user) }).await;
    Ok(Json(serde_json::json!({ "ok": true, "message": msg(r?) })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsReq {
    pub reset_cmd: String,
}

pub async fn settings(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(req): Json<SettingsReq>) -> ApiResult<Json<serde_json::Value>> {
    let (id, v) = site(&st, &name).await?;
    if v.kind == SiteKind::Laravel {
        return Err(ApiError::bad_request("Laravel needs no reset command; the panel uses the app's own User model."));
    }
    let cmd = req.reset_cmd.trim().to_string();
    if !cmd.is_empty() {
        nanopanel_core::app::command_words(&cmd).map_err(ApiError::bad_request)?;
        if cmd.contains("{port}") {
            return Err(ApiError::bad_request("{port} is only for the start command."));
        }
    }
    sqlx::query("UPDATE sites SET admin_reset_cmd = ? WHERE id = ?").bind(&cmd).bind(id).execute(&st.db).await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "app.admin_settings", target: &name, ip: &user.ip, ok: true, detail: &cmd }).await;
    Ok(Json(serde_json::json!({ "ok": true })))
}
