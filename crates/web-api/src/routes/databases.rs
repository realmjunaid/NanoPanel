//! MariaDB: server status and install, databases per project (create, password,
//! tables, export, import, delete) and the WordPress installer and tools.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;
use nanopanel_core::db::{self as cdb, DbServer, TableInfo, WpAction};
use nanopanel_core::protocol::{AgentCommand, AgentResponse};
use nanopanel_core::site::SiteKind;
use serde::{Deserialize, Serialize};

use crate::agent_client::call_api;
use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::routes::apps::save_upload;
use crate::routes::sites;
use crate::state::AppState;

pub const MAX_IMPORT: u64 = 2 * 1024 * 1024 * 1024;
const MAX_PER_SITE: i64 = 20;

fn unexpected() -> ApiError {
    ApiError::internal("unexpected agent answer")
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// 24 letters and digits.
pub(crate) fn gen_password() -> String {
    use rand::Rng;
    const SET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    let mut r = rand::rngs::OsRng;
    (0..24).map(|_| SET[r.gen_range(0..SET.len())] as char).collect()
}

fn done_msg(r: AgentResponse) -> String {
    match r {
        AgentResponse::Done { message } => message,
        _ => String::new(),
    }
}

#[derive(Serialize)]
pub struct DbView {
    /// The owning project, or `sa` for a database made on the Databases page.
    pub site: String,
    pub standalone: bool,
    /// The project a standalone database is connected to.
    pub connected_to: Option<String>,
    pub name: String,
    /// `mysql` (MariaDB) or `postgres`.
    pub engine: &'static str,
    /// Same as the database name.
    pub user: String,
    pub size_bytes: u64,
    pub tables: u64,
    pub created_at: i64,
}

// ---- server ----

pub async fn server(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<DbServer>> {
    match call_api(&st.cfg.agent_socket, &AgentCommand::DbServerStatus).await? {
        AgentResponse::DbServer { server } => Ok(Json(server)),
        _ => Err(unexpected()),
    }
}

pub async fn install_server(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<serde_json::Value>> {
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::InstallMariadb).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "mariadb.install", target: "mariadb", ip: &user.ip, ok: r.is_ok(), detail: "" }).await;
    Ok(Json(serde_json::json!({ "ok": true, "message": done_msg(r?) })))
}

pub async fn pg_server(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<DbServer>> {
    match call_api(&st.cfg.agent_socket, &AgentCommand::PgServerStatus).await? {
        AgentResponse::DbServer { server } => Ok(Json(server)),
        _ => Err(unexpected()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PgInstallReq {
    /// A major version from the status's `versions`; omitted: the release's own.
    pub version: Option<u32>,
}

pub async fn pg_install(State(st): State<AppState>, user: AuthUser, body: axum::body::Bytes) -> ApiResult<Json<serde_json::Value>> {
    let req: PgInstallReq = if body.iter().all(u8::is_ascii_whitespace) {
        PgInstallReq { version: None }
    } else {
        serde_json::from_slice(&body).map_err(|e| ApiError::bad_request(format!("bad request: {e}")))?
    };
    let cmd = match req.version {
        Some(version) => AgentCommand::InstallPostgresVersion { version },
        None => AgentCommand::InstallPostgres,
    };
    let r = call_api(&st.cfg.agent_socket, &cmd).await;
    let detail = req.version.map(|v| format!("version {v}")).unwrap_or_default();
    audit::record(&st.db, Entry { actor: &user.username, action: "postgres.install", target: "postgresql", ip: &user.ip, ok: r.is_ok(), detail: &detail }).await;
    Ok(Json(serde_json::json!({ "ok": true, "message": done_msg(r?) })))
}

pub async fn pg_install_client(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<serde_json::Value>> {
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::InstallPgClient).await;
    let detail = r.as_ref().err().map(|e| e.message.clone()).unwrap_or_default();
    audit::record(&st.db, Entry { actor: &user.username, action: "postgres.client_install", target: "postgresql", ip: &user.ip, ok: r.is_ok(), detail: &detail }).await;
    Ok(Json(serde_json::json!({ "ok": true, "message": done_msg(r?) })))
}

// ---- lists ----

async fn site_views(st: &AppState, site: &str, site_id: i64) -> ApiResult<Vec<DbView>> {
    let rows: Vec<(String, i64)> = sqlx::query_as("SELECT name, created_at FROM databases WHERE site_id = ? ORDER BY name").bind(site_id).fetch_all(&st.db).await?;
    if rows.is_empty() {
        return Ok(vec![]);
    }
    let live = match call_api(&st.cfg.agent_socket, &AgentCommand::ListDatabases { site: site.to_string() }).await {
        Ok(AgentResponse::Databases { dbs }) => dbs,
        _ => vec![],
    };
    Ok(rows
        .into_iter()
        .map(|(name, created_at)| {
            let info = live.iter().find(|d| d.name == name);
            DbView { site: site.to_string(), standalone: false, connected_to: None, engine: "mysql", user: name.clone(), size_bytes: info.map(|i| i.size_bytes).unwrap_or(0), tables: info.map(|i| i.tables).unwrap_or(0), name, created_at }
        })
        .collect())
}

pub async fn all(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<Vec<DbView>>> {
    let sites: Vec<(i64, String)> = sqlx::query_as("SELECT DISTINCT s.id, s.name FROM sites s JOIN databases d ON d.site_id = s.id ORDER BY s.name").fetch_all(&st.db).await?;
    let mut out = Vec::new();
    for (id, name) in sites {
        out.extend(site_views(&st, &name, id).await?);
    }
    out.extend(standalone_views(&st).await?);
    Ok(Json(out))
}

async fn standalone_views(st: &AppState) -> ApiResult<Vec<DbView>> {
    let rows: Vec<(String, Option<String>, i64, String)> = sqlx::query_as("SELECT name, connected_site, created_at, engine FROM standalone_databases ORDER BY name").fetch_all(&st.db).await?;
    if rows.is_empty() {
        return Ok(vec![]);
    }
    let mut mysql = Vec::new();
    let mut pg = Vec::new();
    if rows.iter().any(|r| r.3 == "mysql") {
        if let Ok(AgentResponse::Databases { dbs }) = call_api(&st.cfg.agent_socket, &AgentCommand::ListDatabases { site: cdb::STANDALONE.to_string() }).await {
            mysql = dbs;
        }
    }
    if rows.iter().any(|r| r.3 == "postgres") {
        if let Ok(AgentResponse::Databases { dbs }) = call_api(&st.cfg.agent_socket, &AgentCommand::PgList).await {
            pg = dbs;
        }
    }
    Ok(rows
        .into_iter()
        .map(|(name, connected_to, created_at, engine)| {
            let live = if engine == "postgres" { &pg } else { &mysql };
            let info = live.iter().find(|d| d.name == name);
            DbView {
                site: cdb::STANDALONE.to_string(),
                standalone: true,
                connected_to,
                engine: if engine == "postgres" { "postgres" } else { "mysql" },
                user: name.clone(),
                size_bytes: info.map(|i| i.size_bytes).unwrap_or(0),
                tables: info.map(|i| i.tables).unwrap_or(0),
                name,
                created_at,
            }
        })
        .collect())
}

pub async fn list(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>) -> ApiResult<Json<Vec<DbView>>> {
    let (id, _) = sites::load_pub(&st, &name).await?;
    Ok(Json(site_views(&st, &name, id).await?))
}

// ---- one database ----

/// The site id and stored password of a database that belongs to this project.
/// For a standalone database the id is 0 (no project row).
async fn owned(st: &AppState, site: &str, db: &str) -> ApiResult<(i64, String)> {
    if site == cdb::STANDALONE {
        cdb::db_name(site, db).map_err(|_| ApiError::not_found())?;
        let row: Option<(Vec<u8>,)> = sqlx::query_as("SELECT password_enc FROM standalone_databases WHERE name = ?").bind(db).fetch_optional(&st.db).await?;
        let (enc,) = row.ok_or_else(ApiError::not_found)?;
        return Ok((0, String::from_utf8(st.secrets.open(&enc)?).map_err(ApiError::internal)?));
    }
    let (id, _) = sites::load_pub(st, site).await?;
    cdb::db_name(site, db).map_err(|_| ApiError::not_found())?;
    let row: Option<(Vec<u8>,)> = sqlx::query_as("SELECT password_enc FROM databases WHERE site_id = ? AND name = ?").bind(id).bind(db).fetch_optional(&st.db).await?;
    let (enc,) = row.ok_or_else(ApiError::not_found)?;
    let pw = String::from_utf8(st.secrets.open(&enc)?).map_err(ApiError::internal)?;
    Ok((id, pw))
}

#[derive(Clone, Copy, PartialEq)]
enum Engine {
    Mysql,
    Postgres,
}

impl Engine {
    fn port(self) -> u16 {
        match self {
            Engine::Mysql => MYSQL_PORT,
            Engine::Postgres => PG_PORT,
        }
    }
    fn url(self, user: &str, password: &str, db: &str) -> String {
        match self {
            Engine::Mysql => mysql_url(user, password, db),
            Engine::Postgres => format!("postgresql://{user}:{password}@127.0.0.1:{PG_PORT}/{db}"),
        }
    }
}

/// The engine of a database: projects use MariaDB; standalone ones choose.
async fn engine_of(st: &AppState, site: &str, db: &str) -> ApiResult<Engine> {
    if site != cdb::STANDALONE {
        return Ok(Engine::Mysql);
    }
    let row: Option<(String,)> = sqlx::query_as("SELECT engine FROM standalone_databases WHERE name = ?").bind(db).fetch_optional(&st.db).await?;
    Ok(if row.is_some_and(|r| r.0 == "postgres") { Engine::Postgres } else { Engine::Mysql })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateReq {
    /// The part after `<site>_`.
    pub suffix: String,
}

#[derive(Serialize)]
pub struct Created {
    pub name: String,
    pub user: String,
    pub password: String,
    pub host: &'static str,
    pub port: u16,
    /// A ready connection string for apps (TCP on 127.0.0.1).
    pub url: String,
}

const MYSQL_PORT: u16 = 3306;
const PG_PORT: u16 = 5432;

pub(crate) fn mysql_url(user: &str, password: &str, db: &str) -> String {
    format!("mysql://{user}:{password}@127.0.0.1:{MYSQL_PORT}/{db}")
}

/// Create the database and its user; insert the row only after the agent succeeded.
async fn create_db(st: &AppState, actor: &str, ip: &str, site: &str, site_id: i64, name: &str) -> ApiResult<String> {
    cdb::db_name(site, name)?;
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM databases WHERE site_id = ?").bind(site_id).fetch_one(&st.db).await?;
    if count >= MAX_PER_SITE {
        return Err(ApiError::bad_request("This project already has 20 databases."));
    }
    let (taken,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM databases WHERE name = ?").bind(name).fetch_one(&st.db).await?;
    if taken > 0 {
        return Err(ApiError::bad_request("A database with this name already exists."));
    }
    let password = gen_password();
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::CreateDatabase { site: site.to_string(), db: name.to_string(), password: password.clone() }).await;
    audit::record(&st.db, Entry { actor, action: "db.create", target: site, ip, ok: r.is_ok(), detail: name }).await;
    r?;
    if let Err(e) = sqlx::query("INSERT INTO databases (site_id, name, password_enc, created_at) VALUES (?, ?, ?, ?)")
        .bind(site_id)
        .bind(name)
        .bind(st.secrets.seal(password.as_bytes()))
        .bind(now())
        .execute(&st.db)
        .await
    {
        let _ = call_api(&st.cfg.agent_socket, &AgentCommand::DropDatabase { site: site.to_string(), db: name.to_string() }).await;
        return Err(e.into());
    }
    Ok(password)
}

pub async fn create(State(st): State<AppState>, user: AuthUser, Path(site): Path<String>, Json(req): Json<CreateReq>) -> ApiResult<Json<Created>> {
    let (id, _) = sites::load_pub(&st, &site).await?;
    let name = format!("{site}_{}", req.suffix.trim());
    let password = create_db(&st, &user.username, &user.ip, &site, id, &name).await?;
    Ok(Json(Created { user: name.clone(), url: mysql_url(&name, &password, &name), name, password, host: "localhost", port: MYSQL_PORT }))
}

#[derive(Serialize)]
pub struct PasswordResp {
    pub password: String,
}

pub async fn reveal_password(State(st): State<AppState>, user: AuthUser, Path((site, db)): Path<(String, String)>) -> ApiResult<Json<PasswordResp>> {
    let (_, password) = owned(&st, &site, &db).await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "db.password.view", target: &site, ip: &user.ip, ok: true, detail: &db }).await;
    Ok(Json(PasswordResp { password }))
}

pub async fn reset_password(State(st): State<AppState>, user: AuthUser, Path((site, db)): Path<(String, String)>) -> ApiResult<Json<PasswordResp>> {
    let (id, old) = owned(&st, &site, &db).await?;
    let password = gen_password();
    let engine = engine_of(&st, &site, &db).await?;
    let cmd = match engine {
        Engine::Mysql => AgentCommand::SetDbPassword { site: site.clone(), db: db.clone(), password: password.clone() },
        Engine::Postgres => AgentCommand::PgSetPassword { db: db.clone(), password: password.clone() },
    };
    let r = call_api(&st.cfg.agent_socket, &cmd).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "db.password.reset", target: &site, ip: &user.ip, ok: r.is_ok(), detail: &db }).await;
    r?;
    let saved = if id == 0 {
        sqlx::query("UPDATE standalone_databases SET password_enc = ? WHERE name = ?").bind(st.secrets.seal(password.as_bytes())).bind(&db).execute(&st.db).await
    } else {
        sqlx::query("UPDATE databases SET password_enc = ? WHERE site_id = ? AND name = ?").bind(st.secrets.seal(password.as_bytes())).bind(id).bind(&db).execute(&st.db).await
    };
    if let Err(e) = saved {
        let revert = match engine {
            Engine::Mysql => AgentCommand::SetDbPassword { site: site.clone(), db: db.clone(), password: old },
            Engine::Postgres => AgentCommand::PgSetPassword { db: db.clone(), password: old },
        };
        let _ = call_api(&st.cfg.agent_socket, &revert).await;
        return Err(e.into());
    }
    if id == 0 {
        refresh_connection(&st, &db, &password).await;
    }
    Ok(Json(PasswordResp { password }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteReq {
    pub confirm: String,
}

pub async fn delete(State(st): State<AppState>, user: AuthUser, Path((site, db)): Path<(String, String)>, Json(req): Json<DeleteReq>) -> ApiResult<Json<serde_json::Value>> {
    let (id, _) = owned(&st, &site, &db).await?;
    if req.confirm != db {
        return Err(ApiError::bad_request("Type the database name to confirm."));
    }
    if id == 0 {
        let c: Option<(Option<String>,)> = sqlx::query_as("SELECT connected_site FROM standalone_databases WHERE name = ?").bind(&db).fetch_optional(&st.db).await?;
        if let Some(p) = c.and_then(|c| c.0) {
            return Err(ApiError::bad_request(format!("{db} is connected to {p}.")).hint("Disconnect it from the project first."));
        }
    }
    let cmd = match engine_of(&st, &site, &db).await? {
        Engine::Mysql => AgentCommand::DropDatabase { site: site.clone(), db: db.clone() },
        Engine::Postgres => AgentCommand::PgDrop { db: db.clone() },
    };
    let r = call_api(&st.cfg.agent_socket, &cmd).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "db.delete", target: &site, ip: &user.ip, ok: r.is_ok(), detail: &db }).await;
    let message = done_msg(r?);
    if id == 0 {
        sqlx::query("DELETE FROM standalone_databases WHERE name = ?").bind(&db).execute(&st.db).await?;
    } else {
        sqlx::query("DELETE FROM databases WHERE site_id = ? AND name = ?").bind(id).bind(&db).execute(&st.db).await?;
    }
    Ok(Json(serde_json::json!({ "ok": true, "message": message })))
}

pub async fn tables(State(st): State<AppState>, _u: AuthUser, Path((site, db)): Path<(String, String)>) -> ApiResult<Json<Vec<TableInfo>>> {
    owned(&st, &site, &db).await?;
    let cmd = match engine_of(&st, &site, &db).await? {
        Engine::Mysql => AgentCommand::DbTables { site, db },
        Engine::Postgres => AgentCommand::PgTables { db },
    };
    match call_api(&st.cfg.agent_socket, &cmd).await? {
        AgentResponse::Tables { tables } => Ok(Json(tables)),
        _ => Err(unexpected()),
    }
}

/// Dump to a .sql.gz and stream it. The file is unlinked once opened.
pub async fn export(State(st): State<AppState>, user: AuthUser, Path((site, db)): Path<(String, String)>) -> ApiResult<Response> {
    owned(&st, &site, &db).await?;
    let cmd = match engine_of(&st, &site, &db).await? {
        Engine::Mysql => AgentCommand::ExportDatabase { site: site.clone(), db: db.clone() },
        Engine::Postgres => AgentCommand::PgExport { db: db.clone() },
    };
    let r = call_api(&st.cfg.agent_socket, &cmd).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "db.export", target: &site, ip: &user.ip, ok: r.is_ok(), detail: &db }).await;
    let (file, size) = match r? {
        AgentResponse::File { file, size } => (file, size),
        _ => return Err(unexpected()),
    };
    if !file.starts_with("export-") || !file.ends_with(".sql.gz") || file.contains('/') {
        return Err(unexpected());
    }
    let path = st.cfg.uploads().join(&file);
    let f = tokio::fs::File::open(&path).await.map_err(ApiError::internal)?;
    let _ = tokio::fs::remove_file(&path).await;
    let stamp = now();
    let body = Body::from_stream(tokio_util::io::ReaderStream::new(f));
    Ok((
        [
            (header::CONTENT_TYPE, "application/gzip".to_string()),
            (header::CONTENT_LENGTH, size.to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{db}-{stamp}.sql.gz\"")),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        body,
    )
        .into_response())
}

/// Import a .sql or .sql.gz (raw request body). The agent dumps the database first.
pub async fn import(State(st): State<AppState>, user: AuthUser, Path((site, db)): Path<(String, String)>, body: Body) -> ApiResult<Json<serde_json::Value>> {
    let (_, password) = owned(&st, &site, &db).await?;
    let (id, mut guard, size) = save_upload(&st, body, "import", MAX_IMPORT, "The file is larger than 2 GB.").await?;
    if size == 0 {
        return Err(ApiError::bad_request("The file is empty."));
    }
    let cmd = match engine_of(&st, &site, &db).await? {
        Engine::Mysql => AgentCommand::ImportDatabase { site: site.clone(), db: db.clone(), password, upload: id },
        Engine::Postgres => AgentCommand::PgImport { db: db.clone(), password, upload: id },
    };
    let r = call_api(&st.cfg.agent_socket, &cmd).await;
    // the agent removes the upload either way
    guard.0 = None;
    audit::record(&st.db, Entry { actor: &user.username, action: "db.import", target: &site, ip: &user.ip, ok: r.is_ok(), detail: &format!("{db}, {:.1} MB", size as f64 / 1e6) }).await;
    Ok(Json(serde_json::json!({ "ok": true, "message": done_msg(r?) })))
}

// ---- databases made on the Databases page (not inside a project) ----

const MAX_STANDALONE: i64 = 50;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewStandalone {
    /// The part after `sa_`.
    pub name: String,
    /// `mysql` (default) or `postgres`.
    #[serde(default)]
    pub engine: Option<String>,
}

pub async fn create_standalone(State(st): State<AppState>, user: AuthUser, Json(req): Json<NewStandalone>) -> ApiResult<Json<Created>> {
    let engine = match req.engine.as_deref() {
        None | Some("mysql") => Engine::Mysql,
        Some("postgres") => Engine::Postgres,
        Some(_) => return Err(ApiError::bad_request("Engine must be mysql or postgres.")),
    };
    let name = format!("{}_{}", cdb::STANDALONE, req.name.trim());
    cdb::db_name(cdb::STANDALONE, &name)?;
    let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM standalone_databases").fetch_one(&st.db).await?;
    if count >= MAX_STANDALONE {
        return Err(ApiError::bad_request("There are already 50 databases."));
    }
    let (taken,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM standalone_databases WHERE name = ?").bind(&name).fetch_one(&st.db).await?;
    if taken > 0 {
        return Err(ApiError::bad_request("A database with this name already exists."));
    }
    let password = gen_password();
    let cmd = match engine {
        Engine::Mysql => AgentCommand::CreateDatabase { site: cdb::STANDALONE.to_string(), db: name.clone(), password: password.clone() },
        Engine::Postgres => AgentCommand::PgCreate { db: name.clone(), password: password.clone() },
    };
    let r = call_api(&st.cfg.agent_socket, &cmd).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "db.create", target: cdb::STANDALONE, ip: &user.ip, ok: r.is_ok(), detail: &name }).await;
    r?;
    if let Err(e) = sqlx::query("INSERT INTO standalone_databases (name, password_enc, created_at, engine) VALUES (?, ?, ?, ?)")
        .bind(&name)
        .bind(st.secrets.seal(password.as_bytes()))
        .bind(now())
        .bind(if engine == Engine::Postgres { "postgres" } else { "mysql" })
        .execute(&st.db)
        .await
    {
        let drop = match engine {
            Engine::Mysql => AgentCommand::DropDatabase { site: cdb::STANDALONE.to_string(), db: name.clone() },
            Engine::Postgres => AgentCommand::PgDrop { db: name.clone() },
        };
        let _ = call_api(&st.cfg.agent_socket, &drop).await;
        return Err(e.into());
    }
    Ok(Json(Created { user: name.clone(), url: engine.url(&name, &password, &name), name, password, host: "127.0.0.1", port: engine.port() }))
}

// the same actions as for a project's database, with the standalone owner
pub async fn sa_reveal(st: State<AppState>, u: AuthUser, Path(db): Path<String>) -> ApiResult<Json<PasswordResp>> {
    reveal_password(st, u, Path((cdb::STANDALONE.to_string(), db))).await
}
pub async fn sa_reset(st: State<AppState>, u: AuthUser, Path(db): Path<String>) -> ApiResult<Json<PasswordResp>> {
    reset_password(st, u, Path((cdb::STANDALONE.to_string(), db))).await
}
pub async fn sa_delete(st: State<AppState>, u: AuthUser, Path(db): Path<String>, req: Json<DeleteReq>) -> ApiResult<Json<serde_json::Value>> {
    delete(st, u, Path((cdb::STANDALONE.to_string(), db)), req).await
}
pub async fn sa_tables(st: State<AppState>, u: AuthUser, Path(db): Path<String>) -> ApiResult<Json<Vec<TableInfo>>> {
    tables(st, u, Path((cdb::STANDALONE.to_string(), db))).await
}
pub async fn sa_export(st: State<AppState>, u: AuthUser, Path(db): Path<String>) -> ApiResult<Response> {
    export(st, u, Path((cdb::STANDALONE.to_string(), db))).await
}
pub async fn sa_import(st: State<AppState>, u: AuthUser, Path(db): Path<String>, body: Body) -> ApiResult<Json<serde_json::Value>> {
    import(st, u, Path((cdb::STANDALONE.to_string(), db)), body).await
}

/// The variables a connected project gets.
const CONNECT_KEYS: [&str; 6] = ["DATABASE_URL", "DB_HOST", "DB_PORT", "DB_NAME", "DB_USER", "DB_PASSWORD"];

fn connection_vars(engine: Engine, db: &str, password: &str) -> Vec<(String, String)> {
    vec![
        ("DATABASE_URL".into(), engine.url(db, password, db)),
        ("DB_HOST".into(), "127.0.0.1".into()),
        ("DB_PORT".into(), engine.port().to_string()),
        ("DB_NAME".into(), db.into()),
        ("DB_USER".into(), db.into()),
        ("DB_PASSWORD".into(), password.into()),
    ]
}

async fn read_env(st: &AppState, project: &str) -> ApiResult<Vec<(String, String)>> {
    match call_api(&st.cfg.agent_socket, &AgentCommand::GetEnv { name: project.to_string() }).await? {
        AgentResponse::Env { vars } => Ok(vars),
        _ => Err(unexpected()),
    }
}

/// Replace the connection variables in the project's environment (None removes them). Restarts a running app.
async fn write_connection(st: &AppState, project: &str, vars: Option<Vec<(String, String)>>) -> ApiResult<String> {
    let mut env: Vec<(String, String)> = read_env(st, project).await?.into_iter().filter(|(k, _)| !CONNECT_KEYS.contains(&k.as_str())).collect();
    let mut vars = vars.unwrap_or_default();
    // Laravel for Rust picks the SQL dialect from the scheme: MariaDB is its own scheme
    if sites::load_pub(st, project).await.map(|(_, v)| v.kind == SiteKind::Rust).unwrap_or(false) {
        for (_, v) in vars.iter_mut().filter(|(k, _)| k == "DATABASE_URL") {
            if let Some(rest) = v.strip_prefix("mysql://") {
                *v = format!("mariadb://{rest}");
            }
        }
    }
    env.extend(vars);
    Ok(done_msg(call_api(&st.cfg.agent_socket, &AgentCommand::SetEnv { name: project.to_string(), vars: env }).await?))
}

/// After a password change: keep a connected project working.
async fn refresh_connection(st: &AppState, db: &str, password: &str) {
    let c: Option<(Option<String>,)> = sqlx::query_as("SELECT connected_site FROM standalone_databases WHERE name = ?").bind(db).fetch_optional(&st.db).await.ok().flatten();
    if let Some(project) = c.and_then(|c| c.0) {
        let Ok(engine) = engine_of(st, cdb::STANDALONE, db).await else {
            tracing::warn!("could not update the connection of {project}: the database engine could not be read");
            return;
        };
        if let Err(e) = write_connection(st, &project, Some(connection_vars(engine, db, password))).await {
            tracing::warn!("could not update the connection of {project}: {}", e.message);
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectReq {
    pub project: String,
}

/// Put the database's connection into a project's environment (Node.js, Python and bots).
pub async fn sa_connect(State(st): State<AppState>, user: AuthUser, Path(db): Path<String>, Json(req): Json<ConnectReq>) -> ApiResult<Json<serde_json::Value>> {
    let (_, password) = owned(&st, cdb::STANDALONE, &db).await?;
    let (_, project) = sites::load_pub(&st, &req.project).await?;
    if !project.kind.is_app() {
        return Err(ApiError::bad_request("Automatic connection works for Node.js, Python, Rust and bot projects.")
            .hint("For WordPress and Laravel, copy the connection details into the project's wp-config.php or .env."));
    }
    let current: Option<(Option<String>,)> = sqlx::query_as("SELECT connected_site FROM standalone_databases WHERE name = ?").bind(&db).fetch_optional(&st.db).await?;
    if let Some(p) = current.and_then(|c| c.0) {
        if p != req.project {
            return Err(ApiError::bad_request(format!("{db} is already connected to {p}.")).hint("Disconnect it there first."));
        }
    }
    let other: Option<(String,)> = sqlx::query_as("SELECT name FROM standalone_databases WHERE connected_site = ? AND name != ?").bind(&req.project).bind(&db).fetch_optional(&st.db).await?;
    if let Some((o,)) = other {
        return Err(ApiError::bad_request(format!("{} already uses {o}.", req.project)).hint("A project connects to one database at a time. Disconnect the other one first."));
    }
    let engine = engine_of(&st, cdb::STANDALONE, &db).await?;
    let r = write_connection(&st, &req.project, Some(connection_vars(engine, &db, &password))).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "db.connect", target: &req.project, ip: &user.ip, ok: r.is_ok(), detail: &db }).await;
    let message = r?;
    sqlx::query("UPDATE standalone_databases SET connected_site = ? WHERE name = ?").bind(&req.project).bind(&db).execute(&st.db).await?;
    Ok(Json(serde_json::json!({ "ok": true, "message": format!("{db} is connected to {}. {message}", req.project) })))
}

pub async fn sa_disconnect(State(st): State<AppState>, user: AuthUser, Path(db): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    owned(&st, cdb::STANDALONE, &db).await?;
    let current: Option<(Option<String>,)> = sqlx::query_as("SELECT connected_site FROM standalone_databases WHERE name = ?").bind(&db).fetch_optional(&st.db).await?;
    let Some(project) = current.and_then(|c| c.0) else {
        return Ok(Json(serde_json::json!({ "ok": true, "message": "It was not connected." })));
    };
    // the project may be gone already
    let r = match sites::load_pub(&st, &project).await {
        Ok(_) => write_connection(&st, &project, None).await,
        Err(_) => Ok(String::new()),
    };
    audit::record(&st.db, Entry { actor: &user.username, action: "db.disconnect", target: &project, ip: &user.ip, ok: r.is_ok(), detail: &db }).await;
    r?;
    sqlx::query("UPDATE standalone_databases SET connected_site = NULL WHERE name = ?").bind(&db).execute(&st.db).await?;
    Ok(Json(serde_json::json!({ "ok": true, "message": format!("{db} is disconnected from {project}.") })))
}

// ---- WordPress ----

async fn wp_site(st: &AppState, name: &str) -> ApiResult<(i64, sites::SiteView)> {
    let (id, v) = sites::load_pub(st, name).await?;
    if v.kind != SiteKind::Wordpress {
        return Err(ApiError::bad_request("This project is not a WordPress site."));
    }
    Ok((id, v))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WpInstallReq {
    pub title: String,
    pub admin_user: String,
    pub admin_email: String,
    pub admin_password: String,
}

pub async fn wp_install(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(req): Json<WpInstallReq>) -> ApiResult<Json<serde_json::Value>> {
    let (id, v) = wp_site(&st, &name).await?;
    cdb::wp_title(&req.title)?;
    cdb::wp_user(&req.admin_user)?;
    cdb::wp_password(&req.admin_password)?;
    let email = req.admin_email.trim().to_string();
    if email.len() > 200 || !email.contains('@') || email.starts_with('-') || email.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(ApiError::bad_request("Enter a valid admin email."));
    }
    let db = format!("{name}_wp");
    let password = match owned(&st, &name, &db).await {
        Ok((_, pw)) => pw,
        Err(_) => create_db(&st, &user.username, &user.ip, &name, id, &db).await?,
    };
    let scheme = if v.ssl { "https" } else { "http" };
    let url = format!("{scheme}://{}", v.primary_domain);
    let r = call_api(
        &st.cfg.agent_socket,
        &AgentCommand::InstallWordPress { name: name.clone(), db: db.clone(), password, url: url.clone(), title: req.title.trim().to_string(), admin_user: req.admin_user, admin_email: email, admin_password: req.admin_password },
    )
    .await;
    audit::record(&st.db, Entry { actor: &user.username, action: "wp.install", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &url }).await;
    Ok(Json(serde_json::json!({ "ok": true, "message": done_msg(r?), "url": url, "admin_url": format!("{url}/wp-admin/") })))
}

pub async fn wp_cli(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(action): Json<WpAction>) -> ApiResult<Json<serde_json::Value>> {
    wp_site(&st, &name).await?;
    action.validate()?;
    let detail = match &action {
        WpAction::Info => "info".to_string(),
        WpAction::SearchReplace { from, to, dry_run } => format!("search-replace {from} -> {to}{}", if *dry_run { " (dry run)" } else { "" }),
        WpAction::CoreUpdate => "core update".into(),
        WpAction::PluginUpdateAll => "plugin update --all".into(),
        // never the password
        WpAction::ResetPassword { user, .. } => format!("reset password of {user}"),
        WpAction::ListAdmins => "list admins".into(),
    };
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::WpCli { name: name.clone(), action: action.clone() }).await;
    if !matches!(action, WpAction::Info | WpAction::ListAdmins) {
        audit::record(&st.db, Entry { actor: &user.username, action: "wp.cli", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &detail }).await;
    }
    Ok(Json(serde_json::json!({ "ok": true, "message": done_msg(r?) })))
}

/// Administrator accounts of a WordPress site (for sign-in and password reset).
pub async fn wp_admins(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    wp_site(&st, &name).await?;
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::WpCli { name, action: WpAction::ListAdmins }).await?;
    let admins: Vec<String> = done_msg(r).lines().map(|l| l.trim().to_string()).filter(|l| cdb::wp_user(l).is_ok()).collect();
    Ok(Json(serde_json::json!({ "admins": admins })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WpLoginReq {
    pub user: String,
}

/// One-click sign-in to WP Admin: a random one-time token valid for 60
/// seconds; the site only stores its SHA-256.
pub async fn wp_login(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(req): Json<WpLoginReq>) -> ApiResult<Json<serde_json::Value>> {
    use sha2::Digest;
    let (_, v) = wp_site(&st, &name).await?;
    cdb::wp_user(&req.user)?;
    let token = crate::crypto::random_token(32);
    let token_hash = hex::encode(sha2::Sha256::digest(token.as_bytes()));
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::WpLogin { name: name.clone(), user: req.user.clone(), token_hash }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "wp.login", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &format!("as {}", req.user) }).await;
    r?;
    let scheme = if v.ssl { "https" } else { "http" };
    Ok(Json(serde_json::json!({ "url": format!("{scheme}://{}/?nanopanel_login={token}", v.primary_domain) })))
}

#[derive(Serialize)]
pub struct WpStatus {
    pub installed: bool,
    pub version: Option<String>,
    pub db: Option<String>,
}

pub async fn wp_status(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>) -> ApiResult<Json<WpStatus>> {
    wp_site(&st, &name).await?;
    let db = format!("{name}_wp");
    let has_db = owned(&st, &name, &db).await.is_ok();
    let db = has_db.then_some(db);
    match call_api(&st.cfg.agent_socket, &AgentCommand::WpCli { name, action: WpAction::Info }).await {
        Ok(r) => Ok(Json(WpStatus { installed: true, version: Some(done_msg(r).trim().to_string()), db })),
        Err(e) if e.message.contains("not installed") => Ok(Json(WpStatus { installed: false, version: None, db })),
        Err(e) => Err(e),
    }
}
