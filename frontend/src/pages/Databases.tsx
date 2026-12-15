// MariaDB: server card, all-databases page, per-project Database tab, WordPress tab.
import { useEffect, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { ChevronRight, Copy, Database, Download, Eye, KeyRound, LogIn, Plus, RefreshCw, Table2, Trash2, Upload } from "lucide-react";
import { api, isApp, upload, type DbCreated, type DbServer, type DbView, type OkMsg, type Site, type TableInfo, type WpAction } from "../lib/api";
import { Badge, Button, Card, CardTitle, ConfirmDialog, EmptyState, ErrorBox, Field, Input, Meter, Skeleton, Toggle, useToast } from "../components/ui";
import { formatBytes, formatTime, genPassword } from "../lib/utils";
import { useWpLogin } from "../lib/wpLogin";
import { Logo } from "../components/KindIcon";

function useDbServer() {
  return useQuery({ queryKey: ["db-server"], queryFn: () => api.get<DbServer>("/databases/server") });
}

function copy(text: string) {
  void navigator.clipboard?.writeText(text);
}

export function DbServerCard() {
  const toast = useToast();
  const q = useDbServer();
  const install = useMutation({
    mutationFn: () => api.post<OkMsg>("/databases/server"),
    onSuccess: (r) => { q.refetch(); toast("ok", r.message || "MariaDB installed."); },
  });
  const s = q.data;
  return (
    <Card data-testid="mariadb-card" className={s?.installed ? "relative transition-colors hover:bg-[var(--hover)]" : undefined}>
      <CardTitle icon={<Logo name="mariadb" className="size-4" />} action={s?.installed ? (
        // covers the whole card: a click anywhere opens the details
        <Link to="/databases/mariadb" className="inline-flex items-center gap-1 text-sm font-medium text-accent after:absolute after:inset-0">Status and settings <ChevronRight className="size-4" aria-hidden /></Link>
      ) : undefined}>MariaDB server</CardTitle>
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !s ? <Skeleton className="h-12" /> : (
        <div className="space-y-3" data-testid="db-server">
          <div className="flex flex-wrap items-center gap-2 text-sm">
            {!s.installed ? <Badge tone="amber">Not installed</Badge> : s.running ? <Badge tone="green">Running</Badge> : <Badge tone="red">Stopped</Badge>}
            {s.version && <span className="text-[var(--muted)]">{s.version}</span>}
          </div>
          {!s.installed && (
            <>
              <p className="text-sm text-[var(--muted)]">
                MariaDB is needed for WordPress, Laravel and apps that use MySQL. It listens on 127.0.0.1 only and is tuned to this server's RAM. Installing takes a minute or two.
              </p>
              {install.error ? <ErrorBox error={install.error} /> : null}
              <Button onClick={() => install.mutate()} loading={install.isPending}>Install MariaDB</Button>
            </>
          )}
        </div>
      )}
    </Card>
  );
}

/** Only when PostgreSQL is installed; the Services page installs it. */
function PgServerCard() {
  const q = useQuery({ queryKey: ["pg-server"], queryFn: () => api.get<DbServer>("/databases/postgres") });
  const s = q.data;
  if (!s?.installed) return null;
  return (
    <Card data-testid="pg-card" className="relative transition-colors hover:bg-[var(--hover)]">
      <CardTitle icon={<Logo name="postgresql" className="size-4" />} action={
        <Link to="/databases/postgresql" className="inline-flex items-center gap-1 text-sm font-medium text-accent after:absolute after:inset-0">Status and settings <ChevronRight className="size-4" aria-hidden /></Link>
      }>PostgreSQL server</CardTitle>
      <div className="flex flex-wrap items-center gap-2 text-sm">
        {s.running ? <Badge tone="green">Running</Badge> : <Badge tone="red">Stopped</Badge>}
        {s.version && <span className="text-[var(--muted)]">{s.version}</span>}
      </div>
    </Card>
  );
}

function ConnectBox({ d, onChanged }: { d: DbView; onChanged: () => void }) {
  const toast = useToast();
  const sites = useQuery({ queryKey: ["sites"], queryFn: () => api.get<Site[]>("/sites") });
  const apps = (sites.data ?? []).filter((x) => isApp(x.kind));
  const [project, setProject] = useState("");
  const connect = useMutation({
    mutationFn: () => api.post<OkMsg>(`/databases/standalone/${d.name}/connect`, { project: project || apps[0]?.name }),
    onSuccess: (r) => { onChanged(); toast("ok", r.message || "Connected."); },
  });
  const disconnect = useMutation({
    mutationFn: () => api.post<OkMsg>(`/databases/standalone/${d.name}/disconnect`),
    onSuccess: (r) => { onChanged(); toast("ok", r.message || "Disconnected."); },
  });
  const err = connect.error || disconnect.error;
  return (
    <div className="space-y-2 rounded-[var(--r-ctl)] border border-[var(--border)] p-3 text-sm" data-testid={`connect-${d.name}`}>
      {d.connected_to ? (
        <div className="flex flex-wrap items-center gap-2">
          <span>Connected to <Link to="/projects/$name" params={{ name: d.connected_to }} className="font-medium text-accent">{d.connected_to}</Link>. Its Environment has DATABASE_URL, DB_HOST, DB_PORT, DB_NAME, DB_USER and DB_PASSWORD.</span>
          <Button variant="ghost" onClick={() => disconnect.mutate()} loading={disconnect.isPending}>Disconnect</Button>
        </div>
      ) : apps.length === 0 ? (
        <p className="text-[var(--muted)]">To connect it to a Node.js, Python or bot project, create one first. For WordPress or Laravel, copy the details above into wp-config.php or .env.</p>
      ) : (
        <div className="flex flex-wrap items-center gap-2">
          <label htmlFor={`pick-${d.name}`} className="text-[var(--muted)]">Connect to project</label>
          <select id={`pick-${d.name}`} className="min-h-[var(--ctl-h)] rounded-[var(--r-ctl)] border border-[var(--border)] bg-transparent px-3 text-sm" value={project || apps[0]?.name} onChange={(e) => setProject(e.target.value)}>
            {apps.map((a) => <option key={a.name} value={a.name}>{a.display_name || a.name}</option>)}
          </select>
          <Button onClick={() => connect.mutate()} loading={connect.isPending}>Connect</Button>
        </div>
      )}
      {err ? <ErrorBox error={err} /> : null}
    </div>
  );
}

function NewDatabase({ onCreated }: { onCreated: () => void }) {
  const toast = useToast();
  const mysql = useDbServer();
  const [name, setName] = useState("");
  const [engine, setEngine] = useState<"mysql" | "postgres">("mysql");
  const [created, setCreated] = useState<DbCreated | null>(null);
  const pg = useQuery({ queryKey: ["pg-server"], queryFn: () => api.get<DbServer>("/databases/postgres") });
  const mysqlOn = !!mysql.data?.running;
  const pgOn = !!pg.data?.running;
  // installed but stopped needs a start, not an install
  const why = (s?: DbServer) => s?.installed ? " (not running: start it on the Services page)" : " (install it on the Services page first)";
  useEffect(() => {
    if (!mysql.isFetched) return;
    if (!mysqlOn && pgOn && engine === "mysql") setEngine("postgres");
    else if (mysqlOn && !pgOn && engine === "postgres") setEngine("mysql");
  }, [mysql.isFetched, mysqlOn, pgOn, engine]);
  const create = useMutation({
    mutationFn: () => api.post<DbCreated>("/databases", { name, engine }),
    onSuccess: (r) => { setCreated(r); setName(""); onCreated(); toast("ok", "Database created."); },
  });
  if (!mysqlOn && !pgOn) return null;
  return (
    <Card>
      <CardTitle icon={<Plus className="size-4" />}>New database</CardTitle>
      <form className="space-y-3" onSubmit={(e) => { e.preventDefault(); create.mutate(); }}>
        <Field label="Type" htmlFor="sa-engine">
          <select id="sa-engine" className="min-h-[var(--ctl-h)] rounded-[var(--r-ctl)] border border-[var(--border)] bg-transparent px-3 text-sm" value={engine} onChange={(e) => setEngine(e.target.value as "mysql" | "postgres")}>
            <option value="mysql" disabled={!mysqlOn}>MySQL / MariaDB{mysqlOn ? "" : why(mysql.data)}</option>
            <option value="postgres" disabled={!pgOn}>PostgreSQL{pgOn ? "" : why(pg.data)}</option>
          </select>
        </Field>
        <Field label="Name" htmlFor="sa-name" help="Lowercase letters, digits and _. It is not tied to a project, so you can connect it to any Node.js, Python or bot project, or copy the details into WordPress or Laravel. The user gets the same name and only this database.">
          <div className="flex items-center gap-1">
            <span className="font-mono text-sm text-[var(--muted)]">sa_</span>
            <Input id="sa-name" value={name} onChange={(e) => setName(e.target.value.toLowerCase())} className="font-mono" autoComplete="off" />
          </div>
        </Field>
        {create.error ? <ErrorBox error={create.error} /> : null}
        <Button type="submit" loading={create.isPending} disabled={!name || (engine === "postgres" ? !pgOn : !mysqlOn)}>Create database</Button>
      </form>
      {created && (
        <div className="mt-4 space-y-1 rounded-[var(--r-ctl)] border border-[var(--border)] p-3 text-sm" data-testid="db-created">
          <p className="font-medium">Save these details. The password can be shown again later.</p>
          <p>Database and user: <code className="font-mono">{created.name}</code></p>
          <p>Password: <code className="font-mono">{created.password}</code></p>
          <p>Host: <code className="font-mono">{created.host}</code> · Port: <code className="font-mono">{created.port}</code></p>
          {created.url && (
            <p className="flex flex-wrap items-center gap-2">URL: <code className="break-all font-mono">{created.url}</code>
              <Button variant="ghost" aria-label="Copy connection URL" onClick={() => { copy(created.url!); toast("ok", "Copied."); }}><Copy className="size-4" /></Button>
            </p>
          )}
        </div>
      )}
    </Card>
  );
}

export function DatabasesPage() {
  const qc = useQueryClient();
  const q = useQuery({ queryKey: ["databases"], queryFn: () => api.get<DbView[]>("/databases") });
  const changed = () => { q.refetch(); qc.invalidateQueries({ queryKey: ["tables"] }); };
  const mine = (q.data ?? []).filter((d) => d.standalone);
  const ofProjects = (q.data ?? []).filter((d) => !d.standalone);
  return (
    <div className="space-y-4">
      <h1 className="text-2xl font-semibold">Databases</h1>
      <div className="grid items-start gap-4 md:grid-cols-2">
        <DbServerCard />
        <PgServerCard />
      </div>
      <NewDatabase onCreated={changed} />
      <Card>
        <CardTitle icon={<Database className="size-4" />}>Your databases</CardTitle>
        {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !q.data ? <Skeleton className="h-16" /> : mine.length === 0 ? (
          <EmptyState icon={<Database className="size-6" />} title="No databases of your own yet" text="Create one above, then connect it to a project." />
        ) : (
          <ul className="divide-y divide-[var(--border)]" data-testid="standalone-dbs">
            {mine.map((d) => <DbRow key={d.name} site={SA} d={d} onChanged={changed} />)}
          </ul>
        )}
      </Card>
      <Card>
        <CardTitle icon={<Table2 className="size-4" />}>Project databases</CardTitle>
        {!q.data ? <Skeleton className="h-16" /> : ofProjects.length === 0 ? (
          <EmptyState icon={<Database className="size-6" />} title="No project databases" text="Open a project and use its Database tab to create one." />
        ) : (
          <ul className="divide-y divide-[var(--border)]" data-testid="all-dbs">
            {ofProjects.map((d) => (
              <li key={d.name} className="flex flex-wrap items-center gap-x-3 gap-y-1 py-3 text-sm">
                <span className="font-mono font-medium">{d.name}</span>
                <span className="text-[var(--muted)]">{formatBytes(d.size_bytes)} · {d.tables} tables</span>
                <Link to="/projects/$name" params={{ name: d.site }} className="ml-auto text-accent">{d.site}</Link>
              </li>
            ))}
          </ul>
        )}
      </Card>
    </div>
  );
}

const SA = "sa";
const dbBase = (site: string, db: string) => (site === SA ? `/databases/standalone/${db}` : `/sites/${site}/databases/${db}`);

function Tables({ site, db }: { site: string; db: string }) {
  const q = useQuery({ queryKey: ["tables", site, db], queryFn: () => api.get<TableInfo[]>(`${dbBase(site, db)}/tables`) });
  if (q.error) return <ErrorBox error={q.error} />;
  if (!q.data) return <Skeleton className="h-10" />;
  if (q.data.length === 0) return <p className="text-sm text-[var(--muted)]">No tables yet.</p>;
  return (
    <div className="overflow-x-auto">
      <table className="w-full text-left text-sm" data-testid={`tables-${db}`}>
        <thead className="text-[var(--muted)]"><tr><th className="py-1 font-medium">Table</th><th className="font-medium">Rows (approx.)</th><th className="font-medium">Size</th><th className="font-medium">Engine</th></tr></thead>
        <tbody>
          {q.data.map((t) => (
            <tr key={t.name} className="border-t border-[var(--border)]"><td className="py-1 font-mono">{t.name}</td><td>{t.rows}</td><td>{formatBytes(t.size_bytes)}</td><td>{t.engine}</td></tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function DbRow({ site, d, onChanged }: { site: string; d: DbView; onChanged: () => void }) {
  const toast = useToast();
  const qc = useQueryClient();
  const [password, setPassword] = useState<string | null>(null);
  const [showTables, setShowTables] = useState(false);
  const [del, setDel] = useState(false);
  const [progress, setProgress] = useState<number | null>(null);
  const fileRef = useRef<HTMLInputElement>(null);
  const base = dbBase(site, d.name);
  const standalone = site === SA;
  const pgdb = d.engine === "postgres";
  const port = pgdb ? 5432 : 3306;
  const urlOf = (pw: string) => `${pgdb ? "postgresql" : "mysql"}://${d.user}:${pw}@127.0.0.1:${port}/${d.name}`;
  const reveal = useMutation({ mutationFn: () => api.get<{ password: string }>(`${base}/password`), onSuccess: (r) => setPassword(r.password) });
  const reset = useMutation({
    mutationFn: () => api.post<{ password: string }>(`${base}/password`),
    onSuccess: (r) => { setPassword(r.password); toast("ok", "New password set. Update your app's config."); },
  });
  const remove = useMutation({ mutationFn: () => api.del<OkMsg>(base, { confirm: d.name }), onSuccess: () => { setDel(false); onChanged(); toast("ok", "Database deleted from the server."); } });
  const imp = useMutation({
    mutationFn: (f: File) => upload<OkMsg>(`${base}/import`, f, setProgress, f.name.endsWith(".gz") ? "application/gzip" : "application/sql"),
    onSuccess: () => { onChanged(); qc.invalidateQueries({ queryKey: ["tables", site, d.name] }); toast("ok", "Import finished. The old data was dumped to backups first."); },
    onSettled: () => setProgress(null),
  });
  return (
    <li className="space-y-3 py-4" data-testid={`db-${d.name}`}>
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
        <span className="font-mono font-medium">{d.name}</span>
        {standalone && <Badge tone="neutral">{pgdb ? "PostgreSQL" : "MySQL"}</Badge>}
        <span className="text-sm text-[var(--muted)]">{formatBytes(d.size_bytes)} · {d.tables} tables · created {formatTime(d.created_at)}</span>
      </div>
      <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-sm">
        <dt className="text-[var(--muted)]">Host</dt><dd className="font-mono">{standalone ? "127.0.0.1" : "localhost"}</dd>
        {standalone && <><dt className="text-[var(--muted)]">Port</dt><dd className="font-mono">{port}</dd></>}
        <dt className="text-[var(--muted)]">Database</dt><dd className="font-mono">{d.name}</dd>
        <dt className="text-[var(--muted)]">User</dt><dd className="font-mono">{d.user}</dd>
        <dt className="text-[var(--muted)]">Password</dt>
        <dd className="flex items-center gap-2">
          {password ? (
            <>
              <code className="font-mono" data-testid="db-password">{password}</code>
              <Button variant="ghost" aria-label="Copy password" onClick={() => { copy(password); toast("ok", "Copied."); }}><Copy className="size-4" /></Button>
            </>
          ) : (
            <Button variant="ghost" onClick={() => reveal.mutate()} loading={reveal.isPending}><Eye className="size-4" /> Show</Button>
          )}
        </dd>
      </dl>
      {standalone && password && (
        <div className="flex flex-wrap items-center gap-2 text-sm" data-testid="db-url">
          <span className="text-[var(--muted)]">Connection URL</span>
          <code className="break-all font-mono">{urlOf(password)}</code>
          <Button variant="ghost" aria-label="Copy connection URL" onClick={() => { copy(urlOf(password)); toast("ok", "Copied."); }}><Copy className="size-4" /></Button>
        </div>
      )}
      {standalone && <ConnectBox d={d} onChanged={onChanged} />}
      {reveal.error || reset.error || imp.error ? <ErrorBox error={reveal.error || reset.error || imp.error} /> : null}
      {progress !== null && <Meter value={progress * 100} label="Upload" />}
      <div className="flex flex-wrap gap-2">
        <Button variant="ghost" onClick={() => setShowTables((v) => !v)}><Table2 className="size-4" /> {showTables ? "Hide tables" : "Tables"}</Button>
        <a href={`/api${base}/export`} download className="inline-flex min-h-[var(--ctl-h)] items-center gap-2 rounded-[var(--r-ctl)] px-3 text-sm font-medium hover:bg-[var(--hover)]">
          <Download className="size-4" /> Export
        </a>
        <Button variant="ghost" onClick={() => fileRef.current?.click()} loading={imp.isPending}><Upload className="size-4" /> Import</Button>
        <input ref={fileRef} type="file" accept=".sql,.gz" className="hidden" data-testid={`import-${d.name}`}
          onChange={(e) => { const f = e.target.files?.[0]; e.target.value = ""; if (f) imp.mutate(f); }} />
        <Button variant="ghost" onClick={() => reset.mutate()} loading={reset.isPending}><KeyRound className="size-4" /> New password</Button>
        <Button variant="ghost" className="text-danger" onClick={() => setDel(true)}><Trash2 className="size-4" /> Delete</Button>
      </div>
      {showTables && <Tables site={site} db={d.name} />}
      <ConfirmDialog open={del} onClose={() => setDel(false)} title="Delete database" word={d.name} action="Delete database"
        text="The database, its user and its dumps on this server are deleted. This cannot be undone."
        onConfirm={() => remove.mutate()} loading={remove.isPending} error={remove.error} />
    </li>
  );
}

export function DatabaseTab({ site }: { site: Site }) {
  const qc = useQueryClient();
  const toast = useToast();
  const server = useDbServer();
  const q = useQuery({ queryKey: ["dbs", site.name], queryFn: () => api.get<DbView[]>(`/sites/${site.name}/databases`) });
  const [suffix, setSuffix] = useState("main");
  const [created, setCreated] = useState<DbCreated | null>(null);
  const create = useMutation({
    mutationFn: () => api.post<DbCreated>(`/sites/${site.name}/databases`, { suffix }),
    onSuccess: (r) => { setCreated(r); q.refetch(); qc.invalidateQueries({ queryKey: ["databases"] }); toast("ok", "Database created."); },
  });
  if (server.data && !server.data.running) {
    return (
      <Card>
        <CardTitle icon={<Database className="size-4" />}>Database</CardTitle>
        <p className="text-sm text-[var(--muted)]">
          {server.data.installed ? "MariaDB is not running." : "MariaDB is not installed yet."} <Link to="/databases" className="text-accent">Open Databases</Link>
        </p>
      </Card>
    );
  }
  return (
    <div className="space-y-4">
      <Card>
        <CardTitle icon={<Plus className="size-4" />}>New database</CardTitle>
        <form className="space-y-3" onSubmit={(e) => { e.preventDefault(); create.mutate(); }}>
          <Field label="Name" htmlFor="db-suffix" help="Lowercase letters, digits and _. The user gets the same name and only this database.">
            <div className="flex items-center gap-1">
              <span className="font-mono text-sm text-[var(--muted)]">{site.name}_</span>
              <Input id="db-suffix" value={suffix} onChange={(e) => setSuffix(e.target.value.toLowerCase())} className="font-mono" />
            </div>
          </Field>
          {create.error ? <ErrorBox error={create.error} /> : null}
          <Button type="submit" loading={create.isPending} disabled={!suffix}>Create database</Button>
        </form>
        {created && (
          <div className="mt-4 space-y-1 rounded-[var(--r-ctl)] border border-[var(--border)] p-3 text-sm" data-testid="db-created">
            <p className="font-medium">Save these details. The password can be shown again later.</p>
            <p>Database and user: <code className="font-mono">{created.name}</code></p>
            <p>Password: <code className="font-mono">{created.password}</code></p>
            <p>Host: <code className="font-mono">{created.host}</code></p>
          </div>
        )}
      </Card>
      <Card>
        <CardTitle icon={<Database className="size-4" />} action={<Button variant="ghost" aria-label="Refresh databases" onClick={() => q.refetch()} loading={q.isFetching}><RefreshCw className="size-4" /></Button>}>
          Databases
        </CardTitle>
        {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !q.data ? <Skeleton className="h-16" /> : q.data.length === 0 ? (
          <EmptyState icon={<Database className="size-6" />} title="No databases" text="Create one above." />
        ) : (
          <ul className="divide-y divide-[var(--border)]">
            {q.data.map((d) => <DbRow key={d.name} site={site.name} d={d} onChanged={() => { q.refetch(); qc.invalidateQueries({ queryKey: ["databases"] }); }} />)}
          </ul>
        )}
      </Card>
    </div>
  );
}

interface WpStatus { installed: boolean; version: string | null; db: string | null }


function WpInstall({ site, onDone }: { site: Site; onDone: () => void }) {
  const toast = useToast();
  const [f, setF] = useState({ title: site.name, admin_user: "admin_" + site.name, admin_email: "", admin_password: genPassword() });
  const m = useMutation({
    mutationFn: () => api.post<OkMsg & { url: string; admin_url: string }>(`/sites/${site.name}/wordpress/install`, f),
    onSuccess: () => { onDone(); toast("ok", "WordPress installed."); },
  });
  const set = (k: keyof typeof f) => (e: React.ChangeEvent<HTMLInputElement>) => setF({ ...f, [k]: e.target.value });
  return (
    <Card>
      <CardTitle icon={<Logo name="wordpress" className="size-4" />}>Install WordPress</CardTitle>
      <p className="mb-3 text-sm text-[var(--muted)]">
        Downloads the latest WordPress, creates the database <code className="font-mono">{site.name}_wp</code>, writes wp-config.php with fresh keys and sets up the admin account at {site.ssl ? "https" : "http"}://{site.primary_domain}.
      </p>
      <form className="space-y-3" onSubmit={(e) => { e.preventDefault(); m.mutate(); }}>
        <Field label="Site title" htmlFor="wp-title"><Input id="wp-title" value={f.title} onChange={set("title")} /></Field>
        <Field label="Admin user" htmlFor="wp-user"><Input id="wp-user" value={f.admin_user} onChange={set("admin_user")} autoComplete="off" /></Field>
        <Field label="Admin email" htmlFor="wp-email"><Input id="wp-email" type="email" value={f.admin_email} onChange={set("admin_email")} required /></Field>
        <Field label="Admin password" htmlFor="wp-pass" help="Copy it now. At least 12 characters.">
          <Input id="wp-pass" value={f.admin_password} onChange={set("admin_password")} className="font-mono" autoComplete="new-password" />
        </Field>
        {m.error ? <ErrorBox error={m.error} /> : null}
        <Button type="submit" loading={m.isPending}>Install WordPress</Button>
      </form>
    </Card>
  );
}

function WpTools({ site, st }: { site: Site; st: WpStatus }) {
  const toast = useToast();
  const [out, setOut] = useState<string | null>(null);
  const [sr, setSr] = useState({ from: "", to: "", dry_run: true });
  const [pw, setPw] = useState({ user: "", password: "" });
  const admins = useQuery({ queryKey: ["wp-admins", site.name], queryFn: () => api.get<{ admins: string[] }>(`/sites/${site.name}/wordpress/admins`) });
  const list = admins.data?.admins ?? [];
  const [as, setAs] = useState("");
  const loginAs = as || list[0] || "";
  const login = useWpLogin(site.name, (msg) => toast("error", msg));
  const m = useMutation({
    mutationFn: (a: WpAction) => api.post<OkMsg>(`/sites/${site.name}/wordpress/cli`, a),
    onSuccess: (r, a) => {
      setOut(r.message);
      if (a.action === "reset_password") toast("ok", `Password of ${a.user} changed. Copy it now; it is not shown again.`);
    },
  });
  return (
    <div className="space-y-4">
      <Card>
        <CardTitle icon={<Logo name="wordpress" className="size-4" />}>WordPress</CardTitle>
        <div className="space-y-3 text-sm" data-testid="wp-status">
          <p>Version <span className="font-mono">{st.version}</span>{st.db && <> · database <span className="font-mono">{st.db}</span></>}</p>
          <div className="flex flex-wrap items-center gap-2">
            <Button onClick={() => login.open(loginAs)} loading={login.busy} disabled={!loginAs} data-testid="wp-login"><LogIn className="size-4" /> Log in to WP Admin</Button>
            {list.length > 1 && (
              <select aria-label="Sign in as" className="min-h-[var(--ctl-h)] rounded-[var(--r-ctl)] border border-[var(--border)] bg-transparent px-3 text-sm" value={loginAs} onChange={(e) => setAs(e.target.value)}>
                {list.map((u) => <option key={u} value={u}>{u}</option>)}
              </select>
            )}
            {list.length === 1 && <span className="text-[var(--muted)]">as <span className="font-mono">{loginAs}</span></span>}
            {admins.isSuccess && list.length === 0 && (
              <Input aria-label="Sign in as" placeholder="admin user name" value={as} onChange={(e) => setAs(e.target.value)} className="w-48" />
            )}
          </div>
          <p className="text-xs text-[var(--muted)]">Opens the dashboard already signed in, no password needed. The link works once, for 60 seconds.</p>
          <div className="flex flex-wrap gap-2">
            <Button variant="ghost" onClick={() => m.mutate({ action: "core_update" })} loading={m.isPending && m.variables?.action === "core_update"}>Update WordPress</Button>
            <Button variant="ghost" onClick={() => m.mutate({ action: "plugin_update_all" })} loading={m.isPending && m.variables?.action === "plugin_update_all"}>Update all plugins</Button>
          </div>
        </div>
      </Card>
      <Card>
        <CardTitle>Search and replace</CardTitle>
        <form className="space-y-3" onSubmit={(e) => { e.preventDefault(); m.mutate({ action: "search_replace", ...sr }); }}>
          <p className="text-sm text-[var(--muted)]">Safe for serialized data. Use it after moving the site to a new domain. A backup first is a good idea.</p>
          <Field label="Search for" htmlFor="sr-from"><Input id="sr-from" value={sr.from} onChange={(e) => setSr({ ...sr, from: e.target.value })} placeholder="http://old.example.com" /></Field>
          <Field label="Replace with" htmlFor="sr-to"><Input id="sr-to" value={sr.to} onChange={(e) => setSr({ ...sr, to: e.target.value })} placeholder="https://new.example.com" /></Field>
          <Toggle id="sr-dry" label="Dry run (only count changes)" checked={sr.dry_run} onChange={(v) => setSr({ ...sr, dry_run: v })} />
          <Button type="submit" disabled={!sr.from} loading={m.isPending && m.variables?.action === "search_replace"}>{sr.dry_run ? "Preview" : "Replace"}</Button>
        </form>
      </Card>
      <Card>
        <CardTitle icon={<KeyRound className="size-4" />}>Reset a user's password</CardTitle>
        <form className="space-y-3" onSubmit={(e) => { e.preventDefault(); m.mutate({ action: "reset_password", ...pw }); }}>
          <Field label="User name or email" htmlFor="wp-ru" help={list.length ? `Administrators: ${list.join(", ")}` : undefined}>
            <Input id="wp-ru" list="wp-admin-list" value={pw.user} onChange={(e) => setPw({ ...pw, user: e.target.value })} autoComplete="off" />
            <datalist id="wp-admin-list">{list.map((u) => <option key={u} value={u} />)}</datalist>
          </Field>
          <Field label="New password" htmlFor="wp-rp" help="At least 12 characters.">
            <div className="flex gap-2">
              <Input id="wp-rp" value={pw.password} onChange={(e) => setPw({ ...pw, password: e.target.value })} className="font-mono" autoComplete="new-password" />
              <Button type="button" variant="ghost" onClick={() => setPw({ ...pw, password: genPassword() })}>Generate</Button>
            </div>
          </Field>
          <Button type="submit" disabled={!pw.user || !pw.password} loading={m.isPending && m.variables?.action === "reset_password"}>Set password</Button>
        </form>
      </Card>
      {m.error ? <ErrorBox error={m.error} /> : null}
      {out !== null && (
        <Card>
          <CardTitle>Output</CardTitle>
          <pre className="max-h-80 overflow-auto whitespace-pre-wrap rounded-[var(--r-ctl)] bg-[var(--hover)] p-3 font-mono text-xs" data-testid="wp-output">{out}</pre>
        </Card>
      )}
    </div>
  );
}

export function WordPressTab({ site }: { site: Site }) {
  const server = useDbServer();
  const q = useQuery({ queryKey: ["wp", site.name], queryFn: () => api.get<WpStatus>(`/sites/${site.name}/wordpress`) });
  if (server.data && !server.data.running) {
    return (
      <Card>
        <CardTitle icon={<Logo name="wordpress" className="size-4" />}>WordPress</CardTitle>
        <p className="text-sm text-[var(--muted)]">WordPress needs MariaDB. <Link to="/databases" className="text-accent">Install it on the Databases page</Link></p>
      </Card>
    );
  }
  if (q.error) return <ErrorBox error={q.error} onRetry={() => q.refetch()} />;
  if (!q.data) return <Skeleton className="h-40" />;
  return q.data.installed ? <WpTools site={site} st={q.data} /> : <WpInstall site={site} onDone={() => q.refetch()} />;
}
