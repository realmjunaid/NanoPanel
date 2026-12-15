//! The MariaDB page: live numbers, settings in `90-nanopanel.cnf`, the
//! connection limit of database users, restart with rollback, slow query log.
//!
//! The file, its `.bak` and the rollback are in `dbconf.rs`.

use std::path::PathBuf;
use std::time::Duration;

use nanopanel_core::db::sql_str;
use nanopanel_core::mariadb::{self as cm, DbUsage, MariadbInfo, MariadbLive, MariadbSettings, SavedCnf};

use crate::databases::{require_running, server_status, sql};
use crate::dbconf;
use crate::host::Host;
use crate::sites::{self, Paths, R};

const UNIT: &str = "mariadb.service";
const SLOW_LOG_LINES: usize = 50;

fn cnf(paths: &Paths) -> PathBuf {
    paths.mariadb_conf.join("90-nanopanel.cnf")
}

fn saved(paths: &Paths) -> SavedCnf {
    cm::parse_cnf(&sites::snapshot(&cnf(paths)).unwrap_or_default(), &MariadbSettings::recommended(dbconf::ram_mb(paths)))
}

/// MAX_USER_CONNECTIONS for new database users.
pub fn db_limit(paths: &Paths) -> u32 {
    saved(paths).db_limit
}

/// The config for a fresh install; settings saved earlier are kept.
pub fn write_for_install(paths: &Paths) -> R<()> {
    let s = saved(paths);
    sites::write_atomic(&cnf(paths), &cm::render_cnf(&s.settings, s.db_limit), 0o644)
}

/// Global variables we set, in the order of `raw_values`.
const VARS: [&str; 11] = [
    "max_connections",
    "innodb_buffer_pool_size",
    "max_allowed_packet",
    "wait_timeout",
    "slow_query_log",
    "long_query_time",
    "tmp_table_size",
    "innodb_flush_log_at_trx_commit",
    "max_heap_table_size",
    "slow_query_log_file",
    "performance_schema",
];

fn raw_values(host: &dyn Host) -> R<Vec<String>> {
    let cols: Vec<String> = VARS.iter().map(|v| format!("@@global.{v}")).collect();
    let out = sql(host, &format!("SELECT {};", cols.join(", ")))?;
    let v: Vec<String> = out.trim_end_matches('\n').split('\t').map(str::to_string).collect();
    if v.len() != VARS.len() {
        return Err("MariaDB did not answer with its settings".into());
    }
    Ok(v)
}

/// The live values with the names and the format of `MariadbSettings::pairs`.
fn live_pairs(raw: &[String]) -> Vec<(String, String)> {
    let get = |k: &str| raw[VARS.iter().position(|v| *v == k).unwrap()].as_str();
    let mb = |k: &str| format!("{}M", get(k).parse::<u64>().unwrap_or(0) / (1024 * 1024));
    let onoff = |k: &str| if matches!(get(k), "1" | "ON") { "on" } else { "off" }.to_string();
    vec![
        ("max_connections".into(), get("max_connections").into()),
        ("innodb_buffer_pool_size".into(), mb("innodb_buffer_pool_size")),
        ("max_allowed_packet".into(), mb("max_allowed_packet")),
        ("wait_timeout".into(), get("wait_timeout").into()),
        ("slow_query_log".into(), onoff("slow_query_log")),
        ("long_query_time".into(), format!("{:.3}", get("long_query_time").parse::<f64>().unwrap_or(0.0))),
        ("tmp_table_size".into(), mb("tmp_table_size")),
        ("innodb_flush_log_at_trx_commit".into(), get("innodb_flush_log_at_trx_commit").into()),
        ("performance_schema".into(), onoff("performance_schema")),
    ]
}

/// Saved values the running server does not use.
fn restart_needed(s: &MariadbSettings, live: &[(String, String)]) -> Vec<String> {
    let num = |v: &str| v.trim_end_matches('M').parse::<u64>().unwrap_or(0);
    s.pairs()
        .iter()
        .zip(live)
        .filter(|(want, have)| {
            if want.0 == "innodb_buffer_pool_size" {
                // MariaDB rounds the size up to its own block size
                let (w, h) = (num(&want.1), num(&have.1));
                h < w || h > w + 128
            } else {
                want.1 != have.1
            }
        })
        .map(|(want, _)| want.0.to_string())
        .collect()
}

fn live(host: &dyn Host) -> R<MariadbLive> {
    let raw = raw_values(host)?;
    let out = sql(
        host,
        "SELECT 'status', VARIABLE_NAME, VARIABLE_VALUE, 0 FROM information_schema.GLOBAL_STATUS WHERE VARIABLE_NAME IN \
         ('UPTIME','THREADS_CONNECTED','MAX_USED_CONNECTIONS','SLOW_QUERIES','INNODB_BUFFER_POOL_READ_REQUESTS','INNODB_BUFFER_POOL_READS');\n\
         SELECT 'db', s.SCHEMA_NAME, COALESCE(SUM(t.DATA_LENGTH + t.INDEX_LENGTH), 0), 0 FROM information_schema.SCHEMATA s \
         LEFT JOIN information_schema.TABLES t ON t.TABLE_SCHEMA = s.SCHEMA_NAME \
         WHERE s.SCHEMA_NAME NOT IN ('mysql','information_schema','performance_schema','sys') GROUP BY s.SCHEMA_NAME ORDER BY 3 DESC, 2;\n\
         SELECT 'conn', USER, COUNT(*), 0 FROM information_schema.PROCESSLIST GROUP BY USER;\n\
         SELECT 'limit', User, MIN(max_user_connections), MAX(max_user_connections) FROM mysql.user WHERE Host IN ('localhost','127.0.0.1') GROUP BY User;\n",
    )?;
    let mut status = std::collections::HashMap::new();
    let mut databases: Vec<DbUsage> = Vec::new();
    for l in out.lines() {
        let f: Vec<&str> = l.split('\t').collect();
        let [kind, name, a, b] = f[..] else { continue };
        let n = a.parse::<u64>().unwrap_or(0);
        match kind {
            "status" => {
                status.insert(name.to_ascii_uppercase(), n);
            }
            "db" => databases.push(DbUsage { name: name.into(), size_bytes: n, connections: 0, limit: None }),
            "conn" | "limit" => {
                if let Some(d) = databases.iter_mut().find(|d| d.name == name) {
                    if kind == "conn" {
                        d.connections = n as u32;
                    } else {
                        // 0 is no limit: one such user is enough to call it unlimited
                        d.limit = Some(if n == 0 { 0 } else { b.parse().unwrap_or(0) });
                    }
                }
            }
            _ => {}
        }
    }
    let st = |k: &str| status.get(k).copied().unwrap_or(0);
    Ok(MariadbLive {
        uptime_secs: st("UPTIME"),
        connections: st("THREADS_CONNECTED") as u32,
        max_connections: raw[0].parse().unwrap_or(0),
        max_used_connections: st("MAX_USED_CONNECTIONS") as u32,
        slow_queries: st("SLOW_QUERIES"),
        pool_read_requests: st("INNODB_BUFFER_POOL_READ_REQUESTS"),
        pool_reads: st("INNODB_BUFFER_POOL_READS"),
        values: live_pairs(&raw),
        databases,
    })
}

pub fn info(host: &dyn Host, paths: &Paths) -> MariadbInfo {
    let server = server_status(host);
    let ram = dbconf::ram_mb(paths);
    let s = saved(paths);
    let live = if server.running { live(host).ok() } else { None };
    MariadbInfo {
        installed: server.installed,
        running: server.running,
        version: server.version,
        ram_mb: ram,
        config_file: cnf(paths).display().to_string(),
        restart_needed: match &live {
            Some(l) if s.complete => restart_needed(&s.settings, &l.values),
            _ => vec![],
        },
        settings: s.settings,
        complete: s.complete,
        recommended: MariadbSettings::recommended(ram),
        db_limit: s.db_limit,
        live,
        ranges: cm::RANGES,
    }
}

/// SQL that puts the values of `raw_values` back.
fn undo_sql(raw: &[String]) -> String {
    VARS.iter()
        .zip(raw)
        .filter(|(k, _)| **k != "performance_schema")
        .filter_map(|(k, v)| {
            let v = if *k == "slow_query_log_file" {
                sql_str(v)
            } else if !v.is_empty() && v.chars().all(|c| c.is_ascii_digit() || c == '.') {
                v.clone()
            } else {
                return None;
            };
            Some(format!("SET GLOBAL {k} = {v};\n"))
        })
        .collect()
}

pub fn save(host: &dyn Host, paths: &Paths, new: &MariadbSettings) -> R<String> {
    new.validate().map_err(|e| e.to_string())?;
    require_running(host)?;
    let before = raw_values(host)?;
    let written = dbconf::write(&[cnf(paths)], &cm::render_cnf(new, db_limit(paths)))?;
    if let Err(e) = sql(host, &new.live_sql()) {
        written.undo();
        let undone = sql(host, &undo_sql(&before));
        return Err(match undone {
            Ok(_) => format!("Nothing was changed: {e}"),
            Err(u) => format!("{e}. The old config file is back, but some live values could not be set back ({u}); restart MariaDB."),
        });
    }
    let wait = restart_needed(new, &live_pairs(&raw_values(host)?));
    if wait.is_empty() {
        return Ok("Saved. MariaDB is using the new settings now, without a restart.".into());
    }
    Ok(format!("Saved. These need a MariaDB restart: {}.", wait.join(", ")))
}

pub fn set_limit(host: &dyn Host, paths: &Paths, limit: u32, dbs: &[String]) -> R<String> {
    cm::DB_LIMIT.check("Connections per database", limit).map_err(|e| e.to_string())?;
    for d in dbs {
        if d.len() > 64 || !d.contains('_') || !d.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-') {
            return Err("bad database name".into());
        }
    }
    require_running(host)?;
    // only this line: the settings of an older file must not change unasked
    let old = sites::snapshot(&cnf(paths));
    sites::write_atomic(&cnf(paths), &cm::with_db_limit(old.as_deref().unwrap_or(""), limit), 0o644)?;
    let q: String = dbs
        .iter()
        .flat_map(|d| ["localhost", "127.0.0.1"].map(|h| format!("ALTER USER IF EXISTS {}@'{h}' WITH MAX_USER_CONNECTIONS {limit};\n", sql_str(d))))
        .collect();
    if !q.is_empty() {
        if let Err(e) = sql(host, &q) {
            sites::restore(&cnf(paths), old);
            return Err(e);
        }
    }
    Ok(format!("Each database user can now open {limit} connections. Set on {} existing database(s) and used for new ones.", dbs.len()))
}

fn restart_unit(host: &dyn Host) -> R<()> {
    crate::system::unit_ok(host, &["restart", UNIT], UNIT, "restarting MariaDB")?;
    for i in 0..20 {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(500));
        }
        if server_status(host).running {
            return Ok(());
        }
    }
    Err("MariaDB did not answer after the restart".into())
}

pub fn restart(host: &dyn Host, paths: &Paths) -> R<String> {
    if !server_status(host).installed {
        return Err("MariaDB is not installed. Install it on the Databases page.".into());
    }
    dbconf::restart("MariaDB", &[cnf(paths)], || restart_unit(host))
}

/// Last lines of the slow query log; empty when there is none yet.
pub fn slow_log(paths: &Paths) -> R<String> {
    Ok(dbconf::last_lines(&dbconf::tail_lines(&paths.mariadb_slow_log, 256 * 1024)?, SLOW_LOG_LINES))
}
