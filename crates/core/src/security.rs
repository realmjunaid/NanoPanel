//! Security page: brute-force protection (fail2ban), web protection (real
//! visitor IPs behind Cloudflare, rate limits, bad bots, banned IPs in
//! Nginx), the WAF (ModSecurity + OWASP CRS) and SSH. Types shared by the
//! panel and the root agent, plus the config text they render, so all of it
//! can be tested without a server.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::system::cidr;
use crate::validate::ValidationError;

fn other(m: impl Into<String>) -> ValidationError {
    ValidationError::Other(m.into())
}

/// Folder for the Nginx security includes. Site configs include
/// `all/*.conf` (rules for every site) and `sites/<name>[.]conf` (the
/// site's WAF); a glob that matches nothing is fine for Nginx.
pub const NGINX_SEC_DIR: &str = "/etc/nginx/nanopanel-security";

/// Lines every site's main server block gets.
pub fn site_includes(name: &str) -> String {
    format!(
        "    # security rules from the Security page (banned IPs, bad bots, rate limits, WAF)\n    include {NGINX_SEC_DIR}/all/*.conf;\n    include {NGINX_SEC_DIR}/sites/{name}[.]conf;\n"
    )
}

// ---------------- brute force (fail2ban) ----------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BruteForce {
    /// How long an IP stays banned.
    pub ban_minutes: u32,
    /// Window in which failures are counted.
    pub find_minutes: u32,
    /// Failed logins (SSH, panel) before a ban.
    pub max_retry: u32,
    /// Addresses that are never banned.
    #[serde(default)]
    pub ignore: Vec<String>,
    /// Ban for a week an IP that was banned 5 times in a day.
    #[serde(default = "yes")]
    pub repeat_offenders: bool,
}

fn yes() -> bool {
    true
}

impl Default for BruteForce {
    fn default() -> Self {
        BruteForce { ban_minutes: 60, find_minutes: 10, max_retry: 5, ignore: vec![], repeat_offenders: true }
    }
}

impl BruteForce {
    pub fn validate(&self) -> Result<(), ValidationError> {
        if !(1..=43_200).contains(&self.ban_minutes) {
            return Err(other("Ban time must be 1 minute to 30 days."));
        }
        if !(1..=1_440).contains(&self.find_minutes) {
            return Err(other("The counting window must be 1 minute to 24 hours."));
        }
        if !(2..=50).contains(&self.max_retry) {
            return Err(other("Failed tries before a ban must be 2 to 50."));
        }
        if self.ignore.len() > 20 {
            return Err(other("At most 20 addresses can be on the never-ban list."));
        }
        for c in &self.ignore {
            cidr(c)?;
        }
        Ok(())
    }
}

/// Jails that read Nginx logs: behind Cloudflare a firewall ban does not
/// stop the visitor (the packets come from Cloudflare), so these bans also
/// go into the Nginx deny list.
pub const WEB_JAILS: &[&str] = &["nanopanel-wordpress", "nanopanel-flood", "nanopanel-scan", "recidive"];

fn ports(p: &[u16]) -> String {
    p.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(",")
}

/// /etc/fail2ban/jail.d/nanopanel.local
pub fn jail_conf(panel_port: u16, ssh_ports: &[u16], bf: &BruteForce) -> String {
    let mut ignore = vec!["127.0.0.1/8".to_string(), "::1".to_string()];
    ignore.extend(bf.ignore.iter().cloned());
    // Never ban Cloudflare: without "real visitor IP" the logs show its
    // address, and banning it would block every visitor behind it.
    ignore.extend(CLOUDFLARE_RANGES.iter().map(|r| r.to_string()));
    let mut s = format!(
        "# Managed by NanoPanel (Security page). Changes here are overwritten.\n[DEFAULT]\nbantime = {}m\nfindtime = {}m\nmaxretry = {}\nignoreip = {}\naction = %(action_)s\n         nanopanel[name=%(__name__)s]\n\n",
        bf.ban_minutes,
        bf.find_minutes,
        bf.max_retry,
        ignore.join(" ")
    );
    s += &format!("[sshd]\nenabled = true\nbackend = systemd\nport = {}\n\n", ports(ssh_ports));
    s += &format!("[nanopanel]\nenabled = true\nbackend = systemd\njournalmatch = _SYSTEMD_UNIT=nanopanel.service\nfilter = nanopanel\nport = {panel_port}\n\n");
    s += &format!("[nanopanel-wordpress]\nenabled = true\nfilter = nanopanel-wordpress\nbackend = auto\nlogpath = /var/log/nginx/np-*.access.log\nport = http,https\nmaxretry = {}\n\n", bf.max_retry * 2);
    s += &format!("[nanopanel-flood]\nenabled = true\nfilter = nanopanel-flood\nbackend = auto\nlogpath = /var/log/nginx/np-*.error.log\nport = http,https\nfindtime = 1m\nmaxretry = 20\n\n");
    s += &format!("[nanopanel-scan]\nenabled = true\nfilter = nanopanel-scan\nbackend = auto\nlogpath = /var/log/nginx/np-*.access.log\nport = http,https\nmaxretry = 3\n\n");
    if bf.repeat_offenders {
        s += &format!("[recidive]\nenabled = true\nbackend = auto\nlogpath = /var/log/fail2ban.log\nbanaction = %(banaction_allports)s\nbantime = 1w\nfindtime = 1d\nmaxretry = 5\n");
    }
    s
}

pub const PANEL_FILTER: &str = "# Managed by NanoPanel: failed panel sign-ins\n[Definition]\nfailregex = nanopanel login failed from <HOST>$\nignoreregex =\n";
pub const WP_FILTER: &str = "# Managed by NanoPanel: WordPress login and XML-RPC attempts\n[Definition]\nfailregex = ^<HOST> \\S+ \\S+ \\[[^\\]]+\\] \"POST /(?:wp-login\\.php|xmlrpc\\.php)\nignoreregex =\n";
/// Nginx logs every request it refused for the rate limit.
pub const FLOOD_FILTER: &str = "# Managed by NanoPanel: IPs that keep hitting the rate limit\n[Definition]\nfailregex = limiting requests, excess: \\S+ by zone \"np_(?:req|login)\", client: <HOST>,\nignoreregex =\n";
/// Requests only vulnerability scanners make.
pub const SCAN_FILTER: &str = "# Managed by NanoPanel: vulnerability scanners\n[Definition]\nfailregex = ^<HOST> \\S+ \\S+ \\[[^\\]]+\\] \"(?:GET|POST|HEAD) /+(?:\\.env|\\.git/|\\.aws/|\\.ssh/|phpmyadmin|pma/|myadmin|vendor/phpunit|wp-config\\.php\\.|config\\.php\\.bak|backup\\.sql|cgi-bin/|boaform|HNAP1|actuator/|solr/admin|\\.DS_Store)\nignoreregex =\n";
/// Our own action: records the ban for alerts and, for web jails, puts the
/// IP in the Nginx deny list. fail2ban fills in <ip> (an address it parsed)
/// and the jail name (ours, from this file).
pub fn notify_action(agent_bin: &str) -> String {
    format!(
        "# Managed by NanoPanel: tell the panel about bans; web jails also block in Nginx\n[Definition]\nactionstart =\nactionstop =\nactioncheck =\nactionban = {agent_bin} f2b ban <name> <ip>\nactionunban = {agent_bin} f2b unban <name> <ip>\n\n[Init]\nname = default\n"
    )
}

// ---------------- web protection (Nginx) ----------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebShield {
    /// Take the visitor's address from Cloudflare (only for requests that
    /// really come from Cloudflare's networks).
    pub cloudflare_real_ip: bool,
    pub rate_limit: bool,
    /// Page requests per second per IP (images, CSS and JS are not counted).
    pub requests_per_second: u32,
    /// Extra requests allowed in a burst.
    pub burst: u32,
    /// Login form posts per minute per IP (wp-login, xmlrpc, /login ...).
    pub logins_per_minute: u32,
    /// Refuse known attack tools (sqlmap, nikto, wpscan ...).
    pub block_bad_bots: bool,
}

impl Default for WebShield {
    fn default() -> Self {
        WebShield { cloudflare_real_ip: false, rate_limit: false, requests_per_second: 10, burst: 50, logins_per_minute: 10, block_bad_bots: false }
    }
}

impl WebShield {
    pub fn validate(&self) -> Result<(), ValidationError> {
        if !(1..=1000).contains(&self.requests_per_second) {
            return Err(other("Requests per second must be 1 to 1000."));
        }
        if !(0..=5000).contains(&self.burst) {
            return Err(other("Burst must be 0 to 5000."));
        }
        if !(1..=600).contains(&self.logins_per_minute) {
            return Err(other("Logins per minute must be 1 to 600."));
        }
        Ok(())
    }
}

/// Cloudflare's published ranges (cloudflare.com/ips).
pub const CLOUDFLARE_RANGES: &[&str] = &[
    "173.245.48.0/20", "103.21.244.0/22", "103.22.200.0/22", "103.31.4.0/22", "141.101.64.0/18", "108.162.192.0/18",
    "190.93.240.0/20", "188.114.96.0/20", "197.234.240.0/22", "198.41.128.0/17", "162.158.0.0/15", "104.16.0.0/13",
    "104.24.0.0/14", "172.64.0.0/13", "131.0.72.0/22", "2400:cb00::/32", "2606:4700::/32", "2803:f800::/32",
    "2405:b500::/32", "2405:8100::/32", "2a06:98c0::/29", "2c0f:f248::/32",
];

/// Attack tools that announce themselves in the User-Agent.
pub const BAD_BOTS: &str = "sqlmap|nikto|wpscan|masscan|zgrab|nmap|acunetix|dirbuster|gobuster|nuclei|wfuzz|fimap|havij|jorgee|zmeu|netsparker|openvas|w3af|commix";

/// conf.d/00-nanopanel-security.conf (http level). The maps and zones are
/// always there, so the per-site includes stay valid whatever is switched on.
pub fn nginx_http_conf(w: &WebShield) -> String {
    let mut s = String::from("# Managed by NanoPanel (Security page). Changes here are overwritten.\n");
    if w.cloudflare_real_ip {
        s += "# the visitor's address, from requests that really come from Cloudflare\n";
        for r in CLOUDFLARE_RANGES {
            s += &format!("set_real_ip_from {r};\n");
        }
        s += "real_ip_header CF-Connecting-IP;\n\n";
    }
    s += &format!("# banned by fail2ban (web jails)\ngeo $np_banned {{\n    default 0;\n    include {NGINX_SEC_DIR}/banned.list;\n}}\n\n");
    s += &format!("map $http_user_agent $np_bad_bot {{\n    default 0;\n    \"~*({BAD_BOTS})\" 1;\n}}\n\n");
    s += "# pages count for the rate limit; images, CSS, JS and fonts do not\nmap $uri $np_req_key {\n    \"~*\\.(?:css|js|mjs|map|png|jpe?g|gif|svg|webp|avif|ico|woff2?|ttf|eot|mp4|webm)$\" \"\";\n    default $binary_remote_addr;\n}\n\n";
    s += "map \"$request_method:$uri\" $np_login_key {\n    \"~^POST:/+(?:wp-login\\.php|xmlrpc\\.php|login|signin|admin/login|user/login|auth/login|api/login)/?$\" $binary_remote_addr;\n    default \"\";\n}\n\n";
    s += &format!("limit_req_zone $np_req_key zone=np_req:10m rate={}r/s;\n", w.requests_per_second);
    s += &format!("limit_req_zone $np_login_key zone=np_login:10m rate={}r/m;\n", w.logins_per_minute);
    s += "limit_req_status 429;\n";
    s
}

/// nanopanel-security/all/10-shield.conf (in every site's server block).
pub fn nginx_site_rules(w: &WebShield) -> String {
    let mut s = String::from("# Managed by NanoPanel (Security page)\nif ($np_banned) {\n    return 403;\n}\n");
    if w.block_bad_bots {
        s += "if ($np_bad_bot) {\n    return 444;\n}\n";
    }
    if w.rate_limit {
        s += &format!("limit_req zone=np_req burst={} nodelay;\nlimit_req zone=np_login burst=5 nodelay;\n", w.burst);
    }
    s
}

/// The Nginx deny list (`geo` include): one `IP 1;` per banned address.
pub fn banned_list(ips: &BTreeSet<String>) -> String {
    let mut s = String::from("# Managed by NanoPanel: IPs banned by fail2ban web jails\n");
    for ip in ips {
        if ip.parse::<std::net::IpAddr>().is_ok() {
            s += &format!("{ip} 1;\n");
        }
    }
    s
}

// ---------------- WAF ----------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WafMode {
    #[default]
    Off,
    /// Logs what it would block, blocks nothing.
    Detect,
    On,
}

impl WafMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "off" => Some(Self::Off),
            "detect" => Some(Self::Detect),
            "on" => Some(Self::On),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Detect => "detect",
            Self::On => "on",
        }
    }
}

/// ModSecurity base settings; the CRS rules come after.
/// Rules file for one WAF mode. The engine line must live in the file:
/// a per-site `modsecurity_rules 'SecRuleEngine On'` does not override it
/// (found on the real VPS: Block mode only logged).
pub fn modsec_file(mode: WafMode, wordpress: bool) -> Option<&'static str> {
    Some(match (mode, wordpress) {
        (WafMode::Off, _) => return None,
        (WafMode::Detect, false) => "detect.conf",
        (WafMode::Detect, true) => "detect-wordpress.conf",
        (WafMode::On, false) => "on.conf",
        (WafMode::On, true) => "on-wordpress.conf",
    })
}

pub fn modsec_main(mode: WafMode, wordpress: bool) -> String {
    let engine = if mode == WafMode::On { "On" } else { "DetectionOnly" };
    let mut s = format!(
        "# Managed by NanoPanel: ModSecurity with the OWASP Core Rule Set\nSecRuleEngine {engine}\nSecRequestBodyAccess On\nSecRequestBodyLimit 104857600\nSecRequestBodyNoFilesLimit 1048576\nSecRequestBodyLimitAction ProcessPartial\nSecRequestBodyJsonDepthLimit 512\nSecResponseBodyAccess Off\nSecPcreMatchLimit 100000\nSecPcreMatchLimitRecursion 100000\nSecTmpDir /tmp/\nSecDataDir /tmp/\nSecArgumentSeparator &\nSecCookieFormat 0\nSecAuditEngine RelevantOnly\nSecAuditLogRelevantStatus \"^(?:5|4(?!04))\"\nSecAuditLogParts ABHZ\nSecAuditLogType Serial\nSecAuditLog /var/log/nginx/np-modsec-audit.log\nSecStatusEngine Off\n"
    );
    if wordpress {
        s += "# fewer false alarms on WordPress (admin, editor, REST API)\nSecAction \"id:900130,phase:1,nolog,pass,t:none,setvar:tx.crs_exclusions_wordpress=1\"\n";
    }
    s += "Include /etc/modsecurity/crs/crs-setup.conf\nInclude /usr/share/modsecurity-crs/rules/*.conf\n";
    // Watch mode answers 200, and the audit log only keeps 4xx/5xx: log a
    // request that reached the block score anyway (checked on the VPS).
    s += "SecRule TX:ANOMALY_SCORE \"@ge %{tx.inbound_anomaly_score_threshold}\" \"id:9990001,phase:2,pass,log,auditlog,ctl:auditEngine=On,msg:'NanoPanel WAF: attack (score %{tx.anomaly_score})'\"\n";
    s
}

/// nanopanel-security/sites/<name>.conf; None for Off (no file).
pub fn waf_site_conf(mode: WafMode, wordpress: bool) -> Option<String> {
    let file = modsec_file(mode, wordpress)?;
    Some(format!("# Managed by NanoPanel: WAF ({})\nmodsecurity on;\nmodsecurity_rules_file {NGINX_SEC_DIR}/modsec/{file};\n", mode.as_str()))
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WafStatus {
    pub installed: bool,
    /// Sites with the WAF on or detecting.
    pub sites: Vec<(String, WafMode)>,
}

// ---------------- SSH ----------------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshKey {
    pub kind: String,
    pub comment: String,
    /// `SHA256:...` as ssh-keygen -l prints it.
    pub fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshPending {
    pub old_port: u16,
    pub new_port: u16,
    /// Unix seconds; after this the old port comes back by itself.
    pub deadline: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshStatus {
    pub ports: Vec<u16>,
    pub password_login: bool,
    /// sshd's PermitRootLogin: yes, prohibit-password, no ...
    pub root_login: String,
    /// root's authorized_keys
    pub keys: Vec<SshKey>,
    pub pending: Option<SshPending>,
}

/// What NanoPanel sets for sshd, in sshd_config.d/00-nanopanel.conf (read
/// first, so it wins over cloud-init's 50-cloud-init.conf).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshConf {
    /// Empty: leave the port to sshd_config.
    pub ports: Vec<u16>,
    /// None: leave password login as the system has it.
    pub password_login: Option<bool>,
}

pub fn render_sshd(c: &SshConf) -> String {
    let mut s = String::from("# Managed by NanoPanel (Security page). Changes here are overwritten.\n");
    for p in &c.ports {
        s += &format!("Port {p}\n");
    }
    match c.password_login {
        Some(false) => s += "PasswordAuthentication no\nKbdInteractiveAuthentication no\nPermitRootLogin prohibit-password\n",
        Some(true) => s += "PasswordAuthentication yes\n",
        None => {}
    }
    s
}

pub fn parse_sshd_conf(text: &str) -> SshConf {
    let mut c = SshConf::default();
    for l in text.lines().map(str::trim).filter(|l| !l.starts_with('#')) {
        let mut it = l.split_whitespace();
        match (it.next().map(str::to_ascii_lowercase).as_deref(), it.next()) {
            (Some("port"), Some(p)) => {
                if let Ok(p) = p.parse() {
                    c.ports.push(p);
                }
            }
            (Some("passwordauthentication"), Some(v)) => c.password_login = Some(v.eq_ignore_ascii_case("yes")),
            _ => {}
        }
    }
    c
}

/// Ports SSH must never move to: web, the panel, databases and other
/// well-known services on this server.
pub fn ssh_port_ok(port: u16, panel_port: u16) -> Result<(), ValidationError> {
    const TAKEN: &[u16] = &[80, 443, 8088, 7080, 3306, 5432, 6379, 25, 53, 110, 143, 465, 587, 993, 995];
    if port == 22 {
        return Ok(());
    }
    if port < 1024 {
        return Err(other("Pick 22 or a port from 1024 to 65535."));
    }
    if port == panel_port || TAKEN.contains(&port) {
        return Err(other(format!("Port {port} is used by something else.")));
    }
    Ok(())
}

/// `sshd -T` output -> (ports, password login, root login).
pub fn parse_sshd_t(out: &str) -> (Vec<u16>, bool, String) {
    let mut ports = vec![];
    let mut pw = true;
    let mut root = String::from("prohibit-password");
    for l in out.lines() {
        let mut it = l.split_whitespace();
        match (it.next(), it.next()) {
            (Some("port"), Some(p)) => {
                if let Ok(p) = p.parse::<u16>() {
                    if !ports.contains(&p) {
                        ports.push(p);
                    }
                }
            }
            (Some("passwordauthentication"), Some(v)) => pw = v == "yes",
            (Some("permitrootlogin"), Some(v)) => root = if v == "without-password" { "prohibit-password".into() } else { v.into() },
            _ => {}
        }
    }
    if ports.is_empty() {
        ports.push(22);
    }
    (ports, pw, root)
}

/// Key types sshd accepts that we let people add.
const KEY_TYPES: &[&str] = &[
    "ssh-ed25519", "ssh-rsa", "ecdsa-sha2-nistp256", "ecdsa-sha2-nistp384", "ecdsa-sha2-nistp521",
    "sk-ssh-ed25519@openssh.com", "sk-ecdsa-sha2-nistp256@openssh.com",
];

/// One public key line: `type base64 [comment]`, no options (a line with
/// `command=` or `from=` in front is refused), comment of plain characters.
/// Returns (type, key blob, comment).
pub fn parse_public_key(line: &str) -> Result<(String, Vec<u8>, String), ValidationError> {
    let line = line.trim();
    if line.len() > 16_384 || line.contains(['\n', '\r', '\0']) {
        return Err(other("Paste one public key line (it starts with ssh-ed25519 or ssh-rsa)."));
    }
    let mut it = line.splitn(3, ' ');
    let kind = it.next().unwrap_or("");
    if !KEY_TYPES.contains(&kind) {
        return Err(other("Paste one public key line (it starts with ssh-ed25519 or ssh-rsa). The private key never leaves your computer."));
    }
    let blob = b64_decode(it.next().unwrap_or("")).ok_or_else(|| other("The key is not valid base64."))?;
    // the blob starts with its own type name
    let n = blob.get(..4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize).unwrap_or(usize::MAX);
    if blob.get(4..4usize.saturating_add(n)) != Some(kind.as_bytes()) {
        return Err(other("The key does not match its type."));
    }
    let comment = it.next().unwrap_or("").trim().to_string();
    if comment.len() > 100 || !comment.chars().all(|c| c.is_ascii_alphanumeric() || " @._-+:".contains(c)) {
        return Err(other("The key comment may only have letters, digits and @ . _ - + :"));
    }
    Ok((kind.to_string(), blob, comment))
}

pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let s = s.trim_end_matches('=');
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    if s.is_empty() || s.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for chunk in s.as_bytes().chunks(4) {
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            n |= val(c)? << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

/// Base64 without padding, as SSH fingerprints are written.
pub fn b64_encode_nopad(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        let k = c.len() + 1;
        for i in 0..k {
            s.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    s
}

// ---------------- events (alerts) ----------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SecurityEvent {
    Ban { jail: String, ip: String, ts: u64 },
    SshLogin { user: String, ip: String, method: String, ts: u64 },
    /// Something the agent did by itself (an SSH port rollback).
    Notice { text: String, ts: u64 },
}

/// `Accepted publickey for root from 1.2.3.4 port 5 ssh2: ...`
pub fn parse_ssh_accept(line: &str) -> Option<(String, String, String)> {
    let rest = line.split("Accepted ").nth(1)?;
    let mut it = rest.split_whitespace();
    let method = it.next()?.to_string();
    (it.next()? == "for").then_some(())?;
    let user = it.next()?.to_string();
    (it.next()? == "from").then_some(())?;
    let ip: std::net::IpAddr = it.next()?.parse().ok()?;
    if user.len() > 32 || !user.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
        return None;
    }
    Some((user, ip.to_string(), method))
}

/// Everything the Security page shows from the agent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecuritySettings {
    pub brute_force: BruteForce,
    pub web: WebShield,
}

/// Everything the Security page shows from the agent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityInfo {
    pub settings: SecuritySettings,
    pub ssh: SshStatus,
    pub waf: WafStatus,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brute_force_limits() {
        assert!(BruteForce::default().validate().is_ok());
        assert!(BruteForce { ban_minutes: 0, ..Default::default() }.validate().is_err());
        assert!(BruteForce { max_retry: 1, ..Default::default() }.validate().is_err());
        assert!(BruteForce { ignore: vec!["1.2.3.4; rm".into()], ..Default::default() }.validate().is_err());
        assert!(BruteForce { ignore: vec!["45.248.151.0/24".into()], ..Default::default() }.validate().is_ok());
    }

    #[test]
    fn jail_has_all_jails_and_settings() {
        let bf = BruteForce { ban_minutes: 120, find_minutes: 15, max_retry: 4, ignore: vec!["10.0.0.0/8".into()], repeat_offenders: true };
        let j = jail_conf(8443, &[22, 2222], &bf);
        assert!(j.contains("bantime = 120m\nfindtime = 15m\nmaxretry = 4\nignoreip = 127.0.0.1/8 ::1 10.0.0.0/8 173.245.48.0/20 "));
        // Ubuntu defaults every jail to the journal: file jails must say auto
        for jail in ["nanopanel-wordpress", "nanopanel-flood", "nanopanel-scan", "recidive"] {
            let block = j.split(&format!("[{jail}]\n")).nth(1).unwrap().split("\n\n").next().unwrap();
            assert!(block.contains("backend = auto"), "{jail}");
        }
        assert!(j.contains("[sshd]\nenabled = true\nbackend = systemd\nport = 22,2222\n"));
        for name in ["[nanopanel]", "[nanopanel-wordpress]", "[nanopanel-flood]", "[nanopanel-scan]", "[recidive]"] {
            assert!(j.contains(name), "{name}");
        }
        assert!(j.contains("nanopanel[name=%(__name__)s]"));
        assert!(!jail_conf(8443, &[22], &BruteForce { repeat_offenders: false, ..bf }).contains("[recidive]"));
    }

    #[test]
    fn nginx_shield_renders() {
        let off = WebShield::default();
        let h = nginx_http_conf(&off);
        assert!(!h.contains("set_real_ip_from"));
        assert!(h.contains("limit_req_zone $np_req_key zone=np_req:10m rate=10r/s;"));
        assert!(h.contains(&format!("include {NGINX_SEC_DIR}/banned.list;")));
        assert_eq!(nginx_site_rules(&off), "# Managed by NanoPanel (Security page)\nif ($np_banned) {\n    return 403;\n}\n");
        let on = WebShield { cloudflare_real_ip: true, rate_limit: true, requests_per_second: 5, burst: 20, logins_per_minute: 6, block_bad_bots: true };
        let h = nginx_http_conf(&on);
        assert!(h.contains("set_real_ip_from 173.245.48.0/20;") && h.contains("real_ip_header CF-Connecting-IP;"));
        assert!(h.contains("rate=6r/m;"));
        let r = nginx_site_rules(&on);
        assert!(r.contains("limit_req zone=np_req burst=20 nodelay;") && r.contains("return 444;"));
        assert!(WebShield { requests_per_second: 0, ..on }.validate().is_err());
    }

    #[test]
    fn banned_list_only_ips() {
        let s: BTreeSet<String> = ["1.2.3.4", "2001:db8::1", "1.2.3.4; }", "evil"].iter().map(|s| s.to_string()).collect();
        let l = banned_list(&s);
        assert!(l.contains("1.2.3.4 1;\n") && l.contains("2001:db8::1 1;\n"));
        assert!(!l.contains("evil") && !l.contains("}"));
    }

    #[test]
    fn waf_confs() {
        assert_eq!(waf_site_conf(WafMode::Off, false), None);
        let d = waf_site_conf(WafMode::Detect, true).unwrap();
        assert!(d.contains("modsecurity on;") && d.contains("modsec/detect-wordpress.conf;"));
        assert!(waf_site_conf(WafMode::On, false).unwrap().contains("modsec/on.conf;"));
        assert!(modsec_main(WafMode::On, false).contains("\nSecRuleEngine On\n"));
        assert!(modsec_main(WafMode::Detect, false).contains("\nSecRuleEngine DetectionOnly\n"));
        assert!(modsec_main(WafMode::Detect, true).contains("crs_exclusions_wordpress=1"));
        let m = modsec_main(WafMode::On, false);
        assert!(m.find("crs-setup.conf").unwrap() < m.find("rules/*.conf").unwrap());
        assert!(m.find("rules/*.conf").unwrap() < m.find("id:9990001").unwrap());
        assert_eq!(WafMode::parse("detect"), Some(WafMode::Detect));
        assert_eq!(WafMode::parse("bogus"), None);
    }

    #[test]
    fn sshd_conf_roundtrip() {
        let c = SshConf { ports: vec![22, 2222], password_login: Some(false) };
        let t = render_sshd(&c);
        assert!(t.contains("Port 22\nPort 2222\nPasswordAuthentication no\n"));
        assert_eq!(parse_sshd_conf(&t), c);
        assert_eq!(render_sshd(&SshConf::default()).lines().count(), 1);
        let (p, pw, root) = parse_sshd_t("port 2222\nport 22\npasswordauthentication no\npermitrootlogin without-password\n");
        assert_eq!((p, pw, root.as_str()), (vec![2222, 22], false, "prohibit-password"));
    }

    #[test]
    fn ssh_ports_checked() {
        assert!(ssh_port_ok(22, 8443).is_ok());
        assert!(ssh_port_ok(2222, 8443).is_ok());
        assert!(ssh_port_ok(8443, 8443).is_err());
        assert!(ssh_port_ok(3306, 8443).is_err());
        assert!(ssh_port_ok(80, 8443).is_err());
        assert!(ssh_port_ok(1000, 8443).is_err());
    }

    #[test]
    fn public_keys() {
        // a real ed25519 public key
        let k = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGyL9BjEn8bXHQ7c3EzTxkRZ8L8o4YvZ0sP4m1Yq2J9k me@laptop";
        let (t, blob, c) = parse_public_key(k).unwrap();
        assert_eq!((t.as_str(), c.as_str(), blob.len()), ("ssh-ed25519", "me@laptop", 51));
        assert!(parse_public_key("command=\"rm -rf /\" ssh-ed25519 AAAA").is_err());
        assert!(parse_public_key("ssh-rsa AAAAC3NzaC1lZDI1NTE5AAAAIGyL9BjEn8bXHQ7c3EzTxkRZ8L8o4YvZ0sP4m1Yq2J9k").is_err());
        assert!(parse_public_key("-----BEGIN OPENSSH PRIVATE KEY-----").is_err());
        assert!(parse_public_key(&format!("{k}\nssh-ed25519 AAAA")).is_err());
        assert!(parse_public_key("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGyL9BjEn8bXHQ7c3EzTxkRZ8L8o4YvZ0sP4m1Yq2J9k bad;comment").is_err());
        assert_eq!(b64_encode_nopad(b"hello"), "aGVsbG8");
        assert_eq!(b64_decode("aGVsbG8=").unwrap(), b"hello");
    }

    #[test]
    fn ssh_accept_lines() {
        assert_eq!(
            parse_ssh_accept("Accepted publickey for root from 45.248.151.25 port 50122 ssh2: ED25519 SHA256:x"),
            Some(("root".into(), "45.248.151.25".into(), "publickey".into()))
        );
        assert_eq!(parse_ssh_accept("Failed password for root from 1.2.3.4 port 1 ssh2"), None);
        assert_eq!(parse_ssh_accept("Accepted password for r$(x) from 1.2.3.4 port 1 ssh2"), None);
    }
}
