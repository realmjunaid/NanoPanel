//! Databases (MariaDB): names, passwords, and the WordPress tools.

use serde::{Deserialize, Serialize};

use crate::validate::ValidationError;

/// Owner of the databases made on the Databases page, outside any project.
/// Two letters is not a valid project name (3 or more), so no project can ever
/// use it, and the usual `<owner>_<suffix>` naming keeps these databases apart
/// from every project's.
pub const STANDALONE: &str = "sa";

/// A database owner: a project name or `STANDALONE`.
pub fn owner(s: &str) -> Result<(), ValidationError> {
    if s == STANDALONE {
        Ok(())
    } else {
        crate::site::site_name(s)
    }
}

/// Database (and its user) for a site: `<site>_<suffix>`, lowercase,
/// letters/digits/underscore, at most 64 characters.
pub fn db_name(site: &str, name: &str) -> Result<(), ValidationError> {
    let bad = || ValidationError::Other(format!("database names look like {site}_main (lowercase letters, digits, _)"));
    let suffix = name.strip_prefix(site).and_then(|r| r.strip_prefix('_')).ok_or_else(bad)?;
    if suffix.is_empty() || name.len() > 64 || !suffix.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') {
        return Err(bad());
    }
    Ok(())
}

/// Generated passwords only use letters and digits, but the agent checks too.
pub fn db_password(p: &str) -> Result<(), ValidationError> {
    if p.len() < 16 || p.len() > 128 || !p.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(ValidationError::Other("database password must be 16-128 letters or digits".into()));
    }
    Ok(())
}

/// A string literal for SQL (MariaDB): quotes and backslashes escaped.
pub fn sql_str(s: &str) -> String {
    let mut out = String::from("'");
    for c in s.chars() {
        match c {
            '\'' => out.push_str("\\'"),
            '\\' => out.push_str("\\\\"),
            '\0' => out.push_str("\\0"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(c),
        }
    }
    out.push('\'');
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbServer {
    pub installed: bool,
    pub running: bool,
    pub version: Option<String>,
    /// Major versions the panel can install (PostgreSQL only; empty: one default).
    #[serde(default)]
    pub versions: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbInfo {
    pub name: String,
    pub size_bytes: u64,
    pub tables: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableInfo {
    pub name: String,
    /// Estimate for InnoDB.
    pub rows: u64,
    pub size_bytes: u64,
    pub engine: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum WpAction {
    /// Core version, or an error when WordPress is not installed.
    Info,
    SearchReplace { from: String, to: String, dry_run: bool },
    CoreUpdate,
    PluginUpdateAll,
    ResetPassword { user: String, password: String },
    /// Administrator user names, one per line.
    ListAdmins,
}

impl WpAction {
    pub fn validate(&self) -> Result<(), ValidationError> {
        match self {
            WpAction::SearchReplace { from, to, .. } => {
                for v in [from, to] {
                    if v.is_empty() || v.len() > 500 || v.chars().any(|c| c.is_control()) || v.starts_with('-') {
                        return Err(ValidationError::Other("search and replace values must be 1-500 characters, one line, not starting with -".into()));
                    }
                }
                if from == to {
                    return Err(ValidationError::Other("search and replace values are the same".into()));
                }
                Ok(())
            }
            WpAction::ResetPassword { user, password } => {
                wp_user(user)?;
                wp_password(password)
            }
            _ => Ok(()),
        }
    }
}

pub fn wp_user(u: &str) -> Result<(), ValidationError> {
    if u.len() < 3 || u.len() > 60 || !u.chars().all(|c| c.is_ascii_alphanumeric() || "_.-@".contains(c)) || u.starts_with('-') {
        return Err(ValidationError::Other("WordPress user names are 3-60 letters, digits or _ . - @".into()));
    }
    Ok(())
}

pub fn wp_password(p: &str) -> Result<(), ValidationError> {
    if p.len() < 12 || p.len() > 200 || p.chars().any(|c| c.is_control()) {
        return Err(ValidationError::Other("the WordPress password must be 12-200 characters on one line".into()));
    }
    Ok(())
}

/// Site title for WordPress: one line, no control characters.
pub fn wp_title(t: &str) -> Result<(), ValidationError> {
    if t.trim().is_empty() || t.len() > 200 || t.chars().any(|c| c.is_control()) || t.starts_with('-') {
        return Err(ValidationError::Other("site title must be 1-200 characters on one line".into()));
    }
    Ok(())
}

/// A PHP single-quoted string literal.
pub fn php_str(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// wp-config.php with fresh salts. Values are PHP-escaped.
pub fn render_wp_config(db: &str, password: &str, salts: &[String; 8]) -> String {
    const KEYS: [&str; 8] = [
        "AUTH_KEY", "SECURE_AUTH_KEY", "LOGGED_IN_KEY", "NONCE_KEY",
        "AUTH_SALT", "SECURE_AUTH_SALT", "LOGGED_IN_SALT", "NONCE_SALT",
    ];
    let mut s = String::from("<?php\n// Written by NanoPanel.\n");
    s += &format!("define( 'DB_NAME', {} );\n", php_str(db));
    s += &format!("define( 'DB_USER', {} );\n", php_str(db));
    s += &format!("define( 'DB_PASSWORD', {} );\n", php_str(password));
    s += "define( 'DB_HOST', 'localhost' );\ndefine( 'DB_CHARSET', 'utf8mb4' );\ndefine( 'DB_COLLATE', '' );\n\n";
    for (k, v) in KEYS.iter().zip(salts) {
        s += &format!("define( '{k}', {} );\n", php_str(v));
    }
    s += "\n$table_prefix = 'wp_';\n\ndefine( 'WP_DEBUG', false );\ndefine( 'DISALLOW_FILE_EDIT', true );\n\n";
    s += "// behind Nginx: trust its forwarded scheme\nif ( isset( $_SERVER['HTTP_X_FORWARDED_PROTO'] ) && 'https' === $_SERVER['HTTP_X_FORWARDED_PROTO'] ) {\n\t$_SERVER['HTTPS'] = 'on';\n}\n\n";
    s += "if ( ! defined( 'ABSPATH' ) ) {\n\tdefine( 'ABSPATH', __DIR__ . '/' );\n}\nrequire_once ABSPATH . 'wp-settings.php';\n";
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(owner("sa").is_ok() && owner("blog").is_ok() && owner("ab").is_err() && owner("").is_err());
        assert!(db_name(STANDALONE, "sa_shop").is_ok() && db_name(STANDALONE, "sax_shop").is_err() && db_name(STANDALONE, "sa_").is_err());
        // a project named like the start of another's database cannot see it
        assert!(db_name("sale", "sa_shop").is_err() && db_name(STANDALONE, "sale_main").is_err());
        assert!(db_name("blog", "blog_wp").is_ok());
        assert!(db_name("blog", "blog_main_2").is_ok());
        assert!(db_name("blog", "blog2_wp").is_err());
        assert!(db_name("blog", "blog_").is_err());
        assert!(db_name("blog", "blog_WP").is_err());
        assert!(db_name("blog", "blog_x`; DROP").is_err());
        assert!(db_name("blog", "shop_wp").is_err());
        assert!(db_name("blog", &format!("blog_{}", "a".repeat(60))).is_err());
    }

    #[test]
    fn escaping() {
        assert_eq!(sql_str("a'b\\c"), "'a\\'b\\\\c'");
        assert_eq!(php_str("a'b\\"), "'a\\'b\\\\'");
        assert!(db_password("short").is_err());
        assert!(db_password("abcdefghijklmnop'").is_err());
        assert!(db_password("abcdefghijklmnop12").is_ok());
    }

    #[test]
    fn wp_config() {
        let salts: [String; 8] = std::array::from_fn(|i| format!("salt{i}'x"));
        let c = render_wp_config("blog_wp", "Secret123456789012", &salts);
        assert!(c.contains("define( 'DB_NAME', 'blog_wp' );"));
        assert!(c.contains("define( 'NONCE_SALT', 'salt7\\'x' );"));
        assert!(c.contains("DISALLOW_FILE_EDIT"));
    }

    #[test]
    fn wp_actions() {
        assert!(WpAction::SearchReplace { from: "http://a.com".into(), to: "https://a.com".into(), dry_run: true }.validate().is_ok());
        assert!(WpAction::SearchReplace { from: "--all".into(), to: "x".into(), dry_run: true }.validate().is_err());
        assert!(WpAction::SearchReplace { from: "a\nb".into(), to: "x".into(), dry_run: true }.validate().is_err());
        assert!(WpAction::ResetPassword { user: "--admin".into(), password: "long enough pass".into() }.validate().is_err());
    }
}
