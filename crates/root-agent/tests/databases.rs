//! MariaDB tests against a real local server (skipped when none is running),
//! and the WordPress install flow with a fake PHP.

use std::sync::Arc;

use nanopanel_core::db::WpAction;
use nanopanel_core::protocol::{AgentCommand, AgentResponse};
use nanopanel_core::site::BackupReason;
use nanopanel_core::site::{PhpVersion, SiteKind, SiteSpec};
use nanopanel_root_agent::databases;
use nanopanel_root_agent::sites;
use nanopanel_root_agent::testing::{temp_paths, FakeHost};
use nanopanel_root_agent::{handle, Agent, Systemd};

fn spec(name: &str, kind: SiteKind) -> SiteSpec {
    SiteSpec {
        name: name.into(),
        kind,
        domains: vec![format!("{name}.example.com")],
        www_redirect: false,
        php: kind.is_php().then_some(PhpVersion::Php83),
        upload_mb: 64,
        max_exec_secs: 60, php_memory_mb: 256,
        ssl: false,
        app: None,
        limits: None,
    }
}

fn mariadb_up() -> bool {
    std::process::Command::new("mariadb").args(["--protocol=socket", "-uroot", "-e", "SELECT 1"]).output().map(|o| o.status.success()).unwrap_or(false)
}

const PW: &str = "Abcdefghijklmnop1234";

fn upload(paths: &sites::Paths, body: &[u8]) -> String {
    let id: String = format!("{:0>64}", format!("{:x}{:x}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    let id = id[id.len() - 64..].to_string();
    std::fs::write(paths.uploads.join(format!("{id}.import")), body).unwrap();
    id
}

#[tokio::test(flavor = "multi_thread")]
async fn databases_end_to_end() {
    if !mariadb_up() {
        eprintln!("skipped: no MariaDB running");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let paths = temp_paths(d.path(), false);
    let host = Arc::new(FakeHost::with_paths(false, &paths));
    let agent = Agent::new(Arc::new(Systemd), host.clone(), paths.clone());
    let site = format!("t{}", std::process::id() % 1_000_000);
    let db = format!("{site}_main");
    databases::drop_all(host.as_ref(), &site);
    sites::apply_site(host.as_ref(), &paths, &spec(&site, SiteKind::Static)).unwrap();

    let ok = |r: AgentResponse| assert!(matches!(r, AgentResponse::Done { .. }), "{r:?}");
    ok(handle(AgentCommand::CreateDatabase { site: site.clone(), db: db.clone(), password: PW.into() }, &agent).await);
    // wrong prefix and bad password are refused
    let r = handle(AgentCommand::CreateDatabase { site: site.clone(), db: "other_main".into(), password: PW.into() }, &agent).await;
    assert!(matches!(r, AgentResponse::Error { .. }));
    let r = handle(AgentCommand::CreateDatabase { site: site.clone(), db: format!("{site}_x"), password: "short'".into() }, &agent).await;
    assert!(matches!(r, AgentResponse::Error { .. }));

    // import as the database's own user
    let sql = b"CREATE TABLE posts (id INT PRIMARY KEY, title VARCHAR(50));\nINSERT INTO posts VALUES (1,'hello'),(2,'world');\n";
    let id = upload(&paths, sql);
    ok(handle(AgentCommand::ImportDatabase { site: site.clone(), db: db.clone(), password: PW.into(), upload: id.clone() }, &agent).await);
    assert!(!paths.uploads.join(format!("{id}.import")).exists(), "upload removed");
    let AgentResponse::Tables { tables } = handle(AgentCommand::DbTables { site: site.clone(), db: db.clone() }, &agent).await else { panic!() };
    assert_eq!(tables.len(), 1);
    assert_eq!(tables[0].name, "posts");

    // a dump cannot reach other databases
    let id = upload(&paths, b"USE mysql;\nCREATE TABLE evil (x INT);\n");
    let r = handle(AgentCommand::ImportDatabase { site: site.clone(), db: db.clone(), password: PW.into(), upload: id }, &agent).await;
    assert!(matches!(&r, AgentResponse::Error { message } if message.contains("import failed")), "{r:?}");

    // gzip import
    let plain = d.path().join("x.sql");
    std::fs::write(&plain, "INSERT INTO posts VALUES (3,'gz');\n").unwrap();
    let gz = std::process::Command::new("gzip").arg("-c").arg(&plain).output().unwrap().stdout;
    let id = upload(&paths, &gz);
    ok(handle(AgentCommand::ImportDatabase { site: site.clone(), db: db.clone(), password: PW.into(), upload: id }, &agent).await);
    let n = databases::sql(host.as_ref(), &format!("SELECT COUNT(*) FROM `{db}`.posts;")).unwrap();
    assert_eq!(n.trim(), "3");

    // list, export
    let AgentResponse::Databases { dbs } = handle(AgentCommand::ListDatabases { site: site.clone() }, &agent).await else { panic!() };
    assert_eq!(dbs.len(), 1);
    assert_eq!(dbs[0].tables, 1);
    let AgentResponse::File { file, size } = handle(AgentCommand::ExportDatabase { site: site.clone(), db: db.clone() }, &agent).await else { panic!() };
    assert!(file.starts_with("export-") && size > 100);
    let dump = std::process::Command::new("gzip").args(["-dc"]).arg(paths.uploads.join(&file)).output().unwrap().stdout;
    assert!(String::from_utf8_lossy(&dump).contains("INSERT INTO `posts`"));

    // password change: the old one stops working
    ok(handle(AgentCommand::SetDbPassword { site: site.clone(), db: db.clone(), password: "Zyxwvutsrqponmlk9876".into() }, &agent).await);
    let id = upload(&paths, b"SELECT 1;");
    let r = handle(AgentCommand::ImportDatabase { site: site.clone(), db: db.clone(), password: PW.into(), upload: id }, &agent).await;
    assert!(matches!(r, AgentResponse::Error { .. }));

    // site backups carry the database; restore brings it back
    let b = sites::create_backup(host.as_ref(), &paths, &site, BackupReason::Manual).unwrap();
    databases::sql(host.as_ref(), &format!("DROP TABLE `{db}`.posts;")).unwrap();
    let msg = sites::restore_backup(host.as_ref(), &paths, &site, &b.file).unwrap();
    assert!(msg.contains("1 database"), "{msg}");
    let n = databases::sql(host.as_ref(), &format!("SELECT COUNT(*) FROM `{db}`.posts;")).unwrap();
    assert_eq!(n.trim(), "3");

    // drop keeps a dump
    ok(handle(AgentCommand::DropDatabase { site: site.clone(), db: db.clone() }, &agent).await);
    assert!(std::fs::read_dir(paths.backups.join(&site)).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(&format!("db-{db}-"))));
    let AgentResponse::Databases { dbs } = handle(AgentCommand::ListDatabases { site: site.clone() }, &agent).await else { panic!() };
    assert!(dbs.is_empty());

    // removing the site drops its databases
    ok(handle(AgentCommand::CreateDatabase { site: site.clone(), db: format!("{site}_two"), password: PW.into() }, &agent).await);
    ok(handle(AgentCommand::RemoveSite { name: site.clone() }, &agent).await);
    assert!(databases::site_databases(host.as_ref(), &site).unwrap().is_empty());
}

#[test]
fn wordpress_install_runs_wp_cli_as_site_user() {
    let d = tempfile::tempdir().unwrap();
    let paths = temp_paths(d.path(), true);
    let host = FakeHost::with_paths(true, &paths);
    sites::apply_site(&host, &paths, &spec("press", SiteKind::Wordpress)).unwrap();
    std::fs::create_dir_all(&paths.runtimes).unwrap();
    std::fs::write(paths.runtimes.join("wp-cli.phar"), "").unwrap();

    let msg = nanopanel_root_agent::wordpress::install(
        &host, &paths, "press", "press_wp", PW, "https://press.example.com", "My \"Blog\"", "admin", "me@example.com", "a long admin password",
    )
    .unwrap();
    assert!(msg.contains("WordPress is installed"), "{msg}");
    let docroot = paths.home_root.join("np_press/public");
    let cfg = std::fs::read_to_string(docroot.join("wp-config.php")).unwrap();
    assert!(cfg.contains("'DB_NAME', 'press_wp'"));
    assert!(!docroot.join("index.html").exists(), "placeholder removed");
    let calls = host.calls.lock().unwrap().clone();
    let wp: Vec<&String> = calls.iter().filter(|c| c.starts_with("run_as") && c.contains("wp-cli.phar")).collect();
    assert!(wp[0].contains("core download"));
    assert!(wp[1].contains("core install") && wp[1].contains("--title=My \"Blog\"") && wp[1].contains("--prompt=admin_password"));
    assert!(!calls.iter().any(|c| c.contains("a long admin password")), "password never on a command line");
    assert_eq!(host.stdins.lock().unwrap()[0], "a long admin password\n");

    // a second install is refused; tools work
    assert!(nanopanel_root_agent::wordpress::install(&host, &paths, "press", "press_wp", PW, "https://x.com", "t", "admin", "me@example.com", "a long admin password").is_err());
    let out = nanopanel_root_agent::wordpress::cli(&host, &paths, "press", &WpAction::SearchReplace { from: "http://a".into(), to: "https://a".into(), dry_run: true }).unwrap();
    assert_eq!(out, "Done.");
    let last = host.calls.lock().unwrap().last().unwrap().clone();
    assert!(last.contains("search-replace http://a https://a") && last.contains("--dry-run"), "{last}");
    // not for other kinds
    sites::apply_site(&host, &paths, &spec("plain", SiteKind::Static)).unwrap();
    assert!(nanopanel_root_agent::wordpress::cli(&host, &paths, "plain", &WpAction::Info).is_err());
}
