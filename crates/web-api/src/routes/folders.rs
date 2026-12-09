//! Folders: a way to group sites and apps (for example one folder per
//! client). Only the panel knows about them.

use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::db::now;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

#[derive(Serialize, sqlx::FromRow)]
pub struct FolderView {
    pub name: String,
    pub description: String,
    pub created_at: i64,
    pub sites: i64,
}

pub fn check_name(n: &str) -> ApiResult<String> {
    let n = n.trim();
    if n.is_empty() || n.chars().count() > 40 || !n.chars().all(|c| c.is_alphanumeric() || " -_.&".contains(c)) {
        return Err(ApiError::bad_request("Folder names are 1-40 letters, digits, spaces or - _ . &"));
    }
    Ok(n.to_string())
}

fn check_desc(d: &str) -> ApiResult<String> {
    let d = d.trim();
    if d.chars().count() > 200 || d.chars().any(|c| c.is_control()) {
        return Err(ApiError::bad_request("The description is at most 200 characters on one line."));
    }
    Ok(d.to_string())
}

/// The folder id for a name (None for "no folder").
pub async fn resolve(st: &AppState, name: Option<&str>) -> ApiResult<Option<i64>> {
    match name.map(str::trim).filter(|n| !n.is_empty()) {
        None => Ok(None),
        Some(n) => {
            let id: Option<(i64,)> = sqlx::query_as("SELECT id FROM folders WHERE name = ?").bind(n).fetch_optional(&st.db).await?;
            id.map(|x| Some(x.0)).ok_or_else(|| ApiError::bad_request("That folder does not exist."))
        }
    }
}

pub async fn list(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<Vec<FolderView>>> {
    let v: Vec<FolderView> = sqlx::query_as(
        "SELECT f.name, f.description, f.created_at, (SELECT COUNT(*) FROM sites s WHERE s.folder_id = f.id) AS sites FROM folders f ORDER BY f.name COLLATE NOCASE",
    )
    .fetch_all(&st.db)
    .await?;
    Ok(Json(v))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FolderReq {
    pub name: String,
    #[serde(default)]
    pub description: String,
}

pub async fn create(State(st): State<AppState>, user: AuthUser, Json(req): Json<FolderReq>) -> ApiResult<Json<serde_json::Value>> {
    let name = check_name(&req.name)?;
    let desc = check_desc(&req.description)?;
    let r = sqlx::query("INSERT INTO folders (name, description, created_at) VALUES (?, ?, ?)").bind(&name).bind(&desc).bind(now()).execute(&st.db).await;
    if let Err(sqlx::Error::Database(e)) = &r {
        if e.is_unique_violation() {
            return Err(ApiError::bad_request("A folder with that name already exists."));
        }
    }
    r?;
    audit::record(&st.db, Entry { actor: &user.username, action: "folder.create", target: &name, ip: &user.ip, ok: true, detail: "" }).await;
    Ok(Json(serde_json::json!({ "ok": true, "name": name })))
}

pub async fn update(State(st): State<AppState>, user: AuthUser, Path(old): Path<String>, Json(req): Json<FolderReq>) -> ApiResult<Json<serde_json::Value>> {
    let id = resolve(&st, Some(&old)).await?.ok_or_else(ApiError::not_found)?;
    let name = check_name(&req.name)?;
    let desc = check_desc(&req.description)?;
    let r = sqlx::query("UPDATE folders SET name = ?, description = ? WHERE id = ?").bind(&name).bind(&desc).bind(id).execute(&st.db).await;
    if let Err(sqlx::Error::Database(e)) = &r {
        if e.is_unique_violation() {
            return Err(ApiError::bad_request("A folder with that name already exists."));
        }
    }
    r?;
    audit::record(&st.db, Entry { actor: &user.username, action: "folder.update", target: &name, ip: &user.ip, ok: true, detail: &format!("was {old}") }).await;
    Ok(Json(serde_json::json!({ "ok": true, "name": name })))
}

/// Deleting a folder never deletes sites: they move out of it.
pub async fn delete(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    let id = resolve(&st, Some(&name)).await?.ok_or_else(ApiError::not_found)?;
    let mut tx = st.db.begin().await?;
    sqlx::query("UPDATE sites SET folder_id = NULL WHERE folder_id = ?").bind(id).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM folders WHERE id = ?").bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "folder.delete", target: &name, ip: &user.ip, ok: true, detail: "" }).await;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoveReq {
    pub folder: Option<String>,
}

pub async fn move_site(State(st): State<AppState>, user: AuthUser, Path(site): Path<String>, Json(req): Json<MoveReq>) -> ApiResult<Json<serde_json::Value>> {
    let (sid, _) = crate::routes::sites::load_pub(&st, &site).await?;
    let fid = resolve(&st, req.folder.as_deref()).await?;
    sqlx::query("UPDATE sites SET folder_id = ? WHERE id = ?").bind(fid).bind(sid).execute(&st.db).await?;
    let to = req.folder.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("(no folder)");
    audit::record(&st.db, Entry { actor: &user.username, action: "site.move", target: &site, ip: &user.ip, ok: true, detail: &format!("to {to}") }).await;
    Ok(Json(serde_json::json!({ "ok": true })))
}
