//! AI access keys for the MCP endpoint. A key is shown once and stored as
//! its SHA-256 (keys are 160 random bits, so a fast hash is enough). Each
//! key has a scope: `read` < `operate` < `full`.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::crypto::{random_token, sha256_hex};
use crate::db::now;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

pub const KEY_PREFIX: &str = "npk_";
/// Calls per key per minute.
pub const CALLS_PER_MINUTE: usize = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    /// List and read: projects, logs, metrics, status. No secrets.
    Read,
    /// Create, deploy, restart, env, containers up/down, SSL, backups, databases.
    Operate,
    /// Everything, including delete, restore and the firewall.
    Full,
}

impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Read => "read",
            Scope::Operate => "operate",
            Scope::Full => "full",
        }
    }
    pub fn parse(s: &str) -> Option<Scope> {
        match s {
            "read" => Some(Scope::Read),
            "operate" => Some(Scope::Operate),
            "full" => Some(Scope::Full),
            _ => None,
        }
    }
}

/// Who is calling through MCP. Put on internal requests as an extension;
/// the `AuthUser` extractor turns it into the acting user.
#[derive(Debug, Clone)]
pub struct McpCaller {
    pub key_id: i64,
    pub key_name: String,
    pub scope: Scope,
    pub user_id: i64,
    pub ip: String,
}

impl McpCaller {
    /// Actor name in the audit log.
    pub fn actor(&self) -> String { format!("ai:{}", self.key_name) }
}

/// Key names: letters, digits, space, dot, dash, underscore; 1-40 chars.
pub fn valid_name(s: &str) -> Result<(), ApiError> {
    let ok = !s.is_empty()
        && s.chars().count() <= 40
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '-' | '_'))
        && !s.starts_with(' ')
        && !s.ends_with(' ');
    if ok {
        Ok(())
    } else {
        Err(ApiError::bad_request("Use 1-40 letters, digits, spaces, dots, dashes or underscores for the key name."))
    }
}

/// A new key: `npk_` + 40 hex chars.
pub fn new_key() -> String { format!("{KEY_PREFIX}{}", random_token(20)) }

fn well_formed(key: &str) -> bool {
    key.len() == KEY_PREFIX.len() + 40
        && key.starts_with(KEY_PREFIX)
        && key[KEY_PREFIX.len()..].chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

pub enum AuthFail {
    /// No or malformed key, unknown, revoked or expired key.
    Bad,
    /// Too many bad keys from this IP.
    Blocked,
    /// This key made too many calls in the last minute.
    RateLimited,
    Internal,
}

/// Check the `Authorization: Bearer npk_...` header. The key is never logged.
pub async fn authenticate(st: &AppState, headers: &HeaderMap, ip: &str) -> Result<McpCaller, AuthFail> {
    let bad_key = format!("mcp-bad:{ip}");
    if st.mcp_bad_auth.is_blocked(&bad_key) {
        return Err(AuthFail::Blocked);
    }
    let key = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")))
        .map(str::trim)
        .unwrap_or("");
    let fail = |st: &AppState| {
        st.mcp_bad_auth.fail(&bad_key);
        AuthFail::Bad
    };
    if !well_formed(key) {
        return Err(fail(st));
    }
    let row: Option<(i64, String, String, i64, Option<i64>, Option<i64>)> = sqlx::query_as(
        "SELECT id, name, scope, user_id, last_used_at, expires_at FROM ai_keys WHERE key_hash = ?",
    )
    .bind(sha256_hex(key))
    .fetch_optional(&st.db)
    .await
    .map_err(|_| AuthFail::Internal)?;
    let Some((id, name, scope, user_id, last_used, expires)) = row else { return Err(fail(st)) };
    let t = now();
    if expires.map(|e| e <= t).unwrap_or(false) {
        return Err(fail(st));
    }
    let scope = Scope::parse(&scope).ok_or(AuthFail::Internal)?;
    let calls = format!("mcp-key:{id}");
    if st.mcp_calls.is_blocked(&calls) {
        return Err(AuthFail::RateLimited);
    }
    st.mcp_calls.fail(&calls);
    if last_used.map(|l| t - l > 30).unwrap_or(true) {
        let _ = sqlx::query("UPDATE ai_keys SET last_used_at = ? WHERE id = ?").bind(t).bind(id).execute(&st.db).await;
    }
    Ok(McpCaller { key_id: id, key_name: name, scope, user_id, ip: ip.to_string() })
}

// ----- REST: Settings -> AI access (signed-in admin only, never an AI key) -----

#[derive(Serialize, sqlx::FromRow)]
pub struct KeyView {
    pub id: i64,
    pub name: String,
    pub prefix: String,
    pub scope: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    pub expires_at: Option<i64>,
}

#[derive(Serialize)]
pub struct Created {
    #[serde(flatten)]
    pub view: KeyView,
    /// Shown once.
    pub key: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateReq {
    pub name: String,
    pub scope: Scope,
    /// 1-3650 days; omit for a key that does not expire.
    #[serde(default)]
    pub expires_in_days: Option<u32>,
}

fn human_only(u: &AuthUser) -> ApiResult<()> {
    if u.session_id.starts_with("mcp:") {
        return Err(ApiError::forbidden("AI keys cannot manage AI keys."));
    }
    Ok(())
}

pub async fn list(State(st): State<AppState>, u: AuthUser) -> ApiResult<Json<Vec<KeyView>>> {
    human_only(&u)?;
    let rows: Vec<KeyView> = sqlx::query_as(
        "SELECT id, name, prefix, scope, created_at, last_used_at, expires_at FROM ai_keys ORDER BY created_at DESC, id DESC",
    )
    .fetch_all(&st.db)
    .await?;
    Ok(Json(rows))
}

pub async fn create(State(st): State<AppState>, u: AuthUser, Json(req): Json<CreateReq>) -> ApiResult<Json<Created>> {
    human_only(&u)?;
    let (view, key) = insert_key(&st.db, &req.name, req.scope, u.user_id, req.expires_in_days, &u.username, &u.ip).await?;
    Ok(Json(Created { view, key }))
}

/// Make a key (the panel page and `nanopanel ai-key create` both use this).
/// Returns the stored view and the key, which is never shown again.
pub async fn insert_key(db: &sqlx::SqlitePool, name: &str, scope: Scope, user_id: i64, expires_in_days: Option<u32>, actor: &str, ip: &str) -> Result<(KeyView, String), ApiError> {
    let name = name.trim().to_string();
    valid_name(&name)?;
    if let Some(d) = expires_in_days {
        if !(1..=3650).contains(&d) {
            return Err(ApiError::bad_request("Expiry must be between 1 and 3650 days."));
        }
    }
    let n: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM ai_keys").fetch_one(db).await?;
    if n.0 >= 50 {
        return Err(ApiError::bad_request("You have 50 AI keys. Revoke one first."));
    }
    let taken: Option<(i64,)> = sqlx::query_as("SELECT id FROM ai_keys WHERE name = ?").bind(&name).fetch_optional(db).await?;
    if taken.is_some() {
        return Err(ApiError::bad_request("A key with this name exists. Pick another name."));
    }
    let key = new_key();
    let prefix: String = key.chars().take(KEY_PREFIX.len() + 6).collect();
    let t = now();
    let expires = expires_in_days.map(|d| t + d as i64 * 86_400);
    let id = sqlx::query("INSERT INTO ai_keys (name, prefix, key_hash, scope, user_id, created_at, expires_at) VALUES (?,?,?,?,?,?,?)")
        .bind(&name)
        .bind(&prefix)
        .bind(sha256_hex(&key))
        .bind(scope.as_str())
        .bind(user_id)
        .bind(t)
        .bind(expires)
        .execute(db)
        .await?
        .last_insert_rowid();
    audit::record(db, Entry { actor, action: "ai_key.create", target: &name, ip, ok: true, detail: &format!("scope {}", scope.as_str()) }).await;
    Ok((KeyView { id, name, prefix, scope: scope.as_str().into(), created_at: t, last_used_at: None, expires_at: expires }, key))
}

pub async fn revoke(State(st): State<AppState>, u: AuthUser, Path(id): Path<i64>) -> ApiResult<Json<serde_json::Value>> {
    human_only(&u)?;
    let row: Option<(String,)> = sqlx::query_as("SELECT name FROM ai_keys WHERE id = ?").bind(id).fetch_optional(&st.db).await?;
    let (name,) = row.ok_or_else(ApiError::not_found)?;
    sqlx::query("DELETE FROM ai_keys WHERE id = ?").bind(id).execute(&st.db).await?;
    audit::record(&st.db, Entry { actor: &u.username, action: "ai_key.revoke", target: &name, ip: &u.ip, ok: true, detail: "" }).await;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_format() {
        let k = new_key();
        assert!(well_formed(&k), "{k}");
        assert_ne!(new_key(), k);
        assert!(!well_formed("npk_short"));
        assert!(!well_formed(&k.replace("npk_", "xxx_")));
        assert!(!well_formed(&format!("{k} ")));
        assert!(!well_formed(&k.to_uppercase()));
    }

    #[test]
    fn names() {
        assert!(valid_name("Claude Code").is_ok());
        assert!(valid_name("cursor-laptop_2.0").is_ok());
        for bad in ["", " x", "x ", "a;rm -rf /", "<script>", "a\nb", "ক", &"a".repeat(41)] {
            assert!(valid_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn scope_order() {
        assert!(Scope::Read < Scope::Operate && Scope::Operate < Scope::Full);
        assert_eq!(Scope::parse("full"), Some(Scope::Full));
        assert_eq!(Scope::parse("admin"), None);
    }
}
