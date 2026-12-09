//! Copying a site: a clone (new project) or a staging copy, and pushing a
//! staging copy back to its live site.

use serde::{Deserialize, Serialize};

use crate::db;
use crate::site::{site_name, SiteKind};
use crate::validate::ValidationError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloneMode {
    /// `to` is a new site: created, files and databases copied.
    New,
    /// `to` exists (the live site): backed up, then files and databases
    /// replaced with `from`'s; its own wp-config.php / .env are kept.
    Push,
}

/// One database to copy. `password` is the target's (a new one for a new
/// database; unused when pushing into an existing database).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbCopy {
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub password: String,
}

/// Only file-based sites are copied; apps are deployed again instead.
pub fn can_clone(kind: SiteKind) -> bool {
    matches!(kind, SiteKind::Static | SiteKind::Wordpress | SiteKind::Laravel)
}

/// The folder under the site home that holds the site's files.
pub fn content_dir(kind: SiteKind) -> &'static str {
    match kind {
        SiteKind::Laravel => "app",
        _ => "public",
    }
}

/// `blog_main` of site `blog` becomes `<to>_main`.
pub fn map_db(from_site: &str, to_site: &str, name: &str) -> Option<String> {
    db::db_name(from_site, name).ok()?;
    let suffix = name.strip_prefix(from_site)?.strip_prefix('_')?;
    let out = format!("{to_site}_{suffix}");
    db::db_name(to_site, &out).ok().map(|_| out)
}

pub fn validate_copies(from_site: &str, to_site: &str, dbs: &[DbCopy], mode: CloneMode) -> Result<(), ValidationError> {
    site_name(from_site)?;
    site_name(to_site)?;
    if from_site == to_site {
        return Err(ValidationError::Other("a project cannot be copied onto itself".into()));
    }
    for d in dbs {
        db::db_name(from_site, &d.from)?;
        db::db_name(to_site, &d.to)?;
        if mode == CloneMode::New {
            db::db_password(&d.password)?;
        }
    }
    Ok(())
}

/// Name for a staging copy: `<name>stg`, shortened to fit 20 characters.
pub fn staging_name(name: &str) -> String {
    let base: String = name.chars().take(17).collect();
    format!("{base}stg")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(map_db("blog", "blogstg", "blog_main").as_deref(), Some("blogstg_main"));
        assert_eq!(map_db("blog", "copy", "other_main"), None);
        assert_eq!(staging_name("averyveryverylongname"), "averyveryverylongstg");
        assert_eq!(staging_name("blog"), "blogstg");
        let ok = DbCopy { from: "blog_main".into(), to: "copy_main".into(), password: "a".repeat(24) };
        assert!(validate_copies("blog", "copy", std::slice::from_ref(&ok), CloneMode::New).is_ok());
        assert!(validate_copies("blog", "blog", &[], CloneMode::New).is_err());
        let bad = DbCopy { to: "blog_main".into(), ..ok.clone() };
        assert!(validate_copies("blog", "copy", &[bad], CloneMode::New).is_err());
        let nopw = DbCopy { password: String::new(), ..ok };
        assert!(validate_copies("blog", "copy", std::slice::from_ref(&nopw), CloneMode::New).is_err());
        assert!(validate_copies("blog", "copy", &[nopw], CloneMode::Push).is_ok());
    }
}
