//! Site lifecycle tests with a fake host: real files in a temp dir, real
//! `tar`, fake useradd/nginx/OLS. A separate test checks the generated Nginx
//! config with the real `nginx -t` when Nginx is installed.

use std::path::Path;

use nanopanel_core::site::{render_nginx, BackupReason, PhpVersion, SiteKind, SiteSpec};
use nanopanel_root_agent::testing::{temp_paths, FakeHost};
use nanopanel_root_agent::sites::{self, Paths};

type Fake = FakeHost;

fn setup(ols: bool) -> (tempfile::TempDir, Paths, Fake) {
    let d = tempfile::tempdir().unwrap();
    let paths = temp_paths(d.path(), ols);
    let h = FakeHost::with_paths(ols, &paths);
    (d, paths, h)
}

fn spec(name: &str, kind: SiteKind, domain: &str) -> SiteSpec {
    SiteSpec {
        name: name.into(),
        kind,
        domains: vec![domain.into()],
        www_redirect: true,
        php: kind.is_php().then_some(PhpVersion::Php83),
        upload_mb: 64,
        max_exec_secs: 60, php_memory_mb: 256,
        ssl: false,
        app: None,
        limits: None,
        container: None,
    }
}

#[test]
fn static_site_lifecycle_with_backup_restore() {
    let (_d, paths, h) = setup(false);
    let s = spec("blog", SiteKind::Static, "example.com");
    sites::apply_site(&h, &paths, &s).unwrap();
    let home = paths.home_root.join("np_blog");
    assert!(home.join("public/index.html").exists());
    assert!(paths.nginx_conf_dir.join("np-blog.conf").exists());
    assert!(h.calls.lock().unwrap().iter().any(|c| c.starts_with("Systemctl reload nginx")));

    // backup, change a file, restore
    std::fs::write(home.join("public/index.html"), "v1").unwrap();
    let b = sites::create_backup(&h, &paths, "blog", BackupReason::Manual).unwrap();
    assert!(b.size > 0);
    std::fs::write(home.join("public/index.html"), "v2").unwrap();
    std::fs::write(home.join("public/new.txt"), "x").unwrap();
    sites::restore_backup(&h, &paths, "blog", &b.file).unwrap();
    assert_eq!(std::fs::read_to_string(home.join("public/index.html")).unwrap(), "v1");
    assert!(!home.join("public/new.txt").exists());
    let list = sites::list_backups(&paths, "blog").unwrap();
    assert_eq!(list.len(), 2, "manual + pre-restore");
    assert!(list.iter().any(|x| x.reason == BackupReason::PreRestore));

    // remove: nothing of it stays on the server, backups and logs included
    std::fs::create_dir_all(&paths.nginx_logs).unwrap();
    for f in ["np-blog.access.log", "np-blog.error.log.1.gz", "np-blogger.access.log"] {
        std::fs::write(paths.nginx_logs.join(f), "x").unwrap();
    }
    let r = sites::remove_site(&h, &paths, "blog").unwrap();
    assert!(r.contains("deleted from the server"), "{r}");
    assert!(!home.exists());
    assert!(!paths.nginx_conf_dir.join("np-blog.conf").exists());
    assert!(!paths.backups.join("blog").exists(), "backups removed too");
    assert!(!paths.nginx_logs.join("np-blog.access.log").exists() && !paths.nginx_logs.join("np-blog.error.log.1.gz").exists());
    assert!(paths.nginx_logs.join("np-blogger.access.log").exists(), "another site's log stays");
    assert!(!paths.state.join("blog.json").exists());
    assert!(!h.users.lock().unwrap().contains("np_blog"));
}

#[test]
fn nginx_failure_rolls_back() {
    let (_d, paths, h) = setup(false);
    let mut s = spec("shop", SiteKind::Static, "shop.example.com");
    sites::apply_site(&h, &paths, &s).unwrap();
    let conf = paths.nginx_conf_dir.join("np-shop.conf");
    let before = std::fs::read_to_string(&conf).unwrap();
    *h.nginx_fails.lock().unwrap() = true;
    s.domains = vec!["other.example.com".into()];
    let err = sites::apply_site(&h, &paths, &s).unwrap_err();
    assert!(err.contains("Nginx rejected"), "{err}");
    assert_eq!(std::fs::read_to_string(&conf).unwrap(), before, "old config restored");
}

#[test]
fn domain_belongs_to_one_site() {
    let (_d, paths, h) = setup(false);
    sites::apply_site(&h, &paths, &spec("one", SiteKind::Static, "example.com")).unwrap();
    let err = sites::apply_site(&h, &paths, &spec("two", SiteKind::Static, "example.com")).unwrap_err();
    assert!(err.contains("already used"), "{err}");
    // www alias of another site also counts
    let mut s = spec("three", SiteKind::Static, "www.example.com");
    s.www_redirect = false;
    assert!(sites::apply_site(&h, &paths, &s).is_err());
}

#[test]
fn php_needs_ols_and_writes_vhost() {
    let (_d, paths, h) = setup(false);
    let err = sites::apply_site(&h, &paths, &spec("wpsite", SiteKind::Wordpress, "wp.example.com")).unwrap_err();
    assert!(err.contains("OpenLiteSpeed is not installed"), "{err}");

    let (_d2, paths, h) = setup(true);
    let mut s = spec("wpsite", SiteKind::Wordpress, "wp.example.com");
    s.php = Some(PhpVersion::Php74);
    let err = sites::apply_site(&h, &paths, &s).unwrap_err();
    assert!(err.contains("PHP 7.4 is not installed"), "{err}");

    let s = spec("wpsite", SiteKind::Wordpress, "wp.example.com");
    sites::apply_site(&h, &paths, &s).unwrap();
    let main = std::fs::read_to_string(paths.ols_root.join("conf/httpd_config.conf")).unwrap();
    // the server settings are kept; the lockdown adds the proxy-header line above them
    assert!(main.starts_with("useIpInProxyHeader        2\nserverName test\n"), "{main}");
    assert!(main.contains("virtualhost np_wpsite"));
    assert!(paths.ols_root.join("conf/vhosts/np_wpsite/vhconf.conf").exists());

    // OLS test failure rolls back httpd_config and nginx
    *h.ols_fails.lock().unwrap() = true;
    let s2 = spec("lara", SiteKind::Laravel, "lara.example.com");
    let err = sites::apply_site(&h, &paths, &s2).unwrap_err();
    assert!(err.contains("OpenLiteSpeed rejected"), "{err}");
    let after = std::fs::read_to_string(paths.ols_root.join("conf/httpd_config.conf")).unwrap();
    assert_eq!(after, main);
    assert!(!paths.nginx_conf_dir.join("np-lara.conf").exists());
    *h.ols_fails.lock().unwrap() = false;

    // removing the PHP site removes it from OLS
    sites::remove_site(&h, &paths, "wpsite").unwrap();
    let main = std::fs::read_to_string(paths.ols_root.join("conf/httpd_config.conf")).unwrap();
    assert!(!main.contains("virtualhost np_wpsite"));
    assert!(!paths.ols_root.join("conf/vhosts/np_wpsite").exists());
}

#[test]
fn backup_names_cannot_escape() {
    let (_d, paths, h) = setup(false);
    sites::apply_site(&h, &paths, &spec("blog", SiteKind::Static, "example.com")).unwrap();
    for bad in ["../../etc/shadow", "blog-20261209-010203-manual.tar.gz/../../x", "/etc/passwd"] {
        assert!(sites::restore_backup(&h, &paths, "blog", bad).is_err());
        assert!(sites::delete_backup(&paths, "blog", bad).is_err());
    }
    assert!(sites::list_backups(&paths, "../etc").is_err());
    assert!(sites::remove_site(&h, &paths, "../../etc").is_err());
}

#[test]
fn symlinked_home_is_refused() {
    let (d, paths, h) = setup(false);
    std::os::unix::fs::symlink(d.path(), paths.home_root.join("np_evil")).unwrap();
    let err = sites::apply_site(&h, &paths, &spec("evil", SiteKind::Static, "evil.example.com")).unwrap_err();
    assert!(err.contains("not a folder") || err.contains("symlink"), "{err}");
}

#[test]
fn generated_nginx_config_passes_real_nginx_test() {
    if !Path::new("/usr/sbin/nginx").exists() {
        eprintln!("skipped: nginx not installed");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let common = d.path().join("00-common.conf");
    std::fs::write(&common, nanopanel_core::site::NGINX_COMMON).unwrap();
    let mut includes = format!("include {};\n", common.display());
    for (i, k) in [SiteKind::Static, SiteKind::Wordpress, SiteKind::Laravel, SiteKind::Node, SiteKind::Python].into_iter().enumerate() {
        let mut s = spec(&format!("site{i}"), k, &format!("s{i}.example.com"));
        if k.is_app() {
            s.app = Some(nanopanel_core::app::AppSpec {
                node: (k == SiteKind::Node).then_some(nanopanel_core::app::NodeVersion::V22),
                install_cmd: String::new(),
                build_cmd: String::new(),
                start_cmd: "node a.js".into(),
                port_a: 20000 + i as u16 * 2,
                port_b: 20001 + i as u16 * 2,
                health_path: "/".into(),
                worker_cmd: String::new(),
                scheduler_cmd: String::new(),
                active: Default::default(),
            });
        }
        s.domains.push(format!("alias{i}.example.org"));
        let f = d.path().join(format!("np-site{i}.conf"));
        std::fs::write(&f, render_nginx(&s).replace("/var/log/nginx/", &format!("{}/", d.path().display()))
            // the CI container has no IPv6; real servers do
            .replace("    listen [::]:80;\n", "")).unwrap();
        includes += &format!("include {};\n", f.display());
    }
    let main = format!(
        "pid {dir}/nginx.pid;\nerror_log {dir}/error.log;\nevents {{}}\nhttp {{\naccess_log off;\n{includes}}}\n",
        dir = d.path().display()
    );
    std::fs::write(d.path().join("nginx.conf"), main).unwrap();
    let out = std::process::Command::new("/usr/sbin/nginx")
        .args(["-t", "-p", d.path().to_str().unwrap(), "-c", d.path().join("nginx.conf").to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn apply_panel_domain_writes_and_removes_nginx() {
    use nanopanel_core::protocol::CertMethod;
    let (_d, paths, h) = setup(false);
    sites::apply_panel_domain(&h, &paths, Some("panel.example.com"), 8443, false).unwrap();
    let conf = paths.nginx_conf_dir.join("00-nanopanel-panel.conf");
    let text = std::fs::read_to_string(&conf).unwrap();
    assert!(text.contains("server_name panel.example.com;"));
    assert!(text.contains("acme-challenge"));
    assert!(!text.contains("listen 443"));

    *h.certbot_fails.lock().unwrap() = false;
    sites::issue_panel_cert(&h, &paths, "panel.example.com", 8443, CertMethod::Http, Some("me@example.com"), None).unwrap();
    let text = std::fs::read_to_string(&conf).unwrap();
    assert!(text.contains("listen 443 ssl http2;"));
    assert!(text.contains("proxy_pass https://127.0.0.1:8443;"));
    let call = h.calls.lock().unwrap().iter().rev().find(|c| c.starts_with("Certbot certonly")).cloned().unwrap();
    assert!(call.contains("-d panel.example.com") && call.contains("--cert-name np-panel"), "{call}");

    sites::apply_panel_domain(&h, &paths, None, 8443, false).unwrap();
    assert!(!conf.exists());
    assert!(h.calls.lock().unwrap().iter().any(|c| c.contains("delete") && c.contains("np-panel")));
}

const TCP_HEADER: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";
// 0.0.0.0:8088 LISTEN (the stock OpenLiteSpeed listener) and 127.0.0.1:8443 LISTEN
// 0.0.0.0:7080 LISTEN (OpenLiteSpeed WebAdmin open to the internet)
const TCP_ADMIN: &str = "   0: 00000000:1BA8 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 1 1 0 100 0 0 10 0\n";
const TCP_STALE: &str = "   0: 00000000:1F98 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 1 1 0 100 0 0 10 0\n   1: 0100007F:20FB 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 2 1 0 100 0 0 10 0\n";

#[test]
fn ols_gets_a_full_restart_when_the_old_public_listener_survives() {
    let (_d, paths, h) = setup(true);
    std::fs::create_dir_all(&paths.proc_net).unwrap();
    let tcp = paths.proc_net.join("tcp");
    std::fs::write(&tcp, format!("{TCP_HEADER}{TCP_STALE}")).unwrap();
    sites::apply_site(&h, &paths, &spec("wpsite", SiteKind::Wordpress, "wp.example.com")).unwrap();
    let calls = h.calls.lock().unwrap().clone();
    let at = |c: &str| calls.iter().position(|x| x == c).unwrap_or_else(|| panic!("{c} not run: {calls:?}"));
    assert!(at("Systemctl reload lshttpd.service") < at("Systemctl restart lshttpd.service"), "{calls:?}");
    assert!(!std::fs::read_to_string(&tcp).unwrap().contains(":1F98"));

    // a healthy server keeps the cheap graceful reload
    h.calls.lock().unwrap().clear();
    sites::apply_site(&h, &paths, &spec("wpsite", SiteKind::Wordpress, "wp.example.com")).unwrap();
    let calls = h.calls.lock().unwrap().clone();
    assert!(calls.iter().any(|c| c == "Systemctl reload lshttpd.service"), "{calls:?}");
    assert!(!calls.iter().any(|c| c == "Systemctl restart lshttpd.service"), "{calls:?}");

    // if the public socket will not go away, say so instead of reporting success
    std::fs::write(&tcp, format!("{TCP_HEADER}{TCP_STALE}")).unwrap();
    *h.ols_socket_sticks.lock().unwrap() = true;
    let err = sites::apply_site(&h, &paths, &spec("wpsite", SiteKind::Wordpress, "wp.example.com")).unwrap_err();
    assert!(err.contains("8088"), "{err}");
}

#[test]
fn ols_is_never_restarted_with_lswsctrl() {
    // Seen on the real VPS: the agent's private /tmp hides OpenLiteSpeed's pid
    // file, so `lswsctrl restart` started a second copy that died ("address
    // already in use") and the old one kept the old config: new sites got 404.
    let (_d, paths, h) = setup(true);
    sites::apply_site(&h, &paths, &spec("wpsite", SiteKind::Wordpress, "wp.example.com")).unwrap();
    sites::remove_site(&h, &paths, "wpsite").unwrap();
    let calls = h.calls.lock().unwrap().clone();
    assert!(!calls.iter().any(|c| c.starts_with("Lswsctrl")), "{calls:?}");
}

#[test]
fn agent_start_repairs_a_public_ols_listener_once() {
    let (_d, paths, h) = setup(true);
    sites::apply_site(&h, &paths, &spec("wpsite", SiteKind::Wordpress, "wp.example.com")).unwrap();
    let restarted = |h: &nanopanel_root_agent::testing::FakeHost| h.calls.lock().unwrap().iter().any(|c| c == "Systemctl restart lshttpd.service");
    // nothing to do on a healthy server
    h.calls.lock().unwrap().clear();
    assert_eq!(sites::secure_ols_on_start(&h, &paths), Ok(false));
    assert!(!restarted(&h));
    // the stale public listener (8088 or the 7080 WebAdmin): rewrite and fully restart
    std::fs::create_dir_all(&paths.proc_net).unwrap();
    std::fs::write(paths.proc_net.join("tcp"), format!("{TCP_HEADER}{TCP_ADMIN}")).unwrap();
    assert_eq!(sites::secure_ols_on_start(&h, &paths), Ok(true));
    assert!(restarted(&h));
    let main = std::fs::read_to_string(paths.ols_root.join("conf/httpd_config.conf")).unwrap();
    assert!(main.contains("map                     np_wpsite wp.example.com"), "{main}");
    assert_eq!(sites::secure_ols_on_start(&h, &paths), Ok(false));
}

#[test]
fn agent_start_restarts_ols_running_an_old_config() {
    let (_d, paths, h) = setup(true);
    sites::apply_site(&h, &paths, &spec("wpsite", SiteKind::Wordpress, "wp.example.com")).unwrap();
    // OpenLiteSpeed started an hour before its config last changed
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    *h.ols_started.lock().unwrap() = Some(now - 3600);
    h.calls.lock().unwrap().clear();
    assert_eq!(sites::secure_ols_on_start(&h, &paths), Ok(true));
    assert!(h.calls.lock().unwrap().iter().any(|c| c == "Systemctl restart lshttpd.service"));
    // started after the change now: left alone
    assert_eq!(sites::secure_ols_on_start(&h, &paths), Ok(false));
}

#[test]
fn agent_start_rewrites_an_ols_section_from_an_older_panel() {
    // Before v0.4.1 every PHP vhost had allowSymbolLink 0, so Laravel's
    // public/storage link answered 403 and uploaded images were broken.
    let (_d, paths, h) = setup(true);
    sites::apply_site(&h, &paths, &spec("shop", SiteKind::Laravel, "shop.example.com")).unwrap();
    let conf = paths.ols_root.join("conf/httpd_config.conf");
    let old = std::fs::read_to_string(&conf).unwrap().replace("allowSymbolLink         2", "allowSymbolLink         0");
    std::fs::write(&conf, old).unwrap();
    h.calls.lock().unwrap().clear();
    assert_eq!(sites::secure_ols_on_start(&h, &paths), Ok(true));
    let main = std::fs::read_to_string(&conf).unwrap();
    assert!(main.contains("allowSymbolLink         2"), "{main}");
    assert!(!main.contains("allowSymbolLink         0"), "{main}");
    assert!(h.calls.lock().unwrap().iter().any(|c| c == "Systemctl restart lshttpd.service"));
    // up to date now: left alone
    assert_eq!(sites::secure_ols_on_start(&h, &paths), Ok(false));
}

#[test]
fn issue_cert_can_leave_out_www_without_dns() {
    use nanopanel_core::protocol::CertMethod;
    let (_d, paths, h) = setup(false);
    sites::apply_site(&h, &paths, &spec("blog", SiteKind::Static, "alhadi.example.com")).unwrap();
    let www = vec!["www.alhadi.example.com".to_string()];
    let msg = sites::issue_cert(&h, &paths, "blog", CertMethod::Http, None, None, &www).unwrap();
    let call = h.calls.lock().unwrap().iter().rev().find(|c| c.starts_with("Certbot certonly")).cloned().unwrap();
    assert!(call.contains("-d alhadi.example.com"), "{call}");
    assert!(!call.contains("www.alhadi"), "{call}");
    assert!(msg.contains("alhadi.example.com") && !msg.contains("www."), "{msg}");
    assert!(std::fs::read_to_string(paths.nginx_conf_dir.join("np-blog.conf")).unwrap().contains("listen 443 ssl http2;"));
    // the primary domain can never be left out, and only the site's own hosts can be named
    let primary = vec!["alhadi.example.com".to_string()];
    assert!(sites::issue_cert(&h, &paths, "blog", CertMethod::Http, None, None, &primary).is_err());
    let other = vec!["evil.example.net".to_string()];
    assert!(sites::issue_cert(&h, &paths, "blog", CertMethod::Http, None, None, &other).is_err());
}

#[test]
fn issue_cert_switches_site_to_https() {
    use nanopanel_core::protocol::CertMethod;
    let (_d, paths, h) = setup(false);
    sites::apply_site(&h, &paths, &spec("blog", SiteKind::Static, "example.com")).unwrap();

    *h.certbot_fails.lock().unwrap() = true;
    let err = sites::issue_cert(&h, &paths, "blog", CertMethod::Http, None, None, &[]).unwrap_err();
    assert!(err.contains("did not issue") && err.contains("acme-challenge"), "{err}");
    assert!(!std::fs::read_to_string(paths.nginx_conf_dir.join("np-blog.conf")).unwrap().contains("443"), "still HTTP");
    *h.certbot_fails.lock().unwrap() = false;

    sites::issue_cert(&h, &paths, "blog", CertMethod::Http, Some("me@example.com"), None, &[]).unwrap();
    let conf = std::fs::read_to_string(paths.nginx_conf_dir.join("np-blog.conf")).unwrap();
    assert!(conf.contains("listen 443 ssl http2;"));
    let call = h.calls.lock().unwrap().iter().rev().find(|c| c.starts_with("Certbot certonly")).cloned().unwrap();
    assert!(call.contains("-d example.com -d www.example.com"), "{call}");
    assert!(call.contains("--webroot"), "{call}");
    assert!(call.contains("--email me@example.com"));

    let info = sites::cert_status(&h, &paths, "blog").unwrap();
    assert!(info.exists);
    assert_eq!(info.names, vec!["example.com", "www.example.com"]);
    assert!(info.not_after.unwrap() > 0);

    // bad email / token never reach certbot
    assert!(sites::issue_cert(&h, &paths, "blog", CertMethod::Http, Some("x\n--foo"), None, &[]).is_err());
    let err = sites::issue_cert(&h, &paths, "blog", CertMethod::Cloudflare, None, Some("bad token\ndns_cloudflare_email = x"), &[]).unwrap_err();
    assert!(err.contains("Cloudflare"), "{err}");
    sites::issue_cert(&h, &paths, "blog", CertMethod::Cloudflare, None, Some("abcdefghijklmnopqrstuvwxyz0123456789"), &[]).unwrap();
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&paths.cloudflare_ini).unwrap().permissions().mode() & 0o777, 0o600);

    // removing the site deletes the certificate
    sites::remove_site(&h, &paths, "blog").unwrap();
    assert!(h.calls.lock().unwrap().iter().any(|c| c.starts_with("Certbot delete --non-interactive --cert-name np-blog")));
}

#[test]
fn ssl_nginx_config_passes_real_nginx_test() {
    if !Path::new("/usr/sbin/nginx").exists() {
        eprintln!("skipped: nginx not installed");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let mut s = spec("site", SiteKind::Wordpress, "example.com");
    s.ssl = true;
    let live = d.path().join("live/np-site");
    std::fs::create_dir_all(&live).unwrap();
    let ok = std::process::Command::new("openssl")
        .args(["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-days", "1", "-subj", "/CN=example.com", "-keyout"])
        .arg(live.join("privkey.pem"))
        .arg("-out")
        .arg(live.join("fullchain.pem"))
        .status()
        .unwrap();
    assert!(ok.success());
    let conf = render_nginx(&s)
        .replace("/etc/letsencrypt/live/", &format!("{}/live/", d.path().display()))
        .replace("/var/log/nginx/", &format!("{}/", d.path().display()))
        .replace("    listen [::]:80;\n", "")
        .replace("    listen [::]:443 ssl http2;\n", "");
    std::fs::write(d.path().join("site.conf"), conf).unwrap();
    let main = format!(
        "pid {dir}/nginx.pid;\nerror_log {dir}/error.log;\nevents {{}}\nhttp {{\naccess_log off;\ninclude {dir}/site.conf;\n}}\n",
        dir = d.path().display()
    );
    std::fs::write(d.path().join("nginx.conf"), main).unwrap();
    let out = std::process::Command::new("/usr/sbin/nginx")
        .args(["-t", "-p", d.path().to_str().unwrap(), "-c", d.path().join("nginx.conf").to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn dns_probe_file_is_one_time_and_old_ones_go() {
    let (_d, paths, _h) = setup(false);
    let a = sites::write_dns_probe(&paths).unwrap();
    let b = sites::write_dns_probe(&paths).unwrap();
    assert_eq!(a.len(), 32);
    assert_ne!(a, b, "a new token every time");
    let dir = paths.acme_webroot.join(".well-known/acme-challenge");
    let file = dir.join(format!("nanopanel-probe-{a}"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), a);
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o644, "Nginx must read it");
    // files older than ten minutes are removed; certbot's own files are left alone
    let old = std::fs::File::options().write(true).open(&file).unwrap();
    old.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600)).unwrap();
    std::fs::write(dir.join("certbot-token"), "x").unwrap();
    sites::write_dns_probe(&paths).unwrap();
    assert!(!file.exists());
    assert!(dir.join(format!("nanopanel-probe-{b}")).exists());
    assert!(dir.join("certbot-token").exists());
}

#[test]
fn https_sites_from_older_versions_get_the_dns_check_location() {
    let (_d, paths, h) = setup(false);
    let mut s = spec("shop", SiteKind::Static, "shop.example.com");
    sites::apply_site(&h, &paths, &s).unwrap();
    s.ssl = true;
    sites::apply_site(&h, &paths, &s).unwrap();
    let conf = paths.nginx_conf("shop");
    assert!(std::fs::read_to_string(&conf).unwrap().contains("nanopanel-probe-"));
    // a config written by an older version: no check location
    let old = std::fs::read_to_string(&conf).unwrap().replace("/.well-known/acme-challenge/nanopanel-probe-", "/old-");
    std::fs::write(&conf, old).unwrap();
    assert_eq!(sites::add_dns_probe_on_start(&h, &paths), vec!["shop".to_string()]);
    assert!(std::fs::read_to_string(&conf).unwrap().contains("nanopanel-probe-"));
    // nothing to do the second time
    assert!(sites::add_dns_probe_on_start(&h, &paths).is_empty());
}
