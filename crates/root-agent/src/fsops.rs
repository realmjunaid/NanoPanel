//! File manager operations. They run in a helper process that has already
//! dropped to the site user (`nanopanel-agent fsop`), so the kernel's own
//! permission checks apply. On top of that every path is opened with
//! openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS) below the site's home, so
//! `..`, absolute paths and symlinks cannot leave it, even through a race.

use std::ffi::CString;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use nanopanel_core::files::{FileEntry, FileKind, FileOp, MAX_EDIT_BYTES, MAX_LIST, MAX_UNZIP_BYTES, MAX_UNZIP_ENTRIES};

type R<T> = Result<T, String>;

fn errno() -> std::io::Error {
    std::io::Error::last_os_error()
}

fn msg(what: &str, path: &str, e: std::io::Error) -> String {
    let why = match e.raw_os_error() {
        Some(libc::ENOENT) => "not found".to_string(),
        Some(libc::EEXIST) => "already exists".to_string(),
        Some(libc::EACCES) | Some(libc::EPERM) => "permission denied".to_string(),
        Some(libc::ELOOP) => "symlinks are not followed".to_string(),
        Some(libc::EXDEV) => "outside the project folder".to_string(),
        Some(libc::ENOTDIR) => "not a folder".to_string(),
        Some(libc::EISDIR) => "is a folder".to_string(),
        Some(libc::ENOTEMPTY) => "folder is not empty".to_string(),
        Some(libc::ENOSPC) | Some(libc::EDQUOT) => "no space left (disk quota)".to_string(),
        _ => e.to_string(),
    };
    if path.is_empty() {
        format!("{what}: {why}")
    } else {
        format!("{what} {path}: {why}")
    }
}

fn cstr(s: &str) -> R<CString> {
    CString::new(s).map_err(|_| "invalid path".to_string())
}

/// openat2 below `dir` with no symlinks and no escaping.
pub(crate) fn open_beneath(dir: RawFd, rel: &str, flags: i32, mode: u32) -> std::io::Result<OwnedFd> {
    let p = CString::new(if rel.is_empty() { "." } else { rel }).map_err(|_| std::io::Error::from_raw_os_error(libc::EINVAL))?;
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (flags | libc::O_CLOEXEC | libc::O_NOFOLLOW) as u64;
    how.mode = if flags & libc::O_CREAT != 0 { mode as u64 } else { 0 };
    how.resolve = libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_NO_MAGICLINKS | libc::RESOLVE_NO_XDEV;
    let fd = unsafe { libc::syscall(libc::SYS_openat2, dir, p.as_ptr(), &how as *const libc::open_how, std::mem::size_of::<libc::open_how>()) };
    if fd < 0 {
        return Err(errno());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd as RawFd) })
}

/// Parent folder and last name of a relative path.
fn split(rel: &str) -> (&str, &str) {
    match rel.rfind('/') {
        Some(i) => (&rel[..i], &rel[i + 1..]),
        None => ("", rel),
    }
}

struct Root(OwnedFd);

impl Root {
    fn open(root: &Path) -> R<Root> {
        let p = CString::new(root.as_os_str().as_bytes()).map_err(|_| "bad root")?;
        let fd = unsafe { libc::open(p.as_ptr(), libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(msg("open project folder", "", errno()));
        }
        Ok(Root(unsafe { OwnedFd::from_raw_fd(fd) }))
    }
    fn fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
    fn dir(&self, rel: &str) -> std::io::Result<OwnedFd> {
        open_beneath(self.fd(), rel, libc::O_DIRECTORY | libc::O_RDONLY, 0)
    }
    /// (parent folder fd, name) for a path that is not the root.
    fn parent(&self, rel: &str) -> R<(OwnedFd, CString)> {
        let (p, name) = split(rel);
        let d = self.dir(p).map_err(|e| msg("open folder", p, e))?;
        Ok((d, cstr(name)?))
    }
}

fn lstat_at(dir: RawFd, name: &CString) -> std::io::Result<libc::stat> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatat(dir, name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        return Err(errno());
    }
    Ok(st)
}

fn kind_of(mode: u32) -> FileKind {
    match mode & libc::S_IFMT {
        libc::S_IFREG => FileKind::File,
        libc::S_IFDIR => FileKind::Dir,
        libc::S_IFLNK => FileKind::Symlink,
        _ => FileKind::Other,
    }
}

/// Read a folder by fd: (name, stat) for each entry, `.` and `..` skipped.
fn read_dir_fd(dir: &OwnedFd) -> std::io::Result<Vec<(CString, libc::stat)>> {
    // a duplicate, because closedir closes the fd it was given
    let dup = unsafe { libc::fcntl(dir.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
    if dup < 0 {
        return Err(errno());
    }
    let dp = unsafe { libc::fdopendir(dup) };
    if dp.is_null() {
        unsafe { libc::close(dup) };
        return Err(errno());
    }
    let mut out = Vec::new();
    loop {
        let e = unsafe { libc::readdir64(dp) };
        if e.is_null() {
            break;
        }
        let name = unsafe { std::ffi::CStr::from_ptr((*e).d_name.as_ptr()) }.to_owned();
        if name.as_bytes() == b"." || name.as_bytes() == b".." {
            continue;
        }
        if let Ok(st) = lstat_at(dir.as_raw_fd(), &name) {
            out.push((name, st));
        }
    }
    unsafe { libc::closedir(dp) };
    Ok(out)
}

fn list(root: &Root, path: &str, out: &mut dyn Write) -> R<()> {
    let d = root.dir(path).map_err(|e| msg("open folder", path, e))?;
    let mut entries: Vec<FileEntry> = read_dir_fd(&d)
        .map_err(|e| msg("read folder", path, e))?
        .into_iter()
        .map(|(n, st)| FileEntry {
            name: String::from_utf8_lossy(n.as_bytes()).into_owned(),
            kind: kind_of(st.st_mode),
            size: st.st_size as u64,
            mode: st.st_mode & 0o7777,
            mtime: st.st_mtime,
        })
        .collect();
    entries.sort_by(|a, b| (b.kind == FileKind::Dir).cmp(&(a.kind == FileKind::Dir)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    entries.truncate(MAX_LIST);
    serde_json::to_writer(out, &entries).map_err(|e| e.to_string())
}

fn open_file(root: &Root, path: &str) -> R<File> {
    let fd = open_beneath(root.fd(), path, libc::O_RDONLY, 0).map_err(|e| msg("open", path, e))?;
    let f = File::from(fd);
    let m = f.metadata().map_err(|e| msg("open", path, e))?;
    if !m.is_file() {
        return Err(format!("{path} is not a regular file"));
    }
    Ok(f)
}

fn read_text(root: &Root, path: &str, out: &mut dyn Write) -> R<()> {
    let mut f = open_file(root, path)?;
    if f.metadata().map(|m| m.len()).unwrap_or(0) > MAX_EDIT_BYTES {
        return Err(format!("{path} is larger than 2 MB; download it instead"));
    }
    let mut buf = Vec::new();
    Read::by_ref(&mut f).take(MAX_EDIT_BYTES + 1).read_to_end(&mut buf).map_err(|e| msg("read", path, e))?;
    if buf.len() as u64 > MAX_EDIT_BYTES {
        return Err(format!("{path} is larger than 2 MB; download it instead"));
    }
    if std::str::from_utf8(&buf).is_err() || buf.contains(&0) {
        return Err(format!("{path} is not a text file; download it instead"));
    }
    out.write_all(&buf).map_err(|e| e.to_string())
}

fn cat(root: &Root, path: &str, out: &mut dyn Write) -> R<()> {
    let mut f = open_file(root, path)?;
    std::io::copy(&mut f, out).map_err(|e| msg("read", path, e))?;
    Ok(())
}

fn random_name() -> String {
    let mut b = [0u8; 8];
    let _ = File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b));
    format!(".np-tmp-{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>())
}

/// Write `input` to `path` through a temp file and rename, keeping the mode of
/// an existing file (new files: 0644, or 0600 for names starting with .env).
fn write(root: &Root, path: &str, input: &mut dyn Read) -> R<()> {
    let (dir, name) = root.parent(path)?;
    let mode = match lstat_at(dir.as_raw_fd(), &name) {
        Ok(st) if kind_of(st.st_mode) == FileKind::File => st.st_mode & 0o777,
        Ok(_) => return Err(format!("{path} is not a regular file")),
        Err(_) if split(path).1.starts_with(".env") => 0o600,
        Err(_) => 0o644,
    };
    let tmp = cstr(&random_name())?;
    let fd = unsafe { libc::openat(dir.as_raw_fd(), tmp.as_ptr(), libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC, mode) };
    if fd < 0 {
        return Err(msg("create", path, errno()));
    }
    let mut f = unsafe { File::from_raw_fd(fd) };
    let r = std::io::copy(input, &mut f).and_then(|_| f.set_permissions(std::fs::Permissions::from_mode(mode))).and_then(|_| f.sync_all());
    drop(f);
    if let Err(e) = r {
        unsafe { libc::unlinkat(dir.as_raw_fd(), tmp.as_ptr(), 0) };
        return Err(msg("write", path, e));
    }
    if unsafe { libc::renameat(dir.as_raw_fd(), tmp.as_ptr(), dir.as_raw_fd(), name.as_ptr()) } != 0 {
        let e = errno();
        unsafe { libc::unlinkat(dir.as_raw_fd(), tmp.as_ptr(), 0) };
        return Err(msg("save", path, e));
    }
    Ok(())
}

fn mkdir(root: &Root, path: &str) -> R<()> {
    let (dir, name) = root.parent(path)?;
    if unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o755) } != 0 {
        return Err(msg("create folder", path, errno()));
    }
    Ok(())
}

fn create(root: &Root, path: &str) -> R<()> {
    let (dir, name) = root.parent(path)?;
    let mode = if split(path).1.starts_with(".env") { 0o600 } else { 0o644 };
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC, mode) };
    if fd < 0 {
        return Err(msg("create", path, errno()));
    }
    unsafe { libc::close(fd) };
    Ok(())
}

fn rename(root: &Root, from: &str, to: &str) -> R<()> {
    if to == from || to.starts_with(&format!("{from}/")) {
        return Err("cannot move a folder into itself".into());
    }
    let (fd, fname) = root.parent(from)?;
    let (td, tname) = root.parent(to)?;
    let r = unsafe { libc::renameat2(fd.as_raw_fd(), fname.as_ptr(), td.as_raw_fd(), tname.as_ptr(), libc::RENAME_NOREPLACE) };
    if r != 0 {
        return Err(msg("rename", from, errno()));
    }
    Ok(())
}

/// Remove `name` in `dir`; folders recursively. Symlinks are removed, not followed.
fn remove_at(dir: RawFd, name: &CString, depth: u32) -> std::io::Result<()> {
    if depth > 256 {
        return Err(std::io::Error::from_raw_os_error(libc::ELOOP));
    }
    let st = lstat_at(dir, name)?;
    if kind_of(st.st_mode) == FileKind::Dir {
        let fd = unsafe { libc::openat(dir, name.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(errno());
        }
        let sub = unsafe { OwnedFd::from_raw_fd(fd) };
        for (n, _) in read_dir_fd(&sub)? {
            remove_at(sub.as_raw_fd(), &n, depth + 1)?;
        }
        if unsafe { libc::unlinkat(dir, name.as_ptr(), libc::AT_REMOVEDIR) } != 0 {
            return Err(errno());
        }
    } else if unsafe { libc::unlinkat(dir, name.as_ptr(), 0) } != 0 {
        return Err(errno());
    }
    Ok(())
}

fn delete(root: &Root, paths: &[String]) -> R<()> {
    for p in paths {
        let (dir, name) = root.parent(p)?;
        remove_at(dir.as_raw_fd(), &name, 0).map_err(|e| msg("delete", p, e))?;
    }
    Ok(())
}

fn chmod(root: &Root, path: &str, mode: u32) -> R<()> {
    let (dir, name) = root.parent(path)?;
    let st = lstat_at(dir.as_raw_fd(), &name).map_err(|e| msg("chmod", path, e))?;
    if kind_of(st.st_mode) == FileKind::Symlink {
        return Err("symlinks have no permissions of their own".into());
    }
    // O_PATH + /proc/self/fd would follow; open the object itself instead
    let flags = if kind_of(st.st_mode) == FileKind::Dir { libc::O_RDONLY | libc::O_DIRECTORY } else { libc::O_RDONLY };
    match open_beneath(root.fd(), path, flags, 0) {
        Ok(fd) => {
            if unsafe { libc::fchmod(fd.as_raw_fd(), mode & 0o777) } != 0 {
                return Err(msg("chmod", path, errno()));
            }
        }
        // no read permission on it: still ours to chmod (checked not a symlink above)
        Err(_) => {
            if unsafe { libc::fchmodat(dir.as_raw_fd(), name.as_ptr(), mode & 0o777, 0) } != 0 {
                return Err(msg("chmod", path, errno()));
            }
        }
    }
    Ok(())
}

fn zip_add(z: &mut zip::ZipWriter<File>, dir: &OwnedFd, name: &CString, prefix: &str, depth: u32, count: &mut usize) -> R<()> {
    if depth > 128 || *count > MAX_UNZIP_ENTRIES {
        return Err("too many files to zip".into());
    }
    *count += 1;
    let st = lstat_at(dir.as_raw_fd(), name).map_err(|e| msg("zip", prefix, e))?;
    let opts = zip::write::SimpleFileOptions::default().unix_permissions(st.st_mode & 0o777).large_file(true);
    match kind_of(st.st_mode) {
        FileKind::Dir => {
            z.add_directory(format!("{prefix}/"), opts).map_err(|e| e.to_string())?;
            let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
            if fd < 0 {
                return Err(msg("zip", prefix, errno()));
            }
            let sub = unsafe { OwnedFd::from_raw_fd(fd) };
            let mut kids = read_dir_fd(&sub).map_err(|e| msg("zip", prefix, e))?;
            kids.sort_by(|a, b| a.0.cmp(&b.0));
            for (n, _) in kids {
                let child = format!("{prefix}/{}", String::from_utf8_lossy(n.as_bytes()));
                zip_add(z, &sub, &n, &child, depth + 1, count)?;
            }
        }
        FileKind::File => {
            let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
            if fd < 0 {
                return Err(msg("zip", prefix, errno()));
            }
            let mut f = unsafe { File::from_raw_fd(fd) };
            z.start_file(prefix, opts).map_err(|e| e.to_string())?;
            std::io::copy(&mut f, z).map_err(|e| msg("zip", prefix, e))?;
        }
        // symlinks and devices are left out
        _ => {}
    }
    Ok(())
}

/// True when `dest` is one of `paths` or a file inside one of them.
fn zip_nests(paths: &[String], dest: &str) -> bool {
    paths.iter().any(|p| p == dest || dest.starts_with(&format!("{p}/")))
}

fn zip_paths(root: &Root, paths: &[String], dest: &str) -> R<()> {
    if zip_nests(paths, dest) {
        return Err("choose a zip name outside the files you are zipping".into());
    }
    let (ddir, dname) = root.parent(dest)?;
    let fd = unsafe { libc::openat(ddir.as_raw_fd(), dname.as_ptr(), libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0o644) };
    if fd < 0 {
        return Err(msg("create", dest, errno()));
    }
    let f = unsafe { File::from_raw_fd(fd) };
    let mut z = zip::ZipWriter::new(f);
    let mut count = 0;
    let r = (|| {
        for p in paths {
            if p == dest {
                continue;
            }
            let (dir, name) = root.parent(p)?;
            zip_add(&mut z, &dir, &name, split(p).1, 0, &mut count)?;
        }
        z.finish().map_err(|e| e.to_string())?;
        Ok(())
    })();
    if r.is_err() {
        unsafe { libc::unlinkat(ddir.as_raw_fd(), dname.as_ptr(), 0) };
    }
    r
}

/// Create the folders of `rel` below `base` (each step confined) and return the last one.
fn mkdirs(root: &Root, rel: &str) -> R<()> {
    let mut cur = String::new();
    for part in rel.split('/').filter(|p| !p.is_empty()) {
        let next = if cur.is_empty() { part.to_string() } else { format!("{cur}/{part}") };
        let (dir, name) = root.parent(&next)?;
        if unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o755) } != 0 {
            let e = errno();
            if e.raw_os_error() != Some(libc::EEXIST) {
                return Err(msg("create folder", &next, e));
            }
            let st = lstat_at(dir.as_raw_fd(), &name).map_err(|e| msg("create folder", &next, e))?;
            if kind_of(st.st_mode) != FileKind::Dir {
                return Err(format!("{next} exists and is not a folder"));
            }
        }
        cur = next;
    }
    Ok(())
}

/// Zip entry name to a safe relative path, or None to skip it.
fn entry_path(name: &str) -> Option<String> {
    let name = name.replace('\\', "/");
    let mut parts = Vec::new();
    for p in name.split('/') {
        match p {
            "" | "." => continue,
            ".." => return None,
            p if p.chars().any(|c| c.is_control()) || p.len() > 255 => return None,
            p => parts.push(p),
        }
    }
    if name.starts_with('/') || parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

fn unzip(root: &Root, path: &str, dest: &str) -> R<()> {
    let f = open_file(root, path)?;
    let mut a = zip::ZipArchive::new(f).map_err(|e| format!("{path} is not a valid zip: {e}"))?;
    if a.len() > MAX_UNZIP_ENTRIES {
        return Err("the zip has too many entries".into());
    }
    mkdirs(root, dest)?;
    let mut written: u64 = 0;
    for i in 0..a.len() {
        let mut e = a.by_index(i).map_err(|e| e.to_string())?;
        let raw = String::from_utf8_lossy(e.name_raw()).into_owned();
        let Some(rel) = entry_path(&raw) else {
            return Err(format!("unsafe path in zip: {raw}"));
        };
        let target = if dest.is_empty() { rel } else { format!("{dest}/{rel}") };
        if target.len() > 1024 {
            return Err(format!("path too long in zip: {raw}"));
        }
        let mode = e.unix_mode().unwrap_or(0o644);
        if mode & libc::S_IFMT == libc::S_IFLNK {
            continue; // never create symlinks
        }
        if e.is_dir() {
            mkdirs(root, &target)?;
            continue;
        }
        mkdirs(root, split(&target).0)?;
        let (dir, name) = root.parent(&target)?;
        if let Ok(st) = lstat_at(dir.as_raw_fd(), &name) {
            if kind_of(st.st_mode) != FileKind::File {
                return Err(format!("{target} exists and is not a file"));
            }
            // the .env set in the panel wins over one shipped with the code
            if name.as_bytes() == b".env" {
                continue;
            }
            unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) };
        }
        let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC, (mode & 0o755) | 0o600) };
        if fd < 0 {
            return Err(msg("extract", &target, errno()));
        }
        let mut out = unsafe { File::from_raw_fd(fd) };
        // count real bytes, not the sizes the zip claims
        let left = MAX_UNZIP_BYTES - written;
        let n = std::io::copy(&mut (&mut e).take(left + 1), &mut out).map_err(|e| msg("extract", &target, e))?;
        written += n;
        if written > MAX_UNZIP_BYTES {
            return Err("the zip unpacks to more than 4 GB".into());
        }
    }
    Ok(())
}

/// Run one operation below `root`. `input` is the new content for Write,
/// `out` receives listings (JSON), text and downloads.
pub fn execute(root: &Path, op: &FileOp, input: &mut dyn Read, out: &mut dyn Write) -> R<()> {
    op.validate().map_err(|e| e.to_string())?;
    let r = Root::open(root)?;
    match op {
        FileOp::List { path } => list(&r, path, out),
        FileOp::Read { path } => read_text(&r, path, out),
        FileOp::Download { path } => cat(&r, path, out),
        FileOp::Write { path, .. } => write(&r, path, input),
        FileOp::Mkdir { path } => mkdir(&r, path),
        FileOp::Create { path } => create(&r, path),
        FileOp::Rename { from, to } => rename(&r, from, to),
        FileOp::Delete { paths } => delete(&r, paths),
        FileOp::Chmod { path, mode } => chmod(&r, path, *mode),
        FileOp::Zip { paths, dest } => zip_paths(&r, paths, dest),
        FileOp::Unzip { path, dest } => unzip(&r, path, dest),
    }
}

/// Entry point of `nanopanel-agent fsop <root> <op-json>` (already running as the site user).
pub fn helper_main(args: &[String]) -> i32 {
    let (Some(root), Some(op)) = (args.first(), args.get(1)) else {
        eprintln!("usage: nanopanel-agent fsop <root> <op-json>");
        return 2;
    };
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("fsop refuses to run as root");
        return 2;
    }
    // the agent runs with UMask=0077; web servers must be able to read new files
    unsafe { libc::umask(0o022) };
    let op: FileOp = match serde_json::from_str(op) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("bad operation: {e}");
            return 2;
        }
    };
    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::new(stdout.lock());
    match execute(Path::new(root), &op, &mut std::io::stdin().lock(), &mut out) {
        Ok(()) => {
            if out.flush().is_err() {
                return 1;
            }
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// Root writes a file inside a folder that a site user controls (for
/// example wp-config.php at install). Every step stays below `root` and
/// refuses symlinks, so a planted link cannot point the write elsewhere.
pub(crate) fn write_beneath(root: &Path, rel: &str, content: &str, mode: u32) -> std::io::Result<()> {
    let rc = CString::new(root.as_os_str().as_bytes()).map_err(|_| std::io::Error::from_raw_os_error(libc::EINVAL))?;
    let fd = unsafe { libc::open(rc.as_ptr(), libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_RDONLY) };
    if fd < 0 {
        return Err(errno());
    }
    let root_fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let (dir, name) = match rel.rsplit_once('/') {
        Some((d, n)) => (d, n),
        None => ("", rel),
    };
    if name.is_empty() || name.starts_with('.') || name.contains('\0') {
        return Err(std::io::Error::from_raw_os_error(libc::EINVAL));
    }
    let dir_fd = open_beneath(root_fd.as_raw_fd(), dir, libc::O_DIRECTORY | libc::O_RDONLY, 0)?;
    let tmp = format!(".{name}.np-tmp");
    let tmp_c = CString::new(tmp.as_str()).map_err(|_| std::io::Error::from_raw_os_error(libc::EINVAL))?;
    let name_c = CString::new(name).map_err(|_| std::io::Error::from_raw_os_error(libc::EINVAL))?;
    unsafe { libc::unlinkat(dir_fd.as_raw_fd(), tmp_c.as_ptr(), 0) };
    let f = open_beneath(dir_fd.as_raw_fd(), &tmp, libc::O_CREAT | libc::O_EXCL | libc::O_WRONLY, mode)?;
    let mut f = File::from(f);
    f.set_permissions(std::fs::Permissions::from_mode(mode))?;
    f.write_all(content.as_bytes())?;
    f.sync_all()?;
    let r = unsafe { libc::renameat(dir_fd.as_raw_fd(), tmp_c.as_ptr(), dir_fd.as_raw_fd(), name_c.as_ptr()) };
    if r != 0 {
        let e = errno();
        unsafe { libc::unlinkat(dir_fd.as_raw_fd(), tmp_c.as_ptr(), 0) };
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod write_beneath_tests {
    use super::{write_beneath, zip_nests};

    #[test]
    fn writes_and_refuses_symlinks() {
        let t = std::env::temp_dir().join(format!("np-wb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        std::fs::create_dir_all(t.join("home/public_html")).unwrap();
        std::fs::create_dir_all(t.join("elsewhere")).unwrap();
        write_beneath(&t.join("home"), "public_html/wp-config.php", "x", 0o640).unwrap();
        assert_eq!(std::fs::read_to_string(t.join("home/public_html/wp-config.php")).unwrap(), "x");
        // a symlinked folder is refused
        std::os::unix::fs::symlink(t.join("elsewhere"), t.join("home/link")).unwrap();
        assert!(write_beneath(&t.join("home"), "link/wp-config.php", "x", 0o640).is_err());
        assert!(!t.join("elsewhere/wp-config.php").exists());
        // a symlinked target is replaced, not followed
        std::os::unix::fs::symlink(t.join("elsewhere/target"), t.join("home/public_html/f.php")).unwrap();
        write_beneath(&t.join("home"), "public_html/f.php", "y", 0o600).unwrap();
        assert!(!t.join("elsewhere/target").exists());
        assert!(!std::fs::symlink_metadata(t.join("home/public_html/f.php")).unwrap().file_type().is_symlink());
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn zip_archive_must_sit_outside_its_sources() {
        assert!(zip_nests(&["public/styles".into()], "public/styles/out.zip"));
        assert!(zip_nests(&["public/styles".into()], "public/styles"));
        assert!(!zip_nests(&["public/styles".into()], "public/styles.zip"));
        assert!(!zip_nests(&["a".into()], "a-file.zip"));
    }
}
