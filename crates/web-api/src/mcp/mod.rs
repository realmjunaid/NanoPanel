//! MCP (Model Context Protocol) server at `/mcp`: Streamable HTTP, JSON
//! responses, no server-side sessions. AI clients authenticate with an AI
//! access key (`Authorization: Bearer npk_...`).
//!
//! Every tool call becomes an internal request to the panel's own `/api`
//! router (same handlers, validation, root-agent commands and audit log as
//! the web UI), tagged with the calling key so `AuthUser` acts as that key.

pub mod guide;
pub mod tools;

use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Router};
use http_body_util::BodyExt;
use serde_json::{json, Map, Value};
use tower::ServiceExt;

use crate::ai_keys::{self, AuthFail, McpCaller};
use crate::audit::{self, Entry};
use crate::state::AppState;
use tools::{Payload, Plan, Special};

/// Protocol versions this server speaks, newest first.
pub const VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26"];
/// Largest JSON-RPC message (a base64 zip of 25 MB is about 34 MB).
pub const MAX_BODY: usize = 36 * 1024 * 1024;
/// Largest tool result text sent back to the AI.
const MAX_RESULT: usize = 256 * 1024;

use guide::INSTRUCTIONS;

/// The panel's `/api` router with state applied, used for internal calls.
#[derive(Clone)]
pub struct Internal(pub Router);

pub fn routes(api: Router) -> Router<AppState> {
    Router::new()
        .route("/mcp", axum::routing::post(post).get(not_allowed).delete(not_allowed))
        .layer(Extension(Internal(api)))
        .layer(axum::extract::DefaultBodyLimit::max(MAX_BODY))
        .layer(tower_http::limit::RequestBodyLimitLayer::new(MAX_BODY))
}

/// No standalone SSE stream and no sessions to end.
async fn not_allowed() -> Response {
    let mut r = (StatusCode::METHOD_NOT_ALLOWED, "Use POST.").into_response();
    r.headers_mut().insert(header::ALLOW, HeaderValue::from_static("POST"));
    r
}

fn rpc_error(id: Value, code: i64, message: &str, data: Option<Value>) -> Value {
    let mut err = json!({ "code": code, "message": message });
    if let Some(d) = data {
        err["data"] = d;
    }
    json!({ "jsonrpc": "2.0", "id": id, "error": err })
}

fn reply(status: StatusCode, v: Value) -> Response {
    (status, [(header::CONTENT_TYPE, "application/json")], v.to_string()).into_response()
}

fn unauthorized(msg: &str) -> Response {
    let mut r = reply(StatusCode::UNAUTHORIZED, rpc_error(Value::Null, -32001, msg, None));
    r.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer realm=\"nanopanel\""));
    r
}

/// Browsers send Origin; reject any that is not this panel (DNS rebinding).
fn origin_ok(h: &HeaderMap) -> bool {
    let Some(origin) = h.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else { return true };
    let Some(host) = h.get(header::HOST).and_then(|v| v.to_str().ok()) else { return false };
    origin == format!("https://{host}") || origin == format!("http://{host}")
}

async fn post(State(st): State<AppState>, Extension(internal): Extension<Internal>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    if !origin_ok(&parts.headers) {
        return reply(StatusCode::FORBIDDEN, rpc_error(Value::Null, -32600, "Origin not allowed.", None));
    }
    let ip = crate::auth::client_ip(&parts);
    let caller = match ai_keys::authenticate(&st, &parts.headers, &ip).await {
        Ok(c) => c,
        Err(AuthFail::Bad) => {
            audit::record(&st.db, Entry { actor: "ai:unknown", action: "mcp.auth_failed", target: "", ip: &ip, ok: false, detail: "missing, wrong, revoked or expired AI key" }).await;
            return unauthorized("Missing, wrong, revoked or expired AI access key.");
        }
        Err(AuthFail::Blocked) => return reply(StatusCode::TOO_MANY_REQUESTS, rpc_error(Value::Null, -32001, "Too many bad keys from this address. Wait 15 minutes.", None)),
        Err(AuthFail::RateLimited) => {
            let mut r = reply(StatusCode::TOO_MANY_REQUESTS, rpc_error(Value::Null, -32001, "Too many calls with this key. Wait a minute.", None));
            r.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
            return r;
        }
        Err(AuthFail::Internal) => return reply(StatusCode::INTERNAL_SERVER_ERROR, rpc_error(Value::Null, -32603, "Internal error.", None)),
    };
    let bytes: Bytes = match body.collect().await {
        Ok(b) => b.to_bytes(),
        Err(_) => return reply(StatusCode::PAYLOAD_TOO_LARGE, rpc_error(Value::Null, -32600, "Message too large.", None)),
    };
    let msg: Value = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(_) => return reply(StatusCode::BAD_REQUEST, rpc_error(Value::Null, -32700, "Parse error.", None)),
    };
    let Value::Object(msg) = msg else {
        return reply(StatusCode::BAD_REQUEST, rpc_error(Value::Null, -32600, "Send one JSON-RPC message per request (no batches).", None));
    };
    if msg.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return reply(StatusCode::BAD_REQUEST, rpc_error(msg.get("id").cloned().unwrap_or(Value::Null), -32600, "Invalid request.", None));
    }
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let Some(id) = msg.get("id").cloned() else {
        // a notification, or a response from the client: nothing to answer
        return StatusCode::ACCEPTED.into_response();
    };
    if method.is_empty() {
        // a JSON-RPC response from the client (we never send requests)
        return StatusCode::ACCEPTED.into_response();
    }
    // after initialize, clients send the negotiated version on every request
    if method != "initialize" {
        if let Some(v) = parts.headers.get("mcp-protocol-version").and_then(|v| v.to_str().ok()) {
            if !VERSIONS.contains(&v) && v != "2026-07-28" {
                return reply(StatusCode::BAD_REQUEST, rpc_error(id, -32602, "Unsupported protocol version", Some(json!({ "supported": VERSIONS, "requested": v }))));
            }
        }
    }
    let params = msg.get("params").cloned().unwrap_or(Value::Object(Map::new()));
    let out = match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
            let v = if VERSIONS.contains(&asked) { asked } else { VERSIONS[0] };
            json!({ "jsonrpc": "2.0", "id": id, "result": {
                "protocolVersion": v,
                "capabilities": capabilities(),
                "serverInfo": server_info(),
                "instructions": INSTRUCTIONS
            }})
        }
        "server/discover" => json!({ "jsonrpc": "2.0", "id": id, "result": {
            "supportedVersions": VERSIONS,
            "capabilities": capabilities(),
            "serverInfo": server_info(),
            "instructions": INSTRUCTIONS
        }}),
        "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
        "tools/list" => {
            let list: Vec<Value> = tools::all().iter().filter(|t| t.scope <= caller.scope).map(|t| t.to_json()).collect();
            json!({ "jsonrpc": "2.0", "id": id, "result": { "tools": list } })
        }
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let Some(tool) = tools::find(name) else {
                return reply(StatusCode::OK, rpc_error(id, -32602, &format!("Unknown tool: {}", name.chars().take(60).collect::<String>()), None));
            };
            let args = match params.get("arguments") {
                None | Some(Value::Null) => Map::new(),
                Some(Value::Object(m)) => m.clone(),
                Some(_) => return reply(StatusCode::OK, rpc_error(id, -32602, "'arguments' must be an object.", None)),
            };
            let result = call_tool(&st, &internal, &caller, tool, &args, &parts).await;
            json!({ "jsonrpc": "2.0", "id": id, "result": result })
        }
        "resources/list" => json!({ "jsonrpc": "2.0", "id": id, "result": { "resources": guide::resources() } }),
        "resources/templates/list" => json!({ "jsonrpc": "2.0", "id": id, "result": { "resourceTemplates": [] } }),
        "resources/read" => {
            let uri = params.get("uri").and_then(Value::as_str).unwrap_or("");
            match guide::read_resource(uri) {
                Some(text) => json!({ "jsonrpc": "2.0", "id": id, "result": { "contents": [{ "uri": uri, "mimeType": "text/markdown", "text": text }] } }),
                None => rpc_error(id, -32002, "Resource not found.", Some(json!({ "uri": uri.chars().take(200).collect::<String>() }))),
            }
        }
        "prompts/list" => json!({ "jsonrpc": "2.0", "id": id, "result": { "prompts": guide::prompts() } }),
        "prompts/get" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").and_then(Value::as_object).cloned().unwrap_or_default();
            match guide::prompt(name, &args) {
                Ok(v) => json!({ "jsonrpc": "2.0", "id": id, "result": v }),
                Err(e) => rpc_error(id, -32602, &e, None),
            }
        }
        _ => rpc_error(id, -32601, "Method not found.", None),
    };
    reply(StatusCode::OK, out)
}

fn capabilities() -> Value {
    json!({ "tools": { "listChanged": false }, "resources": { "listChanged": false }, "prompts": { "listChanged": false } })
}

fn server_info() -> Value {
    json!({ "name": "nanopanel", "title": "NanoPanel", "version": env!("CARGO_PKG_VERSION") })
}

fn tool_error(text: impl Into<String>) -> Value {
    json!({ "content": [{ "type": "text", "text": text.into() }], "isError": true })
}

fn target_of(args: &Map<String, Value>) -> String {
    ["name", "database", "service"]
        .iter()
        .find_map(|k| args.get(*k).and_then(Value::as_str))
        .unwrap_or("")
        .to_string()
}

async fn call_tool(st: &AppState, internal: &Internal, caller: &McpCaller, tool: &tools::Tool, args: &Map<String, Value>, parts: &axum::http::request::Parts) -> Value {
    let actor = caller.actor();
    let target = target_of(args);
    let action = format!("mcp.{}", tool.name);
    let log = |ok: bool, detail: String| {
        let (actor, action, target) = (actor.clone(), action.clone(), target.clone());
        async move {
            audit::record(&st.db, Entry { actor: &actor, action: &action, target: &target, ip: &caller.ip, ok, detail: &detail }).await;
        }
    };
    if tool.scope > caller.scope {
        log(false, format!("refused: needs the '{}' scope", tool.scope.as_str())).await;
        return tool_error(format!(
            "Refused: this AI key has the '{}' scope, and {} needs '{}'. The panel owner can make a key with a wider scope in Settings > Manage AI keys.",
            caller.scope.as_str(),
            tool.name,
            tool.scope.as_str()
        ));
    }
    let plan = match (tool.build)(args) {
        Ok(p) => p,
        Err(e) => {
            log(false, format!("bad arguments: {e}")).await;
            return tool_error(e);
        }
    };
    let connect = parts.extensions.get::<ConnectInfo<std::net::SocketAddr>>().cloned();
    let result = match plan {
        Plan::One(c) => dispatch(internal, caller, connect, c).await,
        Plan::Special(Special::MergeEnv { name, set, unset }) => merge_env(internal, caller, connect, name, set, unset).await,
        Plan::Special(Special::WaitDeploy { name, start, release, wait_secs }) => wait_deploy(internal, caller, connect, name, start, release, wait_secs).await,
        Plan::Special(Special::Overview) => Ok(overview(internal, caller, connect).await),
        Plan::Special(Special::MergeLimits { name, preset, fields }) => merge_limits(internal, caller, connect, name, preset, fields).await,
        Plan::Special(Special::Guide { topic }) => {
            // plain text: the guide is markdown for the AI to read
            log(true, String::new()).await;
            return json!({ "content": [{ "type": "text", "text": guide::topic(&topic) }], "isError": false });
        }
    };
    match result {
        Ok(v) => {
            log(true, String::new()).await;
            let text = clip(serde_json::to_string_pretty(&v).unwrap_or_default());
            let mut out = json!({ "content": [{ "type": "text", "text": text }], "isError": false });
            if v.is_object() && text.len() < MAX_RESULT {
                out["structuredContent"] = v;
            }
            out
        }
        Err(msg) => {
            log(false, msg.clone()).await;
            tool_error(msg)
        }
    }
}

fn clip(mut s: String) -> String {
    if s.len() > MAX_RESULT {
        let mut cut = MAX_RESULT;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s.push_str("\n... (cut: the result was too long)");
    }
    s
}

/// Run one internal API request as the AI key. Returns the JSON body, or a
/// plain error message (the panel's message and hint).
async fn dispatch(internal: &Internal, caller: &McpCaller, connect: Option<ConnectInfo<std::net::SocketAddr>>, c: tools::Call) -> Result<Value, String> {
    let mut b = Request::builder().method(c.method.clone()).uri(&c.path);
    let body = match c.payload {
        Payload::None => Body::empty(),
        Payload::Json(v) => {
            b = b.header(header::CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        }
        Payload::Zip(bytes) => {
            b = b.header(header::CONTENT_TYPE, "application/zip");
            Body::from(bytes)
        }
        Payload::Raw(bytes) => {
            b = b.header(header::CONTENT_TYPE, "application/octet-stream");
            Body::from(bytes)
        }
    };
    let mut req = b.body(body).map_err(|_| "Bad request.".to_string())?;
    req.extensions_mut().insert(caller.clone());
    if let Some(ci) = connect {
        req.extensions_mut().insert(ci);
    }
    let res = internal.0.clone().oneshot(req).await.map_err(|_| "Internal error.".to_string())?;
    let status = res.status();
    let bytes = res.into_body().collect().await.map_err(|_| "Internal error.".to_string())?.to_bytes();
    let v: Value = serde_json::from_slice(&bytes).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).chars().take(2000).collect()));
    if status.is_success() {
        Ok(v)
    } else {
        let msg = v.get("message").and_then(Value::as_str).unwrap_or("The panel refused the request.");
        let hint = v.get("hint").and_then(Value::as_str).map(|h| format!(" Hint: {h}")).unwrap_or_default();
        Err(format!("Error {}: {msg}{hint}{}", status.as_u16(), next_step(status, &c.path)))
    }
}

/// What the AI can do next, for errors it can fix by itself.
fn next_step(status: StatusCode, path: &str) -> &'static str {
    match status {
        StatusCode::NOT_FOUND if path.starts_with("/sites/") => " Next: check the name with list_projects (container projects are in list_containers; names are 3-20 lowercase letters and digits).",
        StatusCode::NOT_FOUND if path.starts_with("/containers/") => " Next: check the name with list_containers (websites, apps and bots are in list_projects).",
        StatusCode::NOT_FOUND if path.starts_with("/databases/") => " Next: check the name with list_databases.",
        StatusCode::FORBIDDEN => " This AI key may not do that; ask the panel owner.",
        StatusCode::CONFLICT => " Another job is running on it; wait a little and try again.",
        _ => "",
    }
}

fn last_lines(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// Start a deploy (or pick up a running one) and wait for it to end.
async fn wait_deploy(internal: &Internal, caller: &McpCaller, connect: Option<ConnectInfo<std::net::SocketAddr>>, name: String, start: Option<tools::Call>, release: Option<String>, wait_secs: u64) -> Result<Value, String> {
    let release = match start {
        Some(c) => {
            let v = dispatch(internal, caller, connect.clone(), c).await?;
            v.get("id").and_then(Value::as_str).map(str::to_string).ok_or("The deploy started but the panel gave no release id. Call list_releases.")?
        }
        None => release.unwrap_or_default(),
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(wait_secs.min(600));
    loop {
        let p = dispatch(internal, caller, connect.clone(), tools::Call { method: Method::GET, path: format!("/sites/{name}/deploys/{release}"), payload: Payload::None }).await?;
        let state = p["release"]["state"].as_str().unwrap_or("running").to_string();
        if state != "running" || std::time::Instant::now() >= deadline {
            let message = p["release"]["message"].as_str().unwrap_or("").to_string();
            let tail = last_lines(p["log"].as_str().unwrap_or(""), 40);
            return match state.as_str() {
                "failed" => Err(format!(
                    "Deploy {release} of {name} failed: {message}\nThe previous release is still live.\nLast lines of the build log:\n{tail}\nNext: fix the cause (install/build/start command: update_app_settings; env vars: set_env; code), then deploy again. app_logs shows what the app printed."
                )),
                "ok" => Ok(json!({ "release": release, "state": "ok", "live": p["release"]["live"], "message": message, "log_tail": tail, "next": "The new release is live. Check it with app_status and app_logs (or open the domain)." })),
                _ => Ok(json!({ "release": release, "state": "running", "message": message, "log_tail": tail, "next": format!("Still building. Call deploy_status with name '{name}', release '{release}' and wait_secs 50.") })),
            };
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
}

/// Keep only these keys of each object in a list.
fn slim(v: &Value, keys: &[&str]) -> Value {
    match v {
        Value::Array(a) => Value::Array(
            a.iter()
                .map(|o| {
                    let mut m = Map::new();
                    for k in keys {
                        if let Some(x) = o.get(*k) {
                            if !x.is_null() {
                                m.insert((*k).to_string(), x.clone());
                            }
                        }
                    }
                    Value::Object(m)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

/// One look at the whole panel. A part that fails shows its error instead.
async fn overview(internal: &Internal, caller: &McpCaller, connect: Option<ConnectInfo<std::net::SocketAddr>>) -> Value {
    let get = |path: &'static str| {
        let connect = connect.clone();
        async move {
            match dispatch(internal, caller, connect, tools::Call { method: Method::GET, path: path.into(), payload: Payload::None }).await {
                Ok(v) => v,
                Err(e) => json!({ "error": e }),
            }
        }
    };
    let (stats, soft, sites, ctrs, runtime, github) = tokio::join!(
        get("/server/stats"),
        get("/server/webstack"),
        get("/sites"),
        get("/containers"),
        get("/containers/runtime"),
        get("/settings/github"),
    );
    let projects = slim(&sites, &["name", "display_name", "kind", "primary_domain", "domains", "ssl", "bot_platform", "staging_of", "app", "folder"]);
    let containers = slim(&ctrs, &["name", "display_name", "mode", "template", "domains", "ssl", "state", "port"]);
    json!({
        "panel": { "product": "NanoPanel", "version": env!("CARGO_PKG_VERSION") },
        "your_key": { "name": caller.key_name, "scope": caller.scope.as_str() },
        "server": stats,
        "software": soft,
        "github": github,
        "container_runtime": runtime,
        "projects": projects,
        "container_projects": containers,
        "next": "Use the project names above with the other tools. Read nanopanel_guide topic 'workflows' for step-by-step recipes."
    })
}

/// Change some resource limits of a project: read, merge, save.
async fn merge_limits(internal: &Internal, caller: &McpCaller, connect: Option<ConnectInfo<std::net::SocketAddr>>, name: String, preset: Option<String>, fields: Map<String, Value>) -> Result<Value, String> {
    use nanopanel_core::limits::{Preset, ResourceLimits};
    let mut limits = match &preset {
        Some(p) => {
            let p: Preset = serde_json::from_value(json!(p)).ok().filter(|p| *p != Preset::Custom).ok_or("'preset' must be tiny, small, medium, large or unlimited.")?;
            serde_json::to_value(ResourceLimits::preset(p)).map_err(|_| "Internal error.".to_string())?
        }
        None => {
            let cur = dispatch(internal, caller, connect.clone(), tools::Call { method: Method::GET, path: format!("/sites/{name}/limits"), payload: Payload::None }).await?;
            cur.get("limits").cloned().filter(Value::is_object).ok_or("The panel gave no current limits.")?
        }
    };
    if !fields.is_empty() {
        for (k, v) in fields {
            limits[k.as_str()] = v;
        }
        limits["preset"] = json!("custom");
    }
    dispatch(internal, caller, connect, tools::Call { method: Method::PUT, path: format!("/sites/{name}/limits"), payload: Payload::Json(limits.clone()) }).await?;
    Ok(json!({ "ok": true, "limits": limits }))
}

async fn merge_env(internal: &Internal, caller: &McpCaller, connect: Option<ConnectInfo<std::net::SocketAddr>>, name: String, set: Vec<(String, String)>, unset: Vec<String>) -> Result<Value, String> {
    let cur = dispatch(internal, caller, connect.clone(), tools::Call { method: Method::GET, path: format!("/sites/{name}/env"), payload: Payload::None }).await?;
    let mut vars: Vec<(String, String)> = cur
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| Some((v.get("key")?.as_str()?.to_string(), v.get("value")?.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default();
    vars.retain(|(k, _)| !unset.contains(k));
    for (k, v) in set {
        match vars.iter_mut().find(|(ek, _)| *ek == k) {
            Some(e) => e.1 = v,
            None => vars.push((k, v)),
        }
    }
    let body = Value::Array(vars.iter().map(|(k, v)| json!({ "key": k, "value": v })).collect());
    dispatch(internal, caller, connect, tools::Call { method: Method::PUT, path: format!("/sites/{name}/env"), payload: Payload::Json(body) }).await?;
    let keys: Vec<&str> = vars.iter().map(|(k, _)| k.as_str()).collect();
    Ok(json!({ "ok": true, "variables": keys }))
}
