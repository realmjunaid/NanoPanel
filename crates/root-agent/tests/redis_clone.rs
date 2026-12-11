//! Phase 12: Redis per-site users (against a real redis-server when one is
//! installed), clone and push of a site with a real MariaDB (when running).

use std::process::Command;
use std::sync::Arc;

use nanopanel_core::clone::{CloneMode, DbCopy};
use nanopanel_core::protocol::{AgentCommand, AgentResponse};
use nanopanel_core::site::{PhpVersion, SiteKind, SiteSpec};
use nanopanel_root_agent::redis::sha256_hex;
use nanopanel_root_agent::sites::{self, Paths};
use nanopanel_root_agent::testing::{temp_paths, FakeHost};
use nanopanel_root_agent::{databases, handle, Agent, Systemd};

fn spec(name: &str, kind: SiteKind) -> SiteSpec {
    SiteSpec {
        name: name.into(),
        kind,
        domains: vec![format!("{name}.example.com")],
        www_redirect: false,
        php: kind.is_php().then_some(PhpVersion::Php83),
        upload_mb: 64,
        max_exec_secs: 60,
        php_memory_mb: 256,
        ssl: false,
        app: None,
        limits: None,
        container: None,
    }
}

fn setup(ols: bool) -> (tempfile::TempDir, Arc<Agent>, Arc<FakeHost>, Paths) {
    let d = tempfile::tempdir().unwrap();
    let paths = temp_paths(d.path(), ols);
    let h = Arc::new(FakeHost::with_paths(ols, &paths));
    (d, Agent::new(Arc::new(Systemd), h.clone(), paths.clone()), h, paths)
}

fn msg(r: AgentResponse) -> Result<String, String> {
    match r {
        AgentResponse::Done { message } => Ok(message),
        AgentResponse::Error { message } => Err(message),
        other => panic!("{other:?}"),
    }
}

fn redis_as(user: &str, pw: &str, args: &[&str]) -> String {
    let o = Command::new("redis-cli").args(["-p", "6379", "--user", user, "--no-auth-warning"]).args(args).env("REDISCLI_AUTH", pw).output().unwrap();
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)).trim().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn redis_users_only_see_their_own_keys() {
    if Command::new("redis-server").arg("--version").output().is_err() {
        eprintln!("skipped: redis-server not installed");
        return;
    }
    let (d, a, h, paths) = setup(false);
    for n in ["blog", "shop"] {
        sites::apply_site(h.as_ref(), &paths, &spec(n, SiteKind::Static)).unwrap();
    }
    // before setup: refused
    assert!(msg(handle(AgentCommand::SetRedisSite { site: "blog".into(), password_hash: Some(sha256_hex("x")) }, &a).await).unwrap_err().contains("Set up Redis"));

    let rdir = paths.etc.join("redis");
    std::fs::create_dir_all(&rdir).unwrap();
    let data = d.path().join("redis-data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(rdir.join("redis.conf"), format!("daemonize no\nsave \"\"\ndir {}\n", data.display())).unwrap();
    msg(handle(AgentCommand::SetupRedis { max_mb: 64 }, &a).await).unwrap();
    assert!(std::fs::read_to_string(rdir.join("redis.conf")).unwrap().contains(&format!("include {}", rdir.join("nanopanel.conf").display())));
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(rdir.join("nanopanel-admin.pass")).unwrap().permissions().mode() & 0o777, 0o600);

    struct Kill(std::process::Child);
    impl Drop for Kill {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let _server = Kill(Command::new("redis-server").arg(rdir.join("redis.conf")).stdout(std::process::Stdio::null()).spawn().unwrap());
    let up = (0..50).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        redis_as("default", "", &["PING"]).contains("NOAUTH") || redis_as("default", "", &["PING"]).contains("WRONGPASS") || redis_as("default", "", &["PING"]).contains("PONG")
    });
    {
        assert!(up, "redis did not start");
        let (pa, pb) = ("a".repeat(40), "b".repeat(40));
        msg(handle(AgentCommand::SetRedisSite { site: "blog".into(), password_hash: Some(sha256_hex(&pa)) }, &a).await).unwrap();
        msg(handle(AgentCommand::SetRedisSite { site: "shop".into(), password_hash: Some(sha256_hex(&pb)) }, &a).await).unwrap();
        // no site that does not exist; no bad hashes
        assert!(msg(handle(AgentCommand::SetRedisSite { site: "nope".into(), password_hash: Some(sha256_hex(&pa)) }, &a).await).is_err());
        assert!(msg(handle(AgentCommand::SetRedisSite { site: "blog".into(), password_hash: Some("x\nuser evil on nopass ~* +@all".into()) }, &a).await).is_err());

        assert_eq!(redis_as("np_blog", &pa, &["SET", "np_blog:k", "1"]), "OK");
        assert_eq!(redis_as("np_shop", &pb, &["SET", "np_shop:k", "2"]), "OK");
        assert!(redis_as("np_blog", &pa, &["GET", "np_shop:k"]).contains("NOPERM"));
        assert!(redis_as("np_blog", &pa, &["SET", "other", "1"]).contains("NOPERM"));
        assert!(redis_as("np_blog", &pa, &["FLUSHALL"]).contains("NOPERM"));
        assert!(redis_as("np_blog", &pa, &["CONFIG", "GET", "*"]).contains("NOPERM"));
        assert!(redis_as("np_blog", &pb, &["PING"]).contains("WRONGPASS"));
        // the default user is off
        assert!(!redis_as("default", "", &["GET", "np_blog:k"]).contains('1'));

        let AgentResponse::Redis { info } = handle(AgentCommand::RedisStatus, &a).await else { panic!() };
        assert!(info.running && info.configured && info.max_mb == Some(64), "{info:?}");
        assert_eq!(info.sites, vec!["blog".to_string(), "shop".to_string()]);

        // removing a site's access deletes its keys, not the others'
        msg(handle(AgentCommand::SetRedisSite { site: "blog".into(), password_hash: None }, &a).await).unwrap();
        assert!(redis_as("np_blog", &pa, &["PING"]).contains("WRONGPASS"));
        assert_eq!(redis_as("np_shop", &pb, &["GET", "np_shop:k"]), "2");
        let admin = std::fs::read_to_string(rdir.join("nanopanel-admin.pass")).unwrap();
        assert_eq!(redis_as("np_admin", admin.trim(), &["EXISTS", "np_blog:k"]), "0");
    }
}

fn mariadb_up() -> bool {
    Command::new("mariadb").args(["--protocol=socket", "-uroot", "-e", "SELECT 1"]).output().map(|o| o.status.success()).unwrap_or(false)
}

fn query(db: &str, q: &str) -> String {
    let o = Command::new("mariadb").args(["--protocol=socket", "-uroot", "-N", "-B", db, "-e", q]).output().unwrap();
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn clone_then_push_back() {
    if !mariadb_up() {
        eprintln!("skipped: no MariaDB running");
        return;
    }
    let (_d, a, h, paths) = setup(true);
    let n = std::process::id() % 100_000;
    let (live, stg) = (format!("lv{n}"), format!("lv{n}stg"));
    let (ldb, sdb) = (format!("{live}_main"), format!("{stg}_main"));
    databases::drop_all(h.as_ref(), &live);
    databases::drop_all(h.as_ref(), &stg);
    sites::apply_site(h.as_ref(), &paths, &spec(&live, SiteKind::Laravel)).unwrap();
    let pw = "Abcdefghijklmnop1234";
    msg(handle(AgentCommand::CreateDatabase { site: live.clone(), db: ldb.clone(), password: pw.into() }, &a).await).unwrap();
    databases::sql(h.as_ref(), &format!("CREATE TABLE `{ldb}`.posts (t TEXT); INSERT INTO `{ldb}`.posts VALUES ('live post');")).unwrap();
    let app = paths.home(&live).join("app");
    std::fs::create_dir_all(app.join("public")).unwrap();
    std::fs::write(app.join("routes.php"), "v1").unwrap();
    std::fs::write(app.join(".env"), format!("APP_URL=http://{live}.example.com\nDB_DATABASE={ldb}\nDB_USERNAME={ldb}\nDB_PASSWORD={pw}\nREDIS_USERNAME=np_{live}\nREDIS_PASSWORD=secret\n")).unwrap();
    // a link to a file outside stays a link and is not followed
    std::os::unix::fs::symlink("/etc/hostname", app.join("host-link")).unwrap();

    // clone: new project, own database and .env
    let mut to = spec(&stg, SiteKind::Laravel);
    to.domains = vec![format!("staging.{live}.example.com")];
    let spw = "Zyxwvutsrqponmlk9876";
    let copy = DbCopy { from: ldb.clone(), to: sdb.clone(), password: spw.into() };
    let m = msg(handle(AgentCommand::CloneSite { from: live.clone(), to: to.clone(), dbs: vec![copy.clone()], mode: CloneMode::New }, &a).await).unwrap();
    assert!(m.contains("is a copy of"), "{m}");
    let sapp = paths.home(&stg).join("app");
    assert_eq!(std::fs::read_to_string(sapp.join("routes.php")).unwrap(), "v1");
    assert!(std::fs::symlink_metadata(sapp.join("host-link")).unwrap().file_type().is_symlink());
    let env = std::fs::read_to_string(sapp.join(".env")).unwrap();
    assert!(env.contains(&format!("DB_DATABASE={sdb}")) && env.contains(&format!("DB_PASSWORD={spw}")), "{env}");
    assert!(env.contains(&format!("APP_URL=http://staging.{live}.example.com")));
    assert!(env.contains("REDIS_PASSWORD=\n") && !env.contains("secret"), "{env}");
    assert_eq!(query(&sdb, "SELECT t FROM posts"), "live post");
    // the copy's user can log in with its own password only
    let o = Command::new("mariadb").args(["-u", &sdb, &format!("-p{spw}"), "-N", "-B", "-e", &format!("SELECT COUNT(*) FROM `{ldb}`.posts")]).output().unwrap();
    assert!(!o.status.success(), "the copy must not reach the live database");

    // a second clone onto an existing name is refused
    assert!(msg(handle(AgentCommand::CloneSite { from: live.clone(), to: to.clone(), dbs: vec![], mode: CloneMode::New }, &a).await).unwrap_err().contains("already exists"));

    // work on staging, then push it to live
    std::fs::write(sapp.join("routes.php"), "v2").unwrap();
    databases::sql(h.as_ref(), &format!("UPDATE `{sdb}`.posts SET t = 'staged post';")).unwrap();
    let push = DbCopy { from: sdb.clone(), to: ldb.clone(), password: String::new() };
    let m = msg(handle(AgentCommand::CloneSite { from: stg.clone(), to: spec(&live, SiteKind::Laravel), dbs: vec![push], mode: CloneMode::Push }, &a).await).unwrap();
    assert!(m.contains("saved as a backup"), "{m}");
    assert_eq!(std::fs::read_to_string(app.join("routes.php")).unwrap(), "v2");
    // live keeps its own .env
    let env = std::fs::read_to_string(app.join(".env")).unwrap();
    assert!(env.contains(&format!("DB_DATABASE={ldb}")) && env.contains("REDIS_PASSWORD=secret"), "{env}");
    assert_eq!(query(&ldb, "SELECT t FROM posts"), "staged post");
    // the live user still has access after the database was replaced
    let o = Command::new("mariadb").args(["-u", &ldb, &format!("-p{pw}"), "-N", "-B", "-e", &format!("SELECT t FROM `{ldb}`.posts")]).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(sites::list_backups(&paths, &live).unwrap().iter().any(|b| b.file.contains("prechange")));

    // wrong database names are refused
    let bad = DbCopy { from: ldb.clone(), to: "mysql_user".into(), password: spw.into() };
    assert!(msg(handle(AgentCommand::CloneSite { from: live.clone(), to: spec("other", SiteKind::Laravel), dbs: vec![bad], mode: CloneMode::New }, &a).await).is_err());
    // apps are not copied
    databases::drop_all(h.as_ref(), &live);
    databases::drop_all(h.as_ref(), &stg);
}
