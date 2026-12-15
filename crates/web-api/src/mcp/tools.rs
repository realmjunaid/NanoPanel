//! The MCP tools. Each tool maps its arguments to one of the panel's own
//! REST routes, so it runs the same handler, validation, root-agent command
//! and audit entry as the web UI. Arguments that go into a URL path are
//! checked against a strict whitelist here first; request bodies carry only
//! the fields each route knows (the routes reject unknown fields).

use std::sync::OnceLock;

use axum::http::Method;
use base64::Engine;
use serde_json::{json, Map, Value};

use crate::ai_keys::Scope;

/// Largest zip accepted by `deploy_zip` (after base64 decoding).
pub const MAX_ZIP: usize = 25 * 1024 * 1024;

pub enum Payload {
    None,
    Json(Value),
    Zip(Vec<u8>),
    /// Any bytes (a file's new content).
    Raw(Vec<u8>),
}

pub struct Call {
    pub method: Method,
    pub path: String,
    pub payload: Payload,
}

pub enum Special {
    /// Merge env vars into the current list (GET, then PUT).
    MergeEnv { name: String, set: Vec<(String, String)>, unset: Vec<String> },
    /// Start a deploy (or look at one) and wait up to `wait_secs` for it to end.
    WaitDeploy { name: String, start: Option<Call>, release: Option<String>, wait_secs: u64 },
    /// One summary of the whole panel, from several read routes.
    Overview,
    /// Change some resource limits: read the current ones, merge, save.
    MergeLimits { name: String, preset: Option<String>, fields: Map<String, Value> },
    /// A page of the NanoPanel guide (the same text as the skill).
    Guide { topic: String },
}

pub enum Plan {
    One(Call),
    Special(Special),
}

pub struct Tool {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub scope: Scope,
    pub destructive: bool,
    pub input_schema: Value,
    pub build: fn(&Map<String, Value>) -> Result<Plan, String>,
}

impl Tool {
    pub fn read_only(&self) -> bool { self.scope == Scope::Read }

    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "title": self.title,
            "description": format!("{} (Needs an AI key with the '{}' scope.)", self.description, self.scope.as_str()),
            "inputSchema": self.input_schema,
            "annotations": {
                "title": self.title,
                "readOnlyHint": self.read_only(),
                "destructiveHint": self.destructive,
                "idempotentHint": self.read_only(),
                "openWorldHint": false
            }
        })
    }
}

// ---------- argument helpers ----------

/// A value that goes into a URL path segment: project, container, database,
/// release, backup file, domain, service, template id.
pub fn seg(s: &str) -> Result<String, String> {
    let ok = !s.is_empty()
        && s.len() <= 200
        && s != "."
        && s != ".."
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if ok {
        Ok(s.to_string())
    } else {
        Err(format!("'{}' is not a valid name. Use letters, digits, dots, dashes and underscores only.", s.chars().take(60).collect::<String>()))
    }
}

fn req_str<'a>(a: &'a Map<String, Value>, k: &str) -> Result<&'a str, String> {
    match a.get(k) {
        Some(Value::String(s)) => Ok(s.as_str()),
        Some(_) => Err(format!("'{k}' must be a string.")),
        None => Err(format!("'{k}' is required.")),
    }
}

fn path_arg(a: &Map<String, Value>, k: &str) -> Result<String, String> { seg(req_str(a, k)?) }

fn opt_u64(a: &Map<String, Value>, k: &str, max: u64) -> Result<Option<u64>, String> {
    match a.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match v.as_u64() {
            Some(n) if n <= max => Ok(Some(n)),
            _ => Err(format!("'{k}' must be a whole number from 0 to {max}.")),
        },
    }
}

fn opt_bool(a: &Map<String, Value>, k: &str) -> Result<Option<bool>, String> {
    match a.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(format!("'{k}' must be true or false.")),
    }
}

/// Copy only the listed keys (when present and not null).
fn pick(a: &Map<String, Value>, keys: &[&str]) -> Value {
    let mut m = Map::new();
    for k in keys {
        if let Some(v) = a.get(*k) {
            if !v.is_null() {
                m.insert((*k).to_string(), v.clone());
            }
        }
    }
    Value::Object(m)
}

/// `{"KEY": "value"}` or `[["KEY","value"]]` or `[{"key":..,"value":..}]`
/// into a list of pairs.
fn pairs(v: Option<&Value>, what: &str) -> Result<Vec<(String, String)>, String> {
    let err = || format!("'{what}' must be an object of name: value strings.");
    match v {
        None | Some(Value::Null) => Ok(vec![]),
        Some(Value::Object(m)) => m
            .iter()
            .map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())).ok_or_else(err))
            .collect(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|it| match it {
                Value::Array(p) if p.len() == 2 => match (p[0].as_str(), p[1].as_str()) {
                    (Some(k), Some(v)) => Ok((k.to_string(), v.to_string())),
                    _ => Err(err()),
                },
                Value::Object(o) => match (o.get("key").and_then(Value::as_str), o.get("value").and_then(Value::as_str)) {
                    (Some(k), Some(v)) => Ok((k.to_string(), v.to_string())),
                    _ => Err(err()),
                },
                _ => Err(err()),
            })
            .collect(),
        Some(_) => Err(err()),
    }
}

fn pairs_json(p: &[(String, String)]) -> Value { Value::Array(p.iter().map(|(k, v)| json!([k, v])).collect()) }

fn one(method: Method, path: String, payload: Payload) -> Result<Plan, String> { Ok(Plan::One(Call { method, path, payload })) }
fn get(path: String) -> Result<Plan, String> { one(Method::GET, path, Payload::None) }

/// Percent-encode a query value (RFC 3986 unreserved characters stay).
fn qv(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for b in v.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A path inside a project folder: relative, no `..`, no NUL, at most 1024 chars.
/// The root agent checks it again (canonicalize, confine, no symlinks).
fn rel_path(a: &Map<String, Value>, k: &str) -> Result<String, String> {
    let p = match a.get(k) {
        None | Some(Value::Null) => return Ok(String::new()),
        Some(Value::String(p)) => p.trim_matches('/').to_string(),
        Some(_) => return Err(format!("'{k}' must be a text path.")),
    };
    if p.len() > 1024 || p.contains('\0') || p.split('/').any(|x| x == ".." ) {
        return Err(format!("'{k}' must be a path inside the project folder, without '..'."));
    }
    Ok(p)
}

/// Largest file `write_file` accepts.
pub const MAX_WRITE: usize = 5 * 1024 * 1024;

fn nonempty(p: String, k: &str) -> Result<String, String> {
    if p.is_empty() {
        Err(format!("Give '{k}'."))
    } else {
        Ok(p)
    }
}

/// A list of paths inside the project folder (1-200 of them).
fn rel_paths(a: &Map<String, Value>, k: &str) -> Result<Vec<String>, String> {
    let Some(Value::Array(v)) = a.get(k) else { return Err(format!("'{k}' must be a list of paths.")) };
    if v.is_empty() || v.len() > 200 {
        return Err(format!("'{k}' needs 1 to 200 paths."));
    }
    v.iter()
        .map(|x| {
            let mut m = Map::new();
            m.insert("p".into(), x.clone());
            nonempty(rel_path(&m, "p").map_err(|_| format!("Every entry of '{k}' must be a path inside the project folder, without '..'."))?, k)
        })
        .collect()
}

fn range(a: &Map<String, Value>) -> Result<String, String> {
    match a.get("range").and_then(Value::as_str).unwrap_or("1h") {
        r @ ("1h" | "6h" | "24h" | "7d" | "30d") => Ok(r.to_string()),
        _ => Err("'range' must be one of 1h, 6h, 24h, 7d, 30d.".into()),
    }
}

// ---------- schemas ----------

fn obj(props: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": props, "required": required, "additionalProperties": false })
}
fn none() -> Value { json!({ "type": "object", "properties": {}, "additionalProperties": false }) }
fn s(desc: &str) -> Value { json!({ "type": "string", "description": desc }) }
fn e(vals: &[&str], desc: &str) -> Value { json!({ "type": "string", "enum": vals, "description": desc }) }
fn b(desc: &str) -> Value { json!({ "type": "boolean", "description": desc }) }
fn n(min: u64, max: u64, desc: &str) -> Value { json!({ "type": "integer", "minimum": min, "maximum": max, "description": desc }) }
fn map(desc: &str) -> Value { json!({ "type": "object", "additionalProperties": { "type": "string" }, "description": desc }) }
fn proj() -> Value { s("Project name as list_projects shows it, e.g. 'shop' (3-20 lowercase letters and digits).") }
fn ctr() -> Value { s("Container project name as list_containers shows it.") }
fn waits(default: u64) -> Value { n(0, 600, &format!("Seconds to wait for the deploy to finish (0 = do not wait). Default {default}. If it is still running then, call deploy_status with wait_secs.")) }

/// Seconds to wait, 0..=600.
fn wait_arg(a: &Map<String, Value>, default: u64) -> Result<u64, String> { Ok(opt_u64(a, "wait_secs", 600)?.unwrap_or(default)) }

/// Default wait for deploys: under the 60-second tool timeout some clients use.
pub const DEPLOY_WAIT: u64 = 50;
fn confirm(what: &str) -> Value { s(&format!("Type the {what} again, exactly, to confirm. The same check as the panel's delete dialog.")) }
fn ranges() -> Value { e(&["1h", "6h", "24h", "7d", "30d"], "Time range. Default 1h.") }

macro_rules! tool {
    ($name:literal, $title:literal, $scope:ident, $destr:literal, $desc:literal, $schema:expr, $build:expr) => {
        Tool { name: $name, title: $title, scope: Scope::$scope, destructive: $destr, description: $desc, input_schema: $schema, build: $build }
    };
}

pub fn all() -> &'static [Tool] {
    static TOOLS: OnceLock<Vec<Tool>> = OnceLock::new();
    TOOLS.get_or_init(build_all)
}

pub fn find(name: &str) -> Option<&'static Tool> { all().iter().find(|t| t.name == name) }

fn build_all() -> Vec<Tool> {
    vec![
        // ----- read: server -----
        tool!("server_status", "Server status", Read, false,
            "CPU, memory, disk, load and uptime of the server right now.",
            none(), |_| get("/server/stats".into())),
        tool!("server_services", "Server services", Read, false,
            "State of the panel's system services (Nginx, OpenLiteSpeed, MariaDB, PostgreSQL, Redis, Fail2ban, NanoPanel).",
            none(), |_| get("/server/services".into())),
        tool!("server_metrics", "Server metrics history", Read, false,
            "CPU, memory, disk and network history of the server for a time range.",
            obj(json!({ "range": ranges() }), &[]), |a| get(format!("/monitoring/server?range={}", range(a)?))),
        tool!("server_software", "Installed software", Read, false,
            "Which web stack parts are installed (Nginx, OpenLiteSpeed, PHP and Node versions, Python) and the server's public IPs.",
            none(), |_| get("/server/webstack".into())),
        tool!("firewall_status", "Firewall status", Read, false,
            "Current firewall rules: who may reach the panel port, Tailscale, extra open ports.",
            none(), |_| get("/server/firewall".into())),
        tool!("audit_log", "Audit log", Read, false,
            "Recent entries of the panel's audit log (who did what, when).",
            obj(json!({ "limit": n(1, 200, "How many entries. Default 50.") }), &[]),
            |a| get(format!("/audit?limit={}", opt_u64(a, "limit", 200)?.unwrap_or(50).max(1)))),
        tool!("bandwidth", "Bandwidth this month", Read, false,
            "Bandwidth of the current billing month: the server's received and sent bytes per day, its monthly quota (if the owner entered one) and reset day, the port speed if the card reports it, and every project's sent bytes with its monthly limit and whether it is paused.",
            none(), |_| get("/traffic".into())),
        // ----- read: projects -----
        tool!("list_projects", "List projects", Read, false,
            "All website, app and bot projects (static, WordPress, Laravel, Node.js, Python, Rust, bots) with domains and state.",
            none(), |_| get("/sites".into())),
        tool!("get_project", "Project details", Read, false,
            "Details of one project: kind, domains, SSL, app settings.",
            obj(json!({ "name": proj() }), &["name"]), |a| get(format!("/sites/{}", path_arg(a, "name")?))),
        tool!("app_status", "App status", Read, false,
            "Whether a Node.js, Python, Rust or bot project is running, its live release, port, memory and worker/scheduler state.",
            obj(json!({ "name": proj() }), &["name"]), |a| get(format!("/sites/{}/app", path_arg(a, "name")?))),
        tool!("app_logs", "App logs", Read, false,
            "The last lines of a Node.js, Python or bot project's output (systemd journal).",
            obj(json!({ "name": proj(), "lines": n(1, 2000, "How many lines. Default 200.") }), &["name"]),
            |a| get(format!("/sites/{}/logs?lines={}", path_arg(a, "name")?, opt_u64(a, "lines", 2000)?.unwrap_or(200).max(1)))),
        tool!("project_metrics", "Project metrics", Read, false,
            "CPU and memory history of one project.",
            obj(json!({ "name": proj(), "range": ranges() }), &["name"]),
            |a| get(format!("/sites/{}/metrics?range={}", path_arg(a, "name")?, range(a)?))),
        tool!("list_releases", "List releases", Read, false,
            "Deploy history (releases) of an app project; one is live.",
            obj(json!({ "name": proj() }), &["name"]), |a| get(format!("/sites/{}/releases", path_arg(a, "name")?))),
        tool!("deploy_status", "Deploy status", Read, false,
            "State ('running', 'ok' or 'failed') and build log of one deploy. Give wait_secs to wait until it ends.",
            obj(json!({ "name": proj(), "release": s("Release id returned by the deploy."), "wait_secs": waits(0) }), &["name", "release"]),
            |a| Ok(Plan::Special(Special::WaitDeploy { name: path_arg(a, "name")?, start: None, release: Some(path_arg(a, "release")?), wait_secs: wait_arg(a, 0)? }))),
        tool!("git_status", "GitHub source", Read, false,
            "The GitHub repository and branch a project deploys from, and its latest commit.",
            obj(json!({ "name": proj() }), &["name"]), |a| get(format!("/sites/{}/git", path_arg(a, "name")?))),
        tool!("ssl_status", "SSL status", Read, false,
            "Whether a project has an SSL certificate, when it expires, and which domains are missing.",
            obj(json!({ "name": proj() }), &["name"]), |a| get(format!("/sites/{}/ssl", path_arg(a, "name")?))),
        tool!("list_backups", "List backups", Read, false,
            "Local backups of a project.",
            obj(json!({ "name": proj() }), &["name"]), |a| get(format!("/sites/{}/backups", path_arg(a, "name")?))),
        tool!("list_databases", "List databases", Read, false,
            "All MySQL/MariaDB and PostgreSQL databases (per project and standalone). No passwords.",
            none(), |_| get("/databases".into())),
        tool!("site_log", "Website logs", Read, false,
            "Last lines of a project's web server logs: nginx_access, nginx_error, php_error (WordPress, Laravel), php_access, or app (same as app_logs). Use 'filter' to keep only lines that contain a text, e.g. ' 500 ' or 'Fatal'.",
            obj(json!({ "name": proj(), "source": e(&["nginx_access", "nginx_error", "php_error", "php_access", "app"], "Which log."), "lines": n(1, 2000, "How many lines. Default 200."), "filter": s("Optional text a line must contain.") }), &["name", "source"]),
            |a| {
                let src = match req_str(a, "source")? {
                    x @ ("nginx_access" | "nginx_error" | "php_error" | "php_access" | "app") => x,
                    _ => return Err("'source' must be nginx_access, nginx_error, php_error, php_access or app.".into()),
                };
                let mut url = format!("/sites/{}/log?source={src}&lines={}", path_arg(a, "name")?, opt_u64(a, "lines", 2000)?.unwrap_or(200).max(1));
                if let Some(f) = a.get("filter").and_then(Value::as_str).filter(|f| !f.is_empty()) {
                    if f.len() > 200 {
                        return Err("'filter' is at most 200 characters.".into());
                    }
                    url.push_str(&format!("&filter={}", qv(f)));
                }
                get(url)
            }),
        tool!("list_files", "List files", Read, false,
            "Files and folders in a project's folder (or a sub-folder of it). Node.js, Python and bot projects keep each deploy in releases/<release id>/ (see list_releases); the 'current' link is not followed.",
            obj(json!({ "name": proj(), "path": s("Folder inside the project, e.g. 'public' or 'wp-content/plugins'. Empty for the top.") }), &["name"]),
            |a| get(format!("/sites/{}/files?path={}", path_arg(a, "name")?, qv(&rel_path(a, "path")?)))),
        tool!("list_cron", "List cron jobs", Read, false,
            "Scheduled (cron) jobs of a project, with their schedule, command and last run.",
            obj(json!({ "name": proj() }), &["name"]), |a| get(format!("/sites/{}/cron", path_arg(a, "name")?))),
        // ----- read: guide, overview, more project details -----
        tool!("panel_overview", "Panel overview", Read, false,
            "Start here. One summary of the panel: version, your key's scope, server load, installed software, every project and container project with domains, and whether GitHub and Podman are ready.",
            none(), |_| Ok(Plan::Special(Special::Overview))),
        tool!("nanopanel_guide", "NanoPanel guide", Read, false,
            "How NanoPanel works and how to do common jobs with these tools: topic 'overview' (concepts and rules), 'workflows' (step-by-step recipes), 'troubleshooting' (symptom -> tool), 'tools' (every tool and its arguments). Read 'workflows' before a job you have not done here before.",
            obj(json!({ "topic": e(&["overview", "workflows", "stacks", "troubleshooting", "tools"], "overview: concepts and rules; workflows: step-by-step jobs; stacks: exact settings per framework (Next.js, Django, Laravel, bots...); troubleshooting: error messages and fixes; tools: every tool. Default overview.") }), &[]),
            |a| {
                let t = a.get("topic").and_then(Value::as_str).unwrap_or("overview");
                if !super::guide::TOPICS.contains(&t) {
                    return Err("'topic' must be overview, workflows, troubleshooting or tools.".into());
                }
                Ok(Plan::Special(Special::Guide { topic: t.to_string() }))
            }),
        tool!("dns_check", "Check DNS", Read, false,
            "Whether each domain of a project points at this server (A/AAAA records), and the server's addresses. Run it before issue_ssl.",
            obj(json!({ "name": proj() }), &["name"]), |a| get(format!("/sites/{}/dns", path_arg(a, "name")?))),
        tool!("resource_usage", "Resource usage", Read, false,
            "A project's memory, CPU, processes and disk use now, against its limits.",
            obj(json!({ "name": proj() }), &["name"]), |a| get(format!("/sites/{}/usage", path_arg(a, "name")?))),
        tool!("get_limits", "Resource limits", Read, false,
            "A project's resource limits (RAM, CPU, processes, disk, build limits), the presets, and how much room the server has.",
            obj(json!({ "name": proj() }), &["name"]), |a| get(format!("/sites/{}/limits", path_arg(a, "name")?))),
        tool!("project_databases", "Project databases", Read, false,
            "Databases of one project (names, users, sizes). No passwords; see database_password.",
            obj(json!({ "name": proj() }), &["name"]), |a| get(format!("/sites/{}/databases", path_arg(a, "name")?))),
        tool!("database_tables", "Database tables", Read, false,
            "Tables of a database with row counts and sizes. Give 'name' for a project's database, leave it out for a standalone one.",
            obj(json!({ "name": proj(), "database": s("Database name.") }), &["database"]),
            |a| match a.get("name").and_then(Value::as_str).filter(|x| !x.is_empty()) {
                Some(n) => get(format!("/sites/{}/databases/{}/tables", seg(n)?, path_arg(a, "database")?)),
                None => get(format!("/databases/standalone/{}/tables", path_arg(a, "database")?)),
            }),
        tool!("backups_overview", "Backups overview", Read, false,
            "Backup storage (local, S3, Google Drive), schedules and the latest backup of every project.",
            none(), |_| get("/backups".into())),
        tool!("remote_backups", "Remote backups", Read, false,
            "Backups of a project kept on the remote storage (S3 or Google Drive).",
            obj(json!({ "name": proj() }), &["name"]), |a| get(format!("/sites/{}/backups/remote", path_arg(a, "name")?))),
        tool!("github_repos", "GitHub repositories", Read, false,
            "Repositories the panel's GitHub connection can deploy from (owner/repo, default branch).",
            none(), |_| get("/github/repos".into())),
        tool!("github_branches", "GitHub branches", Read, false,
            "Branches of one repository.",
            obj(json!({ "repo": s("owner/repo") }), &["repo"]),
            |a| {
                let r = req_str(a, "repo")?;
                let (o, n) = r.split_once('/').ok_or("'repo' must be owner/repo.")?;
                get(format!("/github/repos/{}/{}/branches", seg(o)?, seg(n)?))
            }),
        // ----- read: containers -----
        tool!("container_runtime", "Container runtime", Read, false,
            "Whether Podman (rootless containers) is installed and ready.",
            none(), |_| get("/containers/runtime".into())),
        tool!("list_containers", "List container projects", Read, false,
            "All container projects (Compose apps and AI agents) with state and domains.",
            none(), |_| get("/containers".into())),
        tool!("get_container", "Container project details", Read, false,
            "Details of one container project.",
            obj(json!({ "name": ctr() }), &["name"]), |a| get(format!("/containers/{}", path_arg(a, "name")?))),
        tool!("container_status", "Container status", Read, false,
            "State of each service (container) of a container project.",
            obj(json!({ "name": ctr() }), &["name"]), |a| get(format!("/containers/{}/status", path_arg(a, "name")?))),
        tool!("container_logs", "Container logs", Read, false,
            "Last lines of one service's log in a container project.",
            obj(json!({ "name": ctr(), "service": s("Service name from compose.yml (see container_status)."), "lines": n(10, 2000, "How many lines, at least 10. Default 200.") }), &["name", "service"]),
            |a| get(format!("/containers/{}/logs?service={}&lines={}", path_arg(a, "name")?, path_arg(a, "service")?, opt_u64(a, "lines", 2000)?.unwrap_or(200).max(10)))),
        tool!("container_templates", "AI agent templates", Read, false,
            "The AI-agent templates (Hermes Agent, OpenClaw, n8n) with the settings and secrets each one needs. Read this before container_create with mode 'agent'.",
            none(), |_| get("/containers/templates".into())),
        tool!("container_catalog", "Compose template catalog", Read, false,
            "Ready Compose app templates (databases, tools, apps) that can be created with container_create.",
            none(), |_| get("/containers/catalog".into())),
        tool!("container_catalog_compose", "Compose template file", Read, false,
            "The compose.yml and .env of one catalog template, ready to pass to container_create.",
            obj(json!({ "id": s("Template id from container_catalog."), "domain": s("Optional domain to fill in.") }), &["id"]),
            |a| {
                let id = path_arg(a, "id")?;
                match a.get("domain").and_then(Value::as_str).filter(|d| !d.is_empty()) {
                    Some(d) => get(format!("/containers/catalog/{id}?domain={}", seg(d)?)),
                    None => get(format!("/containers/catalog/{id}")),
                }
            }),
        // ----- operate: projects -----
        tool!("create_project", "Create project", Operate, false,
            "Create a website, app or bot project. kind: static, wordpress, laravel, node, python, rust or bot. Node/Python/Rust/bot need 'app' with start_cmd (bots: set node for a Node.js bot, leave it out for Python). Rust (Laravel for Rust) is a compiled Linux program: upload a zip built for Linux (start_cmd like './laravel-store serve --port {port}'), or set build_cmd 'cargo install --path . --root . --locked' with start_cmd './bin/<program> serve --port {port}' to build from GitHub on the server (needs ~2 GB free RAM). worker_cmd and scheduler_cmd run a queue worker / scheduler as their own services. Point the domain's DNS A record at the server first (dns_check), then issue_ssl. Deploy code with deploy_zip or git_connect + git_deploy; static and WordPress files go in with write_file.",
            obj(json!({
                "name": s("Short name: 3-20 lowercase letters and digits, starting with a letter, e.g. 'shop'. Becomes the Linux user np_<name>; cannot be changed later."),
                "kind": e(&["static", "wordpress", "laravel", "node", "python", "rust", "bot"], "Project kind."),
                "domain": s("Main domain, e.g. shop.example.com. Empty for bots, or with temp_domain."),
                "temp_domain": b("Use a free temporary domain <name>.<server-ip>.sslip.io instead of 'domain' (works at once, no DNS; HTTPS is set up by itself). Add the real domain later with add_domain."),
                "display_name": s("Optional display name."),
                "www_redirect": b("Redirect www to the main domain. Default true."),
                "php": e(&["7.4", "8.0", "8.1", "8.2", "8.3", "8.4"], "PHP version (WordPress, Laravel)."),
                "bot_platform": e(&["telegram", "discord"], "Bots only."),
                "folder": s("Optional folder name to put the project in."),
                "app": {
                    "type": "object", "additionalProperties": false,
                    "description": "Node.js, Python, Rust and bot projects.",
                    "properties": {
                        "node": e(&["18", "20", "22", "24"], "Node.js major version (Node apps and Node bots)."),
                        "install_cmd": s("e.g. 'npm ci' or 'pip install -r requirements.txt' (Python runs in its own venv)."),
                        "build_cmd": s("e.g. 'npm run build'. Optional."),
                        "start_cmd": s("One program and its arguments, no shell (no &&, |, $()). e.g. 'node server.js', 'gunicorn -b 127.0.0.1:{port} app:app', 'python bot.py'. Web apps must listen on 127.0.0.1 and the port in $PORT (or write {port})."),
                        "health_path": s("HTTP path checked after deploy. Default '/'."),
                        "worker_cmd": s("Optional queue worker run as its own service, e.g. './laravel-store queue:work'. No {port}."),
                        "scheduler_cmd": s("Optional scheduler run as its own service, e.g. './laravel-store schedule:work'. No {port}.")
                    },
                    "required": ["start_cmd"]
                }
            }), &["name", "kind"]),
            |a| {
                seg(req_str(a, "name")?)?;
                let mut body = pick(a, &["name", "kind", "domain", "temp_domain", "display_name", "www_redirect", "php", "bot_platform", "folder"]);
                if let Some(Value::Object(app)) = a.get("app") {
                    body["app"] = pick(app, &["node", "install_cmd", "build_cmd", "start_cmd", "health_path", "worker_cmd", "scheduler_cmd"]);
                }
                one(Method::POST, "/sites".into(), Payload::Json(body))
            }),
        tool!("update_app_settings", "Change app settings", Operate, false,
            "Change the Node version and install, build and start commands of an app or bot project. Takes effect at the next deploy.",
            obj(json!({
                "name": proj(),
                "node": e(&["18", "20", "22", "24"], "Node.js major version."),
                "install_cmd": s("Install command."), "build_cmd": s("Build command."),
                "start_cmd": s("Start command."), "health_path": s("Health check path."),
                "worker_cmd": s("Optional queue worker command (its own service)."), "scheduler_cmd": s("Optional scheduler command (its own service).")
            }), &["name", "start_cmd"]),
            |a| one(Method::PUT, format!("/sites/{}/app", path_arg(a, "name")?), Payload::Json(pick(a, &["node", "install_cmd", "build_cmd", "start_cmd", "health_path", "worker_cmd", "scheduler_cmd"])))),
        tool!("deploy_zip", "Deploy a zip", Operate, false,
            "Deploy code to a Laravel, Node.js, Python, Rust or bot project from a .zip file (base64, at most 25 MB; one top folder is stripped; leave out node_modules, venv and .git). Waits for the build and health check and returns the result with the end of the build log. If it fails the old release stays live. For bigger projects use git_connect + git_deploy.",
            obj(json!({ "name": proj(), "zip_base64": s("The .zip file, base64-encoded."), "wait_secs": waits(DEPLOY_WAIT) }), &["name", "zip_base64"]),
            |a| {
                let name = path_arg(a, "name")?;
                let b64 = req_str(a, "zip_base64")?;
                if b64.len() > MAX_ZIP / 3 * 4 + 1024 {
                    return Err("The zip is larger than 25 MB. Use git_connect and git_deploy instead.".into());
                }
                let clean: String = b64.chars().filter(|c| !c.is_ascii_whitespace()).collect();
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(clean.as_bytes())
                    .map_err(|_| "zip_base64 is not valid base64.".to_string())?;
                if bytes.len() > MAX_ZIP {
                    return Err("The zip is larger than 25 MB. Use git_connect and git_deploy instead.".into());
                }
                if !bytes.starts_with(b"PK") {
                    return Err("This is not a .zip file.".into());
                }
                let start = Call { method: Method::POST, path: format!("/sites/{name}/deploy"), payload: Payload::Zip(bytes) };
                Ok(Plan::Special(Special::WaitDeploy { name, start: Some(start), release: None, wait_secs: wait_arg(a, DEPLOY_WAIT)? }))
            }),
        tool!("git_connect", "Connect a GitHub repo", Operate, false,
            "Set the GitHub repository and branch an app project deploys from. GitHub must be connected in the panel's Settings first.",
            obj(json!({ "name": proj(), "repo": s("owner/repo"), "branch": s("Branch, e.g. main.") }), &["name", "repo", "branch"]),
            |a| one(Method::PUT, format!("/sites/{}/git", path_arg(a, "name")?), Payload::Json(pick(a, &["repo", "branch"])))),
        tool!("git_deploy", "Deploy from GitHub", Operate, false,
            "Deploy the latest commit of the connected branch (or a given commit; see git_status). Waits like deploy_zip and returns the result with the end of the build log.",
            obj(json!({ "name": proj(), "sha": s("Optional full or short commit SHA."), "wait_secs": waits(DEPLOY_WAIT) }), &["name"]),
            |a| {
                let name = path_arg(a, "name")?;
                let start = Call { method: Method::POST, path: format!("/sites/{name}/git/deploy"), payload: Payload::Json(pick(a, &["sha"])) };
                Ok(Plan::Special(Special::WaitDeploy { name, start: Some(start), release: None, wait_secs: wait_arg(a, DEPLOY_WAIT)? }))
            }),
        tool!("app_control", "Start, stop or restart an app", Operate, false,
            "Start, stop or restart a Node.js, Python, Rust or bot project (its worker and scheduler follow).",
            obj(json!({ "name": proj(), "action": e(&["start", "stop", "restart"], "What to do.") }), &["name", "action"]),
            |a| {
                let act = match req_str(a, "action")? {
                    x @ ("start" | "stop" | "restart") => x,
                    _ => return Err("'action' must be start, stop or restart.".into()),
                };
                one(Method::POST, format!("/sites/{}/app/{act}", path_arg(a, "name")?), Payload::None)
            }),
        tool!("get_env", "Read env vars", Operate, false,
            "Environment variables of an app or bot project, with their values (they can be secrets).",
            obj(json!({ "name": proj() }), &["name"]), |a| get(format!("/sites/{}/env", path_arg(a, "name")?))),
        tool!("set_env", "Set env vars", Operate, false,
            "Add or change environment variables of an app or bot project; other variables stay. 'unset' removes names. Restart the app (app_control) or deploy for it to see the change.",
            obj(json!({ "name": proj(), "set": map("Variables to add or change, NAME: value."), "unset": { "type": "array", "items": { "type": "string" }, "description": "Names to remove." } }), &["name"]),
            |a| {
                let name = path_arg(a, "name")?;
                let set = pairs(a.get("set"), "set")?;
                let unset = match a.get("unset") {
                    None | Some(Value::Null) => vec![],
                    Some(Value::Array(v)) => v.iter().map(|x| x.as_str().map(str::to_string).ok_or("'unset' must be a list of names.".to_string())).collect::<Result<_, _>>()?,
                    Some(_) => return Err("'unset' must be a list of names.".into()),
                };
                if set.is_empty() && unset.is_empty() {
                    return Err("Give 'set' or 'unset'.".into());
                }
                Ok(Plan::Special(Special::MergeEnv { name, set, unset }))
            }),
        tool!("read_file", "Read a file", Operate, false,
            "Text of one file in a project's folder (up to the panel's editor limit). Config files can hold secrets. For Node.js, Python and bot projects read releases/<release id>/<file>, not current/<file> (links are not followed).",
            obj(json!({ "name": proj(), "path": s("File inside the project, e.g. 'package.json' or 'wp-config.php'.") }), &["name", "path"]),
            |a| {
                let p = rel_path(a, "path")?;
                if p.is_empty() {
                    return Err("Give the 'path' of a file.".into());
                }
                get(format!("/sites/{}/files/read?path={}", path_arg(a, "name")?, qv(&p)))
            }),
        tool!("create_cron", "Add a cron job", Operate, false,
            "Add a scheduled job that runs as the project's own Linux user. schedule is a 5-field cron line, e.g. '*/15 * * * *'.",
            obj(json!({ "name": proj(), "schedule": s("Cron schedule, 5 fields, e.g. '0 3 * * *'."), "command": s("Command, run in the project folder as the project user."), "timeout_secs": n(10, 86400, "Stop the job after this long. Default 3600."), "enabled": b("Default true.") }), &["name", "schedule", "command"]),
            |a| one(Method::POST, format!("/sites/{}/cron", path_arg(a, "name")?), Payload::Json(pick(a, &["schedule", "command", "timeout_secs", "enabled"])))),
        tool!("set_bandwidth_limit", "Set a bandwidth limit", Operate, false,
            "Set a project's monthly bandwidth limit in GB (0 removes it). Alerts go out at 80% and 100%. stop true pauses the project when the limit is reached (its website shows a 'limit reached' page, a bot or container project stops) until the next billing month or until the limit is raised.",
            obj(json!({ "name": proj(), "container": b("true for a container project. Default false."), "monthly_gb": n(0, 1_000_000, "GB per billing month; 0 = no limit."), "stop": b("Pause the project when the limit is reached. Default false.") }), &["name", "monthly_gb"]),
            |a| {
                let name = path_arg(a, "name")?;
                let gb = opt_u64(a, "monthly_gb", 1_000_000)?.ok_or("Give 'monthly_gb'.")?;
                let stop = opt_bool(a, "stop")?.unwrap_or(false);
                let base = if opt_bool(a, "container")?.unwrap_or(false) { "containers" } else { "sites" };
                one(Method::PUT, format!("/{base}/{name}/bandwidth"), Payload::Json(json!({ "monthly_gb": gb, "stop": stop && gb > 0 })))
            }),
        tool!("rollback_release", "Roll back to a release", Operate, false,
            "Make an earlier release of an app project live again.",
            obj(json!({ "name": proj(), "release": s("Release id from list_releases.") }), &["name", "release"]),
            |a| one(Method::POST, format!("/sites/{}/releases/{}/rollback", path_arg(a, "name")?, path_arg(a, "release")?), Payload::None)),
        tool!("add_domain", "Add a domain", Operate, false,
            "Add another domain to a project.",
            obj(json!({ "name": proj(), "domain": s("e.g. www2.example.com") }), &["name", "domain"]),
            |a| one(Method::POST, format!("/sites/{}/domains", path_arg(a, "name")?), Payload::Json(pick(a, &["domain"])))),
        tool!("add_temp_domain", "Add a temporary domain", Operate, false,
            "Give a project a free temporary domain <name>.<server-ip>.sslip.io (one per project; works without DNS). Remove it later with remove_domain.",
            obj(json!({ "name": proj() }), &["name"]),
            |a| one(Method::POST, format!("/sites/{}/domains/temp", path_arg(a, "name")?), Payload::None)),
        tool!("issue_ssl", "Get an SSL certificate", Operate, false,
            "Get a free Let's Encrypt certificate for a project's domains. method 'http' needs the domains to point at this server; 'cloudflare' needs a Cloudflare token in Settings.",
            obj(json!({ "name": proj(), "method": e(&["http", "cloudflare"], "Default http."), "skip_dns_check": b("Skip the check that domains point here.") }), &["name"]),
            |a| {
                let mut body = pick(a, &["method", "skip_dns_check"]);
                if body.get("method").is_none() {
                    body["method"] = json!("http");
                }
                one(Method::POST, format!("/sites/{}/ssl", path_arg(a, "name")?), Payload::Json(body))
            }),
        tool!("create_backup", "Create a backup", Operate, false,
            "Make a backup of a project now (files and databases).",
            obj(json!({ "name": proj() }), &["name"]), |a| one(Method::POST, format!("/sites/{}/backups", path_arg(a, "name")?), Payload::None)),
        tool!("create_database", "Create a project database", Operate, false,
            "Create a MySQL/MariaDB database and user for a project. The name becomes <project>_<suffix>. Returns the password once.",
            obj(json!({ "name": proj(), "suffix": s("Short suffix, e.g. 'main'.") }), &["name", "suffix"]),
            |a| one(Method::POST, format!("/sites/{}/databases", path_arg(a, "name")?), Payload::Json(pick(a, &["suffix"])))),
        tool!("create_standalone_database", "Create a standalone database", Operate, false,
            "Create a database that belongs to no project. Returns the password once.",
            obj(json!({ "name": s("Database name."), "engine": e(&["mysql", "postgres"], "Default mysql (MariaDB).") }), &["name"]),
            |a| one(Method::POST, "/databases".into(), Payload::Json(pick(a, &["name", "engine"])))),
        tool!("install_node", "Install a Node.js version", Operate, false,
            "Install a Node.js major version on the server.",
            obj(json!({ "version": e(&["18", "20", "22", "24"], "Major version.") }), &["version"]),
            |a| one(Method::POST, "/runtimes/node".into(), Payload::Json(pick(a, &["version"])))),
        tool!("service_restart", "Restart a server service", Operate, false,
            "Restart or reload one of the panel's system services.",
            obj(json!({ "service": e(&["nginx", "open_lite_speed", "mariadb", "postgresql", "redis", "fail2ban", "clamav"], "Service."), "action": e(&["restart", "reload"], "Default restart.") }), &["service"]),
            |a| {
                let act = match a.get("action").and_then(Value::as_str).unwrap_or("restart") {
                    x @ ("restart" | "reload") => x,
                    _ => return Err("'action' must be restart or reload.".into()),
                };
                one(Method::POST, format!("/server/services/{}/{act}", path_arg(a, "service")?), Payload::None)
            }),
        // ----- operate: files, PHP sites, cron, limits, databases, staging -----
        tool!("write_file", "Write a file", Operate, false,
            "Create or replace one file in a project's folder (runs as the project's user). Give 'content' for text or 'content_base64' for any file, at most 5 MB. Saving a Laravel .env refreshes Laravel's cached settings. Node.js/Python/bot code changes need a deploy instead (files under releases/ are replaced by the next deploy).",
            obj(json!({ "name": proj(), "path": s("File inside the project, e.g. 'public/index.html', or 'app/.env' for Laravel."), "content": s("New text of the file."), "content_base64": s("New bytes, base64.") }), &["name", "path"]),
            |a| {
                let name = path_arg(a, "name")?;
                let p = rel_path(a, "path")?;
                if p.is_empty() {
                    return Err("Give the 'path' of a file.".into());
                }
                let bytes = match (a.get("content").and_then(Value::as_str), a.get("content_base64").and_then(Value::as_str)) {
                    (Some(t), None) => t.as_bytes().to_vec(),
                    (None, Some(b)) => base64::engine::general_purpose::STANDARD
                        .decode(b.chars().filter(|c| !c.is_ascii_whitespace()).collect::<String>())
                        .map_err(|_| "content_base64 is not valid base64.".to_string())?,
                    _ => return Err("Give either 'content' or 'content_base64'.".into()),
                };
                if bytes.len() > MAX_WRITE {
                    return Err("The file is larger than 5 MB.".into());
                }
                one(Method::POST, format!("/sites/{name}/files/upload?path={}", qv(&p)), Payload::Raw(bytes))
            }),
        tool!("file_op", "File operation", Operate, false,
            "Change files in a project's folder (as the project's user): mkdir, create (empty file), rename (from -> to), chmod (mode like '644'), zip (paths -> dest .zip), unzip (path -> dest folder; existing files are replaced). Deleting is delete_files.",
            obj(json!({
                "name": proj(),
                "op": e(&["mkdir", "create", "rename", "chmod", "zip", "unzip"], "What to do."),
                "path": s("mkdir, create, chmod, unzip: the path."),
                "from": s("rename: old path."), "to": s("rename: new path."),
                "mode": s("chmod: octal permission bits, e.g. '644' or '755'."),
                "paths": { "type": "array", "items": { "type": "string" }, "description": "zip: files and folders to put in the zip." },
                "dest": s("zip: the new .zip file; unzip: the folder to extract into.")
            }), &["name", "op"]),
            |a| {
                let name = path_arg(a, "name")?;
                let body = match req_str(a, "op")? {
                    o @ ("mkdir" | "create") => json!({ "op": o, "path": nonempty(rel_path(a, "path")?, "path")? }),
                    "rename" => json!({ "op": "rename", "from": nonempty(rel_path(a, "from")?, "from")?, "to": nonempty(rel_path(a, "to")?, "to")? }),
                    "chmod" => {
                        let m = req_str(a, "mode")?;
                        let mode = u32::from_str_radix(m, 8).ok().filter(|m| *m <= 0o777).ok_or("'mode' must be octal like '644'.")?;
                        json!({ "op": "chmod", "path": nonempty(rel_path(a, "path")?, "path")?, "mode": mode })
                    }
                    "zip" => json!({ "op": "zip", "paths": rel_paths(a, "paths")?, "dest": nonempty(rel_path(a, "dest")?, "dest")? }),
                    "unzip" => json!({ "op": "unzip", "path": nonempty(rel_path(a, "path")?, "path")?, "dest": rel_path(a, "dest")? }),
                    _ => return Err("'op' must be mkdir, create, rename, chmod, zip or unzip.".into()),
                };
                one(Method::POST, format!("/sites/{name}/files/op"), Payload::Json(body))
            }),
        tool!("clear_cache", "Clear cache & reload", Operate, false,
            "Laravel: clear and rebuild config, route and view caches. WordPress: flush its cache. Then reload PHP. Use after changing settings or code on these sites.",
            obj(json!({ "name": proj() }), &["name"]), |a| one(Method::POST, format!("/sites/{}/clear-cache", path_arg(a, "name")?), Payload::None)),
        tool!("update_project_settings", "Change site settings", Operate, false,
            "Website settings: www redirect, PHP version, and for PHP sites the upload size, max run time and memory.",
            obj(json!({ "name": proj(), "www_redirect": b("Redirect www to the main domain."), "php": e(&["7.4", "8.0", "8.1", "8.2", "8.3", "8.4"], "PHP version."), "upload_mb": n(1, 4096, "PHP upload limit, MB."), "max_exec_secs": n(1, 3600, "PHP max run time, seconds."), "php_memory_mb": n(16, 4096, "PHP memory limit, MB.") }), &["name", "www_redirect"]),
            |a| one(Method::PUT, format!("/sites/{}/settings", path_arg(a, "name")?), Payload::Json(pick(a, &["www_redirect", "php", "upload_mb", "max_exec_secs", "php_memory_mb"])))),
        tool!("make_primary_domain", "Make a domain primary", Operate, false,
            "Make one of a project's domains its main domain.",
            obj(json!({ "name": proj(), "domain": s("A domain the project already has.") }), &["name", "domain"]),
            |a| one(Method::POST, format!("/sites/{}/domains/{}/primary", path_arg(a, "name")?, path_arg(a, "domain")?), Payload::None)),
        tool!("set_limits", "Change resource limits", Operate, false,
            "Change a project's resource limits. Give a preset (tiny, small, medium, large, unlimited), or single values (the rest stay as they are). See get_limits first.",
            obj(json!({
                "name": proj(),
                "preset": e(&["tiny", "small", "medium", "large", "unlimited"], "Use a preset's values."),
                "memory_mb": n(0, 1_048_576, "RAM limit, MB (0 = none)."), "cpu_percent": n(0, 10_000, "100 = one CPU core (0 = none)."),
                "tasks": n(0, 100_000, "Max processes (0 = none)."), "disk_mb": n(0, 100_000_000, "Disk alert size, MB (0 = none)."),
                "build_memory_mb": n(0, 1_048_576, "RAM for install/build steps, MB."), "build_timeout_secs": n(0, 86_400, "Time for install/build steps.")
            }), &["name"]),
            |a| {
                let mut fields = Map::new();
                for k in ["memory_mb", "cpu_percent", "tasks", "disk_mb", "build_memory_mb", "build_timeout_secs"] {
                    if let Some(v) = opt_u64(a, k, 100_000_000)? {
                        fields.insert(k.into(), json!(v));
                    }
                }
                let preset = a.get("preset").and_then(Value::as_str).map(str::to_string);
                if preset.is_none() && fields.is_empty() {
                    return Err("Give a preset or at least one value.".into());
                }
                Ok(Plan::Special(Special::MergeLimits { name: path_arg(a, "name")?, preset, fields }))
            }),
        tool!("cron_job", "Change or run a cron job", Operate, false,
            "update: replace a job's schedule, command, timeout and on/off. run: run a job once now. See list_cron for job ids.",
            obj(json!({ "name": proj(), "job": n(1, 1_000_000, "Job id from list_cron."), "action": e(&["update", "run"], "What to do."), "schedule": s("update: 5-field cron schedule."), "command": s("update: command."), "timeout_secs": n(10, 86400, "update: time limit."), "enabled": b("update: on or off.") }), &["name", "job", "action"]),
            |a| {
                let name = path_arg(a, "name")?;
                let job = opt_u64(a, "job", 1_000_000)?.ok_or("Give the 'job' id from list_cron.")?;
                match req_str(a, "action")? {
                    "run" => one(Method::POST, format!("/sites/{name}/cron/{job}/run"), Payload::None),
                    "update" => {
                        req_str(a, "schedule")?;
                        req_str(a, "command")?;
                        one(Method::PUT, format!("/sites/{name}/cron/{job}"), Payload::Json(pick(a, &["schedule", "command", "timeout_secs", "enabled"])))
                    }
                    _ => Err("'action' must be update or run.".into()),
                }
            }),
        tool!("database_password", "Database password", Operate, false,
            "The password of a database user (a secret; give it only to the app that needs it). Give 'name' for a project's database, leave it out for a standalone one.",
            obj(json!({ "name": proj(), "database": s("Database name.") }), &["database"]),
            |a| match a.get("name").and_then(Value::as_str).filter(|x| !x.is_empty()) {
                Some(n) => get(format!("/sites/{}/databases/{}/password", seg(n)?, path_arg(a, "database")?)),
                None => get(format!("/databases/standalone/{}/password", path_arg(a, "database")?)),
            }),
        tool!("connect_database", "Connect a database to an app", Operate, false,
            "Put a standalone database's connection settings into a Node.js, Python, Rust or bot project's environment (DATABASE_URL and friends). Restart or deploy the app afterwards.",
            obj(json!({ "database": s("Standalone database name."), "project": s("App project name.") }), &["database", "project"]),
            |a| {
                seg(req_str(a, "project")?)?;
                one(Method::POST, format!("/databases/standalone/{}/connect", path_arg(a, "database")?), Payload::Json(pick(a, &["project"])))
            }),
        tool!("enable_redis", "Turn on Redis for a project", Operate, false,
            "Give a project its own Redis user and password (Redis must be installed: server_software).",
            obj(json!({ "name": proj() }), &["name"]), |a| one(Method::POST, format!("/sites/{}/redis", path_arg(a, "name")?), Payload::None)),
        tool!("wordpress", "WordPress tools", Operate, false,
            "WordPress maintenance with WP-CLI: info (version), list_admins, core_update, plugin_update_all, search_replace (from -> to in the database; dry_run true by default, set false to change). Make a backup first (create_backup) before updates.",
            obj(json!({ "name": proj(), "action": e(&["info", "list_admins", "core_update", "plugin_update_all", "search_replace"], "What to do."), "from": s("search_replace: old text."), "to": s("search_replace: new text."), "dry_run": b("search_replace: only count. Default true.") }), &["name", "action"]),
            |a| {
                let body = match req_str(a, "action")? {
                    x @ ("info" | "list_admins" | "core_update" | "plugin_update_all") => json!({ "action": x }),
                    "search_replace" => json!({ "action": "search_replace", "from": req_str(a, "from")?, "to": req_str(a, "to")?, "dry_run": opt_bool(a, "dry_run")?.unwrap_or(true) }),
                    _ => return Err("'action' must be info, list_admins, core_update, plugin_update_all or search_replace.".into()),
                };
                one(Method::POST, format!("/sites/{}/wordpress/cli", path_arg(a, "name")?), Payload::Json(body))
            }),
        tool!("wordpress_install", "Install WordPress", Operate, false,
            "Install WordPress on an empty WordPress project (downloads it, makes the database, sets the admin). Use a strong random admin password and tell the owner.",
            obj(json!({ "name": proj(), "title": s("Site title."), "admin_user": s("Admin user name."), "admin_email": s("Admin email."), "admin_password": s("Admin password, at least 12 characters.") }), &["name", "title", "admin_user", "admin_email", "admin_password"]),
            |a| one(Method::POST, format!("/sites/{}/wordpress/install", path_arg(a, "name")?), Payload::Json(pick(a, &["title", "admin_user", "admin_email", "admin_password"])))),
        tool!("create_staging", "Make a staging copy", Operate, false,
            "Copy a project (files and databases) to a new staging project to try changes safely. Later push_staging copies it back over the live one.",
            obj(json!({ "name": proj(), "domain": s("Optional domain for the copy.") }), &["name"]),
            |a| one(Method::POST, format!("/sites/{}/staging", path_arg(a, "name")?), Payload::Json(pick(a, &["domain"])))),
        tool!("clone_project", "Clone a project", Operate, false,
            "Copy a project (files and databases) to a new project with its own name and domain.",
            obj(json!({ "name": proj(), "new_name": s("Name of the copy."), "domain": s("Domain of the copy.") }), &["name", "new_name", "domain"]),
            |a| {
                let body = json!({ "name": seg(req_str(a, "new_name")?)?, "domain": req_str(a, "domain")? });
                one(Method::POST, format!("/sites/{}/clone", path_arg(a, "name")?), Payload::Json(body))
            }),
        // ----- operate: containers -----
        tool!("container_install_runtime", "Install Podman", Operate, false,
            "Install Podman (rootless containers) so container projects can run.",
            none(), |_| one(Method::POST, "/containers/runtime/install".into(), Payload::None)),
        tool!("container_create", "Create a container project", Operate, false,
            "Create a Compose app (mode 'compose', give compose.yml and optional .env; see container_catalog) or an AI agent (mode 'agent', give template and its settings/secrets; see container_templates). The compose file is checked: no privileged mode, host mounts or host network. Set start true to start it right away.",
            obj(json!({
                "name": s("Short name: 3-20 lowercase letters and digits, starting with a letter."),
                "mode": e(&["compose", "agent"], "Compose app or AI agent."),
                "template": e(&["hermes", "openclaw", "n8n"], "AI agent template (mode 'agent')."),
                "compose": s("compose.yml text (mode 'compose')."),
                "env": s(".env text (mode 'compose'). Optional."),
                "port": n(1024, 65535, "Local port the domain points to. Optional."),
                "domain": s("Optional domain."),
                "temp_domain": b("Use a free temporary domain <name>.<server-ip>.sslip.io instead of 'domain' (works at once, no DNS; HTTPS is set up by itself)."),
                "display_name": s("Optional display name."),
                "settings": map("Agent settings, NAME: value."),
                "secrets": map("Agent secrets (API keys), NAME: value. Stored encrypted."),
                "dashboard_password": s("Optional dashboard password for agents that have one."),
                "preset": e(&["tiny", "small", "medium", "large", "unlimited"], "Resource limits preset."),
                "folder": s("Optional folder name."),
                "start": b("Start after creating. Default false.")
            }), &["name", "mode"]),
            |a| {
                seg(req_str(a, "name")?)?;
                let mut body = pick(a, &["name", "mode", "template", "compose", "env", "port", "domain", "temp_domain", "display_name", "dashboard_password", "preset", "folder", "start"]);
                let settings = pairs(a.get("settings"), "settings")?;
                let secrets = pairs(a.get("secrets"), "secrets")?;
                if !settings.is_empty() {
                    body["settings"] = pairs_json(&settings);
                }
                if !secrets.is_empty() {
                    body["secrets"] = pairs_json(&secrets);
                }
                one(Method::POST, "/containers".into(), Payload::Json(body))
            }),
        tool!("container_get_compose", "Read compose file", Operate, false,
            "The compose.yml and .env of a Compose app (the .env can hold secrets).",
            obj(json!({ "name": ctr() }), &["name"]), |a| get(format!("/containers/{}/source", path_arg(a, "name")?))),
        tool!("container_update_compose", "Change compose file", Operate, false,
            "Replace the compose.yml (and .env) of a Compose app. Checked like on create. Restart it (container_action) to apply.",
            obj(json!({ "name": ctr(), "compose": s("compose.yml text."), "env": s(".env text."), "port": n(1024, 65535, "Local port the domain points to.") }), &["name", "compose"]),
            |a| one(Method::PUT, format!("/containers/{}/source", path_arg(a, "name")?), Payload::Json(pick(a, &["compose", "env", "port"])))),
        tool!("container_set_agent", "Change AI agent settings", Operate, false,
            "Change the settings and secrets of an AI agent project. Secrets not given stay as they are.",
            obj(json!({ "name": ctr(), "settings": map("Settings, NAME: value (replaces all settings)."), "secrets": map("Secrets to set, NAME: value."), "dashboard_password": s("New dashboard password.") }), &["name"]),
            |a| {
                let mut body = pick(a, &["dashboard_password"]);
                if a.get("settings").is_some() {
                    body["settings"] = pairs_json(&pairs(a.get("settings"), "settings")?);
                }
                body["secrets"] = pairs_json(&pairs(a.get("secrets"), "secrets")?);
                one(Method::PUT, format!("/containers/{}/agent", path_arg(a, "name")?), Payload::Json(body))
            }),
        tool!("container_set_domains", "Set container domains", Operate, false,
            "Set the domains of a container project (replaces the list; an empty list removes the website).",
            obj(json!({ "name": ctr(), "domains": { "type": "array", "items": { "type": "string" } }, "www_redirect": b("Redirect www. Default false.") }), &["name", "domains"]),
            |a| one(Method::PUT, format!("/containers/{}/domains", path_arg(a, "name")?), Payload::Json(pick(a, &["domains", "www_redirect"])))),
        tool!("container_add_temp_domain", "Add a temporary domain to a container project", Operate, false,
            "Give a container project a free temporary domain <name>.<server-ip>.sslip.io (one per project; works without DNS; HTTPS is set up by itself). Remove it later with container_set_domains.",
            obj(json!({ "name": ctr() }), &["name"]),
            |a| one(Method::POST, format!("/containers/{}/domains/temp", path_arg(a, "name")?), Payload::None)),
        tool!("container_action", "Run, stop or update containers", Operate, false,
            "up: start (and at every boot). down: stop. restart. pull: download images again and restart. rebuild: build and restart. update: backup, newer images, health check, roll back on failure.",
            obj(json!({ "name": ctr(), "action": e(&["up", "down", "restart", "pull", "rebuild", "update"], "What to do."), "wait": b("Wait until done. Default true.") }), &["name", "action"]),
            |a| {
                let act = match req_str(a, "action")? {
                    x @ ("up" | "down" | "restart" | "pull" | "rebuild" | "update") => x,
                    _ => return Err("'action' must be up, down, restart, pull, rebuild or update.".into()),
                };
                let wait = opt_bool(a, "wait")?.unwrap_or(true);
                one(Method::POST, format!("/containers/{}/action/{act}?wait={wait}", path_arg(a, "name")?), Payload::None)
            }),
        tool!("container_issue_ssl", "SSL for a container project", Operate, false,
            "Get a Let's Encrypt certificate for a container project's domains.",
            obj(json!({ "name": ctr(), "cloudflare": b("Use the Cloudflare DNS check. Default false.") }), &["name"]),
            |a| one(Method::POST, format!("/containers/{}/ssl", path_arg(a, "name")?), Payload::Json(pick(a, &["cloudflare"])))),
        // ----- full: destructive -----
        tool!("delete_project", "Delete a project", Full, true,
            "Delete a project with its files, databases, Linux user and website config. Cannot be undone. 'confirm' must repeat the project name.",
            obj(json!({ "name": proj(), "confirm": confirm("project name") }), &["name", "confirm"]),
            |a| one(Method::DELETE, format!("/sites/{}", path_arg(a, "name")?), Payload::Json(pick(a, &["confirm"])))),
        tool!("delete_container", "Delete a container project", Full, true,
            "Delete a container project with its containers, images and data. Cannot be undone. 'confirm' must repeat the name.",
            obj(json!({ "name": ctr(), "confirm": confirm("project name") }), &["name", "confirm"]),
            |a| one(Method::DELETE, format!("/containers/{}", path_arg(a, "name")?), Payload::Json(pick(a, &["confirm"])))),
        tool!("delete_database", "Delete a project database", Full, true,
            "Delete a project's database and its user. 'confirm' must repeat the database name.",
            obj(json!({ "name": proj(), "database": s("Database name."), "confirm": confirm("database name") }), &["name", "database", "confirm"]),
            |a| one(Method::DELETE, format!("/sites/{}/databases/{}", path_arg(a, "name")?, path_arg(a, "database")?), Payload::Json(pick(a, &["confirm"])))),
        tool!("delete_standalone_database", "Delete a standalone database", Full, true,
            "Delete a standalone database. 'confirm' must repeat the database name.",
            obj(json!({ "database": s("Database name."), "confirm": confirm("database name") }), &["database", "confirm"]),
            |a| one(Method::DELETE, format!("/databases/standalone/{}", path_arg(a, "database")?), Payload::Json(pick(a, &["confirm"])))),
        tool!("restore_backup", "Restore a backup", Full, true,
            "Replace a project's files and databases with a local backup (see list_backups).",
            obj(json!({ "name": proj(), "file": s("Backup file name from list_backups.") }), &["name", "file"]),
            |a| one(Method::POST, format!("/sites/{}/backups/{}/restore", path_arg(a, "name")?, path_arg(a, "file")?), Payload::None)),
        tool!("remove_domain", "Remove a domain", Full, true,
            "Remove a domain from a project (also the main one: the next domain becomes main). The last domain cannot be removed.",
            obj(json!({ "name": proj(), "domain": s("Domain to remove.") }), &["name", "domain"]),
            |a| one(Method::DELETE, format!("/sites/{}/domains/{}", path_arg(a, "name")?, path_arg(a, "domain")?), Payload::None)),
        tool!("delete_cron", "Delete a cron job", Full, true,
            "Delete one scheduled job of a project (see list_cron for the id).",
            obj(json!({ "name": proj(), "job": n(1, 1_000_000, "Job id from list_cron.") }), &["name", "job"]),
            |a| {
                let job = opt_u64(a, "job", 1_000_000)?.ok_or("Give the 'job' id from list_cron.")?;
                one(Method::DELETE, format!("/sites/{}/cron/{job}", path_arg(a, "name")?), Payload::None)
            }),
        tool!("delete_files", "Delete files", Full, true,
            "Delete files or folders in a project's folder. Cannot be undone; make a backup first (create_backup).",
            obj(json!({ "name": proj(), "paths": { "type": "array", "items": { "type": "string" }, "description": "Files and folders to delete." } }), &["name", "paths"]),
            |a| {
                let paths = rel_paths(a, "paths")?;
                one(Method::POST, format!("/sites/{}/files/op", path_arg(a, "name")?), Payload::Json(json!({ "op": "delete", "paths": paths })))
            }),
        tool!("push_staging", "Push staging to live", Full, true,
            "Copy a staging project's files and databases over its live project (a backup of the live one is taken first). 'confirm' must repeat the LIVE project's name.",
            obj(json!({ "name": s("The staging project's name."), "confirm": confirm("live project name") }), &["name", "confirm"]),
            |a| one(Method::POST, format!("/sites/{}/push", path_arg(a, "name")?), Payload::Json(pick(a, &["confirm"])))),
        tool!("restore_remote_backup", "Restore a remote backup", Full, true,
            "Replace a project's files and databases with a backup from the remote storage (see remote_backups).",
            obj(json!({ "name": proj(), "file": s("File name from remote_backups.") }), &["name", "file"]),
            |a| one(Method::POST, format!("/sites/{}/backups/remote/{}/restore", path_arg(a, "name")?, path_arg(a, "file")?), Payload::None)),
        tool!("delete_release", "Delete a release", Full, true,
            "Delete an old (not live) release of an app project.",
            obj(json!({ "name": proj(), "release": s("Release id.") }), &["name", "release"]),
            |a| one(Method::DELETE, format!("/sites/{}/releases/{}", path_arg(a, "name")?, path_arg(a, "release")?), Payload::None)),
        tool!("service_start_stop", "Start or stop a server service", Full, true,
            "Start (and enable) or stop (and disable) one of the panel's system services. Stopping Nginx takes every website offline.",
            obj(json!({ "service": e(&["nginx", "open_lite_speed", "mariadb", "postgresql", "redis", "fail2ban", "clamav"], "Service."), "action": e(&["start", "stop"], "What to do.") }), &["service", "action"]),
            |a| {
                let act = match req_str(a, "action")? {
                    x @ ("start" | "stop") => x,
                    _ => return Err("'action' must be start or stop.".into()),
                };
                one(Method::POST, format!("/server/services/{}/{act}", path_arg(a, "service")?), Payload::None)
            }),
        tool!("set_firewall", "Change the firewall", Full, true,
            "Replace the firewall rules: who may reach the panel port (IPs/CIDRs), Tailscale, and extra open ports. A mistake can lock you out of the panel.",
            obj(json!({
                "panel_from": { "type": "array", "items": { "type": "string" }, "description": "IPs or CIDRs allowed to reach the panel port." },
                "tailscale": b("Allow the panel over Tailscale."),
                "extra": { "type": "array", "description": "Extra open ports, as firewall_status shows them.", "items": { "type": "object" } }
            }), &[]),
            |a| one(Method::PUT, "/server/firewall".into(), Payload::Json(pick(a, &["panel_from", "tailscale", "extra"])))),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: Value) -> Map<String, Value> { v.as_object().unwrap().clone() }

    #[test]
    fn names_unique_and_schemas_are_objects() {
        let mut seen = std::collections::HashSet::new();
        for t in all() {
            assert!(seen.insert(t.name), "duplicate {}", t.name);
            assert_eq!(t.input_schema["type"], "object", "{}", t.name);
            assert!(t.name.chars().all(|c| c.is_ascii_lowercase() || c == '_'));
            // destructive tools need full
            if t.destructive {
                assert_eq!(t.scope, Scope::Full, "{}", t.name);
            }
            if t.name.starts_with("delete_") {
                assert!(t.destructive, "{}", t.name);
            }
        }
    }

    #[test]
    fn path_segments_are_whitelisted() {
        for bad in ["../etc", "a/b", "a?x=1", "a%2f", "", "..", "a b", "x;rm", "a#b", "ক"] {
            assert!(seg(bad).is_err(), "{bad:?}");
        }
        assert!(seg("shop.example.com").is_ok());
        let t = find("get_project").unwrap();
        assert!((t.build)(&args(json!({"name": "../../server/firewall"}))).is_err());
        assert!((t.build)(&args(json!({"name": 5}))).is_err());
        assert!((t.build)(&args(json!({}))).is_err());
        let t = find("container_logs").unwrap();
        assert!((t.build)(&args(json!({"name": "a", "service": "x&lines=999999"}))).is_err());
        let t = find("read_file").unwrap();
        for bad in ["../etc/passwd", "a/../../b", "", "x\0y"] {
            assert!((t.build)(&args(json!({"name": "a", "path": bad}))).is_err(), "{bad:?}");
        }
        let Ok(Plan::One(c)) = (t.build)(&args(json!({"name": "a", "path": "/wp content/a&b=c.php"}))) else { panic!() };
        assert_eq!(c.path, "/sites/a/files/read?path=wp%20content%2Fa%26b%3Dc.php");
        let Ok(Plan::One(c)) = (find("site_log").unwrap().build)(&args(json!({"name": "a", "source": "nginx_error", "filter": "x&source=cron"}))) else { panic!() };
        assert!(c.path.ends_with("&filter=x%26source%3Dcron"), "{}", c.path);
        assert!((find("site_log").unwrap().build)(&args(json!({"name": "a", "source": "cron"}))).is_err());
    }

    #[test]
    fn bodies_carry_only_known_fields() {
        let t = find("create_project").unwrap();
        let Ok(Plan::One(c)) = (t.build)(&args(json!({"name": "shop", "kind": "node", "evil": 1, "app": {"start_cmd": "node s.js", "x": 2}}))) else { panic!() };
        let Payload::Json(b) = c.payload else { panic!() };
        assert!(b.get("evil").is_none());
        assert!(b["app"].get("x").is_none());
        assert_eq!(b["app"]["start_cmd"], "node s.js");
    }

    #[test]
    fn zip_checks() {
        let t = find("deploy_zip").unwrap();
        assert!((t.build)(&args(json!({"name": "a", "zip_base64": "!!!"}))).is_err());
        let not_zip = base64::engine::general_purpose::STANDARD.encode(b"hello world");
        assert!((t.build)(&args(json!({"name": "a", "zip_base64": not_zip}))).is_err());
        let zip = base64::engine::general_purpose::STANDARD.encode(b"PK\x03\x04rest");
        assert!(matches!((t.build)(&args(json!({"name": "a", "zip_base64": zip.clone()}))), Ok(Plan::Special(Special::WaitDeploy { start: Some(_), wait_secs: DEPLOY_WAIT, .. }))));
        assert!(matches!((t.build)(&args(json!({"name": "a", "zip_base64": zip, "wait_secs": 0}))), Ok(Plan::Special(Special::WaitDeploy { wait_secs: 0, .. }))));
        assert!((t.build)(&args(json!({"name": "a", "zip_base64": "UEs=", "wait_secs": 601}))).is_err());
        let big = "A".repeat(MAX_ZIP / 3 * 4 + 2048);
        assert!((t.build)(&args(json!({"name": "a", "zip_base64": big}))).is_err());
    }

    #[test]
    fn new_file_and_site_tools() {
        let b = |name: &str, v: Value| (find(name).unwrap().build)(&args(v));
        let body = |p: Result<Plan, String>| match p {
            Ok(Plan::One(c)) => match c.payload {
                Payload::Json(v) => (c.path, v),
                Payload::Raw(r) => (c.path, json!(r.len())),
                _ => (c.path, Value::Null),
            },
            _ => panic!("not one call"),
        };
        // chmod takes octal text
        let (_, v) = body(b("file_op", json!({"name": "a", "op": "chmod", "path": "x.sh", "mode": "755"})));
        assert_eq!(v, json!({"op": "chmod", "path": "x.sh", "mode": 0o755}));
        for bad in ["999", "4755", "rwx", ""] {
            assert!(b("file_op", json!({"name": "a", "op": "chmod", "path": "x", "mode": bad})).is_err(), "{bad}");
        }
        assert!(b("file_op", json!({"name": "a", "op": "delete", "path": "x"})).is_err(), "delete is its own full tool");
        assert!(b("file_op", json!({"name": "a", "op": "rename", "from": "a", "to": "../b"})).is_err());
        assert!(b("delete_files", json!({"name": "a", "paths": ["ok", "../../etc"]})).is_err());
        assert!(b("delete_files", json!({"name": "a", "paths": []})).is_err());
        let (p, v) = body(b("delete_files", json!({"name": "a", "paths": ["/public/old"]})));
        assert_eq!((p.as_str(), v), ("/sites/a/files/op", json!({"op": "delete", "paths": ["public/old"]})));
        // write_file: text or base64, bounded
        let (p, n) = body(b("write_file", json!({"name": "a", "path": "public/index.html", "content": "<h1>hi</h1>"})));
        assert_eq!((p.as_str(), n), ("/sites/a/files/upload?path=public%2Findex.html", json!(11)));
        assert!(b("write_file", json!({"name": "a", "path": "x", "content": "a", "content_base64": "YQ=="})).is_err());
        assert!(b("write_file", json!({"name": "a", "path": "", "content": "a"})).is_err());
        assert!(b("write_file", json!({"name": "a", "path": "x", "content": "a".repeat(MAX_WRITE + 1)})).is_err());
        // wordpress: fixed actions only, dry run by default
        let (_, v) = body(b("wordpress", json!({"name": "a", "action": "search_replace", "from": "http://a", "to": "https://a"})));
        assert_eq!(v["dry_run"], true);
        assert!(b("wordpress", json!({"name": "a", "action": "reset_password", "user": "x", "password": "y"})).is_err());
        assert!(b("wordpress", json!({"name": "a", "action": "eval"})).is_err());
        // limits need something to change; preset is checked when applied
        assert!(b("set_limits", json!({"name": "a"})).is_err());
        assert!(matches!(b("set_limits", json!({"name": "a", "memory_mb": 512})), Ok(Plan::Special(Special::MergeLimits { .. }))));
        // database tools pick project or standalone routes
        assert_eq!(body(b("database_tables", json!({"name": "shop", "database": "shop_main"}))).0, "/sites/shop/databases/shop_main/tables");
        assert_eq!(body(b("database_password", json!({"database": "sa_x"}))).0, "/databases/standalone/sa_x/password");
        assert!(b("github_branches", json!({"repo": "nope"})).is_err());
        assert!(b("github_branches", json!({"repo": "a/../b"})).is_err());
        assert!(b("cron_job", json!({"name": "a", "job": 1, "action": "update"})).is_err(), "update needs schedule and command");
    }

    #[test]
    fn enum_like_args() {
        assert!((find("app_control").unwrap().build)(&args(json!({"name": "a", "action": "kill"}))).is_err());
        assert!((find("service_restart").unwrap().build)(&args(json!({"service": "nginx", "action": "stop"}))).is_err());
        assert!((find("server_metrics").unwrap().build)(&args(json!({"range": "1h;x"}))).is_err());
        assert!(pairs(Some(&json!({"A": 1})), "set").is_err());
        assert_eq!(pairs(Some(&json!([["A", "1"]])), "set").unwrap(), vec![("A".into(), "1".into())]);
    }
}
