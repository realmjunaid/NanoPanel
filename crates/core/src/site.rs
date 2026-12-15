//! Site model and config templates. Rendering is pure (no I/O), so the root
//! agent renders configs itself from typed, validated input: the web panel
//! can never send raw config text.

use serde::{Deserialize, Serialize};

use crate::validate::{self, ValidationError};

pub const HOME_ROOT: &str = "/home";
pub const ACME_WEBROOT: &str = "/var/lib/nanopanel-acme";
pub const LETSENCRYPT_LIVE: &str = "/etc/letsencrypt/live";
pub const OLS_PORT: u16 = 8088;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SiteKind {
    Static,
    Wordpress,
    Laravel,
    Node,
    Python,
    /// A compiled Rust web app (for example Laravel for Rust): one binary behind Nginx.
    Rust,
    /// A bot (Discord/Telegram, polling): a service, no web server. Runs on
    /// Node.js when its app has a Node version, otherwise Python.
    Bot,
    /// Containers from the owner's compose.yml (rootless Podman).
    Compose,
    /// An AI agent (Hermes Agent, OpenClaw, n8n) from a fixed template.
    Agent,
}

impl SiteKind {
    /// Runs in rootless Podman containers.
    pub fn is_container(self) -> bool {
        matches!(self, SiteKind::Compose | SiteKind::Agent)
    }
    pub fn is_php(self) -> bool {
        matches!(self, SiteKind::Wordpress | SiteKind::Laravel)
    }
    /// Runs as a deployed app with systemd services and releases.
    pub fn is_app(self) -> bool {
        matches!(self, SiteKind::Node | SiteKind::Python | SiteKind::Rust | SiteKind::Bot)
    }
    /// Answers HTTP through Nginx.
    pub fn is_web(self) -> bool {
        self != SiteKind::Bot
    }
    pub fn label(self) -> &'static str {
        match self {
            SiteKind::Static => "Static site",
            SiteKind::Wordpress => "WordPress",
            SiteKind::Laravel => "Laravel",
            SiteKind::Node => "Node.js app",
            SiteKind::Python => "Python web app",
            SiteKind::Rust => "Rust app",
            SiteKind::Bot => "Bot",
            SiteKind::Compose => "Compose app",
            SiteKind::Agent => "AI agent",
        }
    }
    /// Document root relative to the site home.
    pub fn docroot(self) -> &'static str {
        match self {
            SiteKind::Static | SiteKind::Wordpress => "public",
            SiteKind::Laravel => "app/public",
            SiteKind::Node | SiteKind::Python | SiteKind::Rust | SiteKind::Bot => "current",
            SiteKind::Compose | SiteKind::Agent => "data",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PhpVersion {
    #[serde(rename = "7.4")]
    Php74,
    #[serde(rename = "8.0")]
    Php80,
    #[serde(rename = "8.1")]
    Php81,
    #[serde(rename = "8.2")]
    Php82,
    #[serde(rename = "8.3")]
    Php83,
    #[serde(rename = "8.4")]
    Php84,
}

impl PhpVersion {
    pub const ALL: [PhpVersion; 6] =
        [PhpVersion::Php74, PhpVersion::Php80, PhpVersion::Php81, PhpVersion::Php82, PhpVersion::Php83, PhpVersion::Php84];
    pub fn lsphp(self) -> &'static str {
        match self {
            PhpVersion::Php74 => "lsphp74",
            PhpVersion::Php80 => "lsphp80",
            PhpVersion::Php81 => "lsphp81",
            PhpVersion::Php82 => "lsphp82",
            PhpVersion::Php83 => "lsphp83",
            PhpVersion::Php84 => "lsphp84",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            PhpVersion::Php74 => "7.4",
            PhpVersion::Php80 => "8.0",
            PhpVersion::Php81 => "8.1",
            PhpVersion::Php82 => "8.2",
            PhpVersion::Php83 => "8.3",
            PhpVersion::Php84 => "8.4",
        }
    }
}

/// Everything the agent needs to build a site. Validated on both sides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SiteSpec {
    pub name: String,
    pub kind: SiteKind,
    /// First entry is the primary domain.
    pub domains: Vec<String>,
    /// Also answer on `www.<primary>` and redirect it to the primary domain.
    pub www_redirect: bool,
    pub php: Option<PhpVersion>,
    /// Upload limit in MB (Nginx client_max_body_size, PHP upload/post size).
    pub upload_mb: u32,
    /// PHP max_execution_time in seconds (Nginx proxy timeout follows it).
    pub max_exec_secs: u32,
    /// PHP memory_limit in MB.
    #[serde(default = "default_php_memory")]
    pub php_memory_mb: u32,
    /// Serve HTTPS with the Let's Encrypt certificate `np-<name>`; HTTP redirects.
    #[serde(default)]
    pub ssl: bool,
    /// Runtime, commands and ports for Node/Python/bot sites.
    #[serde(default)]
    pub app: Option<crate::app::AppSpec>,
    /// None means the defaults for the kind.
    #[serde(default)]
    pub limits: Option<crate::limits::ResourceLimits>,
    /// Compose apps and AI agents. Left out of the JSON when absent, so an
    /// older agent can still read the spec files of other projects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<crate::container::ContainerSpec>,
}

fn default_php_memory() -> u32 {
    256
}

impl SiteSpec {
    pub fn cert_name(&self) -> String {
        format!("np-{}", self.name)
    }
    pub fn linux_user(&self) -> String {
        linux_user_for(&self.name)
    }
    pub fn home(&self) -> String {
        format!("{HOME_ROOT}/{}", self.linux_user())
    }
    pub fn limits(&self) -> crate::limits::ResourceLimits {
        self.limits.clone().unwrap_or_else(|| crate::limits::ResourceLimits::default_for(self.kind))
    }

    pub fn primary(&self) -> &str {
        self.domains.first().map(String::as_str).unwrap_or("")
    }
    pub fn www_domain(&self) -> Option<String> {
        if self.www_redirect && !self.domains.is_empty() && !self.primary().starts_with("www.") {
            Some(format!("www.{}", self.primary()))
        } else {
            None
        }
    }
    /// Every host name this site answers on.
    pub fn all_hosts(&self) -> Vec<String> {
        let mut v = self.domains.clone();
        if let Some(w) = self.www_domain() {
            v.push(w);
        }
        v
    }

    pub fn validate(&self) -> Result<(), ValidationError> {
        site_name(&self.name)?;
        // a container project may run without a domain (added later)
        let min = if self.kind.is_container() { 0 } else { 1 };
        if self.kind.is_web() && (self.domains.len() < min || self.domains.len() > 20) {
            return Err(ValidationError::Other("a site needs 1 to 20 domains".into()));
        }
        if self.ssl && self.domains.is_empty() {
            return Err(ValidationError::Other("HTTPS needs a domain".into()));
        }
        if !self.kind.is_web() && (!self.domains.is_empty() || self.ssl) {
            return Err(ValidationError::Other("a bot has no domains".into()));
        }
        match (self.kind.is_app(), &self.app) {
            (true, None) => return Err(ValidationError::Other("app settings are missing".into())),
            (false, Some(_)) => return Err(ValidationError::Other("this site type has no app settings".into())),
            (true, Some(a)) => a.validate(self.kind)?,
            _ => {}
        }
        if let Some(l) = &self.limits {
            l.validate()?;
        }
        match (self.kind.is_container(), &self.container) {
            (true, None) => return Err(ValidationError::Other("container settings are missing".into())),
            (false, Some(_)) => return Err(ValidationError::Other("this site type has no containers".into())),
            (true, Some(c)) => {
                c.validate()?;
                let agent = matches!(c.mode, crate::container::ContainerMode::Agent { .. });
                if agent != (self.kind == SiteKind::Agent) {
                    return Err(ValidationError::Other("container settings do not match the project type".into()));
                }
                if let Some(l) = &self.limits {
                    crate::container::check_limits(l)?;
                }
            }
            _ => {}
        }
        for d in &self.domains {
            validate::domain(d)?;
        }
        let hosts = self.all_hosts();
        let mut sorted = hosts.clone();
        sorted.sort();
        sorted.dedup();
        if sorted.len() != hosts.len() {
            return Err(ValidationError::Other("a domain is listed twice".into()));
        }
        match (self.kind.is_php(), self.php) {
            (true, None) => return Err(ValidationError::Other("choose a PHP version".into())),
            (false, Some(_)) => return Err(ValidationError::Other("this site type does not use PHP".into())),
            _ => {}
        }
        if !(1..=2048).contains(&self.upload_mb) {
            return Err(ValidationError::Other("upload limit must be 1-2048 MB".into()));
        }
        if !(5..=3600).contains(&self.max_exec_secs) {
            return Err(ValidationError::Other("max execution time must be 5-3600 seconds".into()));
        }
        if !(32..=4096).contains(&self.php_memory_mb) {
            return Err(ValidationError::Other("PHP memory limit must be 32-4096 MB".into()));
        }
        Ok(())
    }
}

/// Site name: 3-20 chars, `[a-z][a-z0-9]*`. Used in paths, unit names, users.
pub fn site_name(s: &str) -> Result<(), ValidationError> {
    let n = s.len();
    if !(3..=20).contains(&n) {
        return Err(ValidationError::Length { field: "site name", min: 3, max: 20 });
    }
    let first = s.chars().next().unwrap();
    if !first.is_ascii_lowercase() || !s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()) {
        return Err(ValidationError::Charset { field: "site name" });
    }
    Ok(())
}

/// The title the owner types for a project: shown in the panel only, never
/// used in a path, command or unit. 1-60 characters; letters (any language),
/// digits, spaces and a few punctuation marks.
pub fn display_name(s: &str) -> Result<(), ValidationError> {
    let t = s.trim();
    let n = t.chars().count();
    if n == 0 || n > 60 || s != t {
        return Err(ValidationError::Other("the project name must be 1-60 characters".into()));
    }
    if !t.chars().all(|c| c.is_alphanumeric() || " -_.&'()+!,@#".contains(c)) {
        return Err(ValidationError::Other("the project name may use letters, digits, spaces and - _ . & ' ( ) + ! , @ #".into()));
    }
    Ok(())
}

pub fn linux_user_for(name: &str) -> String {
    format!("np_{name}")
}

/// Backup file name: `<site>-YYYYMMDD-HHMMSS-<reason>.tar.gz`.
pub fn backup_file_name(s: &str, site: &str) -> Result<(), ValidationError> {
    let bad = || ValidationError::Other("invalid backup name".into());
    let rest = s.strip_prefix(site).and_then(|r| r.strip_prefix('-')).ok_or_else(bad)?;
    let rest = rest.strip_suffix(".tar.gz").ok_or_else(bad)?;
    let parts: Vec<&str> = rest.split('-').collect();
    if parts.len() != 3
        || parts[0].len() != 8
        || parts[1].len() != 6
        || !parts[0].chars().chain(parts[1].chars()).all(|c| c.is_ascii_digit())
        || BackupReason::parse(parts[2]).is_none()
    {
        return Err(bad());
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupReason {
    Manual,
    PreDelete,
    PreRestore,
    PreChange,
    Scheduled,
}

impl BackupReason {
    pub fn tag(self) -> &'static str {
        match self {
            BackupReason::Manual => "manual",
            BackupReason::PreDelete => "predelete",
            BackupReason::PreRestore => "prerestore",
            BackupReason::PreChange => "prechange",
            BackupReason::Scheduled => "scheduled",
        }
    }
    pub fn parse(s: &str) -> Option<BackupReason> {
        Some(match s {
            "manual" => BackupReason::Manual,
            "predelete" => BackupReason::PreDelete,
            "prerestore" => BackupReason::PreRestore,
            "prechange" => BackupReason::PreChange,
            "scheduled" => BackupReason::Scheduled,
            _ => return None,
        })
    }
}

// ---------------- templates ----------------

fn acme_location() -> String {
    format!("    # Let's Encrypt HTTP-01 challenges\n    location ^~ /.well-known/acme-challenge/ {{\n        root {ACME_WEBROOT};\n        default_type text/plain;\n    }}\n")
}

/// On HTTPS blocks: the panel's one-time DNS check files only (a proxy such
/// as Cloudflare may send the check request over HTTPS).
pub const DNS_PROBE_LOCATION: &str = "/.well-known/acme-challenge/nanopanel-probe-";

fn probe_location() -> String {
    format!("    # NanoPanel DNS check (a one-time file)\n    location ^~ {DNS_PROBE_LOCATION} {{\n        root {ACME_WEBROOT};\n        default_type text/plain;\n    }}\n")
}

fn ssl_lines(spec: &SiteSpec) -> String {
    let live = format!("{LETSENCRYPT_LIVE}/{}", spec.cert_name());
    format!(
        "    ssl_certificate {live}/fullchain.pem;\n    ssl_certificate_key {live}/privkey.pem;\n    ssl_protocols TLSv1.2 TLSv1.3;\n    ssl_prefer_server_ciphers off;\n    ssl_session_cache shared:np_ssl:10m;\n    ssl_session_timeout 1d;\n    ssl_session_tickets off;\n"
    )
}

/// Let's Encrypt certificate name for the panel's own domain.
pub const PANEL_CERT_NAME: &str = "np-panel";

fn panel_ssl_lines() -> String {
    let live = format!("{LETSENCRYPT_LIVE}/{PANEL_CERT_NAME}");
    format!(
        "    ssl_certificate {live}/fullchain.pem;\n    ssl_certificate_key {live}/privkey.pem;\n    ssl_protocols TLSv1.2 TLSv1.3;\n    ssl_prefer_server_ciphers off;\n    ssl_session_cache shared:np_ssl:10m;\n    ssl_session_timeout 1d;\n    ssl_session_tickets off;\n"
    )
}

/// Nginx for opening the panel at `https://domain` (443 → panel port).
/// Without SSL only ACME challenges are served on port 80; the UI stays on
/// the panel port until a certificate is issued.
pub fn render_panel_nginx(domain: &str, panel_port: u16, ssl: bool) -> String {
    let mut out = format!("# Managed by NanoPanel. Panel domain. Do not edit.\n");
    if ssl {
        out += &format!(
            "server {{\n    listen 80;\n    listen [::]:80;\n    server_name {domain};\n\n{acme}\n    location / {{\n        return 301 https://$host$request_uri;\n    }}\n}}\n\n",
            acme = acme_location(),
        );
        out += &format!(
            "server {{\n    listen 443 ssl http2;\n    listen [::]:443 ssl http2;\n{ssl}{probe}    server_name {domain};\n\n    access_log /var/log/nginx/np-panel.access.log;\n    error_log /var/log/nginx/np-panel.error.log warn;\n    client_max_body_size 2048m;\n\n    location / {{\n        proxy_pass https://127.0.0.1:{panel_port};\n        proxy_ssl_verify off;\n        proxy_http_version 1.1;\n        proxy_set_header Host $host;\n        proxy_set_header X-Real-IP $remote_addr;\n        proxy_set_header X-Forwarded-For $remote_addr;\n        proxy_set_header X-Forwarded-Proto $scheme;\n        proxy_set_header X-Forwarded-Host $host;\n        proxy_set_header Upgrade $http_upgrade;\n        proxy_set_header Connection $np_connection_upgrade;\n        proxy_read_timeout 3600s;\n        proxy_send_timeout 3600s;\n    }}\n}}\n",
            ssl = panel_ssl_lines(),
            probe = probe_location(),
        );
    } else {
        out += &format!(
            "server {{\n    listen 80;\n    listen [::]:80;\n    server_name {domain};\n\n{acme}\n    location / {{\n        default_type text/plain;\n        return 404 \"NanoPanel: this panel domain is saved. Turn on HTTPS in Settings > Panel domain to open the panel here.\\n\";\n    }}\n}}\n",
            acme = acme_location(),
        );
    }
    out
}

/// Shared Nginx snippet (installed once) for WebSocket upgrades.
pub const NGINX_COMMON: &str = "# Managed by NanoPanel.\nmap $http_upgrade $np_connection_upgrade {\n    default upgrade;\n    ''      close;\n}\n\n# HTTPS for a host name no project owns: refuse the handshake, so it never\n# lands on another project's site.\nserver {\n    listen 443 ssl default_server;\n    listen [::]:443 ssl default_server;\n    server_name _;\n    ssl_reject_handshake on;\n}\n";

/// Nginx server blocks for one site.
pub fn render_nginx(spec: &SiteSpec) -> String {
    render_nginx_as(spec, false)
}

/// Page shown while a project is paused for using up its monthly bandwidth.
pub const PAUSED_PAGE: &str = "<!doctype html><meta charset=utf-8><title>Bandwidth limit reached</title><body style=\"font-family:system-ui,sans-serif;max-width:32rem;margin:15vh auto;padding:0 1rem;color:#333\"><h1>Bandwidth limit reached</h1><p>This site used its monthly bandwidth. It will be back at the start of the next billing month.</p></body>";

/// The Nginx config of `spec`; `paused`: every request gets a 509 page
/// (monthly bandwidth used up) and nothing reaches the app.
pub fn render_nginx_as(spec: &SiteSpec, paused: bool) -> String {
    let name = &spec.name;
    let home = spec.home();
    let hosts = spec.domains.join(" ");
    let primary = spec.primary();
    let mut out = format!("# Managed by NanoPanel. Do not edit: changes are overwritten.\n# site: {name}\n");
    if spec.ssl {
        // all HTTP goes to HTTPS (except ACME challenges)
        out += &format!(
            "server {{\n    listen 80;\n    listen [::]:80;\n    server_name {all};\n\n{acme}\n    location / {{\n        return 301 https://{target}$request_uri;\n    }}\n}}\n\n",
            all = spec.all_hosts().join(" "),
            acme = acme_location(),
            target = if spec.www_domain().is_some() { primary.to_string() } else { "$host".to_string() },
        );
        if let Some(www) = spec.www_domain() {
            out += &format!(
                "server {{\n    listen 443 ssl http2;\n    listen [::]:443 ssl http2;\n    server_name {www};\n{ssl}    return 301 https://{primary}$request_uri;\n}}\n\n",
                ssl = ssl_lines(spec)
            );
        }
    } else if let Some(www) = spec.www_domain() {
        out += &format!(
            "server {{\n    listen 80;\n    listen [::]:80;\n    server_name {www};\n\n{acme}\n    location / {{\n        return 301 $scheme://{primary}$request_uri;\n    }}\n}}\n\n",
            acme = acme_location()
        );
    }
    let listen = if spec.ssl {
        format!("    listen 443 ssl http2;\n    listen [::]:443 ssl http2;\n{}{}", ssl_lines(spec), probe_location())
    } else {
        format!("    listen 80;\n    listen [::]:80;\n{}", acme_location())
    };
    out += &format!(
        "server {{\n{listen}    server_name {hosts};\n\n    access_log /var/log/nginx/np-{name}.access.log;\n    error_log /var/log/nginx/np-{name}.error.log warn;\n    client_max_body_size {up}m;\n\n    # never serve hidden files (.env, .git, .htaccess)\n    location ~ /\\.(?!well-known/) {{\n        deny all;\n    }}\n",
        up = spec.upload_mb
    );
    out += &crate::security::site_includes(name);
    if paused {
        out += &format!(
            "\n    location / {{\n        default_type text/html;\n        add_header Retry-After 86400 always;\n        return 509 '{}';\n    }}\n}}\n",
            PAUSED_PAGE
        );
        return out;
    }
    match spec.kind {
        SiteKind::Static => {
            out += &format!(
                "\n    root {home}/{root};\n    index index.html index.htm;\n\n    location / {{\n        try_files $uri $uri/ =404;\n    }}\n",
                root = spec.kind.docroot()
            );
        }
        SiteKind::Compose | SiteKind::Agent => {
            let port = spec.container.as_ref().map(|c| c.port).unwrap_or(0);
            out += &crate::container::nginx::locations(spec, port);
        }
        SiteKind::Node | SiteKind::Python | SiteKind::Rust => {
            let port = spec.app.as_ref().map(|a| a.active_port()).unwrap_or(0);
            out += &format!(
                "\n    location / {{\n        proxy_pass http://127.0.0.1:{port};\n        proxy_http_version 1.1;\n        proxy_set_header Host $host;\n        proxy_set_header X-Real-IP $remote_addr;\n        proxy_set_header X-Forwarded-For $remote_addr;\n        proxy_set_header X-Forwarded-Proto $scheme;\n        proxy_set_header X-Forwarded-Host $host;\n        proxy_set_header Upgrade $http_upgrade;\n        proxy_set_header Connection $np_connection_upgrade;\n        proxy_read_timeout 300s;\n    }}\n"
            );
        }
        SiteKind::Bot => {}
        SiteKind::Wordpress | SiteKind::Laravel => {
            out += &format!(
                "\n    location / {{\n        proxy_pass http://127.0.0.1:{port};\n        proxy_http_version 1.1;\n        proxy_set_header Host $host;\n        proxy_set_header X-Real-IP $remote_addr;\n        proxy_set_header X-Forwarded-For $remote_addr;\n        proxy_set_header X-Forwarded-Proto $scheme;\n        proxy_set_header X-Forwarded-Host $host;\n        proxy_read_timeout {t}s;\n        proxy_send_timeout {t}s;\n        proxy_buffering on;\n    }}\n",
                port = OLS_PORT,
                t = spec.max_exec_secs + 30
            );
        }
    }
    out += "}\n";
    out
}

/// OpenLiteSpeed per-site vhost config (vhconf.conf).
pub fn render_ols_vhost(spec: &SiteSpec) -> String {
    let user = spec.linux_user();
    let lim = spec.limits();
    let php = spec.php.unwrap_or(PhpVersion::Php83);
    let mut aliases = spec.domains[1..].to_vec();
    if let Some(w) = spec.www_domain() {
        aliases.push(w);
    }
    let aliases = if aliases.is_empty() { String::new() } else { format!("vhAliases                 {}\n", aliases.join(", ")) };
    format!(
        "# Managed by NanoPanel. Do not edit: changes are overwritten.
docRoot                   $VH_ROOT/{docroot}/
vhDomain                  {primary}
{aliases}enableGzip                1

index  {{
  useServer               0
  indexFiles              index.php, index.html
}}

errorlog $VH_ROOT/logs/ols-error.log {{
  useServer               0
  logLevel                WARN
  rollingSize             10M
}}

accesslog $VH_ROOT/logs/ols-access.log {{
  useServer               0
  rollingSize             10M
  keepDays                10
}}

extprocessor np_{name} {{
  type                    lsapi
  address                 UDS://tmp/lshttpd/np_{name}.sock
  maxConns                {children}
  env                     PHP_LSAPI_CHILDREN={children}
  env                     LSAPI_AVOID_FORK=200M
  initTimeout             60
  retryTimeout            0
  persistConn             1
  respBuffer              0
  autoStart               2
  path                    /usr/local/lsws/{lsphp}/bin/lsphp
  backlog                 100
  instances               1
  extUser                 {user}
  extGroup                {user}
  memSoftLimit            {mem_soft}
  memHardLimit            {mem_hard}
  procSoftLimit           {proc_soft}
  procHardLimit           {proc_hard}
}}

scripthandler  {{
  add                     lsapi:np_{name} php
}}

phpIniOverride  {{
  php_admin_value upload_max_filesize {up}M
  php_admin_value post_max_size {up}M
  php_admin_value max_execution_time {exec}
  php_admin_value memory_limit {mem}M
}}

rewrite  {{
  enable                  1
  autoLoadHtaccess        1
}}
",
        docroot = spec.kind.docroot(),
        children = lim.php_children(),
        mem_soft = if lim.memory_mb == 0 { "2047M".to_string() } else { format!("{}M", lim.memory_high_mb()) },
        mem_hard = if lim.memory_mb == 0 { "2047M".to_string() } else { format!("{}M", lim.memory_mb) },
        proc_soft = if lim.tasks == 0 { 1000 } else { lim.tasks * 9 / 10 },
        proc_hard = if lim.tasks == 0 { 1000 } else { lim.tasks },
        primary = spec.primary(),
        name = spec.name,
        lsphp = php.lsphp(),
        up = spec.upload_mb,
        exec = spec.max_exec_secs,
        mem = spec.php_memory_mb,
    )
}

pub const OLS_BEGIN: &str = "# BEGIN NanoPanel managed section";
pub const OLS_END: &str = "# END NanoPanel managed section";

/// The managed part of httpd_config.conf: one loopback listener and one
/// virtualhost block per PHP site.
pub fn render_ols_section(sites: &[SiteSpec]) -> String {
    let mut sites: Vec<&SiteSpec> = sites.iter().filter(|s| s.kind.is_php()).collect();
    sites.sort_by(|a, b| a.name.cmp(&b.name));
    let mut out = format!("{OLS_BEGIN}\n# Do not edit: NanoPanel rewrites this section.\n");
    for s in &sites {
        out += &format!(
            "virtualhost np_{name} {{\n  vhRoot                  {home}\n  configFile              $SERVER_ROOT/conf/vhosts/np_{name}/vhconf.conf\n  allowSymbolLink         2\n  enableScript            1\n  restrained              1\n  setUIDMode              2\n}}\n\n",
            name = s.name,
            home = s.home()
        );
    }
    out += &format!("listener NanoPanel {{\n  address                 127.0.0.1:{OLS_PORT}\n  secure                  0\n");
    for s in &sites {
        out += &format!("  map                     np_{} {}\n", s.name, s.all_hosts().join(", "));
    }
    out += "}\n";
    out += OLS_END;
    out += "\n";
    out
}

/// Replace (or append) the managed section inside an existing httpd_config.conf.
/// The managed section currently in `config` (from OLS_BEGIN to OLS_END), to
/// tell whether the file on disk was written by an older panel.
pub fn managed_ols_section(config: &str) -> Option<&str> {
    let b = config.find(OLS_BEGIN)?;
    let e = config[b..].find(OLS_END)? + b;
    Some(&config[b..e + OLS_END.len()])
}

pub fn splice_ols_section(config: &str, section: &str) -> String {
    match (config.find(OLS_BEGIN), config.find(OLS_END)) {
        (Some(b), Some(e)) if e > b => {
            let end = e + OLS_END.len();
            let end = if config[end..].starts_with('\n') { end + 1 } else { end };
            format!("{}{}{}", &config[..b], section, &config[end..])
        }
        _ => {
            let mut c = config.to_string();
            if !c.ends_with('\n') {
                c.push('\n');
            }
            c.push('\n');
            c + section
        }
    }
}

/// Placeholder page for a new site.
pub fn placeholder_html(spec: &SiteSpec) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>{d}</title>\
<style>body{{font-family:system-ui,sans-serif;display:grid;place-items:center;min-height:100vh;margin:0;background:#f7f7f8;color:#111}}</style></head>\
<body><div><h1>{d}</h1><p>This site is ready. Upload your files to replace this page.</p></div></body></html>\n",
        d = spec.primary()
    )
}

#[cfg(test)]
mod tests {
    use super::display_name;

    #[test]
    fn titles() {
        for ok in ["Al Hadi Shop", "My Telegram Bot", "Shop (BD) 2", "a", "দোকান ১", "R&D - test_1.0", "Caf\u{e9} Noir"] {
            assert!(display_name(ok).is_ok(), "{ok}");
        }
        for bad in ["", " ", " lead", "trail ", "<b>", "a\nb", "tab\tx", "a;b", "$(id)", "a/b", "a\\b", "`x`", "a\"b", &"x".repeat(61)] {
            assert!(display_name(bad).is_err(), "{bad:?}");
        }
        assert!(display_name(&"x".repeat(60)).is_ok());
    }

    use super::*;

    fn spec(kind: SiteKind) -> SiteSpec {
        SiteSpec {
            name: "blog".into(),
            kind,
            domains: vec!["example.com".into(), "alias.example.org".into()],
            www_redirect: true,
            php: kind.is_php().then_some(PhpVersion::Php83),
            upload_mb: 64,
            max_exec_secs: 120, php_memory_mb: 256,
            ssl: false,
            app: None,
            limits: None,
            container: None,
        }
    }

    #[test]
    fn validation() {
        assert!(spec(SiteKind::Static).validate().is_ok());
        assert!(spec(SiteKind::Wordpress).validate().is_ok());
        let mut s = spec(SiteKind::Wordpress);
        s.php = None;
        assert!(s.validate().is_err());
        let mut s = spec(SiteKind::Static);
        s.php = Some(PhpVersion::Php83);
        assert!(s.validate().is_err());
        let mut s = spec(SiteKind::Static);
        s.domains = vec!["example.com".into(), "www.example.com".into()];
        assert!(s.validate().is_err(), "www duplicate");
        for bad in ["a", "Blog", "my-site", "../x", "x;y", "1abc", "abcdefghijklmnopqrstu"] {
            let mut s = spec(SiteKind::Static);
            s.name = bad.into();
            assert!(s.validate().is_err(), "{bad}");
        }
        let mut s = spec(SiteKind::Static);
        s.domains = vec!["evil.com; include /etc/shadow".into()];
        assert!(s.validate().is_err());
        let mut s = spec(SiteKind::Static);
        s.upload_mb = 0;
        assert!(s.validate().is_err());
    }

    #[test]
    fn paused_site_answers_509_and_never_reaches_the_app() {
        let mut s = spec(SiteKind::Wordpress);
        s.ssl = false;
        let c = render_nginx_as(&s, true);
        assert!(c.contains("return 509 '<!doctype html>"), "{c}");
        assert!(c.contains("access_log /var/log/nginx/np-"), "traffic still logged");
        assert!(!c.contains("proxy_pass"), "{c}");
        assert!(!PAUSED_PAGE.contains('\''), "single quotes would end the nginx string");
        assert_eq!(c.matches('{').count(), c.matches('}').count());
        assert_eq!(render_nginx(&s), render_nginx_as(&s, false));
    }

    #[test]
    fn nginx_static() {
        let c = render_nginx(&spec(SiteKind::Static));
        assert!(c.contains("server_name example.com alias.example.org;"));
        assert!(c.contains("server_name www.example.com;"));
        assert!(c.contains("return 301 $scheme://example.com$request_uri;"));
        assert!(c.contains("root /home/np_blog/public;"));
        assert!(c.contains("client_max_body_size 64m;"));
        assert!(!c.contains("proxy_pass"));
    }

    #[test]
    fn panel_nginx_http_only_serves_acme() {
        let c = render_panel_nginx("panel.example.com", 8443, false);
        assert!(c.contains("server_name panel.example.com;"));
        assert!(c.contains("acme-challenge"));
        // a short note instead of a bare 404 until HTTPS is on
        assert!(c.contains("return 404 \"NanoPanel: this panel domain is saved."), "{c}");
        assert!(c.contains("default_type text/plain;"));
        assert!(!c.contains("listen 443"));
        assert!(!c.contains("proxy_pass"));
    }

    #[test]
    fn unknown_hosts_get_no_https_answer() {
        // Seen on a real VPS: a domain without its own certificate landed on
        // another project's site. A default 443 server refuses the handshake.
        assert!(NGINX_COMMON.contains("listen 443 ssl default_server;"));
        assert!(NGINX_COMMON.contains("listen [::]:443 ssl default_server;"));
        assert!(NGINX_COMMON.contains("ssl_reject_handshake on;"));
    }

    #[test]
    fn panel_nginx_https_proxies_to_panel_port() {
        let c = render_panel_nginx("panel.example.com", 8443, true);
        assert!(c.contains("listen 443 ssl http2;"));
        assert!(c.contains(&format!("ssl_certificate {LETSENCRYPT_LIVE}/{PANEL_CERT_NAME}/fullchain.pem;")));
        assert!(c.contains("proxy_pass https://127.0.0.1:8443;"));
        assert!(c.contains("proxy_ssl_verify off;"));
        assert!(c.contains("proxy_set_header X-Forwarded-For $remote_addr;"));
        assert!(c.contains("return 301 https://$host$request_uri;"));
    }

    #[test]
    fn nginx_php_proxies_to_ols_and_overwrites_xff() {
        let c = render_nginx(&spec(SiteKind::Wordpress));
        assert!(c.contains("proxy_pass http://127.0.0.1:8088;"));
        assert!(c.contains("proxy_set_header X-Forwarded-For $remote_addr;"), "must not trust client XFF");
        assert!(c.contains("proxy_read_timeout 150s;"));
        assert!(!c.contains("root /home"));
    }

    #[test]
    fn ols_vhost_runs_php_as_site_user() {
        let c = render_ols_vhost(&spec(SiteKind::Laravel));
        assert!(c.contains("docRoot                   $VH_ROOT/app/public/"));
        assert!(c.contains("extUser                 np_blog"));
        assert!(c.contains("/usr/local/lsws/lsphp83/bin/lsphp"));
        assert!(c.contains("vhAliases                 alias.example.org, www.example.com"));
        assert!(c.contains("upload_max_filesize 64M"));
        // Medium by default for PHP; limits follow the Resources tab
        assert!(c.contains("memHardLimit            1024M"), "{c}");
        let mut s = spec(SiteKind::Wordpress);
        s.limits = Some(crate::limits::ResourceLimits::preset(crate::limits::Preset::Tiny));
        let c = render_ols_vhost(&s);
        assert!(c.contains("memHardLimit            256M"));
        assert!(c.contains("PHP_LSAPI_CHILDREN=2"));
        assert!(c.contains("procHardLimit           64"));
    }

    #[test]
    fn managed_ols_section_is_found_for_comparison() {
        let sec = render_ols_section(&[spec(SiteKind::Wordpress)]);
        let conf = splice_ols_section("serverName x\n", &sec);
        assert_eq!(managed_ols_section(&conf), Some(sec.trim_end()));
        assert_eq!(managed_ols_section("serverName x\n"), None);
        let stale = conf.replace("allowSymbolLink         2", "allowSymbolLink         0");
        assert_ne!(managed_ols_section(&stale), Some(sec.trim_end()));
    }

    #[test]
    fn ols_section_and_splice() {
        let sec = render_ols_section(&[spec(SiteKind::Wordpress), spec(SiteKind::Static)]);
        assert_eq!(sec.matches("virtualhost ").count(), 1, "static sites are not in OLS");
        // Laravel's public/storage is a symlink: follow links only when link and
        // target have the same owner, and never outside the site's home (restrained)
        assert!(sec.contains("allowSymbolLink         2"));
        assert!(sec.contains("restrained              1"));
        assert!(!sec.contains("allowSymbolLink         1"));
        assert!(sec.contains("address                 127.0.0.1:8088"));
        assert!(sec.contains("map                     np_blog example.com, alias.example.org, www.example.com"));
        let base = "serverName x\nlistener Other {\n}\n";
        let once = splice_ols_section(base, &sec);
        assert!(once.starts_with(base));
        let twice = splice_ols_section(&once, &render_ols_section(&[]));
        assert_eq!(twice.matches(OLS_BEGIN).count(), 1);
        assert!(!twice.contains("virtualhost np_blog"));
        assert!(twice.starts_with(base));
    }

    #[test]
    fn backup_names() {
        assert!(backup_file_name("blog-20261209-010203-manual.tar.gz", "blog").is_ok());
        for bad in [
            "blog-20261209-010203-manual.tar.gz/../../etc",
            "../blog-20261209-010203-manual.tar.gz",
            "other-20261209-010203-manual.tar.gz",
            "blog-2026129-010203-manual.tar.gz",
            "blog-20261209-010203-evil.tar.gz",
            "blog-20261209-010203-manual.tgz",
        ] {
            assert!(backup_file_name(bad, "blog").is_err(), "{bad}");
        }
    }
}

#[cfg(test)]
mod ssl_tests {
    use super::*;

    fn spec(ssl: bool, www: bool) -> SiteSpec {
        SiteSpec {
            name: "blog".into(),
            kind: SiteKind::Static,
            domains: vec!["example.com".into()],
            www_redirect: www,
            php: None,
            upload_mb: 64,
            max_exec_secs: 60, php_memory_mb: 256,
            ssl,
            app: None,
            limits: None,
            container: None,
        }
    }

    #[test]
    fn http_site_has_acme_location() {
        let c = render_nginx(&spec(false, true));
        assert_eq!(c.matches("/.well-known/acme-challenge/").count(), 2, "main and www blocks");
        assert!(!c.contains("443"));
    }

    #[test]
    fn ssl_site_redirects_and_uses_cert() {
        let c = render_nginx(&spec(true, true));
        assert!(c.contains("server_name example.com www.example.com;"));
        assert!(c.contains("return 301 https://example.com$request_uri;"));
        assert!(c.contains("ssl_certificate /etc/letsencrypt/live/np-blog/fullchain.pem;"));
        assert_eq!(c.matches("listen 443 ssl http2;").count(), 2);
        // the panel's DNS check file is served over HTTPS too (Cloudflare "Always Use HTTPS")
        assert_eq!(c.matches(DNS_PROBE_LOCATION).count(), 1, "main HTTPS block only");
        assert!(c.contains("ssl_protocols TLSv1.2 TLSv1.3;"));
        let c = render_nginx(&spec(true, false));
        assert!(c.contains("return 301 https://$host$request_uri;"));
    }

    #[test]
    fn old_specs_without_ssl_field_still_parse() {
        let j = r#"{"name":"blog","kind":"static","domains":["example.com"],"www_redirect":true,"php":null,"upload_mb":64,"max_exec_secs":60}"#;
        let s: SiteSpec = serde_json::from_str(j).unwrap();
        assert!(!s.ssl);
    }
}
