//! Redis: one ACL user per site, limited to its own key prefix, and the
//! text edits that point WordPress and Laravel at it.
//!
//! The default user is turned off. The agent keeps an admin user whose
//! password lives in a root-only file, to reload the ACL file and read stats.

use serde::{Deserialize, Serialize};

use crate::site::{linux_user_for, site_name};
use crate::validate::ValidationError;

pub const ADMIN_USER: &str = "np_admin";
pub const PORT: u16 = 6379;

pub fn user_for(site: &str) -> String {
    linux_user_for(site)
}

/// Every key of a site starts with this.
pub fn prefix_for(site: &str) -> String {
    format!("{}:", linux_user_for(site))
}

/// SHA-256 of a password, as Redis ACL `#<hash>` wants it: 64 lowercase hex.
pub fn check_hash(h: &str) -> Result<(), ValidationError> {
    if h.len() != 64 || !h.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)) {
        return Err(ValidationError::Other("invalid password hash".into()));
    }
    Ok(())
}

/// Redis passwords are generated: 32-64 letters or digits.
pub fn check_password(p: &str) -> Result<(), ValidationError> {
    if !(32..=64).contains(&p.len()) || !p.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(ValidationError::Other("Redis password must be 32-64 letters or digits".into()));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedisStatus {
    pub installed: bool,
    /// NanoPanel's settings are in place.
    pub configured: bool,
    pub running: bool,
    pub max_mb: Option<u32>,
    pub used_bytes: Option<u64>,
    pub version: Option<String>,
    /// Sites with a Redis user.
    pub sites: Vec<String>,
}

/// One line per user. `-@dangerous` blocks FLUSHALL/FLUSHDB, KEYS, CONFIG,
/// DEBUG, SHUTDOWN, MONITOR and the like; keys and channels are limited to
/// the site's prefix.
pub fn render_acl(admin_hash: &str, users: &[(String, String)]) -> Result<String, ValidationError> {
    check_hash(admin_hash)?;
    let mut out = String::from("user default off resetkeys resetchannels -@all\n");
    out += &format!("user {ADMIN_USER} on #{admin_hash} ~* &* +@all\n");
    let mut users = users.to_vec();
    users.sort();
    users.dedup_by(|a, b| a.0 == b.0);
    for (site, hash) in &users {
        site_name(site)?;
        check_hash(hash)?;
        let u = user_for(site);
        out += &format!("user {u} on #{hash} resetkeys ~{u}:* resetchannels &{u}:* -@all +@all -@dangerous\n");
    }
    Ok(out)
}

/// Site users and their hashes from an ACL file written by `render_acl`.
pub fn parse_acl(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for l in text.lines() {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() < 4 || f[0] != "user" || f[2] != "on" {
            continue;
        }
        let Some(site) = f[1].strip_prefix("np_") else { continue };
        let Some(hash) = f[3].strip_prefix('#') else { continue };
        if f[1] == ADMIN_USER || site_name(site).is_err() || check_hash(hash).is_err() {
            continue;
        }
        out.push((site.to_string(), hash.to_string()));
    }
    out
}

/// Redis settings NanoPanel owns, included from redis.conf.
pub fn render_conf(acl_path: &str, max_mb: u32) -> String {
    format!(
        "# Written by NanoPanel. Do not edit: change it on the Server page.\n\
         bind 127.0.0.1 -::1\n\
         protected-mode yes\n\
         port {PORT}\n\
         aclfile {acl_path}\n\
         maxmemory {max_mb}mb\n\
         maxmemory-policy allkeys-lru\n"
    )
}

pub fn check_max_mb(mb: u32) -> Result<(), ValidationError> {
    if !(32..=16384).contains(&mb) {
        return Err(ValidationError::Other("Redis memory must be 32 MB to 16 GB".into()));
    }
    Ok(())
}

// ---------------- config file edits ----------------

pub const WP_BEGIN: &str = "// BEGIN NanoPanel Redis";
pub const WP_END: &str = "// END NanoPanel Redis";

pub fn wp_block(site: &str, password: &str) -> Result<String, ValidationError> {
    site_name(site)?;
    check_password(password)?;
    let u = user_for(site);
    Ok(format!(
        "{WP_BEGIN}\n\
         define( 'WP_REDIS_HOST', '127.0.0.1' );\n\
         define( 'WP_REDIS_PORT', {PORT} );\n\
         define( 'WP_REDIS_PASSWORD', [ '{u}', '{password}' ] );\n\
         define( 'WP_REDIS_PREFIX', '{u}:' );\n\
         define( 'WP_REDIS_SELECTIVE_FLUSH', true );\n\
         define( 'WP_REDIS_DATABASE', 0 );\n\
         {WP_END}\n"
    ))
}

/// Remove our block (if any).
pub fn strip_block(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut inside = false;
    for l in text.split_inclusive('\n') {
        let t = l.trim();
        if t == WP_BEGIN {
            inside = true;
            continue;
        }
        if inside {
            if t == WP_END {
                inside = false;
            }
            continue;
        }
        out.push_str(l);
    }
    out
}

/// Put `block` into wp-config.php before WordPress loads (replacing an old one).
pub fn insert_wp_block(text: &str, block: &str) -> Option<String> {
    let clean = strip_block(text);
    let anchors = ["/* That's all, stop editing!", "if ( ! defined( 'ABSPATH' ) )", "require_once ABSPATH . 'wp-settings.php'"];
    let pos = anchors.iter().filter_map(|a| clean.find(a)).min()?;
    // start of that line
    let line_start = clean[..pos].rfind('\n').map(|i| i + 1).unwrap_or(0);
    Some(format!("{}{}{}", &clean[..line_start], block, &clean[line_start..]))
}

/// Replace `define( 'NAME', ... );` with a new string value. None if absent.
pub fn set_php_define(text: &str, name: &str, value: &str) -> Option<String> {
    let mut found = false;
    let mut out = String::with_capacity(text.len());
    for l in text.split_inclusive('\n') {
        let t = l.trim_start();
        let is_it = t.starts_with("define") && {
            let rest = t["define".len()..].trim_start();
            let rest = rest.strip_prefix('(').map(str::trim_start).unwrap_or("");
            rest.starts_with(&format!("'{name}'")) || rest.starts_with(&format!("\"{name}\""))
        };
        if is_it && !found {
            found = true;
            let nl = if l.ends_with('\n') { "\n" } else { "" };
            out += &format!("define( '{name}', {} );{nl}", crate::db::php_str(value));
        } else {
            out.push_str(l);
        }
    }
    found.then_some(out)
}

/// Set `KEY=value` in a .env file (added at the end when missing). Values
/// with characters other than a safe set are double-quoted.
pub fn set_env(text: &str, key: &str, value: &str) -> String {
    let safe = value.chars().all(|c| c.is_ascii_alphanumeric() || "_-.:/@".contains(c));
    let v = if safe { value.to_string() } else { format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\"")) };
    let mut out = String::with_capacity(text.len() + 32);
    let mut found = false;
    for l in text.split_inclusive('\n') {
        let t = l.trim_start();
        let k = t.split('=').next().unwrap_or("").trim();
        if !found && k == key && t.contains('=') {
            found = true;
            out += &format!("{key}={v}\n");
        } else {
            out.push_str(l);
        }
    }
    if !found {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out += &format!("{key}={v}\n");
    }
    out
}

/// Read `KEY=` from a .env file (quotes removed).
pub fn get_env(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let (k, v) = l.trim_start().split_once('=')?;
        (k.trim() == key).then(|| v.trim().trim_matches('"').trim_matches('\'').to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: &str = "5e884898da28047151d0e56f8dc6292773603d0d6aabbdd62a11ef721d1542d8";

    #[test]
    fn acl_lines() {
        let a = render_acl(H, &[("blog".into(), H.into()), ("shop".into(), H.into())]).unwrap();
        assert!(a.starts_with("user default off"));
        assert!(a.contains("user np_blog on #5e88") && a.contains("~np_blog:* resetchannels &np_blog:* -@all +@all -@dangerous"));
        assert_eq!(parse_acl(&a), vec![("blog".to_string(), H.to_string()), ("shop".to_string(), H.to_string())]);
        assert!(render_acl(H, &[("Bad Name".into(), H.into())]).is_err());
        assert!(render_acl(H, &[("blog".into(), "x".into())]).is_err());
        assert!(render_acl("nothex", &[]).is_err());
    }

    #[test]
    fn wp_block_goes_before_wordpress_loads() {
        let cfg = "<?php\ndefine( 'DB_NAME', 'blog_main' );\n$table_prefix = 'wp_';\nif ( ! defined( 'ABSPATH' ) ) {\n\tdefine( 'ABSPATH', __DIR__ . '/' );\n}\nrequire_once ABSPATH . 'wp-settings.php';\n";
        let b = wp_block("blog", &"a".repeat(40)).unwrap();
        let out = insert_wp_block(cfg, &b).unwrap();
        assert!(out.find("WP_REDIS_PREFIX").unwrap() < out.find("if ( ! defined").unwrap());
        assert!(out.contains("[ 'np_blog', 'aaaa"));
        // again: replaced, not added twice
        let again = insert_wp_block(&out, &b).unwrap();
        assert_eq!(again.matches(WP_BEGIN).count(), 1);
        assert_eq!(strip_block(&again), cfg);
        assert!(insert_wp_block("<?php echo 1;", &b).is_none());
        assert!(wp_block("blog", "short").is_err());
        assert!(wp_block("blog", &format!("{}'", "a".repeat(40))).is_err());
    }

    #[test]
    fn defines_and_env() {
        let cfg = "<?php\ndefine( 'DB_NAME', 'blog_main' );\ndefine('DB_PASSWORD', \"old\");\n";
        let out = set_php_define(cfg, "DB_PASSWORD", "it's").unwrap();
        assert!(out.contains("define( 'DB_PASSWORD', 'it\\'s' );\n"));
        assert!(out.contains("'blog_main'"));
        assert!(set_php_define(cfg, "DB_HOST", "x").is_none());

        let env = "APP_URL=http://a.test\nDB_DATABASE=lara_main\n# DB_PASSWORD=x\n";
        let out = set_env(env, "DB_DATABASE", "copy_main");
        assert!(out.contains("DB_DATABASE=copy_main\n") && !out.contains("lara_main"));
        let out = set_env(&out, "DB_PASSWORD", "p w\"");
        assert!(out.ends_with("DB_PASSWORD=\"p w\\\"\"\n") && out.contains("# DB_PASSWORD=x"));
        assert_eq!(get_env(&out, "APP_URL").as_deref(), Some("http://a.test"));
        assert_eq!(get_env(&out, "DB_PASSWORD").as_deref(), Some("p w\\"));
    }
}
