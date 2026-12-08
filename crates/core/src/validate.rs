//! Strict whitelist validators. Every value that reaches a command,
//! a path or a config file must pass one of these first.

use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ValidationError {
    #[error("{field} must be between {min} and {max} characters")]
    Length { field: &'static str, min: usize, max: usize },
    #[error("{field} contains characters that are not allowed")]
    Charset { field: &'static str },
    #[error("{0}")]
    Other(String),
}

/// Panel admin username: 3-32 chars, lowercase letters, digits, `_`, `-`, `.`;
/// must start with a letter.
pub fn admin_username(s: &str) -> Result<(), ValidationError> {
    length("username", s, 3, 32)?;
    let mut chars = s.chars();
    let first = chars.next().unwrap_or(' ');
    if !first.is_ascii_lowercase() {
        return Err(ValidationError::Charset { field: "username" });
    }
    if !s
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-' | '.'))
    {
        return Err(ValidationError::Charset { field: "username" });
    }
    Ok(())
}

/// Linux system user for a site: 3-32 chars, `[a-z][a-z0-9_]*`.
pub fn linux_username(s: &str) -> Result<(), ValidationError> {
    length("linux username", s, 3, 32)?;
    let first = s.chars().next().unwrap_or(' ');
    if !first.is_ascii_lowercase()
        || !s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return Err(ValidationError::Charset { field: "linux username" });
    }
    Ok(())
}

/// Password policy: 12-256 characters. Length beats complexity rules.
pub fn password(s: &str) -> Result<(), ValidationError> {
    length("password", s, 12, 256)
}

/// Domain name: lowercase, 1-253 chars, labels 1-63 of `[a-z0-9-]`,
/// no leading/trailing hyphen, at least one dot, TLD not numeric.
pub fn domain(s: &str) -> Result<(), ValidationError> {
    length("domain", s, 3, 253)?;
    let labels: Vec<&str> = s.split('.').collect();
    if labels.len() < 2 {
        return Err(ValidationError::Other("domain must contain a dot".into()));
    }
    for l in &labels {
        if l.is_empty() || l.len() > 63 {
            return Err(ValidationError::Other("domain label length is invalid".into()));
        }
        if l.starts_with('-') || l.ends_with('-') {
            return Err(ValidationError::Charset { field: "domain" });
        }
        if !l.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
            return Err(ValidationError::Charset { field: "domain" });
        }
    }
    if labels.last().unwrap().chars().all(|c| c.is_ascii_digit()) {
        return Err(ValidationError::Other("top-level domain cannot be numeric".into()));
    }
    Ok(())
}

/// TCP port for an app: 1024-65535.
pub fn app_port(p: u32) -> Result<(), ValidationError> {
    if (1024..=65535).contains(&p) {
        Ok(())
    } else {
        Err(ValidationError::Other("port must be between 1024 and 65535".into()))
    }
}

/// Telegram chat id: optional leading `-`, then 1-20 digits.
pub fn telegram_chat_id(s: &str) -> Result<(), ValidationError> {
    let digits = s.strip_prefix('-').unwrap_or(s);
    if digits.is_empty() || digits.len() > 20 || !digits.chars().all(|c| c.is_ascii_digit()) {
        return Err(ValidationError::Charset { field: "chat id" });
    }
    Ok(())
}

/// Telegram bot token: `<digits>:<35+ url-safe chars>`.
pub fn telegram_bot_token(s: &str) -> Result<(), ValidationError> {
    length("bot token", s, 20, 100)?;
    let (id, rest) = s
        .split_once(':')
        .ok_or(ValidationError::Charset { field: "bot token" })?;
    if id.is_empty()
        || !id.chars().all(|c| c.is_ascii_digit())
        || rest.len() < 30
        || !rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(ValidationError::Charset { field: "bot token" });
    }
    Ok(())
}

/// Email for Let's Encrypt notices: simple, strict shape.
pub fn email(s: &str) -> Result<(), ValidationError> {
    length("email", s, 6, 254)?;
    let (local, dom) = s.split_once('@').ok_or(ValidationError::Charset { field: "email" })?;
    if local.is_empty()
        || !local.chars().all(|c| c.is_ascii_alphanumeric() || "._%+-".contains(c))
        || domain(&dom.to_ascii_lowercase()).is_err()
    {
        return Err(ValidationError::Charset { field: "email" });
    }
    Ok(())
}

/// Cloudflare API token: 20-100 URL-safe characters.
pub fn cloudflare_token(s: &str) -> Result<(), ValidationError> {
    length("Cloudflare token", s, 20, 100)?;
    if !s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err(ValidationError::Charset { field: "Cloudflare token" });
    }
    Ok(())
}

fn length(field: &'static str, s: &str, min: usize, max: usize) -> Result<(), ValidationError> {
    let n = s.chars().count();
    if n < min || n > max {
        Err(ValidationError::Length { field, min, max })
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_usernames() {
        assert!(admin_username("admin").is_ok());
        assert!(admin_username("j.doe-1").is_ok());
        for bad in ["ab", "Admin", "1admin", "ad min", "admin;rm", "../x", "admin\n", "ädmin", ""] {
            assert!(admin_username(bad).is_err(), "{bad:?} should fail");
        }
        assert!(admin_username(&"a".repeat(33)).is_err());
    }

    #[test]
    fn linux_usernames() {
        assert!(linux_username("site_1").is_ok());
        for bad in ["root;", "a-b", "Site", "_x1", "x", "a$(id)"] {
            assert!(linux_username(bad).is_err(), "{bad:?} should fail");
        }
    }

    #[test]
    fn domains() {
        for ok in ["example.com", "a.b.example.co.uk", "xn--bcher-kva.de", "my-site.io"] {
            assert!(domain(ok).is_ok(), "{ok}");
        }
        for bad in [
            "example", "-a.com", "a-.com", "a..com", "ex ample.com", "EXAMPLE.com",
            "a.com;reboot", "a.com/../etc", "1.2.3.4", "a.com\n", "*.a.com", "",
        ] {
            assert!(domain(bad).is_err(), "{bad:?} should fail");
        }
        assert!(domain(&format!("{}.com", "a".repeat(64))).is_err());
    }

    #[test]
    fn emails_and_tokens() {
        assert!(email("me@example.com").is_ok());
        for bad in ["me", "@example.com", "me@", "a b@example.com", "me@example.com\n", "me@ex;ample.com"] {
            assert!(email(bad).is_err(), "{bad:?}");
        }
        assert!(cloudflare_token("abcdefghijklmnopqrstuvwxyz_1234-ABCD").is_ok());
        assert!(cloudflare_token("short").is_err());
        assert!(cloudflare_token("abcdefghijklmnopqrstuvwxyz\ndns_cloudflare_email=x").is_err());
    }

    #[test]
    fn ports() {
        assert!(app_port(3000).is_ok());
        assert!(app_port(80).is_err());
        assert!(app_port(70000).is_err());
    }

    #[test]
    fn passwords() {
        assert!(password("short").is_err());
        assert!(password("a long enough passphrase").is_ok());
    }

    #[test]
    fn telegram() {
        assert!(telegram_chat_id("-1001234567").is_ok());
        assert!(telegram_chat_id("12a").is_err());
        assert!(telegram_chat_id("-").is_err());
        assert!(telegram_bot_token("123456789:AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw1").is_ok());
        assert!(telegram_bot_token("123456789:AAH dqTcvCH1vGWJxfSeofSAs0K5PALDsaw").is_err());
        assert!(telegram_bot_token("abc:AAHdqTcvCH1vGWJxfSeofSAs0K5PALDsaw1").is_err());
    }
}
