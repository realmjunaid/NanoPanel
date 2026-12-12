//! Templates shown as an editable compose file (like other panels do):
//! ready-made compose apps, and the AI agent templates written out as
//! compose. Whatever the owner deploys from here goes through the same
//! fail-closed compose validator as an uploaded file.

use serde_yaml::{Mapping, Value};

use super::agents::{self, AgentCtx};
use super::{AgentTemplate, HealthTest, Plan, Restart};

/// A ready-made compose app, written from the app's official Docker docs.
/// `{{PORT}}` in the compose text is the 127.0.0.1 port the panel picks;
/// `RANDOM` in the env text becomes a random value. Images follow the
/// newest release (`latest`, or the tag the app's docs name for it); the
/// Update button backs up, pulls, checks and rolls back if needed.
#[derive(Debug, Clone, Copy)]
pub struct ComposeTemplate {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub compose: &'static str,
    pub env: &'static str,
}

pub const COMPOSE_TEMPLATES: &[ComposeTemplate] = &[
    // github.com/louislam/uptime-kuma compose.yaml: tag 2 is the newest 2.x
    // release (their `latest` tag still points at the old 1.x line)
    ComposeTemplate {
        id: "uptime-kuma",
        label: "Uptime Kuma",
        description: "Watches your sites and services and alerts when they go down.",
        compose: "services:\n  uptime-kuma:\n    image: docker.io/louislam/uptime-kuma:2\n    restart: unless-stopped\n    ports:\n      - \"127.0.0.1:{{PORT}}:3001\"\n    volumes:\n      - ./data:/app/data\n",
        env: "",
    },
    // hub.docker.com/_/wordpress compose example, with MariaDB (LTS line,
    // upgraded in place by MARIADB_AUTO_UPGRADE) instead of MySQL
    ComposeTemplate {
        id: "wordpress",
        label: "WordPress (container)",
        description: "WordPress with its own MariaDB, both in containers.",
        compose: "services:\n  db:\n    image: docker.io/library/mariadb:lts\n    restart: always\n    environment:\n      MARIADB_DATABASE: wordpress\n      MARIADB_USER: wordpress\n      MARIADB_PASSWORD: ${DB_PASSWORD}\n      MARIADB_RANDOM_ROOT_PASSWORD: \"1\"\n      MARIADB_AUTO_UPGRADE: \"1\"\n    volumes:\n      - ./db:/var/lib/mysql\n    healthcheck:\n      test: [\"CMD\", \"healthcheck.sh\", \"--connect\", \"--innodb_initialized\"]\n      interval: 10s\n      timeout: 5s\n      retries: 5\n      start_period: 30s\n  wordpress:\n    image: docker.io/library/wordpress:latest\n    restart: always\n    depends_on: [db]\n    environment:\n      WORDPRESS_DB_HOST: db\n      WORDPRESS_DB_USER: wordpress\n      WORDPRESS_DB_PASSWORD: ${DB_PASSWORD}\n      WORDPRESS_DB_NAME: wordpress\n    ports:\n      - \"127.0.0.1:{{PORT}}:80\"\n    volumes:\n      - ./wordpress:/var/www/html\n",
        env: "# database password (made by the panel)\nDB_PASSWORD=RANDOM\n",
    },
    // docs.gitea.com/installation/install-with-docker-rootless; settings as
    // GITEA__section__KEY; ROOT_URL follows the project's domain and HTTPS
    ComposeTemplate {
        id: "gitea",
        label: "Gitea",
        description: "Your own Git server with a web interface (SQLite, no SSH).",
        compose: "services:\n  gitea:\n    image: docker.gitea.com/gitea:latest-rootless\n    restart: always\n    # runs as its own user; the panel hands its folders to that user\n    user: \"1000:1000\"\n    environment:\n      - GITEA__database__DB_TYPE=sqlite3\n      - GITEA__server__DOMAIN=${NP_DOMAIN}\n      - GITEA__server__ROOT_URL=${NP_URL}/\n      - GITEA__server__DISABLE_SSH=true\n    ports:\n      - \"127.0.0.1:{{PORT}}:3000\"\n    volumes:\n      - ./data:/var/lib/gitea\n      - ./config:/etc/gitea\n",
        env: "",
    },
    // Rakazo: official published-images compose, without the Docker-socket
    // supervisor; bot computers run at a cloud provider
    ComposeTemplate {
        id: "rakazo",
        label: "Rakazo",
        description: "AI agents with their own computers. Computers run at E2B or Daytona (API key in .env).",
        compose: "# Rakazo, from its official published-images compose file. Its \"supervisor\"\n# (Docker host control) is left out: bot computers run at a cloud provider\n# (SANDBOX_PROVIDER e2b or daytona, key in .env).\nx-app-env: &app-env\n  NODE_ENV: production\n  DATABASE_URL: postgres://rakazo_app:${POSTGRES_APP_PASSWORD}@postgres:5432/rakazo\n  DATA_DIR: /data\n  CONTENT_ENCRYPTION: \"on\"\n  API_URL: ${NP_URL}\n  WEB_ORIGIN: ${NP_URL}\n  WAKEUP_DRIVER: graphile\n  AGENT_RUNTIME: pi\n  SECRET_STORE: encrypted\n  ENCRYPTION_KEY: ${ENCRYPTION_KEY}\n  SANDBOX_PROVIDER: ${SANDBOX_PROVIDER}\n  SANDBOX_SUPERVISOR_URL: http://supervisor.invalid:7091\n  SANDBOX_SUPERVISOR_TOKEN: ${SANDBOX_SUPERVISOR_TOKEN}\n  E2B_API_KEY: ${E2B_API_KEY}\n  DAYTONA_API_KEY: ${DAYTONA_API_KEY}\n  OPENROUTER_API_KEY: ${OPENROUTER_API_KEY}\n  ANTHROPIC_API_KEY: ${ANTHROPIC_API_KEY}\nservices:\n  postgres:\n    image: docker.io/library/postgres:16\n    restart: always\n    environment:\n      POSTGRES_USER: rakazo\n      POSTGRES_PASSWORD: ${POSTGRES_PASSWORD}\n      POSTGRES_DB: rakazo\n    volumes:\n      - ./pgdata:/var/lib/postgresql/data\n    healthcheck:\n      test: [\"CMD-SHELL\", \"pg_isready -U rakazo -d rakazo\"]\n      interval: 5s\n      timeout: 5s\n      retries: 20\n  migrate:\n    image: ghcr.io/elie222/rakazo/app:latest\n    restart: on-failure\n    working_dir: /app/apps/api\n    command: [\"pnpm\", \"db:deploy\"]\n    cap_drop: [ALL]\n    environment:\n      DATABASE_URL: postgres://rakazo_app:${POSTGRES_APP_PASSWORD}@postgres:5432/rakazo\n      DATABASE_MIGRATION_URL: postgres://rakazo:${POSTGRES_PASSWORD}@postgres:5432/rakazo\n    depends_on:\n      postgres:\n        condition: service_healthy\n  api:\n    image: ghcr.io/elie222/rakazo/app:latest\n    restart: always\n    user: \"1000:1000\"\n    working_dir: /app/apps/api\n    command: [\"node\", \"--enable-source-maps\", \"dist/index.js\"]\n    cap_drop: [ALL]\n    environment:\n      <<: *app-env\n      API_HOST: \"0.0.0.0\"\n      API_PORT: \"3100\"\n      BETTER_AUTH_SECRET: ${BETTER_AUTH_SECRET}\n      BETTER_AUTH_URL: ${NP_URL}\n      SCREEN_PROXY_SECRET: ${SCREEN_PROXY_SECRET}\n    volumes:\n      - ./data:/data\n    healthcheck:\n      test: [\"CMD\", \"node\", \"-e\", \"fetch('http://127.0.0.1:3100/health').then(r=>process.exit(r.ok?0:1)).catch(()=>process.exit(1))\"]\n      interval: 10s\n      timeout: 5s\n      retries: 20\n    depends_on:\n      postgres:\n        condition: service_healthy\n      migrate:\n        condition: service_completed_successfully\n  worker:\n    image: ghcr.io/elie222/rakazo/app:latest\n    restart: always\n    user: \"1000:1000\"\n    working_dir: /app/apps/worker\n    command: [\"node\", \"--enable-source-maps\", \"--max-semi-space-size=64\", \"dist/index.js\"]\n    cap_drop: [ALL]\n    stop_grace_period: 5m\n    environment:\n      <<: *app-env\n    volumes:\n      - ./data:/data\n    depends_on:\n      api:\n        condition: service_healthy\n  web:\n    image: ghcr.io/elie222/rakazo/app:latest\n    restart: always\n    user: \"1000:1000\"\n    working_dir: /app/apps/web\n    command: [\"node_modules/.bin/vite\", \"preview\", \"--host\", \"0.0.0.0\", \"--port\", \"5173\"]\n    cap_drop: [ALL]\n    environment:\n      NODE_ENV: production\n      API_PROXY_TARGET: http://api:3100\n      RAKAZO_HOST: ${NP_DOMAIN}\n      SCREEN_PROXY_SECRET: ${SCREEN_PROXY_SECRET}\n    ports:\n      - \"127.0.0.1:{{PORT}}:5173\"\n    volumes:\n      - ./webassets:/app/apps/web/asset-archive\n    depends_on:\n      api:\n        condition: service_healthy\n",
        env: "# Bot computers run at a cloud provider: e2b or daytona, with its API key.\nSANDBOX_PROVIDER=e2b\nE2B_API_KEY=\nDAYTONA_API_KEY=\n# A model key now, or add a model in Rakazo's settings after sign-up.\nOPENROUTER_API_KEY=\nANTHROPIC_API_KEY=\n# Generated by the panel. Do not change ENCRYPTION_KEY once data exists.\nPOSTGRES_PASSWORD=RANDOM\nPOSTGRES_APP_PASSWORD=RANDOM\nBETTER_AUTH_SECRET=RANDOM\nENCRYPTION_KEY=RANDOM\nSCREEN_PROXY_SECRET=RANDOM\nSANDBOX_SUPERVISOR_TOKEN=RANDOM\n",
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
    // the domain is written as the panel's values, so links follow it
    let _ = domain;
    const D: &str = "np-domain.invalid";
    let ctx = AgentCtx { domain: D, https: false, port, settings: &[], secrets: &dummy };
    let mut plan = agents::plan(t, &ctx).expect("agent templates are valid");
    for s in &mut plan.services {
        for (k, v) in &mut s.env {
            if names.contains(&k.as_str()) {
                *v = format!("${{{k}}}");
            } else if v.contains(D) {
                *v = v.replace(&format!("http://{D}"), "${NP_URL}").replace(D, "${NP_DOMAIN}");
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
            let yml = t.compose.replace("{{PORT}}", "18100");
            let plan = compose::parse_for(&yml, &env_for(t.env), &compose::panel_vars("git.example.com", true)).unwrap_or_else(|e| panic!("{}: {e:?}", t.id));
            assert!(plan.services.iter().any(|s| s.ports.iter().any(|p| p.host == 18100)), "{}", t.id);
        }
        assert!(compose_template("gitea").is_some() && compose_template("nope").is_none());
        // the panel's values reach the app: Gitea's address follows the domain
        let g = compose_template("gitea").unwrap().compose.replace("{{PORT}}", "18101");
        let plan = compose::parse_for(&g, "", &compose::panel_vars("git.example.com", true)).unwrap();
        assert!(plan.services[0].env.contains(&("GITEA__server__ROOT_URL".into(), "https://git.example.com/".into())), "{:?}", plan.services[0].env);
        let plan = compose::parse_for(&g, "", &compose::panel_vars("", true)).unwrap();
        assert!(plan.services[0].env.contains(&("GITEA__server__ROOT_URL".into(), "http://localhost/".into())));
    }

    #[test]
    fn rakazo_follows_the_domain_and_never_gets_the_docker_socket() {
        let t = compose_template("rakazo").unwrap();
        assert!(!t.compose.contains("docker.sock") && !t.compose.contains("user: root"));
        let yml = t.compose.replace("{{PORT}}", "18102");
        let plan = compose::parse_for(&yml, &env_for(t.env), &compose::panel_vars("agents.example.com", true)).unwrap();
        let names: Vec<&str> = plan.services.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["postgres", "migrate", "api", "worker", "web"]);
        let svc = |n: &str| plan.services.iter().find(|s| s.name == n).unwrap();
        let api = svc("api");
        for (k, v) in [("BETTER_AUTH_URL", "https://agents.example.com"), ("API_URL", "https://agents.example.com"), ("DATA_DIR", "/data"), ("SANDBOX_PROVIDER", "e2b")] {
            assert!(api.env.contains(&(k.into(), v.into())), "{k}: {:?}", api.env);
        }
        assert!(svc("worker").env.iter().any(|(k, _)| k == "ENCRYPTION_KEY"), "the shared block reaches the worker");
        assert!(svc("web").env.contains(&("RAKAZO_HOST".into(), "agents.example.com".into())));
        assert_eq!(svc("web").ports.len(), 1);
        assert!(plan.services.iter().filter(|s| s.name != "web").all(|s| s.ports.is_empty()), "only the web port is published");
        for n in ["migrate", "api", "worker", "web"] {
            assert_eq!(svc(n).cap_drop, vec!["ALL".to_string()], "{n}");
        }
        assert_eq!(api.depends_on, vec!["postgres".to_string(), "migrate".to_string()]);
    }

    #[test]
    fn agents_written_as_compose_keep_their_hardening_and_pass_the_validator() {
        for t in [AgentTemplate::N8n, AgentTemplate::Hermes, AgentTemplate::Openclaw] {
            let (yml, env) = agent_compose(t, "bot.example.com", 18200);
            assert!(!yml.contains("np-domain.invalid"), "{yml}");
            let plan = compose::parse_for(&yml, &env_for(&env), &compose::panel_vars("bot.example.com", true)).unwrap_or_else(|e| panic!("{t:?}: {e:?}\n{yml}"));
            if t == AgentTemplate::N8n {
                assert!(plan.services[0].env.contains(&("WEBHOOK_URL".into(), "https://bot.example.com/".into())), "{:?}", plan.services[0].env);
            }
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
        let plan = compose::parse_for(&yml, &env_for(&env), &compose::panel_vars("", false)).unwrap();
        let gw = plan.services.iter().find(|s| s.name == "gateway").unwrap();
        assert!(!gw.env.iter().any(|(k, _)| k == "HERMES_DASHBOARD_BASIC_AUTH_PASSWORD"));
    }
}
