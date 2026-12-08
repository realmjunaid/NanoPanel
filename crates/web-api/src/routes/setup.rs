use axum::extract::State;
use axum::http::HeaderMap;
use axum::Json;
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;

use crate::audit::{self, Entry};
use crate::auth::{create_session, hash_password, session_cookie, user_agent, ClientIp};
use crate::db::now;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

#[derive(Serialize)]
pub struct SetupStatus {
    pub needs_setup: bool,
    pub product: &'static str,
}

pub async fn user_count(st: &AppState) -> Result<i64, sqlx::Error> {
    let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users").fetch_one(&st.db).await?;
    Ok(n)
}

/// Create the one-time setup token file if there is no admin yet.
pub async fn ensure_setup_token(st: &AppState) -> anyhow::Result<Option<String>> {
    if user_count(st).await? > 0 {
        let _ = std::fs::remove_file(st.cfg.setup_token_path());
        return Ok(None);
    }
    let p = st.cfg.setup_token_path();
    if let Ok(t) = std::fs::read_to_string(&p) {
        return Ok(Some(t.trim().to_string()));
    }
    let t = crate::crypto::random_token(16);
    crate::crypto::write_secret_file(&p, &t)?;
    Ok(Some(t))
}

pub async fn status(State(st): State<AppState>) -> ApiResult<Json<SetupStatus>> {
    Ok(Json(SetupStatus { needs_setup: user_count(&st).await? == 0, product: nanopanel_core::PRODUCT_NAME }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupReq {
    pub setup_token: String,
    pub username: String,
    pub password: String,
}

pub async fn create_admin(
    State(st): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(req): Json<SetupReq>,
) -> ApiResult<(HeaderMap, Json<serde_json::Value>)> {
    if st.limiter.is_blocked(&format!("ip:{ip}")) {
        return Err(ApiError::too_many());
    }
    if user_count(&st).await? > 0 {
        return Err(ApiError::forbidden("Setup is already done.").hint("Sign in with your admin account."));
    }
    let expected = std::fs::read_to_string(st.cfg.setup_token_path()).unwrap_or_default();
    let expected = expected.trim();
    if expected.is_empty() || !bool::from(expected.as_bytes().ct_eq(req.setup_token.trim().as_bytes())) {
        st.limiter.fail(&format!("ip:{ip}"));
        audit::record(&st.db, Entry { actor: "-", action: "setup.bad_token", target: "", ip: &ip, ok: false, detail: "" }).await;
        return Err(ApiError::forbidden("The setup token is wrong.")
            .hint("Run: sudo cat /var/lib/nanopanel/setup-token on the server."));
    }
    nanopanel_core::validate::admin_username(&req.username)?;
    nanopanel_core::validate::password(&req.password)?;
    let hash = hash_password(&req.password)?;
    let t = now();
    // INSERT only if still empty, to avoid a race between two setup requests.
    let res = sqlx::query(
        "INSERT INTO users (username, password_hash, created_at, updated_at)
         SELECT ?, ?, ?, ? WHERE NOT EXISTS (SELECT 1 FROM users)",
    )
    .bind(&req.username)
    .bind(&hash)
    .bind(t)
    .bind(t)
    .execute(&st.db)
    .await?;
    if res.rows_affected() != 1 {
        return Err(ApiError::forbidden("Setup is already done."));
    }
    let user_id = res.last_insert_rowid();
    let _ = std::fs::remove_file(st.cfg.setup_token_path());
    audit::record(&st.db, Entry { actor: &req.username, action: "setup.admin_created", target: &req.username, ip: &ip, ok: true, detail: "" }).await;
    let (_, token) = create_session(&st, user_id, &ip, &user_agent(&headers)).await?;
    let mut h = HeaderMap::new();
    h.insert(axum::http::header::SET_COOKIE, session_cookie(&token).parse().unwrap());
    Ok((h, Json(serde_json::json!({ "ok": true }))))
}
