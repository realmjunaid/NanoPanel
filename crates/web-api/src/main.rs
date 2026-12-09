use std::net::SocketAddr;
use std::path::PathBuf;

use nanopanel_web_api::config::Config;
use nanopanel_web_api::state::AppState;
use nanopanel_web_api::{audit, auth, crypto, db, router, routes, spawn_background};

const USAGE: &str = "usage:
  nanopanel [serve] [--config PATH]     start the panel (default)
  nanopanel reset-admin [--config PATH] reset the admin password, turn off 2FA,
                                        sign out all sessions (run as the nanopanel user)
  nanopanel --version";

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let mut args = std::env::args().skip(1).peekable();
    let cmd = match args.peek().map(String::as_str) {
        Some("serve") | Some("reset-admin") => args.next().unwrap(),
        Some("--version") => {
            println!("{} {}", nanopanel_core::PRODUCT_NAME, env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("-h") | Some("--help") => {
            println!("{USAGE}");
            return Ok(());
        }
        _ => "serve".into(),
    };
    let mut config = PathBuf::from(nanopanel_core::paths::CONFIG_FILE);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--config" => config = PathBuf::from(args.next().ok_or_else(|| anyhow::anyhow!(USAGE))?),
            _ => anyhow::bail!("unknown argument {a:?}\n{USAGE}"),
        }
    }
    let mut cfg = Config::load(&config)?;
    cfg.config_path = Some(config.clone());
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    rt.block_on(async move {
        match cmd.as_str() {
            "reset-admin" => reset_admin(cfg).await,
            _ => serve(cfg).await,
        }
    })
}

async fn serve(cfg: Config) -> anyhow::Result<()> {
    if unsafe { libc::geteuid() } == 0 {
        anyhow::bail!("refusing to run as root: start nanopanel as the 'nanopanel' user");
    }
    let listen = cfg.listen;
    let insecure = cfg.insecure_http;
    let (cert, key) = (cfg.tls_cert.clone(), cfg.tls_key.clone());
    let st = AppState::new(cfg).await?;
    if let Some(_t) = routes::setup::ensure_setup_token(&st).await? {
        tracing::warn!(
            "no admin account yet: open the panel and use the setup token from {}",
            st.cfg.setup_token_path().display()
        );
    }
    if st.allowlist.is_empty() {
        tracing::warn!("no IP allowlist configured: make sure the panel port is only reachable over Tailscale or the firewall");
    }
    spawn_background(st.clone());
    let app = router(st).into_make_service_with_connect_info::<SocketAddr>();
    let handle = axum_server::Handle::new();
    let h2 = handle.clone();
    tokio::spawn(async move {
        shutdown_signal().await;
        h2.graceful_shutdown(Some(std::time::Duration::from_secs(5)));
    });
    if insecure {
        tracing::warn!("serving plain HTTP on {listen} (insecure_http = true): development only");
        axum_server::bind(listen).handle(handle).serve(app).await?;
    } else {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let tls = axum_server::tls_rustls::RustlsConfig::from_pem_file(&cert, &key)
            .await
            .map_err(|e| anyhow::anyhow!("cannot load TLS certificate {}: {e}", cert.display()))?;
        tracing::info!("{} listening on https://{listen}", nanopanel_core::PRODUCT_NAME);
        axum_server::bind_rustls(listen, tls).handle(handle).serve(app).await?;
    }
    Ok(())
}

async fn shutdown_signal() {
    use tokio::signal::unix::{signal, SignalKind};
    let mut term = signal(SignalKind::terminate()).expect("signal");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {},
        _ = term.recv() => {},
    }
}

async fn reset_admin(cfg: Config) -> anyhow::Result<()> {
    let st = AppState::new(cfg).await?;
    let row: Option<(i64, String)> = sqlx::query_as("SELECT id, username FROM users ORDER BY id LIMIT 1")
        .fetch_optional(&st.db)
        .await?;
    let Some((id, username)) = row else {
        println!("No admin account exists yet. Open the panel to run first-time setup.");
        return Ok(());
    };
    let pw = crypto::random_token(10);
    let hash = auth::hash_password(&pw)?;
    sqlx::query("UPDATE users SET password_hash=?, totp_enabled=0, totp_secret_enc=NULL, totp_pending_enc=NULL, updated_at=? WHERE id=?")
        .bind(hash)
        .bind(db::now())
        .bind(id)
        .execute(&st.db)
        .await?;
    sqlx::query("DELETE FROM sessions").execute(&st.db).await?;
    audit::record(&st.db, audit::Entry { actor: "cli", action: "admin.reset", target: &username, ip: "local", ok: true, detail: "password reset, 2FA off, sessions revoked" }).await;
    println!("Admin '{username}' was reset.\nNew password: {pw}\n2FA is OFF and all sessions are signed out.\nSign in, change the password and turn 2FA on again.");
    Ok(())
}
