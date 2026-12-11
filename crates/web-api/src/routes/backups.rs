//! Backups: off-server storage settings, the encryption key, schedules per
//! project and for the panel itself, encrypted copies, restore from a remote
//! copy, restore tests, and the scheduler that runs it all.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;

use axum::extract::{Path, State};
use axum::response::Response;
use axum::Json;
use nanopanel_core::backup::{Frequency, RemoteDest, RemoteFile, RemoteKind, RemoteOp, S3Provider, Schedule, PANEL_DIR};
use nanopanel_core::protocol::{AgentCommand, AgentResponse, BackupInfo};
use nanopanel_core::site::{self, BackupReason};
use serde::{Deserialize, Serialize};

use crate::agent_client::call_api;
use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::db::now;
use crate::error::{ApiError, ApiResult};
use crate::routes::apps::UploadGuard;
use crate::routes::files;
use crate::state::AppState;
use crate::telegram;

/// Restore tests run when the newest one is older than this.
pub const VERIFY_EVERY: i64 = 7 * 86_400;

fn unexpected() -> ApiError {
    ApiError::internal("unexpected agent answer")
}

// ---------------- stored settings ----------------

#[derive(Serialize, Deserialize, Clone)]
struct Stored {
    kind: RemoteKind,
    prefix: String,
}

async fn get_enc(st: &AppState, key: &str) -> ApiResult<Option<Vec<u8>>> {
    let row: Option<(Option<Vec<u8>>,)> = sqlx::query_as("SELECT value_enc FROM settings WHERE key = ?").bind(key).fetch_optional(&st.db).await?;
    match row.and_then(|r| r.0) {
        Some(b) => Ok(Some(st.secrets.open(&b)?)),
        None => Ok(None),
    }
}

async fn put_enc(st: &AppState, key: &str, v: &[u8]) -> ApiResult<()> {
    sqlx::query("INSERT INTO settings (key, value_enc) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value_enc = excluded.value_enc")
        .bind(key)
        .bind(st.secrets.seal(v))
        .execute(&st.db)
        .await?;
    Ok(())
}

async fn get_plain(st: &AppState, key: &str) -> ApiResult<Option<String>> {
    let row: Option<(Option<String>,)> = sqlx::query_as("SELECT value FROM settings WHERE key = ?").bind(key).fetch_optional(&st.db).await?;
    Ok(row.and_then(|r| r.0))
}

async fn put_plain(st: &AppState, key: &str, v: &str) -> ApiResult<()> {
    sqlx::query("INSERT INTO settings (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value").bind(key).bind(v).execute(&st.db).await?;
    Ok(())
}

async fn stored(st: &AppState) -> ApiResult<Option<Stored>> {
    Ok(match get_enc(st, "backup_remote").await? {
        Some(b) => serde_json::from_slice(&b).ok(),
        None => None,
    })
}

/// (recipient, identity), made once and kept even when the storage is
/// removed, so older copies stay readable.
async fn keys(st: &AppState) -> ApiResult<Option<(String, String)>> {
    let r = get_plain(st, "backup_recipient").await?;
    let i = get_enc(st, "backup_identity").await?.and_then(|b| String::from_utf8(b).ok());
    Ok(r.zip(i))
}

async fn ensure_keys(st: &AppState) -> ApiResult<(String, String, bool)> {
    if let Some((r, i)) = keys(st).await? {
        return Ok((r, i, false));
    }
    use age::secrecy::ExposeSecret;
    let id = age::x25519::Identity::generate();
    let (r, i) = (id.to_public().to_string(), id.to_string().expose_secret().to_string());
    put_enc(st, "backup_identity", i.as_bytes()).await?;
    put_plain(st, "backup_recipient", &r).await?;
    put_plain(st, "backup_key_created", &now().to_string()).await?;
    Ok((r, i, true))
}

/// The configured destination, if any.
pub(crate) async fn dest(st: &AppState, with_identity: bool) -> ApiResult<Option<RemoteDest>> {
    let (Some(s), Some((recipient, identity))) = (stored(st).await?, keys(st).await?) else { return Ok(None) };
    Ok(Some(RemoteDest { kind: s.kind, prefix: s.prefix, recipient, identity: with_identity.then_some(identity) }))
}

async fn remote_call(st: &AppState, d: &RemoteDest, op: RemoteOp) -> ApiResult<AgentResponse> {
    call_api(&st.cfg.agent_socket, &AgentCommand::Remote { dest: d.clone(), op }).await
}

// ---------------- schedules and status ----------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Sched {
    pub frequency: Frequency,
    pub hour: u8,
    pub weekday: u8,
    pub keep_local: u32,
    pub keep_remote: u32,
    pub remote: bool,
}

impl Sched {
    fn site_default() -> Sched {
        Sched { frequency: Frequency::Off, hour: 3, weekday: 0, keep_local: 3, keep_remote: 14, remote: true }
    }
    fn panel_default() -> Sched {
        Sched { frequency: Frequency::Daily, hour: 2, weekday: 0, keep_local: 7, keep_remote: 30, remote: true }
    }
    fn schedule(&self) -> Schedule {
        Schedule { frequency: self.frequency, hour: self.hour, weekday: self.weekday }
    }
    fn validate(&self) -> ApiResult<()> {
        self.schedule().validate()?;
        if !(1..=100).contains(&self.keep_local) || !(1..=365).contains(&self.keep_remote) {
            return Err(ApiError::bad_request("Keep 1-100 copies on the server and 1-365 off the server."));
        }
        Ok(())
    }
}

#[derive(sqlx::FromRow)]
struct SchedRow {
    frequency: String,
    hour: i64,
    weekday: i64,
    keep_local: i64,
    keep_remote: i64,
    remote: bool,
}

fn freq(s: &str) -> Frequency {
    match s {
        "daily" => Frequency::Daily,
        "weekly" => Frequency::Weekly,
        _ => Frequency::Off,
    }
}

fn freq_str(f: Frequency) -> &'static str {
    match f {
        Frequency::Off => "off",
        Frequency::Daily => "daily",
        Frequency::Weekly => "weekly",
    }
}

/// What a project's backups belong to: a site or a container project.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Target {
    Site(i64),
    Container(i64),
}

impl Target {
    fn table(self) -> (&'static str, &'static str, i64) {
        match self {
            Target::Site(id) => ("backup_schedules", "site_id", id),
            Target::Container(id) => ("container_backup_schedules", "container_id", id),
        }
    }
}

/// Find a project by name (sites first, then container projects) and its
/// kind for the Backups page; 404 when there is neither.
pub(crate) async fn target(st: &AppState, name: &str) -> ApiResult<(Target, String)> {
    site::site_name(name).map_err(|_| ApiError::not_found())?;
    if let Some((id, kind)) = sqlx::query_as::<_, (i64, String)>("SELECT id, kind FROM sites WHERE name = ?").bind(name).fetch_optional(&st.db).await? {
        return Ok((Target::Site(id), kind));
    }
    match sqlx::query_as::<_, (i64, String, String)>("SELECT id, mode, template FROM containers WHERE name = ?").bind(name).fetch_optional(&st.db).await? {
        Some((id, mode, template)) => Ok((Target::Container(id), if template.is_empty() { mode } else { template })),
        None => Err(ApiError::not_found()),
    }
}

async fn site_sched(st: &AppState, site_id: i64) -> ApiResult<Sched> {
    sched_of(st, Target::Site(site_id)).await
}

async fn sched_of(st: &AppState, t: Target) -> ApiResult<Sched> {
    let (table, col, id) = t.table();
    let r: Option<SchedRow> = sqlx::query_as(&format!("SELECT frequency, hour, weekday, keep_local, keep_remote, remote FROM {table} WHERE {col} = ?")).bind(id).fetch_optional(&st.db).await?;
    Ok(r.map(|r| Sched { frequency: freq(&r.frequency), hour: r.hour as u8, weekday: r.weekday as u8, keep_local: r.keep_local as u32, keep_remote: r.keep_remote as u32, remote: r.remote }).unwrap_or_else(Sched::site_default))
}

async fn panel_sched(st: &AppState) -> ApiResult<Sched> {
    Ok(get_plain(st, "panel_backup").await?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_else(Sched::panel_default))
}

#[derive(Debug, Default, Clone, Serialize, sqlx::FromRow)]
pub struct Status {
    pub last_run_at: Option<i64>,
    pub last_ok: Option<bool>,
    pub last_error: Option<String>,
    pub last_file: Option<String>,
    pub last_remote_at: Option<i64>,
    pub verified_at: Option<i64>,
    pub verify_ok: Option<bool>,
    pub verify_message: Option<String>,
}

async fn status(st: &AppState, owner: &str) -> Status {
    sqlx::query_as("SELECT last_run_at, last_ok, last_error, last_file, last_remote_at, verified_at, verify_ok, verify_message FROM backup_status WHERE owner = ?")
        .bind(owner)
        .fetch_optional(&st.db)
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
}

async fn set_run(st: &AppState, owner: &str, ok: bool, err: Option<&str>, file: Option<&str>, remote: bool) {
    let t = now();
    let _ = sqlx::query(
        "INSERT INTO backup_status (owner, last_run_at, last_ok, last_error, last_file, last_remote_at) VALUES (?1, ?2, ?3, ?4, ?5, CASE WHEN ?6 THEN ?2 END)
         ON CONFLICT(owner) DO UPDATE SET last_run_at = ?2, last_ok = ?3, last_error = ?4, last_file = COALESCE(?5, last_file),
           last_remote_at = CASE WHEN ?6 THEN ?2 ELSE last_remote_at END",
    )
    .bind(owner)
    .bind(t)
    .bind(ok)
    .bind(err)
    .bind(file)
    .bind(remote)
    .execute(&st.db)
    .await;
}

async fn set_remote_at(st: &AppState, owner: &str) {
    let _ = sqlx::query("INSERT INTO backup_status (owner, last_remote_at) VALUES (?1, ?2) ON CONFLICT(owner) DO UPDATE SET last_remote_at = ?2").bind(owner).bind(now()).execute(&st.db).await;
}

async fn set_verify(st: &AppState, owner: &str, ok: bool, msg: &str) {
    let _ = sqlx::query(
        "INSERT INTO backup_status (owner, verified_at, verify_ok, verify_message) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(owner) DO UPDATE SET verified_at = ?2, verify_ok = ?3, verify_message = ?4",
    )
    .bind(owner)
    .bind(now())
    .bind(ok)
    .bind(msg)
    .execute(&st.db)
    .await;
}

// ---------------- the panel's own backup ----------------

/// Consistent copy of the panel database, the master key and the config,
/// as a .tar.gz in the uploads folder for the agent to keep.
async fn panel_snapshot(st: &AppState) -> ApiResult<(String, UploadGuard)> {
    let dir = st.cfg.uploads();
    tokio::fs::create_dir_all(&dir).await.map_err(ApiError::internal)?;
    let id = crate::crypto::random_token(32);
    let db_copy = dir.join(format!("{id}.db"));
    let _db_guard = UploadGuard(Some(db_copy.clone()));
    sqlx::query("VACUUM INTO ?").bind(db_copy.to_string_lossy().into_owned()).execute(&st.db).await?;
    let out = dir.join(format!("{id}.put"));
    let guard = UploadGuard(Some(out.clone()));
    let key = st.cfg.master_key_path();
    let cfg = st.cfg.config_path.clone();
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&out)?;
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(f, flate2::Compression::default()));
        tar.append_path_with_name(&db_copy, "nanopanel.db")?;
        tar.append_path_with_name(&key, "master.key")?;
        if let Some(c) = cfg.filter(|c| c.is_file()) {
            tar.append_path_with_name(c, "config.toml")?;
        }
        let readme = b"NanoPanel panel backup.\nRestore: stop nanopanel, copy nanopanel.db and master.key to /var/lib/nanopanel/ (owner nanopanel, mode 0600),\nconfig.toml to /etc/nanopanel/, then start nanopanel. See docs/RECOVERY.md.\n";
        let mut h = tar::Header::new_gnu();
        h.set_size(readme.len() as u64);
        h.set_mode(0o644);
        h.set_mtime(now() as u64);
        h.set_cksum();
        tar.append_data(&mut h, "README.txt", &readme[..])?;
        tar.into_inner()?.finish()?.flush()?;
        Ok(())
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(ApiError::internal)?;
    Ok((id, guard))
}

// ---------------- operations used by routes and the scheduler ----------------

/// One backup of a project or of the panel, then retention, then the
/// encrypted off-server copy. Returns a summary.
pub async fn run_backup(st: &AppState, owner: &str, s: &Sched, reason: BackupReason) -> Result<String, String> {
    let r = run_backup_inner(st, owner, s, reason).await;
    let (ok, err, file, remote) = match &r {
        Ok((f, remote)) => (true, None, Some(f.as_str()), *remote),
        Err(e) => (false, Some(e.as_str()), None, false),
    };
    set_run(st, owner, ok, err, file, remote).await;
    let target = if owner == PANEL_DIR { "panel" } else { owner };
    audit::record(&st.db, Entry { actor: "system", action: "backup.scheduled", target, ip: "", ok, detail: err.unwrap_or("") }).await;
    match r {
        Ok((f, true)) => Ok(format!("Backup {f} made and copied off the server.")),
        Ok((f, false)) => Ok(format!("Backup {f} made.")),
        Err(e) => {
            let what = if owner == PANEL_DIR { "The panel's own backup".to_string() } else { format!("Backup of {owner}") };
            telegram::alert(st, format!("{what} failed: {e}"));
            Err(e)
        }
    }
}

async fn run_backup_inner(st: &AppState, owner: &str, s: &Sched, reason: BackupReason) -> Result<(String, bool), String> {
    let msg = |e: ApiError| e.message;
    let info = if owner == PANEL_DIR {
        let (upload, _g) = panel_snapshot(st).await.map_err(msg)?;
        match call_api(&st.cfg.agent_socket, &AgentCommand::StorePanelBackup { upload, reason }).await.map_err(msg)? {
            AgentResponse::Backup { backup } => backup,
            _ => return Err("unexpected agent answer".into()),
        }
    } else {
        match call_api(&st.cfg.agent_socket, &AgentCommand::CreateBackup { name: owner.to_string(), reason }).await.map_err(msg)? {
            AgentResponse::Backup { backup } => backup,
            _ => return Err("unexpected agent answer".into()),
        }
    };
    call_api(&st.cfg.agent_socket, &AgentCommand::PruneBackups { name: owner.to_string(), keep: s.keep_local }).await.map_err(msg)?;
    if !s.remote {
        return Ok((info.file, false));
    }
    let Some(d) = dest(st, false).await.map_err(msg)? else { return Ok((info.file, false)) };
    remote_call(st, &d, RemoteOp::Upload { site: owner.to_string(), file: info.file.clone() })
        .await
        .map_err(|e| format!("the backup was made on the server, but copying it off the server failed: {}", e.message))?;
    remote_call(st, &d, RemoteOp::Prune { site: owner.to_string(), keep: s.keep_remote }).await.map_err(msg)?;
    Ok((info.file, true))
}

/// Restore test of the newest off-server copy.
pub async fn verify_latest(st: &AppState, owner: &str) -> Result<String, String> {
    let r = async {
        let d = dest(st, true).await.map_err(|e| e.message)?.ok_or("No off-server storage is set up.")?;
        let files = match remote_call(st, &d, RemoteOp::List { site: owner.to_string() }).await.map_err(|e| e.message)? {
            AgentResponse::RemoteFiles { files } => files,
            _ => return Err("unexpected agent answer".to_string()),
        };
        let f = files.first().ok_or("There is no off-server copy to test yet.")?;
        match remote_call(st, &d, RemoteOp::Verify { site: owner.to_string(), file: f.file.clone() }).await {
            Ok(AgentResponse::Done { message }) => Ok(message),
            Ok(_) => Err("unexpected agent answer".to_string()),
            Err(e) => Err(e.message),
        }
    }
    .await;
    match &r {
        Ok(m) => set_verify(st, owner, true, m).await,
        Err(e) => {
            set_verify(st, owner, false, e).await;
            let what = if owner == PANEL_DIR { "the panel's own backup".to_string() } else { owner.to_string() };
            telegram::alert(st, format!("Restore test of {what} failed: {e}"));
        }
    }
    r
}

/// Every minute: due backups, then at most one restore test.
pub async fn tick(st: &AppState) {
    let Ok(_guard) = st.backup_lock.try_lock() else { return };
    let t = now();
    if let Ok(ps) = panel_sched(st).await {
        if ps.schedule().due(t, status(st, PANEL_DIR).await.last_run_at) {
            let _ = run_backup(st, PANEL_DIR, &ps, BackupReason::Scheduled).await;
        }
    }
    let rows: Vec<(i64, String)> = sqlx::query_as("SELECT s.id, s.name FROM sites s JOIN backup_schedules b ON b.site_id = s.id WHERE b.frequency != 'off' ORDER BY s.name")
        .fetch_all(&st.db)
        .await
        .unwrap_or_default();
    let ct: Vec<(i64, String)> = sqlx::query_as("SELECT c.id, c.name FROM containers c JOIN container_backup_schedules b ON b.container_id = c.id WHERE b.frequency != 'off' ORDER BY c.name")
        .fetch_all(&st.db)
        .await
        .unwrap_or_default();
    let due: Vec<(Target, String)> = rows.iter().map(|(i, n)| (Target::Site(*i), n.clone())).chain(ct.iter().map(|(i, n)| (Target::Container(*i), n.clone()))).collect();
    let rows: Vec<(i64, String)> = rows.into_iter().chain(ct).collect();
    for (t, name) in &due {
        let Ok(s) = sched_of(st, *t).await else { continue };
        if s.schedule().due(now(), status(st, name).await.last_run_at) {
            let _ = run_backup(st, name, &s, BackupReason::Scheduled).await;
        }
    }
    if !matches!(dest(st, false).await, Ok(Some(_))) {
        return;
    }
    let mut owners = vec![PANEL_DIR.to_string()];
    owners.extend(rows.into_iter().map(|r| r.1));
    for o in owners {
        let s = status(st, &o).await;
        if s.last_remote_at.is_some() && s.verified_at.is_none_or(|v| now() - v > VERIFY_EVERY) {
            let _ = verify_latest(st, &o).await;
            break;
        }
    }
}

// ---------------- routes: storage and key ----------------

#[derive(Serialize)]
pub struct StorageView {
    pub configured: bool,
    pub describe: Option<String>,
    pub prefix: String,
    /// Settings without secrets: type, provider, endpoint, region, bucket,
    /// access key (shortened), folder id, path.
    pub kind: Option<serde_json::Value>,
    pub key_created_at: Option<i64>,
}

fn public_kind(k: &RemoteKind) -> serde_json::Value {
    match k {
        RemoteKind::S3 { provider, endpoint, region, bucket, access_key, .. } => {
            let short = if access_key.len() > 6 { format!("{}…", &access_key[..4]) } else { "…".into() };
            serde_json::json!({ "type": "s3", "provider": provider, "endpoint": endpoint, "region": region, "bucket": bucket, "access_key": short })
        }
        RemoteKind::Drive { folder_id, .. } => serde_json::json!({ "type": "drive", "folder_id": folder_id }),
        RemoteKind::Folder { path } => serde_json::json!({ "type": "folder", "path": path }),
    }
}

async fn storage_view(st: &AppState) -> ApiResult<StorageView> {
    let s = stored(st).await?;
    let d = dest(st, false).await?;
    Ok(StorageView {
        configured: s.is_some(),
        describe: d.map(|d| d.describe()),
        prefix: s.as_ref().map(|s| s.prefix.clone()).unwrap_or_default(),
        kind: s.as_ref().map(|s| public_kind(&s.kind)),
        key_created_at: get_plain(st, "backup_key_created").await?.and_then(|v| v.parse().ok()),
    })
}

pub async fn get_storage(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<StorageView>> {
    Ok(Json(storage_view(&st).await?))
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum KindReq {
    S3 {
        provider: S3Provider,
        #[serde(default)]
        endpoint: String,
        #[serde(default)]
        region: String,
        bucket: String,
        /// Empty keeps the saved one.
        #[serde(default)]
        access_key: String,
        #[serde(default)]
        secret_key: String,
    },
    Drive {
        #[serde(default)]
        token: String,
        #[serde(default)]
        folder_id: String,
    },
    Folder { path: String },
}

#[derive(Deserialize)]
pub struct StorageReq {
    kind: KindReq,
    #[serde(default)]
    prefix: String,
}

#[derive(Serialize)]
pub struct StorageSaved {
    message: String,
    storage: StorageView,
    /// Only the first time: the private key to keep offline.
    recovery_key: Option<String>,
}

/// Save after a successful connection test. Empty secrets keep the saved ones.
pub async fn put_storage(State(st): State<AppState>, user: AuthUser, Json(req): Json<StorageReq>) -> ApiResult<Json<StorageSaved>> {
    let old = stored(&st).await?.map(|s| s.kind);
    let kind = match req.kind {
        KindReq::S3 { provider, endpoint, region, bucket, access_key, secret_key } => {
            let (oa, os) = match &old {
                Some(RemoteKind::S3 { access_key, secret_key, .. }) => (access_key.clone(), secret_key.clone()),
                _ => (String::new(), String::new()),
            };
            let region = if region.trim().is_empty() && provider == S3Provider::Cloudflare { "auto".into() } else { region.trim().to_string() };
            RemoteKind::S3 {
                provider,
                endpoint: endpoint.trim().trim_end_matches('/').to_string(),
                region,
                bucket: bucket.trim().to_string(),
                access_key: if access_key.trim().is_empty() { oa } else { access_key.trim().to_string() },
                secret_key: if secret_key.trim().is_empty() { os } else { secret_key.trim().to_string() },
            }
        }
        KindReq::Drive { token, folder_id } => {
            let ot = match &old {
                Some(RemoteKind::Drive { token, .. }) => token.clone(),
                _ => String::new(),
            };
            RemoteKind::Drive { token: if token.trim().is_empty() { ot } else { token.trim().to_string() }, folder_id: folder_id.trim().to_string() }
        }
        KindReq::Folder { path } => RemoteKind::Folder { path: path.trim().trim_end_matches('/').to_string() },
    };
    let prefix = req.prefix.trim().trim_matches('/').to_string();
    // check before creating keys or saving anything
    // the connection test needs no key; the key is made after it passed
    let probe = RemoteDest { kind: kind.clone(), prefix: prefix.clone(), recipient: "age1probe".into(), identity: None };
    probe.validate()?;
    let r = remote_call(&st, &probe, RemoteOp::Test).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "backup.storage", target: &probe.describe(), ip: &user.ip, ok: r.is_ok(), detail: r.as_ref().err().map(|e| e.message.as_str()).unwrap_or("") }).await;
    let message = match r? {
        AgentResponse::Done { message } => message,
        _ => return Err(unexpected()),
    };
    let (_, identity, new_key) = ensure_keys(&st).await?;
    put_enc(&st, "backup_remote", &serde_json::to_vec(&Stored { kind, prefix }).map_err(ApiError::internal)?).await?;
    Ok(Json(StorageSaved { message, storage: storage_view(&st).await?, recovery_key: new_key.then_some(identity) }))
}

pub async fn test_storage(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<serde_json::Value>> {
    let d = dest(&st, false).await?.ok_or_else(|| ApiError::bad_request("Set up off-server storage first."))?;
    let r = remote_call(&st, &d, RemoteOp::Test).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "backup.storage_test", target: &d.describe(), ip: &user.ip, ok: r.is_ok(), detail: "" }).await;
    match r? {
        AgentResponse::Done { message } => Ok(Json(serde_json::json!({ "message": message }))),
        _ => Err(unexpected()),
    }
}

pub async fn delete_storage(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<StorageView>> {
    sqlx::query("DELETE FROM settings WHERE key = 'backup_remote'").execute(&st.db).await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "backup.storage_remove", target: "", ip: &user.ip, ok: true, detail: "copies already off the server were not deleted" }).await;
    Ok(Json(storage_view(&st).await?))
}

#[derive(Deserialize)]
pub struct PasswordReq {
    password: String,
}

/// Show the encryption key again, after the admin's password.
pub async fn reveal_key(State(st): State<AppState>, user: AuthUser, Json(req): Json<PasswordReq>) -> ApiResult<Json<serde_json::Value>> {
    let (hash,): (String,) = sqlx::query_as("SELECT password_hash FROM users WHERE id = ?").bind(user.user_id).fetch_one(&st.db).await?;
    let ok = crate::auth::verify_password(&req.password, &hash);
    audit::record(&st.db, Entry { actor: &user.username, action: "backup.key_reveal", target: "", ip: &user.ip, ok, detail: "" }).await;
    if !ok {
        return Err(ApiError::forbidden("Wrong password."));
    }
    let (_, identity) = keys(&st).await?.ok_or_else(|| ApiError::bad_request("There is no backup key yet. Set up off-server storage first."))?;
    Ok(Json(serde_json::json!({ "recovery_key": identity })))
}

// ---------------- routes: overview and panel backup ----------------

#[derive(Serialize)]
pub struct OwnerView {
    pub name: String,
    pub kind: Option<String>,
    pub schedule: Sched,
    pub next_run: Option<i64>,
    pub status: Status,
}

#[derive(Serialize)]
pub struct Overview {
    pub storage: StorageView,
    pub panel: OwnerView,
    pub sites: Vec<OwnerView>,
    pub verify_every_days: i64,
}

pub async fn overview(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<Overview>> {
    let t = now();
    let ps = panel_sched(&st).await?;
    let panel = OwnerView { name: PANEL_DIR.into(), kind: None, next_run: ps.schedule().next_slot(t), schedule: ps, status: status(&st, PANEL_DIR).await };
    let rows: Vec<(i64, String, String)> = sqlx::query_as("SELECT id, name, kind FROM sites ORDER BY name").fetch_all(&st.db).await?;
    let mut sites = Vec::new();
    for (id, name, kind) in rows {
        let s = site_sched(&st, id).await?;
        sites.push(OwnerView { next_run: s.schedule().next_slot(t), schedule: s, status: status(&st, &name).await, name, kind: Some(kind) });
    }
    let rows: Vec<(i64, String, String, String)> = sqlx::query_as("SELECT id, name, mode, template FROM containers ORDER BY name").fetch_all(&st.db).await?;
    for (id, name, mode, template) in rows {
        let s = sched_of(&st, Target::Container(id)).await?;
        sites.push(OwnerView { next_run: s.schedule().next_slot(t), schedule: s, status: status(&st, &name).await, name, kind: Some(if template.is_empty() { mode } else { template }) });
    }
    sites.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Json(Overview { storage: storage_view(&st).await?, panel, sites, verify_every_days: VERIFY_EVERY / 86_400 }))
}

pub async fn put_panel_schedule(State(st): State<AppState>, user: AuthUser, Json(s): Json<Sched>) -> ApiResult<Json<Sched>> {
    s.validate()?;
    put_plain(&st, "panel_backup", &serde_json::to_string(&s).map_err(ApiError::internal)?).await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "backup.schedule", target: "panel", ip: &user.ip, ok: true, detail: freq_str(s.frequency) }).await;
    Ok(Json(s))
}

async fn owner_run(st: &AppState, user: &AuthUser, owner: &str, s: Sched) -> ApiResult<Json<serde_json::Value>> {
    let _g = st.backup_lock.lock().await;
    let r = run_backup(st, owner, &s, BackupReason::Manual).await;
    let target = if owner == PANEL_DIR { "panel" } else { owner };
    audit::record(&st.db, Entry { actor: &user.username, action: "backup.run", target, ip: &user.ip, ok: r.is_ok(), detail: r.as_ref().err().map(String::as_str).unwrap_or("") }).await;
    r.map(|m| Json(serde_json::json!({ "message": m }))).map_err(ApiError::bad_request)
}

/// Backup now, with the schedule's retention and off-server copy.
pub async fn run_panel(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<serde_json::Value>> {
    let s = panel_sched(&st).await?;
    owner_run(&st, &user, PANEL_DIR, s).await
}

async fn owner_verify(st: &AppState, user: &AuthUser, owner: &str) -> ApiResult<Json<serde_json::Value>> {
    let _g = st.backup_lock.lock().await;
    let r = verify_latest(st, owner).await;
    let target = if owner == PANEL_DIR { "panel" } else { owner };
    audit::record(&st.db, Entry { actor: &user.username, action: "backup.verify", target, ip: &user.ip, ok: r.is_ok(), detail: "" }).await;
    r.map(|m| Json(serde_json::json!({ "message": m }))).map_err(ApiError::bad_request)
}

pub async fn verify_panel(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<serde_json::Value>> {
    owner_verify(&st, &user, PANEL_DIR).await
}

async fn remote_list(st: &AppState, owner: &str) -> ApiResult<Vec<RemoteFile>> {
    let Some(d) = dest(st, false).await? else { return Ok(vec![]) };
    match remote_call(st, &d, RemoteOp::List { site: owner.to_string() }).await? {
        AgentResponse::RemoteFiles { files } => Ok(files),
        _ => Err(unexpected()),
    }
}

#[derive(Serialize)]
pub struct PanelFiles {
    local: Vec<BackupInfo>,
    remote: Vec<RemoteFile>,
}

pub async fn panel_files(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<PanelFiles>> {
    let local = match call_api(&st.cfg.agent_socket, &AgentCommand::ListBackups { name: PANEL_DIR.into() }).await? {
        AgentResponse::Backups { backups } => backups,
        _ => return Err(unexpected()),
    };
    Ok(Json(PanelFiles { local, remote: remote_list(&st, PANEL_DIR).await? }))
}

async fn download(st: &AppState, user: &AuthUser, owner: &str, file: &str) -> ApiResult<Response> {
    site::backup_file_name(file, owner).map_err(|_| ApiError::not_found())?;
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::DownloadBackup { name: owner.into(), file: file.into() }).await;
    let target = if owner == PANEL_DIR { "panel" } else { owner };
    audit::record(&st.db, Entry { actor: &user.username, action: "backup.download", target, ip: &user.ip, ok: r.is_ok(), detail: file }).await;
    match r? {
        AgentResponse::File { file: f, size } => files::send_file(st, &f, size, file, "application/gzip").await,
        _ => Err(unexpected()),
    }
}

pub async fn download_panel(State(st): State<AppState>, user: AuthUser, Path(file): Path<String>) -> ApiResult<Response> {
    download(&st, &user, PANEL_DIR, &file).await
}

// ---------------- routes: per project ----------------

pub async fn get_site_schedule(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>) -> ApiResult<Json<OwnerView>> {
    let (t, kind) = target(&st, &name).await?;
    let s = sched_of(&st, t).await?;
    Ok(Json(OwnerView { next_run: s.schedule().next_slot(now()), schedule: s, status: status(&st, &name).await, kind: Some(kind), name }))
}

pub async fn put_site_schedule(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(s): Json<Sched>) -> ApiResult<Json<OwnerView>> {
    let (t, kind) = target(&st, &name).await?;
    s.validate()?;
    let (table, col, id) = t.table();
    sqlx::query(&format!(
        "INSERT INTO {table} ({col}, frequency, hour, weekday, keep_local, keep_remote, remote) VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT({col}) DO UPDATE SET frequency = excluded.frequency, hour = excluded.hour, weekday = excluded.weekday,
           keep_local = excluded.keep_local, keep_remote = excluded.keep_remote, remote = excluded.remote"
    ))
    .bind(id)
    .bind(freq_str(s.frequency))
    .bind(s.hour as i64)
    .bind(s.weekday as i64)
    .bind(s.keep_local as i64)
    .bind(s.keep_remote as i64)
    .bind(s.remote)
    .execute(&st.db)
    .await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "backup.schedule", target: &name, ip: &user.ip, ok: true, detail: freq_str(s.frequency) }).await;
    Ok(Json(OwnerView { next_run: s.schedule().next_slot(now()), schedule: s, status: status(&st, &name).await, kind: Some(kind), name }))
}

pub async fn run_site(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    let (t, _) = target(&st, &name).await?;
    let s = sched_of(&st, t).await?;
    owner_run(&st, &user, &name, s).await
}

pub async fn verify_site(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    target(&st, &name).await?;
    owner_verify(&st, &user, &name).await
}

pub async fn site_remote(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>) -> ApiResult<Json<Vec<RemoteFile>>> {
    target(&st, &name).await?;
    Ok(Json(remote_list(&st, &name).await?))
}

pub async fn upload_one(State(st): State<AppState>, user: AuthUser, Path((name, file)): Path<(String, String)>) -> ApiResult<Json<serde_json::Value>> {
    target(&st, &name).await?;
    site::backup_file_name(&file, &name).map_err(|_| ApiError::not_found())?;
    let d = dest(&st, false).await?.ok_or_else(|| ApiError::bad_request("Set up off-server storage on the Backups page first."))?;
    let r = remote_call(&st, &d, RemoteOp::Upload { site: name.clone(), file: file.clone() }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "backup.upload", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &file }).await;
    match r? {
        AgentResponse::Done { message } => {
            set_remote_at(&st, &name).await;
            Ok(Json(serde_json::json!({ "message": message })))
        }
        _ => Err(unexpected()),
    }
}

/// Bring an off-server copy back (if it is not on the server) and restore it.
pub async fn restore_remote(State(st): State<AppState>, user: AuthUser, Path((name, file)): Path<(String, String)>) -> ApiResult<Json<serde_json::Value>> {
    target(&st, &name).await?;
    site::backup_file_name(&file, &name).map_err(|_| ApiError::not_found())?;
    let d = dest(&st, true).await?.ok_or_else(|| ApiError::bad_request("Set up off-server storage first."))?;
    let local = match call_api(&st.cfg.agent_socket, &AgentCommand::ListBackups { name: name.clone() }).await? {
        AgentResponse::Backups { backups } => backups.iter().any(|b| b.file == file),
        _ => return Err(unexpected()),
    };
    let r = async {
        if !local {
            remote_call(&st, &d, RemoteOp::Download { site: name.clone(), file: file.clone() }).await?;
        }
        call_api(&st.cfg.agent_socket, &AgentCommand::RestoreBackup { name: name.clone(), file: file.clone() }).await
    }
    .await;
    audit::record(&st.db, Entry { actor: &user.username, action: "backup.restore_remote", target: &name, ip: &user.ip, ok: r.is_ok(), detail: r.as_ref().err().map(|e| e.message.as_str()).unwrap_or(&file) }).await;
    match r? {
        AgentResponse::Done { message } => Ok(Json(serde_json::json!({ "message": message }))),
        _ => Err(unexpected()),
    }
}

pub async fn delete_remote(State(st): State<AppState>, user: AuthUser, Path((name, file)): Path<(String, String)>) -> ApiResult<Json<serde_json::Value>> {
    target(&st, &name).await?;
    site::backup_file_name(&file, &name).map_err(|_| ApiError::not_found())?;
    let d = dest(&st, false).await?.ok_or_else(|| ApiError::bad_request("Set up off-server storage first."))?;
    let r = remote_call(&st, &d, RemoteOp::Delete { site: name.clone(), file: file.clone() }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "backup.delete_remote", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &file }).await;
    r?;
    Ok(Json(serde_json::json!({ "message": "Remote copy deleted." })))
}

pub async fn download_site(State(st): State<AppState>, user: AuthUser, Path((name, file)): Path<(String, String)>) -> ApiResult<Response> {
    target(&st, &name).await?;
    download(&st, &user, &name, &file).await
}

/// Used when a project is deleted.
pub(crate) async fn forget(st: &AppState, name: &str) {
    let _ = sqlx::query("DELETE FROM backup_status WHERE owner = ?").bind(name).execute(&st.db).await;
}

/// A backup of the panel itself on this server right now (before an
/// update). Off-server copies follow the schedule; a broken off-server
/// storage must not block an update.
pub(crate) async fn panel_backup_now(st: &AppState, reason: BackupReason) -> Result<String, String> {
    let _g = st.backup_lock.lock().await;
    let (upload, _guard) = panel_snapshot(st).await.map_err(|e| e.message)?;
    match call_api(&st.cfg.agent_socket, &AgentCommand::StorePanelBackup { upload, reason }).await.map_err(|e| e.message)? {
        AgentResponse::Backup { backup } => Ok(backup.file),
        _ => Err("unexpected agent answer".into()),
    }
}
