//! PostgreSQL: install, and databases made on the Databases page (`sa_<name>`).
//!
//! The agent talks to PostgreSQL as the `postgres` OS user (peer auth) with
//! SQL on stdin, never on the command line. Imports run as the unprivileged
//! `nobody` user and log in as the database's own role over 127.0.0.1, so a
//! dump cannot touch other databases or the server's files.

use std::fs;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use nanopanel_core::db::{self, DbInfo, DbServer, TableInfo};

use crate::host::{Host, Input, Prog};
use crate::sites::{self, Paths, R};

const PSQL: &str = "/usr/bin/psql";
const PG_DUMP: &str = "/usr/bin/pg_dump";
const PG_LIB: &str = "/usr/lib/postgresql";

fn io<E: std::fmt::Display>(ctx: &str) -> impl FnOnce(E) -> String + '_ {
    move |e| format!("{ctx}: {e}")
}

fn first_line(s: &str) -> String {
    let lines: Vec<&str> = s.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let pick = lines.iter().find(|l| l.contains("ERROR") || l.contains("FATAL")).or(lines.first()).copied().unwrap_or("");
    pick.chars().take(300).collect()
}

/// A string literal: only quotes need doubling (standard_conforming_strings is on).
pub(crate) fn lit(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

pub(crate) fn ident(name: &str) -> String {
    // names are validated to [a-z0-9_] before they get here
    format!("\"{name}\"")
}

pub(crate) fn check(name: &str) -> R<()> {
    db::db_name(db::STANDALONE, name).map_err(|e| e.to_string())?;
    // PostgreSQL truncates identifiers at 63 bytes and still reports success.
    // The panel would then hand out a name that does not connect.
    if name.len() > 63 {
        return Err("PostgreSQL names can be at most 63 characters.".into());
    }
    Ok(())
}

#[cfg(test)]
fn reject_client_commands(sql: &[u8]) -> R<()> {
    scan_dump(sql).map(|_| ())
}

/// `\restrict <key>` / `\unrestrict <key>`: pg_dump 17.6+ (and the matching
/// pg_restore) wrap a dump in these. They only stop other psql commands, so
/// leaving them out changes nothing (and older psql does not know them).
fn is_restrict_line(line: &[u8]) -> bool {
    let key = line.strip_prefix(b"\\restrict ").or_else(|| line.strip_prefix(b"\\unrestrict "));
    key.is_some_and(|k| !k.is_empty() && k.len() <= 128 && k.iter().all(u8::is_ascii_alphanumeric))
}

/// A whole line that is one statement the import leaves out:
/// - `SET transaction_timeout = 0;` (pg_dump 17+; PostgreSQL 16 does not know it, and 0 is its default)
/// - `ALTER ... OWNER TO ...;` (the dump's roles do not exist here; the database's own role owns everything it imports)
fn is_dropped_statement(line: &[u8]) -> bool {
    if line == b"SET transaction_timeout = 0;" {
        return true;
    }
    line.starts_with(b"ALTER ") && line.ends_with(b";") && line.windows(10).any(|w| w == b" OWNER TO ")
}

/// Checks a dump and returns the byte ranges the import blanks out (each is
/// read as whitespace afterwards, the same way this scan reads it). Refuses
/// every other psql command (see below).
///
/// psql runs `\` as its own command outside quotes and comments (`\!` is a
/// shell, `\c` switches database, `\copy` and `\i` read files). A dump is
/// SQL, so those are refused. The same bytes inside quotes, comments, or
/// `COPY ... FROM stdin` data are not commands, and `\.` only ends that copy.
fn scan_dump(sql: &[u8]) -> R<Vec<std::ops::Range<usize>>> {
    let mut drop = Vec::new();
    #[derive(Clone, Copy, PartialEq)]
    enum St {
        Code,
        LineComment,
        BlockComment,
        Single { escape: bool },
        Double,
        Dollar,
    }
    let mut st = St::Code;
    let mut dollar = Vec::<u8>::new();
    let mut i = 0;
    let n = sql.len();
    let mut word = Vec::<u8>::new();
    let mut in_word = false;
    let mut first: Option<Vec<u8>> = None;
    let mut prev = Vec::<u8>::new();
    let mut last = Vec::<u8>::new();
    while i < n {
        let c = sql[i];
        match st {
            St::LineComment => {
                if c == b'\n' {
                    st = St::Code;
                }
                i += 1;
            }
            St::BlockComment => {
                if c == b'*' && sql.get(i + 1) == Some(&b'/') {
                    st = St::Code;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            St::Single { escape } => {
                if escape && c == b'\\' && i + 1 < n {
                    i += 2;
                } else if c == b'\'' && sql.get(i + 1) == Some(&b'\'') {
                    i += 2;
                } else if c == b'\'' {
                    st = St::Code;
                    i += 1;
                } else {
                    i += 1;
                }
            }
            St::Double => {
                if c == b'"' && sql.get(i + 1) == Some(&b'"') {
                    i += 2;
                } else if c == b'"' {
                    st = St::Code;
                    i += 1;
                } else {
                    i += 1;
                }
            }
            St::Dollar => {
                if c == b'$' && sql[i + 1..].starts_with(&dollar) && sql.get(i + 1 + dollar.len()) == Some(&b'$') {
                    i += dollar.len() + 2;
                    st = St::Code;
                } else {
                    i += 1;
                }
            }
            St::Code if c == b'\\' => {
                let start = i;
                while i < n && sql[i] != b'\n' {
                    i += 1;
                }
                let mut line = &sql[start..i];
                if line.last() == Some(&b'\r') {
                    line = &line[..line.len() - 1];
                }
                let at_line_start = start == 0 || sql[start - 1] == b'\n';
                if at_line_start && first.is_none() && !in_word && is_restrict_line(line) {
                    drop.push(start..start + line.len());
                } else if line != b"\\." {
                    return Err("import refused: the file contains a psql command. Import plain SQL.".into());
                }
            }
            // a whole statement on its own line, before anything else of a statement
            St::Code if (i == 0 || sql[i - 1] == b'\n') && first.is_none() && !in_word && {
                let end = sql[i..].iter().position(|&b| b == b'\n').map_or(n, |p| i + p);
                let line = &sql[i..end];
                is_dropped_statement(line.strip_suffix(b"\r").unwrap_or(line))
            } =>
            {
                let end = sql[i..].iter().position(|&b| b == b'\n').map_or(n, |p| i + p);
                let len = if end > i && sql[end - 1] == b'\r' { end - 1 - i } else { end - i };
                drop.push(i..i + len);
                i = end;
            }
            St::Code => {
                if c == b'-' && sql.get(i + 1) == Some(&b'-') {
                    finish_word(&mut word, &mut in_word, &mut first, &mut prev, &mut last);
                    st = St::LineComment;
                    i += 2;
                    continue;
                }
                if c == b'/' && sql.get(i + 1) == Some(&b'*') {
                    finish_word(&mut word, &mut in_word, &mut first, &mut prev, &mut last);
                    st = St::BlockComment;
                    i += 2;
                    continue;
                }
                if c == b'\'' {
                    let escape = i > 0 && sql[i - 1].eq_ignore_ascii_case(&b'e') && (i == 1 || {
                        let p = sql[i - 2];
                        !p.is_ascii_alphanumeric() && p != b'_' && p != b'$'
                    });
                    if in_word && !(escape && word.eq_ignore_ascii_case(b"e")) {
                        finish_word(&mut word, &mut in_word, &mut first, &mut prev, &mut last);
                    } else {
                        word.clear();
                        in_word = false;
                    }
                    st = St::Single { escape };
                    i += 1;
                    continue;
                }
                if c == b'"' {
                    finish_word(&mut word, &mut in_word, &mut first, &mut prev, &mut last);
                    st = St::Double;
                    i += 1;
                    continue;
                }
                if c == b'$' && !in_word {
                    if let Some(tag) = dollar_tag(&sql[i + 1..]) {
                        finish_word(&mut word, &mut in_word, &mut first, &mut prev, &mut last);
                        i += tag.len() + 2;
                        dollar = tag;
                        st = St::Dollar;
                        continue;
                    }
                }
                if c == b';' {
                    finish_word(&mut word, &mut in_word, &mut first, &mut prev, &mut last);
                    let enter_copy = first.as_ref().is_some_and(|w| w.eq_ignore_ascii_case(b"COPY"))
                        && prev.eq_ignore_ascii_case(b"FROM")
                        && last.eq_ignore_ascii_case(b"STDIN");
                    first = None;
                    prev.clear();
                    last.clear();
                    i += 1;
                    if enter_copy {
                        while i < n && sql[i] != b'\n' {
                            if !sql[i].is_ascii_whitespace() {
                                return Err("import refused: the file contains a psql command. Import plain SQL.".into());
                            }
                            i += 1;
                        }
                        while i < n {
                            let start = i;
                            while i < n && sql[i] != b'\n' {
                                i += 1;
                            }
                            let mut line = &sql[start..i];
                            if line.last() == Some(&b'\r') {
                                line = &line[..line.len() - 1];
                            }
                            if i < n {
                                i += 1;
                            }
                            if line == b"\\." {
                                break;
                            }
                        }
                    }
                    continue;
                }
                if c.is_ascii_whitespace() {
                    finish_word(&mut word, &mut in_word, &mut first, &mut prev, &mut last);
                } else {
                    in_word = true;
                    word.push(c);
                }
                i += 1;
            }
        }
    }
    Ok(drop)
}

/// Blanks out the ranges `scan_dump` returned (spaces; line breaks stay).
fn blank(sql: &mut [u8], ranges: &[std::ops::Range<usize>]) {
    for r in ranges {
        sql[r.clone()].fill(b' ');
    }
}

fn finish_word(word: &mut Vec<u8>, in_word: &mut bool, first: &mut Option<Vec<u8>>, prev: &mut Vec<u8>, last: &mut Vec<u8>) {
    if *in_word {
        if first.is_none() {
            *first = Some(std::mem::take(word));
        } else {
            *prev = std::mem::take(last);
            *last = std::mem::take(word);
        }
        *in_word = false;
    }
}

/// `$tag$` or `$$` starting at the byte after the opening `$`. Returns the tag
/// without the dollar signs.
fn dollar_tag(after: &[u8]) -> Option<Vec<u8>> {
    let end = after.iter().position(|&c| c == b'$')?;
    let tag = &after[..end];
    if tag.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_') {
        Some(tag.to_vec())
    } else {
        None
    }
}

fn random_hex(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    if let Ok(mut f) = fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut b);
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Run SQL as the postgres superuser in database `dbname`; output is `|`-separated.
pub fn sql_in(host: &dyn Host, dbname: &str, q: &str) -> R<String> {
    let o = host
        .run_io(
            Prog::Setpriv,
            &["--reuid=postgres", "--regid=postgres", "--init-groups", "--no-new-privs", PSQL, "-X", "-A", "-t", "-v", "ON_ERROR_STOP=1", "-d", dbname],
            Input::Text(q),
            None,
        )
        .map_err(io("psql"))?;
    if !o.ok {
        return Err(format!("PostgreSQL: {}", first_line(&o.stderr)));
    }
    Ok(o.stdout)
}

pub fn sql(host: &dyn Host, q: &str) -> R<String> {
    sql_in(host, "postgres", q)
}

/// The systemd units of the database clusters (`postgresql@16-main.service`),
/// from /etc/postgresql/<version>/<cluster>/. On Ubuntu `postgresql.service`
/// only groups them: it says "active" even when every cluster is down.
pub fn cluster_units(pg_conf: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(versions) = fs::read_dir(pg_conf) else { return out };
    for v in versions.flatten() {
        let ver = v.file_name().to_string_lossy().into_owned();
        if ver.is_empty() || ver.len() > 8 || !ver.chars().all(|c| c.is_ascii_digit() || c == '.') {
            continue;
        }
        let Ok(clusters) = fs::read_dir(v.path()) else { continue };
        for c in clusters.flatten() {
            let name = c.file_name().to_string_lossy().into_owned();
            let ok = !name.is_empty() && name.len() <= 32 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            if ok && c.path().join("postgresql.conf").is_file() {
                out.push(format!("postgresql@{ver}-{name}.service"));
            }
        }
    }
    out.sort();
    out
}

/// Wait up to ~6 s for PostgreSQL to answer.
fn wait_running(host: &dyn Host) -> bool {
    for i in 0..12 {
        if sql(host, "SELECT 1;").is_ok() {
            return true;
        }
        if i < 11 {
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }
    false
}

/// Why the clusters did not start, from their journal: PostgreSQL's own
/// LOG/FATAL lines first (they name the setting or file), without timestamps.
fn start_failure(host: &dyn Host, units: &[String]) -> String {
    let mut args: Vec<&str> = Vec::new();
    for u in units {
        args.extend(["-u", u.as_str()]);
    }
    args.extend(["-n", "30", "--no-pager", "--quiet", "-o", "cat"]);
    let log = host.run(Prog::Journalctl, &args).map(|o| o.stdout).unwrap_or_default();
    match failure_reason(&log) {
        Some(why) => format!("PostgreSQL did not start: {why}"),
        None => "PostgreSQL did not start. See: sudo journalctl -u 'postgresql@*' -n 30".into(),
    }
}

/// The reason in a cluster's journal: the last start attempt's LOG/FATAL
/// lines, or else its last lines.
pub fn failure_reason(log: &str) -> Option<String> {
    let lines: Vec<&str> = log.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    // the last attempt starts after the last "Starting ..." line
    let from = lines.iter().rposition(|l| l.starts_with("Starting ")).map(|i| i + 1).unwrap_or(0);
    let last = &lines[from..];
    let strip = |l: &&str| -> String {
        // "2026-12-10 01:15:42.841 GMT [11957] LOG:  text" -> "text"
        let l = *l;
        match l.find("] ") {
            Some(i) if l.starts_with(|c: char| c.is_ascii_digit()) => l[i + 2..].trim_start_matches("LOG:").trim().to_string(),
            _ => l.to_string(),
        }
    };
    let key: Vec<String> = last.iter().filter(|l| l.contains("LOG:") || l.contains("FATAL:") || l.contains("ERROR:")).map(strip).collect();
    let pick = if key.is_empty() { last.iter().rev().take(4).rev().map(strip).collect() } else { key };
    if pick.is_empty() {
        return None;
    }
    Some(pick.join(" | ").chars().take(500).collect())
}

/// Start, stop or restart the real database clusters (not only the
/// `postgresql.service` umbrella), and check that it answers after a start.
pub fn control(host: &dyn Host, paths: &Paths, action: nanopanel_core::system::ServiceAction) -> R<String> {
    use nanopanel_core::system::ServiceAction as A;
    let units = cluster_units(&paths.pg_conf);
    if units.is_empty() {
        return Err("PostgreSQL is not installed (no cluster under /etc/postgresql).".into());
    }
    let run = |args: &[&str]| -> R<()> {
        let o = host.run(Prog::Systemctl, args).map_err(io("systemctl"))?;
        if o.ok { Ok(()) } else { Err(first_line(&o.stderr)) }
    };
    let units_s: Vec<&str> = units.iter().map(String::as_str).collect();
    match action {
        A::Stop => {
            let mut args = vec!["stop"];
            args.extend(&units_s);
            run(&args).map_err(|e| format!("stopping PostgreSQL failed: {e}"))?;
            let _ = run(&["disable", "--now", "postgresql.service"]);
            return Ok("PostgreSQL stopped.".into());
        }
        A::Start => {
            let _ = run(&["enable", "--now", "postgresql.service"]);
            let mut args = vec!["start"];
            args.extend(&units_s);
            let _ = run(&args);
        }
        A::Restart | A::Reload => {
            let mut args = vec![if action == A::Reload { "reload" } else { "restart" }];
            args.extend(&units_s);
            let _ = run(&args);
        }
    }
    if !wait_running(host) {
        return Err(start_failure(host, &units));
    }
    Ok(match action {
        A::Start => "PostgreSQL started.",
        A::Reload => "PostgreSQL reloaded.",
        _ => "PostgreSQL restarted.",
    }
    .into())
}

fn installed() -> bool {
    fs::read_dir(PG_LIB).map(|d| d.flatten().any(|e| e.path().join("bin/postgres").exists())).unwrap_or(false)
}

pub fn server_status(host: &dyn Host, _paths: &Paths) -> DbServer {
    match sql(host, "SHOW server_version;") {
        Ok(v) => DbServer { installed: true, running: true, version: Some(v.trim().to_string()), versions: vec![] },
        Err(_) => {
            let installed = installed() || !cluster_units(&_paths.pg_conf).is_empty();
            // the version choice only matters before the install
            DbServer { installed, running: false, version: None, versions: if installed { vec![] } else { crate::pkg::pg_versions(_paths) } }
        }
    }
}

pub(crate) fn require_running(host: &dyn Host, paths: &Paths) -> R<()> {
    let s = server_status(host, paths);
    if !s.installed {
        return Err("PostgreSQL is not installed. Install it on the Services page.".into());
    }
    if !s.running {
        return Err("PostgreSQL is not running. Run: sudo systemctl start postgresql".into());
    }
    Ok(())
}

pub fn install(host: &dyn Host, paths: &Paths) -> R<String> {
    if server_status(host, paths).running {
        return Ok("PostgreSQL is already installed and running.".into());
    }
    crate::pkg::update(host, paths)?;
    crate::pkg::install(host, &["postgresql", "postgresql-client"], "PostgreSQL")?;
    finish_install(host, paths)?;
    Ok("PostgreSQL is installed, listens on 127.0.0.1 only, and is tuned for this server's RAM.".into())
}

/// Install one major version: the release's own one as above, a newer one
/// from the PostgreSQL apt repository (pinned to that version's packages).
/// Only while no PostgreSQL is installed: one server version at a time.
pub fn install_version(host: &dyn Host, paths: &Paths, version: u32) -> R<String> {
    install_version_with(host, paths, version, Path::new(crate::pkg::PGDG_KEY))
}

fn install_version_with(host: &dyn Host, paths: &Paths, version: u32, key: &Path) -> R<String> {
    let s = server_status(host, paths);
    if s.installed {
        return Err("PostgreSQL is already installed. One PostgreSQL server version runs at a time; remove it on the Services page first to install another.".into());
    }
    let offered = crate::pkg::pg_versions(paths);
    if !offered.contains(&version) {
        return Err(format!("PostgreSQL {version} cannot be installed here. Versions for this system: {}", offered.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")));
    }
    if offered.first() == Some(&version) {
        return install(host, paths);
    }
    crate::pkg::update(host, paths)?;
    // Ubuntu's postgresql-common brings the repository's signing key
    crate::pkg::install(host, &["postgresql-common"], "PostgreSQL")?;
    with_pgdg_repo(host, paths, key, version, &[&format!("postgresql-{version}"), &format!("postgresql-client-{version}")], &format!("PostgreSQL {version}"))?;
    finish_install(host, paths)?;
    Ok(format!("PostgreSQL {version} is installed from the PostgreSQL apt repository, listens on 127.0.0.1 only, and is tuned for this server's RAM."))
}

/// Newer major versions already on the server, from the PostgreSQL repository
/// (they keep getting updates when the pin is written again).
fn pgdg_installed(paths: &Paths) -> Vec<u32> {
    let own = crate::pkg::codename(paths).ok().and_then(|c| crate::pkg::distro_pg_major(&c));
    let mut v: Vec<u32> = fs::read_dir(PG_LIB)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str().and_then(|v| v.parse::<u32>().ok()))
        .filter(|m| Some(*m) != own)
        .collect();
    v.sort_unstable();
    v
}

/// Write the PostgreSQL repository (allowing `major` and the newer versions
/// already installed), then install `pkgs`. On a failure the repository
/// goes again, so later installs cannot break on it.
fn with_pgdg_repo(host: &dyn Host, paths: &Paths, key: &Path, major: u32, pkgs: &[&str], what: &str) -> R<()> {
    if !key.is_file() {
        return Err(format!("the PostgreSQL repository key ({}) is missing; reinstall the postgresql-common package", key.display()));
    }
    let codename = crate::pkg::codename(paths)?;
    let mut majors = pgdg_installed(paths);
    if !majors.contains(&major) {
        majors.push(major);
    }
    majors.sort_unstable();
    let (source, pin) = crate::pkg::pgdg_files(paths);
    let (old_source, old_pin) = (fs::read_to_string(&source).ok(), fs::read_to_string(&pin).ok());
    for p in [&source, &pin] {
        if let Some(d) = p.parent() {
            fs::create_dir_all(d).map_err(io("apt folder"))?;
        }
    }
    sites::write_atomic(&pin, &crate::pkg::pgdg_pin(&majors), 0o644)?;
    sites::write_atomic(&source, &crate::pkg::pgdg_source(&codename), 0o644)?;
    let r = crate::pkg::update(host, paths).and_then(|_| crate::pkg::install(host, pkgs, what));
    if let Err(e) = r {
        // back to how it was (no repository, or the one from before)
        for (p, old) in [(&source, old_source), (&pin, old_pin)] {
            match old {
                Some(t) => {
                    let _ = sites::write_atomic(p, &t, 0o644);
                }
                None => {
                    let _ = fs::remove_file(p);
                }
            }
        }
        let _ = crate::pkg::update(host, paths);
        return Err(e);
    }
    Ok(())
}

/// After the packages: our settings, enabled, started and checked.
fn finish_install(host: &dyn Host, paths: &Paths) -> R<()> {
    // every installed major version gets the same settings: local only, sized to the RAM
    let conf = crate::pgsettings::install_conf(paths);
    let mut n = 0;
    if let Ok(rd) = fs::read_dir(&paths.pg_conf) {
        for e in rd.flatten() {
            let conf_d = e.path().join("main/conf.d");
            if conf_d.is_dir() {
                sites::write_atomic(&conf_d.join("90-nanopanel.conf"), &conf, 0o644)?;
                n += 1;
            }
        }
    }
    if n == 0 {
        return Err("PostgreSQL was installed but its settings folder was not found.".into());
    }
    let o = host.run(Prog::Systemctl, &["enable", "postgresql.service"]).map_err(io("systemctl"))?;
    if !o.ok {
        return Err(format!("enable postgresql failed: {}", first_line(&o.stderr)));
    }
    // the umbrella unit "succeeds" even when a cluster fails: start and check the clusters
    control(host, paths, nanopanel_core::system::ServiceAction::Restart)?;
    Ok(())
}

/// Before a statement with a password: it must not end up in the slow query log.
const NO_LOG: &str = "SET log_min_duration_statement = -1;\nSET log_min_error_statement = panic;\n";

pub fn create(host: &dyn Host, paths: &Paths, name: &str, password: &str) -> R<String> {
    check(name)?;
    db::db_password(password).map_err(|e| e.to_string())?;
    require_running(host, paths)?;
    let exists = sql(host, &format!("SELECT count(*) FROM pg_database WHERE datname = {} UNION ALL SELECT count(*) FROM pg_roles WHERE rolname = {};", lit(name), lit(name)))?;
    if exists.lines().any(|l| l.trim() != "0") {
        return Err(format!("database or user {name} already exists"));
    }
    let r = sql(host, &format!("{NO_LOG}CREATE ROLE {u} LOGIN PASSWORD {p} CONNECTION LIMIT {n};", u = ident(name), p = lit(password), n = crate::pgsettings::db_limit(paths))).and_then(|_| {
        sql(host, &format!("CREATE DATABASE {d} OWNER {u} ENCODING 'UTF8' TEMPLATE template0;\nREVOKE ALL ON DATABASE {d} FROM PUBLIC;", d = ident(name), u = ident(name)))
    });
    r.inspect_err(|_| {
        let _ = sql(host, &format!("DROP DATABASE IF EXISTS {}; DROP ROLE IF EXISTS {};", ident(name), ident(name)));
    })?;
    Ok(format!("Database {name} created. User {name} can use only this database."))
}

pub fn set_password(host: &dyn Host, paths: &Paths, name: &str, password: &str) -> R<String> {
    check(name)?;
    db::db_password(password).map_err(|e| e.to_string())?;
    require_running(host, paths)?;
    sql(host, &format!("{NO_LOG}ALTER ROLE {} PASSWORD {};", ident(name), lit(password)))?;
    Ok("Password changed. Update it in your app's settings too.".into())
}

pub fn list(host: &dyn Host) -> R<Vec<DbInfo>> {
    let out = sql(host, "SELECT datname, pg_database_size(datname) FROM pg_database WHERE datname LIKE 'sa\\_%' ORDER BY datname;");
    let Ok(out) = out else { return Ok(vec![]) };
    let mut v = Vec::new();
    for l in out.lines() {
        let f: Vec<&str> = l.split('|').collect();
        let Some(name) = f.first() else { continue };
        if check(name).is_err() {
            continue;
        }
        let tables = sql_in(host, name, "SELECT count(*) FROM pg_stat_user_tables;").ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0);
        v.push(DbInfo { name: name.to_string(), size_bytes: f.get(1).and_then(|s| s.parse().ok()).unwrap_or(0), tables });
    }
    Ok(v)
}

pub fn tables(host: &dyn Host, paths: &Paths, name: &str) -> R<Vec<TableInfo>> {
    check(name)?;
    require_running(host, paths)?;
    let out = sql_in(
        host,
        name,
        "SELECT relname, n_live_tup, pg_total_relation_size(relid), 'PostgreSQL' FROM pg_stat_user_tables ORDER BY relname LIMIT 2000;",
    )?;
    Ok(out
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('|').collect();
            Some(TableInfo { name: f.first()?.to_string(), rows: f.get(1)?.parse().unwrap_or(0), size_bytes: f.get(2)?.parse().unwrap_or(0), engine: f.get(3).unwrap_or(&"").to_string() })
        })
        .collect())
}

/// pg_dump into `out_gz` (.sql.gz), plain SQL without owners so it loads into any role.
fn dump(host: &dyn Host, name: &str, out_gz: &Path) -> R<u64> {
    let raw = out_gz.with_extension("");
    let o = host
        .run_io(
            Prog::Setpriv,
            &["--reuid=postgres", "--regid=postgres", "--init-groups", "--no-new-privs", PG_DUMP, "--no-owner", "--no-privileges", "-d", name],
            Input::None,
            Some(&raw),
        )
        .map_err(io("pg_dump"))?;
    if !o.ok {
        let _ = fs::remove_file(&raw);
        return Err(format!("dump failed: {}", first_line(&o.stderr)));
    }
    let _ = fs::set_permissions(&raw, fs::Permissions::from_mode(0o600));
    let _ = fs::remove_file(out_gz);
    let raw_s = raw.to_string_lossy().into_owned();
    let o = host.run(Prog::Gzip, &["-f", "-6", &raw_s]).map_err(io("gzip"))?;
    if !o.ok {
        let _ = fs::remove_file(&raw);
        return Err(format!("compress failed: {}", first_line(&o.stderr)));
    }
    Ok(fs::metadata(out_gz).map(|m| m.len()).unwrap_or(0))
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn backup_dump(host: &dyn Host, paths: &Paths, name: &str, reason: &str) -> R<PathBuf> {
    let dir = paths.backups.join(db::STANDALONE);
    fs::create_dir_all(&dir).map_err(io("backup dir"))?;
    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    let f = dir.join(format!("db-{name}-{}-{reason}.sql.gz", sites::stamp(now())));
    dump(host, name, &f)?;
    Ok(f)
}

/// Every database and role (`pg_dumpall`), gzipped under the backups
/// folder, before PostgreSQL is removed. PostgreSQL must be running.
pub fn dump_everything(host: &dyn Host, paths: &Paths) -> R<PathBuf> {
    require_running(host, paths)?;
    let dir = paths.backups.join("postgresql");
    fs::create_dir_all(&dir).map_err(io("backup dir"))?;
    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    let out_gz = dir.join(format!("all-{}-preuninstall.sql.gz", sites::stamp(now())));
    let raw = out_gz.with_extension("");
    fs::OpenOptions::new().create(true).write(true).truncate(true).mode(0o600).open(&raw).map_err(io("backup file"))?;
    let o = host
        .run_io(Prog::Setpriv, &["--reuid=postgres", "--regid=postgres", "--init-groups", "--no-new-privs", "/usr/bin/pg_dumpall"], Input::None, Some(&raw))
        .map_err(io("pg_dumpall"))?;
    if !o.ok {
        let _ = fs::remove_file(&raw);
        return Err(format!("the backup of all PostgreSQL databases failed, so nothing was removed: {}", first_line(&o.stderr)));
    }
    let raw_s = raw.to_string_lossy().into_owned();
    let o = host.run(Prog::Gzip, &["-f", "-6", &raw_s]).map_err(io("gzip"))?;
    if !o.ok {
        let _ = fs::remove_file(&raw);
        return Err(format!("compressing the PostgreSQL backup failed, so nothing was removed: {}", first_line(&o.stderr)));
    }
    Ok(out_gz)
}

pub fn drop(host: &dyn Host, paths: &Paths, name: &str) -> R<String> {
    check(name)?;
    require_running(host, paths)?;
    sql(host, &format!("DROP DATABASE IF EXISTS {} WITH (FORCE);\nDROP ROLE IF EXISTS {};", ident(name), ident(name)))?;
    // nothing of it stays on the server: its earlier dumps go too
    sites::remove_prefixed(&paths.backups.join(db::STANDALONE), &format!("db-{name}-"));
    Ok(format!("Database {name} was deleted from the server, with its dumps."))
}

pub fn export(host: &dyn Host, paths: &Paths, name: &str) -> R<(String, u64)> {
    check(name)?;
    require_running(host, paths)?;
    let meta = fs::metadata(&paths.uploads).map_err(io("uploads folder"))?;
    let file = format!("export-{}.sql.gz", random_hex(16));
    let out = paths.uploads.join(&file);
    let size = dump(host, name, &out)?;
    host.chown(&out, meta.uid(), meta.gid()).map_err(io("chown"))?;
    Ok((file, size))
}

/// Major version of the newest pg_restore under /usr/lib/postgresql (0: none).
pub fn restore_tools_major() -> u32 {
    fs::read_dir(PG_LIB)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str().and_then(|v| v.parse::<u32>().ok()))
        .filter(|v| Path::new(PG_LIB).join(v.to_string()).join("bin/pg_restore").is_file())
        .max()
        .unwrap_or(0)
}

/// Adds the PostgreSQL apt repository, pinned to the client tools only, and
/// installs postgresql-client-18: its pg_restore reads dumps of PostgreSQL
/// 17 and 18 too. A repository that does not work is removed again.
pub fn install_newer_client(host: &dyn Host, paths: &Paths) -> R<String> {
    install_client_with(host, paths, Path::new(crate::pkg::PGDG_KEY), restore_tools_major())
}

fn install_client_with(host: &dyn Host, paths: &Paths, key: &Path, have: u32) -> R<String> {
    let want = nanopanel_core::pgsettings::NEWER_CLIENT_MAJOR;
    if !server_status(host, paths).installed {
        return Err("PostgreSQL is not installed. Install it on the Services page first.".into());
    }
    if have >= want {
        return Ok(format!("The PostgreSQL {want} client tools are already installed."));
    }
    with_pgdg_repo(host, paths, key, want, &[&format!("postgresql-client-{want}")], &format!("the PostgreSQL {want} client tools"))?;
    Ok(format!(
        "The PostgreSQL {want} client tools are installed. Dumps made by PostgreSQL {want} or older can be imported now. The PostgreSQL server itself was not changed."
    ))
}

/// The newest pg_restore on the server: a newer PostgreSQL client (from the
/// PostgreSQL apt repository) reads dumps of newer servers too.
fn pg_restore_path() -> String {
    let newest = Some(restore_tools_major()).filter(|v| *v > 0);
    match newest {
        Some(v) => format!("{PG_LIB}/{v}/bin/pg_restore"),
        None => "/usr/bin/pg_restore".into(),
    }
}

/// A custom-format archive into plain SQL, by pg_restore as `nobody` (it reads
/// the file; nothing connects to a database). Owners and grants are left out:
/// the database's own role owns what it imports.
fn archive_to_sql(host: &dyn Host, archive: &Path, out: &Path, version: Option<(u8, u8)>) -> R<()> {
    fs::set_permissions(archive, fs::Permissions::from_mode(0o644)).map_err(io("dump file"))?;
    let pg_restore = pg_restore_path();
    let archive_s = archive.to_string_lossy().into_owned();
    let o = host
        .run_io(
            Prog::Setpriv,
            &["--reuid=nobody", "--regid=nogroup", "--clear-groups", "--no-new-privs", &pg_restore, "--no-owner", "--no-privileges", "-f", "-", &archive_s],
            Input::None,
            Some(out),
        )
        .map_err(io("pg_restore"))?;
    if o.ok {
        return Ok(());
    }
    if o.stderr.contains("unsupported version") {
        let made = version.map(|(a, b)| format!(" (archive format {a}.{b})")).unwrap_or_default();
        return Err(format!(
            "import refused: this dump was made by a newer PostgreSQL{made} than this server's tools can read. Install the newer client tools on the PostgreSQL page (Status and settings), or make the dump again as plain SQL (pg_dump --format=plain --no-owner --no-privileges)."
        ));
    }
    Err(format!("not a valid PostgreSQL dump: {}", first_line(&o.stderr)))
}

pub fn import(host: &dyn Host, paths: &Paths, name: &str, password: &str, upload: &str) -> R<String> {
    check(name)?;
    db::db_password(password).map_err(|e| e.to_string())?;
    if upload.len() != 64 || !upload.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()) {
        return Err("invalid upload id".into());
    }
    require_running(host, paths)?;
    let src = paths.uploads.join(format!("{upload}.import"));
    let result = (|| -> R<String> {
        let mut f = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&src).map_err(|_| "upload not found".to_string())?;
        if !f.metadata().map(|m| m.is_file()).unwrap_or(false) {
            return Err("upload not found".into());
        }
        let mut magic = [0u8; 2];
        let n = f.read(&mut magic).unwrap_or(0);
        let saved = backup_dump(host, paths, name, "preimport")?;

        // `nobody` runs the import: it may enter this folder (random name, not listable) and read the files in it
        let work = std::env::temp_dir().join(format!("np-pgimport-{}", random_hex(12)));
        fs::create_dir(&work).map_err(io("work dir"))?;
        fs::set_permissions(&work, fs::Permissions::from_mode(0o711)).map_err(io("work dir"))?;
        let r = (|| -> R<String> {
            let raw = work.join("upload.dump");
            if n == 2 && magic == [0x1f, 0x8b] {
                let o = host.run_io(Prog::Gzip, &["-dc"], Input::File(&src), Some(&raw)).map_err(io("gzip"))?;
                if !o.ok {
                    return Err(format!("not a valid .sql.gz file: {}", first_line(&o.stderr)));
                }
            } else {
                fs::copy(&src, &raw).map_err(io("copy"))?;
            }
            let sql_file = work.join("import.sql");
            let mut head = [0u8; 7];
            let got = fs::File::open(&raw).and_then(|mut f| f.read(&mut head)).unwrap_or(0);
            if got >= 5 && head.starts_with(b"PGDMP") {
                // a custom-format dump (pg_dump -Fc): pg_restore turns it into SQL, which gets the same checks
                archive_to_sql(host, &raw, &sql_file, (got == 7).then_some((head[5], head[6])))?;
                let _ = fs::remove_file(&raw);
            } else {
                fs::rename(&raw, &sql_file).map_err(io("sql file"))?;
            }
            fs::set_permissions(&sql_file, fs::Permissions::from_mode(0o644)).map_err(io("sql file"))?;
            let mut bytes = fs::read(&sql_file).map_err(io("read sql"))?;
            let left_out = scan_dump(&bytes)?;
            if !left_out.is_empty() {
                blank(&mut bytes, &left_out);
                fs::write(&sql_file, &bytes).map_err(io("sql file"))?;
            }
            std::mem::drop(bytes);
            // the password goes in a file only `nobody` can read, never on the command line
            let pgpass = work.join("pgpass");
            sites::write_atomic(&pgpass, &format!("127.0.0.1:5432:{name}:{name}:{password}\n"), 0o600)?;
            let (uid, gid) = host.user_ids("nobody").ok_or("user nobody not found")?;
            host.chown(&pgpass, uid, gid).map_err(io("chown"))?;
            // a large import takes longer than the statement timeout of the settings page
            let conninfo = format!("host=127.0.0.1 port=5432 dbname={name} user={name} passfile={} options=-cstatement_timeout=0", pgpass.display());
            let file_arg = sql_file.to_string_lossy().into_owned();
            let o = host
                .run_io(
                    Prog::Setpriv,
                    &["--reuid=nobody", "--regid=nogroup", "--clear-groups", "--no-new-privs", PSQL, "-X", "-q", "-1", "-v", "ON_ERROR_STOP=1", "-f", &file_arg, &conninfo],
                    Input::None,
                    None,
                )
                .map_err(io("psql"))?;
            if !o.ok {
                return Err(format!("import failed: {}. Nothing was changed; the dump from before is {}", first_line(&o.stderr), saved.display()));
            }
            Ok(format!("Imported into {name}. A dump from before the import was saved to {}.", saved.display()))
        })();
        let _ = fs::remove_dir_all(&work);
        r
    })();
    let _ = fs::remove_file(&src);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_reason_names_the_cause() {
        let log = "2026-12-10 01:15:30.831 GMT [11917] LOG:  could not open configuration file \"/x\": Permission denied\npg_ctl: could not start server\nStarting postgresql@16-main.service - PostgreSQL Cluster 16-main...\nError: /usr/lib/postgresql/16/bin/pg_ctl start exited with status 1:\n2026-12-10 01:15:42.841 GMT [11957] LOG:  could not open configuration file \"/etc/postgresql/16/main/conf.d/90-nanopanel.conf\": Permission denied\n2026-12-10 01:15:42.842 GMT [11957] FATAL:  configuration file \"/etc/postgresql/16/main/postgresql.conf\" contains errors\npg_ctl: could not start server\nFailed to start postgresql@16-main.service - PostgreSQL Cluster 16-main.\n";
        let r = failure_reason(log).unwrap();
        assert!(r.starts_with("could not open configuration file \"/etc/postgresql/16/main/conf.d/90-nanopanel.conf\": Permission denied"), "{r}");
        assert!(r.contains("FATAL:  configuration file"), "{r}");
        assert_eq!(r.matches("Permission denied").count(), 1, "only the last attempt: {r}");
        assert_eq!(failure_reason(""), None);
        assert_eq!(failure_reason("a\nb\n").unwrap(), "a | b");
    }

    #[test]
    fn literals_and_names() {
        assert_eq!(lit("a'b"), "'a''b'");
        assert_eq!(lit("a\\b"), "'a\\b'");
        let ok = format!("sa_{}", "a".repeat(60));
        assert_eq!(ok.len(), 63);
        assert!(check(&ok).is_ok());
        assert!(check(&format!("sa_{}", "a".repeat(61))).is_err());
    }

    #[test]
    fn import_refuses_psql_commands() {
        let no = |s: &str| assert!(reject_client_commands(s.as_bytes()).is_err(), "{s:?}");
        let yes = |s: &str| assert!(reject_client_commands(s.as_bytes()).is_ok(), "{s:?}");
        no("\\! touch /tmp/x\n");
        no("\\c postgres\nDROP TABLE posts;\n");
        no("\\copy posts TO '/tmp/x'\n");
        no("\\i /etc/passwd\n");
        no("SELECT 1; \\! id\n");
        no("SELECT 1 \\g\n");
        no("/*x*/ \\! id\n");
        yes("INSERT INTO posts VALUES (2, 'two');\n");
        yes("SELECT '\\! not a command';\n");
        yes("SELECT '\n\\! still a string\n';\n");
        yes("-- \\! comment\nSELECT 1;\n");
        yes("/* \\! comment */\nSELECT 1;\n");
        yes("CREATE FUNCTION f() RETURNS text LANGUAGE sql AS $$\n\\! echo hi\n$$;\n");
        yes("CREATE FUNCTION g() RETURNS text LANGUAGE sql AS $fn$\n\\c postgres\n$fn$;\n");
        yes("COPY public.posts (id, body) FROM stdin;\n1\tone\n\\! kept as data\n\\.\nALTER TABLE ONLY public.posts ADD CONSTRAINT posts_pkey PRIMARY KEY (id);\n");
        yes("copy t from stdin;\n\\.\n");
    }

    /// pg_restore reads a custom-format dump as `nobody`. Needs root and the
    /// PostgreSQL client tools; skipped without them.
    #[test]
    fn custom_format_dumps_go_through_pg_restore() {
        if unsafe { libc::getuid() } != 0 || !Path::new(&pg_restore_path()).is_file() {
            eprintln!("skipped: needs root and pg_restore");
            return;
        }
        let host = crate::testing::FakeHost::new(false);
        let dir = std::env::temp_dir().join(format!("np-pgimport-test-{}", random_hex(8)));
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o711)).unwrap();
        let (archive, out) = (dir.join("upload.dump"), dir.join("import.sql"));
        // the header of a PostgreSQL 18 dump (archive format 1.16)
        let mut pg18 = b"PGDMP\x01\x10\x00\x04\x08\x01\x01\x00\x34\x00\x00".to_vec();
        pg18.resize(4096, 0);
        fs::write(&archive, &pg18).unwrap();
        let newest = pg_restore_path().split('/').nth(4).and_then(|v| v.parse::<u32>().ok()).unwrap_or(16);
        let e = archive_to_sql(&host, &archive, &out, Some((1, 16)));
        if newest < 18 {
            let e = e.unwrap_err();
            assert!(e.contains("newer PostgreSQL (archive format 1.16)") && e.contains("--format=plain"), "{e}");
        }
        // not an archive at all
        fs::write(&archive, b"PGDMP not really a dump").unwrap();
        let e = archive_to_sql(&host, &archive, &out, None).unwrap_err();
        assert!(e.starts_with("not a valid PostgreSQL dump") || e.contains("newer PostgreSQL"), "{e}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn newer_client_tools_come_from_a_pinned_repository_that_is_removed_if_it_fails() {
        let dir = tempfile::tempdir().unwrap();
        let paths = crate::testing::temp_paths(dir.path(), false);
        std::fs::create_dir_all(&paths.etc).unwrap();
        std::fs::write(paths.etc.join("os-release"), "NAME=\"Ubuntu\"\nVERSION_CODENAME=noble\n").unwrap();
        let key = dir.path().join("pgdg.asc");
        let host = crate::testing::FakeHost::new(false);
        let (source, pin) = crate::pkg::pgdg_files(&paths);

        // PostgreSQL must be there first
        *host.pg_running.lock().unwrap() = Some(false);
        let e = install_client_with(&host, &paths, &key, 16).unwrap_err();
        assert!(e.contains("not installed") || e.contains("key"), "{e}");
        *host.pg_running.lock().unwrap() = Some(true);
        // without the key nothing is written
        let e = install_client_with(&host, &paths, &key, 16).unwrap_err();
        assert!(e.contains("key"), "{e}");
        assert!(!source.exists() && !pin.exists());
        std::fs::write(&key, "key").unwrap();

        // apt cannot install it: the repository goes again
        *host.apt_fails_on.lock().unwrap() = Some("postgresql-client-18".into());
        let e = install_client_with(&host, &paths, &key, 16).unwrap_err();
        assert!(e.contains("client tools") && e.contains("Unable to locate"), "{e}");
        assert!(!source.exists() && !pin.exists(), "a failed repository is removed");

        // it works: source for this release, pin that blocks the server packages
        *host.apt_fails_on.lock().unwrap() = None;
        host.calls.lock().unwrap().clear();
        let m = install_client_with(&host, &paths, &key, 16).unwrap();
        assert!(m.contains("PostgreSQL 18 client tools are installed") && m.contains("server itself was not changed"), "{m}");
        let s = std::fs::read_to_string(&source).unwrap();
        assert!(s.contains("Suites: noble-pgdg") && s.contains("URIs: https://apt.postgresql.org/pub/repos/apt") && s.contains(&format!("Signed-By: {}", crate::pkg::PGDG_KEY)), "{s}");
        let p = std::fs::read_to_string(&pin).unwrap();
        assert!(p.contains("Package: *\nPin: origin apt.postgresql.org\nPin-Priority: -1"), "{p}");
        // only version 18 may come from it: never the release's own 16, never the `postgresql` package
        assert!(p.contains("Package: postgresql-18 postgresql-client-18 libpq5 ") && !p.contains("-16") && !p.contains("Package: postgresql\n"), "{p}");
        assert_eq!(std::fs::metadata(&pin).unwrap().permissions().mode() & 0o777, 0o644);
        let calls = host.calls.lock().unwrap().join("\n");
        assert!(calls.contains("update") && calls.contains("postgresql-client-18"), "{calls}");

        // already there: nothing to do
        assert!(install_client_with(&host, &paths, &key, 18).unwrap().contains("already installed"));
    }

    #[test]
    fn a_chosen_version_comes_from_the_right_place_and_only_once() {
        let dir = tempfile::tempdir().unwrap();
        let paths = crate::testing::temp_paths(dir.path(), false);
        std::fs::create_dir_all(&paths.etc).unwrap();
        let os = |c: &str| std::fs::write(paths.etc.join("os-release"), format!("VERSION_CODENAME={c}\n")).unwrap();
        let key = dir.path().join("pgdg.asc");
        std::fs::write(&key, "key").unwrap();
        let host = crate::testing::FakeHost::new(false);
        let (source, pin) = crate::pkg::pgdg_files(&paths);

        // the choice: the release's own version first, then the newer ones
        os("trixie");
        assert_eq!(crate::pkg::pg_versions(&paths), [17, 18]);
        os("plucky");
        assert!(crate::pkg::pg_versions(&paths).is_empty());
        os("noble");
        assert_eq!(crate::pkg::pg_versions(&paths), [16, 17, 18]);

        // one server version at a time
        *host.pg_running.lock().unwrap() = Some(true);
        let e = install_version_with(&host, &paths, 17, &key).unwrap_err();
        assert!(e.contains("already installed"), "{e}");
        *host.pg_running.lock().unwrap() = Some(false);
        assert!(server_status(&host, &paths).versions == [16, 17, 18], "offered while nothing is installed");
        let e = install_version_with(&host, &paths, 15, &key).unwrap_err();
        assert!(e.contains("16, 17, 18"), "{e}");

        // apt fails: nothing of the repository stays
        *host.apt_fails_on.lock().unwrap() = Some("postgresql-17".into());
        let e = install_version_with(&host, &paths, 17, &key).unwrap_err();
        assert!(e.contains("PostgreSQL 17") && !source.exists() && !pin.exists(), "{e}");

        // the packages go in: repository pinned to 17 only, then the usual settings step
        *host.apt_fails_on.lock().unwrap() = None;
        host.calls.lock().unwrap().clear();
        let e = install_version_with(&host, &paths, 17, &key).unwrap_err();
        assert!(e.contains("settings folder was not found"), "the fake apt makes no cluster: {e}");
        let calls = host.calls.lock().unwrap().join("\n");
        assert!(calls.contains("postgresql-common") && calls.contains("postgresql-17") && calls.contains("postgresql-client-17"), "{calls}");
        assert!(!calls.contains("install -y -q postgresql postgresql-client"), "{calls}");
        let p = std::fs::read_to_string(&pin).unwrap();
        assert!(p.contains("Package: postgresql-17 postgresql-client-17 libpq5") && !p.contains("-16") && !p.contains("-18"), "{p}");
        assert!(std::fs::read_to_string(&source).unwrap().contains("Suites: noble-pgdg"));
    }

    #[test]
    fn release_codename_is_checked() {
        let dir = tempfile::tempdir().unwrap();
        let paths = crate::testing::temp_paths(dir.path(), false);
        std::fs::create_dir_all(&paths.etc).unwrap();
        for (text, ok) in [("VERSION_CODENAME=noble\n", Some("noble")), ("VERSION_CODENAME=\"trixie\"\n", Some("trixie")), ("VERSION_CODENAME=no ble\n", None), ("VERSION_CODENAME=../x\n", None), ("NAME=x\n", None)] {
            std::fs::write(paths.etc.join("os-release"), text).unwrap();
            assert_eq!(crate::pkg::codename(&paths).ok().as_deref(), ok, "{text}");
        }
    }

    fn cleaned(s: &str) -> String {
        let mut b = s.as_bytes().to_vec();
        let r = scan_dump(&b).unwrap();
        blank(&mut b, &r);
        String::from_utf8(b).unwrap()
    }

    #[test]
    fn dumps_of_newer_pg_dump_import_without_their_extras() {
        // pg_dump 17.6+/18 plain output: \restrict wrapper, transaction_timeout, owners
        let key = "Hf0dAbc123XyZ";
        let dump = format!(
            "--\n-- PostgreSQL database dump\n--\n\\restrict {key}\r\nSET statement_timeout = 0;\nSET transaction_timeout = 0;\nCREATE SCHEMA drizzle;\nALTER SCHEMA drizzle OWNER TO orderpanelpro;\nCREATE TABLE public.posts (id integer, body text);\nALTER TABLE public.posts OWNER TO orderpanelpro;\nCOPY public.posts (id, body) FROM stdin;\n1\tALTER TABLE x OWNER TO y;\n2\t\\restrict {key}\n\\.\n\\unrestrict {key}\n"
        );
        let out = cleaned(&dump);
        assert_eq!(out.len(), dump.len(), "only blanked, nothing moved");
        for gone in ["\\restrict", "\\unrestrict", "transaction_timeout", "OWNER TO orderpanelpro"] {
            assert!(!out.lines().any(|l| l.starts_with(gone) || (l.starts_with("ALTER") && l.contains(gone))), "{gone} left in:\n{out}");
        }
        for kept in ["SET statement_timeout = 0;", "CREATE SCHEMA drizzle;", "CREATE TABLE public.posts", "1\tALTER TABLE x OWNER TO y;", &format!("2\t\\restrict {key}"), "\\."] {
            assert!(out.contains(kept), "{kept} missing:\n{out}");
        }
        // the dangerous commands stay refused, also next to a \restrict line
        let no = |s: &str| assert!(scan_dump(s.as_bytes()).is_err(), "{s:?}");
        no(&format!("\\restrict {key}\n\\! id\n"));
        no("\\restrict bad key\n");
        no("\\restrict\n");
        no(&format!("\\restrict {key};\n"));
        no(&format!("SELECT 1 \\restrict {key}\n"));
        no(&format!("\\restrict {}\n", "a".repeat(129)));
        // only whole lines at the start of a statement are left out
        let mid = "SELECT\nALTER TABLE x OWNER TO y;\n";
        assert_eq!(cleaned(mid), mid);
        let quoted = "SELECT '\nSET transaction_timeout = 0;\n';\n";
        assert_eq!(cleaned(quoted), quoted);
        let commented = "/*\nALTER TABLE x OWNER TO y;\n*/\n";
        assert_eq!(cleaned(commented), commented);
        let other = "ALTER TABLE x ADD COLUMN y int;\nSET transaction_timeout = 5;\n";
        assert_eq!(cleaned(other), other);
    }
}
