//! File manager types: operations on files inside a project's home folder,
//! paths relative to that folder.

use serde::{Deserialize, Serialize};

use crate::validate::ValidationError;

/// Largest file the editor opens.
pub const MAX_EDIT_BYTES: u64 = 2 * 1024 * 1024;
/// Most entries one folder listing returns.
pub const MAX_LIST: usize = 5000;
/// Unzip stops past this many bytes written or entries.
pub const MAX_UNZIP_BYTES: u64 = 4 * 1024 * 1024 * 1024;
pub const MAX_UNZIP_ENTRIES: usize = 100_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum FileOp {
    List { path: String },
    /// UTF-8 text for the editor, up to MAX_EDIT_BYTES.
    Read { path: String },
    /// Replace or create a file with an uploaded body (`<uploads>/<upload>.put`).
    Write { path: String, upload: String },
    Mkdir { path: String },
    /// A new empty file; fails if it exists.
    Create { path: String },
    Rename { from: String, to: String },
    Delete { paths: Vec<String> },
    /// Permission bits only (no setuid/setgid/sticky).
    Chmod { path: String, mode: u32 },
    /// Zip the given files and folders into `dest` (must not exist).
    Zip { paths: Vec<String>, dest: String },
    /// Extract into the folder `dest`; existing files are replaced.
    Unzip { path: String, dest: String },
    /// Copy a file to the panel's uploads folder for download.
    Download { path: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    File,
    Dir,
    Symlink,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub name: String,
    pub kind: FileKind,
    pub size: u64,
    /// Permission bits, e.g. 0o644.
    pub mode: u32,
    pub mtime: i64,
}

/// A path relative to the project's home: no leading `/`, no `.` or `..`,
/// no empty parts, no NUL or control characters. "" is the home itself.
pub fn rel_path(p: &str) -> Result<(), ValidationError> {
    let bad = |m: &str| Err(ValidationError::Other(format!("invalid path: {m}")));
    if p.is_empty() {
        return Ok(());
    }
    if p.len() > 1024 {
        return bad("too long");
    }
    if p.starts_with('/') || p.ends_with('/') {
        return bad("must be relative to the project folder");
    }
    for part in p.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return bad("no empty, . or .. parts");
        }
        if part.len() > 255 || part.chars().any(|c| c.is_control()) {
            return bad("bad file name");
        }
    }
    Ok(())
}

/// A path that names something inside the home (not the home itself).
pub fn rel_name(p: &str) -> Result<(), ValidationError> {
    if p.is_empty() {
        return Err(ValidationError::Other("choose a file or folder".into()));
    }
    rel_path(p)
}

impl FileOp {
    pub fn validate(&self) -> Result<(), ValidationError> {
        match self {
            FileOp::List { path } => rel_path(path),
            FileOp::Read { path } | FileOp::Mkdir { path } | FileOp::Create { path } | FileOp::Download { path } => rel_name(path),
            FileOp::Write { path, upload } => {
                if upload.len() != 64 || !upload.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)) {
                    return Err(ValidationError::Other("invalid upload id".into()));
                }
                rel_name(path)
            }
            FileOp::Rename { from, to } => rel_name(from).and(rel_name(to)),
            FileOp::Delete { paths } => {
                if paths.is_empty() || paths.len() > 1000 {
                    return Err(ValidationError::Other("choose 1-1000 items".into()));
                }
                paths.iter().try_for_each(|p| rel_name(p))
            }
            FileOp::Chmod { path, mode } => {
                if *mode > 0o777 {
                    return Err(ValidationError::Other("permissions must be between 000 and 777".into()));
                }
                rel_name(path)
            }
            FileOp::Zip { paths, dest } => {
                if paths.is_empty() || paths.len() > 1000 {
                    return Err(ValidationError::Other("choose 1-1000 items".into()));
                }
                paths.iter().try_for_each(|p| rel_name(p))?;
                if !dest.ends_with(".zip") {
                    return Err(ValidationError::Other("the archive name must end in .zip".into()));
                }
                rel_name(dest)
            }
            FileOp::Unzip { path, dest } => rel_name(path).and(rel_path(dest)),
        }
    }

    /// Changes files (audit-logged by the panel).
    pub fn mutates(&self) -> bool {
        !matches!(self, FileOp::List { .. } | FileOp::Read { .. } | FileOp::Download { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        for ok in ["", "a", "a/b.txt", ".env", "public_html/wp-config.php", "a b/c"] {
            assert!(rel_path(ok).is_ok(), "{ok}");
        }
        for bad in ["/etc/passwd", "../x", "a/../../b", "a//b", "a/./b", "a/", "x\0y", "a\nb", ".."] {
            assert!(rel_path(bad).is_err(), "{bad:?}");
        }
        assert!(rel_name("").is_err());
        assert!(FileOp::Chmod { path: "a".into(), mode: 0o4755 }.validate().is_err());
        assert!(FileOp::Zip { paths: vec!["a".into()], dest: "a.tar".into() }.validate().is_err());
        assert!(FileOp::Write { path: "a".into(), upload: "../../etc".into() }.validate().is_err());
        assert!(!FileOp::List { path: "".into() }.mutates());
    }
}
