//! PostgreSQL settings the owner can change in the panel: ranges, recommended
//! values for the server's RAM, and the `90-nanopanel.conf` file. The same
//! shape as `mariadb.rs`: only integers, so nothing typed can become SQL or
//! config text.
//!
//! The file is the only place they are stored. `ALTER SYSTEM` is not used: it
//! writes postgresql.auto.conf, which would win over this file.

use serde::{Deserialize, Serialize};

use crate::mariadb::{db_limit_line, read_db_limit, Range, DB_LIMIT};
use crate::validate::ValidationError;

const fn r(min: u32, max: u32) -> Range {
    Range { min, max }
}

pub const MAX_CONNECTIONS: Range = r(20, 200);
pub const SHARED_BUFFERS_MB: Range = r(64, 2048);
pub const EFFECTIVE_CACHE_MB: Range = r(128, 8192);
pub const WORK_MEM_MB: Range = r(1, 64);
pub const MAINTENANCE_MEM_MB: Range = r(16, 512);
/// or 0: off
pub const STATEMENT_TIMEOUT_S: Range = r(5, 600);
pub const IDLE_TX_TIMEOUT_S: Range = r(10, 600);
/// or off (None)
pub const SLOW_QUERY_MS: Range = r(100, 10_000);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PgSettings {
    /// needs a restart
    pub max_connections: u32,
    /// needs a restart
    pub shared_buffers_mb: u32,
    pub effective_cache_mb: u32,
    pub work_mem_mb: u32,
    pub maintenance_mem_mb: u32,
    /// 0 is off
    pub statement_timeout_s: u32,
    pub idle_tx_timeout_s: u32,
    pub slow_query_log: bool,
    pub slow_query_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgRanges {
    pub max_connections: Range,
    pub shared_buffers_mb: Range,
    pub effective_cache_mb: Range,
    pub work_mem_mb: Range,
    pub maintenance_mem_mb: Range,
    pub statement_timeout_s: Range,
    pub idle_tx_timeout_s: Range,
    pub slow_query_ms: Range,
    pub db_limit: Range,
}

pub const RANGES: PgRanges = PgRanges {
    max_connections: MAX_CONNECTIONS,
    shared_buffers_mb: SHARED_BUFFERS_MB,
    effective_cache_mb: EFFECTIVE_CACHE_MB,
    work_mem_mb: WORK_MEM_MB,
    maintenance_mem_mb: MAINTENANCE_MEM_MB,
    statement_timeout_s: STATEMENT_TIMEOUT_S,
    idle_tx_timeout_s: IDLE_TX_TIMEOUT_S,
    slow_query_ms: SLOW_QUERY_MS,
    db_limit: DB_LIMIT,
};

/// `pct` percent of the RAM, in steps of 16 MB, inside the range.
fn share(ram_mb: u64, pct: u64, range: Range) -> u32 {
    ((ram_mb * pct / 100) / 16 * 16).clamp(range.min as u64, range.max as u64) as u32
}

impl PgSettings {
    pub fn recommended(ram_mb: u64) -> PgSettings {
        PgSettings {
            max_connections: 50,
            shared_buffers_mb: share(ram_mb, 20, SHARED_BUFFERS_MB),
            effective_cache_mb: share(ram_mb, 50, EFFECTIVE_CACHE_MB),
            work_mem_mb: 4,
            maintenance_mem_mb: 64,
            statement_timeout_s: 30,
            idle_tx_timeout_s: 60,
            slow_query_log: true,
            slow_query_ms: 1000,
        }
    }

    pub fn validate(&self) -> Result<(), ValidationError> {
        MAX_CONNECTIONS.check("Max connections", self.max_connections)?;
        SHARED_BUFFERS_MB.check("Shared buffers (MB)", self.shared_buffers_mb)?;
        EFFECTIVE_CACHE_MB.check("Cache size hint (MB)", self.effective_cache_mb)?;
        WORK_MEM_MB.check("Work memory (MB)", self.work_mem_mb)?;
        MAINTENANCE_MEM_MB.check("Maintenance memory (MB)", self.maintenance_mem_mb)?;
        if self.statement_timeout_s != 0 {
            STATEMENT_TIMEOUT_S.check("Statement timeout (seconds)", self.statement_timeout_s)?;
        }
        IDLE_TX_TIMEOUT_S.check("Idle-in-transaction timeout (seconds)", self.idle_tx_timeout_s)?;
        SLOW_QUERY_MS.check("Slow query time (milliseconds)", self.slow_query_ms)
    }

    fn slow(&self) -> String {
        if self.slow_query_log {
            format!("{}ms", self.slow_query_ms)
        } else {
            "-1".into()
        }
    }

    /// (name, value) as written to the file, for the audit log and the live check.
    pub fn pairs(&self) -> [(&'static str, String); 8] {
        [
            ("max_connections", self.max_connections.to_string()),
            ("shared_buffers", format!("{}MB", self.shared_buffers_mb)),
            ("effective_cache_size", format!("{}MB", self.effective_cache_mb)),
            ("work_mem", format!("{}MB", self.work_mem_mb)),
            ("maintenance_work_mem", format!("{}MB", self.maintenance_mem_mb)),
            ("statement_timeout", format!("{}s", self.statement_timeout_s)),
            ("idle_in_transaction_session_timeout", format!("{}s", self.idle_tx_timeout_s)),
            ("log_min_duration_statement", self.slow()),
        ]
    }

    /// What changes from `self` to `new`: (name, old, new).
    pub fn changes(&self, new: &PgSettings) -> Vec<(&'static str, String, String)> {
        self.pairs().into_iter().zip(new.pairs()).filter(|(a, b)| a.1 != b.1).map(|(a, b)| (a.0, a.1, b.1)).collect()
    }
}

/// Settings PostgreSQL only reads when it starts.
pub const RESTART_ONLY: [&str; 2] = ["max_connections", "shared_buffers"];

/// The whole `90-nanopanel.conf`.
pub fn render_conf(s: &PgSettings, db_limit: u32) -> String {
    let body: String = s.pairs().iter().map(|(k, v)| format!("{k} = {v}\n")).collect();
    // the time is kept while the log is off
    let keep = if s.slow_query_log { String::new() } else { format!("{SLOW_KEEP}{}\n", s.slow_query_ms) };
    format!("# Managed by NanoPanel\n{}{keep}listen_addresses = '127.0.0.1'\n{body}log_min_messages = warning\n", db_limit_line(db_limit))
}

const SLOW_KEEP: &str = "# nanopanel: slow query time (ms) = ";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedConf {
    pub settings: PgSettings,
    pub db_limit: u32,
    /// Every setting was in the file (false: from before the settings page).
    pub complete: bool,
}

/// Read our own file back. A key that is missing, unreadable or out of range
/// falls back to `base`.
pub fn parse_conf(text: &str, base: &PgSettings) -> SavedConf {
    let find = |key: &str, unit: &str| -> Option<u32> {
        text.lines().rev().find_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.trim() == key).then(|| v.trim().strip_suffix(unit).and_then(|n| n.parse().ok()))
        })?
    };
    let mut complete = true;
    let mut num = |v: Option<u32>, range: Range, base: u32| match v {
        Some(v) if range.check("", v).is_ok() => v,
        _ => {
            complete = false;
            base
        }
    };
    let mut s = PgSettings {
        max_connections: num(find("max_connections", ""), MAX_CONNECTIONS, base.max_connections),
        shared_buffers_mb: num(find("shared_buffers", "MB"), SHARED_BUFFERS_MB, base.shared_buffers_mb),
        effective_cache_mb: num(find("effective_cache_size", "MB"), EFFECTIVE_CACHE_MB, base.effective_cache_mb),
        work_mem_mb: num(find("work_mem", "MB"), WORK_MEM_MB, base.work_mem_mb),
        maintenance_mem_mb: num(find("maintenance_work_mem", "MB"), MAINTENANCE_MEM_MB, base.maintenance_mem_mb),
        idle_tx_timeout_s: num(find("idle_in_transaction_session_timeout", "s"), IDLE_TX_TIMEOUT_S, base.idle_tx_timeout_s),
        ..base.clone()
    };
    s.statement_timeout_s = match find("statement_timeout", "s") {
        Some(0) => 0,
        v => num(v, STATEMENT_TIMEOUT_S, base.statement_timeout_s),
    };
    if text.lines().any(|l| l.trim() == "log_min_duration_statement = -1") {
        s.slow_query_log = false;
        s.slow_query_ms = text
            .lines()
            .find_map(|l| l.strip_prefix(SLOW_KEEP)?.trim().parse::<u32>().ok())
            .filter(|v| SLOW_QUERY_MS.check("", *v).is_ok())
            .unwrap_or(base.slow_query_ms);
    } else {
        s.slow_query_ms = num(find("log_min_duration_statement", "ms"), SLOW_QUERY_MS, base.slow_query_ms);
        s.slow_query_log = true;
    }
    SavedConf { settings: s, db_limit: read_db_limit(text), complete }
}

/// The longest running query and who runs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LongQuery {
    pub pid: u32,
    pub database: String,
    pub seconds: u64,
    pub query: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgDbUsage {
    pub name: String,
    pub size_bytes: u64,
    pub connections: u32,
    /// CONNECTION LIMIT of the role with the same name; 0 is no limit, None: no such role.
    pub limit: Option<u32>,
    pub dead_rows: u64,
    /// Unix time of the newest autovacuum of any table.
    pub last_autovacuum: Option<i64>,
    /// Tables with many dead rows that autovacuum has not cleaned for a day.
    pub vacuum_overdue: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgLive {
    pub uptime_secs: u64,
    pub connections: u32,
    pub max_connections: u32,
    pub idle_in_transaction: u32,
    pub cache_hits: u64,
    pub cache_reads: u64,
    pub autovacuum: bool,
    pub data_dir: String,
    pub longest: Option<LongQuery>,
    /// The values the server uses right now, same names as `pairs()`.
    pub values: Vec<(String, String)>,
    pub databases: Vec<PgDbUsage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PgInfo {
    pub installed: bool,
    pub running: bool,
    pub version: Option<String>,
    pub ram_mb: u64,
    pub config_file: String,
    pub settings: PgSettings,
    pub complete: bool,
    pub recommended: PgSettings,
    pub db_limit: u32,
    /// Saved settings the running server does not use yet.
    pub restart_needed: Vec<String>,
    pub live: Option<PgLive>,
    pub ranges: PgRanges,
    /// Major version of the newest pg_restore on the server (0: none). Dumps
    /// of a newer PostgreSQL need at least that server's version.
    #[serde(default)]
    pub restore_tools: u32,
}

/// The client tools the panel can add from the PostgreSQL apt repository
/// (for importing custom-format dumps of newer servers).
pub const NEWER_CLIENT_MAJOR: u32 = 18;

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> PgSettings {
        PgSettings::recommended(4000)
    }

    #[test]
    fn recommended_values_are_valid_for_every_ram_size() {
        for ram in [0, 900, 2048, 4096, 8192, 64_000] {
            PgSettings::recommended(ram).validate().unwrap();
        }
        let s = PgSettings::recommended(4096);
        assert_eq!((s.shared_buffers_mb, s.effective_cache_mb), (816, 2048));
    }

    #[test]
    fn out_of_range_values_are_refused() {
        type Set = fn(&mut PgSettings, u32);
        let cases: [(Set, Range); 8] = [
            (|s, v| s.max_connections = v, MAX_CONNECTIONS),
            (|s, v| s.shared_buffers_mb = v, SHARED_BUFFERS_MB),
            (|s, v| s.effective_cache_mb = v, EFFECTIVE_CACHE_MB),
            (|s, v| s.work_mem_mb = v, WORK_MEM_MB),
            (|s, v| s.maintenance_mem_mb = v, MAINTENANCE_MEM_MB),
            (|s, v| s.statement_timeout_s = v, STATEMENT_TIMEOUT_S),
            (|s, v| s.idle_tx_timeout_s = v, IDLE_TX_TIMEOUT_S),
            (|s, v| s.slow_query_ms = v, SLOW_QUERY_MS),
        ];
        for (i, (set, range)) in cases.into_iter().enumerate() {
            for (v, ok) in [(range.min, true), (range.max, true), (range.max + 1, false), (u32::MAX, false)] {
                let mut s = base();
                set(&mut s, v);
                assert_eq!(s.validate().is_ok(), ok, "case {i}: {v}");
            }
            // only the statement timeout can be 0 (off)
            let mut s = base();
            set(&mut s, 0);
            assert_eq!(s.validate().is_ok(), i == 5, "case {i}: 0");
        }
    }

    #[test]
    fn only_plain_numbers_parse() {
        let good = serde_json::to_value(base()).unwrap();
        for (k, v) in [
            ("max_connections", serde_json::json!("50")),
            ("max_connections", serde_json::json!("50\nlisten_addresses='*'")),
            ("work_mem_mb", serde_json::json!(-4)),
            ("work_mem_mb", serde_json::json!(4.5)),
            ("slow_query_ms", serde_json::json!(-1)),
            ("slow_query_log", serde_json::json!("off")),
            ("listen_addresses", serde_json::json!("*")),
            ("autovacuum", serde_json::json!(false)),
        ] {
            let mut bad = good.clone();
            bad[k] = v.clone();
            assert!(serde_json::from_value::<PgSettings>(bad).is_err(), "{k} = {v}");
        }
    }

    #[test]
    fn the_file_reads_back_as_written() {
        for (log, stmt) in [(true, 45), (false, 0)] {
            let s = PgSettings {
                max_connections: 120,
                shared_buffers_mb: 640,
                effective_cache_mb: 1500,
                work_mem_mb: 8,
                maintenance_mem_mb: 128,
                statement_timeout_s: stmt,
                idle_tx_timeout_s: 90,
                slow_query_log: log,
                slow_query_ms: 750,
            };
            let text = render_conf(&s, 25);
            assert!(text.contains("listen_addresses = '127.0.0.1'\n"));
            assert_eq!(parse_conf(&text, &base()), SavedConf { settings: s, db_limit: 25, complete: true }, "{text}");
        }
    }

    #[test]
    fn a_file_from_before_the_settings_page_keeps_its_values() {
        let old = "# Managed by NanoPanel\nlisten_addresses = '127.0.0.1'\nshared_buffers = 256MB\nmax_connections = 50\nwork_mem = 4MB\nlog_min_messages = warning\n";
        let c = parse_conf(old, &base());
        assert!(!c.complete);
        assert_eq!((c.settings.max_connections, c.settings.shared_buffers_mb, c.db_limit), (50, 256, 10));
        assert_eq!(c.settings.statement_timeout_s, 30);
    }
}
