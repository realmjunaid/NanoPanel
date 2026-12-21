// Typed client for the NanoPanel API. Types mirror crates/web-api.

export class ApiError extends Error {
  status: number;
  code: string;
  hint?: string;
  constructor(status: number, code: string, message: string, hint?: string) {
    super(message);
    this.status = status;
    this.code = code;
    this.hint = hint;
  }
}

async function request<T>(method: string, path: string, body?: unknown): Promise<T> {
  const headers: Record<string, string> = {};
  if (method !== "GET") headers["X-NanoPanel"] = "1";
  if (body !== undefined) headers["Content-Type"] = "application/json";
  let res: Response;
  try {
    res = await fetch(`/api${path}`, {
      method,
      headers,
      body: body === undefined ? undefined : JSON.stringify(body),
      credentials: "same-origin",
    });
  } catch {
    throw new ApiError(0, "network", "Cannot reach the panel.", "Check your connection and try again.");
  }
  const text = await res.text();
  const data = text ? JSON.parse(text) : null;
  if (!res.ok) {
    throw new ApiError(res.status, data?.error ?? "error", data?.message ?? `Request failed (${res.status}).`, data?.hint);
  }
  return data as T;
}

/** Upload a file as the raw request body, reporting progress (0-1). */
export function upload<T>(path: string, file: Blob, onProgress?: (f: number) => void, contentType = "application/zip"): Promise<T> {
  return new Promise((resolve, reject) => {
    const x = new XMLHttpRequest();
    x.open("POST", `/api${path}`);
    x.setRequestHeader("X-NanoPanel", "1");
    x.setRequestHeader("Content-Type", contentType);
    x.upload.onprogress = (e) => { if (e.lengthComputable) onProgress?.(e.loaded / e.total); };
    x.onerror = () => reject(new ApiError(0, "network", "The upload failed.", "Check your connection and try again."));
    x.onload = () => {
      let data: { error?: string; message?: string; hint?: string } | null = null;
      try { data = x.responseText ? JSON.parse(x.responseText) : null; } catch { /* not json */ }
      if (x.status >= 200 && x.status < 300) resolve(data as T);
      else reject(new ApiError(x.status, data?.error ?? "error", data?.message ?? `Upload failed (${x.status}).`, data?.hint));
    };
    x.send(file);
  });
}

export const api = {
  get: <T,>(p: string) => request<T>("GET", p),
  post: <T,>(p: string, b: unknown = {}) => request<T>("POST", p, b),
  put: <T,>(p: string, b: unknown) => request<T>("PUT", p, b),
  del: <T,>(p: string, b?: unknown) => request<T>("DELETE", p, b),
};

export interface SetupStatus { needs_setup: boolean; product: string }
export interface Me { username: string; two_factor_enabled: boolean; product: string; version: string }
export interface LoginResp { ok: boolean; two_factor_token?: string }
export interface Session { id: string; created_at: number; last_seen_at: number; ip: string; user_agent: string; current: boolean }
export interface TotpSetup { secret: string; otpauth_url: string; qr_svg: string }
export interface ServerStats {
  hostname: string; os: string; kernel: string; cpu_cores: number; cpu_percent: number;
  load: [number, number, number]; mem_total: number; mem_used: number; swap_total: number; swap_used: number;
  disk_total: number; disk_used: number; uptime_secs: number;
}
export type ServiceState = "active" | "inactive" | "failed" | "activating" | "not_installed" | "unknown";
export interface ServiceInfo { service: string; label: string; state: ServiceState }
export interface ServicesResp { agent_ok: boolean; services: ServiceInfo[] }
export interface AuditRow { id: number; ts: number; actor: string; action: string; target: string; ip: string; ok: boolean; detail: string }
export interface TelegramView { configured: boolean; chat_id: string | null; token_set: boolean }
export interface PanelDomainView {
  domain: string | null;
  ssl: boolean;
  panel_port: number;
  url: string | null;
  dns: DnsHost | null;
  cert: CertInfo;
  cloudflare_available: boolean;
  server_ips: string[];
}

export type SiteKind = "static" | "wordpress" | "laravel" | "node" | "python" | "rust" | "bot";
export const isApp = (k: SiteKind) => k === "node" || k === "python" || k === "rust" || k === "bot";
export type NodeVersion = "18" | "20" | "22" | "24";
export interface AppSpec {
  node: NodeVersion | null; install_cmd: string; build_cmd: string; start_cmd: string;
  port_a: number; port_b: number; health_path: string; worker_cmd: string; scheduler_cmd: string; active: "a" | "b";
}
export type ReleaseState = "running" | "ok" | "failed";
export interface CommitRef { repo: string; branch: string; sha: string; message: string }
export interface ReleaseInfo { id: string; created_at: number; state: ReleaseState; message: string; live: boolean; commit?: CommitRef }
export interface DeployProgress { release: ReleaseInfo; log: string }
export interface AppRunState { state: ServiceState; release: string | null; port: number | null; memory: number | null; since: number | null; worker?: ServiceState | null; scheduler?: ServiceState | null }
export interface EnvVar { key: string; value: string }
export type PhpVersion = "7.4" | "8.0" | "8.1" | "8.2" | "8.3" | "8.4";
export interface DomainView { domain: string; primary: boolean }
export type BotPlatform = "telegram" | "discord";
export interface Site {
  name: string; display_name: string; kind: SiteKind; kind_label: string; bot_platform: BotPlatform | null; php: PhpVersion | null; www_redirect: boolean;
  upload_mb: number; max_exec_secs: number; php_memory_mb: number; redis: boolean; staging_of: string | null; stagings: string[]; folder: string | null;
  primary_domain: string; domains: DomainView[];
  linux_user: string; home: string; created_at: number; ssl: boolean; cert_expires_at: number | null;
  app: AppSpec | null;
  limits: ResourceLimits;
}
export type Preset = "tiny" | "small" | "medium" | "large" | "unlimited" | "custom";
export interface ResourceLimits {
  preset: Preset; memory_mb: number; cpu_percent: number; tasks: number; nofile: number; io_weight: number; disk_mb: number;
  build_memory_mb: number; build_cpu_percent: number; build_timeout_secs: number;
}
export interface Capacity { ram_total_mb: number; reserve_mb: number; other_apps_mb: number; available_mb: number; cpu_cores: number; other_apps_cpu_percent: number }
export interface LimitsView { limits: ResourceLimits; defaults: ResourceLimits; presets: ResourceLimits[]; capacity: Capacity; per_process: boolean }
export interface ResourceUsage {
  source: string; memory_bytes: number; cpu_percent: number; tasks: number; disk_bytes: number | null; disk_checked_at: number | null;
  oom_kills: number; cpu_throttled_usec: number;
}
export interface CertInfo { exists: boolean; not_after: number | null; names: string[] }
export interface SslView { ssl: boolean; cert: CertInfo; missing: string[]; cloudflare_available: boolean }
export type AiScope = "read" | "operate" | "full";
export interface AiKey { id: number; name: string; prefix: string; scope: AiScope; created_at: number; last_used_at: number | null; expires_at: number | null }
export interface AiKeyCreated extends AiKey { key: string }
export interface AcmeView { email: string | null; cloudflare_token_set: boolean }
export interface WebStackResp { agent_ok: boolean; stack: { nginx: boolean; openlitespeed: boolean; php: PhpVersion[]; node: NodeVersion[]; python: boolean } | null; server_ips: string[] }
export interface DnsHost { host: string; addresses: string[]; points_here: boolean; cloudflare: boolean; reached: boolean }

/** One line about where a domain leads, from the panel's DNS check and test request. */
export function dnsText(h: DnsHost): string {
  if (h.points_here) return "points to this server";
  if (h.reached) return h.cloudflare ? "connected through the Cloudflare proxy (test request reached this server)" : "connected through a proxy (test request reached this server)";
  if (!h.addresses.length) return "no DNS record yet";
  if (h.cloudflare) return "behind the Cloudflare proxy, but the test request did not reach this server (check the A record in Cloudflare)";
  return `points to ${h.addresses.join(", ")}, not this server`;
}
export interface DnsResp { server_ips: string[]; hosts: DnsHost[] }
export type BackupReason = "manual" | "pre_delete" | "pre_restore" | "pre_change" | "scheduled";
export interface Backup { file: string; size: number; created_at: number; reason: BackupReason }

// Phase 6: MariaDB and WordPress
/** `versions`: major versions that can be installed (PostgreSQL only; the first is the system's own). */
export interface DbServer { installed: boolean; running: boolean; version: string | null; versions?: number[] }
export interface MariadbSettings {
  max_connections: number; buffer_pool_mb: number; max_allowed_packet_mb: number; wait_timeout: number;
  slow_query_log: boolean; long_query_ms: number; tmp_table_mb: number; flush_log: "safe" | "faster"; performance_schema: boolean;
}
export interface NumRange { min: number; max: number }
export interface MariadbLive {
  uptime_secs: number; connections: number; max_connections: number; max_used_connections: number; slow_queries: number;
  pool_read_requests: number; pool_reads: number; values: [string, string][];
  databases: { name: string; size_bytes: number; connections: number; limit: number | null }[];
}
export interface MariadbPage {
  installed: boolean; running: boolean; version: string | null; ram_mb: number; config_file: string;
  settings: MariadbSettings; complete: boolean; recommended: MariadbSettings; db_limit: number; restart_needed: string[];
  live: MariadbLive | null; panel_databases: number;
  ranges: Record<"max_connections" | "buffer_pool_mb" | "max_allowed_packet_mb" | "wait_timeout" | "long_query_ms" | "tmp_table_mb" | "db_limit", NumRange>;
}
export interface PgSettings {
  max_connections: number; shared_buffers_mb: number; effective_cache_mb: number; work_mem_mb: number; maintenance_mem_mb: number;
  statement_timeout_s: number; idle_tx_timeout_s: number; slow_query_log: boolean; slow_query_ms: number;
}
export interface PgLive {
  uptime_secs: number; connections: number; max_connections: number; idle_in_transaction: number; cache_hits: number; cache_reads: number;
  autovacuum: boolean; data_dir: string; longest: { pid: number; database: string; seconds: number; query: string } | null; values: [string, string][];
  databases: { name: string; size_bytes: number; connections: number; limit: number | null; dead_rows: number; last_autovacuum: number | null; vacuum_overdue: number }[];
}
export interface PgPage {
  installed: boolean; running: boolean; version: string | null; ram_mb: number; config_file: string;
  settings: PgSettings; complete: boolean; recommended: PgSettings; db_limit: number; restart_needed: string[];
  live: PgLive | null; panel_databases: number; panel_names: string[];
  ranges: Record<Exclude<keyof PgSettings, "slow_query_log"> | "db_limit", NumRange>;
  /** Major version of the newest pg_restore on the server (0: none). */
  restore_tools?: number;
}
export interface DbView { site: string; engine?: "mysql" | "postgres"; standalone?: boolean; connected_to?: string | null; name: string; user: string; size_bytes: number; tables: number; created_at: number }
export interface DbCreated { name: string; user: string; password: string; host: string; port?: number; url?: string }
export interface TableInfo { name: string; rows: number; size_bytes: number; engine: string }
export type WpAction =
  | { action: "info" }
  | { action: "search_replace"; from: string; to: string; dry_run: boolean }
  | { action: "core_update" }
  | { action: "plugin_update_all" }
  | { action: "reset_password"; user: string; password: string }
  | { action: "list_admins" };
export interface OkMsg { ok: boolean; message: string }

// Phase 9: monitoring
export interface MetricSeries {
  range: string; step: number; ts: number[];
  cpu: number[]; mem: number[]; disk: (number | null)[]; net_rx: number[]; net_tx: number[]; load1: number[]; tasks: number[];
  requests: number[]; bandwidth: number[]; errors: number[]; up: (number | null)[];
}
export interface SiteLatest { name: string; cpu: number; memory_bytes: number; disk_bytes: number | null; tasks: number; app_state: ServiceState | null; restarts: number; since: number | null; at: number }
export interface SiteOverview { name: string; kind: SiteKind; latest: SiteLatest | null; requests_24h: number; errors_24h: number; bytes_24h: number; uptime_24h: number | null }
export interface MonitoringOverview { interval_secs: number; sites: SiteOverview[] }

// Phase 10: off-server backups
export type Frequency = "off" | "daily" | "weekly";
export interface BackupSchedule { frequency: Frequency; hour: number; weekday: number; keep_local: number; keep_remote: number; remote: boolean }
export interface BackupStatus {
  last_run_at: number | null; last_ok: boolean | null; last_error: string | null; last_file: string | null;
  last_remote_at: number | null; verified_at: number | null; verify_ok: boolean | null; verify_message: string | null;
}
export interface BackupOwner { name: string; kind: SiteKind | null; schedule: BackupSchedule; next_run: number | null; status: BackupStatus }
export type S3Provider = "aws" | "cloudflare" | "backblaze" | "wasabi" | "other";
export type StorageKind =
  | { type: "s3"; provider: S3Provider; endpoint: string; region: string; bucket: string; access_key: string }
  | { type: "drive"; folder_id: string }
  | { type: "folder"; path: string };
export interface StorageView { configured: boolean; describe: string | null; prefix: string; kind: StorageKind | null; key_created_at: number | null }
export interface StorageSaved { message: string; storage: StorageView; recovery_key: string | null }
export interface BackupOverview { storage: StorageView; panel: BackupOwner; sites: BackupOwner[]; verify_every_days: number }
export interface RemoteFile { file: string; size: number; created_at: number }
export interface PanelFiles { local: Backup[]; remote: RemoteFile[] }
export interface Msg { message: string }

// Phase 11: server page
export type Proto = "tcp" | "udp";
export interface OpenPort { port: number; proto: Proto; note: string }
export interface FirewallReq { panel_from: string[]; tailscale: boolean; extra: OpenPort[] }
export interface FirewallView {
  status: { installed: boolean; active: boolean; ssh_port: number; rules: string[] };
  config: FirewallReq | null; panel_port: number; your_ip: string;
}
export interface Jail { name: string; currently_failed: number; total_banned: number; banned: string[] }
export interface Fail2banStatus { installed: boolean; running: boolean; jails: Jail[] }
export interface BruteForce { ban_minutes: number; find_minutes: number; max_retry: number; ignore: string[]; repeat_offenders: boolean }
export interface WebShield {
  cloudflare_real_ip: boolean; rate_limit: boolean; requests_per_second: number; burst: number; logins_per_minute: number; block_bad_bots: boolean;
}
export interface SshKey { kind: string; comment: string; fingerprint: string }
export interface SshStatus {
  ports: number[]; password_login: boolean; root_login: string; keys: SshKey[];
  pending: { old_port: number; new_port: number; deadline: number } | null;
}
export type WafMode = "off" | "detect" | "on";
export interface SecurityView {
  settings: { brute_force: BruteForce; web: WebShield };
  ssh: SshStatus;
  waf: { installed: boolean; sites: [string, WafMode][] };
  alerts: { ssh_login: boolean; bans: boolean };
  panel_port: number; your_ip: string; behind_cloudflare: boolean;
  sites: { name: string; kind: string; waf: WafMode }[];
}
export interface SwapStatus { total_bytes: number; used_bytes: number; panel_swap_bytes: number | null; other: string[]; swappiness: number; disk_free_bytes: number }
export interface UpdatesStatus {
  auto_enabled: boolean; unattended_installed: boolean; pending: number; security: number; packages: string[];
  reboot_required: boolean; reboot_packages: string[]; checked_at: number | null;
}
export interface JournalStatus { disk_bytes: number; max_mb: number | null }

// Phase 12: Redis, clone and staging
export interface RedisStatus { installed: boolean; configured: boolean; running: boolean; max_mb: number | null; used_bytes: number | null; version: string | null; sites: string[] }
export interface ClamavLastScan { ts: number; target: string; ok: boolean; detail: string }
export interface ClamavStatus {
  installed: boolean; running: boolean; freshclam_running: boolean; db_date: string | null; db_version: number | null;
  memory_bytes: number | null; mem_available_mb: number | null; need_mb: number;
  last_scan: ClamavLastScan | null; auto_hours: number; scanning: string[];
}
export interface SiteClamav { installed: boolean; running: boolean; auto_hours: number | null; server_hours: number; last_scan: ClamavLastScan | null; scanning: boolean }
export interface SiteRedis { enabled: boolean; host: string; port: number; username: string; prefix: string; wordpress: boolean; password: string | null; message?: string }

// Phase 13: self-update
export interface UpdateManifest { version: string; url: string; sha256: string; notes: string }
export interface UpdateResult { from: string; to: string; ok: boolean; message: string; at: number }
export interface UpdateView {
  current: string; source: string | null;
  check: { checked_at: number; manifest: UpdateManifest | null; error: string | null } | null;
  available: UpdateManifest | null;
  agent: { agent_version: string; pending: { from: string; to: string; at: number } | null; last: UpdateResult | null; previous: string | null } | null;
}

// Folders (group sites and apps on the Projects page)
export interface Folder { name: string; description: string; created_at: number; sites: number }

// ---- container projects (rootless Podman) ----
export type AgentTemplate = "n8n" | "hermes" | "openclaw";
export type ContainerKind = "compose" | "agent";
export type ContainerAction = "up" | "down" | "restart" | "pull" | "rebuild" | "update";
export interface RuntimeStatus {
  installed: boolean; version: string; missing: string[]; root_api_off: boolean; delegation: boolean;
  delegated_controllers: string[]; userns_restricted: boolean; userns_allowed: boolean; firewall: boolean; problems: string[];
}
export interface SecretView { name: string; label: string; set: boolean; generated: boolean; required: boolean }
export interface CatalogEntry { id: string; label: string; description: string; kind: "compose" | "agent" }
export interface CatalogCompose { compose: string; env: string; port: number }
export interface TemplateView { id: AgentTemplate; label: string; version: string; image: string; secrets: SecretView[]; settings: string[] }
export interface ContainerProject {
  name: string; display_name: string; kind: ContainerKind; kind_label: string;
  template: AgentTemplate | null; template_label: string | null; version: string | null;
  port: number; primary_domain: string; domains: string[]; www_redirect: boolean; ssl: boolean; cert_expires_at: number | null;
  limits: ResourceLimits; settings: [string, string][]; secrets: SecretView[]; public_paths: string[];
  folder: string | null; linux_user: string; home: string; created_at: number;
}
export interface ServiceStatus {
  name: string; state: string; sub: string; health: string; restarts: number;
  memory_bytes: number; memory_limit_bytes: number; cpu_percent: number; cpu_limit_percent: number;
  pids: number; pids_limit: number; oom_kills: number; cpu_throttled_usec: number;
}
export interface ProjectStatus { running: boolean; services: ServiceStatus[]; disk_bytes: number }

// ---- bandwidth ----
export interface BandwidthPlan { quota_gb: number; reset_day: number }
export interface TrafficDay { ts: number; rx: number; tx: number }
export interface ProjectTraffic { name: string; kind: "site" | "container"; sent: number; limit_gb: number; stop: boolean; paused: boolean }
export interface TrafficOverview {
  plan: BandwidthPlan; period_start: number; period_end: number; port_mbps: number | null;
  rx: number; tx: number; today_rx: number; today_tx: number; daily: TrafficDay[]; projects: ProjectTraffic[];
}
export interface BandwidthLimit { monthly_gb: number; stop: boolean }
export interface ProjectBandwidth { limit: BandwidthLimit; paused: boolean; sent: number; period_start: number; period_end: number; daily: TrafficDay[] }
