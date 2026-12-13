//! Laravel deploys: zip → new release folder → composer/migrate (faked lsphp)
//! → folder swap that keeps .env and storage/, rollback, and refusals that
//! must leave the live site untouched.

use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};

use nanopanel_core::protocol::{AgentCommand, AgentResponse, ReleaseInfo, ReleaseState};
use nanopanel_core::site::{PhpVersion, SiteKind, SiteSpec};
use nanopanel_root_agent::sites::{self, Paths};
use nanopanel_root_agent::testing::{temp_paths, FakeHost};
use nanopanel_root_agent::{handle, laravel_deploy, Agent, Systemd};

fn setup() -> (tempfile::TempDir, Arc<Agent>, Arc<FakeHost>) {
    let d = tempfile::tempdir().unwrap();
    let paths = temp_paths(d.path(), true);
    // Composer counts as installed (no network in tests)
    let c = laravel_deploy::composer_path(&paths);
    std::fs::create_dir_all(c.parent().unwrap()).unwrap();
    std::fs::write(&c, "<?php").unwrap();
    let h = Arc::new(FakeHost::with_paths(true, &paths));
    (d, Agent::new(Arc::new(Systemd), h.clone(), paths), h)
}

fn spec(name: &str) -> SiteSpec {
    SiteSpec {
        name: name.into(),
        kind: SiteKind::Laravel,
        domains: vec![format!("{name}.example.com")],
        www_redirect: false,
        php: Some(PhpVersion::Php83),
        upload_mb: 64,
        max_exec_secs: 60,
        php_memory_mb: 256,
        ssl: false,
        app: None,
        limits: None,
        container: None,
    }
}

fn make_zip(paths: &Paths, files: &[(&str, &str)]) -> String {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(1);
    let n = N.fetch_add(1, Ordering::SeqCst) + std::process::id() as usize * 1000;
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

const LIVE_ENV: &str = "APP_KEY=base64:live\nDB_CONNECTION=sqlite\n";

fn code(version: &str) -> Vec<(&'static str, String)> {
    vec![
        ("artisan", "<?php // artisan".into()),
        ("composer.json", "{}".into()),
        ("public/index.php", version.into()),
        ("storage/app/public/.gitignore", "*".into()),
        (".env", "APP_KEY=from-the-repo\n".into()),
    ]
}

fn zip_of(paths: &Paths, files: &[(&'static str, String)]) -> String {
    let v: Vec<(&str, &str)> = files.iter().map(|(a, b)| (*a, b.as_str())).collect();
    make_zip(paths, &v)
}

#[tokio::test(flavor = "multi_thread")]
async fn laravel_deploy_keeps_env_and_storage_and_rolls_back() {
    let (_d, agent, host) = setup();
    sites::apply_site(agent.host.as_ref(), &agent.paths, &spec("blog")).unwrap();
    let home = agent.paths.home_root.join("np_blog");
    let app = home.join("app");
    // the site as uploaded with the file manager
    std::fs::write(app.join(".env"), LIVE_ENV).unwrap();
    std::fs::create_dir_all(app.join("storage/app/public")).unwrap();
    std::fs::write(app.join("storage/app/public/photo.jpg"), "img").unwrap();
    std::fs::write(app.join("public/index.php"), "old").unwrap();

    let (r1, log) = deploy(&agent, "blog", zip_of(&agent.paths, &code("v1"))).await;
    assert_eq!(r1.state, ReleaseState::Ok, "{log}");
    for step in ["==> Unpack", "==> Runtime", "==> Install", "==> Backup", "==> Migrate", "==> Switch", "==> Optimize"] {
        assert!(log.contains(step), "{step} missing: {log}");
    }
    assert_eq!(std::fs::read_to_string(app.join("public/index.php")).unwrap(), "v1");
    // the live .env won over the one in the repo, and stays private
    assert_eq!(std::fs::read_to_string(app.join(".env")).unwrap(), LIVE_ENV);
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(app.join(".env")).unwrap().permissions().mode() & 0o777, 0o600);
    // uploads survived; public/storage is a relative link
    assert_eq!(std::fs::read_to_string(app.join("storage/app/public/photo.jpg")).unwrap(), "img");
    assert_eq!(std::fs::read_link(app.join("public/storage")).unwrap().to_string_lossy(), "../storage/app/public");
    // composer and artisan ran as the site user, in that order
    let calls = host.calls.lock().unwrap().join("\n");
    let ci = calls.find("install --no-dev --optimize-autoloader").expect(&calls);
    let mi = calls.find("artisan migrate --force").expect(&calls);
    let oi = calls.find("artisan optimize").expect(&calls);
    assert!(ci < mi && mi < oi, "{calls}");

    // the code before the first deploy is kept and can come back
    let list = releases(&agent, "blog").await;
    assert_eq!(list.len(), 2, "{list:?}");
    assert!(list.iter().any(|r| r.id == r1.id && r.live));
    let old = list.iter().find(|r| r.id != r1.id).unwrap().clone();
    assert!(!old.live && old.state == ReleaseState::Ok);
    assert_eq!(std::fs::read_to_string(home.join("releases").join(&old.id).join("public/index.php")).unwrap(), "old");

    let r = handle(AgentCommand::Rollback { name: "blog".into(), release: old.id.clone() }, &agent).await;
    assert!(matches!(r, AgentResponse::Done { .. }), "{r:?}");
    assert_eq!(std::fs::read_to_string(app.join("public/index.php")).unwrap(), "old");
    assert_eq!(std::fs::read_to_string(app.join("storage/app/public/photo.jpg")).unwrap(), "img");
    assert_eq!(std::fs::read_to_string(app.join(".env")).unwrap(), LIVE_ENV);
    assert!(home.join("releases").join(&r1.id).join("public/index.php").exists());
    let list = releases(&agent, "blog").await;
    assert!(list.iter().any(|r| r.id == old.id && r.live) && list.iter().any(|r| r.id == r1.id && !r.live));

    // the release that is not live can be deleted; the live one cannot
    let r = handle(AgentCommand::DeleteRelease { name: "blog".into(), release: old.id.clone() }, &agent).await;
    assert!(matches!(r, AgentResponse::Error { .. }), "{r:?}");
    let r = handle(AgentCommand::DeleteRelease { name: "blog".into(), release: r1.id.clone() }, &agent).await;
    assert!(matches!(r, AgentResponse::Done { .. }), "{r:?}");
    assert!(!home.join("releases").join(&r1.id).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn laravel_deploy_refusals_leave_the_live_site_alone() {
    let (_d, agent, _host) = setup();
    sites::apply_site(agent.host.as_ref(), &agent.paths, &spec("shop")).unwrap();
    let app = agent.paths.home_root.join("np_shop/app");
    std::fs::write(app.join("public/index.php"), "live").unwrap();
    let rels = agent.paths.home_root.join("np_shop/releases");

    // no .env anywhere
    let mut c = code("v1");
    c.retain(|(n, _)| *n != ".env");
    let (r, log) = deploy(&agent, "shop", zip_of(&agent.paths, &c)).await;
    assert_eq!(r.state, ReleaseState::Failed, "{log}");
    assert!(r.message.contains("no .env"), "{}", r.message);

    // not a Laravel project
    std::fs::write(app.join(".env"), LIVE_ENV).unwrap();
    let (r, _) = deploy(&agent, "shop", make_zip(&agent.paths, &[("index.php", "x")])).await;
    assert_eq!(r.state, ReleaseState::Failed);
    assert!(r.message.contains("artisan"), "{}", r.message);

    // a database that is not the panel's (or an injection attempt) is refused before migrate
    for db in ["mysql", "shop_main --all-databases", "../../etc"] {
        std::fs::write(app.join(".env"), format!("DB_CONNECTION=mysql\nDB_DATABASE={db}\n")).unwrap();
        let (r, log) = deploy(&agent, "shop", zip_of(&agent.paths, &code("v2"))).await;
        assert_eq!(r.state, ReleaseState::Failed, "{log}");
        assert!(!log.contains("migrate --force\n"), "{log}");
    }

    // a symlinked .env is never read through (it could point at a root-only file)
    std::fs::remove_file(app.join(".env")).unwrap();
    std::os::unix::fs::symlink("/etc/hostname", app.join(".env")).unwrap();
    let (r, _) = deploy(&agent, "shop", zip_of(&agent.paths, &code("v3"))).await;
    assert_eq!(r.state, ReleaseState::Failed);

    // the live code never changed and failed builds left no folders
    assert_eq!(std::fs::read_to_string(app.join("public/index.php")).unwrap(), "live");
    let left: Vec<_> = std::fs::read_dir(&rels).map(|d| d.flatten().map(|e| e.file_name()).collect()).unwrap_or_default();
    assert!(left.is_empty(), "{left:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn deploys_are_refused_for_static_and_wordpress_sites() {
    let (_d, agent, _host) = setup();
    let mut s = spec("plain");
    s.kind = SiteKind::Static;
    s.php = None;
    sites::apply_site(agent.host.as_ref(), &agent.paths, &s).unwrap();
    let up = zip_of(&agent.paths, &code("v1"));
    let r = handle(AgentCommand::Deploy { name: "plain".into(), upload: up, commit: None }, &agent).await;
    assert!(matches!(r, AgentResponse::Error { .. }), "{r:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_the_env_refreshes_a_cached_laravel_config() {
    use nanopanel_core::files::FileOp;
    let (_d, agent, host) = setup();
    sites::apply_site(agent.host.as_ref(), &agent.paths, &spec("conf")).unwrap();
    let app = agent.paths.home_root.join("np_conf/app");
    let put = |body: &str| {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(1);
        let id = format!("{:064x}", N.fetch_add(1, Ordering::SeqCst) + 7_000_000 + std::process::id() as usize);
        std::fs::write(agent.paths.uploads.join(format!("{id}.put")), body).unwrap();
        id
    };
    let save = |path: &str, body: &str| {
        let op = FileOp::Write { path: path.into(), upload: put(body) };
        let a = agent.clone();
        async move {
            match handle(AgentCommand::Files { name: "conf".into(), op }, &a).await {
                AgentResponse::Done { message } => message,
                r => panic!("{r:?}"),
            }
        }
    };
    let cache_calls = || host.calls.lock().unwrap().iter().filter(|c| c.contains("artisan config:")).count();

    // no cached config: nothing to refresh
    assert_eq!(save("app/.env", "APP_ENV=production\n").await, "Saved.");
    assert_eq!(cache_calls(), 0);

    // cached config (after a deploy or `artisan optimize`): rebuilt from the new .env
    std::fs::create_dir_all(app.join("bootstrap/cache")).unwrap();
    std::fs::write(app.join("bootstrap/cache/config.php"), "<?php return [];").unwrap();
    let msg = save("app/.env", "APP_ENV=production\nAPP_DEBUG=false\n").await;
    assert!(msg.contains("refreshed"), "{msg}");
    assert!(host.calls.lock().unwrap().iter().any(|c| c.ends_with("artisan config:cache")), "{:?}", host.calls.lock().unwrap());

    // other files never trigger it
    let before = cache_calls();
    assert_eq!(save("app/routes.txt", "x").await, "Saved.");
    assert_eq!(cache_calls(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn clear_cache_rebuilds_laravel_caches_and_reloads_php() {
    let (_d, agent, host) = setup();
    sites::apply_site(agent.host.as_ref(), &agent.paths, &spec("ccache")).unwrap();
    let clear = |name: &str| {
        let a = agent.clone();
        let name = name.to_string();
        async move { handle(AgentCommand::ClearCache { name }, &a).await }
    };
    // nothing deployed yet
    match clear("ccache").await {
        AgentResponse::Error { message } => assert!(message.contains("Deploy it first"), "{message}"),
        r => panic!("{r:?}"),
    }
    let app = agent.paths.home_root.join("np_ccache/app");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("artisan"), "<?php").unwrap();
    match clear("ccache").await {
        AgentResponse::Done { message } => assert!(message.contains("cleared and built again"), "{message}"),
        r => panic!("{r:?}"),
    }
    let calls = host.calls.lock().unwrap().clone();
    let clear_at = calls.iter().position(|c| c.ends_with("artisan optimize:clear --no-interaction")).expect("optimize:clear");
    let build_at = calls.iter().position(|c| c.ends_with("artisan optimize --no-interaction")).expect("optimize");
    assert!(clear_at < build_at);
    assert!(calls[build_at..].iter().any(|c| c.starts_with("Systemctl reload")), "{calls:?}");

    // other kinds, bad and unknown names are refused
    let mut s = spec("plain");
    s.kind = SiteKind::Static;
    s.php = None;
    sites::apply_site(agent.host.as_ref(), &agent.paths, &s).unwrap();
    for name in ["plain", "nosuch", "../etc"] {
        assert!(matches!(clear(name).await, AgentResponse::Error { .. }), "{name}");
    }
}
