//! Admin sign-in and password reset for a site's own admin area, for
//! every project kind (WordPress has its own, see `db::WpAction`).
//!
//! - Laravel: the panel lists users and resets passwords itself (through
//!   the app's own User model and Hash facade, run as the site user).
//! - Node.js / Python: the owner sets a reset command (run as the site
//!   user, user name in `NANOPANEL_ADMIN_USER`, new password on stdin).
//! - One-click sign-in (Laravel, Node, Python): the panel writes
//!   `~/.nanopanel/admin-login` (`sha256(token)|user|expiry`) and the app's
//!   small connector route `/_nanopanel/login?token=...` checks it once.

use serde::{Deserialize, Serialize};

use crate::validate::ValidationError;

/// Seconds a one-time sign-in link stays valid.
pub const LOGIN_TTL_SECS: u64 = 60;
/// Path of the connector route in the app.
pub const LOGIN_PATH: &str = "/_nanopanel/login";
/// The token file, relative to the site's home.
pub const LOGIN_FILE: &str = ".nanopanel/admin-login";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum AdminAction {
    /// Users that can sign in (Laravel only), one per line.
    ListUsers,
    /// `command` is the owner's reset command for Node/Python apps.
    ResetPassword { user: String, password: String, #[serde(default)] command: Option<String> },
    ArmLogin { user: String, token_hash: String },
}

/// An admin login: a user name or an email.
pub fn admin_user(u: &str) -> Result<(), ValidationError> {
    if u.is_empty() || u.len() > 120 || u.starts_with('-') || !u.chars().all(|c| c.is_ascii_alphanumeric() || "_.-@+".contains(c)) {
        return Err(ValidationError::Other("the admin user is 1-120 letters, digits or _ . - @ + (a user name or an email)".into()));
    }
    Ok(())
}

pub fn admin_password(p: &str) -> Result<(), ValidationError> {
    if p.len() < 12 || p.len() > 200 || p.chars().any(|c| c.is_control()) {
        return Err(ValidationError::Other("the new password must be 12-200 characters on one line".into()));
    }
    Ok(())
}

pub fn token_hash(h: &str) -> Result<(), ValidationError> {
    if h.len() != 64 || !h.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(ValidationError::Other("bad token".into()));
    }
    Ok(())
}

impl AdminAction {
    pub fn validate(&self) -> Result<(), ValidationError> {
        match self {
            AdminAction::ListUsers => Ok(()),
            AdminAction::ResetPassword { user, password, command } => {
                admin_user(user)?;
                admin_password(password)?;
                if let Some(c) = command {
                    crate::app::command_words(c).map_err(ValidationError::Other)?;
                    if c.contains("{port}") {
                        return Err(ValidationError::Other("{port} is only for the start command".into()));
                    }
                }
                Ok(())
            }
            AdminAction::ArmLogin { user, token_hash: h } => {
                admin_user(user)?;
                token_hash(h)
            }
        }
    }
}

/// The token file's content.
pub fn login_record(token_hash: &str, user: &str, now: u64) -> String {
    format!("{token_hash}|{user}|{}\n", now + LOGIN_TTL_SECS)
}

/// Connector code the owner adds to an app once, per framework.
pub fn connector_snippet(kind: crate::site::SiteKind) -> &'static str {
    use crate::site::SiteKind::*;
    match kind {
        Laravel => include_str!("connectors/laravel.php"),
        Node => include_str!("connectors/express.js"),
        Python | Bot => include_str!("connectors/flask.py"),
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation() {
        assert!(AdminAction::ArmLogin { user: "me@example.com".into(), token_hash: "a".repeat(64) }.validate().is_ok());
        assert!(AdminAction::ArmLogin { user: "me".into(), token_hash: "A".repeat(64) }.validate().is_err());
        assert!(AdminAction::ArmLogin { user: "--me".into(), token_hash: "a".repeat(64) }.validate().is_err());
        assert!(AdminAction::ArmLogin { user: "a b".into(), token_hash: "a".repeat(64) }.validate().is_err());
        let r = |c: &str| AdminAction::ResetPassword { user: "admin".into(), password: "long enough password".into(), command: Some(c.into()) }.validate();
        assert!(r("node scripts/reset.js").is_ok());
        assert!(r("node a.js && rm -rf /").is_err());
        assert!(r("node a.js {port}").is_err());
        assert!(AdminAction::ResetPassword { user: "admin".into(), password: "short".into(), command: None }.validate().is_err());
        assert!(login_record(&"a".repeat(64), "admin", 100).ends_with("|admin|160\n"));
    }
}
