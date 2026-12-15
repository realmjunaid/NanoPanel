//! PostgreSQL settings against a real test server. Skipped without
//! NANOPANEL_TEST_PG: a script that runs `psql`/`pg_dump` in that server
//! (`<script> psql <args>`) and loads our conf into it
//! (`<script> restart|reload <conf>`).

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use nanopanel_core::pgsettings::{parse_conf, PgInfo, PgSettings};
use nanopanel_core::protocol::{AgentCommand, AgentResponse};
use nanopanel_root_agent::sites::Paths;
use nanopanel_root_agent::testing::{temp_paths, FakeHost};
use nanopanel_root_agent::{handle, pgsettings, postgres, Agent, Systemd};

const PW: &str = "Abcdefghijklmnop1234";
const OLD: &str = "# Managed by NanoPanel\nlisten_addresses = '127.0.0.1'\nshared_buffers = 128MB\nmax_connections = 50\nwork_mem = 4MB\nlog_min_messages = warning\n";

// one server: one test at a time
static ONE: Mutex<()> = Mutex::new(());

struct T {
    _dir: tempfile::TempDir,
    _one: MutexGuard<'static, ()>,
    paths: Paths,
    host: Arc<FakeHost>,
    agent: Arc<Agent>,
}

fn cluster(paths: &Paths) -> PathBuf {
    let c = paths.pg_conf.join("16/main");
    std::fs::create_dir_all(c.join("conf.d")).unwrap();
    std::fs::write(c.join("postgresql.conf"), "").unwrap();
    c.join("conf.d/90-nanopanel.conf")
}

fn setup() -> Option<T> {
    let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let paths = temp_paths(dir.path(), false);
    let host = Arc::new(FakeHost::with_paths(false, &paths));
    if host.pg_script.lock().unwrap().is_none() {
        eprintln!("skipped: no NANOPANEL_TEST_PG");
        return None;
    }
    std::fs::write(cluster(&paths), OLD).unwrap();
    std::fs::create_dir_all(paths.meminfo.parent().unwrap()).unwrap();
    std::fs::write(&paths.meminfo, "MemTotal: 4000000 kB\n").unwrap();
    // the server may still have the values of an earlier run
    pgsettings::restart(host.as_ref(), &paths).unwrap();
    let agent = Agent::new(Arc::new(Systemd), host.clone(), paths.clone());
    Some(T { _dir: dir, _one: one, paths, host, agent })
}

impl T {
    fn file(&self) -> PathBuf {
        self.paths.pg_conf.join("16/main/conf.d/90-nanopanel.conf")
    }
    fn conf(&self) -> String {
        std::fs::read_to_string(self.file()).unwrap()
    }
    fn bak(&self) -> bool {
        self.file().with_file_name("90-nanopanel.conf.bak").exists()
    }
    async fn call(&self, c: AgentCommand) -> AgentResponse {
        handle(c, &self.agent).await
    }
    async fn info(&self) -> PgInfo {
        match self.call(AgentCommand::PgInfo).await {
            AgentResponse::Postgres { info } => *info,
            r => panic!("{r:?}"),
        }
    }
    fn q(&self, q: &str) -> String {
        postgres::sql(self.host.as_ref(), q).unwrap().trim().to_string()
    }
    fn fresh_db(&self, name: &str) {
        self.q(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE);\nDROP ROLE IF EXISTS {name};"));
        postgres::create(self.host.as_ref(), &self.paths, name, PW).unwrap();
    }
}

fn want() -> PgSettings {
    PgSettings {
        max_connections: 80,
        shared_buffers_mb: 256,
        effective_cache_mb: 1000,
        work_mem_mb: 8,
        maintenance_mem_mb: 96,
        statement_timeout_s: 45,
        idle_tx_timeout_s: 90,
        slow_query_log: true,
        slow_query_ms: 500,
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
async fn settings_reload_live_and_restart_the_rest() {
    let Some(t) = setup() else { return };
    let i = t.info().await;
    assert!(i.running && !i.complete && i.restart_needed.is_empty());
    assert_eq!((i.settings.max_connections, i.settings.shared_buffers_mb), (50, 128));
    let l = i.live.unwrap();
    assert!(l.connections >= 1 && l.max_connections == 50 && l.autovacuum && l.data_dir.starts_with('/'));

    let m = msg(t.call(AgentCommand::SetPg { settings: want() }).await);
    assert!(m.contains("need a PostgreSQL restart: max_connections, shared_buffers."), "{m}");
    for (k, v) in [
        ("effective_cache_size", "1000MB"),
        ("work_mem", "8MB"),
        ("maintenance_work_mem", "96MB"),
        ("statement_timeout", "45s"),
        ("idle_in_transaction_session_timeout", "90s"),
        ("log_min_duration_statement", "500ms"),
        ("max_connections", "50"),
    ] {
        assert_eq!(t.q(&format!("SHOW {k};")), v, "{k}");
    }
    assert_eq!(t.info().await.restart_needed, ["max_connections", "shared_buffers"]);
    assert!(t.bak());

    assert_eq!(msg(t.call(AgentCommand::RestartPg).await), "PostgreSQL restarted.");
    let i = t.info().await;
    assert!(i.restart_needed.is_empty() && i.complete && !t.bak(), "{i:?} {}", t.bak());
    assert_eq!(i.settings, want());
    assert_eq!((t.q("SHOW max_connections;"), t.q("SHOW shared_buffers;")), ("80".into(), "256MB".into()));

    // off: no timeout, no slow log
    let off = PgSettings { statement_timeout_s: 0, slow_query_log: false, ..want() };
    let m = msg(t.call(AgentCommand::SetPg { settings: off.clone() }).await);
    assert!(m.contains("using the new settings now"), "{m}");
    assert_eq!((t.q("SHOW statement_timeout;"), t.q("SHOW log_min_duration_statement;")), ("0".into(), "-1".into()));
    assert_eq!(t.info().await.settings, off);
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_values_and_names_change_nothing() {
    let Some(t) = setup() else { return };
    for s in [
        PgSettings { max_connections: 201, ..want() },
        PgSettings { shared_buffers_mb: 0, ..want() },
        PgSettings { work_mem_mb: 65, ..want() },
        PgSettings { statement_timeout_s: 1, ..want() },
        PgSettings { slow_query_ms: 1, ..want() },
    ] {
        assert!(err(t.call(AgentCommand::SetPg { settings: s }).await).contains("must be between"));
    }
    assert!(err(t.call(AgentCommand::SetPgLimit { limit: 1, dbs: vec![] }).await).contains("must be between"));
    for bad in ["postgres", "sa_x\"; DROP ROLE postgres; --", "sa_", "shop_main", "sa_x' OR '1'='1", ""] {
        err(t.call(AgentCommand::SetPgLimit { limit: 5, dbs: vec![bad.into()] }).await);
        err(t.call(AgentCommand::PgKill { db: bad.into(), pid: 1 }).await);
    }
    assert_eq!(t.q("SELECT rolconnlimit FROM pg_roles WHERE rolname = 'postgres';"), "-1");
    assert_eq!(t.conf(), OLD);
    assert!(!t.bak());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_restart_and_a_refused_file_roll_back() {
    let Some(t) = setup() else { return };
    // PostgreSQL refuses the file: the old one is back and still in use
    *t.host.pg_fail_on.lock().unwrap() = Some("SELECT pg_reload_conf()".into());
    let e = err(t.call(AgentCommand::SetPg { settings: want() }).await);
    *t.host.pg_fail_on.lock().unwrap() = None;
    assert!(e.contains("Nothing was changed"), "{e}");
    assert_eq!(t.conf(), OLD);
    assert!(!t.bak());

    msg(t.call(AgentCommand::SetPg { settings: want() }).await);
    std::fs::write(t.file(), "no_such_option = 1\n").unwrap();
    let e = err(t.call(AgentCommand::RestartPg).await);
    assert!(e.contains("the old ones are back and it is running again"), "{e}");
    assert_eq!(t.conf(), OLD);
    assert!(!t.bak());
    assert_eq!(t.q("SHOW max_connections;"), "50");
}

#[tokio::test(flavor = "multi_thread")]
async fn roles_get_the_limit_and_imports_ignore_the_timeout() {
    let Some(t) = setup() else { return };
    let db = "sa_limit";
    let limit = |n: &str| t.q(&format!("SELECT rolconnlimit FROM pg_roles WHERE rolname = '{n}';"));
    t.fresh_db(db);
    assert_eq!(limit(db), "10");
    t.q(&format!("ALTER ROLE {db} CONNECTION LIMIT -1;"));
    let row = |i: &PgInfo| i.live.as_ref().unwrap().databases.iter().find(|d| d.name == db).cloned().unwrap();
    assert_eq!(row(&t.info().await).limit, Some(0));
    let m = msg(t.call(AgentCommand::SetPgLimit { limit: 4, dbs: vec![db.into(), "sa_not_there".into()] }).await);
    assert!(m.contains("4 connections") && m.contains("on 1 existing"), "{m}");
    assert_eq!(limit(db), "4");
    let i = t.info().await;
    assert_eq!((i.db_limit, row(&i).limit), (4, Some(4)));
    assert!(!i.complete && !t.conf().contains("statement_timeout"), "an older file keeps its other settings");
    t.fresh_db("sa_limitb");
    assert_eq!(limit("sa_limitb"), "4");

    // an import takes longer than the statement timeout
    msg(t.call(AgentCommand::SetPg { settings: PgSettings { statement_timeout_s: 5, ..want() } }).await);
    let id = "a".repeat(64);
    std::fs::write(t.paths.uploads.join(format!("{id}.import")), "SELECT pg_sleep(6);\nCREATE TABLE posts (id int);\n").unwrap();
    let m = msg(t.call(AgentCommand::PgImport { db: db.into(), password: PW.into(), upload: id }).await);
    assert!(m.contains("Imported"), "{m}");
    for d in [db, "sa_limitb"] {
        msg(t.call(AgentCommand::PgDrop { db: d.into() }).await);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_query_of_the_named_database_is_stopped() {
    let Some(t) = setup() else { return };
    let db = "sa_kill";
    t.fresh_db(db);
    let host = t.host.clone();
    let long = std::thread::spawn(move || postgres::sql_in(host.as_ref(), db, &format!("SET SESSION AUTHORIZATION {db};\nSELECT pg_sleep(40) /* a|b */;")));
    let mut q = None;
    for _ in 0..40 {
        std::thread::sleep(std::time::Duration::from_millis(250));
        q = t.info().await.live.unwrap().longest.filter(|q| q.query.contains("pg_sleep"));
        if q.is_some() {
            break;
        }
    }
    let q = q.expect("the long query is listed");
    assert_eq!((q.database.as_str(), q.query.contains("a|b")), (db, true));
    // another database's name does not reach it
    t.fresh_db("sa_killb");
    assert!(err(t.call(AgentCommand::PgKill { db: "sa_killb".into(), pid: q.pid }).await).contains("already finished"));
    // logged in as postgres: usename is not the database's role, so it stays
    assert!(err(t.call(AgentCommand::PgKill { db: db.into(), pid: q.pid }).await).contains("already finished"));
    t.q(&format!("SELECT pg_terminate_backend({});", q.pid));
    assert!(long.join().unwrap().is_err());

    // the shop's own connection is stopped
    let script = t.host.pg_script.lock().unwrap().clone().unwrap();
    let mut own = std::process::Command::new(script).args(["psql", "-X", "-U", db, "-d", db, "-c", "SELECT pg_sleep(40)"]).stderr(std::process::Stdio::null()).stdout(std::process::Stdio::null()).spawn().unwrap();
    let mut pid = String::new();
    for _ in 0..40 {
        std::thread::sleep(std::time::Duration::from_millis(250));
        pid = t.q(&format!("SELECT pid FROM pg_stat_activity WHERE usename = '{db}' AND state = 'active';"));
        if !pid.is_empty() {
            break;
        }
    }
    let m = msg(t.call(AgentCommand::PgKill { db: db.into(), pid: pid.parse().unwrap() }).await);
    assert!(m.contains("was stopped"), "{m}");
    assert!(!own.wait().unwrap().success());
    for d in [db, "sa_killb"] {
        msg(t.call(AgentCommand::PgDrop { db: d.into() }).await);
    }
}

#[test]
fn slow_log_keeps_only_slow_queries() {
    let d = tempfile::tempdir().unwrap();
    let paths = temp_paths(d.path(), false);
    cluster(&paths);
    assert_eq!(pgsettings::slow_log(&paths).unwrap(), "");
    std::fs::create_dir_all(&paths.pg_logs).unwrap();
    let log = paths.pg_logs.join("postgresql-16-main.log");
    let text = "2026-12-15 10:00:00.000 UTC [1] LOG:  checkpoint starting: time\n\
                2026-12-15 10:00:01.000 UTC [2] sa_x@sa_x LOG:  duration: 1500.1 ms  statement: SELECT *\n\tFROM orders\n\
                2026-12-15 10:00:02.000 UTC [2] sa_x@sa_x ERROR:  syntax error\n\tmore of the error\n";
    std::fs::write(&log, text).unwrap();
    let out = pgsettings::slow_log(&paths).unwrap();
    assert!(out.contains("duration: 1500.1 ms") && out.ends_with("\tFROM orders") && out.lines().count() == 2, "{out}");
    std::fs::remove_file(&log).unwrap();
    std::os::unix::fs::symlink("/etc/passwd", &log).unwrap();
    assert!(pgsettings::slow_log(&paths).is_err());
}

#[test]
fn a_fresh_install_writes_every_setting() {
    let d = tempfile::tempdir().unwrap();
    let paths = temp_paths(d.path(), false);
    cluster(&paths);
    let c = parse_conf(&pgsettings::install_conf(&paths), &PgSettings::recommended(1000));
    assert!(c.complete && c.db_limit == 10);
}
