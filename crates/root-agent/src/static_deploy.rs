//! Deploys of static sites, from a zip upload or a GitHub download.
//!
//! Nginx serves `~/public`. A deploy unpacks the new files into
//! `~/releases/<id>`, checks that there is an `index.html` (at the top, or in
//! the usual build folder such as `dist/`), and only then swaps the folders:
//! `public` becomes `releases/<old id>` and the new tree becomes `public`.
//! If any step before the swap fails, the live site is untouched. A kept old
//! tree can be swapped back in (rollback). Nginx reads the files on every
//! request, so nothing needs a reload.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use nanopanel_core::site::SiteSpec;

use crate::apps::{self, Log};
use crate::laravel_deploy::{hand_over, ids, swap_live};
use crate::sites::{self, R};
use crate::Agent;

/// Folders that usually hold the finished site when a repository keeps its
/// source at the top (checked in this order, only when the top has no index.html).
const BUILD_DIRS: [&str; 6] = ["dist", "build", "public", "docs", "_site", "out"];

fn has_index(dir: &Path) -> bool {
    matches!(fs::symlink_metadata(dir.join("index.html")), Ok(m) if m.is_file())
}

/// The folder inside `new` that holds the site: "" for the top, or a build folder.
fn site_folder(new: &Path) -> Option<&'static str> {
    if has_index(new) {
        return Some("");
    }
    BUILD_DIRS.into_iter().find(|d| apps::is_real_dir(&new.join(d)) && has_index(&new.join(d)))
}

pub(crate) fn run(agent: &Arc<Agent>, spec: &SiteSpec, id: &str, zip: &Path, log: &Log) -> R<()> {
    let (host, paths) = (agent.host.as_ref(), &agent.paths);
    let (uid, gid, web_gid) = ids(agent, spec)?;
    let step = |s: &str| {
        log.step(s);
        apps::update_release(paths, &spec.name, id, |r| r.message = s.to_string());
    };

    step("Unpack");
    let rels = apps::releases_dir(paths, &spec.name);
    sites::mkdir(host, &rels, uid, gid, 0o750)?;
    let new = rels.join(id);
    // root-only while root writes, handed over after
    sites::mkdir(host, &new, 0, 0, 0o700)?;
    let bytes = apps::unzip(host, zip, &new, 0, 0)?;
    log.line(&format!("Unpacked {:.1} MB", bytes as f64 / 1e6));

    step("Check");
    let Some(folder) = site_folder(&new) else {
        return Err("there is no index.html at the top of the files, nor in dist/, build/, public/, docs/, _site/ or out/. Is this a static site? Nothing was changed.".into());
    };
    if !folder.is_empty() {
        // the repository keeps its source at the top: the finished site is in `folder`
        log.line(&format!("Using the {folder}/ folder (it has the index.html)"));
        let src = rels.join(format!(".{id}.src"));
        let _ = fs::remove_dir_all(&src);
        fs::rename(&new, &src).map_err(|e| format!("pick the site folder: {e}"))?;
        fs::rename(src.join(folder), &new).map_err(|e| format!("pick the site folder: {e}"))?;
        fs::remove_dir_all(&src).map_err(|e| format!("clean up: {e}"))?;
    } else {
        log.line("index.html found at the top");
    }
    hand_over(host, &new, uid, web_gid)?;

    step("Switch");
    {
        // no backup restore or site change may run during the swap
        let _g = agent.lock.blocking_lock();
        swap_live(paths, &spec.name, id, "public", None, log)?;
    }
    Ok(())
}

/// Swap a kept release back in.
pub fn rollback(agent: &Arc<Agent>, spec: &SiteSpec, id: &str) -> R<String> {
    let log = Log(apps::log_file(&agent.paths, &spec.name, id));
    log.line(&format!("\n==> Rollback to {id}"));
    // the agent lock is already held for rollbacks
    swap_live(&agent.paths, &spec.name, id, "public", None, &log)?;
    Ok(format!("Release {id} is live again."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_folder_with_the_index() {
        let d = tempfile::tempdir().unwrap();
        let t = |files: &[&str]| {
            let root = tempfile::tempdir_in(d.path()).unwrap();
            for f in files {
                let p = root.path().join(f);
                fs::create_dir_all(p.parent().unwrap()).unwrap();
                fs::write(p, "x").unwrap();
            }
            site_folder(root.path())
        };
        assert_eq!(t(&["index.html", "dist/index.html"]), Some(""));
        assert_eq!(t(&["src/main.js", "dist/index.html"]), Some("dist"));
        assert_eq!(t(&["docs/index.html", "build/index.html"]), Some("build"));
        assert_eq!(t(&["src/index.html"]), None);
        assert_eq!(t(&["README.md"]), None);
        // a folder named index.html is not an index
        assert_eq!(t(&["index.html/x"]), None);
    }
}
