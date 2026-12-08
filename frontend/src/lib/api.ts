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

export type SiteKind = "static" | "wordpress" | "laravel";
export type PhpVersion = "7.4" | "8.0" | "8.1" | "8.2" | "8.3" | "8.4";
export interface DomainView { domain: string; primary: boolean }
export interface Site {
  name: string; kind: SiteKind; kind_label: string; php: PhpVersion | null; www_redirect: boolean;
  upload_mb: number; max_exec_secs: number; primary_domain: string; domains: DomainView[];
  linux_user: string; home: string; created_at: number; ssl: boolean; cert_expires_at: number | null;
}
export interface CertInfo { exists: boolean; not_after: number | null; names: string[] }
export interface SslView { ssl: boolean; cert: CertInfo; missing: string[]; cloudflare_available: boolean }
export interface AcmeView { email: string | null; cloudflare_token_set: boolean }
export interface WebStackResp { agent_ok: boolean; stack: { nginx: boolean; openlitespeed: boolean; php: PhpVersion[] } | null; server_ips: string[] }
export interface DnsHost { host: string; addresses: string[]; points_here: boolean }
export interface DnsResp { server_ips: string[]; hosts: DnsHost[] }
export type BackupReason = "manual" | "pre_delete" | "pre_restore" | "pre_change";
export interface Backup { file: string; size: number; created_at: number; reason: BackupReason }
