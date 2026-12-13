//! Security page: brute-force settings, web protection, SSH (port, password
//! login, keys), the WAF per site and security alerts. The root agent does
//! the work and keeps the settings; this side validates, audits and turns
//! agent events into Telegram alerts.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::Json;
use nanopanel_core::protocol::{AgentCommand, AgentResponse};
use nanopanel_core::security::{BruteForce, SecurityEvent, SecurityInfo, SshStatus, WafMode, WebShield};
use nanopanel_core::site;
use serde::{Deserialize, Serialize};

use crate::agent_client::{call, call_api};
use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::telegram;

fn unexpected() -> ApiError {
    ApiError::internal("unexpected agent answer")
}

async fn setting(st: &AppState, key: &str) -> Option<String> {
    sqlx::query_as::<_, (Option<String>,)>("SELECT value FROM settings WHERE key = ?").bind(key).fetch_optional(&st.db).await.ok().flatten().and_then(|r| r.0)
}

async fn put_setting(st: &AppState, key: &str, value: &str) -> ApiResult<()> {
    sqlx::query("INSERT INTO settings (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value").bind(key).bind(value).execute(&st.db).await?;
    Ok(())
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Alerts {
    /// Telegram message when someone logs in over SSH.
    pub ssh_login: bool,
    /// Telegram message when fail2ban bans IPs (one message per check).
    pub bans: bool,
}

pub async fn alerts(st: &AppState) -> Alerts {
    Alerts {
        ssh_login: setting(st, "alert_ssh_login").await.as_deref() != Some("0"),
        bans: setting(st, "alert_bans").await.as_deref() == Some("1"),
    }
}

#[derive(Serialize)]
pub struct SecurityView {
    #[serde(flatten)]
    pub info: SecurityInfo,
    pub alerts: Alerts,
    pub panel_port: u16,
    pub your_ip: String,
    /// This request came through Cloudflare's proxy.
    pub behind_cloudflare: bool,
    /// Sites with a domain, for the WAF list: (name, kind, mode).
    pub sites: Vec<WafSite>,
}

#[derive(Serialize)]
pub struct WafSite {
    pub name: String,
    pub kind: String,
    pub waf: WafMode,
}

async fn info(st: &AppState) -> ApiResult<SecurityInfo> {
    match call_api(&st.cfg.agent_socket, &AgentCommand::SecurityStatus).await? {
        AgentResponse::Security { info } => Ok(info),
        _ => Err(unexpected()),
    }
}

async fn view(st: &AppState, u: &AuthUser, headers: &HeaderMap) -> ApiResult<SecurityView> {
    let info = info(st).await?;
    let rows: Vec<(String, String)> = sqlx::query_as("SELECT s.name, s.kind FROM sites s WHERE EXISTS (SELECT 1 FROM domains d WHERE d.site_id = s.id) ORDER BY s.name").fetch_all(&st.db).await?;
    let sites = rows
        .into_iter()
        .map(|(name, kind)| {
            let waf = info.waf.sites.iter().find(|(n, _)| *n == name).map(|x| x.1).unwrap_or_default();
            WafSite { name, kind, waf }
        })
        .collect();
    Ok(SecurityView {
        info,
        alerts: alerts(st).await,
        panel_port: st.cfg.listen.port(),
        your_ip: u.ip.clone(),
        behind_cloudflare: headers.contains_key("cf-connecting-ip") || headers.contains_key("cf-ray"),
        sites,
    })
}

pub async fn get(State(st): State<AppState>, u: AuthUser, headers: HeaderMap) -> ApiResult<Json<SecurityView>> {
    Ok(Json(view(&st, &u, &headers).await?))
}

async fn audited<T>(st: &AppState, u: &AuthUser, action: &str, target: &str, detail: &str, r: ApiResult<T>) -> ApiResult<T> {
    let why = r.as_ref().err().map(|e| e.message.clone()).unwrap_or_default();
    let detail = if why.is_empty() { detail.to_string() } else { format!("{detail} {why}").trim().to_string() };
    audit::record(&st.db, Entry { actor: &u.username, action, target, ip: &u.ip, ok: r.is_ok(), detail: &detail }).await;
    r
}

/// Refuses a never-ban list change that is fine, but warns nobody; the
/// lock-out risk is the panel ban, so the page offers "Add my IP".
pub async fn put_brute_force(State(st): State<AppState>, u: AuthUser, headers: HeaderMap, Json(mut bf): Json<BruteForce>) -> ApiResult<Json<SecurityView>> {
    bf.ignore = bf.ignore.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    bf.validate()?;
    let detail = format!("ban {}m after {} tries in {}m", bf.ban_minutes, bf.max_retry, bf.find_minutes);
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::SetupFail2ban { panel_port: st.cfg.listen.port(), brute_force: Some(bf) }).await;
    audited(&st, &u, "security.brute_force", "", &detail, r).await?;
    Ok(Json(view(&st, &u, &headers).await?))
}

pub async fn put_web(State(st): State<AppState>, u: AuthUser, headers: HeaderMap, Json(w): Json<WebShield>) -> ApiResult<Json<SecurityView>> {
    w.validate()?;
    let detail = format!(
        "cloudflare_ip={} rate_limit={} ({}/s burst {}, {} logins/min) bad_bots={}",
        w.cloudflare_real_ip, w.rate_limit, w.requests_per_second, w.burst, w.logins_per_minute, w.block_bad_bots
    );
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::SetWebShield { web: w }).await;
    audited(&st, &u, "security.web", "", &detail, r).await?;
    Ok(Json(view(&st, &u, &headers).await?))
}

fn ssh(r: AgentResponse) -> ApiResult<SshStatus> {
    match r {
        AgentResponse::Ssh { info } => Ok(info),
        _ => Err(unexpected()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortReq {
    port: u16,
}

pub async fn ssh_port(State(st): State<AppState>, u: AuthUser, Json(req): Json<PortReq>) -> ApiResult<Json<SshStatus>> {
    nanopanel_core::security::ssh_port_ok(req.port, st.cfg.listen.port())?;
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::SshSetPort { port: req.port, panel_port: st.cfg.listen.port() }).await.and_then(ssh);
    let r = audited(&st, &u, "security.ssh_port", "", &format!("start {}", req.port), r).await?;
    telegram::alert(&st, format!("SSH now also listens on port {}. Confirm on the Security page within 10 minutes, or the old port comes back.", req.port));
    Ok(Json(r))
}

pub async fn ssh_confirm(State(st): State<AppState>, u: AuthUser) -> ApiResult<Json<SshStatus>> {
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::SshConfirmPort).await.and_then(ssh);
    let r = audited(&st, &u, "security.ssh_port", "", "confirm", r).await?;
    telegram::alert(&st, format!("SSH port changed to {}.", r.ports.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(", ")));
    Ok(Json(r))
}

pub async fn ssh_cancel(State(st): State<AppState>, u: AuthUser) -> ApiResult<Json<SshStatus>> {
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::SshCancelPort).await.and_then(ssh);
    Ok(Json(audited(&st, &u, "security.ssh_port", "", "cancel", r).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PasswordReq {
    enabled: bool,
}

pub async fn ssh_password(State(st): State<AppState>, u: AuthUser, Json(req): Json<PasswordReq>) -> ApiResult<Json<SshStatus>> {
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::SshSetPassword { enabled: req.enabled }).await.and_then(ssh);
    let r = audited(&st, &u, "security.ssh_password", "", if req.enabled { "on" } else { "off" }, r).await?;
    telegram::alert(&st, format!("SSH password login turned {}.", if req.enabled { "ON" } else { "off (keys only)" }));
    Ok(Json(r))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyReq {
    key: String,
}

pub async fn ssh_add_key(State(st): State<AppState>, u: AuthUser, Json(req): Json<KeyReq>) -> ApiResult<Json<SshStatus>> {
    let (kind, _, comment) = nanopanel_core::security::parse_public_key(&req.key)?;
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::SshAddKey { key: req.key.trim().to_string() }).await.and_then(ssh);
    let r = audited(&st, &u, "security.ssh_key_add", &comment, &kind, r).await?;
    telegram::alert(&st, format!("An SSH key was added for root ({kind} {comment})."));
    Ok(Json(r))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FingerprintReq {
    fingerprint: String,
}

pub async fn ssh_remove_key(State(st): State<AppState>, u: AuthUser, Json(req): Json<FingerprintReq>) -> ApiResult<Json<SshStatus>> {
    let fp = req.fingerprint.trim();
    if fp.len() > 80 || !fp.starts_with("SHA256:") || !fp[7..].chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/') {
        return Err(ApiError::bad_request("Not a key fingerprint."));
    }
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::SshRemoveKey { fingerprint: fp.to_string() }).await.and_then(ssh);
    Ok(Json(audited(&st, &u, "security.ssh_key_remove", "", fp, r).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WafReq {
    mode: WafMode,
}

pub async fn put_waf(State(st): State<AppState>, u: AuthUser, headers: HeaderMap, Path(name): Path<String>, Json(req): Json<WafReq>) -> ApiResult<Json<SecurityView>> {
    site::site_name(&name).map_err(|_| ApiError::not_found())?;
    let row: Option<(String,)> = sqlx::query_as("SELECT name FROM sites WHERE name = ?").bind(&name).fetch_optional(&st.db).await?;
    row.ok_or_else(ApiError::not_found)?;
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::SetWaf { name: name.clone(), mode: req.mode }).await;
    audited(&st, &u, "security.waf", &name, req.mode.as_str(), r).await?;
    Ok(Json(view(&st, &u, &headers).await?))
}

pub async fn put_alerts(State(st): State<AppState>, u: AuthUser, headers: HeaderMap, Json(a): Json<Alerts>) -> ApiResult<Json<SecurityView>> {
    put_setting(&st, "alert_ssh_login", if a.ssh_login { "1" } else { "0" }).await?;
    put_setting(&st, "alert_bans", if a.bans { "1" } else { "0" }).await?;
    audited(&st, &u, "security.alerts", "", &format!("ssh_login={} bans={}", a.ssh_login, a.bans), Ok(())).await?;
    Ok(Json(view(&st, &u, &headers).await?))
}

/// Telegram text for one round of events, honouring the alert switches.
pub fn alert_texts(events: &[SecurityEvent], a: Alerts) -> Vec<String> {
    let mut out = vec![];
    let mut bans: Vec<String> = vec![];
    for e in events {
        match e {
            SecurityEvent::SshLogin { user, ip, method, .. } if a.ssh_login => out.push(format!("SSH login: {user} from {ip} ({method}).")),
            SecurityEvent::Ban { jail, ip, .. } if a.bans => bans.push(format!("{ip} ({jail})")),
            SecurityEvent::Notice { text, .. } => out.push(text.clone()),
            _ => {}
        }
    }
    if !bans.is_empty() {
        let n = bans.len();
        bans.truncate(10);
        let more = if n > 10 { format!(" and {} more", n - 10) } else { String::new() };
        out.push(format!("Banned {n} IP{}: {}{more}.", if n == 1 { "" } else { "s" }, bans.join(", ")));
    }
    out
}

/// From the monitoring tick: new bans and SSH logins -> Telegram.
pub async fn tick(st: &AppState) {
    let Ok(AgentResponse::SecurityEvents { events }) = call(&st.cfg.agent_socket, &AgentCommand::SecurityEvents).await else { return };
    if events.is_empty() {
        return;
    }
    for text in alert_texts(&events, alerts(st).await) {
        telegram::alert(st, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alerts_follow_switches_and_group_bans() {
        let ev: Vec<SecurityEvent> = (0..12)
            .map(|i| SecurityEvent::Ban { jail: "sshd".into(), ip: format!("203.0.113.{i}"), ts: 1 })
            .chain([
                SecurityEvent::SshLogin { user: "root".into(), ip: "198.51.100.1".into(), method: "publickey".into(), ts: 1 },
                SecurityEvent::Notice { text: "SSH is back on port 22.".into(), ts: 1 },
            ])
            .collect();
        let t = alert_texts(&ev, Alerts { ssh_login: true, bans: true });
        assert_eq!(t.len(), 3);
        assert!(t[0].contains("root from 198.51.100.1"));
        assert!(t[2].starts_with("Banned 12 IPs") && t[2].ends_with("and 2 more."));
        let t = alert_texts(&ev, Alerts { ssh_login: false, bans: false });
        assert_eq!(t, vec!["SSH is back on port 22.".to_string()]);
    }
}
