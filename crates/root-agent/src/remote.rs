//! Off-server backups. Archives are encrypted with age (X25519) here, before
//! rclone copies them out; rclone gets its settings, secrets included, from
//! environment variables, never from its command line or a file.
//! Also: downloads of local backups, pruning, and the panel's own backup.

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use nanopanel_core::backup::{RemoteDest, RemoteFile, RemoteKind, RemoteOp, PANEL_DIR};
use nanopanel_core::protocol::{AgentResponse, BackupInfo};
use nanopanel_core::site::{self, BackupReason};

use crate::files::{open_upload, random_hex};
use crate::host::{Host, Prog};
use crate::sites::{self, Paths, R};

fn io<E: std::fmt::Display>(what: &'static str) -> impl Fn(E) -> String {
    move |e| format!("{what}: {e}")
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn create_private(p: &Path) -> R<fs::File> {
    fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(p).map_err(io("create file"))
}

/// Removes the file when dropped (temporary copies).
struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub fn encrypt(src: &Path, dst: &Path, recipient: &str) -> R<()> {
    let r: age::x25519::Recipient = recipient.parse().map_err(|_| "bad encryption key".to_string())?;
    let enc = age::Encryptor::with_recipients(std::iter::once(&r as &dyn age::Recipient)).map_err(io("encrypt"))?;
    let mut input = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(src).map_err(io("open backup"))?;
    let mut w = enc.wrap_output(create_private(dst)?).map_err(io("encrypt"))?;
    std::io::copy(&mut input, &mut w).map_err(io("encrypt"))?;
    w.finish().and_then(|mut f| f.flush()).map_err(io("encrypt"))?;
    Ok(())
}

pub fn decrypt(src: &Path, dst: &Path, identity: &str) -> R<()> {
    let id: age::x25519::Identity = identity.parse().map_err(|_| "bad encryption key".to_string())?;
    let input = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(src).map_err(io("open download"))?;
    let dec = age::Decryptor::new(std::io::BufReader::new(input)).map_err(|_| "not an encrypted NanoPanel backup".to_string())?;
    let mut r = dec
        .decrypt(std::iter::once(&id as &dyn age::Identity))
        .map_err(|_| "this backup was encrypted with another key".to_string())?;
    let mut out = create_private(dst)?;
    // a damaged file fails here (age checks every chunk)
    std::io::copy(&mut r, &mut out).map_err(|_| "the backup is damaged (decryption failed)".to_string())?;
    out.flush().map_err(io("write"))?;
    Ok(())
}

fn rclone(host: &dyn Host, dest: &RemoteDest, args: &[&str]) -> R<String> {
    if !host.exists(Prog::Rclone) {
        return Err("rclone is not installed. Run: sudo apt-get install rclone".into());
    }
    let mut a = vec!["--retries", "2", "--low-level-retries", "5", "--stats", "0", "--use-json-log"];
    a.extend_from_slice(args);
    let o = host.run_env(Prog::Rclone, &a, &dest.rclone_env()).map_err(io("rclone"))?;
    if !o.ok {
        return Err(rclone_error(&o.stderr));
    }
    Ok(o.stdout)
}

/// rclone's JSON log lines to one short message (never the settings).
fn rclone_error(stderr: &str) -> String {
    let msgs: Vec<String> = stderr
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|v| v["level"] == "error" || v["level"] == "critical")
        .filter_map(|v| v["msg"].as_str().map(|m| m.chars().take(300).collect()))
        .collect();
    let m = msgs.last().cloned().unwrap_or_else(|| stderr.lines().last().unwrap_or("").chars().take(300).collect());
    let hint = if m.contains("AccessDenied") || m.contains("InvalidAccessKeyId") || m.contains("SignatureDoesNotMatch") || m.contains("403") {
        " Check the access key, secret key and that the key may write to this bucket."
    } else if m.contains("NoSuchBucket") {
        " The bucket does not exist."
    } else if m.contains("no such host") || m.contains("dial tcp") || m.contains("timeout") {
        " The storage could not be reached. Check the endpoint and the server's internet connection."
    } else if m.contains("invalid_grant") || m.contains("oauth2") {
        " The Google Drive token is no longer valid. Run rclone authorize again."
    } else {
        ""
    };
    format!("Remote storage error: {m}.{hint}").replace("..", ".")
}

/// For a folder destination: it must exist and, after following links,
/// still be under an allowed place.
fn check_folder(dest: &RemoteDest) -> R<()> {
    if let RemoteKind::Folder { path } = &dest.kind {
        let real = fs::canonicalize(path).map_err(|_| format!("{path} does not exist. Mount the disk first."))?;
        let r = real.to_string_lossy();
        if !["/mnt/", "/media/", "/srv/", "/backup"].iter().any(|a| r.starts_with(a)) || !real.is_dir() {
            return Err("That folder is not allowed.".into());
        }
    }
    Ok(())
}

fn checked_file(owner: &str, file: &str) -> R<()> {
    sites::backup_owner(owner)?;
    site::backup_file_name(file, owner).map_err(|e| e.to_string())
}

fn list(host: &dyn Host, dest: &RemoteDest, owner: &str) -> R<Vec<RemoteFile>> {
    let dir = dest.remote_dir(owner);
    let out = match rclone(host, dest, &["lsjson", "--files-only", &dir]) {
        Ok(o) => o,
        Err(e) if e.contains("directory not found") || e.contains("not found") => return Ok(vec![]),
        Err(e) => return Err(e),
    };
    let v: Vec<serde_json::Value> = serde_json::from_str(&out).map_err(|_| "rclone answered with something unexpected".to_string())?;
    let mut files: Vec<RemoteFile> = v
        .iter()
        .filter_map(|e| {
            let name = e["Name"].as_str()?.strip_suffix(".age")?;
            site::backup_file_name(name, owner).ok()?;
            let stem = name.strip_suffix(".tar.gz")?;
            let parts: Vec<&str> = stem.rsplitn(4, '-').collect();
            Some(RemoteFile { file: name.to_string(), size: e["Size"].as_u64().unwrap_or(0), created_at: sites::parse_stamp(parts.get(2)?, parts.get(1)?) })
        })
        .collect();
    files.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.file.cmp(&a.file)));
    Ok(files)
}

/// Copy the remote file back and decrypt it into `dst`.
fn fetch(host: &dyn Host, paths: &Paths, dest: &RemoteDest, owner: &str, file: &str, dst: &Path) -> R<()> {
    let identity = dest.identity.as_deref().ok_or("The encryption key is needed to read remote backups.")?;
    let dir = paths.backup_dir(owner);
    fs::create_dir_all(&dir).map_err(io("backup dir"))?;
    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    let enc = Temp(dir.join(format!(".{file}.{}.age", random_hex(4))));
    let enc_s = enc.0.to_string_lossy().into_owned();
    rclone(host, dest, &["copyto", &format!("{}/{file}.age", dest.remote_dir(owner)), &enc_s])?;
    // rclone writes as root; the file must be a plain file we just made
    let m = fs::symlink_metadata(&enc.0).map_err(|_| "download failed".to_string())?;
    if !m.is_file() || m.uid() != unsafe { libc::geteuid() } {
        return Err("download failed".into());
    }
    decrypt(&enc.0, dst, identity)
}

fn verify(host: &dyn Host, paths: &Paths, dest: &RemoteDest, owner: &str, file: &str) -> R<String> {
    let dir = paths.backup_dir(owner);
    let plain = Temp(dir.join(format!(".verify-{}.tar.gz", random_hex(6))));
    fetch(host, paths, dest, owner, file, &plain.0)?;
    let p = plain.0.to_string_lossy().into_owned();
    let o = host.run(Prog::Tar, &["--list", "--gzip", "--file", &p]).map_err(io("tar"))?;
    if !o.ok {
        return Err("Restore test failed: the archive could not be read.".into());
    }
    let entries: Vec<&str> = o.stdout.lines().collect();
    let dbs = entries.iter().filter(|e| e.starts_with("np-db/") && e.ends_with(".sql.gz")).count();
    let ok = if owner == PANEL_DIR {
        entries.iter().any(|e| e.trim_start_matches("./") == "nanopanel.db")
    } else {
        let top = format!("{}/", site::linux_user_for(owner));
        entries.iter().any(|e| e.starts_with(&top))
    };
    if !ok {
        return Err("Restore test failed: the archive does not contain the expected files.".into());
    }
    let size = fs::metadata(&plain.0).map(|m| m.len()).unwrap_or(0);
    Ok(format!("Restore test passed: {file} downloaded, decrypted and read ({} entries, {dbs} database dump(s), {} MB).", entries.len(), size / 1_048_576))
}

pub fn remote(host: &dyn Host, paths: &Paths, dest: &RemoteDest, op: &RemoteOp) -> R<AgentResponse> {
    dest.validate().map_err(|e| e.to_string())?;
    check_folder(dest)?;
    let done = |m: String| Ok(AgentResponse::Done { message: m });
    match op {
        RemoteOp::Test => {
            fs::create_dir_all(&paths.backups).map_err(io("backup dir"))?;
            let probe = Temp(paths.backups.join(format!(".probe-{}", random_hex(6))));
            create_private(&probe.0)?.write_all(b"NanoPanel connection test\n").map_err(io("write"))?;
            let target = format!("{}/.nanopanel-test-{}", dest.remote_dir(""), random_hex(4));
            rclone(host, dest, &["copyto", &probe.0.to_string_lossy(), &target])?;
            let back = rclone(host, dest, &["cat", &target]);
            let _ = rclone(host, dest, &["deletefile", &target]);
            if back? != "NanoPanel connection test\n" {
                return Err("The test file could not be read back.".into());
            }
            done(format!("Connected. NanoPanel can write to {}.", dest.describe()))
        }
        RemoteOp::Upload { site, file } => {
            checked_file(site, file)?;
            let local = sites::checked_backup(paths, site, file)?;
            let enc = Temp(paths.backup_dir(site).join(format!(".{file}.{}.age", random_hex(4))));
            encrypt(&local, &enc.0, &dest.recipient)?;
            rclone(host, dest, &["copyto", &enc.0.to_string_lossy(), &format!("{}/{file}.age", dest.remote_dir(site))])?;
            done(format!("Copied {file} to {}.", dest.describe()))
        }
        RemoteOp::List { site } => {
            sites::backup_owner(site)?;
            Ok(AgentResponse::RemoteFiles { files: list(host, dest, site)? })
        }
        RemoteOp::Download { site, file } => {
            checked_file(site, file)?;
            let dir = paths.backup_dir(site);
            if fs::symlink_metadata(dir.join(file)).is_ok() {
                return Err("This backup is already on the server.".into());
            }
            let part = Temp(dir.join(format!(".{file}.part")));
            let _ = fs::remove_file(&part.0);
            fetch(host, paths, dest, site, file, &part.0)?;
            fs::rename(&part.0, dir.join(file)).map_err(io("rename"))?;
            let info = sites::info_for(&dir, file).ok_or("downloaded but unreadable")?;
            Ok(AgentResponse::Backup { backup: info })
        }
        RemoteOp::Delete { site, file } => {
            checked_file(site, file)?;
            rclone(host, dest, &["deletefile", &format!("{}/{file}.age", dest.remote_dir(site))])?;
            done("Remote copy deleted.".into())
        }
        RemoteOp::Verify { site, file } => {
            checked_file(site, file)?;
            done(verify(host, paths, dest, site, file)?)
        }
        RemoteOp::Prune { site, keep } => {
            sites::backup_owner(site)?;
            let files = list(host, dest, site)?;
            let mut n = 0;
            for f in files.iter().skip((*keep).max(1) as usize) {
                rclone(host, dest, &["deletefile", &format!("{}/{}.age", dest.remote_dir(site), f.file)])?;
                n += 1;
            }
            done(format!("{n} old remote cop{} deleted.", if n == 1 { "y" } else { "ies" }))
        }
    }
}

/// Keep the newest `keep` scheduled backups (all of them for the panel).
pub fn prune_local(paths: &Paths, name: &str, keep: u32) -> R<String> {
    let all = sites::list_backups(paths, name)?;
    let mut n = 0;
    for b in all.iter().filter(|b| name == PANEL_DIR || b.reason == BackupReason::Scheduled).skip(keep.max(1) as usize) {
        sites::delete_backup(paths, name, &b.file)?;
        n += 1;
    }
    Ok(format!("{n} old backup(s) deleted."))
}

pub fn store_panel_backup(paths: &Paths, upload: &str, reason: BackupReason) -> R<BackupInfo> {
    if upload.len() != 64 || !upload.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("bad upload id".into());
    }
    let (mut src, src_path) = open_upload(paths, &format!("{upload}.put"))?;
    let mut magic = [0u8; 2];
    src.read_exact(&mut magic).map_err(|_| "not a .tar.gz".to_string())?;
    if magic != [0x1f, 0x8b] {
        return Err("not a .tar.gz".into());
    }
    let dir = paths.backup_dir(PANEL_DIR);
    fs::create_dir_all(&dir).map_err(io("backup dir"))?;
    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    let mut ts = now();
    let mut file = format!("{PANEL_DIR}-{}-{}.tar.gz", sites::stamp(ts), reason.tag());
    while dir.join(&file).exists() {
        ts += 1;
        file = format!("{PANEL_DIR}-{}-{}.tar.gz", sites::stamp(ts), reason.tag());
    }
    let part = Temp(dir.join(format!(".{file}.part")));
    let mut out = create_private(&part.0)?;
    out.write_all(&magic).map_err(io("write"))?;
    std::io::copy(&mut src, &mut out).map_err(io("copy"))?;
    drop(out);
    fs::rename(&part.0, dir.join(&file)).map_err(io("rename"))?;
    let _ = fs::remove_file(src_path);
    sites::info_for(&dir, &file).ok_or_else(|| "stored but unreadable".into())
}

/// Copy a local backup into the uploads folder for the browser.
pub fn download_backup(host: &dyn Host, paths: &Paths, name: &str, file: &str) -> R<(String, u64)> {
    let src = sites::checked_backup(paths, name, file)?;
    let meta = fs::metadata(&paths.uploads).map_err(io("uploads folder"))?;
    let out_name = format!("download-{}", random_hex(16));
    let out = paths.uploads.join(&out_name);
    let mut w = create_private(&out)?;
    let mut r = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&src).map_err(io("open backup"))?;
    if let Err(e) = std::io::copy(&mut r, &mut w) {
        let _ = fs::remove_file(&out);
        return Err(format!("copy: {e}"));
    }
    host.chown(&out, meta.uid(), meta.gid()).map_err(io("chown"))?;
    Ok((out_name, fs::metadata(&out).map(|m| m.len()).unwrap_or(0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn age_roundtrip_and_wrong_key() {
        let d = tempfile::tempdir().unwrap();
        let id = age::x25519::Identity::generate();
        let other = age::x25519::Identity::generate();
        let data: Vec<u8> = (0..200_000u32).flat_map(|i| i.to_le_bytes()).collect();
        fs::write(d.path().join("a"), &data).unwrap();
        encrypt(&d.path().join("a"), &d.path().join("a.age"), &id.to_public().to_string()).unwrap();
        let enc = fs::read(d.path().join("a.age")).unwrap();
        assert!(!enc.windows(16).any(|w| w == &data[..16]), "ciphertext contains plain text");
        use age::secrecy::ExposeSecret;
        decrypt(&d.path().join("a.age"), &d.path().join("b"), other.to_string().expose_secret()).unwrap_err();
        decrypt(&d.path().join("a.age"), &d.path().join("c"), id.to_string().expose_secret()).unwrap();
        assert_eq!(fs::read(d.path().join("c")).unwrap(), data);
        // a flipped byte is detected
        let mut bad = enc.clone();
        let n = bad.len() - 100;
        bad[n] ^= 1;
        fs::write(d.path().join("bad.age"), bad).unwrap();
        let e = decrypt(&d.path().join("bad.age"), &d.path().join("d"), id.to_string().expose_secret()).unwrap_err();
        assert!(e.contains("damaged"), "{e}");
    }

    #[test]
    fn rclone_errors_are_short_and_hinted() {
        let e = rclone_error("{\"level\":\"error\",\"msg\":\"Failed to copy: AccessDenied: Access Denied\"}\n");
        assert!(e.contains("AccessDenied") && e.contains("access key"), "{e}");
        assert!(rclone_error("plain text failure").contains("plain text failure"));
    }
}
