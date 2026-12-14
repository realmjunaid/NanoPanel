//! Phase 2 API tests: real router + real root agent (fake host) over a Unix socket.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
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
    app: axum::Router,
    cookie: String,
    host: Arc<FakeHost>,
    paths: nanopanel_root_agent::sites::Paths,
}

impl T {
    async fn new(ols: bool) -> T {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::for_tests(dir.path().join("data"));
        // the server's public address (no network lookups in tests)
        cfg.public_ips = vec!["203.0.113.7".parse().unwrap()];
        let st = AppState::new(cfg).await.unwrap();
        let paths = temp_paths(&dir.path().join("sys"), ols);
        let host = Arc::new(FakeHost::with_paths(ols, &paths));
        let me = unsafe { libc::getuid() };
        let acfg = nanopanel_root_agent::AgentConfig { socket: st.cfg.agent_socket.clone(), allowed_uids: vec![me], socket_gid: None };
        let l = nanopanel_root_agent::bind(&acfg).unwrap();
        let agent = nanopanel_root_agent::Agent::new(Arc::new(NoSystemd), host.clone(), paths.clone());
        tokio::spawn(nanopanel_root_agent::run(l, vec![me], agent));
        nanopanel_web_api::routes::setup::ensure_setup_token(&st).await.unwrap();
        let token = std::fs::read_to_string(st.cfg.setup_token_path()).unwrap();
        let app = nanopanel_web_api::router(st.clone());
        let mut t = T { _dir: dir, app, cookie: String::new(), host, paths };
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
}

#[tokio::test]
async fn static_site_full_lifecycle() {
    let t = T::new(false).await;
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "blog", "kind": "static", "domain": "Example.COM"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["primary_domain"], "example.com");
    assert_eq!(v["linux_user"], "np_blog");
    assert!(t.paths.nginx_conf_dir.join("np-blog.conf").exists());

    // list
    let (_, v) = t.call("GET", "/api/sites", None).await;
    assert_eq!(v.as_array().unwrap().len(), 1);

    // duplicate name and taken domain
    let (s, _) = t.call("POST", "/api/sites", Some(json!({"name": "blog", "kind": "static", "domain": "other.com"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "shop", "kind": "static", "domain": "www.example.com"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    assert!(v["message"].as_str().unwrap().contains("already used"));

    // domains
    let (s, v) = t.call("POST", "/api/sites/blog/domains", Some(json!({"domain": "blog.example.org"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["domains"].as_array().unwrap().len(), 2);
    let conf = std::fs::read_to_string(t.paths.nginx_conf_dir.join("np-blog.conf")).unwrap();
    assert!(conf.contains("blog.example.org"));
    let (s, v) = t.call("POST", "/api/sites/blog/domains/blog.example.org/primary", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["primary_domain"], "blog.example.org");
    let (s, v) = t.call("POST", "/api/sites/blog/domains/example.com/primary", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    // the primary can be removed while another domain is left; that one becomes primary
    let (s, v) = t.call("DELETE", "/api/sites/blog/domains/example.com", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["domains"].as_array().unwrap().len(), 1);
    assert_eq!(v["primary_domain"], "blog.example.org");
    assert_eq!(v["domains"][0]["primary"], true);
    // the last domain stays
    let (s, v) = t.call("DELETE", "/api/sites/blog/domains/blog.example.org", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");

    // settings
    let (s, v) = t.call("PUT", "/api/sites/blog/settings", Some(json!({"www_redirect": false, "php": null}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["www_redirect"], false);

    // dns check answers (no network needed: unknown TLD resolves to nothing)
    let (s, v) = t.call("GET", "/api/sites/blog/dns", None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(!v["hosts"].as_array().unwrap().is_empty());

    // backups
    let (s, b) = t.call("POST", "/api/sites/blog/backups", None).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let file = b["file"].as_str().unwrap().to_string();
    let (_, list) = t.call("GET", "/api/sites/blog/backups", None).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    let (s, v) = t.call("POST", &format!("/api/sites/blog/backups/{file}/restore"), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (_, list) = t.call("GET", "/api/sites/blog/backups", None).await;
    assert_eq!(list.as_array().unwrap().len(), 2, "pre-restore backup added");
    let (s, _) = t.call("DELETE", &format!("/api/sites/blog/backups/{file}"), None).await;
    assert_eq!(s, StatusCode::OK);

    // delete needs the name typed
    let (s, _) = t.call("DELETE", "/api/sites/blog", Some(json!({"confirm": "wrong"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v) = t.call("DELETE", "/api/sites/blog", Some(json!({"confirm": "blog"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(t.call("GET", "/api/sites/blog", None).await.0, StatusCode::NOT_FOUND);
    assert!(!t.paths.nginx_conf_dir.join("np-blog.conf").exists());
    assert!(!t.paths.backups.join("blog").exists(), "nothing left on the server");

    // audit trail
    let (_, a) = t.call("GET", "/api/audit?action=site.", None).await;
    let acts: Vec<&str> = a.as_array().unwrap().iter().map(|r| r["action"].as_str().unwrap()).collect();
    assert!(acts.contains(&"site.create") && acts.contains(&"site.delete"), "{acts:?}");
}

#[tokio::test]
async fn injection_and_traversal_rejected() {
    let t = T::new(false).await;
    for (name, domain) in [
        ("blog;rm", "a.com"),
        ("../etc", "a.com"),
        ("Blog", "a.com"),
        ("good", "a.com; include /etc/shadow"),
        ("good", "a.com\nserver_name evil"),
        ("good", "*.a.com"),
        ("good", "localhost"),
    ] {
        let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": name, "kind": "static", "domain": domain}))).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{name} {domain}: {v}");
    }
    assert!(t.host.users.lock().unwrap().is_empty(), "no user created for bad input");
    t.call("POST", "/api/sites", Some(json!({"name": "good", "kind": "static", "domain": "good.com"}))).await;
    for p in [
        "/api/sites/good/backups/..%2F..%2Fetc%2Fshadow/restore",
        "/api/sites/good/backups/good-20261209-010203-evil.tar.gz/restore",
    ] {
        let (s, _) = t.call("POST", p, None).await;
        assert!(s == StatusCode::NOT_FOUND || s == StatusCode::BAD_REQUEST, "{p} -> {s}");
    }
    let (s, _) = t.call("GET", "/api/sites/..%2Fetc", None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // unknown kind (containers postponed)
    let (s, _) = t.call("POST", "/api/sites", Some(json!({"name": "dock", "kind": "compose", "domain": "d.com"}))).await;
    assert!(s.is_client_error());
}

#[tokio::test]
async fn php_site_requires_ols_and_uses_it() {
    let t = T::new(false).await;
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "wpsite", "kind": "wordpress", "domain": "wp.com", "php": "8.3"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(v["message"].as_str().unwrap().contains("OpenLiteSpeed"), "{v}");
    assert_eq!(t.call("GET", "/api/sites", None).await.1.as_array().unwrap().len(), 0, "nothing saved on failure");

    let t = T::new(true).await;
    let (_, ws) = t.call("GET", "/api/server/webstack", None).await;
    assert_eq!(ws["stack"]["openlitespeed"], true);
    assert_eq!(ws["stack"]["php"], json!(["8.3"]));
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "wpsite", "kind": "wordpress", "domain": "wp.com", "php": "8.3"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["php"], "8.3");
    let main = std::fs::read_to_string(t.paths.ols_root.join("conf/httpd_config.conf")).unwrap();
    assert!(main.contains("map                     np_wpsite wp.com, www.wp.com"));
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "oldphp", "kind": "laravel", "domain": "l.com", "php": "7.4"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(v["message"].as_str().unwrap().contains("PHP 7.4 is not installed"));
}

#[tokio::test]
async fn agent_down_gives_clear_error() {
    let t = T::new(false).await;
    std::fs::remove_file(t._dir.path().join("data/agent.sock")).unwrap();
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "blog", "kind": "static", "domain": "a.com"}))).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
    assert!(v["hint"].as_str().unwrap().contains("nanopanel-agent"));
}

#[tokio::test]
async fn ssl_issue_status_disable_and_settings() {
    let t = T::new(false).await;
    t.call("POST", "/api/sites", Some(json!({"name": "blog", "kind": "static", "domain": "example.invalid"}))).await;
    let (s, v) = t.call("GET", "/api/sites/blog/ssl", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["cert"]["exists"], false);

    // DNS check blocks HTTP-01 when the domain does not point here
    let (s, v) = t.call("POST", "/api/sites/blog/ssl", Some(json!({"method": "http"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(v["message"].as_str().unwrap().contains("DNS does not point"), "{v}");

    let (s, v) = t.call("POST", "/api/sites/blog/ssl", Some(json!({"method": "http", "skip_dns_check": true}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["ssl"], true);
    assert!(v["cert_expires_at"].as_i64().unwrap() > 0);
    let (_, v) = t.call("GET", "/api/sites/blog/ssl", None).await;
    assert_eq!(v["cert"]["exists"], true);
    assert_eq!(v["missing"], json!([]));

    // cloudflare without token
    let (s, v) = t.call("POST", "/api/sites/blog/ssl", Some(json!({"method": "cloudflare"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(v["message"].as_str().unwrap().contains("Cloudflare"));

    // acme settings: validation and secrecy
    let (s, _) = t.call("PUT", "/api/settings/acme", Some(json!({"email": "not an email"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, v) = t.call("PUT", "/api/settings/acme", Some(json!({"email": "me@example.com", "cloudflare_token": "abcdefghijklmnopqrstuvwxyz0123456789"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["cloudflare_token_set"], true);
    assert!(!v.to_string().contains("abcdefghij"));
    let (s, v) = t.call("POST", "/api/sites/blog/ssl", Some(json!({"method": "cloudflare"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");

    let (s, v) = t.call("DELETE", "/api/sites/blog/ssl", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["ssl"], false);
    let conf = std::fs::read_to_string(t.paths.nginx_conf_dir.join("np-blog.conf")).unwrap();
    assert!(!conf.contains("443"));
}

#[tokio::test]
async fn folders_group_projects() {
    let t = T::new(false).await;
    let (s, v) = t.call("POST", "/api/folders", Some(json!({"name": "Client A", "description": "shop and api"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    // names are checked, and unique ignoring case
    let (s, _) = t.call("POST", "/api/folders", Some(json!({"name": "client a"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = t.call("POST", "/api/folders", Some(json!({"name": "<script>"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // create inside a folder; unknown folders are refused before anything is made
    let (s, _) = t.call("POST", "/api/sites", Some(json!({"name": "ghost", "kind": "static", "domain": "ghost.com", "folder": "Nope"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(!t.paths.nginx_conf_dir.join("np-ghost.conf").exists());
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "shop", "kind": "static", "domain": "shop.com", "folder": "Client A"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["folder"], "Client A");
    let (_, v) = t.call("GET", "/api/folders", None).await;
    assert_eq!(v[0]["sites"], 1);

    // rename keeps the sites inside
    let (s, _) = t.call("PUT", "/api/folders/Client%20A", Some(json!({"name": "Client B", "description": ""}))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, v) = t.call("GET", "/api/sites/shop", None).await;
    assert_eq!(v["folder"], "Client B");

    // move out and back in
    let (s, _) = t.call("PUT", "/api/sites/shop/folder", Some(json!({"folder": null}))).await;
    assert_eq!(s, StatusCode::OK);
    let (_, v) = t.call("GET", "/api/sites/shop", None).await;
    assert_eq!(v["folder"], Value::Null);
    let (s, _) = t.call("PUT", "/api/sites/shop/folder", Some(json!({"folder": "Client B"}))).await;
    assert_eq!(s, StatusCode::OK);

    // deleting the folder never deletes the site
    let (s, _) = t.call("DELETE", "/api/folders/Client%20B", None).await;
    assert_eq!(s, StatusCode::OK);
    let (s, v) = t.call("GET", "/api/sites/shop", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["folder"], Value::Null);
    let (_, v) = t.call("GET", "/api/folders", None).await;
    assert_eq!(v, json!([]));
}

#[tokio::test]
async fn app_admin_login_and_settings() {
    let t = T::new(true).await;
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "lara", "kind": "laravel", "domain": "lara.com", "php": "8.3"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = t.call("GET", "/api/sites/lara/admin", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(v["connector"].as_str().unwrap().contains("/_nanopanel/login"));
    // one-time link: the browser gets the token, the site only its hash
    let (s, v) = t.call("POST", "/api/sites/lara/admin/login", Some(json!({"user": "me@example.com"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let url = v["url"].as_str().unwrap();
    assert!(url.starts_with("http://lara.com/_nanopanel/login?token="), "{url}");
    let token = url.rsplit('=').next().unwrap();
    let rec = std::fs::read_to_string(t.paths.home_root.join("np_lara/.nanopanel/admin-login")).unwrap();
    assert!(!rec.contains(token));
    use sha2::Digest;
    let hash: String = sha2::Sha256::digest(token.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    assert!(rec.starts_with(&format!("{hash}|me@example.com|")));
    // bad input
    let (s, _) = t.call("POST", "/api/sites/lara/admin/login", Some(json!({"user": "a b"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = t.call("POST", "/api/sites/lara/admin/password", Some(json!({"user": "me@example.com", "password": "short"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    // Laravel needs no reset command
    let (s, _) = t.call("PUT", "/api/sites/lara/admin", Some(json!({"reset_cmd": "node r.js"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    // not for static sites
    let (s, _) = t.call("POST", "/api/sites", Some(json!({"name": "plain", "kind": "static", "domain": "plain.com"}))).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = t.call("GET", "/api/sites/plain/admin", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn services_install_components() {
    let t = T::new(true).await;
    let (s, v) = t.call("POST", "/api/server/components/install", Some(json!({"component": "python"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let calls = t.host.calls.lock().unwrap().clone();
    assert!(calls.iter().any(|c| c.contains("AptGet install -y -q python3 python3-venv python3-pip")), "{calls:?}");
    let (s, v) = t.call("POST", "/api/server/components/install", Some(json!({"component": "php", "version": "8.3"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert!(t.host.calls.lock().unwrap().iter().any(|c| c.contains("install -y -q lsphp83 lsphp83-common lsphp83-mysql")));
    // only known components and versions
    let (s, _) = t.call("POST", "/api/server/components/install", Some(json!({"component": "php", "version": "5.6"}))).await;
    assert!(s.is_client_error());
    let (s, _) = t.call("POST", "/api/server/components/install", Some(json!({"component": "apache"}))).await;
    assert!(s.is_client_error());
}

#[tokio::test]
async fn project_title_is_free_text_and_the_identifier_stays_strict() {
    let t = T::new(false).await;
    // a title with spaces and capitals; the identifier is the short strict name
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "alhadishop", "display_name": "Al Hadi Shop", "kind": "static", "domain": "alhadi.example.com"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["display_name"], "Al Hadi Shop");
    assert_eq!(v["name"], "alhadishop");
    assert_eq!(v["linux_user"], "np_alhadishop");
    assert!(t.paths.nginx_conf_dir.join("np-alhadishop.conf").exists());
    // the identifier is still checked: spaces, capitals and hyphens are refused
    for bad in ["Al Hadi", "al-hadi-shop", "../x", "shop;id"] {
        let (s, _) = t.call("POST", "/api/sites", Some(json!({"name": bad, "display_name": "x y", "kind": "static", "domain": "b.example.com"}))).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad}");
    }
    // titles are checked too (no markup, no control characters, not empty, not too long) and nothing is made on failure
    for bad in ["<b>x</b>", "a\nb", "x\u{0}", &"y".repeat(61), "$(id)", "a;b"] {
        let (s, _) = t.call("POST", "/api/sites", Some(json!({"name": "titletest", "display_name": bad, "kind": "static", "domain": "t.example.com"}))).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad:?}");
    }
    assert!(!t.paths.nginx_conf_dir.join("np-titletest.conf").exists());
    // without a title the identifier is shown
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "plainsite", "kind": "static", "domain": "plain.example.com"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["display_name"], "plainsite");
    // rename the title any time; the identifier and folders do not move
    let (s, v) = t.call("PUT", "/api/sites/alhadishop/title", Some(json!({"display_name": "Al Hadi Store (BD)"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["display_name"], "Al Hadi Store (BD)");
    assert_eq!(v["name"], "alhadishop");
    let (s, _) = t.call("PUT", "/api/sites/alhadishop/title", Some(json!({"display_name": "  "}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = t.call("PUT", "/api/sites/alhadishop/title", Some(json!({"display_name": "<img src=x>"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (_, v) = t.call("GET", "/api/sites", None).await;
    assert!(v.as_array().unwrap().iter().any(|s| s["display_name"] == "Al Hadi Store (BD)"), "{v}");
}


#[tokio::test]
async fn temporary_sslip_domains() {
    let t = T::new(false).await;
    // created with a temporary domain: <name>.<server ip with dashes>.sslip.io, no www
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "demo", "kind": "static", "temp_domain": true}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["primary_domain"], "demo.203-0-113-7.sslip.io");
    assert_eq!(v["www_redirect"], false);
    let conf = std::fs::read_to_string(t.paths.nginx_conf_dir.join("np-demo.conf")).unwrap();
    assert!(conf.contains("server_name demo.203-0-113-7.sslip.io;"), "{conf}");
    // only one temporary domain per project
    let (s, v) = t.call("POST", "/api/sites/demo/domains/temp", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    // add a custom domain later, then drop the temporary one: the custom one becomes primary
    let (s, v) = t.call("POST", "/api/sites/demo/domains", Some(json!({"domain": "demo.example.com"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = t.call("DELETE", "/api/sites/demo/domains/demo.203-0-113-7.sslip.io", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["primary_domain"], "demo.example.com");
    // and generate it again from the Domains tab
    let (s, v) = t.call("POST", "/api/sites/demo/domains/temp", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let doms: Vec<&str> = v["domains"].as_array().unwrap().iter().map(|d| d["domain"].as_str().unwrap()).collect();
    assert_eq!(doms, ["demo.example.com", "demo.203-0-113-7.sslip.io"]);

    // a project created with a custom domain can get one too
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "shop", "kind": "static", "domain": "shop.example.com"}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = t.call("POST", "/api/sites/shop/domains/temp", None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["domains"][1]["domain"], "shop.203-0-113-7.sslip.io");
    // nobody else may take another project's temporary domain
    let (s, v) = t.call("POST", "/api/sites/demo/domains", Some(json!({"domain": "shop.203-0-113-7.sslip.io"}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{v}");
    // bots have no domains
    let (s, v) = t.call("POST", "/api/sites", Some(json!({"name": "tgbot", "kind": "bot", "temp_domain": true, "app": {"install_cmd": "", "start_cmd": "python3 bot.py"}}))).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["domains"].as_array().unwrap().len(), 0);
    let (s, _) = t.call("POST", "/api/sites/tgbot/domains/temp", None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}
