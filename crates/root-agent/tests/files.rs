//! Phase 7: file manager (confinement, symlinks, zip slip), cron timers, logs.

use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};

use nanopanel_core::cron::CronJob;
use nanopanel_core::files::{FileKind, FileOp};
use nanopanel_core::protocol::{AgentCommand, AgentResponse, LogSource};
use nanopanel_core::site::{SiteKind, SiteSpec};
use nanopanel_root_agent::sites::{self, Paths};
use nanopanel_root_agent::testing::{temp_paths, FakeHost};
use nanopanel_root_agent::{handle, Agent, Systemd};

fn spec(name: &str) -> SiteSpec {
    SiteSpec { name: name.into(), kind: SiteKind::Static, domains: vec![format!("{name}.example.com")], www_redirect: false, php: None, upload_mb: 64, max_exec_secs: 60, php_memory_mb: 256, ssl: false, app: None, limits: None, container: None }
}

fn setup() -> (tempfile::TempDir, Arc<Agent>, Arc<FakeHost>, Paths) {
    let d = tempfile::tempdir().unwrap();
    let paths = temp_paths(d.path(), false);
    let h = Arc::new(FakeHost::with_paths(false, &paths));
    sites::apply_site(h.as_ref(), &paths, &spec("fmx")).unwrap();
    (d, Agent::new(Arc::new(Systemd), h.clone(), paths.clone()), h, paths)
}

async fn op(a: &Arc<Agent>, op: FileOp) -> AgentResponse {
    handle(AgentCommand::Files { name: "fmx".into(), op }, a).await
}

fn upload(paths: &Paths, body: &[u8]) -> String {
    let id = format!("{:064x}", Instant::now().elapsed().as_nanos() ^ (std::process::id() as u128) << 64 ^ rand_u128());
    std::fs::write(paths.uploads.join(format!("{id}.put")), body).unwrap();
    id
}

fn rand_u128() -> u128 {
    let mut b = [0u8; 16];
    std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom").unwrap(), &mut b).unwrap();
    u128::from_le_bytes(b)
}

fn err(r: AgentResponse) -> String {
    match r {
        AgentResponse::Error { message } => message,
        other => panic!("expected an error, got {other:?}"),
    }
}

fn ok(r: AgentResponse) {
    assert!(matches!(r, AgentResponse::Done { .. }), "{r:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn file_manager_stays_inside_the_home() {
    let (_d, a, _h, paths) = setup();
    let home = paths.home("fmx");

    ok(op(&a, FileOp::Mkdir { path: "public/css".into() }).await);
    let id = upload(&paths, b"body { color: red }\n");
    ok(op(&a, FileOp::Write { path: "public/css/site.css".into(), upload: id.clone() }).await);
    assert!(!paths.uploads.join(format!("{id}.put")).exists(), "upload is consumed");
    match op(&a, FileOp::Read { path: "public/css/site.css".into() }).await {
        AgentResponse::Text { text } => assert_eq!(text, "body { color: red }\n"),
        r => panic!("{r:?}"),
    }
    // new .env files are private
    ok(op(&a, FileOp::Create { path: ".env".into() }).await);
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(home.join(".env")).unwrap().permissions().mode() & 0o777, 0o600);
    // saving keeps the mode
    ok(op(&a, FileOp::Chmod { path: "public/css/site.css".into(), mode: 0o640 }).await);
    ok(op(&a, FileOp::Write { path: "public/css/site.css".into(), upload: upload(&paths, b"x") }).await);
    assert_eq!(std::fs::metadata(home.join("public/css/site.css")).unwrap().permissions().mode() & 0o777, 0o640);

    match op(&a, FileOp::List { path: "public".into() }).await {
        AgentResponse::Entries { entries } => {
            assert_eq!(entries[0].name, "css");
            assert_eq!(entries[0].kind, FileKind::Dir);
        }
        r => panic!("{r:?}"),
    }

    // links planted by the site user are never followed
    std::os::unix::fs::symlink("/etc", home.join("etc-link")).unwrap();
    std::os::unix::fs::symlink("/etc/hostname", home.join("host-link")).unwrap();
    match op(&a, FileOp::List { path: "".into() }).await {
        AgentResponse::Entries { entries } => assert_eq!(entries.iter().find(|e| e.name == "etc-link").unwrap().kind, FileKind::Symlink),
        r => panic!("{r:?}"),
    }
    assert!(err(op(&a, FileOp::Read { path: "etc-link/hostname".into() }).await).contains("symlinks"));
    assert!(err(op(&a, FileOp::Read { path: "host-link".into() }).await).contains("symlinks"));
    err(op(&a, FileOp::List { path: "etc-link".into() }).await);
    err(op(&a, FileOp::Write { path: "etc-link/evil".into(), upload: upload(&paths, b"x") }).await);
    err(op(&a, FileOp::Download { path: "host-link".into() }).await);
    // traversal is refused before anything runs
    assert!(err(op(&a, FileOp::Read { path: "../../etc/passwd".into() }).await).contains("invalid path"));
    assert!(err(op(&a, FileOp::Read { path: "/etc/passwd".into() }).await).contains("invalid path"));
    // deleting a link removes the link, not its target
    ok(op(&a, FileOp::Delete { paths: vec!["etc-link".into()] }).await);
    assert!(std::path::Path::new("/etc/hostname").exists());

    // rename, no overwrite
    ok(op(&a, FileOp::Rename { from: "public/css".into(), to: "public/styles".into() }).await);
    assert!(err(op(&a, FileOp::Rename { from: "public/styles".into(), to: "public/styles/inner".into() }).await).contains("into itself"));
    ok(op(&a, FileOp::Create { path: "public/a.txt".into() }).await);
    assert!(err(op(&a, FileOp::Rename { from: "public/a.txt".into(), to: "public/styles/site.css".into() }).await).contains("already exists"));

    // zip and unzip round trip
    ok(op(&a, FileOp::Zip { paths: vec!["public/styles".into(), "public/a.txt".into()], dest: "pack.zip".into() }).await);
    ok(op(&a, FileOp::Unzip { path: "pack.zip".into(), dest: "out".into() }).await);
    assert!(home.join("out/styles/site.css").is_file());
    assert!(home.join("out/a.txt").is_file());

    // download copies into uploads for the panel
    match op(&a, FileOp::Download { path: "pack.zip".into() }).await {
        AgentResponse::File { file, size } => {
            assert!(file.starts_with("download-"));
            assert_eq!(size, std::fs::metadata(home.join("pack.zip")).unwrap().len());
        }
        r => panic!("{r:?}"),
    }

    // zip slip and symlink entries
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    z.start_file("../../evil.txt", zip::write::SimpleFileOptions::default()).unwrap();
    z.write_all(b"x").unwrap();
    std::fs::write(home.join("slip.zip"), z.finish().unwrap().into_inner()).unwrap();
    assert!(err(op(&a, FileOp::Unzip { path: "slip.zip".into(), dest: "".into() }).await).contains("unsafe path"));
    assert!(!paths.home_root.join("evil.txt").exists());
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    z.add_symlink("link", "/etc/passwd", zip::write::SimpleFileOptions::default()).unwrap();
    z.start_file("real.txt", zip::write::SimpleFileOptions::default()).unwrap();
    z.write_all(b"ok").unwrap();
    std::fs::write(home.join("sym.zip"), z.finish().unwrap().into_inner()).unwrap();
    ok(op(&a, FileOp::Unzip { path: "sym.zip".into(), dest: "symout".into() }).await);
    assert!(home.join("symout/real.txt").is_file());
    assert!(std::fs::symlink_metadata(home.join("symout/link")).is_err());

    // a .env set in the panel survives unzipping code that brings its own
    std::fs::create_dir_all(home.join("site")).unwrap();
    std::fs::write(home.join("site/.env"), "APP_KEY=from-the-panel\n").unwrap();
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (n, b) in [(".env", "APP_KEY=from-the-zip\n"), ("index.php", "<?php"), ("config/.env", "nested")] {
        z.start_file(n, zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(b.as_bytes()).unwrap();
    }
    std::fs::write(home.join("code.zip"), z.finish().unwrap().into_inner()).unwrap();
    ok(op(&a, FileOp::Unzip { path: "code.zip".into(), dest: "site".into() }).await);
    assert_eq!(std::fs::read_to_string(home.join("site/.env")).unwrap(), "APP_KEY=from-the-panel\n");
    assert!(home.join("site/index.php").is_file());
    // a .env that is not there yet is unpacked as usual
    assert_eq!(std::fs::read_to_string(home.join("site/config/.env")).unwrap(), "nested");

    // binary or big files are not opened in the editor
    std::fs::write(home.join("bin.dat"), [0u8, 159, 146, 150]).unwrap();
    assert!(err(op(&a, FileOp::Read { path: "bin.dat".into() }).await).contains("not a text file"));

    ok(op(&a, FileOp::Delete { paths: vec!["out".into(), "pack.zip".into()] }).await);
    assert!(!home.join("out").exists());
    // other projects are not reachable
    let r = handle(AgentCommand::Files { name: "nosuch".into(), op: FileOp::List { path: "".into() } }, &a).await;
    assert!(err(r).contains("not found"));
}

#[tokio::test(flavor = "multi_thread")]
async fn cron_jobs_become_timers() {
    let (_d, a, h, paths) = setup();
    let job = |id: u32, cmd: &str, enabled: bool| CronJob { id, schedule: "*/5 * * * *".into(), command: cmd.into(), enabled, timeout_secs: 300 };
    // php needs a PHP project; shell syntax is refused
    let r = handle(AgentCommand::SetCronJobs { name: "fmx".into(), jobs: vec![job(1, "php artisan x", true)] }, &a).await;
    assert!(err(r).contains("PHP"));
    let r = handle(AgentCommand::SetCronJobs { name: "fmx".into(), jobs: vec![job(1, "echo a; rm -rf /", true)] }, &a).await;
    err(r);

    ok(handle(AgentCommand::SetCronJobs { name: "fmx".into(), jobs: vec![job(1, "echo hello-cron", true), job(2, "echo two", false)] }, &a).await);
    let svc = std::fs::read_to_string(paths.systemd_dir.join("np-fmx-cron-1.service")).unwrap();
    assert!(svc.contains("User=np_fmx") && svc.contains("ExecStart=/usr/bin/env \"echo\" \"hello-cron\"") && svc.contains("MemoryMax="), "{svc}");
    let tmr = std::fs::read_to_string(paths.systemd_dir.join("np-fmx-cron-1.timer")).unwrap();
    assert!(tmr.contains("OnCalendar=*-*-* *:00,05,10"), "{tmr}");
    let calls = h.calls.lock().unwrap().join("\n");
    assert!(calls.contains("enable --now --quiet np-fmx-cron-1.timer") && calls.contains("disable --now --quiet np-fmx-cron-2.timer"), "{calls}");

    // run now: output lands in the job's log
    ok(handle(AgentCommand::RunCronJob { name: "fmx".into(), id: 1 }, &a).await);
    let t = Instant::now();
    loop {
        let r = handle(AgentCommand::ReadLog { name: "fmx".into(), source: LogSource::Cron { id: 1 }, lines: 50, filter: None }, &a).await;
        if let AgentResponse::Text { text } = &r {
            if text.contains("hello-cron") {
                break;
            }
        }
        assert!(t.elapsed() < Duration::from_secs(10), "{r:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(err(handle(AgentCommand::RunCronJob { name: "fmx".into(), id: 9 }, &a).await).contains("not found"));
    match handle(AgentCommand::CronStatus { name: "fmx".into(), ids: vec![1, 2] }, &a).await {
        AgentResponse::CronRuns { runs } => assert_eq!(runs.len(), 2),
        r => panic!("{r:?}"),
    }

    // removing a job removes its units
    ok(handle(AgentCommand::SetCronJobs { name: "fmx".into(), jobs: vec![job(1, "echo hello-cron", true)] }, &a).await);
    assert!(!paths.systemd_dir.join("np-fmx-cron-2.timer").exists());
    // and deleting the project removes the rest
    ok(handle(AgentCommand::RemoveSite { name: "fmx".into() }, &a).await);
    assert!(!paths.systemd_dir.join("np-fmx-cron-1.timer").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn logs_tail_filter_and_no_links() {
    let (_d, a, _h, paths) = setup();
    std::fs::create_dir_all(&paths.nginx_logs).unwrap();
    let lines: String = (0..100).map(|i| format!("1.2.3.4 GET /page{i} {}\n", if i % 10 == 0 { 404 } else { 200 })).collect();
    std::fs::write(paths.nginx_logs.join("np-fmx.access.log"), lines).unwrap();
    let read = |src: LogSource, n: u32, f: Option<&str>| {
        let a = a.clone();
        let f = f.map(String::from);
        async move {
            match handle(AgentCommand::ReadLog { name: "fmx".into(), source: src, lines: n, filter: f }, &a).await {
                AgentResponse::Text { text } => text,
                r => panic!("{r:?}"),
            }
        }
    };
    let t = read(LogSource::NginxAccess, 10, None).await;
    assert_eq!(t.lines().count(), 10);
    assert!(t.ends_with("/page99 200"));
    let t = read(LogSource::NginxAccess, 100, Some(" 404")).await;
    assert_eq!(t.lines().count(), 10);
    assert_eq!(read(LogSource::NginxError, 10, None).await, "");
    // a static site has no PHP or app log
    err(handle(AgentCommand::ReadLog { name: "fmx".into(), source: LogSource::App, lines: 10, filter: None }, &a).await);
    err(handle(AgentCommand::ReadLog { name: "fmx".into(), source: LogSource::PhpError, lines: 10, filter: None }, &a).await);

    match handle(AgentCommand::DownloadLog { name: "fmx".into(), source: LogSource::NginxAccess }, &a).await {
        AgentResponse::File { file, size } => {
            assert!(file.starts_with("log-"));
            assert!(size > 1000);
        }
        r => panic!("{r:?}"),
    }
}

/// The real helper binary: drops to the site user with setpriv and refuses root.
#[test]
fn helper_binary_runs_as_the_site_user() {
    let exe = env!("CARGO_BIN_EXE_nanopanel-agent");
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("home");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("a.txt"), "hi").unwrap();
    let list = serde_json::to_string(&FileOp::List { path: "".into() }).unwrap();
    let o = std::process::Command::new(exe).args(["fsop", root.to_str().unwrap(), &list]).output().unwrap();
    if unsafe { libc::geteuid() } != 0 {
        // as a normal user it just works
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        return;
    }
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("refuses to run as root"));
    // as nobody, through setpriv like RealHost does
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::chown(&root, Some(65534), Some(65534)).unwrap();
    std::os::unix::fs::chown(root.join("a.txt"), Some(65534), Some(65534)).unwrap();
    let host = nanopanel_root_agent::host::RealHost;
    use nanopanel_root_agent::host::{Host, Input};
    // RealHost re-executes the current binary, so call setpriv the same way by hand
    let o = std::process::Command::new("/usr/bin/setpriv")
        .args(["--reuid=65534", "--regid=65534", "--clear-groups", "--no-new-privs", exe, "fsop", root.to_str().unwrap(), &list])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let entries: Vec<nanopanel_core::files::FileEntry> = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(entries[0].name, "a.txt");
    // the kernel stops nobody from writing root's files
    std::fs::write(root.join("root.txt"), "x").unwrap();
    std::os::unix::fs::chown(root.join("root.txt"), Some(0), Some(0)).unwrap();
    std::fs::set_permissions(root.join("root.txt"), std::fs::Permissions::from_mode(0o600)).unwrap();
    let read = serde_json::to_string(&FileOp::Read { path: "root.txt".into() }).unwrap();
    let o = std::process::Command::new("/usr/bin/setpriv")
        .args(["--reuid=65534", "--regid=65534", "--clear-groups", "--no-new-privs", exe, "fsop", root.to_str().unwrap(), &read])
        .output()
        .unwrap();
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("permission denied"), "{}", String::from_utf8_lossy(&o.stderr));
    // RealHost refuses uid 0 outright
    assert!(host.fsop(0, 0, &root, &FileOp::List { path: "".into() }, Input::None, None).is_err());
}
