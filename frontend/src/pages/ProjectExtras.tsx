// Project extras (Phase 12): Redis access, copying a project, staging.
import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useNavigate } from "@tanstack/react-router";
import { Copy, GitBranch, RotateCw, Upload } from "lucide-react";
import { api, type Site, type SiteRedis, type RedisStatus } from "../lib/api";
import { Badge, Button, Card, CardTitle, ConfirmDialog, ErrorBox, Field, Input, useToast } from "../components/ui";
import { Logo } from "../components/KindIcon";

const canCopy = (s: Site) => s.kind === "static" || s.kind === "wordpress" || s.kind === "laravel";

/** Laravel/WordPress: clear the app's caches and reload PHP (OPcache). */
export function ClearCacheCard({ site }: { site: Site }) {
  const toast = useToast();
  const m = useMutation({
    mutationFn: () => api.post<{ message: string }>(`/sites/${site.name}/clear-cache`),
    onSuccess: (r) => toast("ok", r.message),
  });
  const what = site.kind === "laravel"
    ? "Clears Laravel's config, route, view and app caches and builds them again, then reloads PHP."
    : "Flushes the WordPress object cache (Redis too) and the LiteSpeed Cache pages, then reloads PHP.";
  return (
    <Card data-testid="clear-cache">
      <CardTitle icon={<RotateCw className="size-4" />}>Clear cache &amp; reload</CardTitle>
      <p className="mb-3 text-sm text-[var(--muted)]">{what} Use it when a change does not show up, for example after editing a PHP file in Files. Other sites keep running.</p>
      {m.error && <div className="mb-3"><ErrorBox error={m.error} /></div>}
      <Button variant="secondary" loading={m.isPending} onClick={() => m.mutate()}><RotateCw className="size-4" />Clear cache &amp; reload</Button>
    </Card>
  );
}

export function RedisCard({ site }: { site: Site }) {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["site-redis", site.name], queryFn: () => api.get<SiteRedis>(`/sites/${site.name}/redis`) });
  const server = useQuery({ queryKey: ["redis"], queryFn: () => api.get<RedisStatus>("/server/redis") });
  const [shown, setShown] = useState<string | null>(null);
  const refresh = (v: SiteRedis) => { qc.setQueryData(["site-redis", site.name], { ...v, password: null }); qc.invalidateQueries({ queryKey: ["site", site.name] }); };
  const enable = useMutation({
    mutationFn: () => api.post<SiteRedis>(`/sites/${site.name}/redis`),
    onSuccess: (v) => { refresh(v); setShown(v.password); toast("ok", v.message ?? "Redis is on."); },
  });
  const disable = useMutation({ mutationFn: () => api.del<SiteRedis>(`/sites/${site.name}/redis`), onSuccess: (v) => { refresh(v); setShown(null); toast("ok", "Redis is off for this project."); } });
  const reveal = useMutation({ mutationFn: () => api.post<SiteRedis>(`/sites/${site.name}/redis/password`), onSuccess: (v) => setShown(v.password) });
  const v = q.data;
  const ready = server.data?.configured;
  return (
    <Card>
      <CardTitle icon={<Logo name="redis" className="size-5" />} action={v && (v.enabled ? <Badge tone="green">On</Badge> : <Badge>Off</Badge>)}>Redis cache</CardTitle>
      {q.error ? <ErrorBox error={q.error} /> : !v ? null : (
        <div className="space-y-3 text-sm" data-testid="redis">
          <p className="text-[var(--muted)]">
            {v.wordpress ? "Speeds up WordPress with a persistent object cache (Redis Object Cache plugin). " : "A private Redis login for this project. "}
            It can only use keys starting with <code>{v.prefix}</code>.
          </p>
          {!ready && !v.enabled && <p className="text-warn">Set up Redis on the <Link to="/server" className="underline">Server page</Link> first.</p>}
          {v.enabled && (
            <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1">
              <dt className="text-[var(--muted)]">Host</dt><dd><code>{v.host}:{v.port}</code></dd>
              <dt className="text-[var(--muted)]">User</dt><dd><code>{v.username}</code></dd>
              <dt className="text-[var(--muted)]">Password</dt>
              <dd>{shown ? <code className="break-all" data-testid="redis-password">{shown}</code> : <Button variant="ghost" onClick={() => reveal.mutate()} loading={reveal.isPending}>Show</Button>}</dd>
            </dl>
          )}
          {(enable.error || disable.error || reveal.error) && <ErrorBox error={enable.error ?? disable.error ?? reveal.error} />}
          {v.enabled
            ? <Button variant="secondary" onClick={() => disable.mutate()} loading={disable.isPending}>Turn off Redis</Button>
            : <Button onClick={() => enable.mutate()} loading={enable.isPending} disabled={!ready}>Turn on Redis</Button>}
        </div>
      )}
    </Card>
  );
}

export function CopyCard({ site }: { site: Site }) {
  const qc = useQueryClient();
  const toast = useToast();
  const nav = useNavigate();
  const [name, setName] = useState("");
  const [domain, setDomain] = useState("");
  const done = (s: Site, what: string) => {
    qc.invalidateQueries({ queryKey: ["sites"] });
    qc.invalidateQueries({ queryKey: ["site", site.name] });
    toast("ok", `${what} ${s.name} is ready at ${s.primary_domain}.`);
    nav({ to: "/projects/$name", params: { name: s.name } });
  };
  const clone = useMutation({ mutationFn: () => api.post<Site>(`/sites/${site.name}/clone`, { name, domain }), onSuccess: (s) => done(s, "Copy") });
  const staging = useMutation({ mutationFn: () => api.post<Site>(`/sites/${site.name}/staging`, {}), onSuccess: (s) => done(s, "Staging copy") });
  if (!canCopy(site)) return null;
  return (
    <Card>
      <CardTitle icon={<Copy className="size-5" />}>Copy and staging</CardTitle>
      <div className="space-y-4 text-sm" data-testid="copy">
        {!site.staging_of && (
          <div className="space-y-2">
            <p className="text-[var(--muted)]">A staging copy is a private test version at <code>staging.{site.primary_domain}</code> with its own files and database. Try changes there, then push them to live.</p>
            {site.stagings.length > 0 ? (
              <p>Staging: {site.stagings.map((s) => <Link key={s} to="/projects/$name" params={{ name: s }} className="font-medium underline">{s}</Link>)}</p>
            ) : (
              <Button variant="secondary" onClick={() => staging.mutate()} loading={staging.isPending}><GitBranch className="size-4" />Create staging copy</Button>
            )}
            {staging.error && <ErrorBox error={staging.error} />}
          </div>
        )}
        <form className="space-y-3 border-t border-[var(--border)] pt-4" onSubmit={(e) => { e.preventDefault(); clone.mutate(); }}>
          <p className="text-[var(--muted)]">Or copy it into a new, separate project.</p>
          <div className="grid gap-3 sm:grid-cols-2">
            <Field label="New project name" htmlFor="copy-name"><Input id="copy-name" value={name} onChange={(e) => setName(e.target.value.toLowerCase())} placeholder={`${site.name}2`} /></Field>
            <Field label="Domain" htmlFor="copy-domain"><Input id="copy-domain" value={domain} onChange={(e) => setDomain(e.target.value)} placeholder="copy.example.com" /></Field>
          </div>
          {clone.error && <ErrorBox error={clone.error} />}
          <Button type="submit" variant="secondary" loading={clone.isPending} disabled={!name || !domain}>Copy project</Button>
        </form>
      </div>
    </Card>
  );
}

export function StagingBanner({ site }: { site: Site }) {
  const toast = useToast();
  const qc = useQueryClient();
  const [open, setOpen] = useState(false);
  const live = site.staging_of;
  const push = useMutation({
    mutationFn: () => api.post<{ message: string }>(`/sites/${site.name}/push`, { confirm: live }),
    onSuccess: (r) => { setOpen(false); toast("ok", r.message); qc.invalidateQueries({ queryKey: ["site", live] }); },
  });
  if (!live) return null;
  return (
    <div className="mb-6 flex flex-wrap items-center gap-3 rounded-[var(--r-ctl)] border border-warn/30 bg-warn/[0.08] px-4 py-3 text-sm" data-testid="staging-banner">
      <span className="flex-1">Staging copy of <Link to="/projects/$name" params={{ name: live }} className="font-medium underline">{live}</Link>. Changes here do not affect the live site until you push.</span>
      <Button variant="secondary" onClick={() => setOpen(true)}><Upload className="size-4" />Push to live</Button>
      <ConfirmDialog open={open} onClose={() => { setOpen(false); push.reset(); }} title={`Push ${site.name} to ${live}?`}
        text={`The files and database of ${live} are replaced with this copy's. ${live} keeps its own settings file (wp-config.php or .env). A backup of ${live} is taken first.`}
        word={live} action="Push to live" onConfirm={() => push.mutate()} loading={push.isPending} error={push.error} />
    </div>
  );
}
