//! Passwords (Argon2id), TOTP 2FA, sessions and the `AuthUser` extractor.

use std::net::{IpAddr, SocketAddr};

use argon2::password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Request};
use axum::body::Body;
use subtle::ConstantTimeEq;
use totp_rs::{Algorithm, Secret, TOTP};

use crate::crypto::{random_token, sha256_hex};
use crate::db::now;
use crate::error::ApiError;
use crate::state::AppState;

pub const SESSION_COOKIE: &str = "np_session";
pub const SESSION_TTL: i64 = 7 * 24 * 3600;
pub const SESSION_IDLE: i64 = 24 * 3600;

fn argon() -> Argon2<'static> {
    // Argon2id, 19 MiB, 2 passes: OWASP minimum, light enough for a small VPS.
    let params = argon2::Params::new(19 * 1024, 2, 1, None).expect("argon2 params");
    Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
}

pub fn hash_password(pw: &str) -> anyhow::Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    argon()
        .hash_password(pw.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| anyhow::anyhow!("hash: {e}"))
}

pub fn verify_password(pw: &str, hash: &str) -> bool {
    match PasswordHash::new(hash) {
        Ok(h) => argon().verify_password(pw.as_bytes(), &h).is_ok(),
        Err(_) => false,
    }
}

/// A fixed hash used to spend the same time when a username does not exist.
pub fn dummy_verify(pw: &str) {
    static DUMMY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let h = DUMMY.get_or_init(|| hash_password("dummy-password-for-timing").unwrap());
    let _ = verify_password(pw, h);
}

pub fn new_totp_secret() -> Vec<u8> {
    let mut b = vec![0u8; 20];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut b);
    b
}

pub fn totp_for(secret: &[u8], account: &str) -> anyhow::Result<TOTP> {
    TOTP::new(
        Algorithm::SHA1,
        6,
        1,
        30,
        secret.to_vec(),
        Some(nanopanel_core::PRODUCT_NAME.to_string()),
        account.to_string(),
    )
    .map_err(|e| anyhow::anyhow!("totp: {e}"))
}

pub fn totp_base32(secret: &[u8]) -> String {
    Secret::Raw(secret.to_vec()).to_encoded().to_string()
}

/// Check a 6-digit code within ±1 step. Returns the matched step if it is
/// newer than `last_step` (prevents reusing the same code).
pub fn check_totp(totp: &TOTP, code: &str, unix: u64, last_step: i64) -> Option<i64> {
    let code = code.trim();
    if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let cur = (unix / 30) as i64;
    for step in [cur - 1, cur, cur + 1] {
        if step <= last_step || step < 0 {
            continue;
        }
        let expected = totp.generate(step as u64 * 30);
        if bool::from(expected.as_bytes().ct_eq(code.as_bytes())) {
            return Some(step);
        }
    }
    None
}

pub fn qr_svg(url: &str) -> anyhow::Result<String> {
    let code = qrcode::QrCode::new(url.as_bytes())?;
    Ok(code
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(200, 200)
        .quiet_zone(true)
        .build())
}

pub fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    for h in headers.get_all(axum::http::header::COOKIE) {
        let s = h.to_str().ok()?;
        for part in s.split(';') {
            if let Some((k, v)) = part.trim().split_once('=') {
                if k == name {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

pub fn session_cookie(token: &str) -> String {
    format!("{SESSION_COOKIE}={token}; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age={SESSION_TTL}")
}

pub fn clear_cookie() -> String {
    format!("{SESSION_COOKIE}=; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=0")
}

/// Create a session row and return (public id, secret token).
pub async fn create_session(st: &AppState, user_id: i64, ip: &str, ua: &str) -> Result<(String, String), ApiError> {
    let token = random_token(32);
    let id = random_token(8);
    let t = now();
    sqlx::query("INSERT INTO sessions (id, token_hash, user_id, created_at, last_seen_at, expires_at, ip, user_agent) VALUES (?,?,?,?,?,?,?,?)")
        .bind(&id)
        .bind(sha256_hex(&token))
        .bind(user_id)
        .bind(t)
        .bind(t)
        .bind(t + SESSION_TTL)
        .bind(ip)
        .bind(ua.chars().take(200).collect::<String>())
        .execute(&st.db)
        .await?;
    Ok((id, token))
}

/// Real client IP. When Nginx on this machine proxies to the panel, the peer
/// is 127.0.0.1 and `X-Forwarded-For` (set by our Nginx, not the browser) is used.
pub fn client_ip(parts: &Parts) -> String {
    let peer = parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip());
    forwarded_client_ip(peer, &parts.headers).unwrap_or_else(|| "unknown".into())
}

pub fn client_ip_from_request(req: &Request<Body>) -> Option<IpAddr> {
    let peer = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip());
    forwarded_client_ip(peer, req.headers()).and_then(|s| s.parse().ok()).or(peer)
}

fn forwarded_client_ip(peer: Option<IpAddr>, headers: &HeaderMap) -> Option<String> {
    let peer = peer?;
    if peer.is_loopback() {
        if let Some(v) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
            let first = v.split(',').next()?.trim();
            if !first.is_empty() && first.parse::<IpAddr>().is_ok() {
                return Some(first.to_string());
            }
        }
    }
    Some(peer.to_string())
}

pub fn user_agent(headers: &HeaderMap) -> String {
    headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string()
}

/// The signed-in admin. Use as a handler argument to require login.
#[derive(Debug, Clone)]
pub struct AuthUser {
    pub user_id: i64,
    pub username: String,
    pub session_id: String,
    pub ip: String,
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> Result<Self, Self::Rejection> {
        // An internal request made by the MCP endpoint for an AI key. Only
        // code in this process can add this extension; HTTP clients cannot.
        if let Some(c) = parts.extensions.get::<crate::ai_keys::McpCaller>() {
            use crate::ai_keys::Scope;
            // second line of defense behind the per-tool scope check
            let m = &parts.method;
            let allowed = match c.scope {
                Scope::Read => *m == axum::http::Method::GET,
                Scope::Operate => *m != axum::http::Method::DELETE,
                Scope::Full => true,
            };
            if !allowed {
                return Err(ApiError::forbidden("This AI key's scope does not allow this action."));
            }
            return Ok(AuthUser { user_id: c.user_id, username: c.actor(), session_id: format!("mcp:{}", c.key_id), ip: c.ip.clone() });
        }
        let token = cookie_value(&parts.headers, SESSION_COOKIE).ok_or_else(ApiError::unauthorized)?;
        if token.len() != 64 || !token.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(ApiError::unauthorized());
        }
        let t = now();
        let row: Option<(String, i64, String, i64, i64)> = sqlx::query_as(
            "SELECT s.id, s.user_id, u.username, s.last_seen_at, s.expires_at
             FROM sessions s JOIN users u ON u.id = s.user_id WHERE s.token_hash = ?",
        )
        .bind(sha256_hex(&token))
        .fetch_optional(&st.db)
        .await?;
        let (session_id, user_id, username, last_seen, expires) = row.ok_or_else(ApiError::unauthorized)?;
        if expires < t || t - last_seen > SESSION_IDLE {
            sqlx::query("DELETE FROM sessions WHERE id = ?").bind(&session_id).execute(&st.db).await?;
            return Err(ApiError::unauthorized());
        }
        if t - last_seen > 60 {
            sqlx::query("UPDATE sessions SET last_seen_at = ? WHERE id = ?")
                .bind(t)
                .bind(&session_id)
                .execute(&st.db)
                .await?;
        }
        Ok(AuthUser { user_id, username, session_id, ip: client_ip(parts) })
    }
}

/// Client IP for handlers that do not require login.
pub struct ClientIp(pub String);

impl<S: Send + Sync> FromRequestParts<S> for ClientIp {
    type Rejection = std::convert::Infallible;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(ClientIp(client_ip(parts)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_hash_roundtrip() {
        let h = hash_password("correct horse battery").unwrap();
        assert!(h.starts_with("$argon2id$"));
        assert!(verify_password("correct horse battery", &h));
        assert!(!verify_password("wrong", &h));
        assert!(!verify_password("x", "not-a-hash"));
    }

    #[test]
    fn totp_window_and_replay() {
        let secret = new_totp_secret();
        let t = totp_for(&secret, "admin").unwrap();
        let now = 1_700_000_000u64;
        let code = t.generate(now);
        let step = check_totp(&t, &code, now, 0).unwrap();
        assert_eq!(step, (now / 30) as i64);
        // replay of same step is refused
        assert!(check_totp(&t, &code, now, step).is_none());
        // previous step accepted (clock skew)
        let prev = t.generate(now - 30);
        assert!(check_totp(&t, &prev, now, 0).is_some());
        // two steps old refused
        let old = t.generate(now - 90);
        assert!(check_totp(&t, &old, now, 0).is_none());
        assert!(check_totp(&t, "12345", now, 0).is_none());
        assert!(check_totp(&t, "abcdef", now, 0).is_none());
    }

    #[test]
    fn cookie_parsing() {
        let mut h = HeaderMap::new();
        h.insert(axum::http::header::COOKIE, "a=1; np_session=abc; b=2".parse().unwrap());
        assert_eq!(cookie_value(&h, "np_session").as_deref(), Some("abc"));
        assert_eq!(cookie_value(&h, "zz"), None);
    }

    #[test]
    fn qr_renders_svg() {
        assert!(qr_svg("otpauth://totp/x").unwrap().contains("<svg"));
    }
}
