use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::audit::{self, Entry};
use crate::auth::*;
use crate::crypto::random_token;
use crate::db::now;
use crate::error::{ApiError, ApiResult};
use crate::state::{AppState, PendingLogin};
use crate::telegram;

fn cookie_headers(value: String) -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert(axum::http::header::SET_COOKIE, value.parse().unwrap());
    h
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginReq {
    pub username: String,
    pub password: String,
}

#[derive(Serialize)]
pub struct LoginResp {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub two_factor_token: Option<String>,
}

fn unix() -> u64 { now() as u64 }

pub async fn login(
    State(st): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(req): Json<LoginReq>,
) -> ApiResult<(HeaderMap, Json<LoginResp>)> {
    let ip_key = format!("ip:{ip}");
    let user_key = format!("user:{}", req.username.to_lowercase());
    if st.limiter.is_blocked(&ip_key) || st.limiter.is_blocked(&user_key) {
        audit::record(&st.db, Entry { actor: &req.username, action: "auth.login_blocked", target: "", ip: &ip, ok: false, detail: "rate limited" }).await;
        return Err(ApiError::too_many());
    }
    let row: Option<(i64, String, String, bool)> =
        sqlx::query_as("SELECT id, username, password_hash, totp_enabled FROM users WHERE username = ?")
            .bind(&req.username)
            .fetch_optional(&st.db)
            .await?;
    let ok = match &row {
        Some((_, _, hash, _)) => verify_password(&req.password, hash),
        None => {
            dummy_verify(&req.password);
            false
        }
    };
    if !ok {
        let hit_limit = st.limiter.fail(&ip_key) | st.limiter.fail(&user_key);
        // read by fail2ban (jail "nanopanel"); nothing user-typed on this line
        tracing::warn!("nanopanel login failed from {ip}");
        audit::record(&st.db, Entry { actor: &req.username, action: "auth.login_failed", target: "", ip: &ip, ok: false, detail: "bad username or password" }).await;
        if hit_limit {
            telegram::alert(&st, format!("Login locked for 15 minutes after repeated failures from {ip}."));
        }
        return Err(ApiError::new(axum::http::StatusCode::UNAUTHORIZED, "bad_credentials", "Wrong username or password."));
    }
    let (user_id, username, _, totp_enabled) = row.unwrap();
    if totp_enabled {
        let t = random_token(24);
        let mut p = st.pending.lock().unwrap();
        let n = now();
        p.retain(|_, v| v.expires_at > n);
        p.insert(t.clone(), PendingLogin { user_id, username, expires_at: n + 300, attempts: 0 });
        return Ok((HeaderMap::new(), Json(LoginResp { ok: true, two_factor_token: Some(t) })));
    }
    finish_login(&st, user_id, &username, &ip, &headers, &user_key).await
}

async fn finish_login(st: &AppState, user_id: i64, username: &str, ip: &str, headers: &HeaderMap, user_key: &str)
    -> ApiResult<(HeaderMap, Json<LoginResp>)> {
    st.limiter.clear(user_key);
    let (_, token) = create_session(st, user_id, ip, &user_agent(headers)).await?;
    audit::record(&st.db, Entry { actor: username, action: "auth.login", target: "", ip, ok: true, detail: "" }).await;
    telegram::alert(st, format!("Admin {username} signed in from {ip}."));
    Ok((cookie_headers(session_cookie(&token)), Json(LoginResp { ok: true, two_factor_token: None })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TwoFactorReq {
    pub two_factor_token: String,
    pub code: String,
}

pub async fn login_2fa(
    State(st): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(req): Json<TwoFactorReq>,
) -> ApiResult<(HeaderMap, Json<LoginResp>)> {
    let ip_key = format!("ip:{ip}");
    if st.limiter.is_blocked(&ip_key) {
        return Err(ApiError::too_many());
    }
    let (user_id, username) = {
        let mut p = st.pending.lock().unwrap();
        let entry = p.get_mut(&req.two_factor_token);
        match entry {
            Some(e) if e.expires_at > now() && e.attempts < 5 => {
                e.attempts += 1;
                (e.user_id, e.username.clone())
            }
            _ => {
                p.remove(&req.two_factor_token);
                return Err(ApiError::unauthorized().hint("The sign-in expired. Enter your password again."));
            }
        }
    };
    let (secret_enc, last_step): (Option<Vec<u8>>, i64) =
        sqlx::query_as("SELECT totp_secret_enc, totp_last_step FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_one(&st.db)
            .await?;
    let secret = st.secrets.open(&secret_enc.ok_or_else(|| ApiError::internal("2FA enabled without secret"))?)?;
    let totp = totp_for(&secret, &username)?;
    match check_totp(&totp, &req.code, unix(), last_step) {
        Some(step) => {
            sqlx::query("UPDATE users SET totp_last_step = ? WHERE id = ?").bind(step).bind(user_id).execute(&st.db).await?;
            st.pending.lock().unwrap().remove(&req.two_factor_token);
            let user_key = format!("user:{username}");
            finish_login(&st, user_id, &username, &ip, &headers, &user_key).await
        }
        None => {
            st.limiter.fail(&ip_key);
            tracing::warn!("nanopanel login failed from {ip}");
            audit::record(&st.db, Entry { actor: &username, action: "auth.2fa_failed", target: "", ip: &ip, ok: false, detail: "" }).await;
            Err(ApiError::new(axum::http::StatusCode::UNAUTHORIZED, "bad_code", "That code is not valid.")
                .hint("Use the current 6-digit code from your authenticator app. Check the phone's clock."))
        }
    }
}

pub async fn logout(State(st): State<AppState>, user: AuthUser) -> ApiResult<(HeaderMap, Json<serde_json::Value>)> {
    sqlx::query("DELETE FROM sessions WHERE id = ?").bind(&user.session_id).execute(&st.db).await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "auth.logout", target: "", ip: &user.ip, ok: true, detail: "" }).await;
    Ok((cookie_headers(clear_cookie()), Json(serde_json::json!({ "ok": true }))))
}

#[derive(Serialize)]
pub struct Me {
    pub username: String,
    pub two_factor_enabled: bool,
    pub product: &'static str,
    pub version: &'static str,
}

pub async fn me(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<Me>> {
    let (enabled,): (bool,) = sqlx::query_as("SELECT totp_enabled FROM users WHERE id = ?")
        .bind(user.user_id)
        .fetch_one(&st.db)
        .await?;
    Ok(Json(Me {
        username: user.username,
        two_factor_enabled: enabled,
        product: nanopanel_core::PRODUCT_NAME,
        version: env!("CARGO_PKG_VERSION"),
    }))
}

#[derive(Serialize, sqlx::FromRow)]
pub struct SessionRow {
    pub id: String,
    pub created_at: i64,
    pub last_seen_at: i64,
    pub ip: String,
    pub user_agent: String,
    #[sqlx(skip)]
    pub current: bool,
}

pub async fn sessions(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<Vec<SessionRow>>> {
    let mut rows: Vec<SessionRow> = sqlx::query_as(
        "SELECT id, created_at, last_seen_at, ip, user_agent FROM sessions WHERE user_id = ? AND expires_at > ? ORDER BY last_seen_at DESC",
    )
    .bind(user.user_id)
    .bind(now())
    .fetch_all(&st.db)
    .await?;
    for r in &mut rows {
        r.current = r.id == user.session_id;
    }
    Ok(Json(rows))
}

pub async fn revoke_session(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    if id.len() != 16 || !id.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(ApiError::not_found());
    }
    let r = sqlx::query("DELETE FROM sessions WHERE id = ? AND user_id = ?")
        .bind(&id)
        .bind(user.user_id)
        .execute(&st.db)
        .await?;
    if r.rows_affected() == 0 {
        return Err(ApiError::not_found());
    }
    audit::record(&st.db, Entry { actor: &user.username, action: "session.revoked", target: &id, ip: &user.ip, ok: true, detail: "" }).await;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Serialize)]
pub struct TotpSetup {
    pub secret: String,
    pub otpauth_url: String,
    pub qr_svg: String,
}

pub async fn totp_setup(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<TotpSetup>> {
    let secret = new_totp_secret();
    let totp = totp_for(&secret, &user.username)?;
    let url = totp.get_url();
    sqlx::query("UPDATE users SET totp_pending_enc = ? WHERE id = ?")
        .bind(st.secrets.seal(&secret))
        .bind(user.user_id)
        .execute(&st.db)
        .await?;
    Ok(Json(TotpSetup { secret: totp_base32(&secret), qr_svg: qr_svg(&url)?, otpauth_url: url }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodeReq {
    pub code: String,
}

pub async fn totp_enable(State(st): State<AppState>, user: AuthUser, Json(req): Json<CodeReq>) -> ApiResult<Json<serde_json::Value>> {
    let (pending,): (Option<Vec<u8>>,) = sqlx::query_as("SELECT totp_pending_enc FROM users WHERE id = ?")
        .bind(user.user_id)
        .fetch_one(&st.db)
        .await?;
    let pending = pending.ok_or_else(|| ApiError::bad_request("Start 2FA setup first."))?;
    let secret = st.secrets.open(&pending)?;
    let totp = totp_for(&secret, &user.username)?;
    let step = check_totp(&totp, &req.code, unix(), 0).ok_or_else(|| {
        ApiError::bad_request("That code is not valid.").hint("Scan the QR code again and enter the current 6-digit code.")
    })?;
    sqlx::query("UPDATE users SET totp_secret_enc = totp_pending_enc, totp_pending_enc = NULL, totp_enabled = 1, totp_last_step = ?, updated_at = ? WHERE id = ?")
        .bind(step)
        .bind(now())
        .bind(user.user_id)
        .execute(&st.db)
        .await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "auth.2fa_enabled", target: "", ip: &user.ip, ok: true, detail: "" }).await;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisableReq {
    pub password: String,
    pub code: String,
}

pub async fn totp_disable(State(st): State<AppState>, user: AuthUser, Json(req): Json<DisableReq>) -> ApiResult<Json<serde_json::Value>> {
    let (hash, secret_enc, last_step): (String, Option<Vec<u8>>, i64) =
        sqlx::query_as("SELECT password_hash, totp_secret_enc, totp_last_step FROM users WHERE id = ?")
            .bind(user.user_id)
            .fetch_one(&st.db)
            .await?;
    let ok_pw = verify_password(&req.password, &hash);
    let ok_code = match secret_enc {
        Some(enc) => {
            let secret = st.secrets.open(&enc)?;
            check_totp(&totp_for(&secret, &user.username)?, &req.code, unix(), last_step).is_some()
        }
        None => false,
    };
    if !ok_pw || !ok_code {
        audit::record(&st.db, Entry { actor: &user.username, action: "auth.2fa_disable_failed", target: "", ip: &user.ip, ok: false, detail: "" }).await;
        return Err(ApiError::bad_request("Password or code is wrong."));
    }
    sqlx::query("UPDATE users SET totp_secret_enc = NULL, totp_pending_enc = NULL, totp_enabled = 0, updated_at = ? WHERE id = ?")
        .bind(now())
        .bind(user.user_id)
        .execute(&st.db)
        .await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "auth.2fa_disabled", target: "", ip: &user.ip, ok: true, detail: "" }).await;
    telegram::alert(&st, format!("Two-factor sign-in was turned OFF for {}.", user.username));
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PasswordReq {
    pub current_password: String,
    pub new_password: String,
}

pub async fn change_password(State(st): State<AppState>, user: AuthUser, Json(req): Json<PasswordReq>) -> ApiResult<Json<serde_json::Value>> {
    let (hash,): (String,) = sqlx::query_as("SELECT password_hash FROM users WHERE id = ?")
        .bind(user.user_id)
        .fetch_one(&st.db)
        .await?;
    if !verify_password(&req.current_password, &hash) {
        audit::record(&st.db, Entry { actor: &user.username, action: "auth.password_change_failed", target: "", ip: &user.ip, ok: false, detail: "" }).await;
        return Err(ApiError::bad_request("The current password is wrong."));
    }
    nanopanel_core::validate::password(&req.new_password)?;
    let new_hash = hash_password(&req.new_password)?;
    sqlx::query("UPDATE users SET password_hash = ?, updated_at = ? WHERE id = ?")
        .bind(new_hash)
        .bind(now())
        .bind(user.user_id)
        .execute(&st.db)
        .await?;
    // sign out every other session
    sqlx::query("DELETE FROM sessions WHERE user_id = ? AND id != ?")
        .bind(user.user_id)
        .bind(&user.session_id)
        .execute(&st.db)
        .await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "auth.password_changed", target: "", ip: &user.ip, ok: true, detail: "other sessions signed out" }).await;
    Ok(Json(serde_json::json!({ "ok": true })))
}
