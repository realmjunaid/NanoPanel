//! GitHub as a deploy source: a GitHub App (see github_app.rs) or, as a
//! fallback, a fine-grained token (read-only Contents and Metadata) stored
//! encrypted, repository and branch pickers, and manual
//! deploys. The panel downloads the commit's zipball over the REST API with
//! the token in a header (never in a URL or a command line) and hands it to
//! the same zip deploy as uploads. No webhooks, no polling.

use axum::extract::{Path, State};
use axum::Json;
use nanopanel_core::git::{self, CommitRef};
use nanopanel_core::protocol::{AgentCommand, AgentResponse, ReleaseInfo};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;

use crate::agent_client::call_api;
use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::routes::apps::{self, UploadGuard, MAX_UPLOAD};
use crate::routes::github_app;
use crate::routes::sites;
use nanopanel_core::site::SiteKind;
use crate::state::AppState;

// ---- token ----

/// A token to ask GitHub with: a fresh read-only installation token when the
/// GitHub App is installed, otherwise the saved personal access token.
async fn token(st: &AppState) -> ApiResult<Option<String>> {
    if let Some(c) = github_app::creds(st).await? {
        if c.installation.is_some() {
            return Ok(Some(github_app::installation_token(st, &c).await?));
        }
    }
    saved_token(st).await
}

async fn saved_token(st: &AppState) -> ApiResult<Option<String>> {
    let row: Option<(Option<Vec<u8>>,)> = sqlx::query_as("SELECT value_enc FROM settings WHERE key='github_token'").fetch_optional(&st.db).await?;
    match row.and_then(|r| r.0) {
        Some(enc) => Ok(Some(String::from_utf8(st.secrets.open(&enc)?).map_err(ApiError::internal)?)),
        None => Ok(None),
    }
}

async fn need_token(st: &AppState) -> ApiResult<String> {
    token(st).await?.ok_or_else(|| ApiError::bad_request("GitHub is not connected.").hint("Connect GitHub under Settings."))
}

fn token_shape(t: &str) -> ApiResult<()> {
    if t.len() < 20 || t.len() > 255 || !t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(ApiError::bad_request("That does not look like a GitHub token.").hint("Create a fine-grained token with read-only Contents and Metadata."));
    }
    Ok(())
}

async fn gh_get(st: &AppState, tok: &str, path: &str) -> ApiResult<reqwest::Response> {
    let url = format!("{}{}", st.github_api, path);
    let r = st
        .http
        .get(&url)
        .header("Authorization", format!("Bearer {tok}"))
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("User-Agent", "NanoPanel")
        .send()
        .await
        .map_err(|e| {
            tracing::warn!("github request failed: {e}");
            ApiError::bad_request("Could not reach GitHub.").hint("Check the server's internet connection.")
        })?;
    match r.status().as_u16() {
        200..=299 => Ok(r),
        401 => Err(ApiError::bad_request("GitHub rejected the token (expired or revoked).").hint("Create a new token and save it under Settings, GitHub.")),
        403 | 429 => Err(ApiError::bad_request("GitHub refused the request (rate limit or missing permission).").hint("The token needs read access to Contents and Metadata.")),
        404 => Err(ApiError::bad_request("Repository, branch or commit not found, or the token cannot read it.")),
        s => Err(ApiError::bad_request(format!("GitHub answered with status {s}."))),
    }
}

async fn gh_json<T: for<'de> Deserialize<'de>>(st: &AppState, tok: &str, path: &str) -> ApiResult<T> {
    gh_get(st, tok, path).await?.json::<T>().await.map_err(|e| ApiError::bad_request(format!("Unexpected answer from GitHub: {e}")))
}

#[derive(Deserialize)]
struct GhUser {
    login: String,
}

#[derive(Serialize)]
pub struct AppView {
    /// The GitHub App's name on GitHub.
    pub slug: String,
    /// False between "app created" and "installed on the account".
    pub installed: bool,
}

#[derive(Serialize)]
pub struct GithubView {
    pub connected: bool,
    pub login: Option<String>,
    /// "app" (GitHub App) or "token" (personal access token).
    pub method: Option<&'static str>,
    pub app: Option<AppView>,
}

async fn view(st: &AppState) -> ApiResult<GithubView> {
    let login: Option<(Option<String>,)> = sqlx::query_as("SELECT value FROM settings WHERE key='github_login'").fetch_optional(&st.db).await?;
    let login = login.and_then(|l| l.0);
    if let Some(c) = github_app::creds(st).await? {
        let installed = c.installation.is_some();
        return Ok(GithubView { connected: installed, login: login.filter(|_| installed), method: installed.then_some("app"), app: Some(AppView { slug: c.slug, installed }) });
    }
    let connected = saved_token(st).await?.is_some();
    Ok(GithubView { connected, login: login.filter(|_| connected), method: connected.then_some("token"), app: None })
}

pub async fn get_settings(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<GithubView>> {
    Ok(Json(view(&st).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenReq {
    pub token: String,
}

/// Save a token after GitHub accepts it.
pub async fn put_settings(State(st): State<AppState>, user: AuthUser, Json(req): Json<TokenReq>) -> ApiResult<Json<GithubView>> {
    let tok = req.token.trim().to_string();
    token_shape(&tok)?;
    let me: GhUser = gh_json(&st, &tok, "/user").await?;
    // one way of connecting at a time: a token replaces the GitHub App
    github_app::forget(&st).await?;
    sqlx::query("INSERT INTO settings (key, value_enc) VALUES ('github_token', ?) ON CONFLICT(key) DO UPDATE SET value_enc = excluded.value_enc").bind(st.secrets.seal(tok.as_bytes())).execute(&st.db).await?;
    sqlx::query("INSERT INTO settings (key, value) VALUES ('github_login', ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value").bind(&me.login).execute(&st.db).await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "settings.github_connected", target: "", ip: &user.ip, ok: true, detail: &me.login }).await;
    Ok(Json(view(&st).await?))
}

pub async fn delete_settings(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<GithubView>> {
    github_app::forget(&st).await?;
    sqlx::query("DELETE FROM settings WHERE key IN ('github_token','github_login')").execute(&st.db).await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "settings.github_removed", target: "", ip: &user.ip, ok: true, detail: "" }).await;
    Ok(Json(view(&st).await?))
}

// ---- pickers ----

#[derive(Deserialize, Serialize, Clone)]
pub struct Repo {
    pub full_name: String,
    pub private: bool,
    pub default_branch: String,
}

pub async fn repos(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<Vec<Repo>>> {
    let tok = need_token(&st).await?;
    // a GitHub App installation lists what it was given access to
    let app = github_app::creds(&st).await?.is_some_and(|c| c.installation.is_some());
    #[derive(Deserialize)]
    struct Installed {
        repositories: Vec<Repo>,
    }
    let mut out = Vec::new();
    for page in 1..=5 {
        let batch: Vec<Repo> = if app {
            gh_json::<Installed>(&st, &tok, &format!("/installation/repositories?per_page=100&page={page}")).await?.repositories
        } else {
            gh_json(&st, &tok, &format!("/user/repos?per_page=100&sort=pushed&page={page}")).await?
        };
        let n = batch.len();
        out.extend(batch.into_iter().filter(|r| git::github_repo(&r.full_name).is_ok()));
        if n < 100 {
            break;
        }
    }
    Ok(Json(out))
}

#[derive(Deserialize)]
struct Branch {
    name: String,
}

pub async fn branches(State(st): State<AppState>, _u: AuthUser, Path((owner, repo)): Path<(String, String)>) -> ApiResult<Json<Vec<String>>> {
    let full = format!("{owner}/{repo}");
    git::github_repo(&full)?;
    let tok = need_token(&st).await?;
    let mut out = Vec::new();
    for page in 1..=3 {
        let batch: Vec<Branch> = gh_json(&st, &tok, &format!("/repos/{full}/branches?per_page=100&page={page}")).await?;
        let n = batch.len();
        out.extend(batch.into_iter().map(|b| b.name).filter(|b| git::git_branch(b).is_ok()));
        if n < 100 {
            break;
        }
    }
    Ok(Json(out))
}

// ---- project source ----

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub repo: String,
    pub branch: String,
}

async fn source(st: &AppState, site_id: i64) -> ApiResult<Option<Source>> {
    let r: Option<(String, String)> = sqlx::query_as("SELECT repo, branch FROM site_git WHERE site_id = ?").bind(site_id).fetch_optional(&st.db).await?;
    Ok(r.map(|(repo, branch)| Source { repo, branch }))
}

async fn app_site(st: &AppState, name: &str) -> ApiResult<i64> {
    let (id, v) = sites::load_pub(st, name).await?;
    if !v.kind.is_app() && v.kind != SiteKind::Laravel && v.kind != SiteKind::Static {
        return Err(ApiError::bad_request("GitHub deploys are for Laravel, static, Node.js, Python and bot projects."));
    }
    Ok(id)
}

#[derive(Deserialize, Clone)]
struct GhCommitInner {
    message: String,
    author: Option<GhPerson>,
}
#[derive(Deserialize, Clone)]
struct GhPerson {
    name: Option<String>,
    date: Option<String>,
}
#[derive(Deserialize, Clone)]
struct GhCommit {
    sha: String,
    commit: GhCommitInner,
}

#[derive(Serialize)]
pub struct CommitView {
    pub sha: String,
    pub message: String,
    pub author: String,
    pub date: String,
}

impl From<GhCommit> for CommitView {
    fn from(c: GhCommit) -> Self {
        let a = c.commit.author.clone();
        CommitView {
            sha: c.sha,
            message: git::short_message(&c.commit.message),
            author: a.as_ref().and_then(|a| a.name.clone()).unwrap_or_default().chars().filter(|c| !c.is_control()).take(100).collect(),
            date: a.and_then(|a| a.date).unwrap_or_default().chars().take(40).collect(),
        }
    }
}

#[derive(Serialize)]
pub struct GitStatus {
    pub source: Option<Source>,
    pub connected: bool,
    pub deployed_sha: Option<String>,
    /// Newest commits on the branch (checked when the page loads).
    pub commits: Vec<CommitView>,
    pub update_available: bool,
    /// Why the commit list is empty, if GitHub could not be asked.
    pub error: Option<String>,
}

async fn live_release(st: &AppState, name: &str) -> Option<ReleaseInfo> {
    match call_api(&st.cfg.agent_socket, &AgentCommand::ListReleases { name: name.to_string() }).await {
        Ok(AgentResponse::Releases { releases }) => releases.into_iter().find(|r| r.live),
        _ => None,
    }
}

pub async fn status(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>) -> ApiResult<Json<GitStatus>> {
    let id = app_site(&st, &name).await?;
    let src = source(&st, id).await?;
    let tok = token(&st).await?;
    let deployed_sha = live_release(&st, &name).await.and_then(|r| r.commit).map(|c| c.sha);
    let mut out = GitStatus { source: src.clone(), connected: tok.is_some(), deployed_sha, commits: vec![], update_available: false, error: None };
    if let (Some(src), Some(tok)) = (src, tok) {
        match gh_json::<Vec<GhCommit>>(&st, &tok, &format!("/repos/{}/commits?sha={}&per_page=10", src.repo, urlenc(&src.branch))).await {
            Ok(list) => {
                out.commits = list.into_iter().filter(|c| git::git_sha(&c.sha).is_ok()).map(CommitView::from).collect();
                out.update_available = match (&out.deployed_sha, out.commits.first()) {
                    (Some(d), Some(c)) => *d != c.sha,
                    (None, Some(_)) => true,
                    _ => false,
                };
            }
            Err(e) => out.error = Some(e.message),
        }
    }
    Ok(Json(out))
}

fn urlenc(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

pub async fn put_source(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(req): Json<Source>) -> ApiResult<Json<serde_json::Value>> {
    let id = app_site(&st, &name).await?;
    git::github_repo(&req.repo)?;
    git::git_branch(&req.branch)?;
    // the token must be able to read it
    let tok = need_token(&st).await?;
    gh_get(&st, &tok, &format!("/repos/{}/branches/{}", req.repo, urlenc(&req.branch))).await?;
    sqlx::query("INSERT INTO site_git (site_id, repo, branch) VALUES (?, ?, ?) ON CONFLICT(site_id) DO UPDATE SET repo = excluded.repo, branch = excluded.branch")
        .bind(id)
        .bind(&req.repo)
        .bind(&req.branch)
        .execute(&st.db)
        .await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "app.git_source", target: &name, ip: &user.ip, ok: true, detail: &format!("{}@{}", req.repo, req.branch) }).await;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn delete_source(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    let id = app_site(&st, &name).await?;
    sqlx::query("DELETE FROM site_git WHERE site_id = ?").bind(id).execute(&st.db).await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "app.git_source", target: &name, ip: &user.ip, ok: true, detail: "removed" }).await;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct DeployReq {
    /// A commit of the branch; empty means the newest.
    #[serde(default)]
    pub sha: Option<String>,
}

/// Download the commit's zipball into the uploads folder (streamed, 500 MB cap).
async fn download_zip(st: &AppState, tok: &str, repo: &str, sha: &str) -> ApiResult<(String, UploadGuard)> {
    let dir = st.cfg.uploads();
    tokio::fs::create_dir_all(&dir).await.map_err(ApiError::internal)?;
    let id = crate::crypto::random_token(32);
    let path = dir.join(format!("{id}.zip"));
    let guard = UploadGuard(Some(path.clone()));
    let url = format!("{}/repos/{repo}/zipball/{sha}", st.github_api);
    // its own client: downloads may take minutes; redirects to codeload drop the header
    let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(600)).build().map_err(ApiError::internal)?;
    let mut r = client
        .get(&url)
        .header("Authorization", format!("Bearer {tok}"))
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("User-Agent", "NanoPanel")
        .send()
        .await
        .map_err(|_| ApiError::bad_request("Could not download the code from GitHub."))?;
    if !r.status().is_success() {
        return Err(ApiError::bad_request(format!("GitHub refused the download (status {}).", r.status().as_u16())));
    }
    let mut f = tokio::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path).await.map_err(ApiError::internal)?;
    let mut size: u64 = 0;
    while let Some(chunk) = r.chunk().await.map_err(|_| ApiError::bad_request("The download from GitHub was interrupted."))? {
        size += chunk.len() as u64;
        if size > MAX_UPLOAD {
            return Err(ApiError::bad_request("The repository zip is larger than 500 MB."));
        }
        f.write_all(&chunk).await.map_err(ApiError::internal)?;
    }
    f.flush().await.map_err(ApiError::internal)?;
    Ok((id, guard))
}

pub async fn deploy(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, body: Option<Json<DeployReq>>) -> ApiResult<Json<ReleaseInfo>> {
    let id = app_site(&st, &name).await?;
    let src = source(&st, id).await?.ok_or_else(|| ApiError::bad_request("Choose a GitHub repository first."))?;
    let tok = need_token(&st).await?;
    let req = body.map(|b| b.0).unwrap_or_default();
    let commit: GhCommit = match req.sha.as_deref().filter(|s| !s.is_empty()) {
        Some(sha) => {
            git::git_sha(sha)?;
            gh_json(&st, &tok, &format!("/repos/{}/commits/{sha}", src.repo)).await?
        }
        None => gh_json(&st, &tok, &format!("/repos/{}/commits/{}", src.repo, urlenc(&src.branch))).await?,
    };
    git::git_sha(&commit.sha)?;
    let cref = CommitRef { repo: src.repo.clone(), branch: src.branch.clone(), sha: commit.sha.clone(), message: git::short_message(&commit.commit.message) };
    let (upload, mut guard) = download_zip(&st, &tok, &src.repo, &commit.sha).await?;
    let r = call_api(&st.cfg.agent_socket, &AgentCommand::Deploy { name: name.clone(), upload, commit: Some(cref) }).await;
    audit::record(&st.db, Entry { actor: &user.username, action: "app.deploy", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &format!("github {}@{} {}", src.repo, src.branch, &commit.sha[..7]) }).await;
    let release = match r? {
        AgentResponse::Release { release } => release,
        _ => return Err(ApiError::internal("unexpected agent answer")),
    };
    guard.0 = None;
    apps::watch_deploy(st.clone(), name, release.id.clone());
    Ok(Json(release))
}
