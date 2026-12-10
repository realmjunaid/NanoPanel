//! The agent runs with UMask=0077. Config files that other programs read
//! must still get the mode the agent asks for. Its own test binary: umask
//! is per process.

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use nanopanel_root_agent::testing::{temp_paths, FakeHost};

fn mode(p: &std::path::Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

#[test]
fn config_files_keep_their_mode_under_umask_0077() {
    // Seen on the real VPS: conf.d/90-nanopanel.conf came out 0600 root, so
    // PostgreSQL ("Permission denied") would not start.
    unsafe { libc::umask(0o077) };
    let d = tempfile::tempdir().unwrap();
    let a = d.path().join("a.conf");
    nanopanel_root_agent::sites::write_atomic(&a, "x = 1\n", 0o644).unwrap();
    assert_eq!(mode(&a), 0o644);
    let b = d.path().join("b.conf");
    nanopanel_root_agent::system::write_conf(&b, "x = 1\n", 0o640).unwrap();
    assert_eq!(mode(&b), 0o640);
}

#[test]
fn agent_start_repairs_unreadable_configs_and_starts_postgresql() {
    let d = tempfile::tempdir().unwrap();
    let paths = temp_paths(d.path(), false);
    let h = Arc::new(FakeHost::with_paths(false, &paths));
    let pg = paths.pg_conf.join("16/main");
    std::fs::create_dir_all(pg.join("conf.d")).unwrap();
    std::fs::write(pg.join("postgresql.conf"), "").unwrap();
    let pgc = pg.join("conf.d/90-nanopanel.conf");
    let redis = paths.etc.join("redis/nanopanel.conf");
    let script = paths.runtimes.join("nanopanel-laravel-admin.php");
    for (f, m) in [(&pgc, 0o600), (&redis, 0o600), (&script, 0o755)] {
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, "x").unwrap();
        std::fs::set_permissions(f, std::fs::Permissions::from_mode(m)).unwrap();
    }
    *h.pg_running.lock().unwrap() = Some(true);
    let notes = nanopanel_root_agent::system::repair_on_start(h.as_ref(), &paths);
    assert_eq!(mode(&pgc), 0o644);
    assert_eq!(mode(&redis), 0o644);
    assert_eq!(mode(&script), 0o755, "already readable: left alone");
    let calls = h.calls.lock().unwrap().clone();
    assert!(calls.iter().any(|c| c == "Systemctl start postgresql@16-main.service"), "{calls:?}");
    assert!(calls.iter().any(|c| c == "Systemctl try-restart redis-server.service"), "{calls:?}");
    assert!(notes.iter().any(|n| n.contains("PostgreSQL started")), "{notes:?}");
    // nothing left to repair: nothing restarted
    h.calls.lock().unwrap().clear();
    assert!(nanopanel_root_agent::system::repair_on_start(h.as_ref(), &paths).is_empty());
    assert!(h.calls.lock().unwrap().is_empty());
}
