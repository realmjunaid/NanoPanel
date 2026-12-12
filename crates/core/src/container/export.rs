//! Templates shown as an editable compose file (like other panels do):
//! ready-made compose apps, and the AI agent templates written out as
//! compose. Whatever the owner deploys from here goes through the same
//! fail-closed compose validator as an uploaded file.

use serde_yaml::{Mapping, Value};

use super::agents::{self, AgentCtx};
use super::{AgentTemplate, HealthTest, Plan, Restart};

/// A ready-made compose app. `PORT` in the compose text is the 127.0.0.1
/// port the panel picks; `RANDOM` in the env text becomes a random value.
#[derive(Debug, Clone, Copy)]
pub struct ComposeTemplate {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub compose: &'static str,
    pub env: &'static str,
}

pub const COMPOSE_TEMPLATES: &[ComposeTemplate] = &[
    ComposeTemplate {
        id: "uptime-kuma",
        label: "Uptime Kuma",
        description: "Watches your sites and services and alerts when they go down.",
        compose: "services:\n  kuma:\n    image: docker.io/louislam/uptime-kuma:1.23.16\n    restart: unless-stopped\n    ports:\n      - \"127.0.0.1:PORT:3001\"\n    volumes:\n      - ./kuma:/app/data\n",
        env: "",
    },
    ComposeTemplate {
        id: "wordpress",
        label: "WordPress (container)",
        description: "WordPress with its own MariaDB, both in containers.",
        compose: "services:\n  db:\n    image: docker.io/library/mariadb:11.4\n    restart: always\n    environment:\n      MARIADB_DATABASE: wp\n      MARIADB_USER: wp\n      MARIADB_PASSWORD: ${DB_PASSWORD}\n      MARIADB_RANDOM_ROOT_PASSWORD: \"1\"\n    volumes:\n      - ./db:/var/lib/mysql\n  wordpress:\n    image: docker.io/library/wordpress:6.7-apache\n    restart: always\n    depends_on: [db]\n    environment:\n      WORDPRESS_DB_HOST: db\n      WORDPRESS_DB_USER: wp\n      WORDPRESS_DB_PASSWORD: ${DB_PASSWORD}\n      WORDPRESS_DB_NAME: wp\n    ports:\n      - \"127.0.0.1:PORT:80\"\n    volumes:\n      - ./wp:/var/www/html\n",
        env: "DB_PASSWORD=RANDOM\n",
    },
    ComposeTemplate {
        id: "gitea",
        label: "Gitea",
        description: "Your own Git server with a web interface (SQLite, no SSH).",
        compose: "services:\n  gitea:\n    image: docker.io/gitea/gitea:1.22.6-rootless\n    restart: always\n    # runs as its own user; the panel hands its folders to that user\n    user: \"1000:1000\"\n    environment:\n      - GITEA__database__DB_TYPE=sqlite3\n      - GITEA__server__DISABLE_SSH=true\n    ports:\n      - \"127.0.0.1:PORT:3000\"\n    volumes:\n      - ./gitea-data:/var/lib/gitea\n      - ./gitea-config:/etc/gitea\n",
        env: "",
    },
];

pub fn compose_template(id: &str) -> Option<&'static ComposeTemplate> {
    COMPOSE_TEMPLATES.iter().find(|t| t.id == id)
}

/// An AI agent template written out as compose, with its hardening kept
/// in the file (read-only root, all capabilities dropped, its own user).
/// Secrets are `${NAME}` placeholders; the returned env text lists them
/// (`RANDOM` for the ones the panel generates).
pub fn agent_compose(t: AgentTemplate, domain: &str, port: u16) -> (String, String) {
    let defs = agents::secrets(t);
    let mut names: Vec<&str> = defs.iter().map(|d| d.name).collect();
    names.extend(agents::login_password_env(t));
    let dummy: Vec<(String, String)> = names.iter().map(|n| (n.to_string(), "x".to_string())).collect();
    let domain = if domain.is_empty() { "localhost" } else { domain };
    let ctx = AgentCtx { domain, https: false, port, settings: &[], secrets: &dummy };
    let mut plan = agents::plan(t, &ctx).expect("agent templates are valid");
    for s in &mut plan.services {
        for (k, v) in &mut s.env {
            if names.contains(&k.as_str()) {
                *v = format!("${{{k}}}");
            }
        }
    }
    // the dashboard's own sign-in password (set by the panel in agent mode)
    if let Some(login) = agents::login_password_env(t) {
        for s in plan.services.iter_mut().filter(|s| !s.ports.is_empty()) {
            s.env.retain(|(k, _)| k != login);
            s.env.push((login.to_string(), format!("${{{login}}}")));
        }
    }
    let mut env = String::new();
    for d in defs {
        env += &format!("# {}{}\n{}={}\n", d.label, if d.required && !d.generated { " (required)" } else { "" }, d.name, if d.generated { "RANDOM" } else { "" });
    }
    if let Some(login) = agents::login_password_env(t) {
        env += &format!("# Dashboard sign-in password (user admin)\n{login}=RANDOM\n");
    }
    (to_compose(&plan), env)
}

fn s(v: &str) -> Value {
    Value::String(v.to_string())
}

fn list<I: IntoIterator<Item = String>>(i: I) -> Value {
    Value::Sequence(i.into_iter().map(Value::String).collect())
}

/// Write a plan as a compose file the validator accepts again.
pub fn to_compose(plan: &Plan) -> String {
    let mut services = Mapping::new();
    for sv in &plan.services {
        let mut m = Mapping::new();
        m.insert(s("image"), s(&sv.image));
        m.insert(s("restart"), s(match sv.restart { Restart::No => "no", Restart::Always => "always", Restart::OnFailure => "on-failure" }));
        if let Some(c) = &sv.command {
            m.insert(s("command"), list(c.iter().cloned()));
        }
        if let Some(c) = &sv.entrypoint {
            m.insert(s("entrypoint"), list(c.iter().cloned()));
        }
        let user = sv.user.clone().or(plan.hardened.map(|h| format!("{}:{}", h.uid, h.gid)));
        if let Some(u) = user {
            m.insert(s("user"), s(&u));
        }
        if sv.init {
            m.insert(s("init"), Value::Bool(true));
        }
        if sv.read_only || plan.hardened.is_some() {
            m.insert(s("read_only"), Value::Bool(true));
        }
        let mut caps = sv.cap_drop.clone();
        if plan.hardened.is_some() && !caps.iter().any(|c| c == "ALL") {
            caps = vec!["ALL".into()];
        }
        if !caps.is_empty() {
            m.insert(s("cap_drop"), list(caps));
        }
        let mut tmpfs = sv.tmpfs.clone();
        if plan.hardened.is_some() {
            for t in ["/tmp", "/run"] {
                if !tmpfs.iter().any(|x| x == t) {
                    tmpfs.push(t.into());
                }
            }
        }
        if !tmpfs.is_empty() {
            m.insert(s("tmpfs"), list(tmpfs));
        }
        if !sv.depends_on.is_empty() {
            m.insert(s("depends_on"), list(sv.depends_on.iter().cloned()));
        }
        if !sv.env.is_empty() {
            let mut e = Mapping::new();
            for (k, v) in &sv.env {
                e.insert(s(k), s(v));
            }
            m.insert(s("environment"), Value::Mapping(e));
        }
        if !sv.ports.is_empty() {
            m.insert(s("ports"), list(sv.ports.iter().map(|p| format!("127.0.0.1:{}:{}{}", p.host, p.container, if p.udp { "/udp" } else { "" }))));
        }
        if !sv.mounts.is_empty() {
            m.insert(
                s("volumes"),
                list(sv.mounts.iter().map(|v| format!("./{}:{}{}", if v.source.is_empty() { "." } else { &v.source }, v.target, if v.read_only { ":ro" } else { "" }))),
            );
        }
        if let Some(h) = &sv.health {
            let mut hm = Mapping::new();
            let test = match &h.test {
                HealthTest::Exec(v) => list(std::iter::once("CMD".to_string()).chain(v.iter().cloned())),
                HealthTest::Shell(c) => list(["CMD-SHELL".to_string(), c.clone()]),
            };
            hm.insert(s("test"), test);
            hm.insert(s("interval"), s(&format!("{}s", h.interval_secs)));
            hm.insert(s("timeout"), s(&format!("{}s", h.timeout_secs)));
            hm.insert(s("retries"), Value::Number(h.retries.into()));
            hm.insert(s("start_period"), s(&format!("{}s", h.start_period_secs)));
            m.insert(s("healthcheck"), Value::Mapping(hm));
        }
        if let Some(g) = sv.stop_grace_secs {
            m.insert(s("stop_grace_period"), s(&format!("{g}s")));
        }
        if let Some(mb) = sv.shm_size_mb {
            m.insert(s("shm_size"), s(&format!("{mb}m")));
        }
        services.insert(s(&sv.name), Value::Mapping(m));
    }
    let mut root = Mapping::new();
    root.insert(s("services"), Value::Mapping(services));
    serde_yaml::to_string(&Value::Mapping(root)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container::compose;

    fn env_for(env: &str) -> String {
        env.replace("=RANDOM", "=0123456789abcdef0123456789abcdef")
    }

    #[test]
    fn every_compose_template_passes_the_validator() {
        for t in COMPOSE_TEMPLATES {
            let yml = t.compose.replace("PORT", "18100");
            let plan = compose::parse(&yml, &env_for(t.env)).unwrap_or_else(|e| panic!("{}: {e:?}", t.id));
            assert!(plan.services.iter().any(|s| s.ports.iter().any(|p| p.host == 18100)), "{}", t.id);
        }
        assert!(compose_template("gitea").is_some() && compose_template("nope").is_none());
    }

    #[test]
    fn agents_written_as_compose_keep_their_hardening_and_pass_the_validator() {
        for t in [AgentTemplate::N8n, AgentTemplate::Hermes, AgentTemplate::Openclaw] {
            let (yml, env) = agent_compose(t, "bot.example.com", 18200);
            let plan = compose::parse(&yml, &env_for(&env)).unwrap_or_else(|e| panic!("{t:?}: {e:?}\n{yml}"));
            for s in &plan.services {
                assert!(s.read_only, "{t:?} {}", s.name);
                assert_eq!(s.cap_drop, vec!["ALL".to_string()], "{t:?}");
                assert!(s.user.is_some(), "{t:?}");
                assert!(s.tmpfs.iter().any(|x| x == "/tmp"), "{t:?}");
                assert_eq!(s.image, agents::image(t));
            }
            assert!(plan.services.iter().any(|s| s.ports.iter().any(|p| p.host == 18200)));
            // secrets only as placeholders in the file, values in .env
            assert!(!yml.contains("0123456789abcdef"), "{yml}");
            for d in agents::secrets(t) {
                assert!(env.contains(&format!("{}=", d.name)), "{t:?} {}", d.name);
            }
        }
        let (yml, env) = agent_compose(AgentTemplate::Hermes, "", 18201);
        assert!(yml.contains("HERMES_DASHBOARD_BASIC_AUTH_PASSWORD: ${HERMES_DASHBOARD_BASIC_AUTH_PASSWORD}"), "{yml}");
        assert!(env.contains("HERMES_DASHBOARD_BASIC_AUTH_PASSWORD=RANDOM"));
        // the gateway (no port) never gets the dashboard password
        let plan = compose::parse(&yml, &env_for(&env)).unwrap();
        let gw = plan.services.iter().find(|s| s.name == "gateway").unwrap();
        assert!(!gw.env.iter().any(|(k, _)| k == "HERMES_DASHBOARD_BASIC_AUTH_PASSWORD"));
    }
}
