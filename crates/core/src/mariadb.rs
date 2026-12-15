//! MariaDB settings the owner can change in the panel: ranges, recommended
//! values for the server's RAM, and the `90-nanopanel.cnf` file.
//!
//! Every value is an integer, a bool or a fixed enum, so nothing typed in the
//! panel can become SQL or config text.

use serde::{Deserialize, Serialize};

use crate::validate::ValidationError;

pub const SLOW_LOG_FILE: &str = "/var/log/mysql/mariadb-slow.log";
/// What one connection can use, roughly, for the memory warning.
pub const CONNECTION_MB: u64 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlushLog {
    /// innodb_flush_log_at_trx_commit = 1
    Safe,
    /// = 2: up to one second of data can be lost on power loss
    Faster,
}

impl FlushLog {
    pub fn value(self) -> u32 {
        match self {
            FlushLog::Safe => 1,
            FlushLog::Faster => 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MariadbSettings {
    pub max_connections: u32,
    pub buffer_pool_mb: u32,
    pub max_allowed_packet_mb: u32,
    pub wait_timeout: u32,
    pub slow_query_log: bool,
    /// long_query_time in milliseconds
    pub long_query_ms: u32,
    /// tmp_table_size and max_heap_table_size
    pub tmp_table_mb: u32,
    pub flush_log: FlushLog,
    /// only changes when MariaDB restarts
    pub performance_schema: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Range {
    pub min: u32,
    pub max: u32,
}

const fn r(min: u32, max: u32) -> Range {
    Range { min, max }
}

pub const MAX_CONNECTIONS: Range = r(20, 500);
pub const BUFFER_POOL_MB: Range = r(64, 2048);
pub const MAX_ALLOWED_PACKET_MB: Range = r(16, 256);
pub const WAIT_TIMEOUT: Range = r(60, 3600);
pub const LONG_QUERY_MS: Range = r(500, 10_000);
pub const TMP_TABLE_MB: Range = r(16, 256);
/// MAX_USER_CONNECTIONS of each database user.
pub const DB_LIMIT: Range = r(2, 50);
pub const DEFAULT_DB_LIMIT: u32 = 10;

impl Range {
    pub fn check(self, what: &str, v: u32) -> Result<(), ValidationError> {
        if (self.min..=self.max).contains(&v) {
            Ok(())
        } else {
            Err(ValidationError::Other(format!("{what} must be between {} and {}", self.min, self.max)))
        }
    }
}

/// The limits the form uses, sent with the status so both sides agree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ranges {
    pub max_connections: Range,
    pub buffer_pool_mb: Range,
    pub max_allowed_packet_mb: Range,
    pub wait_timeout: Range,
    pub long_query_ms: Range,
    pub tmp_table_mb: Range,
    pub db_limit: Range,
}

pub const RANGES: Ranges = Ranges {
    max_connections: MAX_CONNECTIONS,
    buffer_pool_mb: BUFFER_POOL_MB,
    max_allowed_packet_mb: MAX_ALLOWED_PACKET_MB,
    wait_timeout: WAIT_TIMEOUT,
    long_query_ms: LONG_QUERY_MS,
    tmp_table_mb: TMP_TABLE_MB,
    db_limit: DB_LIMIT,
};

/// innodb_buffer_pool_size from total RAM. scripts/install.sh has the same table.
pub fn buffer_pool_mb(ram_mb: u64) -> u32 {
    match ram_mb {
        0..=1200 => 128,
        1201..=2500 => 256,
        2501..=5000 => 512,
        _ => 1024,
    }
}

/// max_connections from total RAM. scripts/install.sh has the same table.
pub fn max_connections(ram_mb: u64) -> u32 {
    match ram_mb {
        0..=2500 => 100,
        2501..=5000 => 200,
        _ => 300,
    }
}

impl MariadbSettings {
    pub fn recommended(ram_mb: u64) -> MariadbSettings {
        MariadbSettings {
            max_connections: max_connections(ram_mb),
            buffer_pool_mb: buffer_pool_mb(ram_mb),
            max_allowed_packet_mb: 64,
            wait_timeout: 300,
            slow_query_log: false,
            long_query_ms: 2000,
            tmp_table_mb: 32,
            flush_log: FlushLog::Safe,
            performance_schema: false,
        }
    }

    pub fn validate(&self) -> Result<(), ValidationError> {
        MAX_CONNECTIONS.check("Max connections", self.max_connections)?;
        BUFFER_POOL_MB.check("Buffer pool size (MB)", self.buffer_pool_mb)?;
        MAX_ALLOWED_PACKET_MB.check("Max allowed packet (MB)", self.max_allowed_packet_mb)?;
        WAIT_TIMEOUT.check("Wait timeout (seconds)", self.wait_timeout)?;
        LONG_QUERY_MS.check("Slow query time (milliseconds)", self.long_query_ms)?;
        TMP_TABLE_MB.check("Temporary table size (MB)", self.tmp_table_mb)
    }

    /// (name, value) of every setting, for the audit log and the live check.
    pub fn pairs(&self) -> [(&'static str, String); 9] {
        let onoff = |b: bool| if b { "on" } else { "off" }.to_string();
        [
            ("max_connections", self.max_connections.to_string()),
            ("innodb_buffer_pool_size", format!("{}M", self.buffer_pool_mb)),
            ("max_allowed_packet", format!("{}M", self.max_allowed_packet_mb)),
            ("wait_timeout", self.wait_timeout.to_string()),
            ("slow_query_log", onoff(self.slow_query_log)),
            ("long_query_time", secs(self.long_query_ms)),
            ("tmp_table_size", format!("{}M", self.tmp_table_mb)),
            ("innodb_flush_log_at_trx_commit", self.flush_log.value().to_string()),
            ("performance_schema", onoff(self.performance_schema)),
        ]
    }

    /// What changes from `self` to `new`: (name, old, new).
    pub fn changes(&self, new: &MariadbSettings) -> Vec<(&'static str, String, String)> {
        self.pairs().into_iter().zip(new.pairs()).filter(|(a, b)| a.1 != b.1).map(|(a, b)| (a.0, a.1, b.1)).collect()
    }

    /// SQL that applies everything MariaDB can change while it runs
    /// (performance_schema cannot).
    pub fn live_sql(&self) -> String {
        const MB: u64 = 1024 * 1024;
        let tmp = self.tmp_table_mb as u64 * MB;
        format!(
            "SET GLOBAL max_connections = {};\n\
             SET GLOBAL innodb_buffer_pool_size = {};\n\
             SET GLOBAL max_allowed_packet = {};\n\
             SET GLOBAL wait_timeout = {};\n\
             SET GLOBAL slow_query_log_file = '{SLOW_LOG_FILE}';\n\
             SET GLOBAL long_query_time = {};\n\
             SET GLOBAL slow_query_log = {};\n\
             SET GLOBAL tmp_table_size = {tmp};\n\
             SET GLOBAL max_heap_table_size = {tmp};\n\
             SET GLOBAL innodb_flush_log_at_trx_commit = {};\n",
            self.max_connections,
            self.buffer_pool_mb as u64 * MB,
            self.max_allowed_packet_mb as u64 * MB,
            self.wait_timeout,
            secs(self.long_query_ms),
            self.slow_query_log as u8,
            self.flush_log.value(),
        )
    }
}

fn secs(ms: u32) -> String {
    format!("{}.{:03}", ms / 1000, ms % 1000)
}

const LIMIT_COMMENT: &str = "# nanopanel: connections per database user = ";

/// The whole `90-nanopanel.cnf`.
pub fn render_cnf(s: &MariadbSettings, db_limit: u32) -> String {
    let onoff = |b: bool| if b { "ON" } else { "OFF" };
    format!(
        "# Managed by NanoPanel\n{LIMIT_COMMENT}{db_limit}\n[mysqld]\nbind-address = 127.0.0.1\nskip-name-resolve\n\
         innodb_buffer_pool_size = {}M\n\
         # room to grow the buffer pool without a restart (ignored by versions without it)\n\
         loose_innodb_buffer_pool_size_max = {}M\n\
         max_connections = {}\nmax_allowed_packet = {}M\nwait_timeout = {}\n\
         slow_query_log = {}\nslow_query_log_file = {SLOW_LOG_FILE}\nlong_query_time = {}\n\
         tmp_table_size = {tmp}M\nmax_heap_table_size = {tmp}M\n\
         innodb_flush_log_at_trx_commit = {}\nperformance_schema = {}\n\
         character-set-server = utf8mb4\ncollation-server = utf8mb4_unicode_ci\n",
        s.buffer_pool_mb,
        BUFFER_POOL_MB.max,
        s.max_connections,
        s.max_allowed_packet_mb,
        s.wait_timeout,
        onoff(s.slow_query_log),
        secs(s.long_query_ms),
        s.flush_log.value(),
        onoff(s.performance_schema),
        tmp = s.tmp_table_mb,
    )
}

/// The comment line that keeps the limit; also used in PostgreSQL's file.
pub fn db_limit_line(n: u32) -> String {
    format!("{LIMIT_COMMENT}{n}\n")
}

pub fn read_db_limit(text: &str) -> u32 {
    text.lines()
        .find_map(|l| l.strip_prefix(LIMIT_COMMENT).and_then(|v| v.trim().parse::<u32>().ok()))
        .filter(|v| DB_LIMIT.check("", *v).is_ok())
        .unwrap_or(DEFAULT_DB_LIMIT)
}

/// `text` with another connection limit and nothing else changed.
pub fn with_db_limit(text: &str, db_limit: u32) -> String {
    let rest: String = text.lines().filter(|l| !l.starts_with(LIMIT_COMMENT)).map(|l| format!("{l}\n")).collect();
    db_limit_line(db_limit) + &rest
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedCnf {
    pub settings: MariadbSettings,
    pub db_limit: u32,
    /// Every setting was in the file. False for a file written before the
    /// settings page existed: the missing ones are the recommended values.
    pub complete: bool,
}

/// Read our own cnf back. A key that is missing, unreadable or out of range
/// falls back to `base`.
pub fn parse_cnf(text: &str, base: &MariadbSettings) -> SavedCnf {
    let find = |key: &str| {
        text.lines().rev().find_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.trim() == key).then(|| v.trim().to_string())
        })
    };
    let mut complete = true;
    let mut num = |v: Option<u32>, range: Range, base: u32| match v {
        Some(v) if range.check("", v).is_ok() => v,
        _ => {
            complete = false;
            base
        }
    };
    let int = |k: &str| find(k).and_then(|v| v.parse::<u32>().ok());
    let mb = |k: &str| find(k).and_then(|v| v.strip_suffix(['M', 'm']).and_then(|n| n.parse::<u32>().ok()));
    let ms = find("long_query_time").and_then(|v| v.parse::<f64>().ok()).filter(|v| (0.0..=1000.0).contains(v)).map(|v| (v * 1000.0).round() as u32);
    let mut s = MariadbSettings {
        max_connections: num(int("max_connections"), MAX_CONNECTIONS, base.max_connections),
        buffer_pool_mb: num(mb("innodb_buffer_pool_size"), BUFFER_POOL_MB, base.buffer_pool_mb),
        max_allowed_packet_mb: num(mb("max_allowed_packet"), MAX_ALLOWED_PACKET_MB, base.max_allowed_packet_mb),
        wait_timeout: num(int("wait_timeout"), WAIT_TIMEOUT, base.wait_timeout),
        long_query_ms: num(ms, LONG_QUERY_MS, base.long_query_ms),
        tmp_table_mb: num(mb("tmp_table_size"), TMP_TABLE_MB, base.tmp_table_mb),
        ..base.clone()
    };
    let mut flag = |k: &str, base: bool| match find(k).map(|v| v.to_ascii_uppercase()).as_deref() {
        Some("ON" | "1") => true,
        Some("OFF" | "0") => false,
        _ => {
            complete = false;
            base
        }
    };
    s.slow_query_log = flag("slow_query_log", base.slow_query_log);
    s.performance_schema = flag("performance_schema", base.performance_schema);
    s.flush_log = match int("innodb_flush_log_at_trx_commit") {
        Some(1) => FlushLog::Safe,
        Some(2) => FlushLog::Faster,
        _ => {
            complete = false;
            base.flush_log
        }
    };
    SavedCnf { settings: s, db_limit: read_db_limit(text), complete }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbUsage {
    pub name: String,
    pub size_bytes: u64,
    /// Open connections of the user with the same name.
    pub connections: u32,
    /// MAX_USER_CONNECTIONS of that user; 0 is no limit, None: no such user.
    pub limit: Option<u32>,
}

/// Live numbers; only there while MariaDB runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MariadbLive {
    pub uptime_secs: u64,
    pub connections: u32,
    pub max_connections: u32,
    pub max_used_connections: u32,
    pub slow_queries: u64,
    pub pool_read_requests: u64,
    pub pool_reads: u64,
    /// The values the server uses right now, same names as `pairs()`.
    pub values: Vec<(String, String)>,
    pub databases: Vec<DbUsage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MariadbInfo {
    pub installed: bool,
    pub running: bool,
    pub version: Option<String>,
    pub ram_mb: u64,
    pub config_file: String,
    pub settings: MariadbSettings,
    pub complete: bool,
    pub recommended: MariadbSettings,
    pub db_limit: u32,
    /// Saved settings that only start to count after a restart.
    pub restart_needed: Vec<String>,
    pub live: Option<MariadbLive>,
    pub ranges: Ranges,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> MariadbSettings {
        MariadbSettings::recommended(4000)
    }

    #[test]
    fn recommended_values_are_valid_for_every_ram_size() {
        for ram in [0, 900, 2048, 4096, 8192, 64_000] {
            let s = MariadbSettings::recommended(ram);
            s.validate().unwrap();
            if ram > 0 {
                let need = s.buffer_pool_mb as u64 + s.max_connections as u64 * CONNECTION_MB;
                assert!(need * 100 <= ram * 70, "{ram} MB: {need}");
            }
        }
    }

    #[test]
    fn out_of_range_values_are_refused() {
        type Set = fn(&mut MariadbSettings, u32);
        let cases: [(Set, Range); 6] = [
            (|s, v| s.max_connections = v, MAX_CONNECTIONS),
            (|s, v| s.buffer_pool_mb = v, BUFFER_POOL_MB),
            (|s, v| s.max_allowed_packet_mb = v, MAX_ALLOWED_PACKET_MB),
            (|s, v| s.wait_timeout = v, WAIT_TIMEOUT),
            (|s, v| s.long_query_ms = v, LONG_QUERY_MS),
            (|s, v| s.tmp_table_mb = v, TMP_TABLE_MB),
        ];
        for (set, range) in cases {
            for (v, ok) in [(range.min, true), (range.max, true), (range.min - 1, false), (range.max + 1, false), (0, false), (u32::MAX, false)] {
                let mut s = base();
                set(&mut s, v);
                assert_eq!(s.validate().is_ok(), ok, "{v} in {range:?}");
            }
        }
    }

    #[test]
    fn only_plain_numbers_and_known_words_parse() {
        let good = serde_json::to_value(base()).unwrap();
        for (k, v) in [
            ("max_connections", serde_json::json!("100")),
            ("max_connections", serde_json::json!("100; DROP TABLE x")),
            ("max_connections", serde_json::json!(-5)),
            ("max_connections", serde_json::json!(50.5)),
            ("max_connections", serde_json::json!(null)),
            ("max_connections", serde_json::json!(99_999_999_999u64)),
            ("flush_log", serde_json::json!("0")),
            ("flush_log", serde_json::json!("safe\nbind-address=0.0.0.0")),
            ("slow_query_log", serde_json::json!("ON")),
            ("bind_address", serde_json::json!("0.0.0.0")),
        ] {
            let mut bad = good.clone();
            bad[k] = v.clone();
            assert!(serde_json::from_value::<MariadbSettings>(bad).is_err(), "{k} = {v}");
        }
    }

    #[test]
    fn the_file_reads_back_as_written() {
        let s = MariadbSettings {
            max_connections: 220,
            buffer_pool_mb: 640,
            max_allowed_packet_mb: 128,
            wait_timeout: 600,
            slow_query_log: true,
            long_query_ms: 1500,
            tmp_table_mb: 48,
            flush_log: FlushLog::Faster,
            performance_schema: true,
        };
        let text = render_cnf(&s, 25);
        assert!(text.contains("bind-address = 127.0.0.1\n") && text.contains("long_query_time = 1.500\n"));
        assert_eq!(parse_cnf(&text, &base()), SavedCnf { settings: s, db_limit: 25, complete: true });
    }

    #[test]
    fn a_file_from_before_the_settings_page_keeps_its_values() {
        let old = "# Managed by NanoPanel\n[mysqld]\nbind-address = 127.0.0.1\nskip-name-resolve\ninnodb_buffer_pool_size = 256M\nmax_connections = 100\nperformance_schema = OFF\ncharacter-set-server = utf8mb4\ncollation-server = utf8mb4_unicode_ci\n";
        let c = parse_cnf(old, &base());
        assert!(!c.complete);
        assert_eq!((c.settings.max_connections, c.settings.buffer_pool_mb, c.db_limit), (100, 256, DEFAULT_DB_LIMIT));
        assert_eq!(c.settings.wait_timeout, 300);
    }

    #[test]
    fn changes_name_old_and_new() {
        let mut n = base();
        n.max_connections = 250;
        n.flush_log = FlushLog::Faster;
        assert_eq!(
            base().changes(&n),
            vec![("max_connections", "200".into(), "250".into()), ("innodb_flush_log_at_trx_commit", "1".into(), "2".into())]
        );
    }
}
