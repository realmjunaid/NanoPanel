//! Phase 10: encrypted off-server copies through rclone (local-folder backend).

use std::sync::Arc;

use age::secrecy::ExposeSecret;
use nanopanel_core::backup::{RemoteDest, RemoteKind, RemoteOp};
use nanopanel_core::protocol::{AgentCommand, AgentResponse};
use nanopanel_core::site::{BackupReason, SiteKind, SiteSpec};
use nanopanel_root_agent::sites::{self, Paths};
use nanopanel_root_agent::testing::{temp_paths, FakeHost};
use nanopanel_root_agent::{handle, Agent, Systemd};

fn spec(name: &str) -> SiteSpec {
    SiteSpec { name: name.into(), kind: SiteKind::Static, domains: vec![format!("{name}.example.com")], www_redirect: false, php: None, upload_mb: 64, max_exec_secs: 60, php_memory_mb: 256, ssl: false, app: None, limits: None, container: None }
}

struct Mnt(std::path::PathBuf);
impl Drop for Mnt {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn setup() -> (tempfile::TempDir, Arc<Agent>, Paths, Mnt, RemoteDest, String) {
    let d = tempfile::tempdir().unwrap();
    let paths = temp_paths(d.path(), false);
    let h = Arc::new(FakeHost::with_paths(false, &paths));
    sites::apply_site(h.as_ref(), &paths, &spec("rem")).unwrap();
    std::fs::write(paths.home("rem").join("public/index.html"), "<h1>v1</h1>").unwrap();
    let mnt = Mnt(std::path::PathBuf::from(format!("/mnt/np-test-{}-{}", std::process::id(), d.path().file_name().unwrap().to_string_lossy())));
    std::fs::create_dir_all(&mnt.0).unwrap();
    let id = age::x25519::Identity::generate();
    let dest = RemoteDest {
        kind: RemoteKind::Folder { path: mnt.0.to_string_lossy().into() },
        prefix: "vps1".into(),
        recipient: id.to_public().to_string(),
        identity: Some(id.to_string().expose_secret().to_string()),
    };
    (d, Agent::new(Arc::new(Systemd), h, paths.clone()), paths, mnt, dest, id.to_string().expose_secret().to_string())
}

async fn remote(a: &Arc<Agent>, dest: &RemoteDest, op: RemoteOp) -> AgentResponse {
    handle(AgentCommand::Remote { dest: dest.clone(), op }, a).await
}

fn msg(r: AgentResponse) -> String {
    match r {
        AgentResponse::Done { message } | AgentResponse::Error { message } => message,
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn upload_list_download_restore_verify() {
    if !std::path::Path::new("/usr/bin/rclone").exists() {
        eprintln!("rclone not installed, skipped");
        return;
    }
    let (_d, a, paths, mnt, dest, _) = setup();
    let m = msg(remote(&a, &dest, RemoteOp::Test).await);
    assert!(m.starts_with("Connected"), "{m}");

    let AgentResponse::Backup { backup } = handle(AgentCommand::CreateBackup { name: "rem".into(), reason: BackupReason::Scheduled }, &a).await else { panic!() };
    let m = msg(remote(&a, &dest, RemoteOp::Upload { site: "rem".into(), file: backup.file.clone() }).await);
    assert!(m.starts_with("Copied"), "{m}");
    // stored encrypted under <folder>/<prefix>/<site>/
    let stored = mnt.0.join("vps1/rem").join(format!("{}.age", backup.file));
    let bytes = std::fs::read(&stored).unwrap();
    assert!(bytes.starts_with(b"age-encryption.org/v1"));
    // no temporary copies left behind
    assert!(std::fs::read_dir(paths.backups.join("rem")).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with('.')));

    let AgentResponse::RemoteFiles { files } = remote(&a, &dest, RemoteOp::List { site: "rem".into() }).await else { panic!() };
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].file, backup.file);
    assert_eq!(files[0].created_at, backup.created_at);

    let m = msg(remote(&a, &dest, RemoteOp::Verify { site: "rem".into(), file: backup.file.clone() }).await);
    assert!(m.starts_with("Restore test passed"), "{m}");

    // lose the local copy and the site's files, then bring both back
    msg(handle(AgentCommand::DeleteBackup { name: "rem".into(), file: backup.file.clone() }, &a).await);
    std::fs::write(paths.home("rem").join("public/index.html"), "broken").unwrap();
    let AgentResponse::Backup { backup: b2 } = remote(&a, &dest, RemoteOp::Download { site: "rem".into(), file: backup.file.clone() }).await else { panic!() };
    assert_eq!(b2.size, backup.size);
    assert!(msg(remote(&a, &dest, RemoteOp::Download { site: "rem".into(), file: backup.file.clone() }).await).contains("already"));
    msg(handle(AgentCommand::RestoreBackup { name: "rem".into(), file: backup.file.clone() }, &a).await);
    assert_eq!(std::fs::read_to_string(paths.home("rem").join("public/index.html")).unwrap(), "<h1>v1</h1>");

    // a wrong key cannot read it
    let mut wrong = dest.clone();
    let other = age::x25519::Identity::generate();
    wrong.identity = Some(other.to_string().expose_secret().to_string());
    assert!(msg(remote(&a, &wrong, RemoteOp::Verify { site: "rem".into(), file: backup.file.clone() }).await).contains("another key"));
    // a damaged copy fails the restore test
    let mut bad = bytes.clone();
    let n = bad.len() - 50;
    bad[n] ^= 0xff;
    std::fs::write(&stored, &bad).unwrap();
    assert!(msg(remote(&a, &dest, RemoteOp::Verify { site: "rem".into(), file: backup.file.clone() }).await).contains("damaged"));

    // retention: keep the newest 2 of 3
    for _ in 0..2 {
        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
        let AgentResponse::Backup { backup } = handle(AgentCommand::CreateBackup { name: "rem".into(), reason: BackupReason::Scheduled }, &a).await else { panic!() };
        msg(remote(&a, &dest, RemoteOp::Upload { site: "rem".into(), file: backup.file }).await);
    }
    assert!(msg(remote(&a, &dest, RemoteOp::Prune { site: "rem".into(), keep: 2 }).await).starts_with("1 old"));
    let AgentResponse::RemoteFiles { files } = remote(&a, &dest, RemoteOp::List { site: "rem".into() }).await else { panic!() };
    assert_eq!(files.len(), 2);
    assert!(files.iter().all(|f| f.file != backup.file), "the oldest one went");
    msg(remote(&a, &dest, RemoteOp::Delete { site: "rem".into(), file: files[1].file.clone() }).await);
    let AgentResponse::RemoteFiles { files } = remote(&a, &dest, RemoteOp::List { site: "rem".into() }).await else { panic!() };
    assert_eq!(files.len(), 1);

    // local retention only touches scheduled backups
    handle(AgentCommand::CreateBackup { name: "rem".into(), reason: BackupReason::Manual }, &a).await;
    msg(handle(AgentCommand::PruneBackups { name: "rem".into(), keep: 1 }, &a).await);
    let AgentResponse::Backups { backups } = handle(AgentCommand::ListBackups { name: "rem".into() }, &a).await else { panic!() };
    assert_eq!(backups.iter().filter(|b| b.reason == BackupReason::Scheduled).count(), 1);
    assert!(backups.iter().any(|b| b.reason == BackupReason::Manual));
    assert!(backups.iter().any(|b| b.reason == BackupReason::PreRestore));
}

#[tokio::test(flavor = "multi_thread")]
async fn refuses_bad_destinations_and_names() {
    let (_d, a, paths, mnt, dest, _) = setup();
    let mut d = dest.clone();
    d.kind = RemoteKind::Folder { path: "/etc".into() };
    assert!(msg(remote(&a, &d, RemoteOp::Test).await).contains("/mnt"));
    // a link under /mnt that points elsewhere
    let link = mnt.0.join("link");
    std::os::unix::fs::symlink("/etc", &link).unwrap();
    d.kind = RemoteKind::Folder { path: link.to_string_lossy().into() };
    assert!(msg(remote(&a, &d, RemoteOp::Test).await).contains("not allowed"));
    d.kind = RemoteKind::Folder { path: format!("{}/missing", mnt.0.display()) };
    assert!(msg(remote(&a, &d, RemoteOp::Test).await).contains("does not exist"));
    for (site, file) in [("rem", "../../etc/passwd"), ("rem", "other-20260101-000000-manual.tar.gz"), ("../x", "x"), ("_panel", "rem-20260101-000000-manual.tar.gz")] {
        let r = msg(remote(&a, &dest, RemoteOp::Upload { site: site.into(), file: file.into() }).await);
        assert!(!r.starts_with("Copied"), "{site} {file}: {r}");
    }
    // the panel's own backup: stored from an upload, listed under _panel
    let id = "ab".repeat(32);
    std::fs::write(paths.uploads.join(format!("{id}.put")), "not gzip").unwrap();
    assert!(msg(handle(AgentCommand::StorePanelBackup { upload: id.clone(), reason: BackupReason::Manual }, &a).await).contains("tar.gz"));
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut gz, b"x").unwrap();
    std::fs::write(paths.uploads.join(format!("{id}.put")), gz.finish().unwrap()).unwrap();
    let AgentResponse::Backup { backup } = handle(AgentCommand::StorePanelBackup { upload: id.clone(), reason: BackupReason::Scheduled }, &a).await else { panic!() };
    assert!(backup.file.starts_with("_panel-"));
    assert!(!paths.uploads.join(format!("{id}.put")).exists());
    let AgentResponse::Backups { backups } = handle(AgentCommand::ListBackups { name: "_panel".into() }, &a).await else { panic!() };
    assert_eq!(backups.len(), 1);
    // and can be fetched for download
    let AgentResponse::File { file, size } = handle(AgentCommand::DownloadBackup { name: "_panel".into(), file: backup.file.clone() }, &a).await else { panic!() };
    assert!(file.starts_with("download-") && size == backup.size);
    // _panel is not a site
    assert!(msg(handle(AgentCommand::RestoreBackup { name: "_panel".into(), file: backup.file }, &a).await).contains("not found"));
}
