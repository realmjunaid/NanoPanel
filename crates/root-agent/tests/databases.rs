//! MariaDB tests against a real local server (skipped when none is running),
//! and the WordPress install flow with a fake PHP.

use std::sync::Arc;

use nanopanel_core::db::WpAction;
use nanopanel_core::protocol::{AgentCommand, AgentResponse};
use nanopanel_core::site::BackupReason;
use nanopanel_core::site::{PhpVersion, SiteKind, SiteSpec};
use nanopanel_root_agent::databases;
use nanopanel_root_agent::sites;
use nanopanel_root_agent::testing::{temp_paths, FakeHost};
use nanopanel_root_agent::{handle, Agent, Systemd};

fn spec(name: &str, kind: SiteKind) -> SiteSpec {
    SiteSpec {
        name: name.into(),
        kind,
        domains: vec![format!("{name}.example.com")],
        www_redirect: false,
        php: kind.is_php().then_some(PhpVersion::Php83),
        upload_mb: 64,
        max_exec_secs: 60, php_memory_mb: 256,
        ssl: false,
        app: None,
        limits: None,
        container: None,
    }
}

fn mariadb_up() -> bool {
    std::process::Command::new("mariadb").args(["--protocol=socket", "-uroot", "-e", "SELECT 1"]).output().map(|o| o.status.success()).unwrap_or(false)
}

const PW: &str = "Abcdefghijklmnop1234";

fn upload(paths: &sites::Paths, body: &[u8]) -> String {
    let id: String = format!("{:0>64}", format!("{:x}{:x}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    let id = id[id.len() - 64..].to_string();
    std::fs::write(paths.uploads.join(format!("{id}.import")), body).unwrap();
    id
}

#[tokio::test(flavor = "multi_thread")]
async fn databases_end_to_end() {
    if !mariadb_up() {
        eprintln!("skipped: no MariaDB running");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let paths = temp_paths(d.path(), false);
    let host = Arc::new(FakeHost::with_paths(false, &paths));
    let agent = Agent::new(Arc::new(Systemd), host.clone(), paths.clone());
    let site = format!("t{}", std::process::id() % 1_000_000);
    let db = format!("{site}_main");
    databases::drop_all(host.as_ref(), &site);
    sites::apply_site(host.as_ref(), &paths, &spec(&site, SiteKind::Static)).unwrap();

    let ok = |r: AgentResponse| assert!(matches!(r, AgentResponse::Done { .. }), "{r:?}");
    ok(handle(AgentCommand::CreateDatabase { site: site.clone(), db: db.clone(), password: PW.into() }, &agent).await);
    // wrong prefix and bad password are refused
    let r = handle(AgentCommand::CreateDatabase { site: site.clone(), db: "other_main".into(), password: PW.into() }, &agent).await;
    assert!(matches!(r, AgentResponse::Error { .. }));
    let r = handle(AgentCommand::CreateDatabase { site: site.clone(), db: format!("{site}_x"), password: "short'".into() }, &agent).await;
    assert!(matches!(r, AgentResponse::Error { .. }));

    // import as the database's own user
    let sql = b"CREATE TABLE posts (id INT PRIMARY KEY, title VARCHAR(50));\nINSERT INTO posts VALUES (1,'hello'),(2,'world');\n";
    let id = upload(&paths, sql);
    ok(handle(AgentCommand::ImportDatabase { site: site.clone(), db: db.clone(), password: PW.into(), upload: id.clone() }, &agent).await);
    assert!(!paths.uploads.join(format!("{id}.import")).exists(), "upload removed");
    let AgentResponse::Tables { tables } = handle(AgentCommand::DbTables { site: site.clone(), db: db.clone() }, &agent).await else { panic!() };
    assert_eq!(tables.len(), 1);
    assert_eq!(tables[0].name, "posts");

    // a dump cannot reach other databases
    let id = upload(&paths, b"USE mysql;\nCREATE TABLE evil (x INT);\n");
    let r = handle(AgentCommand::ImportDatabase { site: site.clone(), db: db.clone(), password: PW.into(), upload: id }, &agent).await;
    assert!(matches!(&r, AgentResponse::Error { message } if message.contains("import failed")), "{r:?}");

    // gzip import
    let plain = d.path().join("x.sql");
    std::fs::write(&plain, "INSERT INTO posts VALUES (3,'gz');\n").unwrap();
    let gz = std::process::Command::new("gzip").arg("-c").arg(&plain).output().unwrap().stdout;
    let id = upload(&paths, &gz);
    ok(handle(AgentCommand::ImportDatabase { site: site.clone(), db: db.clone(), password: PW.into(), upload: id }, &agent).await);
    let n = databases::sql(host.as_ref(), &format!("SELECT COUNT(*) FROM `{db}`.posts;")).unwrap();
    assert_eq!(n.trim(), "3");

    // list, export
    let AgentResponse::Databases { dbs } = handle(AgentCommand::ListDatabases { site: site.clone() }, &agent).await else { panic!() };
    assert_eq!(dbs.len(), 1);
    assert_eq!(dbs[0].tables, 1);
    let AgentResponse::File { file, size } = handle(AgentCommand::ExportDatabase { site: site.clone(), db: db.clone() }, &agent).await else { panic!() };
    assert!(file.starts_with("export-") && size > 100);
    let dump = std::process::Command::new("gzip").args(["-dc"]).arg(paths.uploads.join(&file)).output().unwrap().stdout;
    assert!(String::from_utf8_lossy(&dump).contains("INSERT INTO `posts`"));

    // password change: the old one stops working
    ok(handle(AgentCommand::SetDbPassword { site: site.clone(), db: db.clone(), password: "Zyxwvutsrqponmlk9876".into() }, &agent).await);
    let id = upload(&paths, b"SELECT 1;");
    let r = handle(AgentCommand::ImportDatabase { site: site.clone(), db: db.clone(), password: PW.into(), upload: id }, &agent).await;
    assert!(matches!(r, AgentResponse::Error { .. }));

    // site backups carry the database; restore brings it back
    let b = sites::create_backup(host.as_ref(), &paths, &site, BackupReason::Manual).unwrap();
    databases::sql(host.as_ref(), &format!("DROP TABLE `{db}`.posts;")).unwrap();
    let msg = sites::restore_backup(host.as_ref(), &paths, &site, &b.file).unwrap();
    assert!(msg.contains("1 database"), "{msg}");
    let n = databases::sql(host.as_ref(), &format!("SELECT COUNT(*) FROM `{db}`.posts;")).unwrap();
    assert_eq!(n.trim(), "3");

    // drop leaves nothing of it on the server, its dumps neither
    ok(handle(AgentCommand::DropDatabase { site: site.clone(), db: db.clone() }, &agent).await);
    assert!(!std::fs::read_dir(paths.backups.join(&site)).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(&format!("db-{db}-"))));
    let AgentResponse::Databases { dbs } = handle(AgentCommand::ListDatabases { site: site.clone() }, &agent).await else { panic!() };
    assert!(dbs.is_empty());

    // removing the site drops its databases
    ok(handle(AgentCommand::CreateDatabase { site: site.clone(), db: format!("{site}_two"), password: PW.into() }, &agent).await);
    ok(handle(AgentCommand::RemoveSite { name: site.clone() }, &agent).await);
    assert!(databases::site_databases(host.as_ref(), &site).unwrap().is_empty());
}

#[test]
fn wordpress_install_runs_wp_cli_as_site_user() {
    let d = tempfile::tempdir().unwrap();
    let paths = temp_paths(d.path(), true);
    let host = FakeHost::with_paths(true, &paths);
    sites::apply_site(&host, &paths, &spec("press", SiteKind::Wordpress)).unwrap();
    std::fs::create_dir_all(&paths.runtimes).unwrap();
    std::fs::write(paths.runtimes.join("wp-cli.phar"), "").unwrap();

    let msg = nanopanel_root_agent::wordpress::install(
        &host, &paths, "press", "press_wp", PW, "https://press.example.com", "My \"Blog\"", "admin", "me@example.com", "a long admin password",
    )
    .unwrap();
    assert!(msg.contains("WordPress is installed"), "{msg}");
    let docroot = paths.home_root.join("np_press/public");
    let cfg = std::fs::read_to_string(docroot.join("wp-config.php")).unwrap();
    assert!(cfg.contains("'DB_NAME', 'press_wp'"));
    assert!(!docroot.join("index.html").exists(), "placeholder removed");
    let calls = host.calls.lock().unwrap().clone();
    let wp: Vec<&String> = calls.iter().filter(|c| c.starts_with("run_as") && c.contains("wp-cli.phar")).collect();
    assert!(wp[0].contains("core download"));
    assert!(wp[1].contains("core install") && wp[1].contains("--title=My \"Blog\"") && wp[1].contains("--prompt=admin_password"));
    assert!(!calls.iter().any(|c| c.contains("a long admin password")), "password never on a command line");
    assert_eq!(host.stdins.lock().unwrap()[0], "a long admin password\n");

    // a second install is refused; tools work
    assert!(nanopanel_root_agent::wordpress::install(&host, &paths, "press", "press_wp", PW, "https://x.com", "t", "admin", "me@example.com", "a long admin password").is_err());
    let out = nanopanel_root_agent::wordpress::cli(&host, &paths, "press", &WpAction::SearchReplace { from: "http://a".into(), to: "https://a".into(), dry_run: true }).unwrap();
    assert_eq!(out, "Done.");
    let last = host.calls.lock().unwrap().last().unwrap().clone();
    assert!(last.contains("search-replace http://a https://a") && last.contains("--dry-run"), "{last}");
    // not for other kinds
    sites::apply_site(&host, &paths, &spec("plain", SiteKind::Static)).unwrap();
    assert!(nanopanel_root_agent::wordpress::cli(&host, &paths, "plain", &WpAction::Info).is_err());
}

#[test]
fn wordpress_one_time_login_is_armed_as_site_user() {
    let d = tempfile::tempdir().unwrap();
    let paths = temp_paths(d.path(), true);
    let host = FakeHost::with_paths(true, &paths);
    sites::apply_site(&host, &paths, &spec("press", SiteKind::Wordpress)).unwrap();
    std::fs::create_dir_all(&paths.runtimes).unwrap();
    std::fs::write(paths.runtimes.join("wp-cli.phar"), "").unwrap();
    let hash = "a".repeat(64);
    // not installed yet
    assert!(nanopanel_root_agent::wordpress::arm_login(&host, &paths, "press", "admin", &hash).is_err());
    let docroot = paths.home_root.join("np_press/public");
    std::fs::write(docroot.join("wp-config.php"), "<?php\n").unwrap();
    // bad input
    assert!(nanopanel_root_agent::wordpress::arm_login(&host, &paths, "press", "--admin", &hash).is_err());
    assert!(nanopanel_root_agent::wordpress::arm_login(&host, &paths, "press", "admin", "xyz").is_err());
    assert!(nanopanel_root_agent::wordpress::arm_login(&host, &paths, "press", "admin", &"A".repeat(64)).is_err());

    nanopanel_root_agent::wordpress::arm_login(&host, &paths, "press", "admin", &hash).unwrap();
    let plugin = std::fs::read_to_string(docroot.join("wp-content/mu-plugins/nanopanel-login.php")).unwrap();
    assert!(plugin.contains("hash_equals") && plugin.contains("delete_option('nanopanel_login')"));
    let calls = host.calls.lock().unwrap().clone();
    let last = calls.iter().rev().find(|c| c.contains("wp-cli.phar")).unwrap();
    assert!(last.contains(&format!("option update nanopanel_login {hash}|admin|")), "{last}");
    assert!(last.contains("--autoload=no"));
    // only for WordPress
    sites::apply_site(&host, &paths, &spec("plain", SiteKind::Static)).unwrap();
    assert!(nanopanel_root_agent::wordpress::arm_login(&host, &paths, "plain", "admin", &hash).is_err());
}

/// Runs the must-use plugin under plain PHP with stand-ins for the few
/// WordPress functions it calls.
#[test]
fn wordpress_login_plugin_checks_token_once() {
    if std::process::Command::new("php").arg("-v").output().is_err() {
        eprintln!("php not installed, skipping");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let plugin = d.path().join("plugin.php");
    std::fs::write(&plugin, include_str!("../src/wp_login.php")).unwrap();
    let harness = r#"<?php
define('ABSPATH', '/');
$GLOBALS['opt'] = $argv[2] === '' ? false : $argv[2];
$GLOBALS['init'] = null;
function add_action($h, $f, $p = 10) { if ($h === 'init') { $GLOBALS['init'] = $f; } }
function do_action() {}
function nocache_headers() {}
function get_option($k) { return $k === 'nanopanel_login' ? $GLOBALS['opt'] : false; }
function delete_option($k) { $GLOBALS['opt'] = false; echo "deleted\n"; }
function wp_unslash($v) { return $v; }
function wp_die($m) { echo "DIE\n"; exit(0); }
class U { public $ID = 7; public $user_login = 'admin'; }
function get_user_by($f, $v) { return $v === 'admin' || $v === 'editor' ? new U() : false; }
function user_can($u, $c) { return $GLOBALS['who'] !== 'editor'; }
function wp_set_current_user($id) {}
function wp_set_auth_cookie($id) { echo "COOKIE $id\n"; }
function is_ssl() { return true; }
function admin_url() { return '/wp-admin/'; }
function wp_safe_redirect($u) { echo "REDIRECT $u\n"; }
$GLOBALS['who'] = explode('|', $argv[2] . '||')[1];
$_GET['nanopanel_login'] = $argv[1];
require $argv[3];
($GLOBALS['init'])();
"#;
    let h = d.path().join("h.php");
    std::fs::write(&h, harness).unwrap();
    let run = |token: &str, opt: &str| -> String {
        let o = std::process::Command::new("php").arg(&h).arg(token).arg(opt).arg(&plugin).output().unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
    };
    use sha2::Digest;
    let token = "0123456789abcdef";
    let hash: String = sha2::Sha256::digest(token.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let good = format!("{hash}|admin|{}", now + 60);
    let out = run(token, &good);
    assert!(out.contains("deleted") && out.contains("COOKIE 7") && out.contains("REDIRECT /wp-admin/"), "{out}");
    // wrong token, expired, no armed link, not an admin: refused, and the link is gone
    for (t, o) in [("wrong", good.clone()), (token, format!("{hash}|admin|{}", now - 1)), (token, String::new()), (token, format!("{hash}|editor|{}", now + 60))] {
        let out = run(t, &o);
        assert!(out.contains("DIE") && !out.contains("COOKIE"), "{t} {o}: {out}");
    }
}

#[test]
fn app_admin_login_and_reset_rules() {
    use nanopanel_core::admin::AdminAction;
    use nanopanel_root_agent::app_admin;
    let d = tempfile::tempdir().unwrap();
    let paths = temp_paths(d.path(), true);
    let host = FakeHost::with_paths(true, &paths);
    sites::apply_site(&host, &paths, &spec("lara", SiteKind::Laravel)).unwrap();
    sites::apply_site(&host, &paths, &spec("plain", SiteKind::Static)).unwrap();
    let arm = AdminAction::ArmLogin { user: "me@example.com".into(), token_hash: "b".repeat(64) };
    app_admin::run(&host, &paths, "lara", &arm).unwrap();
    let rec = std::fs::read_to_string(paths.home_root.join("np_lara/.nanopanel/admin-login")).unwrap();
    assert!(rec.starts_with(&format!("{}|me@example.com|", "b".repeat(64))), "{rec}");
    // a second arm replaces the first
    app_admin::run(&host, &paths, "lara", &AdminAction::ArmLogin { user: "other".into(), token_hash: "c".repeat(64) }).unwrap();
    assert!(std::fs::read_to_string(paths.home_root.join("np_lara/.nanopanel/admin-login")).unwrap().contains("|other|"));
    // not for static sites or WordPress; bad input refused
    assert!(app_admin::run(&host, &paths, "plain", &arm).is_err());
    assert!(app_admin::run(&host, &paths, "lara", &AdminAction::ArmLogin { user: "x y".into(), token_hash: "b".repeat(64) }).is_err());
    let reset = AdminAction::ResetPassword { user: "admin".into(), password: "a long new password".into(), command: Some("node r.js; rm -rf /".into()) };
    assert!(app_admin::run(&host, &paths, "lara", &reset).is_err());
}

/// Runs the Laravel helper under plain PHP against a tiny stand-in for
/// Laravel (autoload + bootstrap + a User model).
#[test]
fn laravel_admin_script_lists_and_resets() {
    if std::process::Command::new("php").arg("-v").output().is_err() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let app = d.path();
    std::fs::create_dir_all(app.join("vendor")).unwrap();
    std::fs::create_dir_all(app.join("bootstrap")).unwrap();
    std::fs::write(app.join("vendor/autoload.php"), r#"<?php
namespace Illuminate\Contracts\Console { interface Kernel {} }
namespace Illuminate\Support\Facades {
  class Hash { static function make($p) { return 'hashed:' . $p; } }
  class Schema { static function hasColumn($t, $c) { return $c === 'name'; } }
}
namespace {
  function config($k) { return 'User'; }
  class Q { public $w = []; function where($c, $v) { $this->w[] = [$c, $v]; return $this; }
    function orderBy($c) { return $this; } function limit($n) { return $this; }
    function get() { return User::$all; }
    function first() { foreach (User::$all as $u) { foreach ($this->w as [$c, $v]) { if ($u->$c === $v) return $u; } } return null; } }
  class User { static $all = []; public $email; public $name; public $password = 'old';
    function __construct($e = null, $n = null) { $this->email = $e; $this->name = $n; }
    static function query() { return new Q(); } function getTable() { return 'users'; } function getKeyName() { return 'id'; } function getKey() { return 1; }
    function save() { file_put_contents(getcwd() . '/saved', $this->email . ' ' . $this->password); } }
  User::$all = [new User('a@x.com', 'alice'), new User('b@x.com', 'bob')];
}
"#).unwrap();
    std::fs::write(app.join("bootstrap/app.php"), "<?php return new class { function make($c) { return new class { function bootstrap() {} }; } };").unwrap();
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/src/laravel_admin.php");
    let run = |input: &str| {
        use std::io::Write;
        let mut c = std::process::Command::new("php").arg(script).current_dir(app).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
        c.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        let o = c.wait_with_output().unwrap();
        (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr))
    };
    let (ok, out) = run(r#"{"action":"list"}"#);
    assert!(ok && out.contains("a@x.com") && out.contains("b@x.com"), "{out}");
    let (ok, out) = run(r#"{"action":"reset","user":"bob","password":"a long new password"}"#);
    assert!(ok, "{out}");
    assert_eq!(std::fs::read_to_string(app.join("saved")).unwrap(), "b@x.com hashed:a long new password");
    let (ok, out) = run(r#"{"action":"reset","user":"nobody","password":"a long new password"}"#);
    assert!(!ok && out.contains("No user"), "{out}");
}
