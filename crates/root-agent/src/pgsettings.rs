//! The PostgreSQL page: live numbers, settings in `90-nanopanel.conf`, the
//! connection limit of database roles, restart with rollback, slow query log,
//! stopping one query. Built like `mariadb.rs`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use nanopanel_core::mariadb::{read_db_limit, with_db_limit, DB_LIMIT};
use nanopanel_core::pgsettings::{self as cp, LongQuery, PgDbUsage, PgInfo, PgLive, PgSettings, SavedConf, RESTART_ONLY};
use nanopanel_core::system::ServiceAction;

use crate::dbconf;
use crate::host::Host;
use crate::postgres::{check, cluster_units, control, ident, lit, require_running, server_status, sql, sql_in};
use crate::sites::{self, Paths, R};

const SLOW_LOG_LINES: usize = 50;

/// `90-nanopanel.conf` of every cluster (normally one).
fn files(paths: &Paths) -> Vec<PathBuf> {
    cluster_units(&paths.pg_conf)
        .iter()
        .filter_map(|u| {
            let (ver, name) = u.strip_prefix("postgresql@")?.strip_suffix(".service")?.split_once('-')?;
            Some(paths.pg_conf.join(ver).join(name).join("conf.d/90-nanopanel.conf"))
        })
        .collect()
}

fn text(paths: &Paths) -> String {
    files(paths).last().and_then(|f| sites::snapshot(f)).unwrap_or_default()
}

fn saved(paths: &Paths) -> SavedConf {
    cp::parse_conf(&text(paths), &PgSettings::recommended(dbconf::ram_mb(paths)))
}

/// CONNECTION LIMIT for new database roles.
pub fn db_limit(paths: &Paths) -> u32 {
    read_db_limit(&text(paths))
}

/// The config for a fresh install; settings saved earlier are kept.
pub fn install_conf(paths: &Paths) -> String {
    let s = saved(paths);
    cp::render_conf(&s.settings, s.db_limit)
}

/// The live values with the names and the format of `PgSettings::pairs`.
fn live_pairs(host: &dyn Host) -> R<Vec<(String, String)>> {
    let out = sql(host, "SELECT name, setting, coalesce(unit, '') FROM pg_settings;")?;
    let all: HashMap<&str, (i64, &str)> = out
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('|').collect();
            Some((*f.first()?, (f.get(1)?.parse().ok()?, *f.get(2)?)))
        })
        .collect();
    PgSettings::recommended(0)
        .pairs()
        .iter()
        .map(|(k, _)| {
            let (v, unit) = all.get(k).copied().ok_or_else(|| format!("PostgreSQL did not answer with {k}"))?;
            let text = match (*k, unit) {
                ("log_min_duration_statement", _) if v < 0 => "-1".into(),
                ("log_min_duration_statement", _) => format!("{v}ms"),
                (_, "8kB") => format!("{}MB", v * 8 / 1024),
                (_, "kB") => format!("{}MB", v / 1024),
                (_, "ms") => format!("{}s", v / 1000),
                _ => v.to_string(),
            };
            Ok((k.to_string(), text))
        })
        .collect()
}

/// Names of saved values the running server does not use.
fn differs(s: &PgSettings, live: &[(String, String)]) -> Vec<String> {
    s.pairs().iter().zip(live).filter(|(a, b)| a.1 != b.1).map(|(a, _)| a.0.to_string()).collect()
}

fn live(host: &dyn Host) -> R<PgLive> {
    let values = live_pairs(host)?;
    // the query is the last column: it may contain the separator
    let out = sql(
        host,
        "SELECT 'server', extract(epoch FROM now() - pg_postmaster_start_time())::bigint, current_setting('max_connections'), current_setting('autovacuum'), current_setting('data_directory');\n\
         SELECT 'conn', count(*), count(*) FILTER (WHERE state LIKE 'idle in transaction%') FROM pg_stat_activity WHERE backend_type = 'client backend';\n\
         SELECT 'cache', coalesce(sum(blks_hit), 0), coalesce(sum(blks_read), 0) FROM pg_stat_database;\n\
         SELECT 'db', d.datname, pg_database_size(d.datname), (SELECT count(*) FROM pg_stat_activity a WHERE a.datname = d.datname), coalesce((SELECT r.rolconnlimit FROM pg_roles r WHERE r.rolname = d.datname)::text, '') \
         FROM pg_database d WHERE NOT d.datistemplate AND d.datname <> 'postgres' AND d.datallowconn ORDER BY 3 DESC, 2;\n\
         SELECT 'long', pid, datname, extract(epoch FROM now() - query_start)::bigint, left(regexp_replace(query, '\\s+', ' ', 'g'), 300) FROM pg_stat_activity \
         WHERE state = 'active' AND backend_type = 'client backend' AND pid <> pg_backend_pid() AND datname IS NOT NULL ORDER BY query_start LIMIT 1;\n",
    )?;
    let mut l = PgLive {
        uptime_secs: 0,
        connections: 0,
        max_connections: 0,
        idle_in_transaction: 0,
        cache_hits: 0,
        cache_reads: 0,
        autovacuum: true,
        data_dir: String::new(),
        longest: None,
        values,
        databases: vec![],
    };
    for line in out.lines() {
        let f: Vec<&str> = line.splitn(5, '|').collect();
        let s = |i: usize| f.get(i).copied().unwrap_or("");
        let n = |i: usize| s(i).parse::<u64>().unwrap_or(0);
        match s(0) {
            "server" => {
                l.uptime_secs = n(1);
                l.max_connections = n(2) as u32;
                l.autovacuum = s(3) == "on";
                l.data_dir = s(4).to_string();
            }
            "conn" => {
                l.connections = n(1) as u32;
                l.idle_in_transaction = n(2) as u32;
            }
            "cache" => {
                l.cache_hits = n(1);
                l.cache_reads = n(2);
            }
            "db" => l.databases.push(PgDbUsage {
                name: s(1).into(),
                size_bytes: n(2),
                connections: n(3) as u32,
                // -1 is no limit
                limit: s(4).parse::<i64>().ok().map(|v| v.max(0) as u32),
                dead_rows: 0,
                last_autovacuum: None,
                vacuum_overdue: 0,
            }),
            "long" => l.longest = Some(LongQuery { pid: n(1) as u32, database: s(2).into(), seconds: n(3), query: s(4).into() }),
            _ => {}
        }
    }
    for d in &mut l.databases {
        // table statistics are only visible from inside the database; overdue is
        // twice the point where autovacuum starts by default (50 rows + 20%)
        let Ok(o) = sql_in(
            host,
            &d.name,
            "SELECT coalesce(sum(n_dead_tup), 0), coalesce(extract(epoch FROM max(last_autovacuum))::bigint::text, ''), \
             count(*) FILTER (WHERE n_dead_tup > 1000 AND n_dead_tup > 2 * (50 + 0.2 * n_live_tup) AND coalesce(last_autovacuum, '-infinity') < now() - interval '1 day') \
             FROM pg_stat_user_tables;",
        ) else {
            continue;
        };
        let f: Vec<&str> = o.trim().split('|').collect();
        d.dead_rows = f.first().and_then(|v| v.parse().ok()).unwrap_or(0);
        d.last_autovacuum = f.get(1).and_then(|v| v.parse().ok());
        d.vacuum_overdue = f.get(2).and_then(|v| v.parse().ok()).unwrap_or(0);
    }
    Ok(l)
}

pub fn info(host: &dyn Host, paths: &Paths) -> PgInfo {
    let server = server_status(host, paths);
    let ram = dbconf::ram_mb(paths);
    let s = saved(paths);
    let live = if server.running { live(host).ok() } else { None };
    PgInfo {
        installed: server.installed,
        running: server.running,
        version: server.version,
        ram_mb: ram,
        config_file: files(paths).last().map(|f| f.display().to_string()).unwrap_or_default(),
        restart_needed: match &live {
            Some(l) if s.complete => differs(&s.settings, &l.values),
            _ => vec![],
        },
        settings: s.settings,
        complete: s.complete,
        recommended: PgSettings::recommended(ram),
        db_limit: s.db_limit,
        live,
        ranges: cp::RANGES,
        restore_tools: crate::postgres::restore_tools_major(),
    }
}

/// What PostgreSQL finds wrong in our file, before it is asked to load it.
/// Settings that need a restart are listed there too; those are fine.
fn file_errors(host: &dyn Host) -> R<()> {
    let skip: Vec<String> = RESTART_ONLY.iter().chain(&["listen_addresses"]).map(|k| lit(k)).collect();
    let out = sql(
        host,
        &format!("SELECT coalesce(name, 'line ' || sourceline), error FROM pg_file_settings WHERE error IS NOT NULL AND sourcefile LIKE '%/90-nanopanel.conf' AND coalesce(name, '') NOT IN ({});", skip.join(", ")),
    )?;
    match out.lines().next() {
        Some(l) => Err(format!("PostgreSQL refuses the file: {}", l.replace('|', ": "))),
        None => Ok(()),
    }
}

/// Ask PostgreSQL to read its files again; returns what it still does not use.
fn reload(host: &dyn Host, want: &PgSettings) -> R<Vec<String>> {
    file_errors(host)?;
    sql(host, "SELECT pg_reload_conf();")?;
    let mut left = vec![];
    for i in 0..10 {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(300));
        }
        left = differs(want, &live_pairs(host)?);
        if left.iter().all(|k| RESTART_ONLY.contains(&k.as_str())) {
            break;
        }
    }
    Ok(left)
}

pub fn save(host: &dyn Host, paths: &Paths, new: &PgSettings) -> R<String> {
    new.validate().map_err(|e| e.to_string())?;
    require_running(host, paths)?;
    let files = files(paths);
    if files.is_empty() {
        return Err("PostgreSQL's settings folder was not found under /etc/postgresql.".into());
    }
    let written = dbconf::write(&files, &cp::render_conf(new, db_limit(paths)))?;
    let left = match reload(host, new) {
        Ok(l) => l,
        Err(e) => {
            written.undo();
            let _ = sql(host, "SELECT pg_reload_conf();");
            return Err(format!("Nothing was changed: {e}"));
        }
    };
    let (restart, other): (Vec<String>, Vec<String>) = left.into_iter().partition(|k| RESTART_ONLY.contains(&k.as_str()));
    let mut msg = String::from("Saved. PostgreSQL is using the new settings now.");
    if !restart.is_empty() {
        msg = format!("Saved. These need a PostgreSQL restart: {}.", restart.join(", "));
    }
    if !other.is_empty() {
        // e.g. ALTER SYSTEM by hand: postgresql.auto.conf wins over our file
        msg += &format!(" Another PostgreSQL config file overrides: {}.", other.join(", "));
    }
    Ok(msg)
}

pub fn set_limit(host: &dyn Host, paths: &Paths, limit: u32, dbs: &[String]) -> R<String> {
    DB_LIMIT.check("Connections per database", limit).map_err(|e| e.to_string())?;
    for d in dbs {
        check(d)?;
    }
    require_running(host, paths)?;
    let files = files(paths);
    if files.is_empty() {
        return Err("PostgreSQL's settings folder was not found under /etc/postgresql.".into());
    }
    let roles = sql(host, "SELECT rolname FROM pg_roles;")?;
    let have: Vec<&String> = dbs.iter().filter(|d| roles.lines().any(|r| r.trim() == d.as_str())).collect();
    // only the limit line: the settings of an older file must not change unasked
    let old: Vec<Option<String>> = files.iter().map(|f| sites::snapshot(f)).collect();
    let q: String = have.iter().map(|d| format!("ALTER ROLE {} CONNECTION LIMIT {limit};\n", ident(d))).collect();
    let r = files
        .iter()
        .zip(&old)
        .try_for_each(|(f, o)| sites::write_atomic(f, &with_db_limit(o.as_deref().unwrap_or(""), limit), 0o644))
        .and_then(|_| if q.is_empty() { Ok(()) } else { sql(host, &format!("BEGIN;\n{q}COMMIT;")).map(drop) });
    if let Err(e) = r {
        files.iter().zip(old).for_each(|(f, o)| sites::restore(f, o));
        return Err(e);
    }
    Ok(format!("Each database user can now open {limit} connections. Set on {} existing database(s) and used for new ones.", have.len()))
}

pub fn restart(host: &dyn Host, paths: &Paths) -> R<String> {
    if !server_status(host, paths).installed {
        return Err("PostgreSQL is not installed. Install it on the Services page.".into());
    }
    dbconf::restart("PostgreSQL", &files(paths), || control(host, paths, ServiceAction::Restart).map(drop))
}

/// Stop one query. `db` is a database of the panel, and the process must
/// belong to that database and to its own role.
pub fn kill(host: &dyn Host, paths: &Paths, db: &str, pid: u32) -> R<String> {
    check(db)?;
    require_running(host, paths)?;
    let out = sql(
        host,
        &format!("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE pid = {pid} AND datname = {d} AND usename = {d} AND backend_type = 'client backend';", d = lit(db)),
    )?;
    if out.trim() != "t" {
        return Err("That query is already finished.".into());
    }
    Ok(format!("The query in {db} was stopped."))
}

/// Slow queries from the clusters' logs: the "duration:" lines and the rest
/// of a query that spans lines (PostgreSQL indents those with a tab).
pub fn slow_log(paths: &Paths) -> R<String> {
    let mut keep = Vec::new();
    for u in cluster_units(&paths.pg_conf) {
        let Some(id) = u.strip_prefix("postgresql@").and_then(|u| u.strip_suffix(".service")) else { continue };
        let mut on = false;
        for l in dbconf::tail_lines(&paths.pg_logs.join(format!("postgresql-{id}.log")), 1024 * 1024)? {
            if !l.starts_with('\t') {
                on = l.contains("LOG:  duration: ");
            }
            if on {
                keep.push(l);
            }
        }
    }
    Ok(dbconf::last_lines(&keep, SLOW_LOG_LINES))
}
