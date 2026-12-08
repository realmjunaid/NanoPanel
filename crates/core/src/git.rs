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
        assert_eq!(short_message(&"x".repeat(200)).len(), 120);
    }
}
