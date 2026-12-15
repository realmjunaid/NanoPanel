//! MariaDB settings against a real test server (skipped when none is running).
//! Restart and rollback also need NANOPANEL_TEST_MARIADB_CTL: a script that
//! loads our cnf into that server and restarts it.

use std::sync::{Arc, Mutex, MutexGuard};

use nanopanel_core::mariadb::{parse_cnf, FlushLog, MariadbInfo, MariadbSettings};
use nanopanel_core::protocol::{AgentCommand, AgentResponse};
use nanopanel_root_agent::sites::Paths;
use nanopanel_root_agent::testing::{temp_paths, FakeHost};
use nanopanel_root_agent::{databases, handle, mariadb, Agent, Systemd};

const PW: &str = "Abcdefghijklmnop1234";
const OLD: &str = "# Managed by NanoPanel\n[mysqld]\nbind-address = 127.0.0.1\nskip-name-resolve\ninnodb_buffer_pool_size = 128M\nmax_connections = 100\nperformance_schema = OFF\ncharacter-set-server = utf8mb4\ncollation-server = utf8mb4_unicode_ci\n";

// one server, global settings: one test at a time
static ONE: Mutex<()> = Mutex::new(());

struct T {
    _dir: tempfile::TempDir,
    _one: MutexGuard<'static, ()>,
    paths: Paths,
    host: Arc<FakeHost>,
    agent: Arc<Agent>,
}

fn setup() -> Option<T> {
    let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let paths = temp_paths(dir.path(), false);
    let host = Arc::new(FakeHost::with_paths(false, &paths));
    if !databases::server_status(host.as_ref()).running {
        eprintln!("skipped: no MariaDB running");
        return None;
    }
    std::fs::create_dir_all(&paths.mariadb_conf).unwrap();
    std::fs::write(paths.mariadb_conf.join("90-nanopanel.cnf"), OLD).unwrap();
    // the server may still have the values of an earlier run
    databases::sql(host.as_ref(), &MariadbSettings::recommended(1000).live_sql()).unwrap();
    if databases::sql(host.as_ref(), "SELECT @@performance_schema;").unwrap().trim() != "0" && host.mariadb_ctl.lock().unwrap().is_some() {
        mariadb::restart(host.as_ref(), &paths).unwrap();
    }
    std::fs::create_dir_all(paths.meminfo.parent().unwrap()).unwrap();
    std::fs::write(&paths.meminfo, "MemTotal: 4000000 kB\n").unwrap();
    let agent = Agent::new(Arc::new(Systemd), host.clone(), paths.clone());
    Some(T { _dir: dir, _one: one, paths, host, agent })
}

impl T {
    fn cnf(&self) -> String {
        std::fs::read_to_string(self.paths.mariadb_conf.join("90-nanopanel.cnf")).unwrap()
    }
    fn bak(&self) -> bool {
        self.paths.mariadb_conf.join("90-nanopanel.cnf.bak").exists()
    }
    async fn call(&self, c: AgentCommand) -> AgentResponse {
        handle(c, &self.agent).await
    }
    async fn info(&self) -> MariadbInfo {
        match self.call(AgentCommand::MariadbInfo).await {
            AgentResponse::Mariadb { info } => *info,
            r => panic!("{r:?}"),
        }
    }
    fn var(&self, v: &str) -> String {
        databases::sql(self.host.as_ref(), &format!("SELECT @@global.{v};")).unwrap().trim().to_string()
    }
}

fn want() -> MariadbSettings {
    MariadbSettings {
        max_connections: 220,
        buffer_pool_mb: 256,
        max_allowed_packet_mb: 32,
        wait_timeout: 600,
        slow_query_log: true,
        long_query_ms: 500,
        tmp_table_mb: 48,
        flush_log: FlushLog::Faster,
        performance_schema: false,
    }
}

fn msg(r: AgentResponse) -> String {
    match r {
        AgentResponse::Done { message } => message,
        r => panic!("{r:?}"),
    }
}
fn err(r: AgentResponse) -> String {
    match r {
        AgentResponse::Error { message } => message,
        r => panic!("{r:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_apply_live_and_are_saved() {
    let Some(t) = setup() else { return };
    let i = t.info().await;
    assert!(i.running && !i.complete && i.restart_needed.is_empty());
    assert_eq!((i.settings.max_connections, i.settings.buffer_pool_mb), (100, 128));
    let live = i.live.unwrap();
    assert!(live.connections >= 1 && live.max_connections > 0 && live.pool_read_requests > 0);

    let up = live.uptime_secs;
    let m = msg(t.call(AgentCommand::SetMariadb { settings: want() }).await);
    assert!(m.contains("without a restart"), "{m}");
    for (k, v) in [
        ("max_connections", "220"),
        ("innodb_buffer_pool_size", "268435456"),
        ("max_allowed_packet", "33554432"),
        ("wait_timeout", "600"),
        ("slow_query_log", "1"),
        ("long_query_time", "0.500000"),
        ("tmp_table_size", "50331648"),
        ("max_heap_table_size", "50331648"),
        ("innodb_flush_log_at_trx_commit", "2"),
    ] {
        assert_eq!(t.var(k), v, "{k}");
    }
    let i = t.info().await;
    assert!(i.complete && i.restart_needed.is_empty(), "{:?}", i.restart_needed);
    assert_eq!(i.settings, want());
    assert!(i.live.unwrap().uptime_secs >= up, "not restarted");
    assert!(t.cnf().contains("bind-address = 127.0.0.1") && t.bak());
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_values_change_nothing() {
    let Some(t) = setup() else { return };
    let before = t.var("max_connections");
    for s in [
        MariadbSettings { max_connections: 501, ..want() },
        MariadbSettings { max_connections: 0, ..want() },
        MariadbSettings { buffer_pool_mb: 4096, ..want() },
        MariadbSettings { wait_timeout: 10, ..want() },
    ] {
        assert!(err(t.call(AgentCommand::SetMariadb { settings: s }).await).contains("must be between"));
    }
    assert!(err(t.call(AgentCommand::SetMariadbLimit { limit: 51, dbs: vec![] }).await).contains("must be between"));
    for bad in ["x_y'@'%", "root", "a_b`; DROP", "x_\ny", ""] {
        assert!(err(t.call(AgentCommand::SetMariadbLimit { limit: 5, dbs: vec![bad.into()] }).await).contains("bad database name"), "{bad}");
    }
    assert_eq!(t.cnf(), OLD);
    assert_eq!(t.var("max_connections"), before);
    assert!(!t.bak());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_live_apply_puts_everything_back() {
    let Some(t) = setup() else { return };
    let (a, b) = (t.var("max_connections"), t.var("max_allowed_packet"));
    // some values are already live when this statement fails
    let s = MariadbSettings { max_connections: 333, max_allowed_packet_mb: 99, ..want() };
    *t.host.mariadb_fail_on.lock().unwrap() = Some("SET GLOBAL tmp_table_size = 50331648".into());
    let e = err(t.call(AgentCommand::SetMariadb { settings: s }).await);
    *t.host.mariadb_fail_on.lock().unwrap() = None;
    assert!(e.contains("Nothing was changed"), "{e}");
    assert_eq!(t.cnf(), OLD);
    assert!(!t.bak());
    assert_eq!((t.var("max_connections"), t.var("max_allowed_packet")), (a, b));
}

#[tokio::test(flavor = "multi_thread")]
async fn database_users_get_the_limit() {
    let Some(t) = setup() else { return };
    let (h, p) = (t.host.as_ref(), &t.paths);
    let db = format!("sa_lim{}", std::process::id());
    let limits = || databases::sql(h, &format!("SELECT GROUP_CONCAT(max_user_connections) FROM mysql.user WHERE User = '{db}';")).unwrap().trim().to_string();
    databases::create(h, p, "sa", &db, PW).unwrap();
    assert_eq!(limits(), "10,10");
    // a user from before limits existed
    databases::sql(h, &format!("ALTER USER '{db}'@'localhost' WITH MAX_USER_CONNECTIONS 0;")).unwrap();
    let row = |i: &MariadbInfo| i.live.as_ref().unwrap().databases.iter().find(|d| d.name == db).cloned().unwrap();
    assert_eq!(row(&t.info().await).limit, Some(0));

    let m = msg(t.call(AgentCommand::SetMariadbLimit { limit: 4, dbs: vec![db.clone(), "sa_not_there".into()] }).await);
    assert!(m.contains("4 connections"), "{m}");
    assert_eq!(limits(), "4,4");
    let i = t.info().await;
    assert_eq!((i.db_limit, row(&i).limit), (4, Some(4)));
    // the other settings of an older file stay as they were
    assert!(!i.complete && !t.cnf().contains("wait_timeout"));
    databases::set_password(h, p, "sa", &db, "Zbcdefghijklmnop1234").unwrap();
    assert_eq!(limits(), "4,4", "a new password keeps the limit");
    databases::drop(h, p, "sa", &db).unwrap();
    let db2 = format!("{db}b");
    databases::create(h, p, "sa", &db2, PW).unwrap();
    assert_eq!(databases::sql(h, &format!("SELECT MAX(max_user_connections) FROM mysql.user WHERE User = '{db2}';")).unwrap().trim(), "4");
    databases::drop(h, p, "sa", &db2).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_uses_the_file_and_rolls_back() {
    let Some(t) = setup() else { return };
    if t.host.mariadb_ctl.lock().unwrap().is_none() {
        eprintln!("skipped: no NANOPANEL_TEST_MARIADB_CTL");
        return;
    }
    let s = MariadbSettings { performance_schema: true, ..want() };
    let m = msg(t.call(AgentCommand::SetMariadb { settings: s.clone() }).await);
    assert!(m.contains("need a MariaDB restart: performance_schema"), "{m}");
    assert_eq!(t.info().await.restart_needed, ["performance_schema"]);
    assert_eq!(msg(t.call(AgentCommand::RestartMariadb).await), "MariaDB restarted.");
    let i = t.info().await;
    assert!(i.restart_needed.is_empty() && !t.bak(), "{:?}", i.restart_needed);
    assert_eq!((t.var("performance_schema"), t.var("max_connections"), t.var("long_query_time")), ("1".into(), "220".into(), "0.500000".into()));
    assert_eq!(t.var("innodb_buffer_pool_size"), "268435456");

    // a file MariaDB refuses: back to the one it last started with
    let good = t.cnf();
    msg(t.call(AgentCommand::SetMariadb { settings: MariadbSettings { max_connections: 300, ..s } }).await);
    std::fs::write(t.paths.mariadb_conf.join("90-nanopanel.cnf"), "[mysqld]\nno_such_option = 1\n").unwrap();
    let e = err(t.call(AgentCommand::RestartMariadb).await);
    assert!(e.contains("the old ones are back and it is running again"), "{e}");
    assert_eq!(t.cnf(), good);
    assert_eq!(t.var("max_connections"), "220");
    assert!(!t.bak());
}

#[test]
fn slow_log_is_a_tail_and_follows_no_symlink() {
    let d = tempfile::tempdir().unwrap();
    let paths = temp_paths(d.path(), false);
    assert_eq!(mariadb::slow_log(&paths).unwrap(), "");
    std::fs::create_dir_all(paths.mariadb_slow_log.parent().unwrap()).unwrap();
    let text: String = (0..20_000).map(|i| format!("# Query_time: {i} some text to make it long\n")).collect();
    std::fs::write(&paths.mariadb_slow_log, text).unwrap();
    let out = mariadb::slow_log(&paths).unwrap();
    assert_eq!(out.lines().count(), 50);
    assert!(out.starts_with("# Query_time: 19950 ") && out.lines().last().unwrap().starts_with("# Query_time: 19999 "));
    std::fs::remove_file(&paths.mariadb_slow_log).unwrap();
    std::os::unix::fs::symlink("/etc/passwd", &paths.mariadb_slow_log).unwrap();
    assert!(mariadb::slow_log(&paths).is_err());
}

#[test]
fn a_fresh_install_writes_every_setting() {
    let d = tempfile::tempdir().unwrap();
    let paths = temp_paths(d.path(), false);
    mariadb::write_for_install(&paths).unwrap();
    let text = std::fs::read_to_string(paths.mariadb_conf.join("90-nanopanel.cnf")).unwrap();
    assert!(parse_cnf(&text, &MariadbSettings::recommended(1000)).complete);
    // scripts/install.sh writes the same keys
    let sh = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/install.sh")).unwrap();
    let block = sh.split("90-nanopanel.cnf <<CNF\n").nth(1).unwrap().split("\nCNF").next().unwrap();
    let keys = |t: &str| t.lines().map(|l| l.split('=').next().unwrap().trim().to_string()).collect::<Vec<_>>();
    assert_eq!(keys(block), keys(&text));
}
