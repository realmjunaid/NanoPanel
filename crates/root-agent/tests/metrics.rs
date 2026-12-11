//! Phase 9: monitoring samples (traffic from the access log, rotation).

use std::io::Write;
use std::sync::Arc;

use nanopanel_core::protocol::{AgentCommand, AgentResponse, SiteSample};
use nanopanel_core::site::{SiteKind, SiteSpec};
use nanopanel_root_agent::sites::{self, Paths};
use nanopanel_root_agent::testing::{temp_paths, FakeHost};
use nanopanel_root_agent::{handle, Agent, Systemd};

fn spec(name: &str) -> SiteSpec {
    SiteSpec { name: name.into(), kind: SiteKind::Static, domains: vec![format!("{name}.example.com")], www_redirect: false, php: None, upload_mb: 64, max_exec_secs: 60, php_memory_mb: 256, ssl: false, app: None, limits: None, container: None }
}

async fn sample(a: &Arc<Agent>) -> SiteSample {
    match handle(AgentCommand::MetricsSample, a).await {
        AgentResponse::Samples { samples } => samples.into_iter().find(|s| s.name == "mon").unwrap(),
        other => panic!("{other:?}"),
    }
}

fn line(status: u16, bytes: u64) -> String {
    format!("10.0.0.1 - - [08/Dec/2026:10:00:00 +0000] \"GET / HTTP/1.1\" {status} {bytes} \"-\" \"t\"\n")
}

fn append(paths: &Paths, text: &str) {
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(paths.nginx_logs.join("np-mon.access.log")).unwrap();
    f.write_all(text.as_bytes()).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn traffic_is_counted_once_and_survives_rotation() {
    let d = tempfile::tempdir().unwrap();
    let paths = temp_paths(d.path(), false);
    std::fs::create_dir_all(&paths.nginx_logs).unwrap();
    let h = Arc::new(FakeHost::with_paths(false, &paths));
    sites::apply_site(h.as_ref(), &paths, &spec("mon")).unwrap();
    let a = Agent::new(Arc::new(Systemd), h, paths.clone());

    // history from before the first sample is not counted
    append(&paths, &line(200, 1000));
    let s = sample(&a).await;
    assert_eq!((s.requests, s.app_state), (0, None));
    assert!(s.disk_bytes.is_some());

    append(&paths, &(line(200, 100) + &line(503, 50) + "10.0.0.1 - - [08/Dec/2026:10:00:00 +0000] \"GET /half"));
    let s = sample(&a).await;
    assert_eq!((s.requests, s.bytes_out, s.errors_5xx), (2, 150, 1));

    // the half line is finished and counted next time
    append(&paths, " HTTP/1.1\" 200 7 \"-\" \"t\"\n");
    assert_eq!(sample(&a).await.requests, 1);
    assert_eq!(sample(&a).await.requests, 0);

    // logrotate: a new file under the same name is read from the start
    std::fs::rename(paths.nginx_logs.join("np-mon.access.log"), paths.nginx_logs.join("np-mon.access.log.1")).unwrap();
    append(&paths, &line(404, 10));
    let s = sample(&a).await;
    assert_eq!((s.requests, s.bytes_out, s.errors_5xx), (1, 10, 0));
}
