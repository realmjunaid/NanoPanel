//! MariaDB: install, databases and users per site, sizes, dumps, imports.
//!
//! The agent talks to MariaDB as root through the Unix socket
//! (`unix_socket` auth), with SQL on stdin, never on the command line.
//! Imports run as the database's own user, so a dump cannot touch other
//! databases. Every database of a site is named `<site>_<suffix>`.

use std::fs;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use nanopanel_core::db::{self, sql_str, DbInfo, DbServer, TableInfo};

use crate::host::{Host, Input, Prog};
use crate::sites::{self, Paths, R};

fn io<E: std::fmt::Display>(ctx: &str) -> impl FnOnce(E) -> String + '_ {
    move |e| format!("{ctx}: {e}")
}

fn first_line(s: &str) -> String {
    let lines: Vec<&str> = s.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("----")).collect();
    let pick = lines.iter().find(|l| l.contains("ERROR")).or(lines.first()).copied().unwrap_or("");
    pick.chars().take(300).collect()
}

const ROOT_ARGS: [&str; 5] = ["--protocol=socket", "--user=root", "--batch", "--skip-column-names", "--default-character-set=utf8mb4"];

/// Run SQL as root; returns tab-separated output.
pub fn sql(host: &dyn Host, q: &str) -> R<String> {
    let o = host.run_io(Prog::Mariadb, &ROOT_ARGS, Input::Text(q), None).map_err(io("mariadb"))?;
    if !o.ok {
        return Err(format!("MariaDB: {}", first_line(&o.stderr)));
    }
    Ok(o.stdout)
}

fn ident(name: &str) -> String {
    // names are validated to [a-z0-9_] before they get here
    format!("`{name}`")
}

/// The owner is a project that exists, or the standalone owner of databases made outside projects.
fn check_owner(paths: &Paths, site: &str) -> R<()> {
    db::owner(site).map_err(|e| e.to_string())?;
    if site != db::STANDALONE && !sites::load_specs(paths).iter().any(|s| s.name == site) {
        return Err("site not found".into());
    }
    Ok(())
}

fn check(paths: &Paths, site: &str, name: &str) -> R<()> {
    check_owner(paths, site)?;
    db::db_name(site, name).map_err(|e| e.to_string())
}

fn random_hex(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    if let Ok(mut f) = fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut b);
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn server_status(host: &dyn Host) -> DbServer {
    if !host.exists(Prog::Mariadb) {
        return DbServer { installed: false, running: false, version: None };
    }
    match sql(host, "SELECT VERSION();") {
        Ok(v) => DbServer { installed: true, running: true, version: Some(v.trim().to_string()) },
        Err(_) => DbServer { installed: true, running: false, version: None },
    }
}

pub(crate) fn require_running(host: &dyn Host) -> R<()> {
    let s = server_status(host);
    if !s.installed {
        return Err("MariaDB is not installed. Install it on the Databases page.".into());
    }
    if !s.running {
        return Err("MariaDB is not running. Run: sudo systemctl start mariadb".into());
    }
    Ok(())
}

/// innodb_buffer_pool_size from total RAM.
pub fn buffer_pool_mb(ram_mb: u64) -> u64 {
    match ram_mb {
        0..=1200 => 128,
        1201..=2500 => 256,
        2501..=5000 => 512,
        _ => 1024,
    }
}

fn ram_mb() -> u64 {
    fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|m| m.lines().find_map(|l| l.strip_prefix("MemTotal:").map(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().unwrap_or(0))))
        .unwrap_or(0)
        / 1024
}

pub fn install_mariadb(host: &dyn Host, paths: &Paths) -> R<String> {
    if server_status(host).running {
        return Ok("MariaDB is already installed and running.".into());
    }
    crate::pkg::update(host, paths)?;
    crate::pkg::install(host, &["mariadb-server", "mariadb-client"], "MariaDB")?;
    let conf = format!(
        "# Managed by NanoPanel\n[mysqld]\nbind-address = 127.0.0.1\nskip-name-resolve\ninnodb_buffer_pool_size = {}M\nmax_connections = 100\nperformance_schema = OFF\ncharacter-set-server = utf8mb4\ncollation-server = utf8mb4_unicode_ci\n",
        buffer_pool_mb(ram_mb())
    );
    sites::write_atomic(&paths.mariadb_conf.join("90-nanopanel.cnf"), &conf, 0o644)?;
    let o = host.run(Prog::Systemctl, &["enable", "mariadb.service"]).map_err(io("systemctl"))?;
    if !o.ok {
        return Err(format!("enable mariadb failed: {}", first_line(&o.stderr)));
    }
    let o = host.run(Prog::Systemctl, &["restart", "mariadb.service"]).map_err(io("systemctl"))?;
    if !o.ok {
        return Err(format!("starting MariaDB failed: {}", first_line(&o.stderr)));
    }
    Ok("MariaDB is installed, listens on 127.0.0.1 only, and is tuned for this server's RAM.".into())
}

pub fn create(host: &dyn Host, paths: &Paths, site: &str, name: &str, password: &str) -> R<String> {
    check(paths, site, name)?;
    db::db_password(password).map_err(|e| e.to_string())?;
    require_running(host)?;
    let exists = sql(host, &format!("SELECT COUNT(*) FROM information_schema.schemata WHERE schema_name = {};", sql_str(name)))?;
    if exists.trim() != "0" {
        return Err(format!("database {name} already exists"));
    }
    sql(
        host,
        &format!(
            "CREATE DATABASE {d} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;\n\
             CREATE USER {u}@'localhost' IDENTIFIED BY {p};\n\
             GRANT ALL PRIVILEGES ON {d}.* TO {u}@'localhost';\n\
             CREATE USER {u}@'127.0.0.1' IDENTIFIED BY {p};\n\
             GRANT ALL PRIVILEGES ON {d}.* TO {u}@'127.0.0.1';\n\
             FLUSH PRIVILEGES;",
            d = ident(name),
            u = sql_str(name),
            p = sql_str(password)
        ),
    )
    .inspect_err(|_| {
        let _ = sql(host, &format!("DROP DATABASE IF EXISTS {}; DROP USER IF EXISTS {u}@'localhost'; DROP USER IF EXISTS {u}@'127.0.0.1';", ident(name), u = sql_str(name)));
    })?;
    Ok(format!("Database {name} created. User {name} can use only this database."))
}

pub fn set_password(host: &dyn Host, paths: &Paths, site: &str, name: &str, password: &str) -> R<String> {
    check(paths, site, name)?;
    db::db_password(password).map_err(|e| e.to_string())?;
    require_running(host)?;
    // apps on TCP (127.0.0.1) and on the socket (localhost) use the same password; databases made
    // before TCP users existed get theirs here
    sql(
        host,
        &format!(
            "ALTER USER {u}@'localhost' IDENTIFIED BY {p};\n\
             CREATE USER IF NOT EXISTS {u}@'127.0.0.1' IDENTIFIED BY {p};\n\
             ALTER USER {u}@'127.0.0.1' IDENTIFIED BY {p};\n\
             GRANT ALL PRIVILEGES ON {d}.* TO {u}@'127.0.0.1';\n\
             FLUSH PRIVILEGES;",
            u = sql_str(name),
            p = sql_str(password),
            d = ident(name)
        ),
    )?;
    Ok("Password changed. Update it in your app's settings too.".into())
}

pub fn site_databases(host: &dyn Host, site: &str) -> R<Vec<String>> {
    let out = sql(host, &format!("SELECT schema_name FROM information_schema.schemata WHERE schema_name LIKE {} ORDER BY schema_name;", sql_str(&format!("{site}\\_%"))))?;
    Ok(out.lines().map(|l| l.trim().to_string()).filter(|n| db::db_name(site, n).is_ok()).collect())
}

pub fn list(host: &dyn Host, paths: &Paths, site: &str) -> R<Vec<DbInfo>> {
    check_owner(paths, site)?;
    if !server_status(host).running {
        return Ok(vec![]);
    }
    let out = sql(
        host,
        &format!(
            "SELECT s.schema_name, COALESCE(SUM(t.data_length + t.index_length), 0), COUNT(t.table_name) \
             FROM information_schema.schemata s LEFT JOIN information_schema.tables t ON t.table_schema = s.schema_name \
             WHERE s.schema_name LIKE {} GROUP BY s.schema_name ORDER BY s.schema_name;",
            sql_str(&format!("{site}\\_%"))
        ),
    )?;
    Ok(out
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let name = f.first()?.to_string();
            db::db_name(site, &name).ok()?;
            Some(DbInfo { name, size_bytes: f.get(1)?.parse().unwrap_or(0), tables: f.get(2)?.parse().unwrap_or(0) })
        })
        .collect())
}

pub fn tables(host: &dyn Host, paths: &Paths, site: &str, name: &str) -> R<Vec<TableInfo>> {
    check(paths, site, name)?;
    require_running(host)?;
    let out = sql(
        host,
        &format!(
            "SELECT table_name, COALESCE(table_rows, 0), COALESCE(data_length + index_length, 0), COALESCE(engine, '') \
             FROM information_schema.tables WHERE table_schema = {} ORDER BY table_name LIMIT 2000;",
            sql_str(name)
        ),
    )?;
    Ok(out
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            Some(TableInfo { name: f.first()?.to_string(), rows: f.get(1)?.parse().unwrap_or(0), size_bytes: f.get(2)?.parse().unwrap_or(0), engine: f.get(3).unwrap_or(&"").to_string() })
        })
        .collect())
}

/// mariadb-dump into `out` (.sql.gz).
pub fn dump(host: &dyn Host, name: &str, out_gz: &Path) -> R<u64> {
    let raw = out_gz.with_extension("");
    let raw_s = raw.to_string_lossy().into_owned();
    let o = host
        .run_io(
            Prog::MariadbDump,
            &[
                "--protocol=socket", "--user=root", "--single-transaction", "--quick", "--routines", "--triggers",
                "--no-tablespaces", "--default-character-set=utf8mb4", &format!("--result-file={raw_s}"), name,
            ],
            Input::None,
            None,
        )
        .map_err(io("mariadb-dump"))?;
    if !o.ok {
        let _ = fs::remove_file(&raw);
        return Err(format!("dump failed: {}", first_line(&o.stderr)));
    }
    let _ = fs::set_permissions(&raw, fs::Permissions::from_mode(0o600));
    let _ = fs::remove_file(out_gz);
    let o = host.run(Prog::Gzip, &["-f", "-6", &raw_s]).map_err(io("gzip"))?;
    if !o.ok {
        let _ = fs::remove_file(&raw);
        return Err(format!("compress failed: {}", first_line(&o.stderr)));
    }
    Ok(fs::metadata(out_gz).map(|m| m.len()).unwrap_or(0))
}

/// Dump to the site's backup folder: db-<name>-<stamp>-<reason>.sql.gz
pub fn backup_dump(host: &dyn Host, paths: &Paths, site: &str, name: &str, reason: &str) -> R<PathBuf> {
    let dir = paths.backups.join(site);
    fs::create_dir_all(&dir).map_err(io("backup dir"))?;
    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    let f = dir.join(format!("db-{name}-{}-{reason}.sql.gz", sites::stamp(now())));
    dump(host, name, &f)?;
    Ok(f)
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub fn drop(host: &dyn Host, paths: &Paths, site: &str, name: &str) -> R<String> {
    check(paths, site, name)?;
    require_running(host)?;
    sql(host, &format!("DROP DATABASE IF EXISTS {}; DROP USER IF EXISTS {u}@'localhost'; DROP USER IF EXISTS {u}@'127.0.0.1'; FLUSH PRIVILEGES;", ident(name), u = sql_str(name)))?;
    // nothing of it stays on the server: its earlier dumps go too
    sites::remove_prefixed(&paths.backups.join(site), &format!("db-{name}-"));
    Ok(format!("Database {name} was deleted from the server, with its dumps."))
}

/// Drop every database of a site (after the site backup, which includes them).
pub fn drop_all(host: &dyn Host, site: &str) {
    if !server_status(host).running {
        return;
    }
    for name in site_databases(host, site).unwrap_or_default() {
        let _ = sql(host, &format!("DROP DATABASE IF EXISTS {}; DROP USER IF EXISTS {u}@'localhost'; DROP USER IF EXISTS {u}@'127.0.0.1';", ident(&name), u = sql_str(&name)));
    }
    let _ = sql(host, "FLUSH PRIVILEGES;");
}

/// Dump into the uploads folder, owned by the panel user, for download.
pub fn export(host: &dyn Host, paths: &Paths, site: &str, name: &str) -> R<(String, u64)> {
    check(paths, site, name)?;
    require_running(host)?;
    let meta = fs::metadata(&paths.uploads).map_err(io("uploads folder"))?;
    let file = format!("export-{}.sql.gz", random_hex(16));
    let out = paths.uploads.join(&file);
    let size = dump(host, name, &out)?;
    host.chown(&out, meta.uid(), meta.gid()).map_err(io("chown"))?;
    Ok((file, size))
}

pub fn import(host: &dyn Host, paths: &Paths, site: &str, name: &str, password: &str, upload: &str) -> R<String> {
    check(paths, site, name)?;
    db::db_password(password).map_err(|e| e.to_string())?;
    if upload.len() != 64 || !upload.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()) {
        return Err("invalid upload id".into());
    }
    require_running(host)?;
    let src = paths.uploads.join(format!("{upload}.import"));
    let result = (|| -> R<String> {
        let mut f = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&src).map_err(|_| "upload not found".to_string())?;
        if !f.metadata().map(|m| m.is_file()).unwrap_or(false) {
            return Err("upload not found".into());
        }
        let mut magic = [0u8; 2];
        let n = f.read(&mut magic).unwrap_or(0);
        let saved = backup_dump(host, paths, site, name, "preimport")?;

        let work = paths.backups.join(site).join(format!(".import-{}", random_hex(8)));
        fs::create_dir(&work).map_err(io("work dir"))?;
        fs::set_permissions(&work, fs::Permissions::from_mode(0o700)).map_err(io("work dir"))?;
        let r = (|| -> R<String> {
            let sql_file = if n == 2 && magic == [0x1f, 0x8b] {
                let plain = work.join("import.sql");
                let o = host.run_io(Prog::Gzip, &["-dc"], Input::File(&src), Some(&plain)).map_err(io("gzip"))?;
                if !o.ok {
                    return Err(format!("not a valid .sql.gz file: {}", first_line(&o.stderr)));
                }
                plain
            } else {
                src.clone()
            };
            // credentials in a root-only file, never on the command line
            let cnf = work.join("client.cnf");
            sites::write_atomic(&cnf, &format!("[client]\nuser={name}\npassword={password}\n"), 0o600)?;
            let cnf_arg = format!("--defaults-extra-file={}", cnf.display());
            let db_arg = format!("--database={name}");
            let o = host
                .run_io(
                    Prog::Mariadb,
                    // --sandbox: a dump must not run shell commands (\!, system) or read files (source) as root
                    &[&cnf_arg, "--protocol=socket", &db_arg, "--sandbox", "--max-allowed-packet=512M", "--default-character-set=utf8mb4", "--batch"],
                    Input::File(&sql_file),
                    None,
                )
                .map_err(io("mariadb"))?;
            if !o.ok {
                return Err(format!("import failed: {}. The database may be partly imported; the dump from before is {}", first_line(&o.stderr), saved.display()));
            }
            Ok(format!("Imported into {name}. A dump from before the import was saved to {}.", saved.display()))
        })();
        let _ = fs::remove_dir_all(&work);
        r
    })();
    let _ = fs::remove_file(&src);
    result
}

/// For site backups: dump every database of the site as plain .sql into `dir/np-db/`.
pub fn dump_for_backup(host: &dyn Host, site: &str, dir: &Path) -> R<usize> {
    if !server_status(host).running {
        return Ok(0);
    }
    let names = site_databases(host, site)?;
    if names.is_empty() {
        return Ok(0);
    }
    let d = dir.join("np-db");
    fs::create_dir_all(&d).map_err(io("dump dir"))?;
    for n in &names {
        let gz = d.join(format!("{n}.sql.gz"));
        dump(host, n, &gz)?;
    }
    Ok(names.len())
}

/// Load a `.sql.gz` dump into database `name` (created if missing), as
/// root limited to that one database with --one-database.
pub fn load_dump(host: &dyn Host, name: &str, gz: &Path, scratch: &Path) -> R<()> {
    let plain = scratch.join(format!("{name}.load.sql"));
    let o = host.run_io(Prog::Gzip, &["-dc"], Input::File(gz), Some(&plain)).map_err(io("gzip"))?;
    if !o.ok {
        let _ = fs::remove_file(&plain);
        return Err(format!("could not read the dump of {name}"));
    }
    sql(host, &format!("CREATE DATABASE IF NOT EXISTS {} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;", ident(name)))?;
    // --one-database only honours a database given as the last argument
    let mut args = ROOT_ARGS.to_vec();
    args.extend(["--sandbox", "--one-database", "--max-allowed-packet=512M", name]);
    let o = host.run_io(Prog::Mariadb, &args, Input::File(&plain), None).map_err(io("mariadb"));
    let _ = fs::remove_file(&plain);
    let o = o?;
    if !o.ok {
        return Err(format!("loading database {name} failed: {}", first_line(&o.stderr)));
    }
    Ok(())
}

/// Empty a database (drop and create it again; its user's grant stays).
pub fn recreate(host: &dyn Host, name: &str) -> R<()> {
    sql(host, &format!("DROP DATABASE IF EXISTS {d}; CREATE DATABASE {d} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;", d = ident(name)))?;
    Ok(())
}

/// After a site restore: load np-db/<db>.sql.gz dumps back (as root, limited
/// to that one database with --one-database).
pub fn restore_from_backup(host: &dyn Host, site: &str, dir: &Path) -> R<usize> {
    let d = dir.join("np-db");
    let Ok(rd) = fs::read_dir(&d) else { return Ok(0) };
    require_running(host)?;
    let mut n = 0;
    for e in rd.flatten() {
        let fname = e.file_name().to_string_lossy().into_owned();
        let Some(name) = fname.strip_suffix(".sql.gz") else { continue };
        if db::db_name(site, name).is_err() || !e.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        load_dump(host, name, &e.path(), &d)?;
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pool_sizes() {
        assert_eq!(buffer_pool_mb(1000), 128);
        assert_eq!(buffer_pool_mb(2048), 256);
        assert_eq!(buffer_pool_mb(4096), 512);
        assert_eq!(buffer_pool_mb(16000), 1024);
    }
}
