use std::path::PathBuf;
use std::sync::Arc;

use nanopanel_core::paths;
use nanopanel_root_agent::host::RealHost;
use nanopanel_root_agent::sites::Paths;
use nanopanel_root_agent::{bind, lookup_user, run, Agent, AgentConfig, Systemd};

const USAGE: &str = "usage: nanopanel-agent [--socket PATH] [--panel-user NAME]
       nanopanel-agent --version
       nanopanel-agent rollback     put back the binaries kept by the last update
       nanopanel-agent escape-test [PANEL_PORT]   container escape suite (test server only)

Privileged helper for NanoPanel. Run as root by nanopanel-agent.service.
Only the panel user (default: nanopanel) and root may connect.";

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    // file manager helper: started by the agent as a site user
    let argv: Vec<String> = std::env::args().collect();
    if argv.get(1).map(String::as_str) == Some("fsop") {
        std::process::exit(nanopanel_root_agent::fsops::helper_main(&argv[2..]));
    }
    match argv.get(1).map(String::as_str) {
        Some("--version") => {
            println!("{} agent {}", nanopanel_core::PRODUCT_NAME, nanopanel_root_agent::update::VERSION);
            return Ok(());
        }
        // over SSH, when an update left the panel unreachable:
        //   sudo /opt/nanopanel/update/previous/nanopanel-agent rollback
        Some("rollback") => {
            let paths = Paths::system();
            match nanopanel_root_agent::update::rollback(&RealHost, &paths, None) {
                Ok(m) => {
                    println!("{m}");
                    return Ok(());
                }
                Err(e) => anyhow::bail!(e),
            }
        }
        // run by fail2ban's "nanopanel" action: nanopanel-agent f2b ban|unban <jail> <ip>
        Some("f2b") => {
            let rest: Vec<String> = argv.iter().skip(2).cloned().collect();
            match nanopanel_root_agent::security::f2b_cli(&RealHost, &Paths::system(), &rest) {
                Ok(_) => return Ok(()),
                Err(e) => anyhow::bail!(e),
            }
        }
        Some("escape-test") => {
            let port = argv.get(2).and_then(|p| p.parse().ok()).unwrap_or(8443);
            if unsafe { libc::geteuid() } != 0 {
                anyhow::bail!("run as root");
            }
            let checks = nanopanel_root_agent::escape::run(&RealHost, &Paths::system(), port);
            std::process::exit(if nanopanel_root_agent::escape::report(&checks) { 0 } else { 1 });
        }
        _ => {}
    }
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let mut socket = PathBuf::from(paths::AGENT_SOCKET);
    let mut panel_user = String::from("nanopanel");
    let mut sandbox: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--socket" => socket = PathBuf::from(args.next().ok_or_else(|| anyhow::anyhow!(USAGE))?),
            "--panel-user" => panel_user = args.next().ok_or_else(|| anyhow::anyhow!(USAGE))?,
            // automated tests only: fake system commands, files under DIR
            "--test-sandbox" => sandbox = Some(PathBuf::from(args.next().ok_or_else(|| anyhow::anyhow!(USAGE))?)),
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            _ => anyhow::bail!("unknown argument {a:?}\n{USAGE}"),
        }
    }

    let (allowed_uids, socket_gid) = match lookup_user(&panel_user) {
        Some((uid, gid)) => (vec![uid], Some(gid)),
        None => {
            tracing::warn!(panel_user, "panel user not found; only root may connect");
            (vec![], None)
        }
    };
    // the test sandbox may run as a normal user: then the panel is the same
    // user and the socket keeps its owner (chown would need root)
    let socket_gid = if sandbox.is_some() && unsafe { libc::geteuid() } != 0 { None } else { socket_gid };
    let cfg = AgentConfig { socket, allowed_uids, socket_gid };
    if sandbox.is_none() {
        // servers set up by v0.1.x have service settings that break project creation
        match nanopanel_root_agent::update::repair_unit(&RealHost, &Paths::system()) {
            Ok(true) => tracing::warn!("repaired nanopanel-agent.service (drop-in written); restarting once"),
            Ok(false) => {}
            Err(e) => tracing::warn!("could not repair nanopanel-agent.service: {e}"),
        }
        // config files written 0600 by agents before v0.2.3 (UMask 0077)
        std::thread::spawn(|| {
            for note in nanopanel_root_agent::system::repair_on_start(&RealHost, &Paths::system()) {
                tracing::warn!("startup repair: {note}");
            }
        });
        // HTTPS sites from before v0.3.9 do not serve the DNS check file over HTTPS yet
        std::thread::spawn(|| {
            for name in nanopanel_root_agent::sites::add_dns_probe_on_start(&RealHost, &Paths::system()) {
                tracing::info!("Nginx config of {name} rewritten (DNS check over HTTPS)");
            }
        });
        // OpenLiteSpeed may hold a public 8088/7080 listener, or run an old config
        std::thread::spawn(|| match nanopanel_root_agent::sites::secure_ols_on_start(&RealHost, &Paths::system()) {
            Ok(true) => tracing::warn!("OpenLiteSpeed was public or ran an old config; rewrote it and restarted it fully"),
            Ok(false) => {}
            Err(e) => tracing::warn!("could not repair OpenLiteSpeed: {e}"),
        });
    }
    let listener = bind(&cfg)?;
    let agent = match &sandbox {
        Some(dir) => {
            tracing::warn!(dir = %dir.display(), "TEST SANDBOX: system commands are faked");
            let paths = nanopanel_root_agent::testing::temp_paths(dir, false);
            nanopanel_root_agent::testing::link_system_node(&paths);
            let mut host = nanopanel_root_agent::testing::FakeHost::with_paths(false, &paths);
            // e2e tests turn PHP on by writing this file
            host.ols_marker = Some(paths.ols_root.join("conf/httpd_config.conf"));
            // container projects: simulated users, user systemd and podman
            host.fake_containers = true;
            Agent::new(Arc::new(Systemd), Arc::new(host), paths)
        }
        None => Agent::new(Arc::new(Systemd), Arc::new(RealHost), Paths::system()),
    };
    nanopanel_root_agent::apps::recover_interrupted(&agent.paths);
    let window = std::time::Duration::from_secs(
        std::env::var("NANOPANEL_UPDATE_WINDOW_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(nanopanel_core::update::HEALTH_WINDOW_SECS),
    );
    nanopanel_root_agent::update::on_start(agent.host.clone(), agent.paths.clone(), window);
    tracing::info!(socket = %cfg.socket.display(), "nanopanel-agent listening");
    tokio::select! {
        r = run(listener, cfg.allowed_uids.clone(), agent) => r,
        _ = tokio::signal::ctrl_c() => Ok(()),
    }
}
