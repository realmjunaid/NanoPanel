//! Static site deploys: zip → new release folder → check for index.html →
//! folder swap of `public/` → rollback, and refusals that must leave the live
//! site untouched.

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use nanopanel_core::protocol::{AgentCommand, AgentResponse, ReleaseInfo, ReleaseState};
use nanopanel_core::site::{SiteKind, SiteSpec};
use nanopanel_root_agent::sites::{self, Paths};
use nanopanel_root_agent::testing::{temp_paths, FakeHost};
use nanopanel_root_agent::{handle, Agent, Systemd};

fn setup() -> (tempfile::TempDir, Arc<Agent>) {
    let d = tempfile::tempdir().unwrap();
    let paths = temp_paths(d.path(), true);
    let h = Arc::new(FakeHost::with_paths(true, &paths));
    (d, Agent::new(Arc::new(Systemd), h, paths))
}

fn spec(name: &str) -> SiteSpec {
    SiteSpec {
        name: name.into(),
        kind: SiteKind::Static,
        domains: vec![format!("{name}.example.com")],
        www_redirect: false,
        php: None,
        upload_mb: 64,
        max_exec_secs: 60,
        php_memory_mb: 256,
        ssl: false,
        app: None,
        limits: None,
        container: None,
    }
}

/// A GitHub-style zip: everything sits in one top folder.
fn make_zip(paths: &Paths, files: &[(&str, &str)]) -> String {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(1);
    let n = N.fetch_add(1, Ordering::SeqCst) + 9_000_000 + std::process::id() as usize * 1000;
    let id = format!("{:064x}", n);
    std::fs::create_dir_all(&paths.uploads).unwrap();
    let f = std::fs::File::create(paths.uploads.join(format!("{id}.zip"))).unwrap();
    let mut z = zip::ZipWriter::new(f);
    for (name, body) in files {
        z.start_file(format!("repo-main/{name}"), zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(body.as_bytes()).unwrap();
    }
    z.finish().unwrap();
    id
}

async fn deploy(agent: &Arc<Agent>, name: &str, upload: String) -> (ReleaseInfo, String) {
    let r = handle(AgentCommand::Deploy { name: name.into(), upload, commit: None }, agent).await;
    let AgentResponse::Release { release } = r else { panic!("{r:?}") };
    let t = Instant::now();
    loop {
        let r = handle(AgentCommand::DeployStatus { name: name.into(), release: release.id.clone() }, agent).await;
        let AgentResponse::Deploy { progress } = r else { panic!("{r:?}") };
        if progress.release.state != ReleaseState::Running {
            return (progress.release, progress.log);
        }
        assert!(t.elapsed() < Duration::from_secs(60), "deploy hung: {}", progress.log);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn releases(agent: &Arc<Agent>, name: &str) -> Vec<ReleaseInfo> {
    match handle(AgentCommand::ListReleases { name: name.into() }, agent).await {
        AgentResponse::Releases { releases } => releases,
        r => panic!("{r:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn static_deploy_swaps_public_and_rolls_back() {
    let (_d, agent) = setup();
    sites::apply_site(agent.host.as_ref(), &agent.paths, &spec("landing")).unwrap();
    let home = agent.paths.home_root.join("np_landing");
    let public = home.join("public");
    // the site as it was before (a page made by hand)
    std::fs::write(public.join("index.html"), "old page").unwrap();
    std::fs::write(public.join("old-only.txt"), "gone after deploy").unwrap();

    let (r1, log) = deploy(&agent, "landing", make_zip(&agent.paths, &[("index.html", "v1"), ("css/site.css", "body{}")])).await;
    assert_eq!(r1.state, ReleaseState::Ok, "{log}");
    for step in ["==> Unpack", "==> Check", "==> Switch"] {
        assert!(log.contains(step), "{step} missing: {log}");
    }
    assert_eq!(std::fs::read_to_string(public.join("index.html")).unwrap(), "v1");
    assert_eq!(std::fs::read_to_string(public.join("css/site.css")).unwrap(), "body{}");
    assert!(!public.join("old-only.txt").exists());
    // the web server (the group) can read what was deployed; others cannot read it, group and others cannot write it
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode(&public.join("index.html")) & 0o044, 0o040, "group read, no world read");
    assert_eq!(mode(&public.join("index.html")) & 0o022, 0, "only the site user writes");

    // the page from before is kept and can come back
    let list = releases(&agent, "landing").await;
    assert_eq!(list.len(), 2, "{list:?}");
    assert!(list.iter().any(|r| r.id == r1.id && r.live));
    let old = list.iter().find(|r| r.id != r1.id).unwrap().clone();
    assert!(!old.live && old.state == ReleaseState::Ok);
    assert_eq!(std::fs::read_to_string(home.join("releases").join(&old.id).join("index.html")).unwrap(), "old page");

    let r = handle(AgentCommand::Rollback { name: "landing".into(), release: old.id.clone() }, &agent).await;
    assert!(matches!(r, AgentResponse::Done { .. }), "{r:?}");
    assert_eq!(std::fs::read_to_string(public.join("index.html")).unwrap(), "old page");
    assert!(home.join("releases").join(&r1.id).join("index.html").exists());
    let list = releases(&agent, "landing").await;
    assert!(list.iter().any(|r| r.id == old.id && r.live) && list.iter().any(|r| r.id == r1.id && !r.live));

    // the live release cannot be deleted; the other one can
    let r = handle(AgentCommand::DeleteRelease { name: "landing".into(), release: old.id.clone() }, &agent).await;
    assert!(matches!(r, AgentResponse::Error { .. }), "{r:?}");
    let r = handle(AgentCommand::DeleteRelease { name: "landing".into(), release: r1.id.clone() }, &agent).await;
    assert!(matches!(r, AgentResponse::Done { .. }), "{r:?}");
    assert!(!home.join("releases").join(&r1.id).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn static_deploy_uses_the_build_folder_of_a_source_repository() {
    let (_d, agent) = setup();
    sites::apply_site(agent.host.as_ref(), &agent.paths, &spec("docs")).unwrap();
    let public = agent.paths.home_root.join("np_docs/public");
    let files = [("package.json", "{}"), ("src/main.js", "x"), ("dist/index.html", "built"), ("dist/app.js", "js")];
    let (r, log) = deploy(&agent, "docs", make_zip(&agent.paths, &files)).await;
    assert_eq!(r.state, ReleaseState::Ok, "{log}");
    assert!(log.contains("Using the dist/ folder"), "{log}");
    assert_eq!(std::fs::read_to_string(public.join("index.html")).unwrap(), "built");
    assert_eq!(std::fs::read_to_string(public.join("app.js")).unwrap(), "js");
    // the source is not published
    assert!(!public.join("package.json").exists() && !public.join("src").exists());
    // no half-moved folders are left behind
    let left: Vec<String> = std::fs::read_dir(agent.paths.home_root.join("np_docs/releases")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert!(left.iter().all(|n| !n.ends_with(".src")), "{left:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn static_deploy_without_an_index_leaves_the_live_site_alone() {
    let (_d, agent) = setup();
    sites::apply_site(agent.host.as_ref(), &agent.paths, &spec("shop")).unwrap();
    let home = agent.paths.home_root.join("np_shop");
    std::fs::write(home.join("public/index.html"), "live").unwrap();

    let (r, _) = deploy(&agent, "shop", make_zip(&agent.paths, &[("README.md", "hello"), ("src/index.html", "nope")])).await;
    assert_eq!(r.state, ReleaseState::Failed);
    assert!(r.message.contains("no index.html"), "{}", r.message);
    assert_eq!(std::fs::read_to_string(home.join("public/index.html")).unwrap(), "live");
    // the failed release left no folder
    let left: Vec<_> = std::fs::read_dir(home.join("releases")).map(|d| d.flatten().map(|e| e.file_name()).collect()).unwrap_or_default();
    assert!(left.is_empty(), "{left:?}");

    // not a zip at all
    std::fs::create_dir_all(&agent.paths.uploads).unwrap();
    let id = format!("{:064x}", 31337 + std::process::id() as usize);
    std::fs::write(agent.paths.uploads.join(format!("{id}.zip")), "not a zip file at all, just text").unwrap();
    let (r, _) = deploy(&agent, "shop", id).await;
    assert_eq!(r.state, ReleaseState::Failed);
    assert_eq!(std::fs::read_to_string(home.join("public/index.html")).unwrap(), "live");
}

#[tokio::test(flavor = "multi_thread")]
async fn static_deploy_refuses_a_zip_that_plants_a_symlink_or_escapes() {
    let (_d, agent) = setup();
    sites::apply_site(agent.host.as_ref(), &agent.paths, &spec("safe")).unwrap();
    let home = agent.paths.home_root.join("np_safe");
    std::fs::write(home.join("public/index.html"), "live").unwrap();
    // a path that climbs out of the release folder
    std::fs::create_dir_all(&agent.paths.uploads).unwrap();
    let id = format!("{:064x}", 424242 + std::process::id() as usize);
    let f = std::fs::File::create(agent.paths.uploads.join(format!("{id}.zip"))).unwrap();
    let mut z = zip::ZipWriter::new(f);
    z.start_file("index.html", zip::write::SimpleFileOptions::default()).unwrap();
    z.write_all(b"x").unwrap();
    z.start_file("../../escaped.txt", zip::write::SimpleFileOptions::default()).unwrap();
    z.write_all(b"x").unwrap();
    z.finish().unwrap();
    let (r, _) = deploy(&agent, "safe", id).await;
    assert_eq!(r.state, ReleaseState::Failed);
    assert!(!home.join("escaped.txt").exists() && !agent.paths.home_root.join("escaped.txt").exists());
    assert_eq!(std::fs::read_to_string(home.join("public/index.html")).unwrap(), "live");
}
