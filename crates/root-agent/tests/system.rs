//! Phase 11: firewall, fail2ban, swap, updates, journal, services, logrotate.

use std::sync::Arc;

use nanopanel_core::protocol::{AgentCommand, AgentResponse, ManagedService};
use nanopanel_core::site::{SiteKind, SiteSpec};
use nanopanel_core::system::{FirewallConfig, OpenPort, Proto, ServiceAction};
use nanopanel_root_agent::sites::{self, Paths};
use nanopanel_root_agent::testing::{temp_paths, FakeHost};
use nanopanel_root_agent::{handle, Agent, Systemd};

fn setup() -> (tempfile::TempDir, Arc<Agent>, Arc<FakeHost>, Paths) {
    let d = tempfile::tempdir().unwrap();
    let paths = temp_paths(d.path(), false);
    let h = Arc::new(FakeHost::with_paths(false, &paths));
    (d, Agent::new(Arc::new(Systemd), h.clone(), paths.clone()), h, paths)
}

fn msg(r: AgentResponse) -> String {
    match r {
        AgentResponse::Done { message } | AgentResponse::Error { message } => message,
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn firewall_keeps_ssh_open_and_validates() {
    let (_d, a, h, paths) = setup();
    std::fs::create_dir_all(paths.etc.join("ssh")).unwrap();
    std::fs::write(paths.etc.join("ssh/sshd_config"), "Port 2222\n").unwrap();
    let cfg = FirewallConfig { panel_port: 8443, panel_from: vec!["203.0.113.7".into()], tailscale: false, extra: vec![OpenPort { port: 25565, proto: Proto::Tcp, note: "game".into() }] };
    let m = msg(handle(AgentCommand::SetFirewall { config: cfg.clone() }, &a).await);
    assert!(m.contains("SSH stays open on port 2222"), "{m}");
    let calls = h.calls.lock().unwrap().join("\n");
    assert!(calls.contains("Ufw limit 2222/tcp"), "{calls}");
    assert!(calls.contains("Ufw allow from 203.0.113.7 to any port 8443 proto tcp"));
    assert!(calls.contains("Ufw allow 25565/tcp"));
    assert!(calls.contains("Ufw --force enable"));
    // the ssh rule is added before the firewall is enabled
    assert!(calls.find("limit 2222").unwrap() < calls.find("--force enable").unwrap());
    let mut bad = cfg.clone();
    bad.extra[0].port = 2222;
    assert!(msg(handle(AgentCommand::SetFirewall { config: bad }, &a).await).contains("cannot be added"));
    let mut bad = cfg;
    bad.panel_from = vec!["0.0.0.0/0 && reboot".into()];
    assert!(!msg(handle(AgentCommand::SetFirewall { config: bad }, &a).await).starts_with("Firewall on"));
    let AgentResponse::Firewall { info } = handle(AgentCommand::FirewallStatus, &a).await else { panic!() };
    assert_eq!(info.ssh_port, 2222);
}

#[tokio::test(flavor = "multi_thread")]
async fn swap_fail2ban_updates_journal_services() {
    let (_d, a, _h, paths) = setup();
    std::fs::create_dir_all(&paths.etc).unwrap();
    std::fs::write(paths.etc.join("fstab"), "UUID=abc / ext4 defaults 0 1\n").unwrap();
    let m = msg(handle(AgentCommand::SetSwap { size_mb: 512, swappiness: 10 }, &a).await);
    assert!(m.contains("512 MB"), "{m}");
    let fstab = std::fs::read_to_string(paths.etc.join("fstab")).unwrap();
    assert!(fstab.starts_with("UUID=abc") && fstab.contains(&format!("{} none swap sw 0 0", paths.swapfile.display())), "{fstab}");
    assert!(std::fs::read_to_string(paths.etc.join("sysctl.d/60-nanopanel.conf")).unwrap().contains("vm.swappiness = 10"));
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&paths.swapfile).unwrap().permissions().mode() & 0o777, 0o600);
    // resize, then off
    msg(handle(AgentCommand::SetSwap { size_mb: 1024, swappiness: 10 }, &a).await);
    assert_eq!(std::fs::read_to_string(paths.etc.join("fstab")).unwrap().matches("swap sw").count(), 1);
    msg(handle(AgentCommand::SetSwap { size_mb: 0, swappiness: 60 }, &a).await);
    assert!(!std::fs::read_to_string(paths.etc.join("fstab")).unwrap().contains("swap"));
    assert!(!paths.swapfile.exists());
    assert!(msg(handle(AgentCommand::SetSwap { size_mb: 10, swappiness: 10 }, &a).await).contains("256 MB"));
    assert!(msg(handle(AgentCommand::SetSwap { size_mb: 10_000_000, swappiness: 10 }, &a).await).contains("32 GB"));

    msg(handle(AgentCommand::SetupFail2ban { panel_port: 8443, brute_force: None }, &a).await);
    let jail = std::fs::read_to_string(paths.etc.join("fail2ban/jail.d/nanopanel.local")).unwrap();
    assert!(jail.contains("[nanopanel]") && jail.contains("port = 8443") && jail.contains("[sshd]"));
    assert!(std::fs::read_to_string(paths.etc.join("fail2ban/filter.d/nanopanel.conf")).unwrap().contains("login failed from <HOST>"));
    assert!(msg(handle(AgentCommand::Unban { jail: "sshd".into(), ip: "1.2.3.4; reboot".into() }, &a).await).contains("not an IP"));
    assert!(msg(handle(AgentCommand::Unban { jail: "../x".into(), ip: "1.2.3.4".into() }, &a).await).contains("jail"));

    // Security page commands through the socket protocol
    let bf = nanopanel_core::security::BruteForce { max_retry: 3, ..Default::default() };
    msg(handle(AgentCommand::SetupFail2ban { panel_port: 8443, brute_force: Some(bf.clone()) }, &a).await);
    assert!(std::fs::read_to_string(paths.etc.join("fail2ban/jail.d/nanopanel.local")).unwrap().contains("maxretry = 3"));
    let web = nanopanel_core::security::WebShield { rate_limit: true, ..Default::default() };
    msg(handle(AgentCommand::SetWebShield { web: web.clone() }, &a).await);
    let AgentResponse::Security { info } = handle(AgentCommand::SecurityStatus, &a).await else { panic!() };
    assert_eq!((info.settings.brute_force, info.settings.web), (bf, web));
    assert!(msg(handle(AgentCommand::SshSetPassword { enabled: false }, &a).await).contains("Add an SSH key"));
    assert!(msg(handle(AgentCommand::SshAddKey { key: "ssh-ed25519 AAAA; reboot".into() }, &a).await).contains("base64"));
    assert!(msg(handle(AgentCommand::SetWaf { name: "../etc".into(), mode: nanopanel_core::security::WafMode::On }, &a).await).len() > 3);
    let AgentResponse::SecurityEvents { .. } = handle(AgentCommand::SecurityEvents, &a).await else { panic!() };

    msg(handle(AgentCommand::SetAutoUpdates { enabled: true }, &a).await);
    let AgentResponse::Updates { info } = handle(AgentCommand::UpdatesStatus { refresh: false }, &a).await else { panic!() };
    assert!(info.auto_enabled);
    std::fs::create_dir_all(&paths.run_dir).unwrap();
    std::fs::write(paths.run_dir.join("reboot-required"), "").unwrap();
    std::fs::write(paths.run_dir.join("reboot-required.pkgs"), "linux-image-6.8\n").unwrap();
    let AgentResponse::Updates { info } = handle(AgentCommand::UpdatesStatus { refresh: true }, &a).await else { panic!() };
    assert!(info.reboot_required && info.reboot_packages == vec!["linux-image-6.8".to_string()]);

    msg(handle(AgentCommand::SetJournal { max_mb: 500, vacuum: true }, &a).await);
    let AgentResponse::Journal { info } = handle(AgentCommand::JournalStatus, &a).await else { panic!() };
    assert_eq!(info.max_mb, Some(500));
    assert!(msg(handle(AgentCommand::SetJournal { max_mb: 5, vacuum: false }, &a).await).contains("100 MB"));

    assert!(msg(handle(AgentCommand::ServiceControl { service: ManagedService::NanoPanel, action: ServiceAction::Restart }, &a).await).contains("SSH"));
    assert!(msg(handle(AgentCommand::ServiceControl { service: ManagedService::Nginx, action: ServiceAction::Reload }, &a).await).contains("reloaded"));
}

#[tokio::test(flavor = "multi_thread")]
async fn site_logs_are_rotated_as_the_site_user() {
    let (_d, _a, h, paths) = setup();
    let spec = SiteSpec { name: "rot".into(), kind: SiteKind::Static, domains: vec!["rot.example.com".into()], www_redirect: false, php: None, upload_mb: 64, max_exec_secs: 60, php_memory_mb: 256, ssl: false, app: None, limits: None, container: None };
    sites::apply_site(h.as_ref(), &paths, &spec).unwrap();
    let f = paths.etc.join("logrotate.d/nanopanel-rot");
    let t = std::fs::read_to_string(&f).unwrap();
    assert!(t.contains("su np_rot np_rot") && t.contains("/home/np_rot/logs/*.log {"), "{t}");
    sites::remove_site(h.as_ref(), &paths, "rot").unwrap();
    assert!(!f.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn start_stop_only_for_optional_services() {
    let (_d, a, h, paths) = setup();
    std::fs::create_dir_all(paths.pg_conf.join("16/main")).unwrap();
    std::fs::write(paths.pg_conf.join("16/main/postgresql.conf"), "").unwrap();
    *h.pg_running.lock().unwrap() = Some(true);
    let ctl = |service, action| AgentCommand::ServiceControl { service, action };
    // stop keeps it stopped after a reboot; start brings it back the same way
    let m = msg(handle(ctl(ManagedService::OpenLiteSpeed, ServiceAction::Stop), &a).await);
    assert!(m.contains("stopped"), "{m}");
    let m = msg(handle(ctl(ManagedService::Redis, ServiceAction::Start), &a).await);
    assert!(m.contains("started"), "{m}");
    msg(handle(ctl(ManagedService::Fail2ban, ServiceAction::Stop), &a).await);
    msg(handle(ctl(ManagedService::Postgresql, ServiceAction::Start), &a).await);
    let calls = h.calls.lock().unwrap().clone();
    for c in ["Systemctl disable --now lshttpd.service", "Systemctl enable --now redis-server.service", "Systemctl disable --now fail2ban.service", "Systemctl enable --now postgresql.service", "Systemctl start postgresql@16-main.service"] {
        assert!(calls.iter().any(|x| x == c), "{c} missing: {calls:?}");
    }
    // the panel needs these: never stopped from here
    h.calls.lock().unwrap().clear();
    for s in [ManagedService::Nginx, ManagedService::Mariadb, ManagedService::NanoPanel] {
        for act in [ServiceAction::Stop, ServiceAction::Start] {
            let r = handle(ctl(s, act), &a).await;
            assert!(matches!(&r, AgentResponse::Error { message } if message.contains("cannot be stopped or started here")), "{s:?} {r:?}");
        }
    }
    assert!(h.calls.lock().unwrap().is_empty());
    assert!(ManagedService::Redis.can_toggle() && !ManagedService::Nginx.can_toggle());
}

#[tokio::test(flavor = "multi_thread")]
async fn postgresql_start_means_the_database_answers() {
    // Seen on the real VPS: postgresql.service (an umbrella on Ubuntu) was
    // "active" while the 16-main cluster was down, so Start did nothing.
    let (_d, a, h, paths) = setup();
    std::fs::create_dir_all(paths.pg_conf.join("16/main")).unwrap();
    std::fs::write(paths.pg_conf.join("16/main/postgresql.conf"), "").unwrap();
    std::fs::create_dir_all(paths.pg_conf.join("16/bad name")).unwrap();
    assert_eq!(nanopanel_root_agent::postgres::cluster_units(&paths.pg_conf), vec!["postgresql@16-main.service"]);
    let ctl = |action| AgentCommand::ServiceControl { service: ManagedService::Postgresql, action };

    // the cluster does not come up: say so, with its log, instead of "started"
    *h.pg_running.lock().unwrap() = Some(false);
    let r = handle(ctl(ServiceAction::Start), &a).await;
    assert!(matches!(&r, AgentResponse::Error { message } if message.contains("did not start")), "{r:?}");
    assert!(h.calls.lock().unwrap().iter().any(|c| c == "Systemctl start postgresql@16-main.service"));
    assert!(h.calls.lock().unwrap().iter().any(|c| c.starts_with("Journalctl -u postgresql@16-main.service")));

    *h.pg_running.lock().unwrap() = Some(true);
    assert!(msg(handle(ctl(ServiceAction::Restart), &a).await).contains("restarted"));
    assert!(h.calls.lock().unwrap().iter().any(|c| c == "Systemctl restart postgresql@16-main.service"));
    h.calls.lock().unwrap().clear();
    assert!(msg(handle(ctl(ServiceAction::Stop), &a).await).contains("stopped"));
    let calls = h.calls.lock().unwrap().clone();
    assert!(calls.iter().any(|c| c == "Systemctl stop postgresql@16-main.service"), "{calls:?}");

    // the Server page shows the cluster's state, not the umbrella's
    use nanopanel_core::protocol::ServiceState as S;
    assert_eq!(nanopanel_root_agent::combine_states(&[S::Inactive, S::Active]), S::Active);
    assert_eq!(nanopanel_root_agent::combine_states(&[S::Failed]), S::Failed);
    assert_eq!(nanopanel_root_agent::combine_states(&[]), S::Unknown);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_restart_says_why() {
    // Seen on the real VPS: "Job for redis-server.service failed" and nothing else.
    let (_d, a, h, paths) = setup();
    h.failing_units.lock().unwrap().push("redis-server.service".into());
    let jdir = paths.deploy_logs.parent().unwrap().join("journal");
    std::fs::create_dir_all(&jdir).unwrap();
    std::fs::write(jdir.join("redis-server.service.log"), "Starting redis-server.service - Advanced key-value store...\n*** FATAL CONFIG FILE ERROR (Redis 7.0.15) ***\nFatal error, can't open config file '/etc/redis/redis.conf': Permission denied\nredis-server.service: Failed with result 'exit-code'.\n").unwrap();
    let r = handle(AgentCommand::ServiceControl { service: ManagedService::Redis, action: ServiceAction::Restart }, &a).await;
    assert!(matches!(&r, AgentResponse::Error { message } if message.contains("Permission denied") && !message.contains("Failed with result")), "{r:?}");
}
