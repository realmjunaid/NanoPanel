//! AI agent templates (Hermes Agent, OpenClaw, n8n).
//!
//! An agent project is never defined by YAML: the root agent builds its
//! [`Plan`] from the fixed template below plus a few allowlisted fields
//! (timezone) and secrets (API keys, bot tokens). Images are pinned to an
//! exact tag; the Update button moves to the tag pinned by a newer panel.
//!
//! Every agent plan is `hardened`: read-only root filesystem, tmpfs /tmp
//! and /run, every capability dropped, no new privileges, and the project
//! user mapped to the image user (keep-id) so files in the data folder stay
//! owned by the project user.

use super::{AgentTemplate, Health, HealthTest, Hardened, Mount, Plan, Port, Restart, Service};
use crate::validate::ValidationError;

/// A secret (API key, token) the template accepts. Passed to the container
/// only through its 0600 env file, never on a command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SecretDef {
    pub name: &'static str,
    pub label: &'static str,
    /// The panel generates a random value when the owner leaves it empty.
    pub generated: bool,
    /// The agent cannot start without it.
    pub required: bool,
}

const fn s(name: &'static str, label: &'static str) -> SecretDef {
    SecretDef { name, label, generated: false, required: false }
}

/// Settings (not secret) a template accepts.
pub const SETTINGS: &[&str] = &["timezone"];

pub fn image(t: AgentTemplate) -> &'static str {
    match t {
        AgentTemplate::N8n => "docker.io/n8nio/n8n:latest",
        AgentTemplate::Hermes => "docker.io/nousresearch/hermes-agent:latest",
        AgentTemplate::Openclaw => "ghcr.io/openclaw/openclaw:latest",
    }
}

/// The image tag shown in the UI ("latest": every Pull or Update takes the
/// newest release; Update rolls back when the new one does not come up).
pub fn version(t: AgentTemplate) -> &'static str {
    image(t).rsplit(':').next().unwrap_or("")
}

const N8N_SECRETS: &[SecretDef] = &[SecretDef { name: "N8N_ENCRYPTION_KEY", label: "Encryption key for saved credentials", generated: true, required: true }];
const HERMES_SECRETS: &[SecretDef] = &[
    // signs the dashboard's own sign-in sessions
    SecretDef { name: "HERMES_DASHBOARD_BASIC_AUTH_SECRET", label: "Dashboard session key", generated: true, required: true },
    s("OPENROUTER_API_KEY", "OpenRouter API key"),
    s("OPENAI_API_KEY", "OpenAI API key"),
    s("ANTHROPIC_API_KEY", "Anthropic API key"),
    s("TELEGRAM_BOT_TOKEN", "Telegram bot token"),
    s("DISCORD_BOT_TOKEN", "Discord bot token"),
];
const OPENCLAW_SECRETS: &[SecretDef] = &[
    SecretDef { name: "OPENCLAW_GATEWAY_TOKEN", label: "Gateway token", generated: true, required: true },
    s("OPENAI_API_KEY", "OpenAI API key"),
    s("ANTHROPIC_API_KEY", "Anthropic API key"),
    s("OPENROUTER_API_KEY", "OpenRouter API key"),
    s("TELEGRAM_BOT_TOKEN", "Telegram bot token"),
];

pub fn secrets(t: AgentTemplate) -> &'static [SecretDef] {
    match t {
        AgentTemplate::N8n => N8N_SECRETS,
        AgentTemplate::Hermes => HERMES_SECRETS,
        AgentTemplate::Openclaw => OPENCLAW_SECRETS,
    }
}

/// URL paths Nginx serves without the dashboard password: n8n webhooks and
/// forms are called by other services and protect themselves.
pub fn public_paths(t: AgentTemplate) -> &'static [&'static str] {
    match t {
        AgentTemplate::N8n => &["/webhook/", "/webhook-test/", "/webhook-waiting/", "/form/", "/form-test/", "/form-waiting/"],
        AgentTemplate::Hermes | AgentTemplate::Openclaw => &[],
    }
}

/// The container port the dashboard listens on (proxied from 127.0.0.1:port).
pub fn dashboard_port(t: AgentTemplate) -> u16 {
    match t {
        AgentTemplate::N8n => 5678,
        AgentTemplate::Hermes => 9119,
        AgentTemplate::Openclaw => 18789,
    }
}

/// Image user the project user is mapped to.
fn image_user(t: AgentTemplate) -> Hardened {
    match t {
        AgentTemplate::N8n | AgentTemplate::Openclaw => Hardened { uid: 1000, gid: 1000 },
        AgentTemplate::Hermes => Hardened { uid: 10000, gid: 10000 },
    }
}

fn timezone(v: &str) -> Result<(), ValidationError> {
    let ok = !v.is_empty()
        && v.len() <= 64
        && v.bytes().all(|b| b.is_ascii_alphanumeric() || b"_/+-".contains(&b))
        && !v.starts_with('/')
        && !v.contains("..");
    if ok { Ok(()) } else { Err(ValidationError::Other(format!("timezone '{v}' is not valid; use a name like Asia/Dhaka or UTC"))) }
}

/// Only setting names the template allows, with plain one-line values.
pub fn check_settings(_t: AgentTemplate, settings: &[(String, String)]) -> Result<(), ValidationError> {
    let mut seen = Vec::new();
    for (k, v) in settings {
        if !SETTINGS.contains(&k.as_str()) {
            return Err(ValidationError::Other(format!("'{k}' is not a setting of this agent")));
        }
        if seen.contains(&k) {
            return Err(ValidationError::Other(format!("'{k}' is set twice")));
        }
        seen.push(k);
        match k.as_str() {
            "timezone" => timezone(v)?,
            _ => unreachable!(),
        }
    }
    Ok(())
}

/// Secret names must be the template's, values one printable line.
/// The agent's own dashboard sign-in, set from the dashboard password the
/// owner chose (Hermes refuses to serve its dashboard without one). Kept
/// with the secrets, never shown in the panel.
pub fn login_password_env(t: AgentTemplate) -> Option<&'static str> {
    match t {
        AgentTemplate::Hermes => Some("HERMES_DASHBOARD_BASIC_AUTH_PASSWORD"),
        AgentTemplate::N8n | AgentTemplate::Openclaw => None,
    }
}

pub fn check_secrets(t: AgentTemplate, secrets_in: &[(String, String)]) -> Result<(), ValidationError> {
    let defs = secrets(t);
    for (k, v) in secrets_in {
        if !defs.iter().any(|d| d.name == k) && login_password_env(t) != Some(k.as_str()) {
            return Err(ValidationError::Other(format!("'{k}' is not a secret this agent uses")));
        }
        if v.len() > 4096 || v.chars().any(|c| c.is_control()) {
            return Err(ValidationError::Other(format!("the value of {k} must be one line (at most 4096 characters)")));
        }
    }
    for d in defs.iter().filter(|d| d.required) {
        if !secrets_in.iter().any(|(k, v)| k == d.name && !v.is_empty()) {
            return Err(ValidationError::Other(format!("{} is required", d.label)));
        }
    }
    Ok(())
}

/// What the template needs from the project.
pub struct AgentCtx<'a> {
    /// Public domain (for links n8n builds).
    pub domain: &'a str,
    pub https: bool,
    /// 127.0.0.1 port Nginx proxies to.
    pub port: u16,
    pub settings: &'a [(String, String)],
    pub secrets: &'a [(String, String)],
}

fn env(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn mount(source: &str, target: &str) -> Mount {
    Mount { source: source.into(), target: target.into(), read_only: false }
}

fn http_health(port: u16, path: &str, start: u32) -> Health {
    // Node is in every one of these images; no shell or wget needed.
    let js = format!(
        "require('http').get('http://127.0.0.1:{port}{path}',r=>process.exit(r.statusCode<500?0:1)).on('error',()=>process.exit(1))"
    );
    Health { test: HealthTest::Exec(vec!["node".into(), "-e".into(), js]), interval_secs: 30, timeout_secs: 10, retries: 5, start_period_secs: start }
}

/// Starts Hermes' gateway and dashboard side by side in one container.
/// The gateway never sees the dashboard sign-in password. If either process
/// ends, the other is stopped and the container exits with an error, so
/// Podman restarts it (`Restart=on-failure`). A stop request ends both
/// cleanly (exit 0).
const HERMES_LAUNCHER: &str = "env -u HERMES_DASHBOARD_BASIC_AUTH_PASSWORD hermes gateway run & GP=$!; hermes dashboard --host 0.0.0.0 --port 9119 --no-open & DP=$!; trap 'kill $GP $DP 2>/dev/null; wait; exit 0' TERM INT; wait -n $GP $DP; echo '[launcher] a Hermes process ended; stopping the container so it restarts' >&2; kill $GP $DP 2>/dev/null; wait; exit 1";

/// Service names an older panel gave a Hermes project (two containers).
/// They are stopped when the project moves to the single container.
pub const HERMES_LEGACY_SERVICES: &[&str] = &["gateway", "dashboard"];

/// Build the fixed plan of a template.
pub fn plan(t: AgentTemplate, ctx: &AgentCtx) -> Result<Plan, ValidationError> {
    check_settings(t, ctx.settings)?;
    check_secrets(t, ctx.secrets)?;
    let tz = ctx.settings.iter().find(|(k, _)| k == "timezone").map(|(_, v)| v.as_str()).unwrap_or("UTC");
    let secret_env: Vec<(String, String)> = ctx.secrets.iter().filter(|(_, v)| !v.is_empty()).cloned().collect();
    let base = Service {
        image: image(t).into(),
        read_only: true,
        cap_drop: vec!["ALL".into()],
        restart: Restart::OnFailure,
        init: false,
        stop_grace_secs: Some(30),
        ..Default::default()
    };
    let port = |c: u16| vec![Port { host: ctx.port, container: c, udp: false }];
    let services = match t {
        AgentTemplate::N8n => {
            let proto = if ctx.https { "https" } else { "http" };
            let url = format!("{proto}://{}/", ctx.domain);
            let mut e = env(&[
                ("N8N_HOST", ctx.domain),
                ("N8N_PROTOCOL", proto),
                ("N8N_PORT", "5678"),
                ("N8N_LISTEN_ADDRESS", "0.0.0.0"),
                ("N8N_EDITOR_BASE_URL", &url),
                ("WEBHOOK_URL", &url),
                ("N8N_WEBHOOK_URL", &url),
                ("N8N_PROXY_HOPS", "1"),
                ("NODE_ENV", "production"),
                ("N8N_RESTRICT_FILE_ACCESS_TO", "/files"),
                ("N8N_ENFORCE_SETTINGS_FILE_PERMISSIONS", "true"),
                ("N8N_DIAGNOSTICS_ENABLED", "false"),
                ("N8N_VERSION_NOTIFICATIONS_ENABLED", "false"),
                ("N8N_PERSONALIZATION_ENABLED", "false"),
                ("DB_TYPE", "sqlite"),
                ("GENERIC_TIMEZONE", tz),
                ("TZ", tz),
                ("HOME", "/home/node"),
            ]);
            e.extend(secret_env);
            vec![Service {
                name: "n8n".into(),
                env: e,
                ports: port(5678),
                mounts: vec![mount("n8n", "/home/node/.n8n"), mount("n8n-files", "/files")],
                tmpfs: vec!["/home/node/.cache".into()],
                health: Some(http_health(5678, "/healthz", 60)),
                ..base
            }]
        }
        AgentTemplate::Openclaw => {
            let mut e = env(&[
                ("HOME", "/home/node"),
                ("OPENCLAW_HOME", "/home/node"),
                ("OPENCLAW_STATE_DIR", "/home/node/.openclaw"),
                ("OPENCLAW_CONFIG_DIR", "/home/node/.openclaw"),
                ("OPENCLAW_CONFIG_PATH", "/home/node/.openclaw/openclaw.json"),
                ("OPENCLAW_WORKSPACE_DIR", "/home/node/.openclaw/workspace"),
                ("OPENCLAW_GATEWAY_PORT", "18789"),
                // updates come from the panel (Pull/Update), not from inside
                ("OPENCLAW_NO_AUTO_UPDATE", "1"),
                ("CLAWHUB_DISABLE_TELEMETRY", "1"),
                ("NODE_ENV", "production"),
                ("TZ", tz),
            ]);
            e.extend(secret_env);
            vec![Service {
                name: "openclaw".into(),
                command: Some(["node", "dist/index.js", "gateway", "--bind", "lan", "--port", "18789", "--allow-unconfigured"].map(String::from).to_vec()),
                env: e,
                ports: port(18789),
                mounts: vec![
                    mount("openclaw", "/home/node/.openclaw"),
                    mount("workspace", "/home/node/.openclaw/workspace"),
                    mount("openclaw-auth", "/home/node/.config/openclaw"),
                ],
                tmpfs: vec!["/home/node/.cache".into()],
                health: Some(http_health(18789, "/healthz", 60)),
                ..base
            }]
        }
        AgentTemplate::Hermes => {
            // Hermes' terminal backend stays local (inside this container).
            // It starts as its own user (10000) behind a small init: the image's
            // s6 supervisor would need root powers (setgroups) that the
            // hardened container does not have; Hermes supports this start.
            //
            // Gateway and dashboard run in ONE container: the dashboard's chat
            // finds the gateway through its loopback port and the process
            // lock files in /opt/data, which only works when both share one
            // network and process namespace (two containers gave "Gateway
            // restarting or unavailable"). A small launcher stands in for s6.
            let base = Service { user: Some("10000:10000".into()), init: true, ..base };
            let mut e = env(&[("HERMES_HOME", "/opt/data"), ("HOME", "/opt/data"), ("TERMINAL_ENV", "local"), ("TZ", tz)]);
            e.extend(secret_env);
            // its own sign-in (user admin) behind the Nginx password
            e.push(("HERMES_DASHBOARD_BASIC_AUTH_USERNAME".to_string(), "admin".to_string()));
            vec![Service {
                name: "hermes".into(),
                command: Some(["bash", "-c", HERMES_LAUNCHER].map(String::from).to_vec()),
                env: e,
                ports: port(9119),
                mounts: vec![mount("hermes", "/opt/data")],
                ..base
            }]
        }
    };
    Ok(Plan { services, hardened: Some(image_user(t)) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx<'a>(secrets: &'a [(String, String)], settings: &'a [(String, String)]) -> AgentCtx<'a> {
        AgentCtx { domain: "n8n.example.com", https: true, port: 20001, settings, secrets }
    }
    fn kv(k: &str, v: &str) -> (String, String) {
        (k.into(), v.into())
    }

    #[test]
    fn images_follow_the_latest_release() {
        for t in AgentTemplate::ALL {
            let img = image(t);
            assert!(img.ends_with(":latest"), "{img}");
            assert_eq!(version(t), "latest");
            super::super::image_ref(img).unwrap();
        }
    }

    #[test]
    fn every_template_is_hardened_and_publishes_only_its_port() {
        for t in AgentTemplate::ALL {
            let secrets: Vec<_> = secrets(t).iter().filter(|d| d.required).map(|d| kv(d.name, "x1")).collect();
            let p = plan(t, &ctx(&secrets, &[])).unwrap();
            assert!(p.hardened.is_some());
            let ports = p.host_ports();
            assert_eq!(ports, vec![20001], "{t:?}");
            for s in &p.services {
                assert!(s.read_only && s.cap_drop == ["ALL"], "{t:?}");
                assert!(s.mounts.iter().all(|m| !m.source.starts_with('/') && !m.source.contains("..")));
                for (k, v) in &s.env {
                    super::super::env_key(k).unwrap();
                    super::super::env_value(k, v).unwrap();
                }
            }
        }
    }

    #[test]
    fn openclaw_workspace_is_its_own_mount() {
        let sec = vec![kv("OPENCLAW_GATEWAY_TOKEN", "t")];
        let p = plan(AgentTemplate::Openclaw, &ctx(&sec, &[])).unwrap();
        assert!(p.services[0].mounts.iter().any(|m| m.source == "workspace" && m.target == "/home/node/.openclaw/workspace"));
    }

    #[test]
    fn hermes_terminal_backend_stays_local() {
        let sec = vec![kv("HERMES_DASHBOARD_BASIC_AUTH_SECRET", "k")];
        let p = plan(AgentTemplate::Hermes, &ctx(&sec, &[])).unwrap();
        assert!(p.services.iter().all(|s| s.env.contains(&kv("TERMINAL_ENV", "local"))));
    }

    #[test]
    fn hermes_dashboard_has_its_own_sign_in_and_the_gateway_never_gets_the_password() {
        let sec = vec![kv("HERMES_DASHBOARD_BASIC_AUTH_SECRET", "k"), kv("HERMES_DASHBOARD_BASIC_AUTH_PASSWORD", "a long enough pw")];
        check_secrets(AgentTemplate::Hermes, &sec).unwrap();
        let p = plan(AgentTemplate::Hermes, &ctx(&sec, &[])).unwrap();
        let h = &p.services[0];
        assert!(h.env.contains(&kv("HERMES_DASHBOARD_BASIC_AUTH_PASSWORD", "a long enough pw")));
        assert!(h.env.contains(&kv("HERMES_DASHBOARD_BASIC_AUTH_USERNAME", "admin")));
        // the launcher takes the password away from the gateway process
        assert!(HERMES_LAUNCHER.starts_with("env -u HERMES_DASHBOARD_BASIC_AUTH_PASSWORD hermes gateway run"));
        // never listed as a secret the owner fills in
        assert!(!secrets(AgentTemplate::Hermes).iter().any(|d| d.name == "HERMES_DASHBOARD_BASIC_AUTH_PASSWORD"));
        assert!(h.user.as_deref() == Some("10000:10000") && h.init);
    }

    #[test]
    fn hermes_gateway_and_dashboard_share_one_container() {
        // two containers broke the dashboard chat: it finds the gateway through
        // its loopback port and lock files, which need one network and process namespace
        let sec = vec![kv("HERMES_DASHBOARD_BASIC_AUTH_SECRET", "k")];
        let p = plan(AgentTemplate::Hermes, &ctx(&sec, &[])).unwrap();
        assert_eq!(p.service_names(), vec!["hermes"]);
        let s = &p.services[0];
        assert_eq!(s.ports.len(), 1);
        assert_eq!(s.ports[0].container, 9119);
        let cmd = s.command.as_ref().unwrap();
        assert_eq!(&cmd[..2], ["bash", "-c"]);
        for part in ["hermes gateway run", "hermes dashboard --host 0.0.0.0 --port 9119 --no-open", "wait -n", "exit 1", "exit 0"] {
            assert!(cmd[2].contains(part), "{part}");
        }
        // no old service name may be reused by the new plan
        assert!(HERMES_LEGACY_SERVICES.iter().all(|n| p.service_names().iter().all(|s| s != n)));
    }

    #[test]
    fn unknown_settings_and_secrets_are_rejected() {
        assert!(check_settings(AgentTemplate::N8n, &[kv("image", "evil")]).is_err());
        assert!(check_settings(AgentTemplate::N8n, &[kv("timezone", "../../etc")]).is_err());
        assert!(check_settings(AgentTemplate::N8n, &[kv("timezone", "Asia/Dhaka")]).is_ok());
        assert!(check_secrets(AgentTemplate::Hermes, &[kv("LD_PRELOAD", "/x.so")]).is_err());
        assert!(check_secrets(AgentTemplate::Hermes, &[kv("OPENAI_API_KEY", "a\nB=c")]).is_err());
        // Required generated secret missing.
        assert!(check_secrets(AgentTemplate::N8n, &[]).is_err());
    }

    #[test]
    fn empty_secrets_are_not_passed() {
        let sec = vec![kv("HERMES_DASHBOARD_BASIC_AUTH_SECRET", "k"), kv("OPENAI_API_KEY", ""), kv("TELEGRAM_BOT_TOKEN", "123:abc")];
        let p = plan(AgentTemplate::Hermes, &ctx(&sec, &[])).unwrap();
        assert!(!p.services[0].env.iter().any(|(k, _)| k == "OPENAI_API_KEY"));
        assert!(p.services[0].env.contains(&kv("TELEGRAM_BOT_TOKEN", "123:abc")));
    }

    #[test]
    fn n8n_webhooks_are_public() {
        assert!(public_paths(AgentTemplate::N8n).contains(&"/webhook/"));
        assert!(public_paths(AgentTemplate::Openclaw).is_empty());
    }
}
