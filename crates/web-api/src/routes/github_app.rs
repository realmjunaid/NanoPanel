//! Connect GitHub the way Dokploy does: a GitHub App owned by the admin.
//!
//! 1. "Connect GitHub": the panel gives the browser a manifest and GitHub
//!    shows one "Create GitHub App" button (read-only Contents and
//!    Metadata, no webhook, private to the owner).
//! 2. GitHub sends the browser back with a code; the panel trades it for the
//!    app's private key (kept encrypted) and sends the browser on to
//!    "Install", where the admin picks all or some repositories.
//! 3. GitHub sends the browser back with the installation id.
//!
//! From then on the panel signs a short JWT with the app key and asks GitHub
//! for a one-hour, read-only installation token whenever it needs one, so
//! no long-lived token exists. Nothing is deployed automatically: no
//! webhooks, no polling.
//!
//! The two return addresses are opened by the browser coming back from
//! GitHub, and the panel's cookies are SameSite=Strict, so they cannot use
//! the login. Each is protected by a random single-use `state` (stored in
//! the database for 15 minutes) and the installation id is checked with
//! GitHub using the app key.

use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use nanopanel_core::git;
use ring::rand::SystemRandom;
use ring::signature::{RsaKeyPair, RSA_PKCS1_SHA256};
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;

use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::crypto::random_token;
use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;

/// GitHub's website (the browser goes there); the API base is `st.github_api`.
const WEB: &str = "https://github.com";
const STATE_TTL: i64 = 15 * 60;

const KEYS: [&str; 6] = ["github_app_id", "github_app_slug", "github_app_key", "github_installation_id", "github_login", "github_state"];

/// Remove every GitHub App setting (a token is a separate setting).
pub async fn forget(st: &AppState) -> ApiResult<()> {
    for k in KEYS {
        sqlx::query("DELETE FROM settings WHERE key = ?").bind(k).execute(&st.db).await?;
    }
    Ok(())
}

async fn get(st: &AppState, key: &str) -> ApiResult<Option<String>> {
    let r: Option<(Option<String>,)> = sqlx::query_as("SELECT value FROM settings WHERE key = ?").bind(key).fetch_optional(&st.db).await?;
    Ok(r.and_then(|r| r.0))
}

async fn set(st: &AppState, key: &str, value: &str) -> ApiResult<()> {
    sqlx::query("INSERT INTO settings (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value, value_enc = NULL").bind(key).bind(value).execute(&st.db).await?;
    Ok(())
}

/// The app as saved: its key never leaves this module except to sign.
pub struct AppCreds {
    pub id: String,
    pub slug: String,
    pem: String,
    pub installation: Option<String>,
    pub login: Option<String>,
}

pub async fn creds(st: &AppState) -> ApiResult<Option<AppCreds>> {
    let (Some(id), Some(slug)) = (get(st, "github_app_id").await?, get(st, "github_app_slug").await?) else {
        return Ok(None);
    };
    let enc: Option<(Option<Vec<u8>>,)> = sqlx::query_as("SELECT value_enc FROM settings WHERE key = 'github_app_key'").fetch_optional(&st.db).await?;
    let Some(enc) = enc.and_then(|e| e.0) else { return Ok(None) };
    let pem = String::from_utf8(st.secrets.open(&enc)?).map_err(ApiError::internal)?;
    Ok(Some(AppCreds { id, slug, pem, installation: get(st, "github_installation_id").await?, login: get(st, "github_login").await? }))
}

// ---- signing ----

fn key_pair(pem: &str) -> Result<RsaKeyPair, String> {
    let mut label = "";
    let mut body = String::new();
    for line in pem.lines().map(str::trim) {
        if let Some(l) = line.strip_prefix("-----BEGIN ").and_then(|l| l.strip_suffix("-----")) {
            label = if l == "RSA PRIVATE KEY" { "rsa" } else if l == "PRIVATE KEY" { "pkcs8" } else { "" };
        } else if !line.starts_with("-----") {
            body.push_str(line);
        }
    }
    let der = STANDARD.decode(body).map_err(|_| "the app key is not valid".to_string())?;
    match label {
        "rsa" => RsaKeyPair::from_der(&der),
        "pkcs8" => RsaKeyPair::from_pkcs8(&der),
        _ => return Err("the app key is not an RSA private key".into()),
    }
    .map_err(|e| format!("the app key was rejected: {e}"))
}

/// A GitHub App JWT: issued a minute ago (clock skew), valid for 9 minutes.
fn app_jwt(app_id: &str, pem: &str, now: i64) -> Result<String, String> {
    let kp = key_pair(pem)?;
    let head = URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256","typ":"JWT"}"#);
    let claims = URL_SAFE_NO_PAD.encode(serde_json::json!({"iat": now - 60, "exp": now + 540, "iss": app_id}).to_string());
    let signing = format!("{head}.{claims}");
    let mut sig = vec![0u8; kp.public().modulus_len()];
    kp.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), signing.as_bytes(), &mut sig).map_err(|_| "signing failed".to_string())?;
    Ok(format!("{signing}.{}", URL_SAFE_NO_PAD.encode(sig)))
}

fn github_error(status: u16, what: &str) -> ApiError {
    ApiError::bad_request(format!("GitHub refused {what} (status {status})."))
        .hint("Disconnect GitHub in Settings and connect it again if the app was deleted or changed on GitHub.")
}

async fn api_call(req: reqwest::RequestBuilder, what: &str) -> ApiResult<reqwest::Response> {
    let r = req
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("User-Agent", "NanoPanel")
        .send()
        .await
        .map_err(|e| {
            tracing::warn!("github request failed: {e}");
            ApiError::bad_request("Could not reach GitHub.").hint("Check the server's internet connection.")
        })?;
    if r.status().is_success() {
        Ok(r)
    } else {
        Err(github_error(r.status().as_u16(), what))
    }
}

/// GitHub App installation tokens used to be a 40-character `ghs_…` string.
/// Since the 2026 rollout they are a longer opaque `ghs_APPID_JWT` (~520
/// characters, with `.` and `-`). Accept both; do not parse the JWT.
fn installation_token_ok(t: &str) -> bool {
    const MAX: usize = 2048;
    t.len() >= 40
        && t.len() <= MAX
        && t.starts_with("ghs_")
        && t[4..].chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// A read-only token for the installation, valid for an hour.
pub async fn installation_token(st: &AppState, c: &AppCreds) -> ApiResult<String> {
    let id = c.installation.as_deref().ok_or_else(|| ApiError::bad_request("GitHub is not installed yet.").hint("Press Install on GitHub in Settings."))?;
    let jwt = app_jwt(&c.id, &c.pem, db::now()).map_err(ApiError::internal)?;
    let url = format!("{}/app/installations/{id}/access_tokens", st.github_api);
    let body = serde_json::json!({"permissions": {"contents": "read", "metadata": "read"}});
    let r = api_call(st.http.post(&url).bearer_auth(jwt).json(&body), "a token for the installation").await?;
    #[derive(Deserialize)]
    struct Tok {
        token: String,
    }
    let t: Tok = r.json().await.map_err(|e| ApiError::bad_request(format!("Unexpected answer from GitHub: {e}")))?;
    if !installation_token_ok(&t.token) {
        return Err(ApiError::bad_request("GitHub sent an unexpected token."));
    }
    Ok(t.token)
}

// ---- one-time states ----

async fn new_state(st: &AppState, kind: &str) -> ApiResult<String> {
    let s = random_token(24);
    set(st, "github_state", &format!("{kind}:{s}:{}", db::now() + STATE_TTL)).await?;
    Ok(s)
}

/// Check and use up the saved state (it is deleted whatever the outcome).
async fn take_state(st: &AppState, kind: &str, given: Option<&str>) -> ApiResult<bool> {
    let saved = get(st, "github_state").await?;
    sqlx::query("DELETE FROM settings WHERE key = 'github_state'").execute(&st.db).await?;
    let (Some(saved), Some(given)) = (saved, given) else { return Ok(false) };
    let mut p = saved.splitn(3, ':');
    let (Some(k), Some(s), Some(exp)) = (p.next(), p.next(), p.next()) else { return Ok(false) };
    let fresh = exp.parse::<i64>().map(|e| e > db::now()).unwrap_or(false);
    Ok(k == kind && fresh && !given.is_empty() && bool::from(s.as_bytes().ct_eq(given.as_bytes())))
}

// ---- step 1: manifest ----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestReq {
    /// The address the browser uses for the panel (window.location.origin).
    pub origin: String,
    #[serde(default)]
    pub name: Option<String>,
    /// Create the app under this organization instead of the admin's account.
    #[serde(default)]
    pub org: Option<String>,
}

#[derive(Serialize)]
pub struct ManifestView {
    /// Where the browser POSTs the form field `manifest`.
    pub action_url: String,
    pub manifest: String,
}

pub fn manifest(origin: &str, name: &str) -> serde_json::Value {
    serde_json::json!({
        "name": name,
        "url": origin,
        "redirect_url": format!("{origin}/api/github/app/callback"),
        "setup_url": format!("{origin}/api/github/app/installed"),
        "setup_on_update": true,
        "request_oauth_on_install": false,
        "public": false,
        "description": "Lets NanoPanel read your repositories (read-only) so you can deploy them by hand.",
        "default_permissions": {"contents": "read", "metadata": "read"}
    })
}

pub async fn start(State(st): State<AppState>, user: AuthUser, Json(req): Json<ManifestReq>) -> ApiResult<Json<ManifestView>> {
    git::panel_origin(&req.origin)?;
    let name = match req.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => n.to_string(),
        None => format!("NanoPanel-{}", random_token(2)),
    };
    git::github_app_name(&name)?;
    let base = match req.org.as_deref().map(str::trim).filter(|o| !o.is_empty()) {
        Some(org) => {
            git::github_login(org)?;
            format!("{WEB}/organizations/{org}/settings/apps/new")
        }
        None => format!("{WEB}/settings/apps/new"),
    };
    let state = new_state(&st, "app").await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "settings.github_app_start", target: "", ip: &user.ip, ok: true, detail: &name }).await;
    Ok(Json(ManifestView { action_url: format!("{base}?state={state}"), manifest: manifest(&req.origin, &name).to_string() }))
}

// ---- step 2: GitHub sends the browser back with a code ----

fn go(to: &str) -> Response {
    (StatusCode::SEE_OTHER, [(header::LOCATION, to.to_string()), (header::CACHE_CONTROL, "no-store".to_string())]).into_response()
}

fn back_with_error(code: &str) -> Response {
    go(&format!("/settings?github_error={code}"))
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
}

#[derive(Deserialize)]
struct Converted {
    id: i64,
    slug: String,
    pem: String,
}

pub async fn callback(State(st): State<AppState>, Query(q): Query<CallbackQuery>) -> Response {
    match finish_create(&st, q).await {
        Ok(to) => go(&to),
        Err(code) => back_with_error(code),
    }
}

async fn finish_create(st: &AppState, q: CallbackQuery) -> Result<String, &'static str> {
    let log = |e: ApiError| {
        tracing::warn!("github app setup: {}", e.message);
        "exchange"
    };
    if !take_state(st, "app", q.state.as_deref()).await.map_err(log)? {
        return Err("state");
    }
    let code = q.code.unwrap_or_default();
    if code.is_empty() || code.len() > 64 || !code.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err("exchange");
    }
    let url = format!("{}/app-manifests/{code}/conversions", st.github_api);
    let r = api_call(st.http.post(&url).header("Content-Length", "0"), "the app").await.map_err(log)?;
    let app: Converted = r.json().await.map_err(|e| {
        tracing::warn!("github app setup: bad answer: {e}");
        "exchange"
    })?;
    let id = app.id.to_string();
    if git::github_numeric_id(&id).is_err() || git::github_slug(&app.slug).is_err() {
        return Err("exchange");
    }
    // the key must work before it is saved
    if let Err(e) = key_pair(&app.pem) {
        tracing::warn!("github app setup: {e}");
        return Err("exchange");
    }
    // a new app replaces any earlier connection
    forget(st).await.map_err(log)?;
    set(st, "github_app_id", &id).await.map_err(log)?;
    set(st, "github_app_slug", &app.slug).await.map_err(log)?;
    sqlx::query("INSERT INTO settings (key, value_enc) VALUES ('github_app_key', ?) ON CONFLICT(key) DO UPDATE SET value_enc = excluded.value_enc, value = NULL")
        .bind(st.secrets.seal(app.pem.as_bytes()))
        .execute(&st.db)
        .await
        .map_err(|e| log(e.into()))?;
    sqlx::query("DELETE FROM settings WHERE key = 'github_token'").execute(&st.db).await.map_err(|e| log(e.into()))?;
    audit::record(&st.db, Entry { actor: "github", action: "settings.github_app_created", target: "", ip: "", ok: true, detail: &app.slug }).await;
    let state = new_state(st, "install").await.map_err(log)?;
    Ok(format!("{WEB}/apps/{}/installations/new?state={state}", app.slug))
}

// ---- step 3: install (also used to change the repositories later) ----

#[derive(Serialize)]
pub struct InstallView {
    pub url: String,
}

pub async fn install_link(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<InstallView>> {
    let c = creds(&st).await?.ok_or_else(|| ApiError::bad_request("Create the GitHub App first."))?;
    let state = new_state(&st, "install").await?;
    Ok(Json(InstallView { url: format!("{WEB}/apps/{}/installations/new?state={state}", c.slug) }))
}

#[derive(Deserialize)]
pub struct InstalledQuery {
    installation_id: Option<String>,
    state: Option<String>,
}

pub async fn installed(State(st): State<AppState>, Query(q): Query<InstalledQuery>) -> Response {
    match finish_install(&st, q).await {
        Ok(()) => go("/settings?github=connected"),
        Err(code) => back_with_error(code),
    }
}

async fn finish_install(st: &AppState, q: InstalledQuery) -> Result<(), &'static str> {
    let log = |e: ApiError| {
        tracing::warn!("github install: {}", e.message);
        "install"
    };
    let c = creds(st).await.map_err(log)?.ok_or("install")?;
    let id = q.installation_id.unwrap_or_default();
    git::github_numeric_id(&id).map_err(|_| "install")?;
    // GitHub also sends the browser here after the admin changes the
    // repositories (no state then): that is fine for the installation we know
    let known = c.installation.as_deref() == Some(id.as_str());
    let fresh = take_state(st, "install", q.state.as_deref()).await.map_err(log)?;
    if !fresh && !known {
        return Err("state");
    }
    // ask GitHub, signed with the app key: only this app's installations answer
    let jwt = app_jwt(&c.id, &c.pem, db::now()).map_err(|e| {
        tracing::warn!("github install: {e}");
        "install"
    })?;
    let r = api_call(st.http.get(format!("{}/app/installations/{id}", st.github_api)).bearer_auth(jwt), "the installation").await.map_err(log)?;
    #[derive(Deserialize)]
    struct Account {
        login: String,
    }
    #[derive(Deserialize)]
    struct Inst {
        account: Option<Account>,
    }
    let inst: Inst = r.json().await.map_err(|_| "install")?;
    let login = inst.account.map(|a| a.login).unwrap_or_default();
    git::github_login(&login).map_err(|_| "install")?;
    set(st, "github_installation_id", &id).await.map_err(log)?;
    set(st, "github_login", &login).await.map_err(log)?;
    audit::record(&st.db, Entry { actor: "github", action: "settings.github_connected", target: "", ip: "", ok: true, detail: &login }).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A throwaway key made with the openssl tool, as PKCS#1 and PKCS#8.
    fn test_keys() -> (String, String) {
        let dir = tempfile::tempdir().unwrap();
        let k1 = dir.path().join("k1.pem");
        let k8 = dir.path().join("k8.pem");
        let run = |args: &[&str]| assert!(std::process::Command::new("openssl").args(args).output().unwrap().status.success(), "{args:?}");
        run(&["genrsa", "-traditional", "-out", k1.to_str().unwrap(), "2048"]);
        run(&["pkcs8", "-topk8", "-nocrypt", "-in", k1.to_str().unwrap(), "-out", k8.to_str().unwrap()]);
        (std::fs::read_to_string(k1).unwrap(), std::fs::read_to_string(k8).unwrap())
    }

    #[test]
    fn jwt_has_the_claims_github_wants() {
        let (p1, p8) = test_keys();
        assert!(p1.contains("BEGIN RSA PRIVATE KEY") && p8.contains("BEGIN PRIVATE KEY"));
        for pem in [&p1, &p8] {
            let jwt = app_jwt("12345", pem, 1_000_000).unwrap();
            let parts: Vec<&str> = jwt.split('.').collect();
            assert_eq!(parts.len(), 3);
            let claims: serde_json::Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
            assert_eq!(claims["iss"], "12345");
            assert_eq!(claims["iat"], 1_000_000 - 60);
            assert_eq!(claims["exp"], 1_000_000 + 540);
            assert_eq!(URL_SAFE_NO_PAD.decode(parts[2]).unwrap().len(), 256);
        }
        assert!(app_jwt("1", "not a key", 0).is_err());
        assert!(app_jwt("1", "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----", 0).is_err());
    }

    #[test]
    fn manifest_is_read_only_without_webhook() {
        let m = manifest("https://203.0.113.5:8443", "NanoPanel-ab12");
        assert_eq!(m["default_permissions"], serde_json::json!({"contents": "read", "metadata": "read"}));
        assert_eq!(m["redirect_url"], "https://203.0.113.5:8443/api/github/app/callback");
        assert_eq!(m["setup_url"], "https://203.0.113.5:8443/api/github/app/installed");
        assert_eq!(m["public"], false);
        assert!(m.get("hook_attributes").is_none() && m.get("default_events").is_none());
    }

    #[test]
    fn installation_tokens_accept_legacy_and_stateless_shapes() {
        // Legacy opaque 40-char ghs_ token.
        assert!(installation_token_ok("ghs_ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghij"));
        // Stateless 2026 format: ghs_APPID_JWT (~520 chars, dots and hyphens).
        let jwt = "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJpbnN0YWxsYXRpb25faWQiOjc3NywiZXhwIjoxODkzNDU2MDAwfQ.signature-padding_abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
        let modern = format!("ghs_4242_{jwt}{jwt}");
        assert!(modern.len() > 255 && modern.contains('.'), "fixture must exercise the new length/charset");
        assert!(installation_token_ok(&modern));
        assert!(!installation_token_ok(""));
        assert!(!installation_token_ok("ghs_short"));
        assert!(!installation_token_ok("ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghij"));
        assert!(!installation_token_ok(&format!("ghs_{}", "a".repeat(2100))));
        assert!(!installation_token_ok("ghs_ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefg!"));
    }
}
