//! Phase 13: self-update with checksum, rollback and the health window.

use std::io::Write;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use nanopanel_core::protocol::{AgentCommand, AgentResponse};
use nanopanel_root_agent::sites::Paths;
use nanopanel_root_agent::testing::{temp_paths, FakeHost};
use nanopanel_root_agent::update::{self, VERSION};
use nanopanel_root_agent::{handle, Agent, Systemd};
use sha2::{Digest, Sha256};

fn setup() -> (tempfile::TempDir, Arc<Agent>, Arc<FakeHost>, Paths) {
    let d = tempfile::tempdir().unwrap();
    let paths = temp_paths(d.path(), false);
    let h = Arc::new(FakeHost::with_paths(false, &paths));
    (d, Agent::new(Arc::new(Systemd), h.clone(), paths.clone()), h, paths)
}

fn msg(r: AgentResponse) -> Result<String, String> {
    match r {
        AgentResponse::Done { message } => Ok(message),
        AgentResponse::Error { message } => Err(message),
        other => panic!("{other:?}"),
    }
}

/// A release archive: files given as (name, bytes).
fn release(dir: &std::path::Path, files: &[(&str, &[u8])]) -> Vec<u8> {
    let src = dir.join("rel-src");
    let _ = std::fs::remove_dir_all(&src);
    std::fs::create_dir_all(&src).unwrap();
    for (n, b) in files {
        std::fs::write(src.join(n), b).unwrap();
    }
    let out = dir.join("rel.tar.gz");
    let names: Vec<&str> = files.iter().map(|f| f.0).collect();
    let o = Command::new("tar").arg("-czf").arg(&out).arg("-C").arg(&src).args(&names).output().unwrap();
    assert!(o.status.success());
    std::fs::read(&out).unwrap()
}

fn put(paths: &Paths, bytes: &[u8]) -> (String, String) {
    let id: String = format!("{:064x}", Sha256::digest(format!("{:?}", std::time::SystemTime::now()).as_bytes()).iter().fold(0u128, |a, b| a.wrapping_mul(31).wrapping_add(*b as u128)));
    let id = id[id.len() - 64..].to_string();
    std::fs::File::create(paths.uploads.join(format!("{id}.update"))).unwrap().write_all(bytes).unwrap();
    (id, Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect())
}

const ELF_NEW: &[u8] = b"\x7fELF new build";
const ELF_OLD: &[u8] = b"\x7fELF old build";

#[tokio::test(flavor = "multi_thread")]
async fn update_checks_installs_and_rolls_back() {
    let (d, a, h, paths) = setup();
    std::fs::create_dir_all(&paths.bin_dir).unwrap();
    std::fs::write(paths.bin_dir.join("nanopanel"), ELF_OLD).unwrap();
    std::fs::write(paths.bin_dir.join("nanopanel-agent"), ELF_OLD).unwrap();
    let good = release(d.path(), &[("nanopanel", ELF_NEW), ("nanopanel-agent", ELF_NEW), ("VERSION", b"9.9.9\n")]);

    // wrong checksum: nothing changes, the upload is removed
    let (id, _) = put(&paths, &good);
    let e = msg(handle(AgentCommand::ApplyUpdate { upload: id.clone(), sha256: "0".repeat(64), version: "9.9.9".into() }, &a).await).unwrap_err();
    assert!(e.contains("checksum mismatch"), "{e}");
    assert_eq!(std::fs::read(paths.bin_dir.join("nanopanel")).unwrap(), ELF_OLD);
    assert!(!paths.uploads.join(format!("{id}.update")).exists());

    // not newer, wrong VERSION inside, extra files, not a program
    let (id, sum) = put(&paths, &good);
    assert!(msg(handle(AgentCommand::ApplyUpdate { upload: id, sha256: sum, version: VERSION.into() }, &a).await).unwrap_err().contains("not newer"));
    let (id, sum) = put(&paths, &good);
    assert!(msg(handle(AgentCommand::ApplyUpdate { upload: id, sha256: sum, version: "9.9.8".into() }, &a).await).unwrap_err().contains("says it is 9.9.9"));
    let extra = release(d.path(), &[("nanopanel", ELF_NEW), ("nanopanel-agent", ELF_NEW), ("VERSION", b"9.9.9"), ("evil.sh", b"rm -rf /")]);
    let (id, sum) = put(&paths, &extra);
    assert!(msg(handle(AgentCommand::ApplyUpdate { upload: id, sha256: sum, version: "9.9.9".into() }, &a).await).unwrap_err().contains("unexpected entry"));
    let text = release(d.path(), &[("nanopanel", b"#!/bin/sh\necho hi"), ("nanopanel-agent", ELF_NEW), ("VERSION", b"9.9.9")]);
    let (id, sum) = put(&paths, &text);
    assert!(msg(handle(AgentCommand::ApplyUpdate { upload: id, sha256: sum, version: "9.9.9".into() }, &a).await).unwrap_err().contains("not a Linux program"));
    assert_eq!(std::fs::read(paths.bin_dir.join("nanopanel-agent")).unwrap(), ELF_OLD);
    assert!(msg(handle(AgentCommand::ApplyUpdate { upload: "../x".into(), sha256: "0".repeat(64), version: "9.9.9".into() }, &a).await).is_err());

    // a good one
    let (id, sum) = put(&paths, &good);
    let m = msg(handle(AgentCommand::ApplyUpdate { upload: id, sha256: sum, version: "9.9.9".into() }, &a).await).unwrap();
    assert!(m.contains("Installed 9.9.9"), "{m}");
    assert_eq!(std::fs::read(paths.bin_dir.join("nanopanel")).unwrap(), ELF_NEW);
    assert_eq!(std::fs::read(paths.bin_dir.join("nanopanel-agent")).unwrap(), ELF_NEW);
    assert!(h.calls.lock().unwrap().iter().any(|c| c.starts_with("SystemdRun --on-active=3") && c.contains("restart nanopanel-agent.service nanopanel.service")));
    let AgentResponse::Update { info } = handle(AgentCommand::UpdateStatus, &a).await else { panic!() };
    assert_eq!(info.pending.as_ref().unwrap().to, "9.9.9");
    assert_eq!(info.previous.as_deref(), Some(VERSION));
    // a second update while one is being checked is refused
    let (id, sum) = put(&paths, &good);
    assert!(msg(handle(AgentCommand::ApplyUpdate { upload: id, sha256: sum, version: "9.9.9".into() }, &a).await).unwrap_err().contains("still being checked"));

    // the new panel reports in
    msg(handle(AgentCommand::UpdateHealthy { version: "9.9.9".into() }, &a).await).unwrap();
    let AgentResponse::Update { info } = handle(AgentCommand::UpdateStatus, &a).await else { panic!() };
    assert!(info.pending.is_none() && info.last.as_ref().unwrap().ok);

    // the admin goes back
    let m = msg(handle(AgentCommand::RollbackUpdate, &a).await).unwrap();
    assert!(m.contains(&format!("Went back to {VERSION}")), "{m}");
    assert_eq!(std::fs::read(paths.bin_dir.join("nanopanel")).unwrap(), ELF_OLD);
}

#[tokio::test(flavor = "multi_thread")]
async fn no_report_means_rollback() {
    let (_d, _a, h, paths) = setup();
    std::fs::create_dir_all(paths.update_dir.join("previous")).unwrap();
    std::fs::create_dir_all(&paths.bin_dir).unwrap();
    for b in ["nanopanel", "nanopanel-agent"] {
        std::fs::write(paths.update_dir.join("previous").join(b), ELF_OLD).unwrap();
        std::fs::write(paths.bin_dir.join(b), ELF_NEW).unwrap();
    }
    std::fs::write(paths.update_dir.join("previous/VERSION"), "0.0.1\n").unwrap();
    // pretend this agent was just updated to its own version
    std::fs::write(paths.update_dir.join("pending.json"), format!(r#"{{"from":"0.0.1","to":"{VERSION}","at":1}}"#)).unwrap();
    update::on_start(h.clone(), paths.clone(), Duration::from_millis(200));
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(std::fs::read(paths.bin_dir.join("nanopanel")).unwrap(), ELF_OLD);
    let s = update::status(&paths);
    assert!(s.pending.is_none());
    let last = s.last.unwrap();
    assert!(!last.ok && last.message.contains("did not start"), "{last:?}");

    // a pending update for another version is just cleared
    std::fs::write(paths.update_dir.join("pending.json"), r#"{"from":"0.0.1","to":"7.7.7","at":1}"#).unwrap();
    update::on_start(h, paths.clone(), Duration::from_millis(10));
    assert!(update::status(&paths).pending.is_none());
}

/// Servers set up by v0.1.x have service settings that make "chmod 2750" and
/// "sysctl -w" fail ("Operation not permitted"): the new agent repairs the
/// service file with a drop-in, once.
#[test]
fn old_agent_service_file_is_repaired_once() {
    let (_d, _agent, host, paths) = setup();
    std::fs::create_dir_all(&paths.systemd_dir).unwrap();
    let unit = paths.systemd_dir.join("nanopanel-agent.service");
    let old = "[Service]\nUMask=0077\nProtectKernelTunables=yes\nRestrictSUIDSGID=yes\nLockPersonality=yes\n";
    std::fs::write(&unit, old).unwrap();
    assert!(update::unit_needs_repair(old));
    assert!(!update::unit_needs_repair("[Service]\nUMask=0077\n# not RestrictSUIDSGID=yes here\n"));

    assert_eq!(update::repair_unit(host.as_ref(), &paths), Ok(true));
    let dropin = paths.systemd_dir.join("nanopanel-agent.service.d/10-nanopanel.conf");
    let text = std::fs::read_to_string(&dropin).unwrap();
    assert!(text.contains("[Service]\nRestrictSUIDSGID=no\nProtectKernelTunables=no\n"), "{text}");
    // the service file itself is not touched
    assert_eq!(std::fs::read_to_string(&unit).unwrap(), old);
    // a second start does nothing (no restart loop)
    assert_eq!(update::repair_unit(host.as_ref(), &paths), Ok(false));

    // a current service file, or none at all: nothing to do
    let (_d2, _a2, host2, paths2) = setup();
    assert_eq!(update::repair_unit(host2.as_ref(), &paths2), Ok(false));
    std::fs::create_dir_all(&paths2.systemd_dir).unwrap();
    std::fs::write(paths2.systemd_dir.join("nanopanel-agent.service"), "[Service]\nUMask=0077\n").unwrap();
    assert_eq!(update::repair_unit(host2.as_ref(), &paths2), Ok(false));
    assert!(!paths2.systemd_dir.join("nanopanel-agent.service.d").exists());

    // the shipped service file no longer has the settings
    let shipped = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../templates/systemd/nanopanel-agent.service")).unwrap();
    assert!(!update::unit_needs_repair(&shipped), "{shipped}");
}
