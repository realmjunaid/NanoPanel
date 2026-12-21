//! NanoPanel web API (runs as the unprivileged `nanopanel` user).

pub mod agent_client;
pub mod ai_keys;
pub mod audit;
pub mod auth;
pub mod config;
pub mod crypto;
pub mod db;
pub mod error;
pub mod mcp;
pub mod monitoring;
pub mod netinfo;
pub mod ratelimit;
pub mod routes;
pub mod state;
pub mod stats;
pub mod telegram;
pub mod traffic;
pub mod web;

use axum::routing::{delete, get, post};
use axum::Router;
use tower_http::limit::RequestBodyLimitLayer;

use crate::routes::{apps, auth as a, backups as bk, cron, databases as dbs, files, github as gh, limits, mariadb as maria, monitoring as mon, pgsettings as pgs, server as s, settings as cfg, setup, sites, ssl};
use crate::state::AppState;

pub fn router(st: AppState) -> Router {
    let api = Router::new()
        .route("/setup/status", get(setup::status))
        .route("/setup", post(setup::create_admin))
        .route("/auth/login", post(a::login))
        .route("/auth/login/2fa", post(a::login_2fa))
        .route("/auth/logout", post(a::logout))
        .route("/auth/me", get(a::me))
        .route("/auth/password", post(a::change_password))
        .route("/auth/sessions", get(a::sessions))
        .route("/auth/sessions/{id}", delete(a::revoke_session))
        .route("/auth/2fa/setup", post(a::totp_setup))
        .route("/auth/2fa/enable", post(a::totp_enable))
        .route("/auth/2fa/disable", post(a::totp_disable))
        .route("/server/stats", get(s::stats))
        .route("/server/services", get(s::services))
        .route("/server/services/{service}/{action}", post(routes::system::service_action))
        .route("/server/firewall", get(routes::system::get_firewall).put(routes::system::put_firewall))
        .route("/server/fail2ban", get(routes::system::get_fail2ban))
        .route("/server/fail2ban/setup", post(routes::system::setup_fail2ban))
        .route("/server/fail2ban/unban", post(routes::system::unban))
        .route("/server/clamav", get(routes::clamav::get))
        .route("/server/clamav/setup", post(routes::clamav::setup))
        .route("/server/clamav/power", post(routes::clamav::power))
        .route("/server/clamav/scan", post(routes::clamav::scan))
        .route("/server/clamav/auto", axum::routing::put(routes::clamav::put_auto))
        .route("/sites/{name}/clamav", get(routes::clamav::get_site).put(routes::clamav::put_site))
        .route("/security", get(routes::security::get))
        .route("/security/brute-force", axum::routing::put(routes::security::put_brute_force))
        .route("/security/web", axum::routing::put(routes::security::put_web))
        .route("/security/alerts", axum::routing::put(routes::security::put_alerts))
        .route("/security/ssh/port", post(routes::security::ssh_port))
        .route("/security/ssh/confirm", post(routes::security::ssh_confirm))
        .route("/security/ssh/cancel", post(routes::security::ssh_cancel))
        .route("/security/ssh/password", axum::routing::put(routes::security::ssh_password))
        .route("/security/ssh/keys", post(routes::security::ssh_add_key))
        .route("/security/ssh/keys/remove", post(routes::security::ssh_remove_key))
        .route("/sites/{name}/waf", axum::routing::put(routes::security::put_waf))
        .route("/server/swap", get(routes::system::get_swap).put(routes::system::put_swap))
        .route("/server/updates", get(routes::system::get_updates).put(routes::system::put_updates))
        .route("/server/redis", get(routes::redis::status))
        .route("/server/redis/setup", post(routes::redis::setup))
        .route("/sites/{name}/redis", get(routes::redis::get_site).post(routes::redis::enable).delete(routes::redis::disable))
        .route("/sites/{name}/redis/password", post(routes::redis::reveal))
        .route("/sites/{name}/clone", post(routes::staging::clone))
        .route("/sites/{name}/staging", post(routes::staging::staging))
        .route("/sites/{name}/push", post(routes::staging::push))
        .route("/update", get(routes::update::get))
        .route("/update/source", axum::routing::put(routes::update::put_source))
        .route("/update/check", post(routes::update::check))
        .route("/update/apply", post(routes::update::apply))
        .route("/update/rollback", post(routes::update::rollback))
        .route("/server/journal", get(routes::system::get_journal).put(routes::system::put_journal))
        .route("/audit", get(s::audit_log))
        .route("/settings/telegram", get(cfg::get_telegram).put(cfg::put_telegram).delete(cfg::delete_telegram))
        .route("/settings/telegram/test", post(cfg::test_telegram))
        .route("/settings/panel-domain", get(cfg::get_panel_domain).put(cfg::put_panel_domain).delete(cfg::delete_panel_domain))
        .route("/settings/panel-domain/ssl", post(cfg::issue_panel_ssl))
        .route("/server/webstack", get(sites::webstack))
        .route("/server/components/install", post(routes::system::install_component))
        .route("/server/components/uninstall", post(routes::system::uninstall_component))
        .route("/sites", get(sites::list).post(sites::create))
        .route("/containers", get(routes::containers::list).post(routes::containers::create))
        .route("/containers/runtime", get(routes::containers::runtime))
        .route("/containers/runtime/install", post(routes::containers::install_runtime))
        .route("/containers/templates", get(routes::containers::templates))
        .route("/containers/catalog", get(routes::containers::catalog))
        .route("/containers/catalog/{id}", get(routes::containers::catalog_compose))
        .route("/containers/free-port", get(routes::containers::get_free_port))
        .route("/containers/{name}", get(routes::containers::get).delete(routes::containers::delete))
        .route("/containers/{name}/source", get(routes::containers::get_source).put(routes::containers::put_source))
        .route("/containers/{name}/agent", axum::routing::put(routes::containers::put_agent))
        .route("/containers/{name}/domains", axum::routing::put(routes::containers::put_domains))
        .route("/containers/{name}/domains/temp", post(routes::containers::add_temp_domain))
        .route("/containers/{name}/limits", axum::routing::put(routes::containers::put_limits))
        .route("/containers/{name}/ssl", post(routes::containers::issue_ssl))
        .route("/containers/{name}/status", get(routes::containers::status))
        .route("/containers/{name}/logs", get(routes::containers::logs))
        .route("/containers/{name}/action/{action}", post(routes::containers::control))
        .route("/folders", get(routes::folders::list).post(routes::folders::create))
        .route("/folders/{name}", axum::routing::put(routes::folders::update).delete(routes::folders::delete))
        .route("/sites/{name}/folder", axum::routing::put(routes::folders::move_site))
        .route("/sites/{name}/admin", get(routes::app_admin::get).put(routes::app_admin::settings))
        .route("/sites/{name}/admin/login", post(routes::app_admin::login))
        .route("/sites/{name}/admin/password", post(routes::app_admin::password))
        .route("/sites/{name}", get(sites::get).delete(sites::delete))
        .route("/sites/{name}/settings", axum::routing::put(sites::update_settings))
        .route("/sites/{name}/title", axum::routing::put(sites::set_title))
        .route("/sites/{name}/bot-platform", axum::routing::put(sites::set_bot_platform))
        .route("/sites/{name}/domains", post(sites::add_domain))
        .route("/sites/{name}/domains/temp", post(sites::add_temp_domain))
        .route("/sites/{name}/domains/{domain}", delete(sites::remove_domain))
        .route("/sites/{name}/domains/{domain}/primary", post(sites::make_primary))
        .route("/sites/{name}/dns", get(sites::dns))
        .route("/sites/{name}/backups", get(sites::backups).post(sites::create_backup))
        .route("/sites/{name}/backups/{file}", delete(sites::delete_backup))
        .route("/sites/{name}/backups/{file}/download", get(bk::download_site))
        .route("/sites/{name}/backups/{file}/upload", post(bk::upload_one))
        .route("/sites/{name}/backups/schedule", get(bk::get_site_schedule).put(bk::put_site_schedule))
        .route("/sites/{name}/backups/run", post(bk::run_site))
        .route("/sites/{name}/backups/verify", post(bk::verify_site))
        .route("/sites/{name}/backups/remote", get(bk::site_remote))
        .route("/sites/{name}/backups/remote/{file}", delete(bk::delete_remote))
        .route("/sites/{name}/backups/remote/{file}/restore", post(bk::restore_remote))
        .route("/backups", get(bk::overview))
        .route("/backups/storage", get(bk::get_storage).put(bk::put_storage).delete(bk::delete_storage))
        .route("/backups/storage/test", post(bk::test_storage))
        .route("/backups/key", post(bk::reveal_key))
        .route("/backups/panel", get(bk::panel_files).post(bk::run_panel))
        .route("/backups/panel/schedule", axum::routing::put(bk::put_panel_schedule))
        .route("/backups/panel/verify", post(bk::verify_panel))
        .route("/backups/panel/{file}/download", get(bk::download_panel))
        .route("/sites/{name}/backups/{file}/restore", post(sites::restore_backup))
        .route("/sites/{name}/ssl", get(ssl::status).post(ssl::issue_cert).delete(ssl::disable))
        .route("/settings/acme", get(ssl::get_acme).put(ssl::put_acme))
        .route("/settings/ai-keys", get(ai_keys::list).post(ai_keys::create))
        .route("/settings/ai-keys/{id}", delete(ai_keys::revoke))
        .route("/sites/{name}/app", get(apps::status).put(apps::update_app))
        .route("/sites/{name}/app/{action}", post(apps::control))
        .route("/sites/{name}/deploys/{release}", get(apps::deploy_status))
        .route("/sites/{name}/releases", get(apps::releases))
        .route("/sites/{name}/releases/{release}/rollback", post(apps::rollback))
        .route("/sites/{name}/clear-cache", post(apps::clear_cache))
        .route("/sites/{name}/releases/{release}", axum::routing::delete(apps::delete_release))
        .route("/sites/{name}/logs", get(apps::logs))
        .route("/sites/{name}/env", get(apps::get_env).put(apps::put_env))
        .route("/runtimes/node", post(apps::install_node))
        .route("/sites/{name}/limits", get(limits::get).put(limits::put))
        .route("/sites/{name}/usage", get(limits::usage))
        .route("/sites/{name}/metrics", get(mon::site))
        .route("/monitoring/server", get(mon::server))
        .route("/monitoring/sites", get(mon::sites))
        .route("/traffic", get(crate::traffic::overview))
        .route("/settings/bandwidth", axum::routing::put(crate::traffic::put_plan))
        .route("/sites/{name}/bandwidth", get(crate::traffic::get_site).put(crate::traffic::put_site))
        .route("/containers/{name}/bandwidth", get(crate::traffic::get_container).put(crate::traffic::put_container))
        .route("/databases", get(dbs::all).post(dbs::create_standalone))
        .route("/databases/postgres", get(dbs::pg_server).post(dbs::pg_install))
        .route("/databases/postgres/client", post(dbs::pg_install_client))
        .route("/databases/standalone/{db}", delete(dbs::sa_delete))
        .route("/databases/standalone/{db}/password", get(dbs::sa_reveal).post(dbs::sa_reset))
        .route("/databases/standalone/{db}/tables", get(dbs::sa_tables))
        .route("/databases/standalone/{db}/export", get(dbs::sa_export))
        .route("/databases/standalone/{db}/connect", post(dbs::sa_connect))
        .route("/databases/standalone/{db}/disconnect", post(dbs::sa_disconnect))
        .route("/databases/server", get(dbs::server).post(dbs::install_server))
        .route("/databases/mariadb", get(maria::page))
        .route("/databases/mariadb/settings", post(maria::save))
        .route("/databases/mariadb/limit", post(maria::set_limit))
        .route("/databases/mariadb/restart", post(maria::restart))
        .route("/databases/mariadb/slow-log", get(maria::slow_log))
        .route("/databases/postgresql", get(pgs::page))
        .route("/databases/postgresql/settings", post(pgs::save))
        .route("/databases/postgresql/limit", post(pgs::set_limit))
        .route("/databases/postgresql/restart", post(pgs::restart))
        .route("/databases/postgresql/kill", post(pgs::kill))
        .route("/databases/postgresql/slow-log", get(pgs::slow_log))
        .route("/sites/{name}/databases", get(dbs::list).post(dbs::create))
        .route("/sites/{name}/databases/{db}", delete(dbs::delete))
        .route("/sites/{name}/databases/{db}/password", get(dbs::reveal_password).post(dbs::reset_password))
        .route("/sites/{name}/databases/{db}/tables", get(dbs::tables))
        .route("/sites/{name}/databases/{db}/export", get(dbs::export))
        .route("/sites/{name}/wordpress", get(dbs::wp_status))
        .route("/settings/github", get(gh::get_settings).put(gh::put_settings).delete(gh::delete_settings))
        .route("/github/app/manifest", post(routes::github_app::start))
        .route("/github/app/install", post(routes::github_app::install_link))
        .route("/github/app/callback", get(routes::github_app::callback))
        .route("/github/app/installed", get(routes::github_app::installed))
        .route("/github/repos", get(gh::repos))
        .route("/github/repos/{owner}/{repo}/branches", get(gh::branches))
        .route("/sites/{name}/git", get(gh::status).put(gh::put_source).delete(gh::delete_source))
        .route("/sites/{name}/git/deploy", post(gh::deploy))
        .route("/sites/{name}/files", get(files::list))
        .route("/sites/{name}/files/read", get(files::read))
        .route("/sites/{name}/files/download", get(files::download))
        .route("/sites/{name}/files/op", post(files::op))
        .route("/sites/{name}/log", get(files::read_log))
        .route("/sites/{name}/log/download", get(files::download_log))
        .route("/sites/{name}/cron", get(cron::list).post(cron::create))
        .route("/sites/{name}/cron/{job}", axum::routing::put(cron::update).delete(cron::delete))
        .route("/sites/{name}/cron/{job}/run", post(cron::run))
        .route("/sites/{name}/wordpress/install", post(dbs::wp_install))
        .route("/sites/{name}/wordpress/cli", post(dbs::wp_cli))
        .route("/sites/{name}/wordpress/admins", get(dbs::wp_admins))
        .route("/sites/{name}/wordpress/login", post(dbs::wp_login))
        .layer(RequestBodyLimitLayer::new(1024 * 1024))
        // zip uploads: streamed to disk, checked against the limit while reading
        .merge(
            Router::new()
                .route("/sites/{name}/deploy", post(apps::deploy))
                .layer(axum::extract::DefaultBodyLimit::disable())
                .layer(RequestBodyLimitLayer::new(apps::MAX_UPLOAD as usize + 1024)),
        )
        .merge(
            Router::new()
                .route("/sites/{name}/databases/{db}/import", post(dbs::import))
                .route("/databases/standalone/{db}/import", post(dbs::sa_import))
                .route("/sites/{name}/files/upload", post(files::upload))
                .layer(axum::extract::DefaultBodyLimit::disable())
                .layer(RequestBodyLimitLayer::new(dbs::MAX_IMPORT as usize + 1024)),
        )
        .fallback(|| async { error::ApiError::not_found() });

    // the same routes, called in-process by the MCP endpoint for AI keys
    let internal = api.clone().with_state(st.clone());

    Router::new()
        .nest("/api", api)
        .merge(mcp::routes(internal))
        .fallback(web::static_handler)
        .layer(axum::middleware::from_fn(web::csrf_guard))
        .layer(axum::middleware::from_fn(web::security_headers))
        .layer(axum::middleware::from_fn_with_state(st.clone(), web::ip_allowlist))
        .with_state(st)
}

/// Background jobs: CPU sampling and expired-session cleanup.
pub fn spawn_background(st: AppState) {
    let s1 = st.clone();
    tokio::spawn(async move {
        let mut iv = tokio::time::interval(std::time::Duration::from_secs(3));
        loop {
            iv.tick().await;
            s1.stats.sample_cpu();
        }
    });
    let s2 = st.clone();
    tokio::spawn(async move {
        // first run a minute after start, then daily
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        let mut iv = tokio::time::interval(std::time::Duration::from_secs(86_400));
        loop {
            iv.tick().await;
            routes::ssl::check_expiry(&s2).await;
            routes::system::daily_check(&s2).await;
        }
    });
    let s7 = st.clone();
    tokio::spawn(async move {
        // new panel releases: a minute after start, then every 6 hours
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        let mut iv = tokio::time::interval(std::time::Duration::from_secs(routes::update::CHECK_EVERY_SECS));
        iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            iv.tick().await;
            routes::update::scheduled_check(&s7).await;
        }
    });
    let s6 = st.clone();
    tokio::spawn(async move {
        // once the panel is up and serving
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        routes::update::report_healthy(&s6).await;
    });
    let s5 = st.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        let mut iv = tokio::time::interval(std::time::Duration::from_secs(60));
        iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            iv.tick().await;
            routes::backups::tick(&s5).await;
        }
    });
    let s4 = st.clone();
    tokio::spawn(async move {
        let mut iv = tokio::time::interval(std::time::Duration::from_secs(monitoring::interval_secs(&s4)));
        iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            iv.tick().await;
            monitoring::tick(&s4).await;
        }
    });
    let sclam = st.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(180)).await;
        let mut iv = tokio::time::interval(std::time::Duration::from_secs(600));
        iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            iv.tick().await;
            routes::clamav::auto_check(&sclam).await;
        }
    });
    let s3 = st.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(120)).await;
        let mut iv = tokio::time::interval(std::time::Duration::from_secs(300));
        loop {
            iv.tick().await;
            routes::limits::check_all(&s3).await;
        }
    });
    tokio::spawn(async move {
        let mut iv = tokio::time::interval(std::time::Duration::from_secs(3600));
        loop {
            iv.tick().await;
            let t = db::now();
            let _ = sqlx::query("DELETE FROM sessions WHERE expires_at < ? OR last_seen_at < ?")
                .bind(t)
                .bind(t - auth::SESSION_IDLE)
                .execute(&st.db)
                .await;
            // keep one year of audit log
            let _ = sqlx::query("DELETE FROM audit_log WHERE ts < ?").bind(t - 365 * 24 * 3600).execute(&st.db).await;
        }
    });
}
