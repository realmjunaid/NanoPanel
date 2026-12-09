//! Panel self-update: where releases come from, checking for a new one,
//! downloading it (SHA-256 checked here and again by the agent), a panel
//! backup first, then the agent swaps the binaries and restarts.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;

use axum::extract::State;
use axum::Json;
use nanopanel_core::protocol::{AgentCommand, AgentResponse};
use nanopanel_core::site::BackupReason;
use nanopanel_core::update::{self as up, Manifest, UpdateState};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::agent_client::{call, call_api};
use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::routes::apps::UploadGuard;
use crate::state::AppState;
use crate::telegram;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Check {
    pub checked_at: i64,
    pub manifest: Option<Manifest>,
    pub error: Option<String>,
    /// Telegram was told about this version already.
    #[serde(default)]
    pub alerted: Option<String>,
}

async fn setting(st: &AppState, key: &str) -> Option<String> {
    let row: Option<(Option<String>,)> = sqlx::query_as("SELECT value FROM settings WHERE key = ?").bind(key).fetch_optional(&st.db).await.ok()?;
    row?.0
}

async fn put_setting(st: &AppState, key: &str, value: Option<&str>) -> ApiResult<()> {
    match value {
        Some(v) => sqlx::query("INSERT INTO settings (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value").bind(key).bind(v).execute(&st.db).await?,
        None => sqlx::query("DELETE FROM settings WHERE key = ?").bind(key).execute(&st.db).await?,
    };
    Ok(())
}

/// Official releases, built by .github/workflows/release.yml.
pub const DEFAULT_UPDATE_URL: &str = "https://github.com/realmjunaid/NanoPanel/releases/latest/download/latest.json";

/// The release address: the one set in Settings, or the official GitHub
/// releases when none is set.
async fn source(st: &AppState) -> Option<String> {
    setting(st, "update_url").await.filter(|u| up::check_url(u).is_ok()).or_else(|| Some(DEFAULT_UPDATE_URL.to_string()))
}

async fn last_check(st: &AppState) -> Option<Check> {
    serde_json::from_str(&setting(st, "update_check").await?).ok()
}

#[derive(Serialize)]
pub struct UpdateView {
    pub current: &'static str,
    pub source: Option<String>,
    pub check: Option<Check>,
    /// The checked manifest is newer than what runs.
    pub available: Option<Manifest>,
    pub agent: Option<UpdateState>,
}

async fn view(st: &AppState) -> UpdateView {
    let check = last_check(st).await;
    let available = check.as_ref().and_then(|c| c.manifest.clone()).filter(|m| up::is_newer(&m.version, VERSION));
    let agent = match call(&st.cfg.agent_socket, &AgentCommand::UpdateStatus).await {
        Ok(AgentResponse::Update { info }) => Some(info),
        _ => None,
    };
    UpdateView { current: VERSION, source: source(st).await, check, available, agent }
}

pub async fn get(State(st): State<AppState>, _u: AuthUser) -> Json<UpdateView> {
    Json(view(&st).await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceReq {
    pub url: String,
}

pub async fn put_source(State(st): State<AppState>, user: AuthUser, Json(req): Json<SourceReq>) -> ApiResult<Json<UpdateView>> {
    let url = req.url.trim();
    if url.is_empty() {
        put_setting(&st, "update_url", None).await?;
    } else {
        up::check_url(url)?;
        put_setting(&st, "update_url", Some(url)).await?;
    }
    put_setting(&st, "update_check", None).await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "update.source", target: "", ip: &user.ip, ok: true, detail: url }).await;
    Ok(Json(view(&st).await))
}

fn client(timeout_secs: u64) -> ApiResult<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(timeout_secs))
        .redirect(reqwest::redirect::Policy::limited(5))
        .user_agent(concat!("NanoPanel/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(ApiError::internal)
}

async fn fetch_manifest(url: &str) -> Result<Manifest, String> {
    let r = client(30).map_err(|e| e.message)?.get(url).send().await.map_err(|e| format!("could not reach {url}: {e}"))?;
    if !r.status().is_success() {
        return Err(format!("{url} answered {}", r.status()));
    }
    if r.content_length().unwrap_or(0) > 64 * 1024 {
        return Err("the manifest is too large".into());
    }
    let body = r.bytes().await.map_err(|e| format!("reading the manifest: {e}"))?;
    if body.len() > 64 * 1024 {
        return Err("the manifest is too large".into());
    }
    let m: Manifest = serde_json::from_slice(&body).map_err(|e| format!("the manifest is not valid: {e}"))?;
    m.validate().map_err(|e| e.to_string())?;
    m.archive_url(url).map_err(|e| e.to_string())?;
    Ok(m)
}

/// Fetch the manifest and remember the result.
pub async fn check_now(st: &AppState) -> Option<Check> {
    let url = source(st).await?;
    let old = last_check(st).await.unwrap_or_default();
    let c = match fetch_manifest(&url).await {
        Ok(m) => Check { checked_at: now(), manifest: Some(m), error: None, alerted: old.alerted },
        Err(e) => Check { checked_at: now(), manifest: None, error: Some(e), alerted: old.alerted },
    };
    let _ = put_setting(st, "update_check", Some(&serde_json::to_string(&c).unwrap_or_default())).await;
    Some(c)
}

pub async fn check(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<UpdateView>> {
    if source(&st).await.is_none() {
        return Err(ApiError::bad_request("Set where updates come from first."));
    }
    check_now(&st).await;
    Ok(Json(view(&st).await))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PasswordReq {
    pub password: String,
}

async fn check_password(st: &AppState, user: &AuthUser, pw: &str, action: &str) -> ApiResult<()> {
    let (hash,): (String,) = sqlx::query_as("SELECT password_hash FROM users WHERE id = ?").bind(user.user_id).fetch_one(&st.db).await?;
    if !crate::auth::verify_password(pw, &hash) {
        audit::record(&st.db, Entry { actor: &user.username, action, target: "", ip: &user.ip, ok: false, detail: "wrong password" }).await;
        return Err(ApiError::forbidden("Wrong password."));
    }
    Ok(())
}

/// Download to `<uploads>/<id>.update`, returning the id and the SHA-256.
async fn download(st: &AppState, url: &str) -> Result<(String, String, UploadGuard), String> {
    let dir = st.cfg.uploads();
    tokio::fs::create_dir_all(&dir).await.map_err(|e| e.to_string())?;
    let id = crate::crypto::random_token(32);
    let path = dir.join(format!("{id}.update"));
    let guard = UploadGuard(Some(path.clone()));
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path).map_err(|e| format!("save download: {e}"))?;
    let mut r = client(1800).map_err(|e| e.message)?.get(url).send().await.map_err(|e| format!("download failed: {e}"))?;
    if !r.status().is_success() {
        return Err(format!("download failed: {} answered {}", url, r.status()));
    }
    let mut h = Sha256::new();
    let mut total: u64 = 0;
    while let Some(chunk) = r.chunk().await.map_err(|e| format!("download failed: {e}"))? {
        total += chunk.len() as u64;
        if total > up::MAX_BYTES {
            return Err("the release is too large".into());
        }
        h.update(&chunk);
        f.write_all(&chunk).map_err(|e| format!("save download: {e}"))?;
    }
    f.sync_all().map_err(|e| format!("save download: {e}"))?;
    Ok((id, hex::encode(h.finalize()), guard))
}

pub async fn apply(State(st): State<AppState>, user: AuthUser, Json(req): Json<PasswordReq>) -> ApiResult<Json<serde_json::Value>> {
    check_password(&st, &user, &req.password, "update.apply").await?;
    let url = source(&st).await.ok_or_else(|| ApiError::bad_request("Set where updates come from first."))?;
    // always the newest manifest, never a stale one
    let c = check_now(&st).await.ok_or_else(|| ApiError::bad_request("Set where updates come from first."))?;
    let m = match (c.manifest, c.error) {
        (Some(m), _) => m,
        (None, e) => return Err(ApiError::bad_request(e.unwrap_or_else(|| "no release found".into()))),
    };
    if !up::is_newer(&m.version, VERSION) {
        return Err(ApiError::bad_request(format!("{VERSION} is already the newest version.")));
    }
    let archive = m.archive_url(&url)?;
    let fail = |e: String| {
        let st = st.clone();
        let (u, ip) = (user.username.clone(), user.ip.clone());
        let v = m.version.clone();
        async move {
            audit::record(&st.db, Entry { actor: &u, action: "update.apply", target: &v, ip: &ip, ok: false, detail: &e }).await;
            ApiError::bad_request(e)
        }
    };
    let (id, sum, _guard) = match download(&st, &archive).await {
        Ok(x) => x,
        Err(e) => return Err(fail(e).await),
    };
    if sum != m.sha256 {
        return Err(fail("checksum mismatch: the download does not match the release. Nothing was installed.".into()).await);
    }
    if let Err(e) = crate::routes::backups::panel_backup_now(&st, BackupReason::PreChange).await {
        return Err(fail(format!("the panel backup before the update failed, so nothing was installed: {e}")).await);
    }
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::ApplyUpdate { upload: id, sha256: sum, version: m.version.clone() }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "update.apply", target: &m.version, ip: &user.ip, ok: r.is_ok(), detail: &format!("from {VERSION}") }).await;
    let message = match r? {
        AgentResponse::Done { message } => message,
        _ => String::new(),
    };
    telegram::alert(&st, format!("NanoPanel is updating from {VERSION} to {} ({}).", m.version, user.username));
    Ok(Json(serde_json::json!({ "message": message, "version": m.version })))
}

pub async fn rollback(State(st): State<AppState>, user: AuthUser, Json(req): Json<PasswordReq>) -> ApiResult<Json<serde_json::Value>> {
    check_password(&st, &user, &req.password, "update.rollback").await?;
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::RollbackUpdate).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "update.rollback", target: "", ip: &user.ip, ok: r.is_ok(), detail: &format!("from {VERSION}") }).await;
    let message = match r? {
        AgentResponse::Done { message } => message,
        _ => String::new(),
    };
    telegram::alert(&st, format!("NanoPanel is going back from {VERSION}: {message}"));
    Ok(Json(serde_json::json!({ "message": message })))
}

/// After start: tell the agent this version runs, so it keeps the update.
pub async fn report_healthy(st: &AppState) {
    if let Ok(AgentResponse::Done { message }) = call(&st.cfg.agent_socket, &AgentCommand::UpdateHealthy { version: VERSION.into() }).await {
        if message.starts_with("Update to") {
            tracing::info!("{message}");
            telegram::alert(st, format!("NanoPanel {VERSION} is running. {message}"));
        }
    }
}

/// Daily: tell the admin once about a new version.
pub async fn daily_check(st: &AppState) {
    let Some(mut c) = check_now(st).await else { return };
    let Some(m) = c.manifest.clone().filter(|m| up::is_newer(&m.version, VERSION)) else { return };
    if c.alerted.as_deref() == Some(m.version.as_str()) {
        return;
    }
    telegram::alert(st, format!("NanoPanel {} is available (you run {VERSION}). Update from Settings.", m.version));
    c.alerted = Some(m.version);
    let _ = put_setting(st, "update_check", Some(&serde_json::to_string(&c).unwrap_or_default())).await;
}
