//! What the MariaDB and PostgreSQL settings pages share: writing our config
//! file with a way back, a restart that rolls back, the RAM size, and reading
//! the end of a log the database owns.
//!
//! `<file>.bak` is there while the file has changes the server has not been
//! restarted with yet. It holds the config it last started with. Neither
//! server reads it (they only load `*.cnf` / `*.conf`).

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use crate::sites::{self, Paths, R};

pub fn ram_mb(paths: &Paths) -> u64 {
    let read = |p: &Path| -> Option<u64> {
        fs::read_to_string(p).ok()?.lines().find_map(|l| l.strip_prefix("MemTotal:")?.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
    };
    read(&paths.meminfo).or_else(|| read("/proc/meminfo".as_ref())).unwrap_or(0) / 1024
}

fn bak(file: &Path) -> PathBuf {
    let mut s = file.as_os_str().to_os_string();
    s.push(".bak");
    s.into()
}

/// Files that were written and can be put back.
pub struct Written(Vec<(PathBuf, Option<String>, bool)>);

/// Write `text` to every file; the first change since a start keeps a `.bak`.
pub fn write(files: &[PathBuf], text: &str) -> R<Written> {
    let mut w = Written(Vec::new());
    for f in files {
        let old = sites::snapshot(f);
        let new_bak = !bak(f).exists();
        let r = if new_bak { sites::write_atomic(&bak(f), old.as_deref().unwrap_or(""), 0o644) } else { Ok(()) };
        w.0.push((f.clone(), old, new_bak));
        if let Err(e) = r.and_then(|_| sites::write_atomic(f, text, 0o644)) {
            w.undo();
            return Err(e);
        }
    }
    Ok(w)
}

impl Written {
    pub fn undo(self) {
        for (f, old, new_bak) in self.0 {
            sites::restore(&f, old);
            if new_bak {
                let _ = fs::remove_file(bak(&f));
            }
        }
    }
}

/// Restart with the current files. When that fails, go back to the files the
/// server last started with and restart again.
pub fn restart(name: &str, files: &[PathBuf], run: impl Fn() -> R<()>) -> R<String> {
    let forget = || files.iter().for_each(|f| drop(fs::remove_file(bak(f))));
    let Err(e) = run() else {
        forget();
        return Ok(format!("{name} restarted."));
    };
    let good: Vec<(&PathBuf, String)> = files.iter().filter_map(|f| Some((f, sites::snapshot(&bak(f))?))).collect();
    if good.is_empty() {
        return Err(e);
    }
    for (f, text) in good {
        sites::write_atomic(f, &text, 0o644)?;
    }
    match run() {
        Ok(()) => {
            forget();
            Err(format!("{name} could not start with the new settings, so the old ones are back and it is running again. Reason: {e}"))
        }
        Err(e2) => Err(format!("{name} does not start, also not with the old settings (they are back in the file). Reason: {e2}")),
    }
}

/// The last `tail` bytes of a log as lines; empty when there is no file. The
/// database owns the folder, so a symlink or a pipe there is not followed.
pub fn tail_lines(file: &Path, tail: u64) -> R<Vec<String>> {
    let f = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(file);
    let mut f = match f {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(format!("slow query log: {e}")),
    };
    let m = f.metadata().map_err(|e| e.to_string())?;
    if !m.is_file() {
        return Err("slow query log: not a file".into());
    }
    let from = m.len().saturating_sub(tail);
    f.seek(SeekFrom::Start(from)).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    f.take(tail).read_to_end(&mut buf).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&buf).lines().skip((from > 0) as usize).map(|l| l.chars().take(2000).collect()).collect())
}

pub fn last_lines(lines: &[String], n: usize) -> String {
    lines[lines.len().saturating_sub(n)..].join("\n")
}
