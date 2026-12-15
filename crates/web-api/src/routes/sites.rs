//! Sites, domains, DNS checks and local backups.

use axum::extract::{Path, State};
use axum::Json;
use nanopanel_core::protocol::{AgentCommand, AgentResponse, BackupInfo, WebStack};
use nanopanel_core::app::{AppSpec, NodeVersion, Slot};
use nanopanel_core::limits::ResourceLimits;
use nanopanel_core::site::{self, BackupReason, PhpVersion, SiteKind, SiteSpec};
use serde::{Deserialize, Serialize};

use crate::agent_client::call_api;
use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::db::now;
use crate::error::{ApiError, ApiResult};
use crate::netinfo;
use crate::state::AppState;
use crate::telegram;

#[derive(Serialize, Clone)]
pub struct SiteView {
    pub name: String,
    /// The title the owner typed (the identifier `name` when none was given).
    pub display_name: String,
    pub kind: SiteKind,
    pub kind_label: &'static str,
    /// For a bot: the chat platform it is for (a label only).
    pub bot_platform: Option<BotPlatform>,
    pub php: Option<PhpVersion>,
    pub www_redirect: bool,
    pub upload_mb: u32,
    pub max_exec_secs: u32,
    pub php_memory_mb: u32,
    /// Redis access is set up for this project.
    pub redis: bool,
    /// For a staging copy: the live project's name.
    pub staging_of: Option<String>,
    /// Staging copies made from this project.
    pub stagings: Vec<String>,
    /// The folder it is grouped in on the Projects page.
    pub folder: Option<String>,
    pub primary_domain: String,
    pub domains: Vec<DomainView>,
    pub linux_user: String,
    pub home: String,
    pub created_at: i64,
    pub ssl: bool,
    pub cert_expires_at: Option<i64>,
    pub app: Option<AppSpec>,
    pub limits: ResourceLimits,
}

/// The chat platform a bot is for. Only shown in the panel (an icon); the
/// server runs every bot the same way.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum BotPlatform {
    Telegram,
    Discord,
}

impl BotPlatform {
    fn as_str(self) -> &'static str {
        match self {
            BotPlatform::Telegram => "telegram",
            BotPlatform::Discord => "discord",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        match s {
            "telegram" => Some(BotPlatform::Telegram),
            "discord" => Some(BotPlatform::Discord),
            _ => None,
        }
    }
}

#[derive(Serialize, Clone)]
pub struct DomainView {
    pub domain: String,
    pub primary: bool,
}

#[derive(sqlx::FromRow)]
struct SiteRow {
    id: i64,
    name: String,
    display_name: String,
    kind: String,
    bot_platform: String,
    php_version: Option<String>,
    www_redirect: bool,
    upload_mb: i64,
    max_exec_secs: i64,
    php_memory_mb: i64,
    redis_enc: Option<Vec<u8>>,
    staging_of: Option<i64>,
    folder_id: Option<i64>,
    created_at: i64,
    ssl: bool,
    cert_expires_at: Option<i64>,
    app_json: Option<String>,
    limits_json: Option<String>,
}

fn parse_kind(s: &str) -> Result<SiteKind, ApiError> {
    serde_json::from_value(serde_json::Value::String(s.into())).map_err(|_| ApiError::internal("bad site kind in db"))
}
fn parse_php(s: &Option<String>) -> Result<Option<PhpVersion>, ApiError> {
    s.as_ref()
        .map(|v| serde_json::from_value(serde_json::Value::String(v.clone())).map_err(|_| ApiError::internal("bad php in db")))
        .transpose()
}
pub(crate) fn kind_str(k: SiteKind) -> String {
    serde_json::to_value(k).unwrap().as_str().unwrap().to_string()
}
pub(crate) fn php_str(p: Option<PhpVersion>) -> Option<String> {
    p.map(|v| v.label().to_string())
}

pub(crate) async fn load_pub(st: &AppState, name: &str) -> ApiResult<(i64, SiteView)> {
    load(st, name).await
}

pub(crate) fn spec_pub(v: &SiteView) -> SiteSpec {
    spec_of(v)
}

async fn load(st: &AppState, name: &str) -> ApiResult<(i64, SiteView)> {
    site::site_name(name).map_err(|_| ApiError::not_found())?;
    let row: SiteRow = sqlx::query_as("SELECT id, name, display_name, kind, bot_platform, php_version, www_redirect, upload_mb, max_exec_secs, php_memory_mb, redis_enc, staging_of, folder_id, created_at, ssl, cert_expires_at, app_json, limits_json FROM sites WHERE name = ?")
        .bind(name)
        .fetch_optional(&st.db)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let doms: Vec<(String, bool)> = sqlx::query_as("SELECT domain, is_primary FROM domains WHERE site_id = ? ORDER BY is_primary DESC, id")
        .bind(row.id)
        .fetch_all(&st.db)
        .await?;
    let kind = parse_kind(&row.kind)?;
    let staging_of: Option<(String,)> = match row.staging_of {
        Some(pid) => sqlx::query_as("SELECT name FROM sites WHERE id = ?").bind(pid).fetch_optional(&st.db).await?,
        None => None,
    };
    let stagings: Vec<(String,)> = sqlx::query_as("SELECT name FROM sites WHERE staging_of = ? ORDER BY name").bind(row.id).fetch_all(&st.db).await?;
    let folder: Option<(String,)> = match row.folder_id {
        Some(fid) => sqlx::query_as("SELECT name FROM folders WHERE id = ?").bind(fid).fetch_optional(&st.db).await?,
        None => None,
    };
    let app: Option<AppSpec> = row.app_json.as_deref().map(serde_json::from_str).transpose().map_err(|_| ApiError::internal("bad app in db"))?;
    let view = SiteView {
        linux_user: site::linux_user_for(&row.name),
        home: format!("{}/{}", site::HOME_ROOT, site::linux_user_for(&row.name)),
        display_name: if row.display_name.is_empty() { row.name.clone() } else { row.display_name },
        name: row.name,
        kind,
        kind_label: match (kind, &app) {
            (SiteKind::Bot, Some(a)) if a.node.is_some() => "Node.js bot",
            (SiteKind::Bot, _) => "Python bot",
            _ => kind.label(),
        },
        bot_platform: if kind == SiteKind::Bot { BotPlatform::parse(&row.bot_platform) } else { None },
        php: parse_php(&row.php_version)?,
        www_redirect: row.www_redirect,
        upload_mb: row.upload_mb as u32,
        max_exec_secs: row.max_exec_secs as u32,
        php_memory_mb: row.php_memory_mb as u32,
        redis: row.redis_enc.is_some(),
        staging_of: staging_of.map(|x| x.0),
        stagings: stagings.into_iter().map(|x| x.0).collect(),
        folder: folder.map(|x| x.0),
        primary_domain: doms.first().map(|d| d.0.clone()).unwrap_or_default(),
        domains: doms.into_iter().map(|(domain, primary)| DomainView { domain, primary }).collect(),
        created_at: row.created_at,
        ssl: row.ssl,
        cert_expires_at: row.cert_expires_at,
        app,
        limits: match row.limits_json.as_deref() {
            Some(j) => serde_json::from_str(j).map_err(|_| ApiError::internal("bad limits in db"))?,
            None => ResourceLimits::default_for(kind),
        },
    };
    Ok((row.id, view))
}

pub(crate) fn spec_of(v: &SiteView) -> SiteSpec {
    SiteSpec {
        name: v.name.clone(),
        kind: v.kind,
        domains: v.domains.iter().map(|d| d.domain.clone()).collect(),
        www_redirect: v.www_redirect,
        php: v.php,
        upload_mb: v.upload_mb,
        max_exec_secs: v.max_exec_secs, php_memory_mb: v.php_memory_mb,
        ssl: v.ssl,
        app: v.app.clone(),
        limits: Some(v.limits.clone()),
        container: None,
    }
}

/// Check that no other site uses any host of `spec` (including www aliases).
pub(crate) async fn check_domains_free(st: &AppState, spec: &SiteSpec) -> ApiResult<()> {
    if let Some(panel) = crate::routes::settings::panel_domain(st).await {
        for h in spec.all_hosts() {
            if h == panel {
                return Err(ApiError::bad_request(format!("{h} is used by the panel. Change it in Settings first.")));
            }
        }
    }
    if let Some((h, n)) = crate::routes::containers::domain_owner(st, &spec.name, &spec.all_hosts()).await? {
        return Err(ApiError::bad_request(format!("{h} is already used by project {n}.")));
    }
    let names: Vec<(String,)> = sqlx::query_as("SELECT name FROM sites WHERE name != ?").bind(&spec.name).fetch_all(&st.db).await?;
    for (n,) in names {
        let (_, other) = load(st, &n).await?;
        let other_hosts = spec_of(&other).all_hosts();
        for h in spec.all_hosts() {
            if other_hosts.contains(&h) {
                return Err(ApiError::bad_request(format!("{h} is already used by project {n}.")));
            }
        }
    }
    Ok(())
}

pub(crate) async fn apply(st: &AppState, spec: &SiteSpec) -> ApiResult<()> {
    call_api(&st.cfg.agent_socket, &AgentCommand::ApplySite { spec: spec.clone() }).await.map(|_| ())
}

pub async fn list(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<Vec<SiteView>>> {
    let names: Vec<(String,)> = sqlx::query_as("SELECT name FROM sites ORDER BY created_at DESC").fetch_all(&st.db).await?;
    let mut out = Vec::new();
    for (n,) in names {
        out.push(load(&st, &n).await?.1);
    }
    Ok(Json(out))
}

pub async fn get(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>) -> ApiResult<Json<SiteView>> {
    Ok(Json(load(&st, &name).await?.1))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateReq {
    pub name: String,
    /// The title as typed ("My Telegram Bot"); `name` is the short identifier.
    #[serde(default)]
    pub display_name: Option<String>,
    pub kind: SiteKind,
    /// For a bot: Telegram or Discord (a label only).
    #[serde(default)]
    pub bot_platform: Option<BotPlatform>,
    #[serde(default)]
    pub domain: String,
    /// Use a free temporary address (`<name>.<server-ip>.sslip.io`) instead of `domain`.
    #[serde(default)]
    pub temp_domain: bool,
    #[serde(default = "yes")]
    pub www_redirect: bool,
    pub php: Option<PhpVersion>,
    pub app: Option<AppReq>,
    /// Folder to put it in (by name).
    #[serde(default)]
    pub folder: Option<String>,
}
fn yes() -> bool { true }

/// App settings the user picks. Ports are chosen by the panel.
#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct AppReq {
    pub node: Option<NodeVersion>,
    #[serde(default)]
    pub install_cmd: String,
    #[serde(default)]
    pub build_cmd: String,
    pub start_cmd: String,
    #[serde(default = "root_path")]
    pub health_path: String,
    /// Optional background worker command (for example `./app queue:work`).
    #[serde(default)]
    pub worker_cmd: String,
    /// Optional scheduler command (for example `./app schedule:work`).
    #[serde(default)]
    pub scheduler_cmd: String,
}
fn root_path() -> String { "/".into() }

impl AppReq {
    pub fn into_spec(self, port_a: u16, port_b: u16, active: Slot) -> AppSpec {
        AppSpec {
            node: self.node,
            install_cmd: self.install_cmd.trim().to_string(),
            build_cmd: self.build_cmd.trim().to_string(),
            start_cmd: self.start_cmd.trim().to_string(),
            port_a,
            port_b,
            health_path: self.health_path.trim().to_string(),
            worker_cmd: self.worker_cmd.trim().to_string(),
            scheduler_cmd: self.scheduler_cmd.trim().to_string(),
            active,
        }
    }
}

/// Two free ports for a new app (20000-29999).
async fn free_ports(st: &AppState) -> ApiResult<(u16, u16)> {
    let rows: Vec<(String,)> = sqlx::query_as("SELECT app_json FROM sites WHERE app_json IS NOT NULL").fetch_all(&st.db).await?;
    let mut used = std::collections::HashSet::new();
    for (j,) in rows {
        if let Ok(a) = serde_json::from_str::<AppSpec>(&j) {
            used.insert(a.port_a);
            used.insert(a.port_b);
        }
    }
    let free: Vec<u16> = (nanopanel_core::app::PORT_MIN..=nanopanel_core::app::PORT_MAX)
        .filter(|p| !used.contains(p) && std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok())
        .take(2)
        .collect();
    match free[..] {
        [a, b] => Ok((a, b)),
        _ => Err(ApiError::bad_request("No free app ports are left.")),
    }
}

pub(crate) async fn save_app(st: &AppState, id: i64, app: &Option<AppSpec>) -> ApiResult<()> {
    sqlx::query("UPDATE sites SET app_json = ?, updated_at = ? WHERE id = ?")
        .bind(app.as_ref().map(|a| serde_json::to_string(a).unwrap()))
        .bind(now())
        .bind(id)
        .execute(&st.db)
        .await?;
    Ok(())
}

pub async fn create(State(st): State<AppState>, user: AuthUser, Json(req): Json<CreateReq>) -> ApiResult<Json<SiteView>> {
    let folder_id = crate::routes::folders::resolve(&st, req.folder.as_deref()).await?;
    let display_name = req.display_name.as_deref().map(str::trim).unwrap_or("").to_string();
    if !display_name.is_empty() {
        site::display_name(&display_name)?;
    }
    let temp = req.temp_domain && req.kind.is_web();
    let domain = if temp { temp_domain(&st, req.name.trim()).await? } else { req.domain.trim().to_lowercase() };
    let app = match (req.kind.is_app(), req.app) {
        (true, Some(a)) => {
            let (pa, pb) = free_ports(&st).await?;
            Some(a.into_spec(pa, pb, Slot::A))
        }
        (true, None) => return Err(ApiError::bad_request("App settings are missing.")),
        (false, _) => None,
    };
    let spec = SiteSpec {
        name: req.name.trim().to_string(),
        kind: req.kind,
        domains: if req.kind.is_web() { vec![domain] } else { vec![] },
        // www.<name>.<ip>.sslip.io is of no use
        www_redirect: req.www_redirect && req.kind.is_web() && !temp,
        php: if req.kind.is_php() { Some(req.php.unwrap_or(PhpVersion::Php83)) } else { None },
        upload_mb: 64,
        max_exec_secs: if req.kind.is_php() { 120 } else { 60 }, php_memory_mb: 256,
        ssl: false,
        app,
        limits: Some(ResourceLimits::default_for(req.kind)),
        container: None,
    };
    spec.validate()?;
    if spec.kind.is_app() {
        crate::routes::limits::check_capacity(&st, &spec.name, spec.limits.as_ref().unwrap()).await?;
    }
    if crate::routes::containers::name_taken(&st, &spec.name).await? {
        return Err(ApiError::bad_request("A project with this name already exists.").hint("Pick another name."));
    }
    check_domains_free(&st, &spec).await?;

    apply(&st, &spec).await.inspect_err(|e| {
        let st = st.clone();
        let (u, ip, n, m) = (user.username.clone(), user.ip.clone(), spec.name.clone(), e.message.clone());
        tokio::spawn(async move {
            audit::record(&st.db, Entry { actor: &u, action: "site.create", target: &n, ip: &ip, ok: false, detail: &m }).await;
        });
    })?;

    let t = now();
    let mut tx = st.db.begin().await?;
    let id = sqlx::query("INSERT INTO sites (name, display_name, kind, bot_platform, php_version, www_redirect, upload_mb, max_exec_secs, created_at, updated_at, app_json, limits_json, folder_id) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)")
        .bind(&spec.name)
        .bind(&display_name)
        .bind(kind_str(spec.kind))
        .bind(if spec.kind == SiteKind::Bot { req.bot_platform.map(BotPlatform::as_str).unwrap_or("") } else { "" })
        .bind(php_str(spec.php))
        .bind(spec.www_redirect)
        .bind(spec.upload_mb as i64)
        .bind(spec.max_exec_secs as i64)
        .bind(t)
        .bind(t)
        .bind(spec.app.as_ref().map(|a| serde_json::to_string(a).unwrap()))
        .bind(spec.limits.as_ref().map(|l| serde_json::to_string(l).unwrap()))
        .bind(folder_id)
        .execute(&mut *tx)
        .await?
        .last_insert_rowid();
    if spec.kind.is_web() {
        sqlx::query("INSERT INTO domains (site_id, domain, is_primary, created_at) VALUES (?,?,1,?)")
            .bind(id)
            .bind(spec.primary())
            .bind(t)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "site.create", target: &spec.name, ip: &user.ip, ok: true, detail: &format!("{} {}", spec.kind.label(), spec.primary()) }).await;
    if temp {
        crate::routes::ssl::auto_cert_for_temp_domain(&st, &spec.name, &user.username);
    }
    Ok(Json(load(&st, &spec.name).await?.1))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsReq {
    pub www_redirect: bool,
    pub php: Option<PhpVersion>,
    /// Upload limit (Nginx and PHP), MB.
    #[serde(default)]
    pub upload_mb: Option<u32>,
    #[serde(default)]
    pub max_exec_secs: Option<u32>,
    #[serde(default)]
    pub php_memory_mb: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TitleReq {
    pub display_name: String,
}

/// Rename the title shown in the panel. The identifier (Linux user, folder,
/// services) stays as it is.
pub async fn set_title(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(req): Json<TitleReq>) -> ApiResult<Json<SiteView>> {
    let (id, _) = load(&st, &name).await?;
    let title = req.display_name.trim().to_string();
    site::display_name(&title)?;
    sqlx::query("UPDATE sites SET display_name = ?, updated_at = ? WHERE id = ?").bind(&title).bind(now()).bind(id).execute(&st.db).await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "site.rename", target: &name, ip: &user.ip, ok: true, detail: &title }).await;
    Ok(Json(load(&st, &name).await?.1))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BotPlatformReq {
    pub bot_platform: Option<BotPlatform>,
}

/// Change which platform a bot is labelled as. Nothing on the server changes.
pub async fn set_bot_platform(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(req): Json<BotPlatformReq>) -> ApiResult<Json<SiteView>> {
    let (id, v) = load(&st, &name).await?;
    if v.kind != SiteKind::Bot {
        return Err(ApiError::bad_request("only a bot has a platform"));
    }
    let p = req.bot_platform.map(BotPlatform::as_str).unwrap_or("");
    sqlx::query("UPDATE sites SET bot_platform = ?, updated_at = ? WHERE id = ?").bind(p).bind(now()).bind(id).execute(&st.db).await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "site.bot_platform", target: &name, ip: &user.ip, ok: true, detail: p }).await;
    Ok(Json(load(&st, &name).await?.1))
}

pub async fn update_settings(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(req): Json<SettingsReq>) -> ApiResult<Json<SiteView>> {
    let (id, v) = load(&st, &name).await?;
    let mut spec = spec_of(&v);
    spec.www_redirect = req.www_redirect;
    if spec.kind.is_php() {
        spec.php = Some(req.php.ok_or_else(|| ApiError::bad_request("choose a PHP version"))?);
        if let Some(m) = req.php_memory_mb {
            spec.php_memory_mb = m;
        }
    }
    if let Some(u) = req.upload_mb {
        spec.upload_mb = u;
    }
    if let Some(t) = req.max_exec_secs {
        spec.max_exec_secs = t;
    }
    spec.validate()?;
    check_domains_free(&st, &spec).await?;
    apply(&st, &spec).await?;
    sqlx::query("UPDATE sites SET www_redirect = ?, php_version = ?, upload_mb = ?, max_exec_secs = ?, php_memory_mb = ?, updated_at = ? WHERE id = ?")
        .bind(spec.www_redirect)
        .bind(php_str(spec.php))
        .bind(spec.upload_mb as i64)
        .bind(spec.max_exec_secs as i64)
        .bind(spec.php_memory_mb as i64)
        .bind(now())
        .bind(id)
        .execute(&st.db)
        .await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "site.settings", target: &name, ip: &user.ip, ok: true, detail: &format!("www_redirect={} php={:?} upload={}MB exec={}s memory={}MB", spec.www_redirect, php_str(spec.php), spec.upload_mb, spec.max_exec_secs, spec.php_memory_mb) }).await;
    if spec.ssl {
        crate::routes::ssl::refresh_cert_in_background(&st, &name, &user.username);
    }
    Ok(Json(load(&st, &name).await?.1))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DomainReq {
    pub domain: String,
}

/// Free temporary addresses: sslip.io answers `<anything>.<a-b-c-d>.sslip.io`
/// with the IPv4 address a.b.c.d, so no DNS record is needed.
pub const TEMP_DOMAIN_SUFFIX: &str = ".sslip.io";

pub fn is_temp_domain(d: &str) -> bool {
    d.ends_with(TEMP_DOMAIN_SUFFIX)
}

/// `<name>.<server ip with dashes>.sslip.io` for a project.
pub(crate) async fn temp_domain(st: &AppState, name: &str) -> ApiResult<String> {
    let ip = server_ips(st)
        .await
        .into_iter()
        .find_map(|ip| match ip {
            std::net::IpAddr::V4(v) if !v.is_private() && !v.is_loopback() && !v.is_unspecified() && !v.is_link_local() => Some(v),
            _ => None,
        })
        .ok_or_else(|| {
            ApiError::bad_request("The server's public IPv4 address is not known, so a temporary domain cannot be made.")
                .hint("Use your own domain, or set public_ips in /etc/nanopanel/config.toml.")
        })?;
    Ok(format!("{name}.{}{TEMP_DOMAIN_SUFFIX}", ip.to_string().replace('.', "-")))
}

/// Give a project its temporary sslip.io domain (from the Domains tab).
pub async fn add_temp_domain(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>) -> ApiResult<Json<SiteView>> {
    let (_, v) = load(&st, &name).await?;
    if !v.kind.is_web() {
        return Err(ApiError::bad_request("A bot has no domains."));
    }
    if v.domains.iter().any(|d| is_temp_domain(&d.domain)) {
        return Err(ApiError::bad_request("This project already has a temporary domain."));
    }
    let d = temp_domain(&st, &name).await?;
    let view = add_domain_now(&st, &user, &name, d).await?;
    // an HTTPS site gets its certificate expanded by add_domain_now
    if !view.ssl {
        crate::routes::ssl::auto_cert_for_temp_domain(&st, &name, &user.username);
    }
    Ok(view)
}

pub async fn add_domain(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(req): Json<DomainReq>) -> ApiResult<Json<SiteView>> {
    add_domain_now(&st, &user, &name, req.domain.trim().to_lowercase()).await
}

async fn add_domain_now(st: &AppState, user: &AuthUser, name: &str, d: String) -> ApiResult<Json<SiteView>> {
    let (st, name) = (st.clone(), name.to_string());
    let (id, v) = load(&st, &name).await?;
    if !v.kind.is_web() {
        return Err(ApiError::bad_request("A bot has no domains."));
    }
    nanopanel_core::validate::domain(&d)?;
    let mut spec = spec_of(&v);
    if spec.all_hosts().contains(&d) {
        return Err(ApiError::bad_request(format!("{d} is already on this project.")));
    }
    spec.domains.push(d.clone());
    spec.validate()?;
    check_domains_free(&st, &spec).await?;
    apply(&st, &spec).await?;
    sqlx::query("INSERT INTO domains (site_id, domain, is_primary, created_at) VALUES (?,?,0,?)")
        .bind(id)
        .bind(&d)
        .bind(now())
        .execute(&st.db)
        .await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "domain.add", target: &d, ip: &user.ip, ok: true, detail: &name }).await;
    if spec.ssl {
        crate::routes::ssl::refresh_cert_in_background(&st, &name, &user.username);
    }
    Ok(Json(load(&st, &name).await?.1))
}

pub async fn remove_domain(State(st): State<AppState>, user: AuthUser, Path((name, domain)): Path<(String, String)>) -> ApiResult<Json<SiteView>> {
    let (id, v) = load(&st, &name).await?;
    v.domains.iter().find(|x| x.domain == domain).ok_or_else(ApiError::not_found)?;
    if v.domains.len() == 1 {
        return Err(ApiError::bad_request("A project needs at least one domain.").hint("Add another domain (or a temporary one) first, then remove this one."));
    }
    // removing the primary: the next domain takes its place
    let mut spec = spec_of(&v);
    spec.domains.retain(|x| *x != domain);
    spec.validate()?;
    apply(&st, &spec).await?;
    let mut tx = st.db.begin().await?;
    sqlx::query("DELETE FROM domains WHERE site_id = ? AND domain = ?").bind(id).bind(&domain).execute(&mut *tx).await?;
    sqlx::query("UPDATE domains SET is_primary = (domain = ?) WHERE site_id = ?").bind(spec.primary()).bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "domain.remove", target: &domain, ip: &user.ip, ok: true, detail: &name }).await;
    if spec.ssl {
        crate::routes::ssl::refresh_cert_in_background(&st, &name, &user.username);
    }
    Ok(Json(load(&st, &name).await?.1))
}

pub async fn make_primary(State(st): State<AppState>, user: AuthUser, Path((name, domain)): Path<(String, String)>) -> ApiResult<Json<SiteView>> {
    let (id, v) = load(&st, &name).await?;
    if !v.domains.iter().any(|x| x.domain == domain) {
        return Err(ApiError::not_found());
    }
    let mut spec = spec_of(&v);
    spec.domains.retain(|x| *x != domain);
    spec.domains.insert(0, domain.clone());
    spec.validate()?;
    check_domains_free(&st, &spec).await?;
    apply(&st, &spec).await?;
    let mut tx = st.db.begin().await?;
    sqlx::query("UPDATE domains SET is_primary = (domain = ?) WHERE site_id = ?").bind(&domain).bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "domain.primary", target: &domain, ip: &user.ip, ok: true, detail: &name }).await;
    if spec.ssl {
        crate::routes::ssl::refresh_cert_in_background(&st, &name, &user.username);
    }
    Ok(Json(load(&st, &name).await?.1))
}

#[derive(Serialize)]
pub struct DnsResp {
    pub server_ips: Vec<std::net::IpAddr>,
    pub hosts: Vec<netinfo::DnsResult>,
}

pub async fn server_ips(st: &AppState) -> Vec<std::net::IpAddr> {
    if !st.cfg.public_ips.is_empty() {
        return st.cfg.public_ips.clone();
    }
    let local = netinfo::local_public_ips();
    let discovered = netinfo::discover_public_ips().await;
    netinfo::combine_server_ips(&[], &local, &discovered)
}

/// Look up each host. A host whose addresses are not this server's (a proxy
/// such as Cloudflare, or a wrong record) gets a real test request: the agent
/// writes a one-time file that every site serves, and the panel fetches it
/// through the domain. Only this server can answer with that token.
pub(crate) async fn check_hosts(st: &AppState, hosts: &[String], ips: &[std::net::IpAddr]) -> Vec<netinfo::DnsResult> {
    let mut out = Vec::new();
    for h in hosts {
        out.push(netinfo::check(&st.http, h, ips).await);
    }
    if out.iter().all(|r| r.points_here || r.addresses.is_empty()) {
        return out;
    }
    let token = match call_api(&st.cfg.agent_socket, &AgentCommand::WriteDnsProbe).await {
        Ok(AgentResponse::Done { message }) => message,
        _ => return out,
    };
    for r in out.iter_mut().filter(|r| !r.points_here && !r.addresses.is_empty()) {
        r.reached = netinfo::probe_url(&st.http, &format!("http://{}{}", r.host, netinfo::probe_path(&token)), &token).await;
    }
    out
}

pub async fn dns(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>) -> ApiResult<Json<DnsResp>> {
    let (_, v) = load(&st, &name).await?;
    let ips = server_ips(&st).await;
    let hosts = check_hosts(&st, &spec_of(&v).all_hosts(), &ips).await;
    Ok(Json(DnsResp { server_ips: ips, hosts }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteReq {
    pub confirm: String,
}

/// Remove a project on the server. "Already gone" counts as done: a delete
/// whose browser request was cut off still finished on the server, and the
/// panel's record must be removable afterwards (found on the real VPS: a
/// compose project stuck with "site not found" on every delete).
pub(crate) async fn remove_on_server(st: &AppState, name: &str) -> ApiResult<&'static str> {
    match call_api(&st.cfg.agent_socket, &AgentCommand::RemoveSite { name: name.to_string() }).await {
        Ok(_) => Ok("removed from the server"),
        Err(e) if e.message == "site not found" => Ok("was already gone from the server"),
        Err(e) => Err(e),
    }
}

pub async fn delete(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(req): Json<DeleteReq>) -> ApiResult<Json<serde_json::Value>> {
    let (id, _) = load(&st, &name).await?;
    if req.confirm != name {
        return Err(ApiError::bad_request("Type the project name to confirm."));
    }
    // Finish even when the browser leaves mid-delete (it can take a while):
    // a dropped request would remove the project on the server but keep the
    // panel's record.
    tokio::spawn(delete_now(st, user, name, id)).await.map_err(|_| ApiError::internal("the delete stopped unexpectedly"))?
}

async fn delete_now(st: AppState, user: AuthUser, name: String, id: i64) -> ApiResult<Json<serde_json::Value>> {
    let r = remove_on_server(&st, &name).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "site.delete", target: &name, ip: &user.ip, ok: r.is_ok(), detail: r.as_ref().map(|d| *d).unwrap_or_else(|e| e.message.as_str()) }).await;
    r?;
    sqlx::query("UPDATE standalone_databases SET connected_site = NULL WHERE connected_site = ?").bind(&name).execute(&st.db).await?;
    sqlx::query("DELETE FROM sites WHERE id = ?").bind(id).execute(&st.db).await?;
    sqlx::query("DELETE FROM metrics WHERE site_id = ?").bind(id).execute(&st.db).await?;
    sqlx::query("DELETE FROM metrics_hourly WHERE site_id = ?").bind(id).execute(&st.db).await?;
    sqlx::query("DELETE FROM traffic_daily WHERE project_id = ?").bind(id).execute(&st.db).await?;
    sqlx::query("DELETE FROM traffic_limits WHERE project_id = ?").bind(id).execute(&st.db).await?;
    crate::routes::backups::forget(&st, &name).await;
    telegram::alert(&st, format!("Project {name} was deleted by {}. A backup was taken first.", user.username));
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn backups(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>) -> ApiResult<Json<Vec<BackupInfo>>> {
    crate::routes::backups::target(&st, &name).await?;
    match call_api(&st.cfg.agent_socket, &AgentCommand::ListBackups { name }).await? {
        AgentResponse::Backups { backups } => Ok(Json(backups)),
        _ => Err(ApiError::internal("unexpected agent answer")),
    }
}

pub async fn create_backup(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>) -> ApiResult<Json<BackupInfo>> {
    crate::routes::backups::target(&st, &name).await?;
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::CreateBackup { name: name.clone(), reason: BackupReason::Manual }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "backup.create", target: &name, ip: &user.ip, ok: r.is_ok(), detail: "" }).await;
    match r {
        Ok(AgentResponse::Backup { backup }) => Ok(Json(backup)),
        Ok(_) => Err(ApiError::internal("unexpected agent answer")),
        Err(e) => {
            telegram::alert(&st, format!("Backup of {name} failed: {}", e.message));
            Err(e)
        }
    }
}

pub async fn restore_backup(State(st): State<AppState>, user: AuthUser, Path((name, file)): Path<(String, String)>) -> ApiResult<Json<serde_json::Value>> {
    crate::routes::backups::target(&st, &name).await?;
    site::backup_file_name(&file, &name).map_err(|_| ApiError::not_found())?;
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::RestoreBackup { name: name.clone(), file: file.clone() }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "backup.restore", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &file }).await;
    let msg = match r? {
        AgentResponse::Done { message } => message,
        _ => String::new(),
    };
    telegram::alert(&st, format!("Project {name} was restored from {file}."));
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

pub async fn delete_backup(State(st): State<AppState>, user: AuthUser, Path((name, file)): Path<(String, String)>) -> ApiResult<Json<serde_json::Value>> {
    crate::routes::backups::target(&st, &name).await?;
    site::backup_file_name(&file, &name).map_err(|_| ApiError::not_found())?;
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::DeleteBackup { name: name.clone(), file: file.clone() }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "backup.delete", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &file }).await;
    r?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Serialize)]
pub struct WebStackResp {
    pub agent_ok: bool,
    pub stack: Option<WebStack>,
    pub server_ips: Vec<std::net::IpAddr>,
}

pub async fn webstack(State(st): State<AppState>, _u: AuthUser) -> Json<WebStackResp> {
    let stack = match crate::agent_client::call(&st.cfg.agent_socket, &AgentCommand::WebStackStatus).await {
        Ok(AgentResponse::WebStack { stack }) => Some(stack),
        _ => None,
    };
    Json(WebStackResp { agent_ok: stack.is_some(), stack, server_ips: server_ips(&st).await })
}
