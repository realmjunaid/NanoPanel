//! Node / Python / bot apps: runtime, commands, ports and systemd units.
//! Commands are split into words here (no shell), validated, and written
//! into unit files with systemd escaping.

use serde::{Deserialize, Serialize};

use crate::site::SiteKind;
use crate::validate::ValidationError;

pub const PORT_MIN: u16 = 20000;
pub const PORT_MAX: u16 = 29999;
pub const RUNTIMES_DIR: &str = "/opt/nanopanel/runtimes";
/// Written as `{port}` in a command; replaced with the slot's port.
pub const PORT_TOKEN: &str = "{port}";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NodeVersion {
    #[serde(rename = "18")]
    V18,
    #[serde(rename = "20")]
    V20,
    #[serde(rename = "22")]
    V22,
    #[serde(rename = "24")]
    V24,
}

impl NodeVersion {
    pub const ALL: [NodeVersion; 4] = [NodeVersion::V18, NodeVersion::V20, NodeVersion::V22, NodeVersion::V24];
    pub fn major(self) -> u8 {
        match self {
            NodeVersion::V18 => 18,
            NodeVersion::V20 => 20,
            NodeVersion::V22 => 22,
            NodeVersion::V24 => 24,
        }
    }
    /// Install folder name under the runtimes dir: node-22
    pub fn dir_name(self) -> String {
        format!("node-{}", self.major())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Slot {
    #[default]
    A,
    B,
}

impl Slot {
    pub fn other(self) -> Slot {
        match self {
            Slot::A => Slot::B,
            Slot::B => Slot::A,
        }
    }
    pub fn tag(self) -> &'static str {
        match self {
            Slot::A => "a",
            Slot::B => "b",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppSpec {
    /// Node apps only.
    pub node: Option<NodeVersion>,
    /// Run once per deploy after unpacking, e.g. `npm ci` or `pip install -r requirements.txt`.
    pub install_cmd: String,
    /// Optional, e.g. `npm run build`.
    pub build_cmd: String,
    /// e.g. `node server.js`, `gunicorn app:app`, `python bot.py`.
    pub start_cmd: String,
    pub port_a: u16,
    pub port_b: u16,
    /// HTTP path checked after start (web apps).
    pub health_path: String,
    /// Optional background worker (for example `./app queue:work`), run as its own service.
    /// Empty means no worker.
    #[serde(default)]
    pub worker_cmd: String,
    /// Optional scheduler service (for example `./app schedule:work`). Empty means none.
    #[serde(default)]
    pub scheduler_cmd: String,
    /// Which slot serves traffic. Owned by the agent; ignored on input.
    #[serde(default)]
    pub active: Slot,
}

impl AppSpec {
    pub fn port(&self, slot: Slot) -> u16 {
        match slot {
            Slot::A => self.port_a,
            Slot::B => self.port_b,
        }
    }
    pub fn active_port(&self) -> u16 {
        self.port(self.active)
    }

    pub fn validate(&self, kind: SiteKind) -> Result<(), ValidationError> {
        let bad = |m: &str| Err(ValidationError::Other(m.into()));
        match (kind, self.node) {
            (SiteKind::Node, None) => return bad("choose a Node.js version"),
            (SiteKind::Python, Some(_)) => return bad("Python apps do not use Node.js"),
            (SiteKind::Rust, Some(_)) => return bad("Rust apps do not use Node.js"),
            // a bot runs on Node.js when a version is set, otherwise Python
            (SiteKind::Bot, _) => {}
            _ => {}
        }
        for (field, cmd, required) in [
            ("install command", &self.install_cmd, false),
            ("build command", &self.build_cmd, false),
            ("start command", &self.start_cmd, true),
            ("worker command", &self.worker_cmd, false),
            ("scheduler command", &self.scheduler_cmd, false),
        ] {
            if required && cmd.trim().is_empty() {
                return Err(ValidationError::Other(format!("{field} is required")));
            }
            if !cmd.trim().is_empty() {
                command_words(cmd).map_err(|e| ValidationError::Other(format!("{field}: {e}")))?;
            }
        }
        for (what, cmd) in [("worker", &self.worker_cmd), ("scheduler", &self.scheduler_cmd)] {
            if let Ok(w) = command_words(cmd) {
                if w.iter().any(|x| x.contains(PORT_TOKEN)) {
                    return Err(ValidationError::Other(format!("{what} command: {{port}} can only be used in the start command")));
                }
            }
        }
        for p in [self.port_a, self.port_b] {
            if !(PORT_MIN..=PORT_MAX).contains(&p) {
                return bad("app ports must be 20000-29999");
            }
        }
        if self.port_a == self.port_b {
            return bad("the two app ports must differ");
        }
        let h = &self.health_path;
        if !h.starts_with('/') || h.len() > 100 || !h.chars().all(|c| c.is_ascii_alphanumeric() || "/._-?=&".contains(c)) {
            return bad("health check path must look like /health");
        }
        Ok(())
    }
}

/// Split a command into words like a shell would for simple quoting, but
/// without any shell features. Rejects pipes, redirects, `&&`, `$()`, etc.
pub fn command_words(cmd: &str) -> Result<Vec<String>, String> {
    if cmd.len() > 300 {
        return Err("too long (max 300 characters)".into());
    }
    if cmd.chars().any(|c| c.is_control()) {
        return Err("control characters are not allowed".into());
    }
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    let mut rest = cmd;
    while let Some(c) = rest.chars().next() {
        rest = &rest[c.len_utf8()..];
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    in_word = true;
                }
                ' ' | '\t' => {
                    if in_word {
                        words.push(std::mem::take(&mut cur));
                        in_word = false;
                    }
                }
                '{' if rest.starts_with("port}") => {
                    // the slot's port, filled in when the unit is written
                    cur.push_str(PORT_TOKEN);
                    rest = &rest[5..];
                    in_word = true;
                }
                '|' | '&' | ';' | '<' | '>' | '$' | '`' | '(' | ')' | '\\' | '*' | '?' | '~' | '{' | '}' => {
                    return Err(format!("'{c}' is not allowed: commands run without a shell (one program and its arguments; use {{port}} for the port)"));
                }
                _ => {
                    cur.push(c);
                    in_word = true;
                }
            },
        }
    }
    if quote.is_some() {
        return Err("unclosed quote".into());
    }
    if in_word {
        words.push(cur);
    }
    let Some(prog) = words.first() else {
        return Err("empty command".into());
    };
    // a plain name (node), or a file of the release: ./start.sh or ./bin/app (no .., no absolute path)
    let local = prog.strip_prefix("./");
    let ok = |seg: &str| !seg.is_empty() && seg != "." && seg != ".." && seg.chars().all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c));
    let valid = match local {
        Some(p) => p.split('/').all(ok),
        None => ok(prog),
    };
    if !valid {
        return Err("the program must be a plain name like node, npm, python or a file like ./start.sh or ./bin/app".into());
    }
    Ok(words)
}

/// Escape one argument for a systemd unit file (ExecStart=).
pub fn systemd_quote(arg: &str) -> String {
    let mut out = String::from("\"");
    for c in arg.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '%' => out.push_str("%%"),
            '$' => out.push_str("$$"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Search path for app commands: the Node runtime or the release venv first.
pub fn app_path(app: &AppSpec, release_dir: &str, runtimes: &str) -> String {
    let mut p = Vec::new();
    if let Some(n) = app.node {
        p.push(format!("{runtimes}/{}/bin", n.dir_name()));
    } else {
        p.push(format!("{release_dir}/.venv/bin"));
    }
    p.push(format!("{release_dir}/node_modules/.bin"));
    // the Rust toolchain the panel installs for builds on the server
    p.push(format!("{runtimes}/rust/bin"));
    p.extend(["/usr/local/bin", "/usr/bin", "/bin"].map(String::from));
    p.join(":")
}

pub struct UnitCtx<'a> {
    /// Site home; empty means /home/np_<name>.
    pub home: &'a str,
    pub runtimes: &'a str,
    /// The release folder; empty means <home>/current.
    pub workdir: &'a str,
}

impl Default for UnitCtx<'_> {
    fn default() -> Self {
        UnitCtx { home: "", runtimes: RUNTIMES_DIR, workdir: "" }
    }
}

/// Limits live in a drop-in (see `limits::ResourceLimits::render_dropin`).
pub fn render_unit(name: &str, kind: SiteKind, app: &AppSpec, slot: Slot, exec: &[String], ctx: &UnitCtx) -> String {
    let user = crate::site::linux_user_for(name);
    let home = if ctx.home.is_empty() { format!("{}/{}", crate::site::HOME_ROOT, user) } else { ctx.home.to_string() };
    let workdir = if ctx.workdir.is_empty() { format!("{home}/current") } else { ctx.workdir.to_string() };
    let path = app_path(app, &workdir, ctx.runtimes);
    let port = app.port(slot).to_string();
    let exec_line = exec.iter().map(|a| systemd_quote(&a.replace(PORT_TOKEN, &port))).collect::<Vec<_>>().join(" ");
    let port_env = if kind.is_web() {
        format!("Environment=PORT={p}\nEnvironment=HOST=127.0.0.1\n", p = app.port(slot))
    } else {
        String::new()
    };
    let node_env = if app.node.is_some() {
        "Environment=NODE_ENV=production\n".to_string()
    } else if kind == SiteKind::Rust {
        // Laravel for Rust reads SERVER_HOST / SERVER_PORT
        format!("Environment=SERVER_HOST=127.0.0.1\nEnvironment=SERVER_PORT={}\nEnvironment=RUST_BACKTRACE=1\n", app.port(slot))
    } else {
        "Environment=PYTHONUNBUFFERED=1\n".to_string()
    };
    format!(
        "# Managed by NanoPanel. Do not edit: changes are overwritten.
[Unit]
Description=NanoPanel {label} {name} (slot {slot})
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User={user}
Group={user}
WorkingDirectory={workdir}
EnvironmentFile=-{home}/shared/.env
{port_env}{node_env}Environment=PATH={path}
Environment=HOME={home}
ExecStart={exec_line}
Restart=always
RestartSec=5
KillMode=mixed
TimeoutStopSec=15
StandardOutput=journal
StandardError=journal
SyslogIdentifier=np-{name}

# limits: np-{name}-{slot}.service.d/50-limits.conf (Resources tab)
MemorySwapMax=0

# sandbox
NoNewPrivileges=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectSystem=strict
ProtectHome=tmpfs
BindPaths={home}
ReadOnlyPaths={runtimes}
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictSUIDSGID=yes
LockPersonality=yes
RestrictNamespaces=yes

[Install]
WantedBy=multi-user.target
",
        label = kind.label(),
        slot = slot.tag(),
        runtimes = ctx.runtimes,
    )
}

/// The unit of the background worker. Same sandbox as the app, no port, and
/// it is stopped and started again on every deploy so it never runs old code.
pub fn render_worker_unit(name: &str, kind: SiteKind, app: &AppSpec, exec: &[String], ctx: &UnitCtx) -> String {
    render_aux_unit(name, kind, app, exec, ctx, "worker")
}

/// A background service of an app next to the web process: the queue `worker`
/// or the `scheduler`. Same sandbox, no port.
pub fn render_aux_unit(name: &str, kind: SiteKind, app: &AppSpec, exec: &[String], ctx: &UnitCtx, role: &str) -> String {
    let user = crate::site::linux_user_for(name);
    let home = if ctx.home.is_empty() { format!("{}/{}", crate::site::HOME_ROOT, user) } else { ctx.home.to_string() };
    let workdir = if ctx.workdir.is_empty() { format!("{home}/current") } else { ctx.workdir.to_string() };
    let path = app_path(app, &workdir, ctx.runtimes);
    let exec_line = exec.iter().map(|a| systemd_quote(a)).collect::<Vec<_>>().join(" ");
    let lang_env = if app.node.is_some() {
        "Environment=NODE_ENV=production\n"
    } else if kind == SiteKind::Rust {
        "Environment=RUST_BACKTRACE=1\n"
    } else {
        "Environment=PYTHONUNBUFFERED=1\n"
    };
    format!(
        "# Managed by NanoPanel. Do not edit: changes are overwritten.
[Unit]
Description=NanoPanel {role} of {name}
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User={user}
Group={user}
WorkingDirectory={workdir}
EnvironmentFile=-{home}/shared/.env
{lang_env}Environment=PATH={path}
Environment=HOME={home}
ExecStart={exec_line}
Restart=always
RestartSec=5
KillMode=mixed
TimeoutStopSec=30
StandardOutput=journal
StandardError=journal
SyslogIdentifier=np-{name}-{role}

# limits: np-{name}-{role}.service.d/50-limits.conf (Resources tab)
MemorySwapMax=0

# sandbox
NoNewPrivileges=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectSystem=strict
ProtectHome=tmpfs
BindPaths={home}
ReadOnlyPaths={runtimes}
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictSUIDSGID=yes
LockPersonality=yes
RestrictNamespaces=yes

[Install]
WantedBy=multi-user.target
",
        runtimes = ctx.runtimes,
    )
}

pub fn unit_name(name: &str, slot: Slot) -> String {
    format!("np-{name}-{}.service", slot.tag())
}

/// The background worker of an app (one service, restarted on every deploy).
pub fn worker_unit_name(name: &str) -> String {
    format!("np-{name}-worker.service")
}

/// The scheduler (for example `schedule:work`): one more background service.
pub fn scheduler_unit_name(name: &str) -> String {
    format!("np-{name}-scheduler.service")
}

/// The Rust toolchain the panel installs for builds on the server.
pub const RUST_TOOLCHAIN: &str = "1.100.1";

/// Valid `.env` key.
pub fn env_key(k: &str) -> Result<(), ValidationError> {
    let ok = !k.is_empty()
        && k.len() <= 64
        && k.chars().next().map(|c| c.is_ascii_uppercase() || c == '_').unwrap_or(false)
        && k.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    if ok { Ok(()) } else { Err(ValidationError::Other(format!("invalid variable name {k:?} (use A-Z, 0-9, _)"))) }
}

/// Render an env file. Values may not contain newlines or NUL.
pub fn render_env(vars: &[(String, String)]) -> Result<String, ValidationError> {
    let mut out = String::from("# Managed by NanoPanel\n");
    for (k, v) in vars {
        env_key(k)?;
        if v.len() > 4096 || v.chars().any(|c| c == '\n' || c == '\r' || c == '\0') {
            return Err(ValidationError::Other(format!("value of {k} must be one line")));
        }
        // systemd EnvironmentFile: double quotes with backslash escapes
        let q = v.replace('\\', "\\\\").replace('"', "\\\"");
        out += &format!("{k}=\"{q}\"\n");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> AppSpec {
        AppSpec {
            node: Some(NodeVersion::V22),
            install_cmd: "npm ci".into(),
            build_cmd: "npm run build".into(),
            start_cmd: "node server.js".into(),
            port_a: 20001,
            port_b: 20002,
            health_path: "/".into(),
            worker_cmd: String::new(),
            scheduler_cmd: String::new(),
            active: Slot::A,
        }
    }

    #[test]
    fn words() {
        assert_eq!(command_words("node server.js --port 3000").unwrap(), vec!["node", "server.js", "--port", "3000"]);
        assert_eq!(command_words("gunicorn 'app:create_app()' -w 2").unwrap(), vec!["gunicorn", "app:create_app()", "-w", "2"]);
        assert_eq!(command_words("python -c \"print('hi there')\"").unwrap(), vec!["python", "-c", "print('hi there')"]);
        assert_eq!(command_words("./start.sh").unwrap(), vec!["./start.sh"]);
        assert_eq!(command_words("./bin/laravel-store serve --port {port}").unwrap()[0], "./bin/laravel-store");
        for bad in ["./bin/../x", "./../x", "bin/app", "./bin//app", "./bin/", "./", "././x", "/bin/app", "./bin/a b/c"] {
            assert!(command_words(bad).is_err() || bad == "./bin/a b/c", "{bad:?}");
        }
        assert_eq!(command_words("gunicorn -b 127.0.0.1:{port} app:app").unwrap()[2], "127.0.0.1:{port}");
        assert!(command_words("node {x}").is_err());
        for bad in [
            "npm ci && rm -rf /", "node a.js | tee x", "node $(id)", "node `id`", "node a.js; reboot",
            "node > /etc/passwd", "/bin/sh -c id", "../x", "node 'unclosed", "", "   ", "node\nreboot", "bash ~/x",
        ] {
            assert!(command_words(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn validation() {
        assert!(app().validate(SiteKind::Node).is_ok());
        let mut a = app();
        a.node = None;
        assert!(a.validate(SiteKind::Node).is_err());
        assert!(app().validate(SiteKind::Python).is_err());
        let mut a = app();
        a.port_b = 20001;
        assert!(a.validate(SiteKind::Node).is_err());
        let mut a = app();
        a.port_a = 80;
        assert!(a.validate(SiteKind::Node).is_err());
        let mut a = app();
        a.health_path = "health".into();
        assert!(a.validate(SiteKind::Node).is_err());
        let mut a = app();
        a.start_cmd = "".into();
        assert!(a.validate(SiteKind::Node).is_err());
    }

    #[test]
    fn unit_is_escaped_and_sandboxed() {
        let exec = vec!["/opt/nanopanel/runtimes/node-22/bin/node".to_string(), "a \"b\" $HOME 100%".to_string(), "--port={port}".to_string()];
        let u = render_unit("shop", SiteKind::Node, &app(), Slot::B, &exec, &UnitCtx::default());
        assert!(u.contains("ExecStart=\"/opt/nanopanel/runtimes/node-22/bin/node\" \"a \\\"b\\\" $$HOME 100%%\" \"--port=20002\""), "{u}");
        assert!(u.contains("User=np_shop"));
        assert!(u.contains("WorkingDirectory=/home/np_shop/current"));
        assert!(u.contains("Environment=PORT=20002"));
        assert!(u.contains("NoNewPrivileges=yes"));
        let mut nb = app();
        nb.health_path = "/".into();
        assert!(nb.validate(SiteKind::Bot).is_ok(), "Node.js bot");
        assert!(AppSpec { node: None, ..app() }.validate(SiteKind::Bot).is_ok(), "Python bot");
        assert!(app().validate(SiteKind::Python).is_err());
        let bot = render_unit("bot1", SiteKind::Bot, &AppSpec { node: None, ..app() }, Slot::A, &exec, &UnitCtx::default());
        assert!(!bot.contains("PORT="));
        assert!(bot.contains("/home/np_bot1/current/.venv/bin"));
    }

    fn rust_app() -> AppSpec {
        AppSpec {
            node: None,
            install_cmd: String::new(),
            build_cmd: String::new(),
            start_cmd: "./laravel-store serve --port {port}".into(),
            worker_cmd: "./laravel-store queue:work".into(),
            scheduler_cmd: String::new(),
            ..app()
        }
    }

    #[test]
    fn rust_app_rules() {
        assert!(rust_app().validate(SiteKind::Rust).is_ok());
        assert!(app().validate(SiteKind::Rust).is_err(), "a Rust app has no Node.js version");
        let mut a = rust_app();
        a.start_cmd = String::new();
        assert!(a.validate(SiteKind::Rust).is_err(), "start command is required");
        for bad in ["./app queue:work && reboot", "./app | tee x", "/bin/sh -c id", "./app $(id)", "./app --port {port}", "../x"] {
            let mut a = rust_app();
            a.worker_cmd = bad.into();
            assert!(a.validate(SiteKind::Rust).is_err(), "{bad:?}");
        }
        let mut a = rust_app();
        a.worker_cmd = String::new();
        assert!(a.validate(SiteKind::Rust).is_ok(), "the worker is optional");
        for bad in ["./app schedule:work | tee x", "./app --port {port}", "/bin/sh -c id", "./bin/../app"] {
            let mut a = rust_app();
            a.scheduler_cmd = bad.into();
            assert!(a.validate(SiteKind::Rust).is_err(), "{bad:?}");
        }
        let mut a = rust_app();
        a.scheduler_cmd = "./laravel-store schedule:work".into();
        assert!(a.validate(SiteKind::Rust).is_ok());
        assert!(SiteKind::Rust.is_app() && SiteKind::Rust.is_web());
        assert_eq!(SiteKind::Rust.docroot(), "current");
    }

    #[test]
    fn rust_units() {
        let exec = vec!["/home/np_shop/releases/20260101-000000/laravel-store".to_string(), "serve".into(), "--port".into(), "{port}".into()];
        let u = render_unit("shop", SiteKind::Rust, &rust_app(), Slot::A, &exec, &UnitCtx::default());
        assert!(u.contains("Environment=SERVER_HOST=127.0.0.1"), "{u}");
        assert!(u.contains("Environment=SERVER_PORT=20001"), "{u}");
        assert!(u.contains("\"--port\" \"20001\""), "{u}");
        assert!(!u.contains("NODE_ENV") && !u.contains("PYTHONUNBUFFERED"));
        let w = render_worker_unit("shop", SiteKind::Rust, &rust_app(), &["/home/np_shop/releases/x/laravel-store".to_string(), "queue:work".into()], &UnitCtx::default());
        assert!(w.contains("User=np_shop") && w.contains("SyslogIdentifier=np-shop-worker"), "{w}");
        assert!(w.contains("ExecStart=\"/home/np_shop/releases/x/laravel-store\" \"queue:work\""), "{w}");
        assert!(w.contains("EnvironmentFile=-/home/np_shop/shared/.env"));
        assert!(w.contains("NoNewPrivileges=yes") && w.contains("ProtectSystem=strict"));
        assert!(!w.contains("PORT"), "a worker has no port");
        assert_eq!(worker_unit_name("shop"), "np-shop-worker.service");
        assert_eq!(scheduler_unit_name("shop"), "np-shop-scheduler.service");
        let s = render_aux_unit("shop", SiteKind::Rust, &rust_app(), &["/x/laravel-store".to_string(), "schedule:work".into()], &UnitCtx::default(), "scheduler");
        assert!(s.contains("SyslogIdentifier=np-shop-scheduler") && s.contains("Description=NanoPanel scheduler of shop"), "{s}");
    }

    #[test]
    fn env_file() {
        let e = render_env(&[("API_KEY".into(), "a\"b\\c".into()), ("DEBUG".into(), "".into())]).unwrap();
        assert!(e.contains("API_KEY=\"a\\\"b\\\\c\"\n"));
        assert!(render_env(&[("bad-key".into(), "x".into())]).is_err());
        assert!(render_env(&[("K".into(), "a\nB=evil".into())]).is_err());
    }
}
