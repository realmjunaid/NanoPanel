//! Outbound traffic of each project's Linux user (nftables counters).
//!
//! Every project runs as its own user, and so do the helper processes of
//! rootless containers (pasta / slirp4netns), so the output hook can count
//! what each project sends by socket uid. Loopback is left out: Nginx talks
//! to apps over 127.0.0.1, and what reaches visitors is counted from Nginx's
//! access log instead. Counters start at 0 when the table is (re)loaded
//! (boot, a project added or removed); the panel treats a smaller value as
//! a restart.
//!
//! This table only counts: it accepts everything and blocks nothing.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::PathBuf;

use nanopanel_core::container::ContainerAction;
use nanopanel_core::protocol::AppAction;
use nanopanel_core::site::{self, SiteKind};

use crate::host::{Host, Prog};
use crate::sites::{write_atomic, Paths, R};

pub const TABLE: &str = "nanopanel_traffic";

pub fn rules_file(paths: &Paths) -> PathBuf {
    paths.etc.join("nanopanel/traffic.nft")
}

pub fn ruleset(uids: &BTreeSet<u32>) -> String {
    let mut counters = String::new();
    let mut rules = String::new();
    for u in uids {
        counters += &format!("    counter u{u} {{\n    }}\n");
        rules += &format!("        meta skuid {u} counter name \"u{u}\"\n");
    }
    format!(
        "# Managed by NanoPanel: bytes each project user sends (counts only, blocks nothing).\n\
         table inet {TABLE}\n\
         delete table inet {TABLE}\n\
         table inet {TABLE} {{\n\
         {counters}\
         \x20   chain output {{\n\
         \x20       type filter hook output priority -150; policy accept;\n\
         \x20       oifname \"lo\" return\n\
         {rules}\
         \x20   }}\n\
         }}\n"
    )
}

/// `nft -j list counters table inet nanopanel_traffic` -> uid: bytes.
pub fn parse_counters(json: &str) -> HashMap<u32, u64> {
    let mut out = HashMap::new();
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return out };
    for item in v["nftables"].as_array().into_iter().flatten() {
        let c = &item["counter"];
        if c["table"].as_str() != Some(TABLE) {
            continue;
        }
        let Some(uid) = c["name"].as_str().and_then(|n| n.strip_prefix('u')).and_then(|n| n.parse::<u32>().ok()) else { continue };
        if let Some(b) = c["bytes"].as_u64() {
            out.insert(uid, b);
        }
    }
    out
}

fn read(host: &dyn Host) -> Option<HashMap<u32, u64>> {
    let o = host.run(Prog::Nft, &["-j", "list", "counters", "table", "inet", TABLE]).ok()?;
    o.ok.then(|| parse_counters(&o.stdout))
}

/// Make sure the table counts exactly these uids, then read the counters.
/// Loads the rules only when the set changed or the table is missing (after
/// a reboot). Any failure gives no numbers rather than an error: traffic
/// counting must never break monitoring.
pub fn sample(host: &dyn Host, paths: &Paths, uids: &BTreeSet<u32>) -> HashMap<u32, u64> {
    let text = ruleset(uids);
    let f = rules_file(paths);
    let same = fs::read_to_string(&f).ok().as_deref() == Some(text.as_str());
    if same {
        if let Some(c) = read(host) {
            if uids.iter().all(|u| c.contains_key(u)) {
                return c;
            }
        }
    }
    if write_atomic(&f, &text, 0o600).is_err() {
        return HashMap::new();
    }
    let fp = f.to_string_lossy().into_owned();
    match host.run(Prog::Nft, &["-f", &fp]) {
        Ok(o) if o.ok => read(host).unwrap_or_default(),
        _ => HashMap::new(),
    }
}

fn paused_marker(paths: &Paths, name: &str) -> PathBuf {
    paths.state.join(format!("{name}.paused"))
}

/// Whether the project is paused for using up its monthly bandwidth.
pub fn is_paused(paths: &Paths, name: &str) -> bool {
    paths.state.join(format!("{name}.paused")).is_file()
}

/// Pause a project that used up its monthly bandwidth, or bring it back.
/// Paused: its website answers with a 509 "Bandwidth limit reached" page,
/// a bot is stopped, a container project is stopped. Resumed: the normal
/// website config comes back and a bot or container project starts again.
pub fn set_paused(host: &dyn Host, paths: &Paths, name: &str, paused: bool) -> R<String> {
    site::site_name(name).map_err(|e| e.to_string())?;
    let spec = crate::sites::load_specs(paths).into_iter().find(|s| s.name == name).ok_or("project not found")?;
    let marker = paused_marker(paths, name);
    if paused == marker.is_file() {
        return Ok(if paused { format!("{name} is already paused.") } else { format!("{name} is not paused.") });
    }
    if paused {
        fs::create_dir_all(&paths.state).map_err(|e| format!("state dir: {e}"))?;
        write_atomic(&marker, "bandwidth\n", 0o600)?;
    } else {
        let _ = fs::remove_file(&marker);
    }
    let r = (|| -> R<()> {
        if spec.kind.is_web() && !spec.domains.is_empty() {
            crate::sites::apply_nginx_for(host, paths, &spec)?;
        }
        if spec.container.is_some() {
            let a = if paused { ContainerAction::Down } else { ContainerAction::Up };
            crate::container_projects::control_locked(host, paths, name, a)?;
        } else if spec.kind == SiteKind::Bot && crate::apps::live_release(paths, name).is_some() {
            crate::apps::control(host, paths, name, if paused { AppAction::Stop } else { AppAction::Start })?;
        }
        Ok(())
    })();
    if let Err(e) = r {
        // leave the marker as it was before
        if paused {
            let _ = fs::remove_file(&marker);
        } else {
            let _ = write_atomic(&marker, "bandwidth\n", 0o600);
        }
        if spec.kind.is_web() && !spec.domains.is_empty() {
            let _ = crate::sites::apply_nginx_for(host, paths, &spec);
        }
        return Err(e);
    }
    Ok(if paused { format!("{name} was paused: it used up its monthly bandwidth.") } else { format!("{name} runs again.") })
}

/// Remove the table (uninstall).
pub fn remove(host: &dyn Host, paths: &Paths) -> R<()> {
    let _ = host.run(Prog::Nft, &["delete", "table", "inet", TABLE]);
    let _ = fs::remove_file(rules_file(paths));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ruleset_counts_each_uid_and_skips_loopback() {
        let r = ruleset(&BTreeSet::from([1001, 1002]));
        for want in [
            "counter u1001 {",
            "counter u1002 {",
            "meta skuid 1001 counter name \"u1001\"",
            "oifname \"lo\" return",
            "policy accept;",
            "delete table inet nanopanel_traffic",
        ] {
            assert!(r.contains(want), "missing {want}\n{r}");
        }
        assert!(!r.contains("drop") && !r.contains("reject"), "{r}");
        let empty = ruleset(&BTreeSet::new());
        assert!(empty.contains("chain output") && !empty.contains("skuid"));
    }

    #[test]
    fn parses_counters() {
        let j = r#"{"nftables":[{"metainfo":{"version":"1.0.9"}},
            {"counter":{"family":"inet","name":"u1001","table":"nanopanel_traffic","handle":1,"packets":10,"bytes":12345}},
            {"counter":{"family":"inet","name":"u1002","table":"nanopanel_traffic","handle":2,"packets":0,"bytes":0}},
            {"counter":{"family":"inet","name":"u7","table":"other","handle":3,"packets":1,"bytes":9}},
            {"counter":{"family":"inet","name":"x;y","table":"nanopanel_traffic","handle":4,"packets":1,"bytes":9}}]}"#;
        let c = parse_counters(j);
        assert_eq!(c.get(&1001), Some(&12345));
        assert_eq!(c.get(&1002), Some(&0));
        assert_eq!(c.len(), 2);
        assert!(parse_counters("nonsense").is_empty());
    }
}
