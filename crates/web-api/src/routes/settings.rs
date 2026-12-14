use axum::extract::State;
use axum::Json;
use nanopanel_core::protocol::{AgentCommand, AgentResponse, CertInfo, CertMethod};
use serde::{Deserialize, Serialize};

use crate::agent_client::call_api;
use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::netinfo;
use crate::routes::sites::server_ips;
use crate::state::AppState;
use crate::telegram;

#[derive(Serialize)]
pub struct TelegramView {
    pub configured: bool,
    pub chat_id: Option<String>,
    pub token_set: bool,
}

pub async fn get_telegram(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<TelegramView>> {
    let token: Option<(Option<Vec<u8>>,)> = sqlx::query_as("SELECT value_enc FROM settings WHERE key='telegram_token'")
        .fetch_optional(&st.db)
        .await?;
    let chat: Option<(Option<String>,)> = sqlx::query_as("SELECT value FROM settings WHERE key='telegram_chat_id'")
        .fetch_optional(&st.db)
        .await?;
    let token_set = token.and_then(|t| t.0).is_some();
    let chat_id = chat.and_then(|c| c.0);
    Ok(Json(TelegramView { configured: token_set && chat_id.is_some(), chat_id, token_set }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TelegramReq {
    /// Omit to keep the stored token.
    pub bot_token: Option<String>,
    pub chat_id: String,
}

pub async fn put_telegram(State(st): State<AppState>, user: AuthUser, Json(req): Json<TelegramReq>) -> ApiResult<Json<TelegramView>> {
    let chat = req.chat_id.trim().to_string();
    nanopanel_core::validate::telegram_chat_id(&chat)?;
    if let Some(tok) = req.bot_token.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        nanopanel_core::validate::telegram_bot_token(tok)?;
        sqlx::query("INSERT INTO settings (key, value_enc) VALUES ('telegram_token', ?) ON CONFLICT(key) DO UPDATE SET value_enc = excluded.value_enc")
            .bind(st.secrets.seal(tok.as_bytes()))
            .execute(&st.db)
            .await?;
    }
    sqlx::query("INSERT INTO settings (key, value) VALUES ('telegram_chat_id', ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value")
        .bind(&chat)
        .execute(&st.db)
        .await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "settings.telegram_updated", target: "", ip: &user.ip, ok: true, detail: "" }).await;
    get_telegram(State(st), user).await
}

pub async fn delete_telegram(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<TelegramView>> {
    sqlx::query("DELETE FROM settings WHERE key IN ('telegram_token','telegram_chat_id')").execute(&st.db).await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "settings.telegram_removed", target: "", ip: &user.ip, ok: true, detail: "" }).await;
    get_telegram(State(st), user).await
}

pub async fn test_telegram(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<serde_json::Value>> {
    let cfg = telegram::load(&st).await.ok_or_else(|| {
        ApiError::bad_request("Telegram is not set up yet.").hint("Save a bot token and chat id first.")
    })?;
    let r = telegram::send(&st, &cfg, "Test message. Alerts are working.").await;
    audit::record(&st.db, Entry { actor: &user.username, action: "settings.telegram_test", target: "", ip: &user.ip, ok: r.is_ok(), detail: r.as_ref().err().map(String::as_str).unwrap_or("") }).await;
    r.map_err(ApiError::bad_request)?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn setting_value(st: &AppState, key: &str) -> Option<String> {
    let r: Option<(Option<String>,)> = sqlx::query_as("SELECT value FROM settings WHERE key = ?").bind(key).fetch_optional(&st.db).await.ok()?;
    r?.0
}

async fn secret_value(st: &AppState, key: &str) -> Option<String> {
    let r: Option<(Option<Vec<u8>>,)> = sqlx::query_as("SELECT value_enc FROM settings WHERE key = ?").bind(key).fetch_optional(&st.db).await.ok()?;
    String::from_utf8(st.secrets.open(&r?.0?).ok()?).ok()
}

/// Domain currently reserved for opening the panel (if any).
pub async fn panel_domain(st: &AppState) -> Option<String> {
    setting_value(st, "panel_domain").await
}

#[derive(Serialize)]
pub struct PanelDomainView {
    pub domain: Option<String>,
    pub ssl: bool,
    pub panel_port: u16,
    pub url: Option<String>,
    pub dns: Option<netinfo::DnsResult>,
    pub cert: CertInfo,
    pub cloudflare_available: bool,
    pub server_ips: Vec<std::net::IpAddr>,
}

async fn panel_domain_view(st: &AppState) -> ApiResult<PanelDomainView> {
    let domain = panel_domain(st).await;
    let ssl = setting_value(st, "panel_domain_ssl").await.as_deref() == Some("1");
    let panel_port = st.cfg.listen.port();
    let ips = server_ips(st).await;
    let dns = match &domain {
        Some(d) => crate::routes::sites::check_hosts(st, &[d.clone()], &ips).await.pop(),
        None => None,
    };
    let cert = match call_api(&st.cfg.agent_socket, &AgentCommand::PanelCertStatus).await {
        Ok(AgentResponse::Cert { cert }) => cert,
        _ => CertInfo { exists: false, not_after: None, names: vec![] },
    };
    let url = domain.as_ref().filter(|_| ssl).map(|d| format!("https://{d}"));
    Ok(PanelDomainView {
        domain,
        ssl,
        panel_port,
        url,
        dns,
        cert,
        cloudflare_available: secret_value(st, "cloudflare_token").await.is_some(),
        server_ips: ips,
    })
}

pub async fn get_panel_domain(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<PanelDomainView>> {
    Ok(Json(panel_domain_view(&st).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PanelDomainReq {
    pub domain: String,
}

pub async fn put_panel_domain(State(st): State<AppState>, user: AuthUser, Json(req): Json<PanelDomainReq>) -> ApiResult<Json<PanelDomainView>> {
    let domain = req.domain.trim().to_ascii_lowercase();
    nanopanel_core::validate::domain(&domain)?;
    let taken: Option<(String,)> = sqlx::query_as("SELECT s.name FROM domains d JOIN sites s ON s.id = d.site_id WHERE d.domain = ?")
        .bind(&domain)
        .fetch_optional(&st.db)
        .await?;
    if let Some((name,)) = taken {
        return Err(ApiError::bad_request(format!("{domain} is already used by project {name}.")));
    }
    // www of a site primary also counts via domains table / all_hosts check on create;
    // block exact match against current panel domain only when changing.
    let panel_port = st.cfg.listen.port();
    let same = setting_value(&st, "panel_domain").await.as_deref() == Some(domain.as_str());
    let keep_ssl = same && setting_value(&st, "panel_domain_ssl").await.as_deref() == Some("1");
    call_api(
        &st.cfg.agent_socket,
        &AgentCommand::ApplyPanelDomain {
            domain: Some(domain.clone()),
            panel_port,
            ssl: keep_ssl,
        },
    )
    .await?;
    sqlx::query("INSERT INTO settings (key, value) VALUES ('panel_domain', ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value")
        .bind(&domain)
        .execute(&st.db)
        .await?;
    sqlx::query("INSERT INTO settings (key, value) VALUES ('panel_domain_ssl', ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value")
        .bind(if keep_ssl { "1" } else { "0" })
        .execute(&st.db)
        .await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "settings.panel_domain", target: &domain, ip: &user.ip, ok: true, detail: "" }).await;
    Ok(Json(panel_domain_view(&st).await?))
}

pub async fn delete_panel_domain(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<PanelDomainView>> {
    call_api(
        &st.cfg.agent_socket,
        &AgentCommand::ApplyPanelDomain {
            domain: None,
            panel_port: st.cfg.listen.port(),
            ssl: false,
        },
    )
    .await?;
    sqlx::query("DELETE FROM settings WHERE key IN ('panel_domain','panel_domain_ssl')").execute(&st.db).await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "settings.panel_domain_removed", target: "", ip: &user.ip, ok: true, detail: "" }).await;
    Ok(Json(panel_domain_view(&st).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PanelSslReq {
    pub method: CertMethod,
    #[serde(default)]
    pub skip_dns_check: bool,
}

pub async fn issue_panel_ssl(State(st): State<AppState>, user: AuthUser, Json(req): Json<PanelSslReq>) -> ApiResult<Json<PanelDomainView>> {
    let domain = panel_domain(&st).await.ok_or_else(|| ApiError::bad_request("Save a panel domain first."))?;
    if req.method == CertMethod::Http && !req.skip_dns_check {
        let ips = server_ips(&st).await;
        let r = crate::routes::sites::check_hosts(&st, &[domain.clone()], &ips).await.pop().unwrap();
        if !r.connected() {
            return Err(ApiError::bad_request(format!("DNS does not point to this server yet for {domain}."))
                .hint("Add an A record to this server's IP, wait a few minutes, then try again."));
        }
    }
    let email = setting_value(&st, "acme_email").await;
    let cloudflare_token = if req.method == CertMethod::Cloudflare {
        Some(secret_value(&st, "cloudflare_token").await.ok_or_else(|| {
            ApiError::bad_request("No Cloudflare API token saved.").hint("Add it under SSL certificates, then try again.")
        })?)
    } else {
        None
    };
    let r = call_api(
        &st.cfg.agent_socket,
        &AgentCommand::IssuePanelCert {
            domain: domain.clone(),
            panel_port: st.cfg.listen.port(),
            method: req.method,
            email,
            cloudflare_token,
        },
    )
    .await?;
    let _msg = match r {
        AgentResponse::Done { message } => message,
        _ => String::new(),
    };
    sqlx::query("INSERT INTO settings (key, value) VALUES ('panel_domain_ssl', '1') ON CONFLICT(key) DO UPDATE SET value = excluded.value")
        .execute(&st.db)
        .await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "settings.panel_domain_ssl", target: &domain, ip: &user.ip, ok: true, detail: "" }).await;
    Ok(Json(panel_domain_view(&st).await?))
}
