//! Container projects through the agent with a fake host: the files it
//! writes (units, env files, firewall, Nginx, htpasswd) and its checks.
//! The real Podman behaviour is covered by containers_live.rs.

use std::fs;
use std::os::unix::fs::PermissionsExt;

use nanopanel_core::container::{AgentTemplate, ContainerAction, ContainerMode, ContainerSpec};
use nanopanel_core::limits::{Preset, ResourceLimits};
use nanopanel_core::site::{SiteKind, SiteSpec};
use nanopanel_root_agent::container_projects as cp;
use nanopanel_root_agent::containers;
use nanopanel_root_agent::host::Host;
use nanopanel_root_agent::sites::{self, Paths};
use nanopanel_root_agent::testing::{temp_paths, FakeHost};

fn setup() -> (tempfile::TempDir, FakeHost, Paths) {
    let dir = tempfile::tempdir().unwrap();
    let paths = temp_paths(dir.path(), false);
    let mut host = FakeHost::with_paths(false, &paths);
    host.fake_containers = true;
    *host.packages.lock().unwrap() = nanopanel_root_agent::pkg::PODMAN_PACKAGES.iter().map(|s| s.to_string()).collect();
    (dir, host, paths)
}

fn spec(name: &str, mode: ContainerMode, port: u16, domain: &str) -> SiteSpec {
    SiteSpec {
        name: name.into(),
        kind: if mode == ContainerMode::Compose { SiteKind::Compose } else { SiteKind::Agent },
        domains: vec![domain.into()],
        www_redirect: false,
        php: None,
        upload_mb: 64,
        max_exec_secs: 60,
        php_memory_mb: 256,
        ssl: false,
        app: None,
        limits: Some(ResourceLimits::preset(Preset::Small)),
        container: Some(ContainerSpec { mode, port, running: false }),
    }
}

const WEB: &str = "services:\n  web:\n    image: docker.io/library/nginx:1.27\n    ports: [\"127.0.0.1:18080:80\"]\n    volumes: [\"./html:/usr/share/nginx/html:ro\"]\n    environment:\n      SECRET: ${PASSWORD}\n";

#[test]
fn compose_app_lifecycle_writes_root_owned_definitions() {
    let (_d, host, paths) = setup();
    let s = spec("shop", ContainerMode::Compose, 18080, "shop.example.com");
    let m = cp::apply(&host, &paths, &s, Some(WEB), Some("PASSWORD=hunter2-very-secret\n"), &[], None).unwrap();
    assert!(m.contains("1 container"), "{m}");
    let user = containers::user_of(&host, "shop").unwrap();
    let dir = containers::quadlet_root(&paths).join(user.uid.to_string());
    let unit = fs::read_to_string(dir.join("np-web.container")).unwrap();
    for want in ["PublishPort=127.0.0.1:18080:80/tcp", "NoNewPrivileges=true", "PidsLimit=", "--memory=512m", "--memory-swap=512m", "LogDriver=journald", "Network=np-net.network"] {
        assert!(unit.contains(want), "{want}\n{unit}");
    }
    // the secret is in the 0600 env file, never in the unit
    assert!(!unit.contains("hunter2"));
    let env = paths.home("shop").join(".config/nanopanel/env/web.env");
    assert!(fs::read_to_string(&env).unwrap().contains("hunter2"));
    assert_eq!(fs::metadata(&env).unwrap().permissions().mode() & 0o777, 0o600);
    // sources are root-only
    let src = cp::sources_dir(&paths, "shop");
    assert_eq!(fs::metadata(&src).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(fs::metadata(src.join("compose.env")).unwrap().permissions().mode() & 0o777, 0o600);
    // the data folder exists, the firewall knows the user, nginx proxies
    assert!(paths.home("shop").join("data/html").is_dir());
    let fw = fs::read_to_string(nanopanel_root_agent::netguard::rules_file(&paths)).unwrap();
    assert!(fw.contains(&user.uid.to_string()), "{fw}");
    let ng = fs::read_to_string(paths.nginx_conf("shop")).unwrap();
    assert!(ng.contains("proxy_pass http://127.0.0.1:18080") && !ng.contains("auth_basic "), "{ng}");

    // Up / status / Down
    cp::control(&host, &paths, "shop", ContainerAction::Up).unwrap();
    assert!(fs::read_to_string(dir.join("np-web.container")).unwrap().contains("WantedBy=default.target"), "Up enables start at boot");
    let st = cp::status(&host, &paths, "shop").unwrap();
    assert!(st.running);
    assert_eq!(st.services[0].state, "active");
    // Update: a backup first; images that did not change mean no restart
    let m = cp::control(&host, &paths, "shop", ContainerAction::Update).unwrap();
    assert!(m.contains("is up to date"), "{m}");
    assert!(sites::list_backups(&paths, "shop").unwrap().iter().any(|b| b.reason == nanopanel_core::site::BackupReason::PreChange));
    cp::control(&host, &paths, "shop", ContainerAction::Down).unwrap();
    assert!(cp::control(&host, &paths, "shop", ContainerAction::Update).unwrap_err().contains("press Up"));
    assert!(!fs::read_to_string(dir.join("np-web.container")).unwrap().contains("WantedBy="));
    assert_eq!(cp::status(&host, &paths, "shop").unwrap().services[0].state, "inactive");
    assert!(cp::control(&host, &paths, "shop", ContainerAction::Restart).is_err(), "restart of a stopped project");
    assert!(cp::control(&host, &paths, "shop", ContainerAction::Rebuild).unwrap_err().contains("build"));
    assert!(cp::logs(&host, &paths, "shop", "nope", 10).is_err());

    // delete: backup first, then everything goes
    let r = sites::remove_site(&host, &paths, "shop").unwrap();
    assert!(r.contains("removed"));
    assert!(!dir.exists() && !src.exists() && !paths.home("shop").exists());
    assert!(!sites::list_backups(&paths, "shop").unwrap().is_empty(), "pre-delete backup");
    let fw = fs::read_to_string(nanopanel_root_agent::netguard::rules_file(&paths)).unwrap();
    assert!(!fw.contains(&user.uid.to_string()));
}

#[test]
fn malicious_compose_is_refused_by_the_agent_too() {
    let (_d, host, paths) = setup();
    for bad in [
        "services:\n  w:\n    image: alpine\n    privileged: true\n    ports: [\"127.0.0.1:18080:80\"]\n",
        "services:\n  w:\n    image: alpine\n    volumes: [\"/var/run/docker.sock:/s\"]\n    ports: [\"127.0.0.1:18080:80\"]\n",
        "services:\n  w:\n    image: alpine\n    network_mode: host\n    ports: [\"127.0.0.1:18080:80\"]\n",
        "services:\n  w:\n    image: alpine\n    ports: [\"0.0.0.0:18080:80\"]\n",
        "services:\n  w:\n    image: alpine\n    volumes: [\"/:/host\"]\n    ports: [\"127.0.0.1:18080:80\"]\n",
    ] {
        let s = spec("evil", ContainerMode::Compose, 18080, "evil.example.com");
        assert!(cp::apply(&host, &paths, &s, Some(bad), None, &[], None).is_err(), "{bad}");
    }
    assert!(host.user_ids("np_evil").is_none(), "no user is created for a refused project");
}

#[test]
fn ports_domains_and_types_are_checked() {
    let (_d, host, paths) = setup();
    let a = spec("one", ContainerMode::Compose, 18080, "one.example.com");
    cp::apply(&host, &paths, &a, Some(WEB), Some("PASSWORD=x\n"), &[], None).unwrap();
    // same port in another project
    let b = spec("two", ContainerMode::Compose, 18080, "two.example.com");
    assert!(cp::apply(&host, &paths, &b, Some(WEB), Some("PASSWORD=x\n"), &[], None).unwrap_err().contains("already used"));
    // same domain
    let other = WEB.replace("18080", "18081");
    let c = spec("three", ContainerMode::Compose, 18081, "one.example.com");
    assert!(cp::apply(&host, &paths, &c, Some(&other), Some("PASSWORD=x\n"), &[], None).unwrap_err().contains("one.example.com"));
    // reserved ports
    let db = WEB.replace("18080", "3306");
    let d = spec("four", ContainerMode::Compose, 3306, "four.example.com");
    assert!(cp::apply(&host, &paths, &d, Some(&db), Some("PASSWORD=x\n"), &[], None).is_err());
    // an agent cannot be applied over a compose project
    let e = spec("one", ContainerMode::Agent { template: AgentTemplate::N8n, settings: vec![] }, 18080, "one.example.com");
    assert!(cp::apply(&host, &paths, &e, None, None, &[("N8N_ENCRYPTION_KEY".into(), "k".into())], Some("a long enough pw")).is_err());
    // the panel cannot change a container project through ApplySite
    let mut f = a.clone();
    f.container.as_mut().unwrap().port = 18099;
    assert!(sites::apply_site(&host, &paths, &f).is_err());
}

#[test]
fn agents_get_a_password_protected_dashboard_and_masked_secrets() {
    let (_d, host, paths) = setup();
    let s = spec("flow", ContainerMode::Agent { template: AgentTemplate::N8n, settings: vec![("timezone".into(), "Asia/Dhaka".into())] }, 30001, "flow.example.com");
    // no dashboard password: refused
    assert!(cp::apply(&host, &paths, &s, None, None, &[("N8N_ENCRYPTION_KEY".into(), "0123456789abcdef0123".into())], None).is_err());
    cp::apply(&host, &paths, &s, None, None, &[("N8N_ENCRYPTION_KEY".into(), "0123456789abcdef0123".into())], Some("a long enough pw")).unwrap();
    let ht = fs::read_to_string(cp::auth_file(&paths, "flow")).unwrap();
    assert!(ht.starts_with("admin:$6$") && !ht.contains("long enough"), "{ht}");
    let ng = fs::read_to_string(paths.nginx_conf("flow")).unwrap();
    assert!(ng.contains("auth_basic \"") && ng.contains("location /webhook/"), "{ng}");
    let user = containers::user_of(&host, "flow").unwrap();
    let unit = fs::read_to_string(containers::quadlet_root(&paths).join(user.uid.to_string()).join("np-n8n.container")).unwrap();
    for want in ["ReadOnly=true", "DropCapability=all", "UserNS=keep-id:uid=1000,gid=1000", "Tmpfs=/tmp", "nosuid,nodev", "Image=docker.io/n8nio/n8n:3.5.6"] {
        assert!(unit.contains(want), "{want}\n{unit}");
    }
    assert!(!unit.contains("0123456789abcdef0123"), "secret in the unit");
    // HTTPS on: n8n's own links change (units rendered again)
    let mut on = s.clone();
    on.ssl = true;
    sites::apply_site(&host, &paths, &on).unwrap();
    let env = fs::read_to_string(paths.home("flow").join(".config/nanopanel/env/n8n.env")).unwrap();
    assert!(env.contains("N8N_PROTOCOL=https"), "{env}");
    sites::remove_site(&host, &paths, "flow").unwrap();
    assert!(!cp::auth_file(&paths, "flow").exists());
}

#[test]
fn backups_stop_a_running_project_briefly_and_restore_brings_data_back() {
    use nanopanel_core::site::BackupReason;
    let (_d, host, paths) = setup();
    let s = spec("store", ContainerMode::Compose, 18080, "store.example.com");
    cp::apply(&host, &paths, &s, Some(WEB), Some("PASSWORD=x\n"), &[], None).unwrap();
    cp::control(&host, &paths, "store", ContainerAction::Up).unwrap();
    let data = paths.home("store").join("data/html/index.html");
    fs::write(&data, "version 1").unwrap();
    // images and env files are not in the backup; they survive a restore
    let images = paths.home("store").join(".local/share/containers/storage/marker");
    fs::create_dir_all(images.parent().unwrap()).unwrap();
    fs::write(&images, "layer").unwrap();

    host.calls.lock().unwrap().clear();
    let b = sites::create_backup(&host, &paths, "store", BackupReason::Manual).unwrap();
    let calls = host.calls.lock().unwrap().join("\n");
    let stop = calls.find("stop np-web.service").expect(&calls);
    let tar = calls.find("Tar --create").expect(&calls);
    let start = calls.rfind("start np-web.service").expect(&calls);
    assert!(stop < tar && tar < start, "stopped for the copy, then started again:\n{calls}");
    assert_eq!(cp::status(&host, &paths, "store").unwrap().services[0].state, "active");

    fs::write(&data, "version 2").unwrap();
    let m = sites::restore_backup(&host, &paths, "store", &b.file).unwrap();
    assert!(m.starts_with("Restored"), "{m}");
    assert_eq!(fs::read_to_string(&data).unwrap(), "version 1");
    assert_eq!(fs::read_to_string(&images).unwrap(), "layer", "downloaded images are kept");
    assert!(paths.home("store").join(".config/nanopanel/env/web.env").exists(), "env files written again");
    assert_eq!(cp::status(&host, &paths, "store").unwrap().services[0].state, "active", "running again");
    // the state before the restore was saved
    assert!(sites::list_backups(&paths, "store").unwrap().iter().any(|b| b.reason == BackupReason::PreRestore));
}
