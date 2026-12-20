import { lazy, Suspense, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useNavigate } from "@tanstack/react-router";
import { ArrowLeft, Archive, CheckCircle2, Download, Globe, Lock, LockOpen, RefreshCw, Star, Trash2, XCircle } from "lucide-react";
import { api, dnsText, isApp, type Backup, type BotPlatform, type DnsResp, type Folder, type PhpVersion, type Site, type SslView, type WebStackResp } from "../lib/api";
import { Badge, Button, Card, CardTitle, ConfirmDialog, EmptyState, ErrorBox, Field, Input, Select, Skeleton, Tabs, Toggle, useToast } from "../components/ui";
import { kindColor } from "../lib/brand";
import { KindIcon } from "../components/KindIcon";
import { BotPlatformPicker, botLabel } from "../components/BotPlatform";
import { DnsRecordsButton } from "../components/DnsRecords";
import { cn, formatBytes, formatTime, timeAgo } from "../lib/utils";
import { AppOverview, AppSettings, Deploy, Environment } from "./AppTabs";
import { ClamavProjectCard } from "../components/ClamavCards";
import { CronTab, EnvFileTab, FilesTab, LogsTab, type LogSel } from "./Files";
import { type BackupTarget, SiteBackupSchedule, SiteRemoteBackups, UploadBackupButton } from "./Backups";
import { DatabaseTab, WordPressTab } from "./Databases";
import { AppAdminTab } from "./AppAdmin";
import { ClearCacheCard, CopyCard, RedisCard, StagingBanner } from "./ProjectExtras";

const Resources = lazy(() => import("./Resources").then((m) => ({ default: m.Resources })));

type Tab = "Overview" | "WordPress" | "Admin" | "Deploy" | "Environment" | "Files" | "Cron" | "Logs" | "Domains" | "Database" | "Resources" | "Backups" | "Settings";
function tabsFor(site: Site): Tab[] {
  if (site.kind === "bot") return ["Overview", "Deploy", "Environment", "Logs", "Files", "Cron", "Database", "Resources", "Backups", "Settings"];
  if (isApp(site.kind)) return ["Overview", "Deploy", "Admin", "Environment", "Logs", "Files", "Cron", "Domains", "Database", "Resources", "Backups", "Settings"];
  if (site.kind === "wordpress") return ["Overview", "WordPress", "Files", "Logs", "Cron", "Domains", "Database", "Resources", "Backups", "Settings"];
  // static: deploy from GitHub or a zip, or upload files by hand
  if (site.kind === "static") return ["Overview", "Deploy", "Files", "Logs", "Domains", "Resources", "Backups", "Settings"];
  // Laravel: deploy from GitHub or a zip, or upload files by hand
  return ["Overview", "Deploy", "Admin", "Files", "Environment", "Logs", "Cron", "Domains", "Database", "Resources", "Backups", "Settings"];
}

function Dns({ site }: { site: Site }) {
  const q = useQuery({ queryKey: ["dns", site.name, site.domains.length, site.www_redirect], queryFn: () => api.get<DnsResp>(`/sites/${site.name}/dns`) });
  return (
    <Card>
      <CardTitle icon={<Globe className="size-4" />} action={
        <div className="flex gap-2">
          {q.data && <DnsRecordsButton hosts={q.data.hosts.map((h) => h.host)} serverIps={q.data.server_ips} />}
          <Button variant="ghost" aria-label="Check DNS again" onClick={() => q.refetch()} loading={q.isFetching}><RefreshCw className="size-4" /></Button>
        </div>
      }>DNS</CardTitle>
      {q.error ? <ErrorBox error={q.error} /> : !q.data ? <Skeleton className="h-16" /> : (
        <ul className="space-y-2" data-testid="dns">
          {q.data.hosts.map((h) => (
            <li key={h.host} className="flex items-center gap-2 text-sm">
              {h.points_here || h.reached ? <CheckCircle2 className="size-4 shrink-0 text-ok" /> : <XCircle className="size-4 shrink-0 text-warn" />}
              <span className="font-medium">{h.host}</span>
              <span className="truncate text-[var(--muted)]" title={h.addresses.join(", ")}>{dnsText(h)}</span>
            </li>
          ))}
          <li className="pt-1 text-xs text-[var(--muted)]" data-testid="server-ips">
            This server: {q.data.server_ips.length ? q.data.server_ips.join(", ") : "address not found"}
          </li>
        </ul>
      )}
    </Card>
  );
}

function Overview({ site }: { site: Site }) {
  return (
    <div className="grid gap-6 lg:grid-cols-2">
      <Card>
        <CardTitle>Details</CardTitle>
        <dl className="space-y-2 text-sm">
          {[
            ["Type", site.kind === "bot" ? botLabel(site.bot_platform, site.kind_label) : site.kind_label],
            ["Primary domain", site.primary_domain],
            ...(site.php ? [["PHP", site.php]] : []),
            ["Served by", site.kind === "static" ? "Nginx" : "Nginx → OpenLiteSpeed"],
            ["HTTPS", site.ssl ? `on${site.cert_expires_at ? `, expires ${new Date(site.cert_expires_at * 1000).toLocaleDateString()}` : ""}` : "off (Domains tab)"],
            ["Linux user", site.linux_user],
            ["Files", `${site.home}/${site.kind === "laravel" ? "app" : "public"}`],
            ["Created", formatTime(site.created_at)],
          ].map(([k, v]) => (
            <div key={k} className="flex justify-between gap-3"><dt className="text-[var(--muted)]">{k}</dt><dd className="truncate font-medium">{v}</dd></div>
          ))}
        </dl>
        <a href={`${site.ssl ? "https" : "http"}://${site.primary_domain}`} target="_blank" rel="noreferrer noopener" className="mt-4 inline-flex min-h-[var(--ctl-h)] items-center text-sm font-medium text-accent">
          Open {site.primary_domain} ↗
        </a>
      </Card>
      <Dns site={site} />
    </div>
  );
}

function Ssl({ site }: { site: Site }) {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["ssl", site.name, site.ssl, site.domains.length], queryFn: () => api.get<SslView>(`/sites/${site.name}/ssl`) });
  const [method, setMethod] = useState<"http" | "cloudflare">("http");
  const [skipDns, setSkipDns] = useState(false);
  const done = (s: Site) => { qc.setQueryData(["site", site.name], s); qc.invalidateQueries({ queryKey: ["ssl", site.name] }); };
  const issue = useMutation({
    mutationFn: () => api.post<Site>(`/sites/${site.name}/ssl`, { method, skip_dns_check: skipDns }),
    onSuccess: (s) => { done(s); toast("ok", "HTTPS is on."); },
  });
  const off = useMutation({
    mutationFn: () => api.del<Site>(`/sites/${site.name}/ssl`),
    onSuccess: (s) => { done(s); toast("ok", "HTTPS turned off."); },
    onError: (e: Error) => toast("error", e.message),
  });
  const days = q.data?.cert.not_after ? Math.floor((q.data.cert.not_after * 1000 - Date.now()) / 86400000) : null;
  return (
    <Card>
      <CardTitle icon={site.ssl ? <Lock className="size-4 text-ok" /> : <LockOpen className="size-4" />}
        action={site.ssl ? <Badge tone={days !== null && days < 14 ? "amber" : "green"}>HTTPS on</Badge> : <Badge>HTTP only</Badge>}>
        SSL certificate
      </CardTitle>
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !q.data ? <Skeleton className="h-24" /> : (
        <div className="space-y-4" data-testid="ssl">
          {q.data.cert.exists && (
            <dl className="space-y-1 text-sm">
              <div className="flex justify-between gap-2"><dt className="text-[var(--muted)]">Expires</dt>
                <dd>{q.data.cert.not_after ? `${formatTime(q.data.cert.not_after)} (${days} days)` : "unknown"}</dd></div>
              <div className="flex justify-between gap-2"><dt className="text-[var(--muted)]">Covers</dt><dd className="text-right break-all">{q.data.cert.names.join(", ")}</dd></div>
              <p className="text-xs text-[var(--muted)]">Renews automatically about 30 days before it expires.</p>
            </dl>
          )}
          {q.data.missing.length > 0 && (
            <ErrorBox error={{ message: `The certificate does not cover: ${q.data.missing.join(", ")}`, hint: "Press Issue certificate to update it." }} />
          )}
          <fieldset className="space-y-2">
            <legend className="mb-1 text-sm font-medium">How to prove you own the domain</legend>
            <label className="flex min-h-[var(--ctl-h)] items-center gap-2 text-sm"><input type="radio" name="m" checked={method === "http"} onChange={() => setMethod("http")} className="size-4" /> HTTP (domain must point to this server)</label>
            <label className={cn("flex min-h-[var(--ctl-h)] items-center gap-2 text-sm", !q.data.cloudflare_available && "opacity-50")}>
              <input type="radio" name="m" checked={method === "cloudflare"} disabled={!q.data.cloudflare_available} onChange={() => setMethod("cloudflare")} className="size-4" />
              Cloudflare DNS {q.data.cloudflare_available ? "" : "(add an API token in Settings)"}
            </label>
          </fieldset>
          {method === "http" && <Toggle id="skipdns" checked={skipDns} onChange={setSkipDns} label="Skip the DNS check (only if you are sure)" />}
          {issue.error && <ErrorBox error={issue.error} />}
          <div className="flex flex-wrap gap-2">
            <Button onClick={() => issue.mutate()} loading={issue.isPending}><Lock className="size-4" /> {q.data.cert.exists ? "Renew / update certificate" : "Issue certificate"}</Button>
            {site.ssl && <Button variant="ghost" onClick={() => off.mutate()} loading={off.isPending}>Turn HTTPS off</Button>}
          </div>
          {issue.isPending && <p className="text-xs text-[var(--muted)]">Talking to Let's Encrypt. This can take up to a minute.</p>}
        </div>
      )}
    </Card>
  );
}

function Domains({ site }: { site: Site }) {
  const qc = useQueryClient();
  const toast = useToast();
  const [d, setD] = useState("");
  const update = (s: Site) => qc.setQueryData(["site", site.name], s);
  const add = useMutation({ mutationFn: () => api.post<Site>(`/sites/${site.name}/domains`, { domain: d }), onSuccess: (s) => { update(s); setD(""); toast("ok", "Domain added."); } });
  const remove = useMutation({ mutationFn: (x: string) => api.del<Site>(`/sites/${site.name}/domains/${x}`), onSuccess: (s) => { update(s); toast("ok", "Domain removed."); }, onError: (e: Error) => toast("error", e.message) });
  const primary = useMutation({ mutationFn: (x: string) => api.post<Site>(`/sites/${site.name}/domains/${x}/primary`), onSuccess: (s) => { update(s); toast("ok", "Primary domain changed."); }, onError: (e: Error) => toast("error", e.message) });
  const temp = useMutation({ mutationFn: () => api.post<Site>(`/sites/${site.name}/domains/temp`), onSuccess: (s) => { update(s); toast("ok", "Temporary domain added. HTTPS is being set up."); }, onError: (e: Error) => toast("error", e.message) });
  const isTemp = (x: string) => x.endsWith(".sslip.io");
  const hasTemp = site.domains.some((x) => isTemp(x.domain));
  const only = site.domains.length === 1;
  return (
    <div className="grid gap-6 lg:grid-cols-2">
      <Card>
        <CardTitle>Domains</CardTitle>
        <ul className="divide-y divide-[var(--border)]" data-testid="domains">
          {site.domains.map((x) => (
            <li key={x.domain} className="flex flex-wrap items-center gap-2 py-3">
              <a href={`${site.ssl ? "https" : "http"}://${x.domain}`} target="_blank" rel="noreferrer" className="flex-1 font-medium break-all hover:underline">{x.domain}</a>
              {isTemp(x.domain) && <Badge tone="amber">Temporary</Badge>}
              {x.primary ? <Badge tone="green">Primary</Badge> : (
                <Button variant="secondary" onClick={() => primary.mutate(x.domain)} loading={primary.isPending && primary.variables === x.domain}><Star className="size-4" /> Make primary</Button>
              )}
              <Button variant="ghost" aria-label={`Remove ${x.domain}`} disabled={only} title={only ? "A project needs at least one domain" : undefined} onClick={() => remove.mutate(x.domain)} loading={remove.isPending && remove.variables === x.domain}><Trash2 className="size-4" /></Button>
            </li>
          ))}
          {site.www_redirect && !site.primary_domain.startsWith("www.") && (
            <li className="flex items-center gap-2 py-3 text-sm text-[var(--muted)]">www.{site.primary_domain} <Badge>redirects to primary</Badge></li>
          )}
        </ul>
        <form className="mt-4 flex gap-2" onSubmit={(e) => { e.preventDefault(); add.mutate(); }}>
          <Input aria-label="New domain" placeholder="alias.example.com" value={d} onChange={(e) => setD(e.target.value)} required />
          <Button type="submit" loading={add.isPending}>Add</Button>
        </form>
        {add.error && <div className="mt-3"><ErrorBox error={add.error} /></div>}
        {!hasTemp && (
          <div className="mt-4 flex flex-wrap items-center gap-2 border-t border-[var(--border)] pt-4">
            <p className="flex-1 text-sm text-[var(--muted)]">Free temporary address (name.server-ip.sslip.io), works without DNS.</p>
            <Button variant="secondary" onClick={() => temp.mutate()} loading={temp.isPending}>Get temporary domain</Button>
          </div>
        )}
      </Card>
      <Ssl site={site} />
      <div className="lg:col-span-2"><Dns site={site} /></div>
    </div>
  );
}

const REASON: Record<Backup["reason"], string> = { manual: "Manual", pre_delete: "Before delete", pre_restore: "Before restore", pre_change: "Before change", scheduled: "Scheduled" };

export function LocalBackups({ site }: { site: BackupTarget }) {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["backups", site.name], queryFn: () => api.get<Backup[]>(`/sites/${site.name}/backups`) });
  const [restoring, setRestoring] = useState<Backup | null>(null);
  const refresh = () => qc.invalidateQueries({ queryKey: ["backups", site.name] });
  const create = useMutation({ mutationFn: () => api.post<Backup>(`/sites/${site.name}/backups`), onSuccess: () => { refresh(); toast("ok", "Backup created."); }, onError: (e: Error) => toast("error", e.message) });
  const restore = useMutation({
    mutationFn: (b: Backup) => api.post(`/sites/${site.name}/backups/${b.file}/restore`),
    onSuccess: () => { refresh(); setRestoring(null); toast("ok", "Restored. The previous state was saved as a backup."); },
  });
  const del = useMutation({ mutationFn: (b: Backup) => api.del(`/sites/${site.name}/backups/${b.file}`), onSuccess: () => { refresh(); toast("ok", "Backup deleted."); }, onError: (e: Error) => toast("error", e.message) });
  return (
    <Card>
      <CardTitle icon={<Archive className="size-4" />} action={<Button onClick={() => create.mutate()} loading={create.isPending}>Backup now</Button>}>Backups</CardTitle>
      <p className="mb-4 text-sm text-[var(--muted)]">Backups on this server (files and databases), in /var/backups/nanopanel.</p>
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !q.data ? <Skeleton className="h-24" /> : q.data.length === 0 ? (
        <EmptyState icon={<Archive className="size-8" />} title="No backups yet" text="Press Backup now to make the first one." />
      ) : (
        <ul className="divide-y divide-[var(--border)]" data-testid="backups">
          {q.data.map((b) => (
            <li key={b.file} className="flex flex-wrap items-center gap-2 py-3">
              <div className="min-w-0 flex-1">
                <p className="text-sm font-medium">{formatTime(b.created_at)}</p>
                <p className="text-xs text-[var(--muted)]">{formatBytes(b.size)} · {timeAgo(b.created_at)}</p>
              </div>
              <Badge tone={b.reason === "manual" || b.reason === "scheduled" ? "neutral" : "amber"}>{REASON[b.reason]}</Badge>
              <Button variant="secondary" onClick={() => setRestoring(b)}>Restore</Button>
              <a href={`/api/sites/${site.name}/backups/${b.file}/download`} download aria-label="Download backup" className="inline-flex size-[var(--ctl-h)] items-center justify-center rounded-[var(--r-ctl)] text-[var(--muted)] transition-colors hover:bg-[var(--hover)] hover:text-[var(--fg)]"><Download className="size-4" /></a>
              <UploadBackupButton site={site} file={b.file} />
              <Button variant="ghost" aria-label="Delete backup" onClick={() => del.mutate(b)} loading={del.isPending && del.variables?.file === b.file}><Trash2 className="size-4" /></Button>
            </li>
          ))}
        </ul>
      )}
      <ConfirmDialog
        open={!!restoring}
        onClose={() => setRestoring(null)}
        title="Restore backup"
        text={`All files of ${site.name} will be replaced with the backup from ${restoring ? formatTime(restoring.created_at) : ""}. The current state is backed up first.`}
        word={site.name}
        action="Restore"
        onConfirm={() => restoring && restore.mutate(restoring)}
        loading={restore.isPending}
        error={restore.error}
      />
    </Card>
  );
}

function TitleCard({ site }: { site: Site }) {
  const qc = useQueryClient();
  const toast = useToast();
  const [title, setTitle] = useState(site.display_name);
  const save = useMutation({
    mutationFn: () => api.put<Site>(`/sites/${site.name}/title`, { display_name: title.trim() }),
    onSuccess: (s) => { qc.setQueryData(["site", site.name], s); qc.invalidateQueries({ queryKey: ["sites"] }); toast("ok", "Project name saved."); },
  });
  return (
    <Card>
      <CardTitle>Project name</CardTitle>
      <form className="space-y-3" onSubmit={(e) => { e.preventDefault(); save.mutate(); }}>
        <Field label="Name shown in the panel" htmlFor="set-title" help={`Spaces and capital letters are fine. The path name ${site.name} (Linux user ${site.linux_user}, folder ${site.home}) stays the same.`}>
          <Input id="set-title" value={title} onChange={(e) => setTitle(e.target.value)} maxLength={60} autoComplete="off" required />
        </Field>
        {save.error && <ErrorBox error={save.error} />}
        <Button type="submit" loading={save.isPending} disabled={!title.trim() || title.trim() === site.display_name}>Save</Button>
      </form>
    </Card>
  );
}

function BotPlatformCard({ site }: { site: Site }) {
  const qc = useQueryClient();
  const toast = useToast();
  const save = useMutation({
    mutationFn: (p: BotPlatform) => api.put<Site>(`/sites/${site.name}/bot-platform`, { bot_platform: p }),
    onSuccess: (s) => { qc.setQueryData(["site", site.name], s); qc.invalidateQueries({ queryKey: ["sites"] }); toast("ok", `Marked as a ${botLabel(s.bot_platform, s.kind_label)}.`); },
  });
  return (
    <Card>
      <CardTitle>Bot platform</CardTitle>
      <p className="mb-3 text-sm text-[var(--muted)]">Which app this bot is for. It only sets the icon and label; the bot keeps running the same way.</p>
      <BotPlatformPicker value={site.bot_platform} onChange={(p) => p !== site.bot_platform && save.mutate(p)} />
      {save.error && <div className="mt-3"><ErrorBox error={save.error} /></div>}
    </Card>
  );
}

function Settings({ site }: { site: Site }) {
  const qc = useQueryClient();
  const toast = useToast();
  const nav = useNavigate();
  const ws = useQuery({ queryKey: ["webstack"], queryFn: () => api.get<WebStackResp>("/server/webstack"), enabled: !!site.php });
  const [www, setWww] = useState(site.www_redirect);
  const [php, setPhp] = useState<PhpVersion | null>(site.php);
  const [upload, setUpload] = useState(site.upload_mb);
  const [exec, setExec] = useState(site.max_exec_secs);
  const [mem, setMem] = useState(site.php_memory_mb);
  const [del, setDel] = useState(false);
  const save = useMutation({
    mutationFn: () => api.put<Site>(`/sites/${site.name}/settings`, { www_redirect: www, php, upload_mb: upload, max_exec_secs: exec, ...(site.php ? { php_memory_mb: mem } : {}) }),
    onSuccess: (s) => { qc.setQueryData(["site", site.name], s); toast("ok", "Settings saved."); },
  });
  const remove = useMutation({
    mutationFn: () => api.del(`/sites/${site.name}`, { confirm: site.name }),
    onSuccess: () => { qc.invalidateQueries({ queryKey: ["sites"] }); toast("ok", `${site.name} was deleted from the server.`); nav({ to: "/projects" }); },
  });
  return (
    <div className="grid gap-6 lg:grid-cols-2">
      <TitleCard site={site} />
      {site.kind === "bot" && <BotPlatformCard site={site} />}
      {site.app && <AppSettings site={site} />}
      {site.kind !== "bot" && <Card>
        <CardTitle>Settings</CardTitle>
        <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); save.mutate(); }}>
          <Toggle id="set-www" checked={www} onChange={setWww} label={`Redirect www.${site.primary_domain} to ${site.primary_domain}`} />
          {site.php && (
            <Field label="PHP version" htmlFor="set-php">
              <Select id="set-php" value={php ?? ""} onChange={(e) => setPhp(e.target.value as PhpVersion)}>
                {(ws.data?.stack?.php ?? [site.php]).map((v) => <option key={v} value={v}>PHP {v}</option>)}
              </Select>
            </Field>
          )}
          <div className="grid gap-3 sm:grid-cols-3">
            <Field label="Upload limit (MB)" htmlFor="set-upload" help={site.php ? "Also PHP post and upload size." : undefined}>
              <Input id="set-upload" type="number" min={1} max={2048} value={upload} onChange={(e) => setUpload(Number(e.target.value))} />
            </Field>
            <Field label="Time limit (seconds)" htmlFor="set-exec" help={site.php ? "PHP max_execution_time." : "Proxy timeout."}>
              <Input id="set-exec" type="number" min={5} max={3600} value={exec} onChange={(e) => setExec(Number(e.target.value))} />
            </Field>
            {site.php && (
              <Field label="PHP memory (MB)" htmlFor="set-mem" help="memory_limit per request.">
                <Input id="set-mem" type="number" min={32} max={4096} value={mem} onChange={(e) => setMem(Number(e.target.value))} />
              </Field>
            )}
          </div>
          {save.error && <ErrorBox error={save.error} />}
          <Button type="submit" loading={save.isPending}>Save</Button>
        </form>
      </Card>}
      <FolderCard site={site} />
      {site.kind !== "bot" && <RedisCard site={site} />}
      <CopyCard site={site} />
      <ClamavProjectCard site={site} />
      <Card className="border-danger/25">
        <CardTitle>Delete project</CardTitle>
        <p className="mb-4 text-sm text-[var(--muted)]">Deletes everything of this project from the server: its files, databases, Linux user, Nginx config, certificate, logs and its backups on this server. Copies in your off-server backup storage stay there.</p>
        <Button variant="danger" onClick={() => setDel(true)}><Trash2 className="size-4" /> Delete {site.name}</Button>
      </Card>
      <ConfirmDialog open={del} onClose={() => setDel(false)} title={`Delete ${site.name}`} text="Nothing of it is kept on the server. This cannot be undone."
        word={site.name} action="Delete project" onConfirm={() => remove.mutate()} loading={remove.isPending} error={remove.error} />
    </div>
  );
}

export function ProjectPage({ name }: { name: string }) {
  const [tab, setTab] = useState<Tab>("Overview");
  const [logSel, setLogSel] = useState<LogSel | undefined>(undefined);
  const goDeploy = () => setTab("Deploy");
  const q = useQuery({ queryKey: ["site", name], queryFn: () => api.get<Site>(`/sites/${name}`) });
  if (q.error) return <ErrorBox error={q.error} onRetry={() => q.refetch()} />;
  if (!q.data) return <Skeleton className="h-64" />;
  const site = q.data;
  return (
    <>
      <Link to="/projects" className="mb-3 inline-flex min-h-8 items-center gap-1 text-[13px] text-[var(--muted)] transition-colors hover:text-[var(--fg)] md:hidden"><ArrowLeft className="size-4" /> Projects</Link>
      <div className="mb-5 flex items-center gap-3.5">
        <KindIcon kind={site.kind} platform={site.bot_platform} node={!!site.app?.node} className="size-[var(--ctl-h)]" />
        <div className="min-w-0">
          <h1 className="truncate text-[22px] font-semibold leading-tight tracking-[-0.02em]">{site.display_name}</h1>
          <div className="mt-1 flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-[13px] text-[var(--muted)]">
            <Badge color={kindColor(site.kind, !!site.app?.node, site.bot_platform)}>{site.kind === "bot" ? botLabel(site.bot_platform, site.kind_label) : site.kind_label}</Badge>
            {(site.primary_domain || site.display_name !== site.name) && (
              <span className="flex min-w-0 items-center gap-1 truncate font-mono text-xs"><Globe className="size-3.5 shrink-0" />{[site.display_name !== site.name ? site.name : "", site.primary_domain].filter(Boolean).join(" · ")}</span>
            )}
          </div>
        </div>
      </div>
      <StagingBanner site={site} />
      <Tabs className="mb-6" items={tabsFor(site)} value={tab} onChange={setTab} />
      {tab === "Overview" && (site.app ? <AppOverview site={site} onDeploy={goDeploy} /> : <Overview site={site} />)}
      {tab === "Overview" && (site.kind === "laravel" || site.kind === "wordpress") && <div className="mt-6"><ClearCacheCard site={site} /></div>}
      {tab === "Deploy" && (site.app || site.kind === "laravel" || site.kind === "static") && <Deploy site={site} />}
      {tab === "Environment" && (site.app ? <Environment site={site} /> : <EnvFileTab site={site} />)}
      {tab === "Files" && <FilesTab site={site} />}
      {tab === "Cron" && <CronTab site={site} onShowLog={(id) => { setLogSel({ source: "cron", id }); setTab("Logs"); }} />}
      {tab === "Logs" && <LogsTab key={JSON.stringify(logSel)} site={site} initial={logSel} />}
      {tab === "WordPress" && <WordPressTab site={site} />}
      {tab === "Admin" && <AppAdminTab site={site} />}
      {tab === "Domains" && <Domains site={site} />}
      {tab === "Database" && <DatabaseTab site={site} />}
      {tab === "Resources" && <Suspense fallback={<Skeleton className="h-64" />}><Resources site={site} /></Suspense>}
      {tab === "Backups" && (
        <div className="grid gap-6 lg:grid-cols-2">
          <div className="lg:col-span-2"><SiteBackupSchedule site={site} /></div>
          <LocalBackups site={site} />
          <SiteRemoteBackups site={site} />
        </div>
      )}
      {tab === "Settings" && <Settings key={[site.name, site.www_redirect, site.php, site.upload_mb, site.max_exec_secs, site.php_memory_mb, JSON.stringify(site.app)].join("|")} site={site} />}
    </>
  );
}

function FolderCard({ site }: { site: Site }) {
  const qc = useQueryClient();
  const toast = useToast();
  const folders = useQuery({ queryKey: ["folders"], queryFn: () => api.get<Folder[]>("/folders") });
  const [to, setTo] = useState(site.folder ?? "");
  const m = useMutation({
    mutationFn: () => api.put(`/sites/${site.name}/folder`, { folder: to || null }),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["site", site.name] });
      qc.invalidateQueries({ queryKey: ["sites"] });
      qc.invalidateQueries({ queryKey: ["folders"] });
      toast("ok", to ? `Moved to ${to}.` : "Moved out of its folder.");
    },
  });
  return (
    <Card>
      <CardTitle>Folder</CardTitle>
      <form className="space-y-3" onSubmit={(e) => { e.preventDefault(); m.mutate(); }}>
        <Field label="Folder on the Projects page" htmlFor="set-folder" help="Only changes how projects are grouped; nothing on the server moves.">
          <Select id="set-folder" value={to} onChange={(e) => setTo(e.target.value)}>
            <option value="">No folder</option>
            {(folders.data ?? []).map((f) => <option key={f.name} value={f.name}>{f.name}</option>)}
          </Select>
        </Field>
        {m.error && <ErrorBox error={m.error} />}
        <Button type="submit" variant="ghost" loading={m.isPending} disabled={(site.folder ?? "") === to}>Move</Button>
      </form>
    </Card>
  );
}
