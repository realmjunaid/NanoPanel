//! GitHub deploy source: repository, branch and commit names.

use serde::{Deserialize, Serialize};

use crate::validate::ValidationError;

fn err<T>(m: &str) -> Result<T, ValidationError> {
    Err(ValidationError::Other(m.into()))
}

/// `owner/name` as GitHub allows it.
pub fn github_repo(s: &str) -> Result<(), ValidationError> {
    let Some((owner, name)) = s.split_once('/') else {
        return err("the repository must look like owner/name");
    };
    let ok = |p: &str, max: usize| !p.is_empty() && p.len() <= max && p.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) && !p.starts_with('.') && p != "..";
    if !ok(owner, 39) || !ok(name, 100) {
        return err("the repository must look like owner/name");
    }
    Ok(())
}

/// A branch name (git check-ref-format rules, narrowed).
pub fn git_branch(s: &str) -> Result<(), ValidationError> {
    let bad = s.is_empty()
        || s.len() > 200
        || s.starts_with(['-', '/', '.'])
        || s.ends_with(['/', '.'])
        || s.ends_with(".lock")
        || s.contains("..")
        || s.contains("//")
        || s.contains("@{")
        || !s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./+".contains(c));
    if bad {
        return err("invalid branch name");
    }
    Ok(())
}

pub fn git_sha(s: &str) -> Result<(), ValidationError> {
    if s.len() != 40 || !s.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)) {
        return err("invalid commit id");
    }
    Ok(())
}

/// The address the browser uses for the panel, e.g. `https://203.0.113.5:8443`
/// or `https://panel.example.com`: scheme, host and optional port, nothing else.
/// GitHub is told to send the browser back to it, so it must be strict.
pub fn panel_origin(s: &str) -> Result<(), ValidationError> {
    let Some(rest) = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")) else {
        return err("the panel address must start with https:// or http://");
    };
    let (host, port) = match rest.rsplit_once(':') {
        Some((h, p)) if !p.contains(']') => (h, Some(p)),
        _ => (rest, None),
    };
    let host_ok = !host.is_empty() && host.len() <= 100 && !host.starts_with(['.', '-']) && host.chars().all(|c| c.is_ascii_alphanumeric() || ".-".contains(c) || c == '[' || c == ']' || c == ':');
    let port_ok = port.map(|p| !p.is_empty() && p.len() <= 5 && p.chars().all(|c| c.is_ascii_digit())).unwrap_or(true);
    if !host_ok || !port_ok || s.len() > 120 {
        return err("the panel address must be a plain host name or IP address, with an optional port");
    }
    Ok(())
}

/// The name a GitHub App gets: letters, digits, spaces and hyphens, 34 characters at most.
pub fn github_app_name(s: &str) -> Result<(), ValidationError> {
    let ok = !s.is_empty() && s.len() <= 34 && s.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '-') && !s.ends_with([' ', '-']);
    if !ok {
        return err("the app name may use letters, digits, spaces and hyphens (34 characters at most)");
    }
    Ok(())
}

/// A GitHub user or organization name.
pub fn github_login(s: &str) -> Result<(), ValidationError> {
    let ok = !s.is_empty() && s.len() <= 39 && s.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if !ok {
        return err("that does not look like a GitHub user or organization name");
    }
    Ok(())
}

/// The URL name (slug) GitHub gives an app.
pub fn github_slug(s: &str) -> Result<(), ValidationError> {
    if s.is_empty() || s.len() > 60 || !s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') || s.starts_with('-') {
        return err("invalid app name from GitHub");
    }
    Ok(())
}

/// An id GitHub hands out (app, installation): digits only.
pub fn github_numeric_id(s: &str) -> Result<(), ValidationError> {
    if s.is_empty() || s.len() > 18 || !s.chars().all(|c| c.is_ascii_digit()) {
        return err("invalid id from GitHub");
    }
    Ok(())
}

/// Where a release came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommitRef {
    pub repo: String,
    pub branch: String,
    pub sha: String,
    /// First line of the commit message, shortened.
    pub message: String,
}

impl CommitRef {
    pub fn validate(&self) -> Result<(), ValidationError> {
        github_repo(&self.repo)?;
        git_branch(&self.branch)?;
        git_sha(&self.sha)?;
        if self.message.len() > 300 || self.message.chars().any(|c| c.is_control()) {
            return err("invalid commit message");
        }
        Ok(())
    }
}

/// First line of a commit message, at most 120 characters, no control characters.
pub fn short_message(m: &str) -> String {
    let line: String = m.lines().next().unwrap_or("").chars().filter(|c| !c.is_control()).collect();
    if line.chars().count() > 120 {
        format!("{}...", line.chars().take(117).collect::<String>())
    } else {
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for ok in ["octo/app", "my-org/my.repo", "a/b_c"] {
            assert!(github_repo(ok).is_ok(), "{ok}");
        }
        for bad in ["octo", "octo/", "/app", "a/b/c", "a/..", "a/.git", "a b/c", "a/b?x=1", "https://github.com/a/b"] {
            assert!(github_repo(bad).is_err(), "{bad}");
        }
        for ok in ["main", "feature/x-1", "release/1.2", "v2+build"] {
            assert!(git_branch(ok).is_ok(), "{ok}");
        }
        for bad in ["", "-x", "a..b", "a/", "x.lock", "a b", "a@{1}", "a;rm", "$(id)", "../main"] {
            assert!(git_branch(bad).is_err(), "{bad}");
        }
        assert!(git_sha(&"a".repeat(40)).is_ok());
        assert!(git_sha(&"A".repeat(40)).is_err());
        assert!(git_sha("abc").is_err());
        assert_eq!(short_message("Fix bug\n\nlong body"), "Fix bug");
    }

    #[test]
    fn github_app_names() {
        for ok in ["https://203.0.113.5:8443", "https://panel.example.com", "http://localhost:18443", "https://[::1]:8443", "https://a-b.example.com"] {
            assert!(panel_origin(ok).is_ok(), "{ok}");
        }
        for bad in ["", "ftp://x", "https://", "https://x/", "https://x/path", "https://user@x", "https://x?a=1", "https://x#f", "https://x:99999999", "https://x y", "https://.x", "javascript:alert(1)", "https://x:80/\u{0}"] {
            assert!(panel_origin(bad).is_err(), "{bad}");
        }
        for ok in ["NanoPanel", "NanoPanel-7f3a", "My panel 2"] {
            assert!(github_app_name(ok).is_ok(), "{ok}");
        }
        for bad in ["", "-x", "x-", "a<b", "a;b", &"x".repeat(35)] {
            assert!(github_app_name(bad).is_err(), "{bad}");
        }
        assert!(github_login("my-org").is_ok() && github_login("a/b").is_err() && github_login("").is_err());
        assert!(github_slug("nanopanel-7f3a").is_ok() && github_slug("Bad").is_err() && github_slug("a/b").is_err());
        assert!(github_numeric_id("12345").is_ok() && github_numeric_id("12a").is_err() && github_numeric_id("").is_err());
        assert_eq!(short_message(&"x".repeat(200)).len(), 120);
    }
}
