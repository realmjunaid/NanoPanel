//! Container projects (Compose apps and AI agents): apply a definition,
//! the Up/Down/Restart/Pull/Rebuild buttons, live status and logs.
//!
//! The web panel sends a `SiteSpec` (kind Compose or Agent) plus the
//! compose.yml/.env text or the agent's secrets. Everything is checked
//! again here, turned into a `Plan`, rendered to Quadlet units with the
//! limits and hardening the owner cannot remove, and written to root-owned
//! places. The project's sources are kept root-only (0600) below
//! /etc/nanopanel/containers/<name>/ so the units can be rendered again
//! (Up/Down, HTTPS on) without the panel sending secrets again.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use nanopanel_core::container::{self, agents, compose, quadlet, ContainerAction, ContainerMode, Plan, ProjectStatus, ServiceStatus};
use nanopanel_core::site::{self, SiteKind, SiteSpec};
use nanopanel_runtime::{ContainerRuntime, ProjectUser, UnitFile};

use crate::containers::{self, HostExec};
use crate::host::{Host, Input, Prog};
use crate::sites::{self, write_atomic, Paths, R};

const COMPOSE_FILE: &str = "compose.yml";
const ENV_FILE: &str = "compose.env";
const SECRETS_FILE: &str = "secrets.json";

/// Root-only folder with a project's sources.
pub fn sources_dir(paths: &Paths, name: &str) -> PathBuf {
    paths.etc.join("nanopanel/containers").join(name)
}

/// The htpasswd file guarding an agent's dashboard.
pub fn auth_file(paths: &Paths, name: &str) -> PathBuf {
    paths.etc.join("nginx/nanopanel-auth").join(format!("{name}.htpasswd"))
}

/// What a project is built from.
#[derive(Debug, Clone, Default)]
pub struct Sources {
    pub compose: String,
    pub env: String,
    pub secrets: Vec<(String, String)>,
}

fn read_opt(p: &Path) -> R<String> {
    match fs::symlink_metadata(p) {
        Ok(m) if m.file_type().is_symlink() || !m.is_file() => Err(format!("{} is not a regular file", p.display())),
        Ok(_) => fs::read_to_string(p).map_err(|e| format!("read {}: {e}", p.display())),
        Err(_) => Ok(String::new()),
    }
}

pub fn load_sources(paths: &Paths, name: &str) -> R<Sources> {
    let d = sources_dir(paths, name);
    let secrets = read_opt(&d.join(SECRETS_FILE))?;
    Ok(Sources {
        compose: read_opt(&d.join(COMPOSE_FILE))?,
        env: read_opt(&d.join(ENV_FILE))?,
        secrets: if secrets.is_empty() { Vec::new() } else { serde_json::from_str(&secrets).map_err(|e| format!("secrets file: {e}"))? },
    })
}

fn save_sources(paths: &Paths, name: &str, src: &Sources) -> R<()> {
    let d = sources_dir(paths, name);
    if let Some(parent) = d.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }
    if let Ok(m) = fs::symlink_metadata(&d) {
        if m.file_type().is_symlink() || !m.is_dir() {
            return Err(format!("{} is not a folder", d.display()));
        }
    }
    fs::create_dir_all(&d).map_err(|e| format!("create {}: {e}", d.display()))?;
    fs::set_permissions(&d, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    write_atomic(&d.join(COMPOSE_FILE), &src.compose, 0o600)?;
    write_atomic(&d.join(ENV_FILE), &src.env, 0o600)?;
    write_atomic(&d.join(SECRETS_FILE), &serde_json::to_string(&src.secrets).unwrap(), 0o600)?;
    Ok(())
}

fn container_spec(spec: &SiteSpec) -> R<&container::ContainerSpec> {
    if !spec.kind.is_container() {
        return Err(format!("{} is not a container project", spec.name));
    }
    spec.container.as_ref().ok_or_else(|| "container settings are missing".into())
}

/// The checked plan of a project.
pub fn plan_for(spec: &SiteSpec, src: &Sources) -> R<Plan> {
    let c = container_spec(spec)?;
    let plan = match &c.mode {
        ContainerMode::Compose => compose::parse_for(&src.compose, &src.env, &compose::panel_vars(spec.primary(), spec.ssl)).map_err(|e| e.to_string())?,
        ContainerMode::Agent { template, settings } => agents::plan(
            *template,
            &agents::AgentCtx { domain: if spec.domains.is_empty() { "localhost" } else { spec.primary() }, https: spec.ssl, port: c.port, settings, secrets: &src.secrets },
        )
        .map_err(|e| e.to_string())?,
    };
    if plan.services.is_empty() {
        return Err("the project has no services".into());
    }
    if !plan.host_ports().contains(&c.port) {
        return Err(format!(
            "no service publishes port {} (as \"127.0.0.1:{}:<container port>\"); the domain is proxied to it",
            c.port, c.port
        ));
    }
    Ok(plan)
}

/// Host ports a project uses (its plan's, or at least its main port).
fn ports_of(paths: &Paths, spec: &SiteSpec) -> Vec<u16> {
    if let Some(app) = &spec.app {
        return vec![app.port_a, app.port_b];
    }
    let Some(c) = &spec.container else { return Vec::new() };
    let mut v = load_sources(paths, &spec.name).ok().and_then(|s| plan_for(spec, &s).ok()).map(|p| p.host_ports()).unwrap_or_default();
    if !v.contains(&c.port) {
        v.push(c.port);
    }
    v
}

fn check_ports(paths: &Paths, spec: &SiteSpec, plan: &Plan, all: &[SiteSpec], previous: Option<&SiteSpec>) -> R<()> {
    let ours_before = previous.map(|p| ports_of(paths, p)).unwrap_or_default();
    let tcp = fs::read_to_string(paths.proc_net.join("tcp")).unwrap_or_default() + &fs::read_to_string(paths.proc_net.join("tcp6")).unwrap_or_default();
    let mut seen = Vec::new();
    for p in plan.host_ports() {
        container::host_port(p).map_err(|e| e.to_string())?;
        if seen.contains(&p) {
            return Err(format!("port {p} is published twice"));
        }
        seen.push(p);
        for other in all.iter().filter(|o| o.name != spec.name) {
            if ports_of(paths, other).contains(&p) {
                return Err(format!("port {p} is already used by project {}", other.name));
            }
        }
        if !ours_before.contains(&p) && sites::listens_on(&tcp, p) {
            return Err(format!("port {p} is already in use on this server; pick another"));
        }
    }
    Ok(())
}

fn dashboard_password(p: &str) -> R<()> {
    if p.chars().count() < 10 || p.len() > 128 || p.chars().any(|c| c.is_control()) {
        return Err("the dashboard password must be 10-128 characters, one line".into());
    }
    Ok(())
}

fn write_htpasswd(host: &dyn Host, paths: &Paths, name: &str, password: &str) -> R<()> {
    dashboard_password(password)?;
    // the password goes on stdin, never on the command line
    let o = host.run_io(Prog::Openssl, &["passwd", "-6", "-stdin"], Input::Text(&format!("{password}\n")), None).map_err(|e| format!("openssl: {e}"))?;
    let hash = o.stdout.trim();
    if !o.ok || !hash.starts_with("$6$") || hash.contains(':') || hash.contains('\n') {
        return Err("could not hash the dashboard password".into());
    }
    let f = auth_file(paths, name);
    if let Some(d) = f.parent() {
        fs::create_dir_all(d).map_err(|e| format!("create {}: {e}", d.display()))?;
        let _ = fs::set_permissions(d, fs::Permissions::from_mode(0o755));
    }
    write_atomic(&f, &format!("admin:{hash}\n"), 0o640)?;
    // Nginx workers (www-data) read it; nobody else
    let gid = host.group_gid("www-data").unwrap_or(0);
    host.chown(&f, 0, gid).map_err(|e| format!("chown: {e}"))?;
    Ok(())
}

/// Render the units for the current spec and write them with the env
/// files and data folders. Does not start anything.
fn render_and_write(host: &dyn Host, paths: &Paths, spec: &SiteSpec, plan: &Plan, user: &ProjectUser) -> R<()> {
    let c = container_spec(spec)?;
    let limits = spec.limits();
    let home = paths.home(&spec.name).to_string_lossy().into_owned();
    let ctx = quadlet::Ctx { project: &spec.name, home: &home, limits: &limits, enabled: c.running };
    let r = quadlet::render(plan, &ctx);
    containers::write_env_and_dirs(host, paths, &spec.name, &r)?;
    let exec = HostExec { host, paths };
    let units: Vec<UnitFile> = r.units.into_iter().map(|(name, content)| UnitFile { name, content }).collect();
    let rt = containers::runtime(&exec);
    // A Hermes project made by an older panel ran gateway and dashboard as two
    // containers. They share the data folder with the single container that
    // replaces them, so stop them before their units are removed.
    if matches!(&c.mode, ContainerMode::Agent { template: container::AgentTemplate::Hermes, .. }) {
        let old: Vec<String> = agents::HERMES_LEGACY_SERVICES.iter().map(|s| s.to_string()).collect();
        let _ = rt.stop(user, &old);
    }
    rt.create(user, &units)
}

/// Create or update a container project. Nothing is started here: the
/// panel presses Up afterwards (pulling images can take minutes).
pub fn apply(
    host: &dyn Host,
    paths: &Paths,
    spec: &SiteSpec,
    compose_text: Option<&str>,
    env_text: Option<&str>,
    secrets: &[(String, String)],
    password: Option<&str>,
) -> R<String> {
    spec.validate().map_err(|e| e.to_string())?;
    let c = container_spec(spec)?.clone();
    if !containers::status(host, paths).installed {
        return Err("Podman is not installed yet. Install it from the New project page first.".into());
    }
    let all = sites::load_specs(paths);
    let previous = all.iter().find(|s| s.name == spec.name).cloned();
    if let Some(p) = &previous {
        if p.kind != spec.kind {
            return Err("the project type cannot be changed".into());
        }
        if let (Some(ContainerMode::Agent { template: a, .. }), ContainerMode::Agent { template: b, .. }) = (p.container.as_ref().map(|c| &c.mode), &c.mode) {
            if a != b {
                return Err("the agent type cannot be changed; create a new project".into());
            }
        }
    }
    for other in all.iter().filter(|s| s.name != spec.name) {
        for h in spec.all_hosts() {
            if other.all_hosts().contains(&h) {
                return Err(format!("{h} is already used by project {}", other.name));
            }
        }
    }
    // keep what the panel did not send
    let old = load_sources(paths, &spec.name).unwrap_or_default();
    let mut src = Sources { compose: compose_text.map(String::from).unwrap_or(old.compose), env: env_text.map(String::from).unwrap_or(old.env), secrets: old.secrets };
    if let ContainerMode::Agent { template, .. } = &c.mode {
        // a secret sent empty clears it; one not sent is kept
        for (k, v) in secrets {
            src.secrets.retain(|(o, _)| o != k);
            src.secrets.push((k.clone(), v.clone()));
        }
        src.secrets.retain(|(_, v)| !v.is_empty());
        // an agent with its own dashboard sign-in uses the same password
        if let (Some(p), Some(k)) = (password, agents::login_password_env(*template)) {
            src.secrets.retain(|(o, _)| o != k);
            src.secrets.push((k.to_string(), p.to_string()));
        }
        agents::check_secrets(*template, &src.secrets).map_err(|e| e.to_string())?;
        if password.is_none() && !auth_file(paths, &spec.name).exists() {
            return Err("set a dashboard password".into());
        }
    } else if !secrets.is_empty() || password.is_some() {
        return Err("compose apps take their settings from .env".into());
    }
    let plan = plan_for(spec, &src)?;
    check_ports(paths, spec, &plan, &all, previous.as_ref())?;
    if let Some(p) = password {
        dashboard_password(p)?;
    }

    // the running flag belongs to the agent (Up/Down), not to the caller
    let mut spec = spec.clone();
    if let Some(sc) = spec.container.as_mut() {
        sc.running = previous.as_ref().and_then(|p| p.container.as_ref()).map(|p| p.running).unwrap_or(false);
    }
    let spec = &spec;
    let user = containers::provision(host, paths, &spec.name, &spec.limits())?;
    save_sources(paths, &spec.name, &src)?;
    render_and_write(host, paths, spec, &plan, &user)?;
    // fail closed: no firewall, no project
    if let Err(e) = crate::netguard::apply(host, paths) {
        let exec = HostExec { host, paths };
        let _ = containers::runtime(&exec).stop(&user, &plan.service_names());
        return Err(format!("the outbound firewall could not be loaded, so the project was stopped: {e}"));
    }
    if let Some(p) = password {
        write_htpasswd(host, paths, &spec.name, p)?;
    }
    crate::system::write_logrotate(paths, &spec.name, &paths.home(&spec.name), &spec.linux_user()).ok();
    sites::ensure_common_nginx_pub(paths)?;
    sites::apply_nginx_for(host, paths, spec)?;
    sites::save_spec(paths, spec)?;
    Ok(format!("Project {} is configured with {} container(s).", spec.name, plan.services.len()))
}

/// Re-render the units after a change that affects them (HTTPS turned on:
/// n8n builds its links from it). Called from `sites::apply_site`.
pub fn refresh(host: &dyn Host, paths: &Paths, spec: &SiteSpec) -> R<()> {
    let src = load_sources(paths, &spec.name)?;
    let plan = plan_for(spec, &src)?;
    let user = containers::user_of(host, &spec.name)?;
    render_and_write(host, paths, spec, &plan, &user)?;
    if spec.container.as_ref().map(|c| c.running).unwrap_or(false) {
        let exec = HostExec { host, paths };
        containers::runtime(&exec).restart(&user, &plan.service_names())?;
    }
    Ok(())
}

fn load(paths: &Paths, name: &str) -> R<SiteSpec> {
    site::site_name(name).map_err(|e| e.to_string())?;
    let spec = sites::load_specs(paths).into_iter().find(|s| s.name == name).ok_or("project not found")?;
    container_spec(&spec)?;
    Ok(spec)
}

fn image_present(exec: &HostExec, user: &ProjectUser, image: &str) -> bool {
    use nanopanel_runtime::Exec;
    exec.user_run(user, &[nanopanel_runtime::PODMAN, "image", "exists", image], 60).map(|o| o.ok).unwrap_or(false)
}

/// Pull (or build) the images a plan needs. `force` downloads again.
fn fetch_images(host: &dyn Host, paths: &Paths, spec: &SiteSpec, plan: &Plan, user: &ProjectUser, force: bool) -> R<Vec<String>> {
    let exec = HostExec { host, paths };
    let rt = containers::runtime(&exec);
    let mut done = Vec::new();
    for s in &plan.services {
        if let Some(b) = &s.build {
            let tag = quadlet::build_tag(&spec.name, &s.name);
            if force || !image_present(&exec, user, &tag) {
                let data = paths.home(&spec.name).join(container::DATA_DIR);
                let ctx_dir = if b.context.is_empty() { data } else { data.join(&b.context) };
                if fs::symlink_metadata(&ctx_dir).map(|m| m.file_type().is_symlink() || !m.is_dir()).unwrap_or(true) {
                    return Err(format!("the build folder of {} ({}) does not exist; upload it to the data folder first", s.name, b.context));
                }
                rt.build(user, &ctx_dir, b.dockerfile.as_deref(), &tag)?;
                done.push(format!("built {}", s.name));
            }
        } else if (force || !image_present(&exec, user, &s.image)) && !done.contains(&s.image) {
            rt.pull(user, &s.image)?;
            done.push(s.image.clone());
        }
    }
    Ok(done)
}

fn set_running(paths: &Paths, spec: &mut SiteSpec, running: bool) -> R<()> {
    if let Some(c) = spec.container.as_mut() {
        c.running = running;
    }
    sites::save_spec(paths, spec)
}

/// Up / Down / Restart / Pull / Rebuild.
pub fn control(host: &dyn Host, paths: &Paths, name: &str, action: ContainerAction) -> R<String> {
    let mut spec = load(paths, name)?;
    let src = load_sources(paths, name)?;
    let plan = plan_for(&spec, &src)?;
    let user = containers::user_of(host, name)?;
    let services = plan.service_names();
    let exec = HostExec { host, paths };
    let rt = containers::runtime(&exec);
    let running = spec.container.as_ref().map(|c| c.running).unwrap_or(false);
    match action {
        ContainerAction::Up => {
            fetch_images(host, paths, &spec, &plan, &user, false)?;
            set_running(paths, &mut spec, true)?;
            render_and_write(host, paths, &spec, &plan, &user)?;
            crate::netguard::apply(host, paths)?;
            rt.start(&user, &services)?;
            Ok(format!("{name} is starting ({} container(s)). It also starts after a reboot.", services.len()))
        }
        ContainerAction::Down => {
            rt.stop(&user, &services)?;
            set_running(paths, &mut spec, false)?;
            render_and_write(host, paths, &spec, &plan, &user)?;
            Ok(format!("{name} is stopped and will not start at boot."))
        }
        ContainerAction::Restart => {
            if !running {
                return Err("the project is down; press Up".into());
            }
            rt.restart(&user, &services)?;
            Ok(format!("{name} restarted."))
        }
        ContainerAction::Pull => {
            let got = fetch_images(host, paths, &spec, &plan, &user, true)?;
            if running {
                rt.restart(&user, &services)?;
            }
            Ok(format!("Downloaded {} image(s){}.", got.len(), if running { " and restarted" } else { "" }))
        }
        ContainerAction::Rebuild => {
            if !plan.services.iter().any(|s| s.build.is_some()) {
                return Err("no service has a build folder; use Pull to update images".into());
            }
            let builds = Plan { services: plan.services.iter().filter(|s| s.build.is_some()).cloned().collect(), hardened: plan.hardened };
            fetch_images(host, paths, &spec, &builds, &user, true)?;
            if running {
                rt.restart(&user, &services)?;
            }
            Ok(format!("Rebuilt {} service(s){}.", builds.services.len(), if running { " and restarted" } else { "" }))
        }
        ContainerAction::Update => update(host, paths, &spec, &plan, &user),
    }
}

fn image_id(exec: &HostExec, user: &ProjectUser, image: &str) -> String {
    use nanopanel_runtime::Exec;
    exec.user_run(user, &[nanopanel_runtime::PODMAN, "image", "inspect", "--format", "{{.Id}}", image], 60)
        .ok()
        .filter(|o| o.ok)
        .map(|o| o.stdout.trim().to_string())
        .unwrap_or_default()
}

/// Every service active (and healthy, when it has a health check) and the
/// domain's port answering, seen twice 5 seconds apart (no crash loop).
fn healthy(host: &dyn Host, paths: &Paths, spec: &SiteSpec, plan: &Plan, user: &ProjectUser, wait: Duration) -> Result<(), String> {
    let exec = HostExec { host, paths };
    let rt = containers::runtime(&exec);
    let port = spec.container.as_ref().map(|c| c.port).unwrap_or(0);
    let deadline = std::time::Instant::now() + wait;
    let mut good = 0;
    let mut last = String::from("not checked yet");
    while std::time::Instant::now() < deadline {
        let bad = plan.services.iter().find_map(|s| {
            let props = unit_props(&exec, user, &s.name);
            let state = props.iter().find(|(k, _)| k == "ActiveState").map(|(_, v)| v.as_str()).unwrap_or("");
            if state != "active" {
                return Some(format!("{} is {}", s.name, if state.is_empty() { "unknown" } else { state }));
            }
            let h = rt.inspect(user, &s.name).map(|i| i.health).unwrap_or_default();
            (h == "unhealthy" || h == "starting").then(|| format!("{} is {h}", s.name))
        });
        let bad = bad.or_else(|| {
            (port > 0 && std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(2)).is_err()).then(|| format!("nothing answers on port {port}"))
        });
        match bad {
            None => {
                good += 1;
                if good >= 2 {
                    return Ok(());
                }
            }
            Some(b) => {
                good = 0;
                last = b;
            }
        }
        std::thread::sleep(Duration::from_secs(5));
    }
    Err(last)
}

/// Update: a backup first, then new images; when the project does not come
/// back healthy, the previous images and the backup are put back.
fn update(host: &dyn Host, paths: &Paths, spec: &SiteSpec, plan: &Plan, user: &ProjectUser) -> R<String> {
    if !spec.container.as_ref().is_some_and(|c| c.running) {
        return Err("the project is down; press Up first".into());
    }
    let exec = HostExec { host, paths };
    let rt = containers::runtime(&exec);
    let mut images: Vec<String> = plan.services.iter().filter(|s| s.build.is_none()).map(|s| s.image.clone()).collect();
    images.dedup();
    let before: Vec<(String, String)> = images.iter().map(|i| (i.clone(), image_id(&exec, user, i))).collect();
    let backup = {
        let _paused = pause(host, paths, spec);
        crate::sites::create_backup(host, paths, &spec.name, nanopanel_core::site::BackupReason::PreChange)?
    };
    for i in &images {
        rt.pull(user, i).map_err(|e| format!("downloading {i} failed, nothing was changed: {e}"))?;
    }
    let changed: Vec<&str> = before.iter().filter(|(i, id)| image_id(&exec, user, i) != *id).map(|(i, _)| i.as_str()).collect();
    if changed.is_empty() {
        return Ok(format!("{} is up to date (backup {} was made).", spec.name, backup.file));
    }
    rt.restart(user, &plan.service_names())?;
    let wait = Duration::from_secs(if spec.kind == SiteKind::Agent { 300 } else { 180 });
    match healthy(host, paths, spec, plan, user, wait) {
        Ok(()) => Ok(format!("Updated {} ({}). Backup {} was made first.", spec.name, changed.join(", "), backup.file)),
        Err(why) => {
            for (i, id) in &before {
                if !id.is_empty() {
                    use nanopanel_runtime::Exec;
                    let _ = exec.user_run(user, &[nanopanel_runtime::PODMAN, "tag", id, i], 60);
                }
            }
            let restored = crate::sites::restore_backup(host, paths, &spec.name, &backup.file);
            match restored {
                Ok(_) => Err(format!("the new version did not start ({why}); the previous version and its data were put back from {}", backup.file)),
                Err(e) => Err(format!("the new version did not start ({why}) and putting back {} failed: {e}", backup.file)),
            }
        }
    }
}

fn read_num(p: &Path) -> u64 {
    fs::read_to_string(p).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0)
}

/// Memory a cgroup really uses: memory.current minus the page cache the
/// kernel can drop at once (inactive_file), the same number Monitoring shows.
fn used_memory(dir: &Path) -> u64 {
    read_num(&dir.join("memory.current")).saturating_sub(read_key(&dir.join("memory.stat"), "inactive_file"))
}

fn read_key(p: &Path, key: &str) -> u64 {
    fs::read_to_string(p)
        .ok()
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix(key).and_then(|v| v.strip_prefix(' ')).and_then(|v| v.trim().parse().ok())))
        .unwrap_or(0)
}

/// The cgroup of a service, and of its container payload (where Podman
/// puts the container's own limits with `--cgroups=split`).
fn service_cgroups(paths: &Paths, uid: u32, svc: &str) -> (PathBuf, Option<PathBuf>) {
    let dir = paths.cgroup_fs.join(format!("user.slice/user-{uid}.slice/user@{uid}.service/app.slice/np-{svc}.service"));
    let payload = fs::read_dir(&dir).ok().and_then(|rd| rd.flatten().map(|e| e.path()).find(|p| p.file_name().map(|n| n.to_string_lossy().starts_with("libpod-payload-")).unwrap_or(false)));
    (dir, payload)
}

/// systemctl show values for one unit.
fn unit_props(exec: &HostExec, user: &ProjectUser, svc: &str) -> Vec<(String, String)> {
    use nanopanel_runtime::Exec;
    let unit = format!("np-{svc}.service");
    exec.user_systemctl(user, &["show", &unit, "--property=ActiveState,SubState,NRestarts"])
        .map(|o| o.stdout.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect())
        .unwrap_or_default()
}

fn dir_size(p: &Path, depth: u32) -> u64 {
    let Ok(rd) = fs::read_dir(p) else { return 0 };
    let mut n = 0;
    for e in rd.flatten() {
        let Ok(m) = fs::symlink_metadata(e.path()) else { continue };
        if m.is_dir() && depth < 64 {
            n += dir_size(&e.path(), depth + 1);
        } else if m.is_file() {
            n += m.len();
        }
    }
    n
}

pub fn status(host: &dyn Host, paths: &Paths, name: &str) -> R<ProjectStatus> {
    let spec = load(paths, name)?;
    let plan = plan_for(&spec, &load_sources(paths, name)?)?;
    let user = containers::user_of(host, name)?;
    let exec = HostExec { host, paths };
    let rt = containers::runtime(&exec);
    let mut out = ProjectStatus { running: spec.container.as_ref().map(|c| c.running).unwrap_or(false), services: Vec::new(), disk_bytes: 0 };
    let usage = |s: &str| -> u64 {
        let (dir, _) = service_cgroups(paths, user.uid, s);
        read_key(&dir.join("cpu.stat"), "usage_usec")
    };
    let before: Vec<u64> = plan.services.iter().map(|s| usage(&s.name)).collect();
    let t0 = std::time::Instant::now();
    std::thread::sleep(Duration::from_millis(500));
    for (i, s) in plan.services.iter().enumerate() {
        let props = unit_props(&exec, &user, &s.name);
        let get = |k: &str| props.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone()).unwrap_or_default();
        let (dir, payload) = service_cgroups(paths, user.uid, &s.name);
        let lim = payload.clone().unwrap_or_else(|| dir.clone());
        let elapsed = t0.elapsed().as_micros().max(1) as f64;
        let used = usage(&s.name).saturating_sub(before[i]) as f64;
        let mem_max = fs::read_to_string(lim.join("memory.max")).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0);
        let pids_max = fs::read_to_string(lim.join("pids.max")).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0);
        let cpu_limit = fs::read_to_string(lim.join("cpu.max"))
            .ok()
            .and_then(|t| {
                let mut w = t.split_whitespace();
                let q: u64 = w.next()?.parse().ok()?;
                let p: u64 = w.next()?.parse().ok()?;
                Some((q * 100 / p.max(1)) as u32)
            })
            .unwrap_or(0);
        let state = get("ActiveState");
        let health = if state == "active" { rt.inspect(&user, &s.name).map(|i| i.health).unwrap_or_default() } else { String::new() };
        out.services.push(ServiceStatus {
            name: s.name.clone(),
            state,
            sub: get("SubState"),
            health,
            restarts: get("NRestarts").parse().unwrap_or(0),
            memory_bytes: used_memory(&dir),
            memory_limit_bytes: mem_max,
            cpu_percent: (used / elapsed * 1000.0).round() / 10.0,
            cpu_limit_percent: cpu_limit,
            pids: read_num(&dir.join("pids.current")),
            pids_limit: pids_max,
            oom_kills: read_key(&lim.join("memory.events"), "oom_kill"),
            cpu_throttled_usec: read_key(&lim.join("cpu.stat"), "throttled_usec"),
        });
    }
    out.disk_bytes = dir_size(&paths.home(name).join(container::DATA_DIR), 0);
    Ok(out)
}

/// Monitoring numbers of a container project, added to its sample: all its
/// containers together (the user's app.slice); service states only while
/// the project should be running.
pub fn sample_into(host: &dyn Host, paths: &Paths, spec: &SiteSpec, s: &mut nanopanel_core::protocol::SiteSample) {
    use nanopanel_core::protocol::ServiceState;
    let Ok(user) = containers::user_of(host, &spec.name) else { return };
    let slice = paths.cgroup_fs.join(format!("user.slice/user-{0}.slice/user@{0}.service/app.slice", user.uid));
    s.memory_bytes = used_memory(&slice);
    s.tasks = read_num(&slice.join("pids.current"));
    s.cpu_usec = read_key(&slice.join("cpu.stat"), "usage_usec");
    let Some(plan) = load_sources(paths, &spec.name).ok().and_then(|src| plan_for(spec, &src).ok()) else { return };
    let running = spec.container.as_ref().is_some_and(|c| c.running);
    let exec = HostExec { host, paths };
    let mut state: Option<ServiceState> = None;
    for svc in &plan.services {
        let (dir, payload) = service_cgroups(paths, user.uid, &svc.name);
        let lim = payload.unwrap_or(dir);
        s.oom_kills += read_key(&lim.join("memory.events"), "oom_kill");
        s.cpu_periods += read_key(&lim.join("cpu.stat"), "nr_periods");
        s.cpu_throttled += read_key(&lim.join("cpu.stat"), "nr_throttled");
        if !running {
            continue;
        }
        let props = unit_props(&exec, &user, &svc.name);
        let get = |k: &str| props.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str()).unwrap_or("");
        s.restarts += get("NRestarts").parse::<u64>().unwrap_or(0);
        let st = match get("ActiveState") {
            "active" | "reloading" => ServiceState::Active,
            "activating" => ServiceState::Activating,
            "failed" => ServiceState::Failed,
            "inactive" | "deactivating" => ServiceState::Inactive,
            _ => ServiceState::Unknown,
        };
        // the worst state of all services is the project's state
        let rank = |x: ServiceState| match x {
            ServiceState::Failed => 4,
            ServiceState::Inactive => 3,
            ServiceState::Unknown => 2,
            ServiceState::Activating => 1,
            _ => 0,
        };
        if state.is_none_or(|cur| rank(st) > rank(cur)) {
            state = Some(st);
        }
    }
    s.app_state = state;
}

/// Last lines of one service: the container's own output and systemd's
/// messages about starting it (image pull errors, crashes).
pub fn logs(host: &dyn Host, paths: &Paths, name: &str, service: &str, lines: u32) -> R<String> {
    let spec = load(paths, name)?;
    let plan = plan_for(&spec, &load_sources(paths, name)?)?;
    if !plan.services.iter().any(|s| s.name == service) {
        return Err(format!("{name} has no service {service}"));
    }
    let user = containers::user_of(host, name)?;
    let uid = format!("_UID={}", user.uid);
    let cname = format!("CONTAINER_NAME={service}");
    let unit = format!("_SYSTEMD_USER_UNIT=np-{service}.service");
    let n = lines.clamp(10, 5000).to_string();
    let o = host
        .run(Prog::Journalctl, &["--no-pager", "-o", "short-iso", "-n", &n, &uid, &cname, "+", &uid, &unit])
        .map_err(|e| format!("journalctl: {e}"))?;
    if !o.ok {
        return Err(format!("could not read the logs: {}", o.stderr.lines().next().unwrap_or("")));
    }
    let t = o.stdout.trim_end();
    Ok(if t.is_empty() || t == "-- No entries --" { "No log lines yet.".into() } else { t.to_string() })
}

/// Stop every container of a project (best effort).
pub fn stop_all(host: &dyn Host, paths: &Paths, spec: &SiteSpec) {
    let services = load_sources(paths, &spec.name).ok().and_then(|s| plan_for(spec, &s).ok()).map(|p| p.service_names()).unwrap_or_default();
    if let (Ok(user), false) = (containers::user_of(host, &spec.name), services.is_empty()) {
        let exec = HostExec { host, paths };
        let _ = containers::runtime(&exec).stop(&user, &services);
    }
}

/// A running project stopped for a consistent copy of its files (SQLite
/// and other databases are not copied mid-write); started again on drop.
pub struct Paused<'a> {
    host: &'a dyn Host,
    paths: &'a Paths,
    user: ProjectUser,
    services: Vec<String>,
}

pub fn pause<'a>(host: &'a dyn Host, paths: &'a Paths, spec: &SiteSpec) -> Option<Paused<'a>> {
    if !spec.container.as_ref().is_some_and(|c| c.running) {
        return None;
    }
    let services = load_sources(paths, &spec.name).ok().and_then(|s| plan_for(spec, &s).ok()).map(|p| p.service_names())?;
    let user = containers::user_of(host, &spec.name).ok()?;
    let exec = HostExec { host, paths };
    containers::runtime(&exec).stop(&user, &services).ok()?;
    Some(Paused { host, paths, user, services })
}

impl Drop for Paused<'_> {
    fn drop(&mut self) {
        let exec = HostExec { host: self.host, paths: self.paths };
        if let Err(e) = containers::runtime(&exec).start(&self.user, &self.services) {
            tracing::warn!(user = %self.user.name, "starting again after the backup failed: {e}");
        }
    }
}

/// After a restore replaced the home folder: bring back what backups leave
/// out (downloaded images, env files written from the panel's copy) and
/// start the project again when it was running.
pub fn after_restore(host: &dyn Host, paths: &Paths, spec: &SiteSpec, old_home: &Path) -> R<()> {
    let home = paths.home(&spec.name);
    let keep = old_home.join(".local/share/containers");
    if fs::symlink_metadata(&keep).map(|m| m.is_dir()).unwrap_or(false) {
        let to = home.join(".local/share/containers");
        let _ = fs::remove_dir_all(&to);
        if let Some(p) = to.parent() {
            fs::create_dir_all(p).map_err(|e| format!("restore: {e}"))?;
            if let Ok(u) = containers::user_of(host, &spec.name) {
                for d in [home.join(".local"), home.join(".local/share")] {
                    let _ = host.chown(&d, u.uid, u32::MAX);
                }
            }
        }
        fs::rename(&keep, &to).map_err(|e| format!("restore: {e}"))?;
    }
    refresh(host, paths, spec)
}

/// Remove everything of a container project except its home (the caller
/// removes the user and home, after the pre-delete backup).
pub fn remove(host: &dyn Host, paths: &Paths, spec: &SiteSpec) {
    let services = load_sources(paths, &spec.name).ok().and_then(|s| plan_for(spec, &s).ok()).map(|p| p.service_names()).unwrap_or_default();
    containers::deprovision(host, paths, &spec.name, &services);
    let d = sources_dir(paths, &spec.name);
    if fs::symlink_metadata(&d).map(|m| m.is_dir()).unwrap_or(false) {
        let _ = fs::remove_dir_all(&d);
    }
    let _ = fs::remove_file(auth_file(paths, &spec.name));
}

/// Projects with an action in progress: one action per project at a time.
static BUSY: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

struct Busy(String);
impl Busy {
    fn take(name: &str) -> R<Busy> {
        let mut b = BUSY.lock().unwrap_or_else(|e| e.into_inner());
        if b.iter().any(|n| n == name) {
            return Err(format!("another action on {name} is still running; try again when it finishes"));
        }
        b.push(name.to_string());
        Ok(Busy(name.to_string()))
    }
}
impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.lock().unwrap_or_else(|e| e.into_inner()).retain(|n| *n != self.0);
    }
}

pub fn control_locked(host: &dyn Host, paths: &Paths, name: &str, action: ContainerAction) -> R<String> {
    let _b = Busy::take(name)?;
    control(host, paths, name, action)
}

#[allow(clippy::too_many_arguments)]
pub fn apply_locked(
    host: &dyn Host,
    paths: &Paths,
    spec: &SiteSpec,
    compose_text: Option<&str>,
    env_text: Option<&str>,
    secrets: &[(String, String)],
    password: Option<&str>,
) -> R<String> {
    let _b = Busy::take(&spec.name)?;
    apply(host, paths, spec, compose_text, env_text, secrets, password)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nanopanel_core::container::{AgentTemplate, ContainerSpec};

    #[test]
    fn container_ram_leaves_out_reclaimable_file_cache() {
        // the card showed memory.current, page cache included; Monitoring
        // already subtracts inactive_file, so the two disagreed
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("memory.current"), "734003200\n").unwrap();
        fs::write(d.path().join("memory.stat"), "anon 300000000\nfile 400000000\ninactive_file 350000000\n").unwrap();
        assert_eq!(used_memory(d.path()), 384003200);
        // no memory.stat: fall back to memory.current
        let e = tempfile::tempdir().unwrap();
        fs::write(e.path().join("memory.current"), "1000\n").unwrap();
        assert_eq!(used_memory(e.path()), 1000);
    }

    fn spec(mode: ContainerMode, port: u16) -> SiteSpec {
        SiteSpec {
            name: "demo".into(),
            kind: if mode == ContainerMode::Compose { SiteKind::Compose } else { SiteKind::Agent },
            domains: vec!["demo.example.com".into()],
            www_redirect: false,
            php: None,
            upload_mb: 64,
            max_exec_secs: 60,
            php_memory_mb: 256,
            ssl: false,
            app: None,
            limits: None,
            container: Some(ContainerSpec { mode, port, running: false }),
        }
    }

    #[test]
    fn the_domain_port_must_be_published() {
        let s = spec(ContainerMode::Compose, 18080);
        let src = Sources { compose: "services:\n  web:\n    image: nginx:1.27\n    ports: [\"127.0.0.1:18081:80\"]\n".into(), ..Default::default() };
        let e = plan_for(&s, &src).unwrap_err();
        assert!(e.contains("18080"), "{e}");
        let src = Sources { compose: "services:\n  web:\n    image: nginx:1.27\n    ports: [\"127.0.0.1:18080:80\"]\n".into(), ..Default::default() };
        assert_eq!(plan_for(&s, &src).unwrap().services.len(), 1);
    }

    #[test]
    fn agent_plans_come_from_the_template_only() {
        let s = spec(ContainerMode::Agent { template: AgentTemplate::N8n, settings: vec![] }, 20001);
        // a compose text next to an agent is ignored: the template decides
        let src = Sources { compose: "services:\n  x:\n    image: evil\n    privileged: true\n".into(), secrets: vec![("N8N_ENCRYPTION_KEY".into(), "k".repeat(32))], ..Default::default() };
        let p = plan_for(&s, &src).unwrap();
        assert_eq!(p.service_names(), vec!["n8n"]);
        assert!(p.hardened.is_some());
    }
}
