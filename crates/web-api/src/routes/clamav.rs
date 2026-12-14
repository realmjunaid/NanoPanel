//! ClamAV antivirus on the Services page: install, on/off, status, a
//! background scan of one project, and automatic scans (one interval for
//! every project, which a project may override in its Settings). Uninstall
//! goes through the shared `/server/components/uninstall` route. Every
//! action is audit-logged.

use axum::extract::{Path, State};
use axum::Json;
use nanopanel_core::clamav::ClamavStatus;
use nanopanel_core::protocol::{AgentCommand, AgentResponse};
use serde::{Deserialize, Serialize};

use crate::agent_client::call_api;
use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::telegram;

const SCAN_ACTION: &str = "server.clamav.scan";
/// Settings keys: every project's interval, and one project's own.
const AUTO_KEY: &str = "clamav_auto_hours";
fn site_key(site: &str) -> String {
    format!("clamav_site_hours:{site}")
}

/// Intervals offered in the UI (hours); 0 is off.
pub const HOURS: [u32; 6] = [0, 6, 12, 24, 72, 168];

fn check_hours(h: u32) -> ApiResult<()> {
    if HOURS.contains(&h) {
        Ok(())
    } else {
        Err(ApiError::bad_request("Choose one of the offered intervals."))
    }
}

/// One scan at a time: clamd uses all its threads for one folder anyway.
static SCAN_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// The project being scanned (or waiting for the scanner), for the UI.
static SCANNING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn scanning() -> Vec<String> {
    SCANNING.lock().map(|v| v.clone()).unwrap_or_default()
}

async fn get_hours(st: &AppState, key: &str) -> ApiResult<Option<u32>> {
    let row: Option<(Option<String>,)> = sqlx::query_as("SELECT value FROM settings WHERE key = ?").bind(key).fetch_optional(&st.db).await?;
    Ok(row.and_then(|r| r.0).and_then(|v| v.parse().ok()).filter(|h| HOURS.contains(h)))
}

async fn put_hours(st: &AppState, key: &str, h: Option<u32>) -> ApiResult<()> {
    match h {
        Some(h) => {
            sqlx::query("INSERT INTO settings (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value").bind(key).bind(h.to_string()).execute(&st.db).await?;
        }
        None => {
            sqlx::query("DELETE FROM settings WHERE key = ?").bind(key).execute(&st.db).await?;
        }
    }
    Ok(())
}

async fn last_scan(st: &AppState, site: Option<&str>) -> ApiResult<Option<LastScan>> {
    Ok(match site {
        None => sqlx::query_as("SELECT ts, target, ok, detail FROM audit_log WHERE action = ? ORDER BY id DESC LIMIT 1").bind(SCAN_ACTION).fetch_optional(&st.db).await?,
        Some(s) => sqlx::query_as("SELECT ts, target, ok, detail FROM audit_log WHERE action = ? AND target = ? ORDER BY id DESC LIMIT 1").bind(SCAN_ACTION).bind(s).fetch_optional(&st.db).await?,
    })
}

async fn status(st: &AppState) -> ApiResult<ClamavStatus> {
    match call_api(&st.cfg.agent_socket, &AgentCommand::ClamavStatus).await? {
        AgentResponse::Clamav { info } => Ok(info),
        _ => Err(ApiError::internal("unexpected agent answer")),
    }
}

#[derive(Serialize, sqlx::FromRow)]
pub struct LastScan {
    pub ts: i64,
    pub target: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Serialize)]
pub struct ClamavView {
    #[serde(flatten)]
    pub status: ClamavStatus,
    /// Newest finished scan, from the audit log.
    pub last_scan: Option<LastScan>,
    /// Automatic scan interval for every project (hours, 0 = off).
    pub auto_hours: u32,
    /// Projects being scanned or waiting for the scanner.
    pub scanning: Vec<String>,
}

pub async fn get(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<ClamavView>> {
    let status = status(&st).await?;
    Ok(Json(ClamavView { status, last_scan: last_scan(&st, None).await?, auto_hours: get_hours(&st, AUTO_KEY).await?.unwrap_or(0), scanning: scanning() }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutoReq {
    pub hours: u32,
}

pub async fn put_auto(State(st): State<AppState>, user: AuthUser, Json(req): Json<AutoReq>) -> ApiResult<Json<ClamavView>> {
    check_hours(req.hours)?;
    put_hours(&st, AUTO_KEY, Some(req.hours)).await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "server.clamav", target: "auto", ip: &user.ip, ok: true, detail: &format!("every {} h", req.hours) }).await;
    get(State(st), user).await
}

async fn site_exists(st: &AppState, site: &str) -> ApiResult<()> {
    nanopanel_core::site::site_name(site).map_err(|_| ApiError::not_found())?;
    let known: Option<(String,)> = sqlx::query_as("SELECT name FROM sites WHERE name = ?").bind(site).fetch_optional(&st.db).await?;
    known.map(|_| ()).ok_or_else(ApiError::not_found)
}

#[derive(Serialize)]
pub struct SiteView {
    pub installed: bool,
    pub running: bool,
    /// This project's own interval; None follows the server setting.
    pub auto_hours: Option<u32>,
    pub server_hours: u32,
    pub last_scan: Option<LastScan>,
    pub scanning: bool,
}

pub async fn get_site(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>) -> ApiResult<Json<SiteView>> {
    site_exists(&st, &name).await?;
    let s = status(&st).await?;
    Ok(Json(SiteView {
        installed: s.installed,
        running: s.running,
        auto_hours: get_hours(&st, &site_key(&name)).await?,
        server_hours: get_hours(&st, AUTO_KEY).await?.unwrap_or(0),
        last_scan: last_scan(&st, Some(&name)).await?,
        scanning: scanning().contains(&name),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SiteAutoReq {
    /// None: follow the server setting.
    pub hours: Option<u32>,
}

pub async fn put_site(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(req): Json<SiteAutoReq>) -> ApiResult<Json<SiteView>> {
    site_exists(&st, &name).await?;
    if let Some(h) = req.hours {
        check_hours(h)?;
    }
    put_hours(&st, &site_key(&name), req.hours).await?;
    let detail = req.hours.map(|h| format!("every {h} h")).unwrap_or_else(|| "server setting".into());
    audit::record(&st.db, Entry { actor: &user.username, action: "site.clamav", target: &name, ip: &user.ip, ok: true, detail: &detail }).await;
    get_site(State(st), user, Path(name)).await
}

fn message(r: AgentResponse, fallback: &str) -> String {
    match r {
        AgentResponse::Done { message } => message,
        _ => fallback.to_string(),
    }
}

pub async fn setup(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<serde_json::Value>> {
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::SetupClamav).await;
    let detail = r.as_ref().err().map(|e| e.message.clone()).unwrap_or_default();
    audit::record(&st.db, Entry { actor: &user.username, action: "server.clamav", target: "install", ip: &user.ip, ok: r.is_ok(), detail: &detail }).await;
    let m = message(r?, "ClamAV is installed.");
    telegram::alert(&st, "Installed ClamAV on the server.".into());
    Ok(Json(serde_json::json!({ "ok": true, "message": m })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PowerReq {
    pub on: bool,
}

pub async fn power(State(st): State<AppState>, user: AuthUser, Json(req): Json<PowerReq>) -> ApiResult<Json<serde_json::Value>> {
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::ClamavPower { on: req.on }).await;
    let detail = r.as_ref().err().map(|e| e.message.clone()).unwrap_or_default();
    let target = if req.on { "on" } else { "off" };
    audit::record(&st.db, Entry { actor: &user.username, action: "server.clamav", target, ip: &user.ip, ok: r.is_ok(), detail: &detail }).await;
    Ok(Json(serde_json::json!({ "ok": true, "message": message(r?, "Done.") })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScanReq {
    pub site: String,
}

/// Starts the scan and answers at once; the result goes to the audit log
/// (and Telegram when something is found).
pub async fn scan(State(st): State<AppState>, user: AuthUser, Json(req): Json<ScanReq>) -> ApiResult<Json<serde_json::Value>> {
    nanopanel_core::site::site_name(&req.site).map_err(|e| ApiError::bad_request(e.to_string()))?;
    site_exists(&st, &req.site).await?;
    if scanning().contains(&req.site) {
        return Err(ApiError::bad_request(format!("{} is already being scanned.", req.site)));
    }
    let s = status(&st).await?;
    if !s.running {
        return Err(ApiError::bad_request("Turn ClamAV on first: scans use the running scanner."));
    }
    let site = req.site;
    SCANNING.lock().map(|mut v| v.push(site.clone())).ok();
    tokio::spawn(async move { run_scan(&st, &user.username, &user.ip, &site).await });
    Ok(Json(serde_json::json!({ "ok": true, "message": "Scan started. The result shows on this card and in the audit log when it is done." })))
}

/// Scan one project (waits for any other scan) and write the audit row.
/// The caller has put `site` into SCANNING; it is taken out here.
async fn run_scan(st: &AppState, actor: &str, ip: &str, site: &str) {
    let _g = SCAN_LOCK.lock().await;
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::ClamavScan { site: site.to_string() }).await;
    let (ok, detail) = match &r {
        Ok(AgentResponse::ClamavScan { result }) if result.infected.is_empty() => (true, format!("clean ({} read errors)", result.errors)),
        Ok(AgentResponse::ClamavScan { result }) => {
            let list = result.infected.iter().take(10).cloned().collect::<Vec<_>>().join("; ");
            telegram::alert(st, format!("ClamAV found {} infected file(s) in {site}: {list}", result.infected.len()));
            (false, format!("{} infected: {list}", result.infected.len()))
        }
        Ok(_) => (false, "unexpected agent answer".to_string()),
        Err(e) => (false, e.message.clone()),
    };
    audit::record(&st.db, Entry { actor, action: SCAN_ACTION, target: site, ip, ok, detail: &detail }).await;
    if let Ok(mut v) = SCANNING.lock() {
        v.retain(|x| x != site);
    }
}

/// Every few minutes: scan the projects whose interval has passed since
/// their last scan (manual scans count). Nothing happens while ClamAV is off.
pub async fn auto_check(st: &AppState) {
    let server = get_hours(st, AUTO_KEY).await.ok().flatten().unwrap_or(0);
    let own: Vec<(String, Option<String>)> = sqlx::query_as("SELECT key, value FROM settings WHERE key LIKE 'clamav_site_hours:%'").fetch_all(&st.db).await.unwrap_or_default();
    if server == 0 && own.iter().all(|(_, v)| v.as_deref() == Some("0")) {
        return;
    }
    if !matches!(status(st).await, Ok(s) if s.running) {
        return;
    }
    let sites: Vec<(String,)> = sqlx::query_as("SELECT name FROM sites ORDER BY name").fetch_all(&st.db).await.unwrap_or_default();
    let now = crate::db::now();
    for (site,) in sites {
        let key = site_key(&site);
        let hours = own.iter().find(|(k, _)| *k == key).and_then(|(_, v)| v.as_deref()?.parse::<u32>().ok()).filter(|h| HOURS.contains(h)).unwrap_or(server);
        if hours == 0 || scanning().contains(&site) {
            continue;
        }
        let last = last_scan(st, Some(&site)).await.ok().flatten().map(|l| l.ts).unwrap_or(0);
        if now - last < hours as i64 * 3600 {
            continue;
        }
        SCANNING.lock().map(|mut v| v.push(site.clone())).ok();
        run_scan(st, "auto", "", &site).await;
    }
}
