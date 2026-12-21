//! Container projects: Compose apps and AI agents (rootless Podman).
//!
//! The panel never touches Podman: every action is a typed root-agent
//! command. Compose files and agent fields are validated here for quick,
//! readable errors, and again by the agent before anything is written.

use axum::extract::{Path, Query, State};
use axum::Json;
use nanopanel_core::container::{self, agents, compose, AgentTemplate, ContainerAction, ContainerMode, ContainerSpec, ProjectStatus, RuntimeStatus};
use nanopanel_core::limits::{Preset, ResourceLimits};
use nanopanel_core::protocol::{AgentCommand, AgentResponse};
use nanopanel_core::site::{self, SiteKind, SiteSpec};
use serde::{Deserialize, Serialize};

use crate::agent_client::call_api;
use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::db::now;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::telegram;

#[derive(Serialize, Clone)]
pub struct SecretView {
    pub name: &'static str,
    pub label: &'static str,
    /// A value is saved (the value itself is never sent back).
    pub set: bool,
    pub generated: bool,
    pub required: bool,
}

#[derive(Serialize, Clone)]
pub struct ContainerView {
    pub name: String,
    pub display_name: String,
    pub kind: SiteKind,
    pub kind_label: &'static str,
    pub template: Option<AgentTemplate>,
    pub template_label: Option<&'static str>,
    /// Pinned image version of an agent.
    pub version: Option<&'static str>,
    pub port: u16,
    pub primary_domain: String,
    pub domains: Vec<String>,
    pub www_redirect: bool,
    pub ssl: bool,
    pub cert_expires_at: Option<i64>,
    pub limits: ResourceLimits,
    pub settings: Vec<(String, String)>,
    pub secrets: Vec<SecretView>,
    /// Paths of an agent's dashboard that need no password (n8n webhooks).
    pub public_paths: Vec<&'static str>,
    pub folder: Option<String>,
    pub linux_user: String,
    pub home: String,
    pub created_at: i64,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: i64,
    name: String,
    display_name: String,
    mode: String,
    template: String,
    port: i64,
    domains_json: String,
    www_redirect: bool,
    ssl: bool,
    cert_expires_at: Option<i64>,
    limits_json: String,
    settings_json: String,
    compose_text: String,
    env_enc: Option<Vec<u8>>,
    secrets_enc: Option<Vec<u8>>,
    folder_id: Option<i64>,
    created_at: i64,
}

const COLS: &str = "id, name, display_name, mode, template, port, domains_json, www_redirect, ssl, cert_expires_at, limits_json, settings_json, compose_text, env_enc, secrets_enc, folder_id, created_at";

fn template_of(s: &str) -> Option<AgentTemplate> {
    serde_json::from_value(serde_json::Value::String(s.into())).ok()
}
fn template_str(t: AgentTemplate) -> String {
    serde_json::to_value(t).unwrap().as_str().unwrap().to_string()
}

struct Loaded {
    row: Row,
    spec: SiteSpec,
}

fn spec_of(r: &Row) -> ApiResult<SiteSpec> {
    let mode = match r.mode.as_str() {
        "compose" => ContainerMode::Compose,
        "agent" => ContainerMode::Agent {
            template: template_of(&r.template).ok_or_else(|| ApiError::internal("bad template in db"))?,
            settings: serde_json::from_str(&r.settings_json).map_err(ApiError::internal)?,
        },
        _ => return Err(ApiError::internal("bad container mode in db")),
    };
    Ok(SiteSpec {
        name: r.name.clone(),
        kind: if mode == ContainerMode::Compose { SiteKind::Compose } else { SiteKind::Agent },
        domains: serde_json::from_str(&r.domains_json).map_err(ApiError::internal)?,
        www_redirect: r.www_redirect,
        php: None,
        // container apps (Gitea, WordPress, n8n) take bigger uploads
        upload_mb: 512,
        max_exec_secs: 60,
        php_memory_mb: 256,
        ssl: r.ssl,
        app: None,
        limits: Some(serde_json::from_str(&r.limits_json).map_err(ApiError::internal)?),
        container: Some(ContainerSpec { mode, port: r.port as u16, running: false }),
    })
}

/// A container project's spec (for the SSL and DNS checks).
pub(crate) async fn spec_of_name(st: &AppState, name: &str) -> ApiResult<SiteSpec> {
    Ok(load(st, name).await?.spec)
}

async fn load(st: &AppState, name: &str) -> ApiResult<Loaded> {
    site::site_name(name).map_err(|_| ApiError::not_found())?;
    let row: Row = sqlx::query_as(&format!("SELECT {COLS} FROM containers WHERE name = ?")).bind(name).fetch_optional(&st.db).await?.ok_or_else(ApiError::not_found)?;
    let spec = spec_of(&row)?;
    Ok(Loaded { row, spec })
}

fn secrets_of(st: &AppState, r: &Row) -> ApiResult<Vec<(String, String)>> {
    match &r.secrets_enc {
        Some(b) => Ok(serde_json::from_slice(&st.secrets.open(b)?).map_err(ApiError::internal)?),
        None => Ok(Vec::new()),
    }
}
fn env_of(st: &AppState, r: &Row) -> ApiResult<String> {
    match &r.env_enc {
        Some(b) => String::from_utf8(st.secrets.open(b)?).map_err(ApiError::internal),
        None => Ok(String::new()),
    }
}

async fn view(st: &AppState, l: &Loaded) -> ApiResult<ContainerView> {
    let template = template_of(&l.row.template);
    let saved = secrets_of(st, &l.row)?;
    let folder: Option<(String,)> = match l.row.folder_id {
        Some(id) => sqlx::query_as("SELECT name FROM folders WHERE id = ?").bind(id).fetch_optional(&st.db).await?,
        None => None,
    };
    let settings = match &l.spec.container.as_ref().unwrap().mode {
        ContainerMode::Agent { settings, .. } => settings.clone(),
        ContainerMode::Compose => Vec::new(),
    };
    Ok(ContainerView {
        name: l.row.name.clone(),
        display_name: if l.row.display_name.is_empty() { l.row.name.clone() } else { l.row.display_name.clone() },
        kind: l.spec.kind,
        kind_label: l.spec.kind.label(),
        template,
        template_label: template.map(AgentTemplate::label),
        version: template.map(agents::version),
        port: l.row.port as u16,
        primary_domain: l.spec.primary().to_string(),
        domains: l.spec.domains.clone(),
        www_redirect: l.spec.www_redirect,
        ssl: l.row.ssl,
        cert_expires_at: l.row.cert_expires_at,
        limits: l.spec.limits(),
        settings,
        secrets: template
            .map(|t| {
                agents::secrets(t)
                    .iter()
                    .map(|d| SecretView { name: d.name, label: d.label, set: saved.iter().any(|(k, v)| k == d.name && !v.is_empty()), generated: d.generated, required: d.required })
                    .collect()
            })
            .unwrap_or_default(),
        public_paths: template.map(|t| agents::public_paths(t).to_vec()).unwrap_or_default(),
        folder: folder.map(|f| f.0),
        linux_user: l.spec.linux_user(),
        home: l.spec.home(),
        created_at: l.row.created_at,
    })
}

/// Container projects for the Projects page.
pub async fn list(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<Vec<ContainerView>>> {
    let names: Vec<(String,)> = sqlx::query_as("SELECT name FROM containers ORDER BY created_at DESC").fetch_all(&st.db).await?;
    let mut out = Vec::new();
    for (n,) in names {
        out.push(view(&st, &load(&st, &n).await?).await?);
    }
    Ok(Json(out))
}

pub async fn get(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>) -> ApiResult<Json<ContainerView>> {
    let l = load(&st, &name).await?;
    Ok(Json(view(&st, &l).await?))
}

// ---- name, domain and port checks across sites and containers ----

/// Project names are shared by sites and container projects (Linux user,
/// home folder, agent state).
pub async fn name_taken(st: &AppState, name: &str) -> ApiResult<bool> {
    let a: Option<(i64,)> = sqlx::query_as("SELECT id FROM sites WHERE name = ?").bind(name).fetch_optional(&st.db).await?;
    let b: Option<(i64,)> = sqlx::query_as("SELECT id FROM containers WHERE name = ?").bind(name).fetch_optional(&st.db).await?;
    Ok(a.is_some() || b.is_some())
}

/// The container project already using one of `hosts`, if any.
pub async fn domain_owner(st: &AppState, except: &str, hosts: &[String]) -> ApiResult<Option<(String, String)>> {
    let rows: Vec<Row> = sqlx::query_as(&format!("SELECT {COLS} FROM containers WHERE name != ?")).bind(except).fetch_all(&st.db).await?;
    for r in rows {
        let other = spec_of(&r)?.all_hosts();
        if let Some(h) = hosts.iter().find(|h| other.contains(h)) {
            return Ok(Some((h.clone(), r.name)));
        }
    }
    Ok(None)
}

/// Main ports of container projects (apps use 20000+ in pairs too).
pub async fn used_ports(st: &AppState) -> ApiResult<Vec<u16>> {
    let rows: Vec<(i64,)> = sqlx::query_as("SELECT port FROM containers").fetch_all(&st.db).await?;
    Ok(rows.into_iter().map(|r| r.0 as u16).collect())
}

async fn free_port(st: &AppState) -> ApiResult<u16> {
    let mut used = used_ports(st).await?;
    let apps: Vec<(Option<String>,)> = sqlx::query_as("SELECT app_json FROM sites").fetch_all(&st.db).await?;
    for (a,) in apps {
        if let Some(a) = a.and_then(|j| serde_json::from_str::<nanopanel_core::app::AppSpec>(&j).ok()) {
            used.extend([a.port_a, a.port_b]);
        }
    }
    (30000..40000).find(|p| !used.contains(p)).ok_or_else(|| ApiError::bad_request("No free port left."))
}

#[derive(Serialize)]
pub struct FreePort {
    pub port: u16,
}

pub async fn get_free_port(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<FreePort>> {
    Ok(Json(FreePort { port: free_port(&st).await? }))
}

// ---- runtime ----

pub async fn runtime(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<RuntimeStatus>> {
    match call_api(&st.cfg.agent_socket, &AgentCommand::ContainerRuntimeStatus).await? {
        AgentResponse::ContainerRuntime { info } => Ok(Json(info)),
        _ => Err(ApiError::internal("unexpected agent response")),
    }
}

pub async fn install_runtime(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<serde_json::Value>> {
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::InstallContainerRuntime).await;
    let msg = match &r {
        Ok(AgentResponse::Done { message }) => message.clone(),
        _ => String::new(),
    };
    audit::record(&st.db, Entry { actor: &user.username, action: "containers.install", target: "podman", ip: &user.ip, ok: r.is_ok(), detail: r.as_ref().err().map(|e| e.message.as_str()).unwrap_or(&msg) }).await;
    r?;
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

#[derive(Serialize)]
pub struct TemplateView {
    pub id: AgentTemplate,
    pub label: &'static str,
    pub version: &'static str,
    pub image: &'static str,
    pub secrets: Vec<SecretView>,
    pub settings: Vec<&'static str>,
}

pub async fn templates(_u: AuthUser) -> Json<Vec<TemplateView>> {
    Json(
        AgentTemplate::ALL
            .into_iter()
            .map(|t| TemplateView {
                id: t,
                label: t.label(),
                version: agents::version(t),
                image: agents::image(t),
                secrets: agents::secrets(t).iter().map(|d| SecretView { name: d.name, label: d.label, set: false, generated: d.generated, required: d.required }).collect(),
                settings: agents::SETTINGS.to_vec(),
            })
            .collect(),
    )
}

// ---- templates shown as compose (editable before deploying) ----

#[derive(Serialize)]
pub struct CatalogEntry {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    /// "compose": a ready-made compose app; "agent": an AI agent template.
    pub kind: &'static str,
}

pub async fn catalog(_u: AuthUser) -> Json<Vec<CatalogEntry>> {
    use nanopanel_core::container::export::COMPOSE_TEMPLATES;
    Json(COMPOSE_TEMPLATES.iter().map(|t| CatalogEntry { id: t.id, label: t.label, description: t.description, kind: "compose" }).collect())
}

#[derive(Deserialize)]
pub struct CatalogQuery {
    #[serde(default)]
    pub domain: String,
}

#[derive(Serialize)]
pub struct CatalogCompose {
    pub compose: String,
    pub env: String,
    pub port: u16,
}

/// The compose file of a template, ready to edit: a free 127.0.0.1 port is
/// filled in and generated secrets get random values.
pub async fn catalog_compose(State(st): State<AppState>, _u: AuthUser, Path(id): Path<String>, Query(q): Query<CatalogQuery>) -> ApiResult<Json<CatalogCompose>> {
    use nanopanel_core::container::export;
    let domain = q.domain.trim().to_lowercase();
    if !domain.is_empty() {
        nanopanel_core::validate::domain(&domain)?;
    }
    let port = free_port(&st).await?;
    let (compose, env) = if let Some(t) = export::compose_template(&id) {
        (t.compose.replace("{{PORT}}", &port.to_string()), t.env.to_string())
    } else if let Some(t) = AgentTemplate::ALL.into_iter().find(|t| serde_json::to_value(t).ok().and_then(|v| v.as_str().map(|x| x == id)).unwrap_or(false)) {
        export::agent_compose(t, &domain, port)
    } else {
        return Err(ApiError::not_found());
    };
    let env = env.lines().map(|l| if l.ends_with("=RANDOM") { format!("{}{}", &l[..l.len() - 6], crate::crypto::random_token(32)) } else { l.to_string() }).collect::<Vec<_>>().join("\n");
    let env = if env.is_empty() { env } else { env + "\n" };
    Ok(Json(CatalogCompose { compose, env, port }))
}

// ---- create ----

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModeReq {
    Compose,
    Agent,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateReq {
    pub name: String,
    #[serde(default)]
    pub display_name: Option<String>,
    pub mode: ModeReq,
    #[serde(default)]
    pub template: Option<AgentTemplate>,
    /// Optional: a project can get its domain later (Domain tab).
    #[serde(default)]
    pub domain: String,
    /// Use a free temporary domain (`<name>.<server-ip>.sslip.io`) instead of `domain`.
    #[serde(default)]
    pub temp_domain: bool,
    /// Compose: the 127.0.0.1 port the domain goes to (must be published).
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub compose: Option<String>,
    #[serde(default)]
    pub env: Option<String>,
    #[serde(default)]
    pub settings: Vec<(String, String)>,
    #[serde(default)]
    pub secrets: Vec<(String, String)>,
    #[serde(default)]
    pub dashboard_password: Option<String>,
    #[serde(default)]
    pub preset: Option<Preset>,
    #[serde(default)]
    pub folder: Option<String>,
    /// Press Up right after creating.
    #[serde(default)]
    pub start: bool,
}

fn compose_error(e: compose::ComposeErrors) -> ApiError {
    ApiError::bad_request(format!("The compose file was not accepted: {e}")).hint("Fix the lines listed and try again. Containers may not get root access to the server.")
}

/// Fill generated secrets (encryption keys, gateway tokens) the owner left empty.
fn with_generated(t: AgentTemplate, mut secrets: Vec<(String, String)>) -> Vec<(String, String)> {
    for d in agents::secrets(t).iter().filter(|d| d.generated) {
        if !secrets.iter().any(|(k, v)| k == d.name && !v.is_empty()) {
            secrets.retain(|(k, _)| k != d.name);
            secrets.push((d.name.to_string(), crate::crypto::random_token(32)));
        }
    }
    secrets
}

pub async fn create(State(st): State<AppState>, user: AuthUser, Json(req): Json<CreateReq>) -> ApiResult<Json<ContainerView>> {
    let name = req.name.trim().to_string();
    let display_name = req.display_name.as_deref().map(str::trim).unwrap_or("").to_string();
    if !display_name.is_empty() {
        site::display_name(&display_name)?;
    }
    let folder_id = crate::routes::folders::resolve(&st, req.folder.as_deref()).await?;
    let domain = if req.temp_domain { crate::routes::sites::temp_domain(&st, &name).await? } else { req.domain.trim().to_lowercase() };
    // AI agents (the panel's form already picks Large) need about 2 GB: Hermes runs its gateway and dashboard in one container
    let default_preset = if matches!(req.mode, ModeReq::Agent) { Preset::Large } else { Preset::Medium };
    let limits = ResourceLimits::preset(req.preset.unwrap_or(default_preset));
    container::check_limits(&limits)?;
    let (mode, compose_text, env_text, secrets, port) = match req.mode {
        ModeReq::Compose => {
            let text = req.compose.unwrap_or_default();
            let env = req.env.unwrap_or_default();
            let plan = compose::parse_for(&text, &env, &compose::panel_vars(&domain, false)).map_err(compose_error)?;
            let port = match req.port {
                Some(p) => p,
                None => match plan.host_ports().as_slice() {
                    [p] => *p,
                    [] => return Err(ApiError::bad_request("No service publishes a port.").hint("Add ports: [\"127.0.0.1:PORT:CONTAINER_PORT\"] to the service the domain should reach.")),
                    _ => return Err(ApiError::bad_request("Several ports are published; choose which one the domain goes to.")),
                },
            };
            if !req.secrets.is_empty() || req.dashboard_password.is_some() || !req.settings.is_empty() {
                return Err(ApiError::bad_request("Compose apps take their settings from .env."));
            }
            (ContainerMode::Compose, text, env, Vec::new(), port)
        }
        ModeReq::Agent => {
            let t = req.template.ok_or_else(|| ApiError::bad_request("Choose an agent."))?;
            if req.compose.is_some() || req.env.is_some() {
                return Err(ApiError::bad_request("AI agents are built from a fixed template; a compose file is not accepted."));
            }
            agents::check_settings(t, &req.settings)?;
            let secrets = with_generated(t, req.secrets);
            agents::check_secrets(t, &secrets)?;
            if req.dashboard_password.as_deref().map(|p| p.chars().count() < 10).unwrap_or(true) {
                return Err(ApiError::bad_request("Set a dashboard password of at least 10 characters."));
            }
            let port = free_port(&st).await?;
            (ContainerMode::Agent { template: t, settings: req.settings }, String::new(), String::new(), secrets, port)
        }
    };
    let spec = SiteSpec {
        name: name.clone(),
        kind: if mode == ContainerMode::Compose { SiteKind::Compose } else { SiteKind::Agent },
        domains: if domain.is_empty() { vec![] } else { vec![domain] },
        www_redirect: false,
        php: None,
        upload_mb: 512,
        max_exec_secs: 60,
        php_memory_mb: 256,
        ssl: false,
        app: None,
        limits: Some(limits.clone()),
        container: Some(ContainerSpec { mode: mode.clone(), port, running: false }),
    };
    spec.validate()?;
    if name_taken(&st, &name).await? {
        return Err(ApiError::bad_request("A project with this name already exists.").hint("Pick another name."));
    }
    if used_ports(&st).await?.contains(&port) {
        return Err(ApiError::bad_request(format!("Port {port} is already used by another project.")));
    }
    crate::routes::sites::check_domains_free(&st, &spec).await?;
    crate::routes::limits::check_capacity(&st, &name, &limits).await?;

    let cmd = AgentCommand::ApplyContainer {
        spec: spec.clone(),
        compose_text: (mode == ContainerMode::Compose).then(|| compose_text.clone()),
        env_text: (mode == ContainerMode::Compose).then(|| env_text.clone()),
        secrets: secrets.clone(),
        dashboard_password: req.dashboard_password.clone(),
    };
    let r = call_api(&st.cfg.agent_socket, &cmd).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "container.create", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &r.as_ref().err().map(|e| e.message.clone()).unwrap_or_else(|| format!("{} {}", spec.kind.label(), spec.primary())) }).await;
    r?;

    let t = now();
    let (template, settings) = match &mode {
        ContainerMode::Agent { template, settings } => (template_str(*template), serde_json::to_string(settings).unwrap()),
        ContainerMode::Compose => (String::new(), "[]".into()),
    };
    sqlx::query("INSERT INTO containers (name, display_name, mode, template, port, domains_json, www_redirect, ssl, limits_json, settings_json, compose_text, env_enc, secrets_enc, folder_id, created_at, updated_at) VALUES (?,?,?,?,?,?,?,0,?,?,?,?,?,?,?,?)")
        .bind(&name)
        .bind(&display_name)
        .bind(if mode == ContainerMode::Compose { "compose" } else { "agent" })
        .bind(template)
        .bind(port as i64)
        .bind(serde_json::to_string(&spec.domains).unwrap())
        .bind(spec.www_redirect)
        .bind(serde_json::to_string(&limits).unwrap())
        .bind(settings)
        .bind(&compose_text)
        .bind((!env_text.is_empty()).then(|| st.secrets.seal(env_text.as_bytes())))
        .bind((!secrets.is_empty()).then(|| st.secrets.seal(serde_json::to_string(&secrets).unwrap().as_bytes())))
        .bind(folder_id)
        .bind(t)
        .bind(t)
        .execute(&st.db)
        .await?;
    if req.start {
        run_in_background(&st, &name, ContainerAction::Up, &user.username, &user.ip);
    }
    if req.temp_domain {
        crate::routes::ssl::auto_cert_for_temp_domain(&st, &name, &user.username);
    }
    let l = load(&st, &name).await?;
    Ok(Json(view(&st, &l).await?))
}

// ---- update ----

async fn reapply(st: &AppState, l: &Loaded, spec: &SiteSpec, compose_text: Option<String>, env_text: Option<String>, secrets: Vec<(String, String)>, password: Option<String>) -> ApiResult<()> {
    let _ = l;
    call_api(&st.cfg.agent_socket, &AgentCommand::ApplyContainer { spec: spec.clone(), compose_text, env_text, secrets, dashboard_password: password }).await.map(|_| ())
}

#[derive(Serialize)]
pub struct SourceView {
    pub compose: String,
    pub env: String,
}

/// The compose file and .env of a Compose app (the .env may hold secrets:
/// reading it is written to the audit log).
pub async fn get_source(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>) -> ApiResult<Json<SourceView>> {
    let l = load(&st, &name).await?;
    if l.spec.kind != SiteKind::Compose {
        return Err(ApiError::bad_request("Only Compose apps have a compose file."));
    }
    let env = env_of(&st, &l.row)?;
    audit::record(&st.db, Entry { actor: &user.username, action: "container.source.view", target: &name, ip: &user.ip, ok: true, detail: "" }).await;
    Ok(Json(SourceView { compose: l.row.compose_text.clone(), env }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceReq {
    pub compose: String,
    #[serde(default)]
    pub env: String,
    /// The port the domain goes to (default: unchanged).
    #[serde(default)]
    pub port: Option<u16>,
}

pub async fn put_source(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(req): Json<SourceReq>) -> ApiResult<Json<ContainerView>> {
    let l = load(&st, &name).await?;
    if l.spec.kind != SiteKind::Compose {
        return Err(ApiError::bad_request("Only Compose apps have a compose file."));
    }
    compose::parse_for(&req.compose, &req.env, &compose::panel_vars(l.spec.primary(), l.spec.ssl)).map_err(compose_error)?;
    let mut spec = l.spec.clone();
    if let Some(p) = req.port {
        if p != l.row.port as u16 && used_ports(&st).await?.contains(&p) {
            return Err(ApiError::bad_request(format!("Port {p} is already used by another project.")));
        }
        spec.container.as_mut().unwrap().port = p;
    }
    spec.validate()?;
    let r = reapply(&st, &l, &spec, Some(req.compose.clone()), Some(req.env.clone()), vec![], None).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "container.compose", target: &name, ip: &user.ip, ok: r.is_ok(), detail: r.as_ref().err().map(|e| e.message.as_str()).unwrap_or("compose.yml saved") }).await;
    r?;
    sqlx::query("UPDATE containers SET compose_text = ?, env_enc = ?, port = ?, updated_at = ? WHERE id = ?")
        .bind(&req.compose)
        .bind((!req.env.is_empty()).then(|| st.secrets.seal(req.env.as_bytes())))
        .bind(spec.container.as_ref().unwrap().port as i64)
        .bind(now())
        .bind(l.row.id)
        .execute(&st.db)
        .await?;
    let l = load(&st, &name).await?;
    Ok(Json(view(&st, &l).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentReq {
    #[serde(default)]
    pub settings: Option<Vec<(String, String)>>,
    /// Only the secrets to change; "" clears one (generated ones are made again).
    #[serde(default)]
    pub secrets: Vec<(String, String)>,
    #[serde(default)]
    pub dashboard_password: Option<String>,
}

pub async fn put_agent(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(req): Json<AgentReq>) -> ApiResult<Json<ContainerView>> {
    let l = load(&st, &name).await?;
    let mut spec = l.spec.clone();
    let ContainerMode::Agent { template, settings } = &mut spec.container.as_mut().unwrap().mode else {
        return Err(ApiError::bad_request("Only AI agents have these settings."));
    };
    let t = *template;
    if let Some(s) = req.settings {
        agents::check_settings(t, &s)?;
        *settings = s;
    }
    let settings_json = serde_json::to_string(settings).unwrap();
    let mut saved = secrets_of(&st, &l.row)?;
    for (k, v) in &req.secrets {
        if !agents::secrets(t).iter().any(|d| d.name == k) {
            return Err(ApiError::bad_request(format!("'{k}' is not a secret this agent uses.")));
        }
        saved.retain(|(o, _)| o != k);
        if !v.is_empty() {
            saved.push((k.clone(), v.clone()));
        }
    }
    let saved = with_generated(t, saved);
    agents::check_secrets(t, &saved)?;
    if let Some(p) = &req.dashboard_password {
        if p.chars().count() < 10 {
            return Err(ApiError::bad_request("The dashboard password must be at least 10 characters."));
        }
    }
    // send every secret: the agent's copy becomes exactly the saved list
    let mut send = saved.clone();
    for d in agents::secrets(t) {
        if !send.iter().any(|(k, _)| k == d.name) {
            send.push((d.name.to_string(), String::new()));
        }
    }
    let r = reapply(&st, &l, &spec, None, None, send, req.dashboard_password.clone()).await;
    let changed: Vec<&str> = req.secrets.iter().map(|(k, _)| k.as_str()).collect();
    let detail = format!("settings saved{}{}", if changed.is_empty() { String::new() } else { format!("; secrets changed: {}", changed.join(", ")) }, if req.dashboard_password.is_some() { "; dashboard password changed" } else { "" });
    audit::record(&st.db, Entry { actor: &user.username, action: "container.agent", target: &name, ip: &user.ip, ok: r.is_ok(), detail: r.as_ref().err().map(|e| e.message.as_str()).unwrap_or(&detail) }).await;
    r?;
    sqlx::query("UPDATE containers SET settings_json = ?, secrets_enc = ?, updated_at = ? WHERE id = ?")
        .bind(settings_json)
        .bind((!saved.is_empty()).then(|| st.secrets.seal(serde_json::to_string(&saved).unwrap().as_bytes())))
        .bind(now())
        .bind(l.row.id)
        .execute(&st.db)
        .await?;
    let l = load(&st, &name).await?;
    Ok(Json(view(&st, &l).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DomainsReq {
    pub domains: Vec<String>,
    #[serde(default)]
    pub www_redirect: bool,
}

/// Replace the domains (the first is the primary one).
pub async fn put_domains(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(req): Json<DomainsReq>) -> ApiResult<Json<ContainerView>> {
    let apply_guard = crate::routes::ssl::PROJECT_APPLY_LOCK.lock().await;
    let l = load(&st, &name).await?;
    let mut spec = l.spec.clone();
    spec.domains = req.domains.iter().map(|d| d.trim().to_lowercase()).filter(|d| !d.is_empty()).collect();
    spec.www_redirect = req.www_redirect;
    if spec.domains.is_empty() && l.row.ssl {
        return Err(ApiError::bad_request("HTTPS is on for this project, so it needs a domain.").hint("Turn HTTPS off first to remove every domain."));
    }
    spec.validate()?;
    crate::routes::sites::check_domains_free(&st, &spec).await?;
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::ApplySite { spec: spec.clone() }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "container.domains", target: &name, ip: &user.ip, ok: r.is_ok(), detail: r.as_ref().err().map(|e| e.message.as_str()).unwrap_or(&spec.domains.join(", ")) }).await;
    r?;
    sqlx::query("UPDATE containers SET domains_json = ?, www_redirect = ?, updated_at = ? WHERE id = ?")
        .bind(serde_json::to_string(&spec.domains).unwrap())
        .bind(spec.www_redirect)
        .bind(now())
        .bind(l.row.id)
        .execute(&st.db)
        .await?;
    drop(apply_guard);
    if l.row.ssl && spec.domains != l.spec.domains {
        crate::routes::ssl::refresh_cert_in_background(&st, &name, &user.username);
    }
    let l = load(&st, &name).await?;
    Ok(Json(view(&st, &l).await?))
}

/// Add the project's temporary sslip.io domain (one per project).
pub async fn add_temp_domain(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>) -> ApiResult<Json<ContainerView>> {
    let apply_guard = crate::routes::ssl::PROJECT_APPLY_LOCK.lock().await;
    let l = load(&st, &name).await?;
    if l.spec.domains.iter().any(|d| crate::routes::sites::is_temp_domain(d)) {
        return Err(ApiError::bad_request("This project already has a temporary domain."));
    }
    let d = crate::routes::sites::temp_domain(&st, &name).await?;
    let mut spec = l.spec.clone();
    spec.domains.push(d.clone());
    spec.validate()?;
    crate::routes::sites::check_domains_free(&st, &spec).await?;
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::ApplySite { spec: spec.clone() }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "container.domains", target: &name, ip: &user.ip, ok: r.is_ok(), detail: r.as_ref().err().map(|e| e.message.as_str()).unwrap_or(&d) }).await;
    r?;
    sqlx::query("UPDATE containers SET domains_json = ?, updated_at = ? WHERE id = ?")
        .bind(serde_json::to_string(&spec.domains).unwrap())
        .bind(now())
        .bind(l.row.id)
        .execute(&st.db)
        .await?;
    drop(apply_guard);
    if l.row.ssl {
        crate::routes::ssl::refresh_cert_in_background(&st, &name, &user.username);
    } else {
        crate::routes::ssl::auto_cert_for_temp_domain(&st, &name, &user.username);
    }
    let l = load(&st, &name).await?;
    Ok(Json(view(&st, &l).await?))
}

pub async fn put_limits(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(req): Json<ResourceLimits>) -> ApiResult<Json<ContainerView>> {
    let _apply = crate::routes::ssl::PROJECT_APPLY_LOCK.lock().await;
    let l = load(&st, &name).await?;
    container::check_limits(&req)?;
    crate::routes::limits::check_capacity(&st, &name, &req).await?;
    let mut spec = l.spec.clone();
    spec.limits = Some(req.clone());
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::ApplySite { spec }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "container.limits", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &r.as_ref().err().map(|e| e.message.clone()).unwrap_or_else(|| format!("{} MB RAM, {}% CPU, {} processes", req.memory_mb, req.cpu_percent, req.tasks)) }).await;
    r?;
    sqlx::query("UPDATE containers SET limits_json = ?, updated_at = ? WHERE id = ?").bind(serde_json::to_string(&req).unwrap()).bind(now()).bind(l.row.id).execute(&st.db).await?;
    let l = load(&st, &name).await?;
    Ok(Json(view(&st, &l).await?))
}

// ---- buttons, status, logs ----

fn parse_action(s: &str) -> ApiResult<ContainerAction> {
    serde_json::from_value(serde_json::Value::String(s.into())).map_err(|_| ApiError::not_found())
}

fn action_name(a: ContainerAction) -> &'static str {
    match a {
        ContainerAction::Up => "up",
        ContainerAction::Down => "down",
        ContainerAction::Restart => "restart",
        ContainerAction::Pull => "pull",
        ContainerAction::Rebuild => "rebuild",
        ContainerAction::Update => "update",
    }
}

async fn run_action(st: &AppState, name: &str, action: ContainerAction, actor: &str, ip: &str) -> ApiResult<String> {
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::ContainerControl { name: name.to_string(), action }).await;
    let msg = match &r {
        Ok(AgentResponse::Done { message }) => message.clone(),
        _ => String::new(),
    };
    audit::record(&st.db, Entry { actor, action: &format!("container.{}", action_name(action)), target: name, ip, ok: r.is_ok(), detail: r.as_ref().err().map(|e| e.message.as_str()).unwrap_or(&msg) }).await;
    r.map(|_| msg)
}

/// Long actions (image downloads) finish in the background; the page polls
/// the status. Failures reach the owner through the audit log and Telegram.
fn run_in_background(st: &AppState, name: &str, action: ContainerAction, actor: &str, ip: &str) {
    let (st, name, actor, ip) = (st.clone(), name.to_string(), actor.to_string(), ip.to_string());
    tokio::spawn(async move {
        if let Err(e) = run_action(&st, &name, action, &actor, &ip).await {
            telegram::alert(&st, format!("{} of container project {name} failed: {}", action_name(action), e.message));
        }
    });
}

#[derive(Deserialize, Default)]
pub struct ControlQuery {
    /// Wait for the result (tests, quick actions) instead of running it in the background.
    #[serde(default)]
    pub wait: bool,
}

pub async fn control(State(st): State<AppState>, user: AuthUser, Path((name, action)): Path<(String, String)>, Query(q): Query<ControlQuery>) -> ApiResult<Json<serde_json::Value>> {
    load(&st, &name).await?;
    let action = parse_action(&action)?;
    let slow = matches!(action, ContainerAction::Up | ContainerAction::Pull | ContainerAction::Rebuild | ContainerAction::Update);
    if slow && !q.wait {
        run_in_background(&st, &name, action, &user.username, &user.ip);
        return Ok(Json(serde_json::json!({ "ok": true, "background": true, "message": "Started. Downloading images can take a few minutes; the status below updates by itself." })));
    }
    let msg = run_action(&st, &name, action, &user.username, &user.ip).await?;
    Ok(Json(serde_json::json!({ "ok": true, "background": false, "message": msg })))
}

pub async fn status(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>) -> ApiResult<Json<ProjectStatus>> {
    load(&st, &name).await?;
    match call_api(&st.cfg.agent_socket, &AgentCommand::ContainerStatus { name }).await? {
        AgentResponse::ContainerState { state } => Ok(Json(state)),
        _ => Err(ApiError::internal("unexpected agent response")),
    }
}

#[derive(Deserialize)]
pub struct LogsQuery {
    pub service: String,
    #[serde(default = "default_lines")]
    pub lines: u32,
}
fn default_lines() -> u32 {
    200
}

#[derive(Serialize)]
pub struct LogsView {
    pub text: String,
}

pub async fn logs(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>, Query(q): Query<LogsQuery>) -> ApiResult<Json<LogsView>> {
    load(&st, &name).await?;
    container::service_name(&q.service)?;
    match call_api(&st.cfg.agent_socket, &AgentCommand::ContainerLogs { name, service: q.service, lines: q.lines.clamp(10, 5000) }).await? {
        AgentResponse::Text { text } => Ok(Json(LogsView { text })),
        _ => Err(ApiError::internal("unexpected agent response")),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SslReq {
    #[serde(default)]
    pub cloudflare: bool,
}

pub async fn issue_ssl(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(req): Json<SslReq>) -> ApiResult<Json<ContainerView>> {
    if load(&st, &name).await?.spec.domains.is_empty() {
        return Err(ApiError::bad_request("This project has no domain yet.").hint("Add a domain in the Domain tab first."));
    }
    let method = if req.cloudflare { nanopanel_core::protocol::CertMethod::Cloudflare } else { nanopanel_core::protocol::CertMethod::Http };
    let r = crate::routes::ssl::issue_pub(&st, &name, method, vec![]).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "ssl.issue", target: &name, ip: &user.ip, ok: r.is_ok(), detail: r.as_ref().err().map(|e| e.message.as_str()).unwrap_or("") }).await;
    r?;
    let l = load(&st, &name).await?;
    Ok(Json(view(&st, &l).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteReq {
    pub confirm: String,
}

/// Delete a container project: nothing of it stays on the server.
pub async fn delete(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(req): Json<DeleteReq>) -> ApiResult<Json<serde_json::Value>> {
    let l = load(&st, &name).await?;
    if req.confirm != name {
        return Err(ApiError::bad_request("Type the project name to confirm."));
    }
    // finish even when the browser leaves mid-delete (see sites::delete)
    tokio::spawn(delete_now(st, user, name, l.row.id)).await.map_err(|_| ApiError::internal("the delete stopped unexpectedly"))?
}

async fn delete_now(st: AppState, user: AuthUser, name: String, id: i64) -> ApiResult<Json<serde_json::Value>> {
    let r = crate::routes::sites::remove_on_server(&st, &name).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "container.delete", target: &name, ip: &user.ip, ok: r.is_ok(), detail: r.as_ref().map(|d| *d).unwrap_or_else(|e| e.message.as_str()) }).await;
    r?;
    sqlx::query("DELETE FROM metrics WHERE site_id = ?").bind(-id).execute(&st.db).await?;
    sqlx::query("DELETE FROM metrics_hourly WHERE site_id = ?").bind(-id).execute(&st.db).await?;
    sqlx::query("DELETE FROM traffic_daily WHERE project_id = ?").bind(-id).execute(&st.db).await?;
    sqlx::query("DELETE FROM traffic_limits WHERE project_id = ?").bind(-id).execute(&st.db).await?;
    sqlx::query("DELETE FROM containers WHERE id = ?").bind(id).execute(&st.db).await?;
    crate::routes::backups::forget(&st, &name).await;
    telegram::alert(&st, format!("Container project {name} was deleted by {}. A backup was taken first.", user.username));
    Ok(Json(serde_json::json!({ "ok": true })))
}
