//! compose.yml -> [`Plan`], failing closed.
//!
//! Only keys listed here are understood. Anything dangerous (privileged,
//! host namespaces, devices, added capabilities, unconfined profiles,
//! runtime sockets, host paths) is refused with a plain-language reason,
//! and so is every key this parser does not know. Limits, logging and
//! resource keys in the file are ignored: the panel sets them itself.

use std::collections::{BTreeMap, HashMap};

use serde_yaml::Value;

use super::{data_path, container_path, env_key, env_value, image_ref, service_name, Build, Health, HealthTest, Mount, Plan, Port, Restart, Service};
use crate::validate::ValidationError;

pub const MAX_COMPOSE_BYTES: usize = 32 * 1024;
pub const MAX_ENV_BYTES: usize = 16 * 1024;
const MAX_SERVICES: usize = 20;

/// Problems found in a compose file, all of them, in plain language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposeErrors(pub Vec<String>);

impl std::fmt::Display for ComposeErrors {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0.join("\n"))
    }
}

impl From<ComposeErrors> for ValidationError {
    fn from(e: ComposeErrors) -> Self {
        ValidationError::Other(e.to_string())
    }
}

/// Keys refused for safety, with the reason shown to the owner.
const DANGEROUS: &[(&str, &str)] = &[
    ("privileged", "gives the container full control of the server"),
    ("pid", "shares the process list with the server or another container"),
    ("ipc", "shares memory with the server or another container"),
    ("uts", "shares the host name of the server"),
    ("network_mode", "changes the network (host network would expose the server's own services)"),
    ("userns_mode", "turns off the user isolation"),
    ("devices", "gives direct access to server hardware"),
    ("device_cgroup_rules", "gives direct access to server hardware"),
    ("cap_add", "adds Linux capabilities (extra privileges)"),
    ("cgroup_parent", "moves the container out of its resource limits"),
    ("cgroup", "shares the cgroup namespace with the server"),
    ("volumes_from", "reads another container's volumes"),
    ("external_links", "links to containers outside this project"),
    ("extra_hosts", "points names at server addresses"),
    ("dns", "changes DNS servers"),
    ("dns_search", "changes DNS settings"),
    ("dns_opt", "changes DNS settings"),
    ("sysctls", "changes kernel settings"),
    ("group_add", "adds the process to extra groups"),
    ("runtime", "changes the container runtime"),
    ("isolation", "changes the isolation technology"),
    ("oom_kill_disable", "lets the container ignore its RAM limit"),
    ("oom_score_adj", "changes how the kernel picks processes to kill"),
    ("gpus", "gives direct access to server hardware"),
    ("storage_opt", "changes storage options"),
    ("configs", "is not supported (put files in the data folder and mount them)"),
    ("secrets", "is not supported (use the .env file)"),
    ("links", "is not needed: services reach each other by name"),
    ("mac_address", "changes network settings"),
    ("platform", "is not supported"),
    ("volume_driver", "changes the volume driver"),
    ("credential_spec", "is not supported"),
    ("blkio_config", "is not supported"),
    ("ulimits", "is set by the panel"),
];

/// Keys accepted but ignored: the panel decides these.
const IGNORED: &[&str] = &[
    "container_name", "hostname", "domainname", "labels", "logging", "mem_limit", "memswap_limit", "mem_reservation", "mem_swappiness",
    "cpus", "cpu_shares", "cpu_quota", "cpu_period", "cpuset", "cpu_count", "cpu_percent", "pids_limit", "deploy", "expose", "tty",
    "stdin_open", "stop_signal", "pull_policy", "profiles", "annotations", "attach",
];

/// Values of `${VAR}` in the compose file, from the project's .env.
pub fn parse_env(text: &str) -> Result<Vec<(String, String)>, ComposeErrors> {
    if text.len() > MAX_ENV_BYTES {
        return Err(ComposeErrors(vec![format!("the .env file is larger than {} KB", MAX_ENV_BYTES / 1024)]));
    }
    let mut out = Vec::new();
    let mut errs = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let l = l.strip_prefix("export ").unwrap_or(l);
        let Some((k, v)) = l.split_once('=') else {
            errs.push(format!(".env line {}: expected NAME=value", i + 1));
            continue;
        };
        let k = k.trim();
        let mut v = v.trim().to_string();
        if v.len() >= 2 && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\''))) {
            v = v[1..v.len() - 1].to_string();
        }
        match env_key(k).and_then(|_| env_value(k, &v)) {
            Ok(()) => out.push((k.to_string(), v)),
            Err(e) => errs.push(format!(".env line {}: {e}", i + 1)),
        }
    }
    if errs.is_empty() { Ok(out) } else { Err(ComposeErrors(errs)) }
}

/// Compose variable substitution: `$VAR`, `${VAR}`, `${VAR:-default}`,
/// `${VAR-default}`, `${VAR:?msg}`, `${VAR?msg}` and `$$`.
pub fn interpolate(s: &str, vars: &HashMap<String, String>) -> Result<String, String> {
    let mut out = String::with_capacity(s.len());
    let b: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < b.len() {
        if b[i] != '$' {
            out.push(b[i]);
            i += 1;
            continue;
        }
        match b.get(i + 1) {
            Some('$') => {
                out.push('$');
                i += 2;
            }
            Some('{') => {
                let end = b[i + 2..].iter().position(|&c| c == '}').ok_or_else(|| format!("unclosed ${{ in '{}'", short(s)))?;
                let inner: String = b[i + 2..i + 2 + end].iter().collect();
                out.push_str(&expand(&inner, vars)?);
                i += 3 + end;
            }
            Some(c) if c.is_ascii_alphabetic() || *c == '_' => {
                let mut j = i + 1;
                while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == '_') {
                    j += 1;
                }
                let name: String = b[i + 1..j].iter().collect();
                out.push_str(vars.get(&name).map(String::as_str).unwrap_or(""));
                i = j;
            }
            _ => {
                out.push('$');
                i += 1;
            }
        }
    }
    Ok(out)
}

fn expand(inner: &str, vars: &HashMap<String, String>) -> Result<String, String> {
    let name_end = inner.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(inner.len());
    let (name, rest) = inner.split_at(name_end);
    if name.is_empty() {
        return Err(format!("bad variable '${{{inner}}}'"));
    }
    let val = vars.get(name).cloned();
    let set = val.as_ref().map(|v| !v.is_empty()).unwrap_or(false);
    Ok(match rest {
        "" => val.unwrap_or_default(),
        r if r.starts_with(":-") => if set { val.unwrap() } else { r[2..].to_string() },
        r if r.starts_with('-') => val.unwrap_or_else(|| r[1..].to_string()),
        r if r.starts_with(":?") => if set { val.unwrap() } else { return Err(format!("{name} must be set in .env: {}", &r[2..])) },
        r if r.starts_with('?') => val.ok_or_else(|| format!("{name} must be set in .env: {}", &r[1..]))?,
        r if r.starts_with(":+") => if set { r[2..].to_string() } else { String::new() },
        r if r.starts_with('+') => if val.is_some() { r[1..].to_string() } else { String::new() },
        _ => return Err(format!("bad variable '${{{inner}}}'")),
    })
}

fn short(s: &str) -> String {
    let t: String = s.chars().take(60).collect();
    if s.chars().count() > 60 { format!("{t}...") } else { t }
}

/// Apply `${VAR}` everywhere, and YAML merge keys (`<<: *anchor`).
fn prepare(v: &mut Value, vars: &HashMap<String, String>, errs: &mut Vec<String>, depth: usize) {
    if depth > 32 {
        errs.push("the file is nested too deeply".into());
        return;
    }
    match v {
        Value::String(s) => match interpolate(s, vars) {
            Ok(n) => *s = n,
            Err(e) => errs.push(e),
        },
        Value::Sequence(seq) => seq.iter_mut().for_each(|x| prepare(x, vars, errs, depth + 1)),
        Value::Mapping(m) => {
            if let Some(merge) = m.remove("<<") {
                let sources = match merge {
                    Value::Sequence(s) => s,
                    other => vec![other],
                };
                for src in sources {
                    if let Value::Mapping(sm) = src {
                        for (k, val) in sm {
                            if !m.contains_key(&k) {
                                m.insert(k, val);
                            }
                        }
                    }
                }
            }
            for (_, x) in m.iter_mut() {
                prepare(x, vars, errs, depth + 1);
            }
        }
        Value::Tagged(t) => prepare(&mut t.value, vars, errs, depth + 1),
        _ => {}
    }
}

fn as_str(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn key_name(k: &Value) -> String {
    as_str(k).unwrap_or_else(|| "?".into())
}

/// A duration like "1m30s", "10s", "500ms", "2h" or a number of seconds.
pub fn duration_secs(s: &str) -> Option<u32> {
    let s = s.trim();
    if let Ok(n) = s.parse::<u32>() {
        return Some(n);
    }
    let mut total: f64 = 0.0;
    let mut num = String::new();
    let mut chars = s.chars().peekable();
    let mut any = false;
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() || c == '.' {
            num.push(c);
            continue;
        }
        let mut unit = c.to_string();
        if c == 'm' && chars.peek() == Some(&'s') {
            unit.push(chars.next().unwrap());
        } else if c == 'u' || c == 'n' {
            unit.push(chars.next()?);
        }
        let n: f64 = num.parse().ok()?;
        num.clear();
        total += n * match unit.as_str() {
            "h" => 3600.0,
            "m" => 60.0,
            "s" => 1.0,
            "ms" => 0.001,
            "us" => 0.000_001,
            "ns" => 0.000_000_001,
            _ => return None,
        };
        any = true;
    }
    if !num.is_empty() || !any || total > 86_400.0 {
        return None;
    }
    Some(total.ceil() as u32)
}

/// "256m", "1g", "512mb", plain bytes -> MB.
fn size_mb(s: &str) -> Option<u32> {
    let s = s.trim().to_ascii_lowercase();
    let split = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let (n, u) = s.split_at(split);
    let n: u64 = n.parse().ok()?;
    let mb = match u.trim_end_matches('b') {
        "" => n / (1024 * 1024),
        "k" => n / 1024,
        "m" => n,
        "g" => n * 1024,
        _ => return None,
    };
    u32::try_from(mb).ok().filter(|m| (1..=65536).contains(m))
}

/// Split a command string like a POSIX shell does (quotes and backslashes,
/// no expansion), as compose does for `command: "a b"`.
pub fn shell_words(s: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(x) => cur.push(x),
                        None => return Err(format!("unclosed quote in '{}'", short(s))),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(x @ ('"' | '\\' | '$' | '`')) => cur.push(x),
                            Some(x) => {
                                cur.push('\\');
                                cur.push(x);
                            }
                            None => return Err(format!("unclosed quote in '{}'", short(s))),
                        },
                        Some(x) => cur.push(x),
                        None => return Err(format!("unclosed quote in '{}'", short(s))),
                    }
                }
            }
            '\\' => {
                in_word = true;
                if let Some(x) = chars.next() {
                    cur.push(x);
                }
            }
            c if c.is_whitespace() => {
                if in_word {
                    out.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                cur.push(c);
            }
        }
    }
    if in_word {
        out.push(cur);
    }
    Ok(out)
}

fn command_value(v: &Value, what: &str, svc: &str) -> Result<Vec<String>, String> {
    let words = match v {
        Value::String(s) => shell_words(s)?,
        Value::Sequence(seq) => seq.iter().map(|x| as_str(x).ok_or_else(|| format!("service '{svc}': {what} must be a list of words"))).collect::<Result<_, _>>()?,
        _ => return Err(format!("service '{svc}': {what} must be a string or a list")),
    };
    if words.len() > 200 || words.iter().any(|w| w.len() > 8192 || w.contains(['\n', '\r', '\0'])) {
        return Err(format!("service '{svc}': {what} must be one line (no line breaks) and at most 200 words"));
    }
    Ok(words)
}

struct Ctx<'a> {
    errs: Vec<String>,
    volumes: Vec<String>,
    networks: Vec<String>,
    vars: &'a HashMap<String, String>,
}

impl Ctx<'_> {
    fn err(&mut self, m: String) {
        if self.errs.len() < 50 {
            self.errs.push(m);
        }
    }
}

/// Parse and check a compose file. `env` is the project's .env content.
pub fn parse(yaml: &str, env: &str) -> Result<Plan, ComposeErrors> {
    parse_for(yaml, env, &[])
}

/// Values the panel gives every compose file: `${NP_DOMAIN}` (the main
/// domain, `localhost` while there is none) and `${NP_URL}` (with `https://`
/// once HTTPS is on). The project is refreshed when either changes.
pub fn panel_vars(domain: &str, https: bool) -> Vec<(String, String)> {
    let d = if domain.is_empty() { "localhost" } else { domain };
    vec![("NP_DOMAIN".into(), d.into()), ("NP_URL".into(), format!("{}://{d}", if https && !domain.is_empty() { "https" } else { "http" }))]
}

/// `parse` with the panel's values (they win over the same names in .env).
pub fn parse_for(yaml: &str, env: &str, panel: &[(String, String)]) -> Result<Plan, ComposeErrors> {
    if yaml.len() > MAX_COMPOSE_BYTES {
        return Err(ComposeErrors(vec![format!("compose.yml is larger than {} KB", MAX_COMPOSE_BYTES / 1024)]));
    }
    let mut vars: HashMap<String, String> = parse_env(env)?.into_iter().collect();
    vars.extend(panel.iter().cloned());
    let mut root: Value = serde_yaml::from_str(yaml).map_err(|e| ComposeErrors(vec![format!("compose.yml is not valid YAML: {e}")]))?;
    let mut prep = Vec::new();
    prepare(&mut root, &vars, &mut prep, 0);
    if !prep.is_empty() {
        return Err(ComposeErrors(prep));
    }
    let Value::Mapping(top) = root else {
        return Err(ComposeErrors(vec!["compose.yml must be a mapping with a 'services' section".into()]));
    };
    let mut c = Ctx { errs: Vec::new(), volumes: Vec::new(), networks: vec!["default".into()], vars: &vars };
    let mut services: Option<&serde_yaml::Mapping> = None;
    for (k, v) in &top {
        let k = key_name(k);
        match k.as_str() {
            "services" => match v {
                Value::Mapping(m) => services = Some(m),
                _ => c.err("'services' must be a mapping of service names".into()),
            },
            "volumes" => named_section(&mut c, v, "volume"),
            "networks" => named_section(&mut c, v, "network"),
            "version" | "name" => {}
            k if k.starts_with("x-") => {}
            "configs" | "secrets" | "include" => c.err(format!("top-level '{k}' is not supported")),
            other => c.err(format!("unknown top-level key '{}'", short(other))),
        }
    }
    let Some(svcs) = services else {
        c.err("compose.yml has no services".into());
        return Err(ComposeErrors(c.errs));
    };
    if svcs.is_empty() || svcs.len() > MAX_SERVICES {
        c.err(format!("a project needs 1 to {MAX_SERVICES} services"));
    }
    let names: Vec<String> = svcs.keys().map(key_name).collect();
    let mut plan = Plan::default();
    for (k, v) in svcs {
        let name = key_name(k);
        if let Err(e) = service_name(&name) {
            c.err(e.to_string());
            continue;
        }
        match v {
            Value::Mapping(m) => {
                if let Some(s) = service(&mut c, &name, m, &names) {
                    plan.services.push(s);
                }
            }
            _ => c.err(format!("service '{name}' must be a mapping")),
        }
    }
    // host ports must be unique
    let mut seen = BTreeMap::new();
    for s in &plan.services {
        for p in &s.ports {
            if let Some(other) = seen.insert((p.host, p.udp), s.name.clone()) {
                c.err(format!("port {} is published twice (services '{other}' and '{}')", p.host, s.name));
            }
        }
    }
    if c.errs.is_empty() {
        Ok(plan)
    } else {
        Err(ComposeErrors(c.errs))
    }
}

fn named_section(c: &mut Ctx, v: &Value, what: &str) {
    let Value::Mapping(m) = v else {
        if !v.is_null() {
            c.err(format!("top-level '{what}s' must be a mapping"));
        }
        return;
    };
    for (k, val) in m {
        let n = key_name(k);
        let ok_name = !n.is_empty() && n.len() <= 64 && n.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b));
        if !ok_name {
            c.err(format!("{what} name '{}' is not allowed", short(&n)));
            continue;
        }
        // only plain local volumes and networks; drivers and external ones can reach outside
        let opts_ok = match val {
            Value::Null => true,
            Value::Mapping(o) => o.iter().all(|(ok, ov)| {
                let ok = key_name(ok);
                (ok == "driver" && as_str(ov).as_deref() == Some(if what == "network" { "bridge" } else { "local" })) || ok == "name" || ok == "labels" || ok.starts_with("x-")
            }),
            _ => false,
        };
        if !opts_ok {
            c.err(format!("{what} '{n}': only plain {what}s are allowed (no driver options, no external {what}s)"));
        }
        if what == "volume" {
            c.volumes.push(n);
        } else {
            c.networks.push(n);
        }
    }
}

fn service(c: &mut Ctx, name: &str, m: &serde_yaml::Mapping, names: &[String]) -> Option<Service> {
    let mut s = Service { name: name.to_string(), ..Default::default() };
    let before = c.errs.len();
    let mut anon = 0;
    for (k, v) in m {
        let key = key_name(k);
        if let Some((_, why)) = DANGEROUS.iter().find(|(d, _)| *d == key) {
            // a few harmless values of risky keys are fine
            let harmless = match key.as_str() {
                "privileged" | "oom_kill_disable" => v.as_bool() == Some(false),
                "network_mode" => as_str(v).as_deref() == Some("bridge"),
                "cap_add" | "devices" | "sysctls" | "extra_hosts" | "dns" | "group_add" => matches!(v, Value::Sequence(x) if x.is_empty()) || v.is_null(),
                _ => false,
            };
            if !harmless {
                c.err(format!("service '{name}': '{key}' is not allowed: it {why}"));
            }
            continue;
        }
        if IGNORED.contains(&key.as_str()) || key.starts_with("x-") {
            continue;
        }
        let r: Result<(), String> = (|| {
            match key.as_str() {
                "image" => {
                    let i = as_str(v).ok_or("image must be a string")?;
                    image_ref(&i).map_err(|e| e.to_string())?;
                    s.image = i;
                }
                "build" => s.build = Some(build(v)?),
                "command" => s.command = Some(command_value(v, "command", name)?),
                "entrypoint" => s.entrypoint = Some(command_value(v, "entrypoint", name)?),
                "environment" => s.env = environment(v, c.vars)?,
                "env_file" => {
                    let list = match v {
                        Value::Sequence(x) => x.iter().map(|e| match e {
                            Value::Mapping(m) => m.get("path").and_then(as_str),
                            o => as_str(o),
                        }).collect::<Option<Vec<_>>>(),
                        o => as_str(o).map(|x| vec![x]),
                    }
                    .ok_or("env_file must be a path or a list of paths")?;
                    for f in list {
                        let p = data_path(&f).map_err(|e| format!("env_file {e}"))?;
                        if p.is_empty() {
                            return Err("env_file must name a file".into());
                        }
                        s.env_files.push(p);
                    }
                }
                "ports" => {
                    let Value::Sequence(seq) = v else { return Err("ports must be a list".into()) };
                    if seq.len() > 10 {
                        return Err("at most 10 ports".into());
                    }
                    for p in seq {
                        s.ports.push(port(p)?);
                    }
                }
                "volumes" => {
                    let Value::Sequence(seq) = v else { return Err("volumes must be a list".into()) };
                    if seq.len() > 30 {
                        return Err("at most 30 volumes".into());
                    }
                    for x in seq {
                        match mount(x, &c.volumes, name, &mut anon)? {
                            MountKind::Bind(m) => s.mounts.push(m),
                            MountKind::Tmpfs(t) => s.tmpfs.push(t),
                        }
                    }
                }
                "tmpfs" => {
                    let list = match v {
                        Value::Sequence(x) => x.iter().map(as_str).collect::<Option<Vec<_>>>(),
                        o => as_str(o).map(|x| vec![x]),
                    }
                    .ok_or("tmpfs must be a path or a list of paths")?;
                    for t in list {
                        let path = t.split(':').next().unwrap_or("").to_string();
                        container_path(&path).map_err(|e| e.to_string())?;
                        s.tmpfs.push(path);
                    }
                }
                "depends_on" => {
                    let deps: Vec<String> = match v {
                        Value::Sequence(x) => x.iter().filter_map(as_str).collect(),
                        Value::Mapping(m) => {
                            for (dk, dv) in m {
                                let cond = match dv {
                                    Value::Mapping(o) => o.get("condition").and_then(as_str),
                                    _ => None,
                                };
                                match cond.as_deref() {
                                    None | Some("service_started") => {}
                                    Some("service_completed_successfully") => s.after_completed.push(key_name(dk)),
                                    Some("service_healthy") => s.after_healthy.push(key_name(dk)),
                                    Some(o) => return Err(format!("depends_on condition '{}' is not supported", short(o))),
                                }
                            }
                            m.keys().map(key_name).collect()
                        }
                        _ => return Err("depends_on must be a list".into()),
                    };
                    for d in deps {
                        if !names.contains(&d) {
                            return Err(format!("depends_on names '{}', which is not a service here", short(&d)));
                        }
                        if d == name {
                            return Err("a service cannot depend on itself".into());
                        }
                        s.depends_on.push(d);
                    }
                }
                "restart" => {
                    let r = as_str(v).ok_or("restart must be a string")?;
                    s.restart = match r.split(':').next().unwrap_or("") {
                        "no" | "false" => Restart::No,
                        "always" | "unless-stopped" => Restart::Always,
                        "on-failure" => Restart::OnFailure,
                        _ => return Err(format!("unknown restart policy '{}'", short(&r))),
                    };
                }
                "healthcheck" => s.health = health(v)?,
                "working_dir" => {
                    let w = as_str(v).ok_or("working_dir must be a path")?;
                    container_path(&w).map_err(|e| e.to_string())?;
                    s.working_dir = Some(w);
                }
                "user" => {
                    let u = as_str(v).ok_or("user must be a string")?;
                    if u.is_empty() || u.len() > 64 || !u.bytes().all(|b| b.is_ascii_alphanumeric() || b"_:-.".contains(&b)) {
                        return Err(format!("user '{}' is not allowed", short(&u)));
                    }
                    s.user = Some(u);
                }
                "read_only" => s.read_only = v.as_bool().ok_or("read_only must be true or false")?,
                "init" => s.init = v.as_bool().ok_or("init must be true or false")?,
                "cap_drop" => {
                    let Value::Sequence(seq) = v else { return Err("cap_drop must be a list".into()) };
                    for x in seq {
                        let cap = as_str(x).unwrap_or_default().to_ascii_uppercase();
                        let cap = cap.strip_prefix("CAP_").unwrap_or(&cap).to_string();
                        if cap.is_empty() || cap.len() > 32 || !cap.bytes().all(|b| b.is_ascii_uppercase() || b == b'_') {
                            return Err("cap_drop has an unknown capability".into());
                        }
                        s.cap_drop.push(cap);
                    }
                }
                "security_opt" => {
                    let Value::Sequence(seq) = v else { return Err("security_opt must be a list".into()) };
                    for x in seq {
                        let o = as_str(x).unwrap_or_default();
                        // only the hardening option the panel sets anyway
                        if !matches!(o.as_str(), "no-new-privileges:true" | "no-new-privileges=true" | "no-new-privileges") {
                            return Err(format!("security_opt '{}' is not allowed (seccomp, AppArmor and labels stay on)", short(&o)));
                        }
                    }
                }
                "stop_grace_period" => {
                    let d = as_str(v).and_then(|x| duration_secs(&x)).ok_or("stop_grace_period must be a duration like 30s")?;
                    s.stop_grace_secs = Some(d.min(600));
                }
                "shm_size" => s.shm_size_mb = Some(as_str(v).and_then(|x| size_mb(&x)).ok_or("shm_size must be a size like 256m")?),
                "networks" => {
                    let nets: Vec<String> = match v {
                        Value::Sequence(x) => x.iter().filter_map(as_str).collect(),
                        Value::Mapping(m) => {
                            for (_, nv) in m {
                                if !nv.is_null() && !matches!(nv, Value::Mapping(o) if o.iter().all(|(ok, _)| key_name(ok) == "aliases")) {
                                    return Err("network settings other than aliases are not supported".into());
                                }
                            }
                            m.keys().map(key_name).collect()
                        }
                        _ => return Err("networks must be a list".into()),
                    };
                    if let Some(n) = nets.iter().find(|n| !c.networks.contains(n)) {
                        return Err(format!("network '{}' is not defined in this file", short(n)));
                    }
                }
                other => return Err(format!("'{}' is not supported", short(other))),
            }
            Ok(())
        })();
        if let Err(e) = r {
            c.err(format!("service '{name}': {e}"));
        }
    }
    if s.image.is_empty() && s.build.is_none() {
        c.err(format!("service '{name}' needs an image (or a build folder)"));
    }
    (c.errs.len() == before).then_some(s)
}

fn build(v: &Value) -> Result<Build, String> {
    let (ctx, df) = match v {
        Value::String(s) => (s.clone(), None),
        Value::Mapping(m) => {
            for (k, _) in m {
                let k = key_name(k);
                if !matches!(k.as_str(), "context" | "dockerfile" | "args") {
                    return Err(format!("build option '{}' is not supported", short(&k)));
                }
            }
            if m.contains_key("args") {
                return Err("build args are not supported; use the .env file".into());
            }
            (m.get("context").and_then(as_str).unwrap_or_else(|| ".".into()), m.get("dockerfile").and_then(as_str))
        }
        _ => return Err("build must be a folder or a mapping".into()),
    };
    if ctx.contains("://") || ctx.starts_with("git@") {
        return Err("build from a URL is not supported; upload the source to the data folder".into());
    }
    let context = data_path(&ctx).map_err(|e| format!("build context {e}"))?;
    let dockerfile = match df {
        Some(d) => {
            let p = data_path(&d).map_err(|e| format!("dockerfile {e}"))?;
            if p.is_empty() {
                return Err("dockerfile must name a file".into());
            }
            Some(p)
        }
        None => None,
    };
    Ok(Build { context, dockerfile })
}

fn health(v: &Value) -> Result<Option<Health>, String> {
    let Value::Mapping(m) = v else { return Err("healthcheck must be a mapping".into()) };
    for (k, _) in m {
        let k = key_name(k);
        if !matches!(k.as_str(), "test" | "interval" | "timeout" | "retries" | "start_period" | "start_interval" | "disable") {
            return Err(format!("healthcheck option '{}' is not supported", short(&k)));
        }
    }
    if m.get("disable").and_then(Value::as_bool) == Some(true) {
        return Ok(None);
    }
    let test = match m.get("test") {
        Some(Value::String(s)) => HealthTest::Shell(s.clone()),
        Some(Value::Sequence(seq)) => {
            let w: Vec<String> = seq.iter().map(as_str).collect::<Option<_>>().ok_or("healthcheck test must be text")?;
            match w.split_first() {
                Some((first, rest)) if first == "CMD" && !rest.is_empty() => HealthTest::Exec(rest.to_vec()),
                Some((first, rest)) if first == "CMD-SHELL" && rest.len() == 1 => HealthTest::Shell(rest[0].clone()),
                Some((first, _)) if first == "NONE" => return Ok(None),
                _ => return Err("healthcheck test must start with CMD or CMD-SHELL".into()),
            }
        }
        None => return Err("healthcheck needs a test".into()),
        _ => return Err("healthcheck test must be a string or a list".into()),
    };
    let text = match &test {
        HealthTest::Exec(v) => v.join(" "),
        HealthTest::Shell(s) => s.clone(),
    };
    if text.len() > 4096 || text.contains(['\n', '\r', '\0']) {
        return Err("healthcheck test must be one line".into());
    }
    let dur = |k: &str, d: u32| -> Result<u32, String> {
        match m.get(k) {
            None => Ok(d),
            Some(v) => as_str(v).and_then(|x| duration_secs(&x)).ok_or_else(|| format!("healthcheck {k} must be a duration like 30s")),
        }
    };
    let retries = match m.get("retries") {
        None => 3,
        Some(v) => v.as_u64().filter(|r| (1..=100).contains(r)).ok_or("healthcheck retries must be 1-100")? as u32,
    };
    Ok(Some(Health { test, interval_secs: dur("interval", 30)?.max(1), timeout_secs: dur("timeout", 30)?.max(1), retries, start_period_secs: dur("start_period", 0)? }))
}

fn environment(v: &Value,vars: &HashMap<String, String>) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    match v {
        Value::Mapping(m) => {
            for (k, val) in m {
                let k = key_name(k);
                let val = if val.is_null() { vars.get(&k).cloned().unwrap_or_default() } else { as_str(val).ok_or_else(|| format!("environment value of {k} must be text"))? };
                out.push((k, val));
            }
        }
        Value::Sequence(seq) => {
            for x in seq {
                let e = as_str(x).ok_or("environment entries must be NAME=value")?;
                match e.split_once('=') {
                    Some((k, val)) => out.push((k.to_string(), val.to_string())),
                    None => out.push((e.clone(), vars.get(&e).cloned().unwrap_or_default())),
                }
            }
        }
        Value::Null => {}
        _ => return Err("environment must be a mapping or a list".into()),
    }
    if out.len() > 200 {
        return Err("at most 200 environment variables".into());
    }
    for (k, val) in &out {
        env_key(k).map_err(|e| e.to_string())?;
        env_value(k, val).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

fn port_num(s: &str) -> Result<u16, String> {
    s.parse::<u16>().ok().filter(|p| *p > 0).ok_or_else(|| format!("'{}' is not a port number (ranges are not supported)", short(s)))
}

fn port(v: &Value) -> Result<Port, String> {
    let open = |spec: &str| format!("port '{spec}' would be reachable from the internet. Publish it on 127.0.0.1 only, like '127.0.0.1:{}' (the domain is served through Nginx)", spec.trim_start_matches("0.0.0.0:"));
    match v {
        Value::Mapping(m) => {
            for (k, _) in m {
                let k = key_name(k);
                if !matches!(k.as_str(), "target" | "published" | "host_ip" | "protocol" | "mode" | "name" | "app_protocol") {
                    return Err(format!("port option '{}' is not supported", short(&k)));
                }
            }
            let target = m.get("target").and_then(as_str).ok_or("a port needs a target")?;
            let published = m.get("published").and_then(as_str).ok_or("publish the port as 127.0.0.1:<port>:<target>; unpublished ports need no entry")?;
            let ip = m.get("host_ip").and_then(as_str).unwrap_or_default();
            if ip != "127.0.0.1" {
                return Err(open(&format!("{published}:{target}")));
            }
            let udp = match m.get("protocol").and_then(as_str).as_deref() {
                None | Some("tcp") => false,
                Some("udp") => true,
                Some(p) => return Err(format!("protocol '{}' is not supported", short(p))),
            };
            let host = port_num(&published)?;
            super::host_port(host).map_err(|e| e.to_string())?;
            Ok(Port { host, container: port_num(&target)?, udp })
        }
        other => {
            let spec = as_str(other).ok_or("ports must be strings like 127.0.0.1:8080:80")?;
            let (body, udp) = match spec.rsplit_once('/') {
                Some((b, "tcp")) => (b, false),
                Some((b, "udp")) => (b, true),
                Some((_, p)) => return Err(format!("protocol '{}' is not supported", short(p))),
                None => (spec.as_str(), false),
            };
            let parts: Vec<&str> = body.split(':').collect();
            match parts.as_slice() {
                ["127.0.0.1", h, t] => {
                    let host = port_num(h)?;
                    super::host_port(host).map_err(|e| e.to_string())?;
                    Ok(Port { host, container: port_num(t)?, udp })
                }
                [_] | [_, _] => Err(open(&spec)),
                [ip, _, _] if *ip != "127.0.0.1" => Err(open(&spec)),
                _ => Err(format!("port '{}' is not understood; write it as 127.0.0.1:<port>:<container port>", short(&spec))),
            }
        }
    }
}

enum MountKind {
    Bind(Mount),
    Tmpfs(String),
}

fn named_or_path(src: &str, volumes: &[String]) -> Result<String, String> {
    if src.starts_with('.') || src.contains('/') || src.starts_with('~') {
        if src.starts_with('/') {
            let why = if src.contains(".sock") || src.starts_with("/var/run") || src.starts_with("/run") {
                "mounts a socket of the server (a runtime socket gives full control of the server)"
            } else {
                "is a folder of the server; only folders inside the project's data folder may be mounted (write it as ./folder)"
            };
            return Err(format!("'{}' {why}", short(src)));
        }
        let p = data_path(src).map_err(|e| e.to_string())?;
        if p.split('/').next() == Some("volumes") {
            return Err("'./volumes' is reserved for named volumes; use another folder name".into());
        }
        Ok(p)
    } else {
        if !volumes.iter().any(|v| v == src) {
            return Err(format!("volume '{}' is not declared under the top-level 'volumes'", short(src)));
        }
        Ok(format!("volumes/{src}"))
    }
}

fn mount(v: &Value, volumes: &[String], svc: &str, anon: &mut u32) -> Result<MountKind, String> {
    match v {
        Value::Mapping(m) => {
            for (k, _) in m {
                let k = key_name(k);
                if !matches!(k.as_str(), "type" | "source" | "target" | "read_only" | "volume" | "bind" | "tmpfs" | "consistency") {
                    return Err(format!("volume option '{}' is not supported", short(&k)));
                }
            }
            if let Some(Value::Mapping(b)) = m.get("bind") {
                if b.keys().any(|k| key_name(k) != "create_host_path" && key_name(k) != "selinux") {
                    return Err("bind options (propagation) are not supported".into());
                }
            }
            let ty = m.get("type").and_then(as_str).unwrap_or_else(|| "volume".into());
            let target = m.get("target").and_then(as_str).ok_or("a volume needs a target")?;
            container_path(&target).map_err(|e| e.to_string())?;
            let ro = m.get("read_only").and_then(Value::as_bool).unwrap_or(false);
            match ty.as_str() {
                "tmpfs" => Ok(MountKind::Tmpfs(target)),
                "bind" | "volume" => {
                    let source = match m.get("source").and_then(as_str) {
                        Some(s) => named_or_path(&s, volumes)?,
                        None if ty == "volume" => {
                            *anon += 1;
                            format!("volumes/_{svc}_{anon}")
                        }
                        None => return Err("a bind mount needs a source".into()),
                    };
                    if ty == "bind" && source.starts_with("volumes/") {
                        return Err("a bind mount needs a path like ./folder".into());
                    }
                    Ok(MountKind::Bind(Mount { source, target, read_only: ro }))
                }
                other => Err(format!("volume type '{}' is not supported", short(other))),
            }
        }
        other => {
            let spec = as_str(other).ok_or("volumes must be strings like ./data:/path")?;
            let parts: Vec<&str> = spec.split(':').collect();
            let (src, target, mode) = match parts.as_slice() {
                [t] => (None, *t, ""),
                [s, t] => (Some(*s), *t, ""),
                [s, t, m] => (Some(*s), *t, *m),
                _ => return Err(format!("volume '{}' is not understood", short(&spec))),
            };
            container_path(target).map_err(|e| e.to_string())?;
            let mut ro = false;
            for opt in mode.split(',').filter(|o| !o.is_empty()) {
                match opt {
                    "ro" => ro = true,
                    "rw" | "z" | "Z" | "cached" | "delegated" | "consistent" | "nocopy" => {}
                    o => return Err(format!("volume option '{}' is not allowed", short(o))),
                }
            }
            let source = match src {
                Some(s) => named_or_path(s, volumes)?,
                None => {
                    *anon += 1;
                    format!("volumes/_{svc}_{anon}")
                }
            };
            Ok(MountKind::Bind(Mount { source, target: target.to_string(), read_only: ro }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn errs(y: &str) -> String {
        parse(y, "").unwrap_err().to_string()
    }

    #[test]
    fn a_normal_app_is_accepted() {
        let y = r#"
version: "3.8"
x-common: &common
  restart: unless-stopped
services:
  web:
    <<: *common
    image: ghcr.io/example/app:${TAG:-1.2.3}
    ports: ["127.0.0.1:18080:3000"]
    environment:
      DB_HOST: db
      SECRET: ${SECRET}
    volumes:
      - ./uploads:/app/uploads
      - appdata:/app/data:ro
    depends_on:
      db: { condition: service_healthy }
    command: node server.js --port "3000"
    mem_limit: 8g
    logging: { driver: json-file }
  db:
    image: postgres:16.4
    volumes: [pgdata:/var/lib/postgresql/data]
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U postgres"]
      interval: 10s
      timeout: 5s
      retries: 5
      start_period: 1m30s
volumes:
  appdata:
  pgdata: {}
"#;
        let p = parse(y, "SECRET=s3cr3t\n# comment\n").unwrap();
        assert_eq!(p.services.len(), 2);
        let web = &p.services[0];
        assert_eq!(web.image, "ghcr.io/example/app:1.2.3");
        assert_eq!(web.restart, Restart::Always);
        assert_eq!(web.ports, vec![Port { host: 18080, container: 3000, udp: false }]);
        assert!(web.env.contains(&("SECRET".into(), "s3cr3t".into())));
        assert_eq!(web.mounts[0], Mount { source: "uploads".into(), target: "/app/uploads".into(), read_only: false });
        assert_eq!(web.mounts[1], Mount { source: "volumes/appdata".into(), target: "/app/data".into(), read_only: true });
        assert_eq!(web.command.as_ref().unwrap(), &vec!["node".to_string(), "server.js".into(), "--port".into(), "3000".into()]);
        assert_eq!(web.depends_on, vec!["db".to_string()]);
        let h = p.services[1].health.as_ref().unwrap();
        assert_eq!(h.test, HealthTest::Shell("pg_isready -U postgres".into()));
        assert_eq!((h.interval_secs, h.timeout_secs, h.retries, h.start_period_secs), (10, 5, 5, 90));
    }

    #[test]
    fn dangerous_options_are_refused_with_reasons() {
        let cases = [
            ("privileged: true", "full control"),
            ("network_mode: host", "network"),
            ("pid: host", "process list"),
            ("ipc: host", "memory"),
            ("uts: host", "host name"),
            ("userns_mode: host", "user isolation"),
            ("devices: [/dev/sda:/dev/sda]", "hardware"),
            ("cap_add: [SYS_ADMIN]", "capabilities"),
            ("security_opt: [seccomp:unconfined]", "seccomp"),
            ("security_opt: [apparmor=unconfined]", "AppArmor"),
            ("volumes: [/var/run/docker.sock:/var/run/docker.sock]", "socket"),
            ("volumes: [/run/podman/podman.sock:/s]", "socket"),
            ("volumes: [/etc:/host-etc]", "folder of the server"),
            ("volumes: [/:/host]", "folder of the server"),
            ("volumes: [../../:/x]", "leaves"),
            ("volumes: [./a/../../x:/x]", "leaves"),
            ("volumes: [{type: bind, source: /home, target: /h}]", "folder of the server"),
            ("volumes: [./x:/proc/sys]", "not an allowed path"),
            ("ports: ['8080:80']", "internet"),
            ("ports: ['0.0.0.0:8080:80']", "internet"),
            ("ports: ['80']", "internet"),
            ("ports: [{target: 80, published: 8080}]", "internet"),
            ("ports: ['127.0.0.1:22:80']", "below 1024"),
            ("ports: ['127.0.0.1:3306:3306']", "used by the server"),
            ("sysctls: {net.ipv4.ip_forward: 1}", "kernel"),
            ("extra_hosts: ['host:host-gateway']", "server addresses"),
            ("cgroup_parent: /", "limits"),
            ("volumes_from: [other]", "another container"),
            ("build: https://github.com/x/y.git", "URL"),
            ("weird_key: 1", "not supported"),
        ];
        for (opt, want) in cases {
            let y = format!("services:\n  app:\n    image: alpine:3.20\n    {opt}\n");
            let e = errs(&y);
            assert!(e.contains(want), "{opt}: {e}");
            assert!(e.contains("service 'app'"), "{opt}: {e}");
        }
    }

    #[test]
    fn harmless_values_of_risky_keys_pass() {
        let y = "services:\n  app:\n    image: alpine:3.20\n    privileged: false\n    network_mode: bridge\n    cap_add: []\n    security_opt: [no-new-privileges:true]\n    cap_drop: [ALL]\n";
        let p = parse(y, "").unwrap();
        assert_eq!(p.services[0].cap_drop, vec!["ALL".to_string()]);
    }

    #[test]
    fn top_level_rules() {
        assert!(errs("services:\n  a:\n    image: x:1\nvolumes:\n  v:\n    driver: nfs\n").contains("plain volumes"));
        assert!(errs("services:\n  a:\n    image: x:1\nvolumes:\n  v:\n    external: true\n").contains("plain volumes"));
        assert!(errs("services:\n  a:\n    image: x:1\nnetworks:\n  n:\n    driver: macvlan\n").contains("plain networks"));
        assert!(errs("services:\n  a:\n    image: x:1\nsecrets:\n  s: {}\n").contains("not supported"));
        assert!(errs("services:\n  a:\n    image: x:1\n    volumes: [undeclared:/x]\n").contains("not declared"));
        assert!(errs("services:\n  a:\n    image: x:1\n    depends_on: [ghost]\n").contains("not a service"));
        assert!(errs("services:\n  a:\n    image: x:1\n    depends_on: { b: { condition: maybe } }\n  b:\n    image: x:1\n").contains("not supported"));
        let p = parse("services:\n  a:\n    image: x:1\n    depends_on:\n      b: { condition: service_healthy }\n      c: { condition: service_completed_successfully }\n      d: { condition: service_started }\n  b:\n    image: x:1\n  c:\n    image: x:1\n  d:\n    image: x:1\n", "").unwrap();
        assert_eq!((p.services[0].after_healthy.clone(), p.services[0].after_completed.clone()), (vec!["b".to_string()], vec!["c".to_string()]));
        assert_eq!(p.services[0].depends_on.len(), 3);
        assert!(errs("services:\n  Bad_Name:\n    image: x:1\n").contains("lowercase"));
        assert!(errs("services:\n  a: {}\n").contains("needs an image"));
        assert!(errs("services:\n  a:\n    image: '--privileged'\n").contains("not a valid image"));
        assert!(errs("services:\n  a:\n    image: x:1\n    ports: ['127.0.0.1:9000:80']\n  b:\n    image: x:1\n    ports: ['127.0.0.1:9000:81']\n").contains("published twice"));
        assert!(errs("not: [valid").contains("not valid YAML"));
        assert!(errs("- a\n- b\n").contains("mapping"));
        assert!(errs(&"x".repeat(40_000)).contains("larger"));
    }

    #[test]
    fn line_breaks_cannot_reach_unit_files() {
        // a string command is split into words like compose does
        let y = "services:\n  a:\n    image: x:1\n    command: |\n      echo hi\n      echo there\n";
        assert_eq!(parse(y, "").unwrap().services[0].command.as_ref().unwrap().len(), 4);
        let y = "services:\n  a:\n    image: x:1\n    command: [\"sh\", \"-c\", \"echo hi\\necho there\"]\n";
        assert!(errs(y).contains("one line"));
        let y = "services:\n  a:\n    image: x:1\n    environment:\n      K: \"a\\nb\"\n";
        assert!(errs(y).contains("one line"));
        assert!(parse_env("A=1\nB=x\ny\n").is_err());
    }

    #[test]
    fn interpolation() {
        let v: HashMap<String, String> = [("A".to_string(), "1".to_string()), ("E".to_string(), String::new())].into();
        assert_eq!(interpolate("x${A}y$A-$$A", &v).unwrap(), "x1y1-$A");
        assert_eq!(interpolate("${B:-def}${E:-e}${E-f}", &v).unwrap(), "defe");
        assert!(interpolate("${B:?need it}", &v).unwrap_err().contains("need it"));
        assert!(interpolate("${A", &v).is_err());
        assert_eq!(interpolate("100$", &v).unwrap(), "100$");
    }

    #[test]
    fn helpers() {
        assert_eq!(duration_secs("1m30s"), Some(90));
        assert_eq!(duration_secs("500ms"), Some(1));
        assert_eq!(duration_secs("2h"), Some(7200));
        assert_eq!(duration_secs("15"), Some(15));
        assert_eq!(duration_secs("abc"), None);
        assert_eq!(shell_words(r#"sh -c "echo 'a b' \"q\"" x\ y"#).unwrap(), vec!["sh", "-c", "echo 'a b' \"q\"", "x y"]);
        assert!(shell_words("a 'b").is_err());
        assert_eq!(size_mb("1g"), Some(1024));
        assert_eq!(size_mb("256mb"), Some(256));
    }

    #[test]
    fn yaml_bombs_are_bounded() {
        // billion laughs: the parser refuses excessive alias expansion
        let mut y = String::from("a: &a [\"x\",\"x\",\"x\",\"x\",\"x\",\"x\",\"x\",\"x\",\"x\"]\n");
        for i in 0..9 {
            let prev = if i == 0 { "a".to_string() } else { format!("l{}", i - 1) };
            y += &format!("l{i}: &l{i} [*{prev},*{prev},*{prev},*{prev},*{prev},*{prev},*{prev},*{prev},*{prev}]\n");
        }
        y += "services:\n  a:\n    image: x:1\n";
        assert!(parse(&y, "").is_err());
    }
}
