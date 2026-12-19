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
    // nanobot: the official PyPI package (web UI included) under the official
    // uv image; no database (files in ./nanobot). Tested read-only, no caps.
    ComposeTemplate {
        id: "nanobot",
        label: "nanobot",
        description: "A small personal AI agent with its own web chat (HKUDS). No database.",
        compose: "# nanobot (github.com/HKUDS/nanobot): its official package (nanobot-ai,\n# with the web UI) run by the official uv image; Pull or Restart takes the\n# newest release. Settings come from NANOBOT_* variables in .env. Runs as\n# its own user (1000), read-only, every capability dropped.\nservices:\n  nanobot:\n    image: ghcr.io/astral-sh/uv:python3.12-bookworm-slim\n    restart: always\n    user: \"1000:1000\"\n    read_only: true\n    cap_drop: [ALL]\n    tmpfs: [/tmp]\n    command: [\"uv\", \"tool\", \"run\", \"--from\", \"nanobot-ai@latest\", \"nanobot\", \"gateway\"]\n    environment:\n      HOME: /home/nanobot\n      UV_CACHE_DIR: /home/nanobot/.cache/uv\n      UV_TOOL_DIR: /home/nanobot/.cache/tools\n      UV_TOOL_BIN_DIR: /home/nanobot/.cache/bin\n      XDG_DATA_HOME: /home/nanobot/.cache/share\n      XDG_CONFIG_HOME: /home/nanobot/.cache/config\n      UV_PYTHON_PREFERENCE: only-system\n      UV_NO_PROGRESS: \"1\"\n      PYTHONUNBUFFERED: \"1\"\n      # health check only inside the container; the web UI is the port below\n      NANOBOT_GATEWAY__HOST: 127.0.0.1\n      NANOBOT_CHANNELS__WEBSOCKET__ENABLED: \"true\"\n      NANOBOT_CHANNELS__WEBSOCKET__HOST: 0.0.0.0\n      NANOBOT_CHANNELS__WEBSOCKET__PORT: \"8765\"\n      NANOBOT_CHANNELS__WEBSOCKET__WEBSOCKET_REQUIRES_TOKEN: \"true\"\n      NANOBOT_CHANNELS__WEBSOCKET__TOKEN_ISSUE_SECRET: ${NANOBOT_WEB_PASSWORD}\n      NANOBOT_PROVIDERS__OPENROUTER__API_KEY: ${OPENROUTER_API_KEY}\n      NANOBOT_PROVIDERS__ANTHROPIC__API_KEY: ${ANTHROPIC_API_KEY}\n      NANOBOT_PROVIDERS__OPENAI__API_KEY: ${OPENAI_API_KEY}\n      TZ: ${TZ}\n    ports:\n      - \"127.0.0.1:{{PORT}}:8765\"\n    volumes:\n      - ./nanobot:/home/nanobot/.nanobot\n      - ./cache:/home/nanobot/.cache\n    healthcheck:\n      test: [\"CMD\", \"python3\", \"-c\", \"import urllib.request,sys; urllib.request.urlopen('http://127.0.0.1:18790/health', timeout=5); sys.exit(0)\"]\n      interval: 30s\n      timeout: 10s\n      retries: 5\n      start_period: 180s\n",
        env: "# Web UI password (made by the panel; change it here if you like)\nNANOBOT_WEB_PASSWORD=RANDOM\n# at least one model key; pick the model in the web UI\nOPENROUTER_API_KEY=\nANTHROPIC_API_KEY=\nOPENAI_API_KEY=\nTZ=UTC\n",
    },
    // Manifest LLM gateway: official compose (mnfst/llm-gateway); it needs
    // PostgreSQL (no SQLite option). Telemetry and Autofix are off.
    ComposeTemplate {
        id: "manifest",
        label: "Manifest",
        description: "LLM gateway: one OpenAI-compatible endpoint that routes each request to the right model. With its own PostgreSQL.",
        compose: "# Manifest, from its official docker-compose file (github.com/mnfst/llm-gateway).\n# The gateway and its PostgreSQL run as their own user (1000), read-only,\n# with every capability dropped. Sign-in and the setup page (first admin)\n# follow the project's domain (BETTER_AUTH_URL).\nservices:\n  postgres:\n    image: docker.io/library/postgres:16-alpine\n    restart: always\n    user: \"1000:1000\"\n    read_only: true\n    cap_drop: [ALL]\n    tmpfs: [/tmp, /var/run/postgresql]\n    environment:\n      POSTGRES_USER: manifest\n      POSTGRES_PASSWORD: ${POSTGRES_PASSWORD}\n      POSTGRES_DB: manifest\n    volumes:\n      - ./pgdata:/var/lib/postgresql/data\n    healthcheck:\n      test: [\"CMD\", \"pg_isready\", \"-U\", \"manifest\", \"-h\", \"127.0.0.1\"]\n      interval: 5s\n      timeout: 3s\n      retries: 10\n  manifest:\n    image: docker.io/manifestdotbuild/manifest:latest\n    restart: always\n    user: \"1000:1000\"\n    read_only: true\n    cap_drop: [ALL]\n    tmpfs: [/tmp]\n    environment:\n      PORT: \"2099\"\n      DATABASE_URL: postgresql://manifest:${POSTGRES_PASSWORD}@postgres:5432/manifest\n      BETTER_AUTH_SECRET: ${BETTER_AUTH_SECRET}\n      MANIFEST_ENCRYPTION_KEY: ${MANIFEST_ENCRYPTION_KEY}\n      BETTER_AUTH_URL: ${NP_URL}\n      NODE_ENV: production\n      MANIFEST_MODE: selfhosted\n      SEED_DATA: \"false\"\n      RUN_MIGRATIONS_ON_BOOT: \"true\"\n      REQUEST_RECORDING_STORAGE: filesystem\n      REQUEST_RECORDING_FILESYSTEM_PATH: /data/request-recordings\n      REQUEST_RECORDING_RETENTION_DAYS: ${REQUEST_RECORDING_RETENTION_DAYS}\n      MANIFEST_TELEMETRY_DISABLED: \"1\"\n      AUTOFIX_GLOBAL_ENABLED: \"false\"\n    ports:\n      - \"127.0.0.1:{{PORT}}:2099\"\n    volumes:\n      - ./recordings:/data/request-recordings\n    depends_on:\n      postgres:\n        condition: service_healthy\n    healthcheck:\n      test: [\"CMD\", \"node\", \"-e\", \"fetch('http://127.0.0.1:2099/api/v1/health').then(r=>process.exit(r.ok?0:1)).catch(()=>process.exit(1))\"]\n      interval: 30s\n      timeout: 5s\n      retries: 3\n      start_period: 90s\n",
        env: "# made by the panel: database password, sign-in key and the key that\n# encrypts the provider keys you add (keep these as they are)\nPOSTGRES_PASSWORD=RANDOM\nBETTER_AUTH_SECRET=RANDOM\nMANIFEST_ENCRYPTION_KEY=RANDOM\n# days to keep request logs (empty: the app's default)\nREQUEST_RECORDING_RETENTION_DAYS=\n",
    },
    // TierGates: a Manifest fork (github.com/faisalahammad/tiergates), same
    // settings and the same PostgreSQL need
    ComposeTemplate {
        id: "tiergates",
        label: "TierGates",
        description: "LLM gateway: sends each request to the cheapest model that can handle it, with key failover. With its own PostgreSQL.",
        compose: "# TierGates, from its official docker-compose file (github.com/faisalahammad/tiergates).\n# The gateway and its PostgreSQL run as their own user (1000), read-only,\n# with every capability dropped. Sign-in and the setup page (first admin)\n# follow the project's domain (BETTER_AUTH_URL).\nservices:\n  postgres:\n    image: docker.io/library/postgres:16-alpine\n    restart: always\n    user: \"1000:1000\"\n    read_only: true\n    cap_drop: [ALL]\n    tmpfs: [/tmp, /var/run/postgresql]\n    environment:\n      POSTGRES_USER: manifest\n      POSTGRES_PASSWORD: ${POSTGRES_PASSWORD}\n      POSTGRES_DB: manifest\n    volumes:\n      - ./pgdata:/var/lib/postgresql/data\n    healthcheck:\n      test: [\"CMD\", \"pg_isready\", \"-U\", \"manifest\", \"-h\", \"127.0.0.1\"]\n      interval: 5s\n      timeout: 3s\n      retries: 10\n  manifest:\n    image: ghcr.io/faisalahammad/tiergates:latest\n    restart: always\n    user: \"1000:1000\"\n    read_only: true\n    cap_drop: [ALL]\n    tmpfs: [/tmp]\n    environment:\n      PORT: \"2099\"\n      DATABASE_URL: postgresql://manifest:${POSTGRES_PASSWORD}@postgres:5432/manifest\n      BETTER_AUTH_SECRET: ${BETTER_AUTH_SECRET}\n      MANIFEST_ENCRYPTION_KEY: ${MANIFEST_ENCRYPTION_KEY}\n      BETTER_AUTH_URL: ${NP_URL}\n      NODE_ENV: production\n      MANIFEST_MODE: selfhosted\n      SEED_DATA: \"false\"\n      RUN_MIGRATIONS_ON_BOOT: \"true\"\n      REQUEST_RECORDING_STORAGE: filesystem\n      REQUEST_RECORDING_FILESYSTEM_PATH: /data/request-recordings\n      REQUEST_RECORDING_RETENTION_DAYS: ${REQUEST_RECORDING_RETENTION_DAYS}\n      MANIFEST_TELEMETRY_DISABLED: \"1\"\n      AUTOFIX_GLOBAL_ENABLED: \"false\"\n    ports:\n      - \"127.0.0.1:{{PORT}}:2099\"\n    volumes:\n      - ./recordings:/data/request-recordings\n    depends_on:\n      postgres:\n        condition: service_healthy\n    healthcheck:\n      test: [\"CMD\", \"node\", \"-e\", \"fetch('http://127.0.0.1:2099/api/v1/health').then(r=>process.exit(r.ok?0:1)).catch(()=>process.exit(1))\"]\n      interval: 30s\n      timeout: 5s\n      retries: 3\n      start_period: 90s\n",
        env: "# made by the panel: database password, sign-in key and the key that\n# encrypts the provider keys you add (keep these as they are)\nPOSTGRES_PASSWORD=RANDOM\nBETTER_AUTH_SECRET=RANDOM\nMANIFEST_ENCRYPTION_KEY=RANDOM\n# days to keep request logs (empty: the app's default)\nREQUEST_RECORDING_RETENTION_DAYS=\n",
    },
    // Nod (github.com/n8n-io/nod): n8n's open-source personal AI agent. Its
    // official stack also runs browser and workspace containers through a
    // Docker socket; the panel's sandbox forbids that, so this template runs
    // the Nod server and PostgreSQL only. Nod has no SQLite mode: it needs
    // PostgreSQL, here its own container (no separate database to create).
    // The server is fetched at the pinned release tag and built on first
    // start (uid 1000, read-only).
    ComposeTemplate {
        id: "nod",
        label: "Nod",
        description: "n8n's open-source personal AI agent. Needs PostgreSQL; its own database container is included. Server built from source on first start (2 GB RAM suggested); browser/workspace computers need Docker and are not included.",
        compose: concat!(
            "# Nod (github.com/n8n-io/nod), n8n's open-source personal AI agent.\n",
            "# Nod uses PostgreSQL (no SQLite); its own PostgreSQL container is\n",
            "# included. Its official stack also runs browser and workspace\n",
            "# containers through a Docker socket; NanoPanel does not allow that,\n",
            "# so this template runs the Nod server and PostgreSQL only. The server\n",
            "# is downloaded at the pinned release tag and built on first start\n",
            "# (several minutes; Large limits, 2 GB RAM, suggested). Later starts\n",
            "# reuse the built copy in ./app. Set the domain before opening it.\n",
            "services:\n",
            "  postgres:\n",
            "    image: docker.io/library/postgres:17-alpine\n",
            "    restart: always\n",
            "    user: \"1000:1000\"\n",
            "    read_only: true\n",
            "    cap_drop: [ALL]\n",
            "    tmpfs: [/tmp, /var/run/postgresql]\n",
            "    environment:\n",
            "      POSTGRES_USER: nod\n",
            "      POSTGRES_PASSWORD: ${NOD_POSTGRES_PASSWORD}\n",
            "      POSTGRES_DB: nod\n",
            "    volumes:\n",
            "      - ./pgdata:/var/lib/postgresql/data\n",
            "    healthcheck:\n",
            "      test: [\"CMD\", \"pg_isready\", \"-U\", \"nod\", \"-d\", \"nod\", \"-h\", \"127.0.0.1\"]\n",
            "      interval: 5s\n",
            "      timeout: 3s\n",
            "      retries: 10\n",
            "  nod:\n",
            "    image: docker.io/library/node:24.21.0-bookworm\n",
            "    restart: always\n",
            "    init: true\n",
            "    user: \"1000:1000\"\n",
            "    read_only: true\n",
            "    cap_drop: [ALL]\n",
            "    tmpfs: [/tmp]\n",
            "    working_dir: /srv\n",
            "    environment:\n",
            "      HOME: /home/node\n",
            "      TMPDIR: /var/tmp\n",
            "      PATH: /home/node/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin\n",
            "      NPM_CONFIG_CACHE: /home/node/.npm\n",
            "      NODE_ENV: production\n",
            "      NOD_ENVIRONMENT: production\n",
            "      NOD_HOST: 0.0.0.0\n",
            "      PORT: \"4310\"\n",
            "      NOD_DATA_ROOT: /var/lib/nod\n",
            "      NOD_PUBLIC_URL: https://${NP_DOMAIN}\n",
            "      NOD_AUTH_TOKEN: ${NOD_AUTH_TOKEN}\n",
            "      NOD_VAULT_KEY: ${NOD_VAULT_KEY}\n",
            "      DATABASE_URL: postgresql://nod:${NOD_POSTGRES_PASSWORD}@postgres:5432/nod\n",
            "      NOD_ANALYTICS_ENABLED: \"false\"\n",
            "      OPENAI_API_KEY: ${OPENAI_API_KEY}\n",
            "      ANTHROPIC_API_KEY: ${ANTHROPIC_API_KEY}\n",
            "      OPENROUTER_API_KEY: ${OPENROUTER_API_KEY}\n",
            "    ports:\n",
            "      - \"127.0.0.1:{{PORT}}:4310\"\n",
            "    volumes:\n",
            "      - ./app:/srv\n",
            "      - ./data:/var/lib/nod\n",
            "      - ./home:/home/node\n",
            "      - ./tmp:/var/tmp\n",
            "    depends_on:\n",
            "      postgres:\n",
            "        condition: service_healthy\n",
            "    healthcheck:\n",
            "      test: [\"CMD\", \"node\", \"/srv/deployment/self-host/healthcheck.mjs\"]\n",
            "      interval: 15s\n",
            "      timeout: 6s\n",
            "      retries: 20\n",
            "      start_period: 1200s\n",
            "    command: [\"sh\", \"-c\", \"set -eu; if [ ! -f /srv/package.json ]; then curl -fsSL -o /var/tmp/nod.tar.gz https://codeload.github.com/n8n-io/nod/tar.gz/refs/tags/nod-v0.11.1; tar -xzf /var/tmp/nod.tar.gz -C /srv --strip-components=1; rm -f /var/tmp/nod.tar.gz; fi; if [ ! -x /home/node/.local/bin/pnpm ]; then npm install --global --prefix /home/node/.local pnpm@10.34.5; fi; cd /srv; if [ ! -f node_modules/.modules.yaml ]; then NODE_ENV=development pnpm install --frozen-lockfile; fi; if [ ! -f dist/web/index.html ]; then pnpm exec vite build; fi; exec node --import tsx src/server/index.ts\"]\n",
        ),
        env: concat!(
            "# made by the panel: database password and Nod's sign-in token (use the\n",
            "# token on Nod's login screen; keep both as they are)\n",
            "NOD_POSTGRES_PASSWORD=RANDOM\n",
            "NOD_AUTH_TOKEN=RANDOM\n",
            "# leave empty: Nod makes and keeps its Vault key in ./data/vault\n",
            "NOD_VAULT_KEY=\n",
            "# optional model keys, or add models in Nod after signing in\n",
            "OPENAI_API_KEY=\n",
            "ANTHROPIC_API_KEY=\n",
            "OPENROUTER_API_KEY=\n",
        ),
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
        // a literal $ (shell variables in a launcher) is written $$ so compose does not substitute it
        if let Some(c) = &sv.command {
            m.insert(s("command"), list(c.iter().map(|w| w.replace('$', "$$"))));
        }
        if let Some(c) = &sv.entrypoint {
            m.insert(s("entrypoint"), list(c.iter().map(|w| w.replace('$', "$$"))));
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
    fn llm_gateways_and_nanobot_run_as_their_own_user_read_only() {
        for id in ["nanobot", "manifest", "tiergates"] {
            let t = compose_template(id).unwrap();
            let yml = t.compose.replace("{{PORT}}", "18120");
            let plan = compose::parse_for(&yml, &env_for(t.env), &compose::panel_vars("ai.example.com", true)).unwrap_or_else(|e| panic!("{id}: {e:?}"));
            for sv in &plan.services {
                assert_eq!(sv.user.as_deref(), Some("1000:1000"), "{id} {}", sv.name);
                assert!(sv.read_only && sv.cap_drop == ["ALL"], "{id} {}", sv.name);
                assert!(sv.health.is_some(), "{id} {}", sv.name);
            }
            // only the web port is published; secrets stay in .env
            assert_eq!(plan.host_ports(), vec![18120], "{id}");
            assert!(!t.compose.contains("RANDOM") && t.env.contains("=RANDOM"), "{id}");
        }
        // the gateways keep their own PostgreSQL, sign-in follows the domain
        for id in ["manifest", "tiergates"] {
            let t = compose_template(id).unwrap();
            let plan = compose::parse_for(&t.compose.replace("{{PORT}}", "18121"), &env_for(t.env), &compose::panel_vars("llm.example.com", true)).unwrap();
            let app = plan.services.iter().find(|s| s.name == "manifest").unwrap();
            assert!(app.env.contains(&("BETTER_AUTH_URL".into(), "https://llm.example.com".into())), "{:?}", app.env);
            assert!(app.env.contains(&("MANIFEST_TELEMETRY_DISABLED".into(), "1".into())));
            assert_eq!(app.depends_on, vec!["postgres".to_string()]);
            assert!(plan.services.iter().any(|s| s.name == "postgres" && s.image.contains("postgres:16")));
        }
        let n = compose_template("nanobot").unwrap();
        assert!(n.compose.contains("nanobot-ai@latest") && n.env.contains("NANOBOT_WEB_PASSWORD=RANDOM"));
    }

    #[test]
    fn nod_runs_its_own_postgres_and_builds_from_the_pinned_tag() {
        let t = compose_template("nod").unwrap();
        assert!(t.description.contains("PostgreSQL"), "{}", t.description);
        let yml = t.compose.replace("{{PORT}}", "18130");
        let plan = compose::parse_for(&yml, &env_for(t.env), &compose::panel_vars("nod.example.com", true)).unwrap();
        let names: Vec<&str> = plan.services.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["postgres", "nod"]);
        let svc = |n: &str| plan.services.iter().find(|s| s.name == n).unwrap();
        let pg = svc("postgres");
        let app = svc("nod");
        assert_eq!(pg.image, "docker.io/library/postgres:17-alpine");
        assert!(pg.depends_on.is_empty());
        assert_eq!(app.depends_on, vec!["postgres".to_string()]);
        for (id, s) in [("postgres", pg), ("nod", app)] {
            assert_eq!(s.user.as_deref(), Some("1000:1000"), "{id}");
            assert!(s.read_only && s.cap_drop == ["ALL"] && s.health.is_some(), "{id}");
        }
        // one published port; PostgreSQL talks to Nod only on the private network
        assert_eq!(plan.host_ports(), vec![18130]);
        assert!(pg.ports.is_empty());
        // Nod's own PostgreSQL container, no separate database to create
        for (k, v) in [
            ("NOD_PUBLIC_URL", "https://nod.example.com"),
            ("DATABASE_URL", "postgresql://nod:0123456789abcdef0123456789abcdef@postgres:5432/nod"),
            ("NOD_AUTH_TOKEN", "0123456789abcdef0123456789abcdef"),
            ("NOD_VAULT_KEY", ""),
        ] {
            assert!(app.env.contains(&(k.into(), v.into())), "{k}: {:?}", app.env);
        }
        assert!(pg.env.contains(&("POSTGRES_PASSWORD".into(), "0123456789abcdef0123456789abcdef".into())));
        // pinned release; no Docker socket, root user or added capabilities
        assert!(t.compose.contains("refs/tags/nod-v0.11.1"), "pinned release tag");
        for bad in ["docker.sock", "privileged", "cap_add", "network_mode"] {
            assert!(!t.compose.contains(bad), "{bad}");
        }
        // secrets are generated by the panel; the Vault key is left to Nod
        assert!(t.env.contains("NOD_POSTGRES_PASSWORD=RANDOM") && t.env.contains("NOD_AUTH_TOKEN=RANDOM"));
        assert!(t.env.contains("NOD_VAULT_KEY=\n"), "empty: Nod makes its own key in ./data/vault");
        assert!(!t.compose.contains("RANDOM"));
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
        // one container; its launcher (with $GP, $! and quotes) survives the compose round trip unchanged
        let plan = compose::parse_for(&yml, &env_for(&env), &compose::panel_vars("", false)).unwrap();
        assert_eq!(plan.service_names(), vec!["hermes"]);
        let secrets = [("HERMES_DASHBOARD_BASIC_AUTH_SECRET".to_string(), "k".to_string())];
        let direct = agents::plan(AgentTemplate::Hermes, &agents::AgentCtx { domain: "x", https: false, port: 18201, settings: &[], secrets: &secrets }).unwrap();
        assert_eq!(plan.services[0].command, direct.services[0].command);
    }
}
