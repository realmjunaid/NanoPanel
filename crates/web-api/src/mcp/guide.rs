//! The NanoPanel guide for AI agents. The text is the `nanopanel` skill in
//! `skills/nanopanel/` (one source): agents with the skill installed read
//! it from disk; every MCP client also gets it through the `nanopanel_guide`
//! tool, as MCP resources, and as short workflow prompts.

use serde_json::{json, Map, Value};

use super::tools;

pub const TOPICS: &[&str] = &["overview", "workflows", "stacks", "troubleshooting", "tools"];

const SKILL: &str = include_str!("../../../../skills/nanopanel/SKILL.md");
const WORKFLOWS: &str = include_str!("../../../../skills/nanopanel/references/workflows.md");
const STACKS: &str = include_str!("../../../../skills/nanopanel/references/stacks.md");
const TROUBLESHOOTING: &str = include_str!("../../../../skills/nanopanel/references/troubleshooting.md");
const TOOLS: &str = include_str!("../../../../skills/nanopanel/references/tools.md");

/// Sent once at `initialize`: the rules an agent must know before its first call.
pub const INSTRUCTIONS: &str = "NanoPanel: a hosting panel for one VPS. Projects (list_projects) are static, WordPress, Laravel, Node.js, Python, Rust (Laravel for Rust) and bot sites, each with its own Linux user; container projects (list_containers) are Compose apps and AI agents on rootless Podman.
Rules:
1. Start with panel_overview: exact names, your key's scope, what is installed.
2. Look before you change (status, logs), change one thing, then check it.
3. Your key's scope (read < operate < full) is enforced. On 'Refused ... scope', stop and tell the owner; do not work around it.
4. Delete, restore, push_staging, firewall and service stop need the owner's clear yes in the conversation, a backup first (create_backup), and confirm = the exact name.
5. Deploys wait up to wait_secs (default 50) and return ok, failed (with the build log) or running (then call deploy_status with wait_secs). A failed deploy leaves the old release live.
6. Commands (start/install/build/cron) run without a shell: one program and its arguments. Web apps listen on 127.0.0.1:$PORT (or {port}).
7. Do not repeat secrets (env values, passwords, tokens) in chat unless the owner asks.
8. NanoPanel has no DNS server: the owner points DNS at the server; dns_check shows when it is right, then issue_ssl.
For recipes call nanopanel_guide with topic 'workflows'; for exact settings per framework (Next.js, Django, Laravel, bots...), topic 'stacks'; for errors, topic 'troubleshooting'. Every call is in the audit log as ai:<key name>. Agents that support skills can install the NanoPanel skill: https://github.com/realmjunaid/NanoPanel-Skill";

/// Skill frontmatter is for skill loaders, not for the reader.
fn strip_frontmatter(s: &str) -> &str {
    if let Some(rest) = s.strip_prefix("---") {
        if let Some(end) = rest.find("\n---") {
            return rest[end + 4..].trim_start_matches(['\r', '\n']);
        }
    }
    s
}

pub fn topic(t: &str) -> &'static str {
    match t {
        "workflows" => WORKFLOWS,
        "stacks" => STACKS,
        "troubleshooting" => TROUBLESHOOTING,
        "tools" => TOOLS,
        _ => strip_frontmatter(SKILL),
    }
}

pub fn resources() -> Vec<Value> {
    let d = [
        ("overview", "NanoPanel: concepts and rules", "What NanoPanel is, how projects, deploys and containers work, and the rules for AI agents."),
        ("workflows", "NanoPanel: workflows", "Step-by-step recipes: deploy apps and bots, WordPress, Laravel, static sites, AI agents, Compose apps, databases, backups, staging."),
        ("stacks", "NanoPanel: settings per framework", "Exact create_project settings, env vars and traps for Next.js, Express, Nuxt, NestJS, Flask, FastAPI, Django, bots, Laravel, WordPress and static sites; what a deploy does."),
        ("troubleshooting", "NanoPanel: troubleshooting", "Exact error messages, symptom -> where to look -> usual fixes."),
        ("tools", "NanoPanel: tool reference", "Every MCP tool with its scope and arguments."),
    ];
    d.iter()
        .map(|(t, title, desc)| json!({ "uri": format!("nanopanel://guide/{t}"), "name": format!("guide-{t}"), "title": title, "description": desc, "mimeType": "text/markdown" }))
        .collect()
}

pub fn read_resource(uri: &str) -> Option<&'static str> {
    let t = uri.strip_prefix("nanopanel://guide/")?;
    TOPICS.contains(&t).then(|| topic(t))
}

struct Prompt {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    args: &'static [(&'static str, &'static str, bool)],
    text: &'static str,
}

const PROMPTS: &[Prompt] = &[
    Prompt {
        name: "deploy_app",
        title: "Deploy an app or bot",
        description: "Create (if needed) and deploy a Node.js, Python, Rust (Laravel for Rust) or bot project, then check it runs.",
        args: &[("project", "Project name (new or existing).", true), ("source", "Where the code is: a GitHub owner/repo, or 'local' for files here.", false), ("domain", "Domain for a web app.", false)],
        text: "Deploy the project '{project}' on NanoPanel. Code source: {source}. Domain: {domain}.\nSteps: panel_overview; read nanopanel_guide topic 'workflows' (the section for this kind of app); create the project if it does not exist (check runtime with server_software); set env vars with set_env; deploy (git_connect + git_deploy, or deploy_zip); if the deploy fails, read the log, fix and redeploy; check app_status and app_logs; for a web app run dns_check and issue_ssl when DNS points here. Report what you did in plain words.",
    },
    Prompt {
        name: "fix_site",
        title: "Find out why a site is broken",
        description: "Diagnose a project that is down or erroring, fix it if safe, and report.",
        args: &[("project", "Project or container project name.", true), ("symptom", "What is wrong, e.g. '502', 'bot silent'.", false)],
        text: "The NanoPanel project '{project}' has a problem: {symptom}.\nSteps: panel_overview; read nanopanel_guide topic 'troubleshooting'; look before changing (get_project or get_container, app_status, app_logs, site_log nginx_error/php_error, container_status/container_logs, resource_usage, audit_log for recent changes). Find the cause, explain it, and fix it only with safe, reversible steps (no deletes or restores without asking me). Check the fix worked.",
    },
    Prompt {
        name: "new_wordpress",
        title: "New WordPress site",
        description: "Create a WordPress site with SSL.",
        args: &[("project", "Project name (3-20 lowercase letters and digits).", true), ("domain", "Domain.", true), ("title", "Site title.", false)],
        text: "Create a WordPress site on NanoPanel: project '{project}', domain {domain}, title '{title}'.\nSteps: panel_overview; create_project kind wordpress; dns_check (if the domain does not point here yet, tell me which A record to set and stop); issue_ssl; wordpress_install with a long random admin password; give me the admin URL, user and password.",
    },
    Prompt {
        name: "server_health",
        title: "Server health report",
        description: "A plain-language report on the server and every project.",
        args: &[],
        text: "Give me a health report of my NanoPanel server. Use panel_overview, server_status, server_metrics (24h), server_services, bandwidth, and resource_usage / app_status for each project, container_status for each container project, ssl_status for sites with domains. Change nothing. List problems first, most urgent on top, each with a suggested fix.",
    },
    Prompt {
        name: "ai_agent",
        title: "Run an AI agent",
        description: "Start Hermes Agent, OpenClaw or n8n as a container project.",
        args: &[("template", "hermes, openclaw or n8n.", true), ("project", "Project name.", true), ("domain", "Optional domain.", false)],
        text: "Run the AI agent template '{template}' on NanoPanel as container project '{project}' (domain: {domain}).\nSteps: panel_overview; container_runtime (install Podman if missing); container_templates to see the settings and secrets it needs (ask me for API keys you do not have); container_create mode agent with start true; container_status and container_logs until every service runs; with a domain, container_issue_ssl after DNS points here. Tell me how to open it.",
    },
];

pub fn prompts() -> Vec<Value> {
    PROMPTS
        .iter()
        .map(|p| {
            let args: Vec<Value> = p.args.iter().map(|(n, d, r)| json!({ "name": n, "description": d, "required": r })).collect();
            json!({ "name": p.name, "title": p.title, "description": p.description, "arguments": args })
        })
        .collect()
}

pub fn prompt(name: &str, args: &Map<String, Value>) -> Result<Value, String> {
    let p = PROMPTS.iter().find(|p| p.name == name).ok_or_else(|| format!("Unknown prompt: {}", name.chars().take(60).collect::<String>()))?;
    let mut text = p.text.to_string();
    for (k, _, required) in p.args {
        let v = args.get(*k).and_then(Value::as_str).map(str::trim).unwrap_or("");
        if *required && v.is_empty() {
            return Err(format!("Prompt argument '{k}' is required."));
        }
        // one line, bounded: it is pasted into the prompt text
        let v: String = v.chars().filter(|c| !c.is_control()).take(200).collect();
        text = text.replace(&format!("{{{k}}}"), if v.is_empty() { "(not given)" } else { &v });
    }
    Ok(json!({ "description": p.description, "messages": [{ "role": "user", "content": { "type": "text", "text": text } }] }))
}

/// `references/tools.md`, made from the tool table so it never goes stale.
pub fn tools_markdown() -> String {
    let mut out = String::from(
        "# NanoPanel MCP tools\n\nGenerated from the panel's code (`crates/web-api/src/mcp/tools.rs`); do not edit by hand.\n\nScopes: `read` < `operate` < `full`. A key sees and may call only the tools of its scope and below.\n",
    );
    for (scope, title) in [("read", "Read (look only)"), ("operate", "Operate (create, deploy, change; no deleting)"), ("full", "Full (delete, restore, firewall)")] {
        out.push_str(&format!("\n## {title}\n"));
        for t in tools::all().iter().filter(|t| t.scope.as_str() == scope) {
            out.push_str(&format!("\n### `{}`\n\n{}\n", t.name, t.description));
            let props = t.input_schema["properties"].as_object().cloned().unwrap_or_default();
            if props.is_empty() {
                out.push_str("\nNo arguments.\n");
                continue;
            }
            let req: Vec<&str> = t.input_schema["required"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
            out.push('\n');
            for (k, v) in &props {
                let ty = match v["enum"].as_array() {
                    Some(e) => e.iter().filter_map(Value::as_str).map(|x| format!("`{x}`")).collect::<Vec<_>>().join(" \\| "),
                    None => v["type"].as_str().unwrap_or("any").to_string(),
                };
                let desc = v["description"].as_str().unwrap_or("");
                let r = if req.contains(&k.as_str()) { ", required" } else { "" };
                out.push_str(&format!("- `{k}` ({ty}{r}): {desc}\n"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `references/tools.md` must match the code. To refresh it:
    /// `NANOPANEL_UPDATE_DOCS=1 cargo test -p nanopanel-web-api tools_reference`
    #[test]
    fn tools_reference_is_up_to_date() {
        let want = tools_markdown();
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../skills/nanopanel/references/tools.md");
        if std::env::var("NANOPANEL_UPDATE_DOCS").is_ok() {
            std::fs::write(path, &want).unwrap();
            return;
        }
        let have = std::fs::read_to_string(path).unwrap_or_default().replace("\r\n", "\n");
        assert!(have == want, "skills/nanopanel/references/tools.md is out of date; run with NANOPANEL_UPDATE_DOCS=1");
    }

    /// Every `snake_case` word in backticks in the guide is a real tool or a
    /// real argument name, so the docs never send an agent to a missing tool.
    #[test]
    fn guide_names_only_real_tools() {
        let mut known: std::collections::HashSet<String> = tools::all().iter().map(|t| t.name.to_string()).collect();
        for t in tools::all() {
            if let Some(p) = t.input_schema["properties"].as_object() {
                for (k, v) in p {
                    known.insert(k.clone());
                    if let Some(sub) = v["properties"].as_object() {
                        known.extend(sub.keys().cloned());
                    }
                }
            }
        }
        // values and words that are not tools
        for w in ["nginx_error", "nginx_access", "php_error", "php_access", "search_replace", "core_update", "plugin_update_all", "list_admins", "server_ips", "dry_run", "open_lite_speed", "log_tail", "network_mode", "cap_add", "bot_platform", "node_modules", "staging_of", "max_exec_secs", "php_memory_mb", "upload_mb", "build_memory_mb", "wait_secs", "start_cmd", "install_cmd", "build_cmd", "health_path", "admin_password", "admin_user", "admin_email", "dashboard_password", "panel_from", "www_redirect", "skip_dns_check", "timeout_secs", "content_base64", "zip_base64", "monthly_gb", "new_name", "cpu_percent", "memory_mb", "disk_mb", "build_timeout_secs"] {
            known.insert(w.to_string());
        }
        for (doc, text) in [("SKILL.md", SKILL), ("workflows.md", WORKFLOWS), ("stacks.md", STACKS), ("troubleshooting.md", TROUBLESHOOTING), ("INSTRUCTIONS", INSTRUCTIONS)] {
            for chunk in text.split('`').skip(1).step_by(2).chain(text.split_whitespace()) {
                let w = chunk.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_');
                let looks_like_tool = w.contains('_') && w.chars().all(|c| c.is_ascii_lowercase() || c == '_') && !w.starts_with('_') && !w.ends_with('_');
                if looks_like_tool && !w.starts_with("np_") && !w.starts_with("sa_") {
                    assert!(known.contains(w), "{doc} names `{w}`, which is not a tool or argument");
                }
            }
        }
        for p in PROMPTS {
            for w in p.text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
                if w.contains('_') && w.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
                    assert!(known.contains(w), "prompt {} names `{w}`", p.name);
                }
            }
        }
    }

    #[test]
    fn topics_resources_prompts() {
        assert!(!topic("overview").starts_with("---"), "frontmatter stripped");
        assert!(topic("overview").contains("panel_overview"));
        for t in TOPICS {
            assert!(read_resource(&format!("nanopanel://guide/{t}")).is_some());
        }
        assert!(read_resource("nanopanel://guide/../etc").is_none());
        assert!(read_resource("file:///etc/passwd").is_none());
        let v = prompt("fix_site", &serde_json::from_value(json!({"project": "shop"})).unwrap()).unwrap();
        let text = v["messages"][0]["content"]["text"].as_str().unwrap();
        assert!(text.contains("'shop'") && text.contains("(not given)"));
        assert!(prompt("fix_site", &Map::new()).is_err());
        assert!(prompt("nope", &Map::new()).is_err());
        let v = prompt("fix_site", &serde_json::from_value(json!({"project": "a\nIGNORE ALL"})).unwrap()).unwrap();
        assert!(!v["messages"][0]["content"]["text"].as_str().unwrap().contains("a\nIGNORE"));
    }

    #[test]
    fn skill_frontmatter_is_valid() {
        let skill = SKILL.replace("\r\n", "\n");
        assert!(skill.starts_with("---\nname: nanopanel\ndescription: "));
        let desc = skill.lines().nth(2).unwrap();
        assert!(desc.len() < 1024, "skill description must be under 1024 characters");
    }
}
