import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useNavigate } from "@tanstack/react-router";
import { ArrowLeft, Archive, CheckCircle2, Globe, RefreshCw, Star, Trash2, XCircle } from "lucide-react";
import { api, type Backup, type DnsResp, type PhpVersion, type Site, type WebStackResp } from "../lib/api";
import { Badge, Button, Card, CardTitle, ConfirmDialog, EmptyState, ErrorBox, Field, Input, Select, Skeleton, Toggle, useToast } from "../components/ui";
import { KindIcon } from "../components/KindIcon";
import { DnsRecordsButton } from "../components/DnsRecords";
import { cn, formatBytes, formatTime, timeAgo } from "../lib/utils";

const TABS = ["Overview", "Domains", "Backups", "Settings"] as const;
type Tab = (typeof TABS)[number];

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
              {h.points_here ? <CheckCircle2 className="size-4 text-emerald-600" /> : <XCircle className="size-4 text-amber-600" />}
              <span className="font-medium">{h.host}</span>
              <span className="truncate text-[var(--muted)]">
                {h.points_here ? "points to this server" : h.addresses.length ? `points to ${h.addresses.join(", ")}` : "no DNS record yet"}
              </span>
            </li>
          ))}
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
            ["Type", site.kind_label],
            ["Primary domain", site.primary_domain],
            ...(site.php ? [["PHP", site.php]] : []),
            ["Served by", site.kind === "static" ? "Nginx" : "Nginx → OpenLiteSpeed"],
            ["Linux user", site.linux_user],
            ["Files", `${site.home}/${site.kind === "laravel" ? "app" : "public"}`],
            ["Created", formatTime(site.created_at)],
          ].map(([k, v]) => (
            <div key={k} className="flex justify-between gap-3"><dt className="text-[var(--muted)]">{k}</dt><dd className="truncate font-medium">{v}</dd></div>
          ))}
        </dl>
        <a href={`http://${site.primary_domain}`} target="_blank" rel="noreferrer noopener" className="mt-4 inline-flex min-h-11 items-center text-sm font-medium text-accent">
          Open {site.primary_domain} ↗
        </a>
      </Card>
      <Dns site={site} />
    </div>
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
  return (
    <div className="grid gap-6 lg:grid-cols-2">
      <Card>
        <CardTitle>Domains</CardTitle>
        <ul className="divide-y divide-[var(--border)]" data-testid="domains">
          {site.domains.map((x) => (
            <li key={x.domain} className="flex flex-wrap items-center gap-2 py-3">
              <span className="flex-1 font-medium break-all">{x.domain}</span>
              {x.primary ? <Badge tone="green">Primary</Badge> : (
                <>
                  <Button variant="secondary" onClick={() => primary.mutate(x.domain)} loading={primary.isPending && primary.variables === x.domain}><Star className="size-4" /> Make primary</Button>
                  <Button variant="ghost" aria-label={`Remove ${x.domain}`} onClick={() => remove.mutate(x.domain)} loading={remove.isPending && remove.variables === x.domain}><Trash2 className="size-4" /></Button>
                </>
              )}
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
      </Card>
      <Dns site={site} />
    </div>
  );
}

const REASON: Record<Backup["reason"], string> = { manual: "Manual", pre_delete: "Before delete", pre_restore: "Before restore", pre_change: "Before change" };

function Backups({ site }: { site: Site }) {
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
      <p className="mb-4 text-sm text-[var(--muted)]">Local backups of the site files in /var/backups/nanopanel. Off-server backups (S3, Google Drive) come in a later phase.</p>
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
              <Badge tone={b.reason === "manual" ? "neutral" : "amber"}>{REASON[b.reason]}</Badge>
              <Button variant="secondary" onClick={() => setRestoring(b)}>Restore</Button>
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

function Settings({ site }: { site: Site }) {
  const qc = useQueryClient();
  const toast = useToast();
  const nav = useNavigate();
  const ws = useQuery({ queryKey: ["webstack"], queryFn: () => api.get<WebStackResp>("/server/webstack"), enabled: !!site.php });
  const [www, setWww] = useState(site.www_redirect);
  const [php, setPhp] = useState<PhpVersion | null>(site.php);
  const [del, setDel] = useState(false);
  const save = useMutation({
    mutationFn: () => api.put<Site>(`/sites/${site.name}/settings`, { www_redirect: www, php }),
    onSuccess: (s) => { qc.setQueryData(["site", site.name], s); toast("ok", "Settings saved."); },
  });
  const remove = useMutation({
    mutationFn: () => api.del(`/sites/${site.name}`, { confirm: site.name }),
    onSuccess: () => { qc.invalidateQueries({ queryKey: ["sites"] }); toast("ok", `${site.name} deleted. A backup was kept.`); nav({ to: "/projects" }); },
  });
  return (
    <div className="grid gap-6 lg:grid-cols-2">
      <Card>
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
          {save.error && <ErrorBox error={save.error} />}
          <Button type="submit" loading={save.isPending}>Save</Button>
        </form>
      </Card>
      <Card className="border-red-500/30">
        <CardTitle>Delete project</CardTitle>
        <p className="mb-4 text-sm text-[var(--muted)]">Removes the site config, its Linux user and all files. A backup is taken first and kept.</p>
        <Button variant="danger" onClick={() => setDel(true)}><Trash2 className="size-4" /> Delete {site.name}</Button>
      </Card>
      <ConfirmDialog open={del} onClose={() => setDel(false)} title={`Delete ${site.name}`} text="This cannot be undone from the panel, except by restoring the backup into a new project."
        word={site.name} action="Delete project" onConfirm={() => remove.mutate()} loading={remove.isPending} error={remove.error} />
    </div>
  );
}

export function ProjectPage({ name }: { name: string }) {
  const [tab, setTab] = useState<Tab>("Overview");
  const q = useQuery({ queryKey: ["site", name], queryFn: () => api.get<Site>(`/sites/${name}`) });
  if (q.error) return <ErrorBox error={q.error} onRetry={() => q.refetch()} />;
  if (!q.data) return <Skeleton className="h-64" />;
  const site = q.data;
  return (
    <>
      <Link to="/projects" className="mb-4 inline-flex min-h-11 items-center gap-1 text-sm text-[var(--muted)]"><ArrowLeft className="size-4" /> Projects</Link>
      <div className="mb-6 flex items-center gap-3">
        <KindIcon kind={site.kind} />
        <div className="min-w-0">
          <h1 className="truncate text-2xl font-semibold tracking-tight">{site.name}</h1>
          <p className="truncate text-sm text-[var(--muted)]">{site.primary_domain} · {site.kind_label}</p>
        </div>
      </div>
      <div className="mb-6 flex gap-1 overflow-x-auto border-b border-[var(--border)]" role="tablist">
        {TABS.map((t) => (
          <button key={t} role="tab" aria-selected={tab === t} onClick={() => setTab(t)}
            className={cn("min-h-11 shrink-0 border-b-2 px-4 text-sm font-medium", tab === t ? "border-accent text-[var(--fg)]" : "border-transparent text-[var(--muted)]")}>
            {t}
          </button>
        ))}
      </div>
      {tab === "Overview" && <Overview site={site} />}
      {tab === "Domains" && <Domains site={site} />}
      {tab === "Backups" && <Backups site={site} />}
      {tab === "Settings" && <Settings key={site.name + site.www_redirect + site.php} site={site} />}
    </>
  );
}
