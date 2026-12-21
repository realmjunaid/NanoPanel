//! Let's Encrypt certificates per site, ACME settings, expiry alerts.

use axum::extract::{Path, State};
use axum::Json;
use nanopanel_core::protocol::{AgentCommand, AgentResponse, CertInfo, CertMethod};
use serde::{Deserialize, Serialize};

use crate::agent_client::call_api;
use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::db::now;
use crate::error::{ApiError, ApiResult};
use crate::netinfo;
use crate::routes::sites::{load_pub, server_ips, spec_pub, SiteView};
use crate::state::AppState;
use crate::telegram;

const ALERT_DAYS: i64 = 14;

async fn setting(st: &AppState, key: &str) -> Option<String> {
    let r: Option<(Option<String>,)> = sqlx::query_as("SELECT value FROM settings WHERE key = ?").bind(key).fetch_optional(&st.db).await.ok()?;
    r?.0
}

async fn secret(st: &AppState, key: &str) -> Option<String> {
    let r: Option<(Option<Vec<u8>>,)> = sqlx::query_as("SELECT value_enc FROM settings WHERE key = ?").bind(key).fetch_optional(&st.db).await.ok()?;
    String::from_utf8(st.secrets.open(&r?.0?).ok()?).ok()
}

#[derive(Serialize)]
pub struct SslView {
    pub ssl: bool,
    pub cert: CertInfo,
    /// Hosts of the site that the certificate does not cover.
    pub missing: Vec<String>,
    pub cloudflare_available: bool,
}

async fn cert_info(st: &AppState, name: &str) -> ApiResult<CertInfo> {
    match call_api(&st.cfg.agent_socket, &AgentCommand::CertStatus { name: name.to_string() }).await? {
        AgentResponse::Cert { cert } => Ok(cert),
        _ => Err(ApiError::internal("unexpected agent answer")),
    }
}

pub async fn status(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>) -> ApiResult<Json<SslView>> {
    let (id, v) = load_pub(&st, &name).await?;
    let cert = cert_info(&st, &name).await?;
    sqlx::query("UPDATE sites SET cert_expires_at = ? WHERE id = ?").bind(cert.not_after).bind(id).execute(&st.db).await?;
    let missing = if cert.exists {
        spec_pub(&v).all_hosts().into_iter().filter(|h| !cert.names.contains(h)).collect()
    } else {
        vec![]
    };
    Ok(Json(SslView { ssl: v.ssl, cert, missing, cloudflare_available: secret(&st, "cloudflare_token").await.is_some() }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IssueReq {
    pub method: CertMethod,
    /// Skip the DNS check (for example behind the Cloudflare proxy with DNS-01).
    #[serde(default)]
    pub skip_dns_check: bool,
}

/// DNS check of every host of a site, for an HTTP-checked certificate.
/// The spec of a site or of a container project.
async fn any_spec(st: &AppState, name: &str) -> ApiResult<nanopanel_core::site::SiteSpec> {
    match load_pub(st, name).await {
        Ok((_, v)) => Ok(spec_pub(&v)),
        Err(e) => crate::routes::containers::spec_of_name(st, name).await.map_err(|_| e),
    }
}

async fn dns_results(st: &AppState, name: &str) -> ApiResult<(String, Vec<netinfo::DnsResult>)> {
    let spec = any_spec(st, name).await?;
    let ips = server_ips(st).await;
    let out = crate::routes::sites::check_hosts(st, &spec.all_hosts(), &ips).await;
    Ok((spec.primary().to_string(), out))
}

pub(crate) async fn issue_pub(st: &AppState, name: &str, method: CertMethod, skip_hosts: Vec<String>) -> ApiResult<String> {
    issue(st, name, method, skip_hosts).await
}

/// Only one change to a container project's Nginx setup at a time. Without
/// it, a domain save that read "HTTPS off" just before a certificate was
/// issued would write the site back without its HTTPS block.
pub(crate) static PROJECT_APPLY_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn issue(st: &AppState, name: &str, method: CertMethod, skip_hosts: Vec<String>) -> ApiResult<String> {
    let _apply = PROJECT_APPLY_LOCK.lock().await;
    let email = setting(st, "acme_email").await;
    let cloudflare_token = if method == CertMethod::Cloudflare { secret(st, "cloudflare_token").await } else { None };
    if method == CertMethod::Cloudflare && cloudflare_token.is_none() {
        return Err(ApiError::bad_request("No Cloudflare API token saved.").hint("Add it in Settings, then try again."));
    }
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::IssueCert { name: name.to_string(), method, email, cloudflare_token, skip_hosts }).await?;
    let msg = match r {
        AgentResponse::Done { message } => message,
        _ => String::new(),
    };
    // The certificate is already on the server. Record that even if the expiry lookup fails.
    sqlx::query("UPDATE sites SET ssl = 1, cert_alerted_at = NULL WHERE name = ?").bind(name).execute(&st.db).await?;
    sqlx::query("UPDATE containers SET ssl = 1 WHERE name = ?").bind(name).execute(&st.db).await?;
    if let Ok(AgentResponse::Cert { cert }) = crate::agent_client::call(&st.cfg.agent_socket, &AgentCommand::CertStatus { name: name.to_string() }).await {
        sqlx::query("UPDATE sites SET cert_expires_at = ? WHERE name = ?").bind(cert.not_after).bind(name).execute(&st.db).await?;
        sqlx::query("UPDATE containers SET cert_expires_at = ? WHERE name = ?").bind(cert.not_after).bind(name).execute(&st.db).await?;
    }
    Ok(msg)
}

pub async fn issue_cert(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(req): Json<IssueReq>) -> ApiResult<Json<SiteView>> {
    let mut skip = Vec::new();
    if req.method == CertMethod::Http && !req.skip_dns_check {
        let (primary, results) = dns_results(&st, &name).await?;
        skip = netinfo::cert_hosts(&primary, &results).map_err(|bad| {
            ApiError::bad_request(format!("DNS does not point to this server yet: {}.", bad.join(", ")))
                .hint("Add an A record with this server's IPv4 address (Domains tab, View records), wait a few minutes, then try again.")
        })?;
    } else {
        load_pub(&st, &name).await?;
    }
    let r = issue(&st, &name, req.method, skip).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "ssl.issue", target: &name, ip: &user.ip, ok: r.is_ok(), detail: r.as_ref().err().map(|e| e.message.as_str()).unwrap_or("") }).await;
    r?;
    Ok(Json(load_pub(&st, &name).await?.1))
}

pub async fn disable(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>) -> ApiResult<Json<SiteView>> {
    let (id, v) = load_pub(&st, &name).await?;
    let mut spec = spec_pub(&v);
    spec.ssl = false;
    call_api(&st.cfg.agent_socket, &AgentCommand::ApplySite { spec }).await?;
    sqlx::query("UPDATE sites SET ssl = 0 WHERE id = ?").bind(id).execute(&st.db).await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "ssl.disable", target: &name, ip: &user.ip, ok: true, detail: "" }).await;
    Ok(Json(load_pub(&st, &name).await?.1))
}

/// After domains change on an HTTPS site, get a certificate that covers them.
pub fn refresh_cert_in_background(st: &AppState, name: &str, actor: &str) {
    let (st, name, actor) = (st.clone(), name.to_string(), actor.to_string());
    tokio::spawn(async move {
        // a temporary sslip.io domain is not in the owner's Cloudflare zone: it needs HTTP checks
        let has_temp = any_spec(&st, &name).await.map(|s| s.domains.iter().any(|d| crate::routes::sites::is_temp_domain(d))).unwrap_or(false);
        let method = if secret(&st, "cloudflare_token").await.is_some() && !has_temp { CertMethod::Cloudflare } else { CertMethod::Http };
        // Leave out hosts that have no DNS record yet, so one missing www does not fail the rest.
        let skip = match method {
            CertMethod::Http => match dns_results(&st, &name).await {
                Ok((primary, results)) => netinfo::cert_hosts(&primary, &results).unwrap_or_default(),
                Err(_) => vec![],
            },
            CertMethod::Cloudflare => vec![],
        };
        let r = issue(&st, &name, method, skip).await;
        audit::record(&st.db, Entry { actor: &actor, action: "ssl.expand", target: &name, ip: "", ok: r.is_ok(), detail: r.as_ref().err().map(|e| e.message.as_str()).unwrap_or("") }).await;
        if let Err(e) = r {
            telegram::alert(&st, format!("Could not update the certificate of {name}: {}", e.message));
        }
    });
}

/// A temporary sslip.io domain points at this server from the start, so
/// HTTPS can be turned on without a click. Hosts without DNS yet (a custom
/// domain added earlier) are left out; a failure only goes to the audit log
/// (the HTTPS button on the Domains tab still works).
pub fn auto_cert_for_temp_domain(st: &AppState, name: &str, actor: &str) {
    if st.cfg.temp_domain_ssl == Some(false) {
        return;
    }
    let (st, name, actor) = (st.clone(), name.to_string(), actor.to_string());
    tokio::spawn(async move {
        let skip = match dns_results(&st, &name).await {
            Ok((primary, results)) => match netinfo::cert_hosts(&primary, &results) {
                Ok(skip) => skip,
                Err(bad) => {
                    let detail = format!("skipped: DNS does not point here yet: {}", bad.join(", "));
                    audit::record(&st.db, Entry { actor: &actor, action: "ssl.auto", target: &name, ip: "", ok: false, detail: &detail }).await;
                    return;
                }
            },
            Err(_) => return,
        };
        let r = issue(&st, &name, CertMethod::Http, skip).await;
        audit::record(&st.db, Entry { actor: &actor, action: "ssl.auto", target: &name, ip: "", ok: r.is_ok(), detail: r.as_ref().err().map(|e| e.message.as_str()).unwrap_or("temporary domain") }).await;
    });
}

#[derive(Serialize)]
pub struct AcmeView {
    pub email: Option<String>,
    pub cloudflare_token_set: bool,
}

pub async fn get_acme(State(st): State<AppState>, _u: AuthUser) -> Json<AcmeView> {
    Json(AcmeView { email: setting(&st, "acme_email").await, cloudflare_token_set: secret(&st, "cloudflare_token").await.is_some() })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcmeReq {
    pub email: Option<String>,
    /// Omit to keep, empty string to remove.
    pub cloudflare_token: Option<String>,
}

pub async fn put_acme(State(st): State<AppState>, user: AuthUser, Json(req): Json<AcmeReq>) -> ApiResult<Json<AcmeView>> {
    match req.email.as_deref().map(str::trim).filter(|e| !e.is_empty()) {
        Some(e) => {
            nanopanel_core::validate::email(e)?;
            sqlx::query("INSERT INTO settings (key, value) VALUES ('acme_email', ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value")
                .bind(e)
                .execute(&st.db)
                .await?;
        }
        None => {
            sqlx::query("DELETE FROM settings WHERE key = 'acme_email'").execute(&st.db).await?;
        }
    }
    if let Some(t) = req.cloudflare_token.as_deref().map(str::trim) {
        if t.is_empty() {
            sqlx::query("DELETE FROM settings WHERE key = 'cloudflare_token'").execute(&st.db).await?;
        } else {
            nanopanel_core::validate::cloudflare_token(t)?;
            sqlx::query("INSERT INTO settings (key, value_enc) VALUES ('cloudflare_token', ?) ON CONFLICT(key) DO UPDATE SET value_enc = excluded.value_enc")
                .bind(st.secrets.seal(t.as_bytes()))
                .execute(&st.db)
                .await?;
        }
    }
    audit::record(&st.db, Entry { actor: &user.username, action: "settings.acme_updated", target: "", ip: &user.ip, ok: true, detail: "" }).await;
    Ok(get_acme(State(st), user).await)
}

/// Daily: refresh expiry dates and alert when a certificate expires within
/// 14 days or is missing (certbot.timer renews automatically before that).
pub async fn check_expiry(st: &AppState) {
    // sites and container projects (names are unique across both)
    let rows: Vec<(String, Option<i64>)> = match sqlx::query_as("SELECT name, cert_alerted_at FROM sites WHERE ssl = 1 UNION ALL SELECT name, cert_alerted_at FROM containers WHERE ssl = 1").fetch_all(&st.db).await {
        Ok(r) => r,
        Err(_) => return,
    };
    let t = now();
    for (name, alerted) in rows {
        let info = match crate::agent_client::call(&st.cfg.agent_socket, &AgentCommand::CertStatus { name: name.clone() }).await {
            Ok(AgentResponse::Cert { cert }) => cert,
            _ => continue,
        };
        let _ = sqlx::query("UPDATE sites SET cert_expires_at = ? WHERE name = ?").bind(info.not_after).bind(&name).execute(&st.db).await;
        let _ = sqlx::query("UPDATE containers SET cert_expires_at = ? WHERE name = ?").bind(info.not_after).bind(&name).execute(&st.db).await;
        let days_left = info.not_after.map(|n| (n - t) / 86400);
        let problem = match days_left {
            None => Some("has no certificate".to_string()),
            Some(d) if d < ALERT_DAYS => Some(format!("certificate expires in {d} days (auto-renew may be failing)")),
            _ => None,
        };
        if let Some(p) = problem {
            // at most one alert per site per day
            if alerted.map(|a| t - a > 86_000).unwrap_or(true) {
                telegram::alert(st, format!("SSL: {name} {p}."));
                let _ = sqlx::query("UPDATE sites SET cert_alerted_at = ? WHERE name = ?").bind(t).bind(&name).execute(&st.db).await;
                let _ = sqlx::query("UPDATE containers SET cert_alerted_at = ? WHERE name = ?").bind(t).bind(&name).execute(&st.db).await;
            }
        }
    }
}
