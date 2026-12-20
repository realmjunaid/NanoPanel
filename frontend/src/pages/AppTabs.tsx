// Tabs for Node / Python / bot projects: overview with service control,
// deploy (zip upload, live steps, releases, rollback), env vars, logs, settings.
import { useEffect, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { CheckCircle2, Circle, Eye, EyeOff, Loader2, Play, RefreshCw, Rocket, RotateCcw, Square, Trash2, Upload, XCircle } from "lucide-react";
import { api, upload, type AppRunState, type DeployProgress, type EnvVar, type NodeVersion, type ReleaseInfo, type Site } from "../lib/api";
import { Badge, Button, Card, CardTitle, ConfirmDialog, EmptyState, ErrorBox, Field, Input, Select, Skeleton, useToast } from "../components/ui";
import { botLabel } from "../components/BotPlatform";
import { cn, formatBytes, formatTime, timeAgo } from "../lib/utils";
import { GithubDeploy } from "./GitHub";

const STATE: Record<string, { label: string; tone: "green" | "red" | "amber" | "neutral" }> = {
  active: { label: "Running", tone: "green" },
  activating: { label: "Starting", tone: "amber" },
  failed: { label: "Crashed", tone: "red" },
  inactive: { label: "Stopped", tone: "neutral" },
  unknown: { label: "Unknown", tone: "neutral" },
  not_installed: { label: "Not deployed", tone: "neutral" },
};

export function useAppStatus(site: Site) {
  return useQuery({ queryKey: ["app", site.name], queryFn: () => api.get<AppRunState>(`/sites/${site.name}/app`), refetchInterval: 10_000 });
}

/** Where the Deploy tab picks up a deploy that was started from another tab. */
export const deployStartKey = (name: string) => ["deploy-start", name];

export function AppOverview({ site, onDeploy }: { site: Site; onDeploy: () => void }) {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useAppStatus(site);
  const ctl = useMutation({
    mutationFn: (a: "start" | "stop" | "restart") => api.post<{ message: string }>(`/sites/${site.name}/app/${a}`),
    onSuccess: (r) => { toast("ok", r.message); qc.invalidateQueries({ queryKey: ["app", site.name] }); },
    onError: (e: Error) => toast("error", e.message),
  });
  const git = useQuery({ queryKey: ["git", site.name], queryFn: () => api.get<{ source: { repo: string; branch: string } | null }>(`/sites/${site.name}/git`) });
  const source = git.data?.source ?? null;
  // Redeploy: fetch the newest commit of the saved branch and deploy it (manual, never automatic)
  const redeploy = useMutation({
    mutationFn: () => api.post<ReleaseInfo>(`/sites/${site.name}/git/deploy`, {}),
    onSuccess: (r) => { qc.setQueryData(deployStartKey(site.name), r.id); qc.invalidateQueries({ queryKey: ["releases", site.name] }); onDeploy(); },
    onError: (e: Error) => toast("error", e.message),
  });
  const app = site.app!;
  const st = q.data;
  const deployed = !!st?.release;
  const badge = STATE[deployed ? st!.state : "not_installed"] ?? STATE.unknown;
  const url = site.primary_domain ? `${site.ssl ? "https" : "http"}://${site.primary_domain}` : null;
  return (
    <div className="grid gap-6 lg:grid-cols-2">
      <Card>
        <CardTitle action={q.data ? <Badge tone={badge.tone}>{badge.label}</Badge> : undefined}>Service</CardTitle>
        {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !st ? <Skeleton className="h-24" /> : !deployed ? (
          <EmptyState icon={<Upload className="size-8" />} title="Not deployed yet" text="Upload your code as a .zip to start it." />
        ) : (
          <dl className="space-y-2 text-sm" data-testid="app-status">
            <div className="flex justify-between gap-3"><dt className="text-[var(--muted)]">Release</dt><dd className="font-mono">{st.release}</dd></div>
            {st.port && <div className="flex justify-between gap-3"><dt className="text-[var(--muted)]">Port</dt><dd className="font-mono">127.0.0.1:{st.port}</dd></div>}
            {st.memory != null && <div className="flex justify-between gap-3"><dt className="text-[var(--muted)]">Memory</dt><dd>{formatBytes(st.memory)}</dd></div>}
            {st.since && <div className="flex justify-between gap-3"><dt className="text-[var(--muted)]">Up since</dt><dd>{timeAgo(st.since)}</dd></div>}
            {st.worker != null && <div className="flex justify-between gap-3"><dt className="text-[var(--muted)]">Queue worker</dt><dd data-testid="worker-state">{(STATE[st.worker] ?? STATE.unknown).label}</dd></div>}
            {st.scheduler != null && <div className="flex justify-between gap-3"><dt className="text-[var(--muted)]">Scheduler</dt><dd data-testid="scheduler-state">{(STATE[st.scheduler] ?? STATE.unknown).label}</dd></div>}
          </dl>
        )}
        <div className="mt-4 flex flex-wrap gap-2">
          {source
            ? <Button onClick={() => redeploy.mutate()} loading={redeploy.isPending} title={`Deploys the newest commit of ${source.repo}@${source.branch}`}><Rocket className="size-4" /> {deployed ? "Redeploy" : "Deploy"}</Button>
            : <Button onClick={onDeploy} variant={deployed ? "secondary" : "primary"}><Upload className="size-4" /> {deployed ? "Deploy new version" : "Deploy"}</Button>}
          {deployed && (
            <>
              <Button variant="secondary" onClick={() => ctl.mutate("restart")} loading={ctl.isPending && ctl.variables === "restart"} title="Restarts the app with the same code and settings"><RotateCcw className="size-4" /> Reload</Button>
              {st?.state === "active"
                ? <Button variant="secondary" onClick={() => ctl.mutate("stop")} loading={ctl.isPending && ctl.variables === "stop"}><Square className="size-4" /> Stop</Button>
                : <Button variant="secondary" onClick={() => ctl.mutate("start")} loading={ctl.isPending && ctl.variables === "start"}><Play className="size-4" /> Start</Button>}
            </>
          )}
        </div>
      </Card>
      <Card>
        <CardTitle>Details</CardTitle>
        <dl className="space-y-2 text-sm">
          {[
            ["Type", site.kind === "bot" ? botLabel(site.bot_platform, site.kind_label) : site.kind_label],
            ...(site.primary_domain ? [["Primary domain", site.primary_domain]] : []),
            ["Runtime", app.node ? `Node.js ${app.node}` : site.kind === "rust" ? "Compiled Linux program" : "Python 3 (venv)"],
            ["Start", app.start_cmd],
            ...(app.worker_cmd ? [["Worker", app.worker_cmd]] : []),
            ...(app.scheduler_cmd ? [["Scheduler", app.scheduler_cmd]] : []),
            ...(site.kind === "rust" ? [["Source", app.build_cmd ? "Built on the server" : "Uploaded Linux program"]] : []),
            ["Served by", site.kind === "bot" ? "systemd (no web traffic)" : "Nginx → app port"],
            ...(site.kind !== "bot" ? [["HTTPS", site.ssl ? "on" : "off (Domains tab)"]] : []),
            ["Linux user", site.linux_user],
            ["Files", `${site.home}/current`],
            ["Created", formatTime(site.created_at)],
          ].map(([k, v]) => (
            <div key={k} className="flex justify-between gap-3"><dt className="shrink-0 text-[var(--muted)]">{k}</dt><dd className="truncate font-medium">{v}</dd></div>
          ))}
        </dl>
        {url && <a href={url} target="_blank" rel="noreferrer noopener" className="mt-4 inline-flex min-h-[var(--ctl-h)] items-center text-sm font-medium text-accent">Open {site.primary_domain} ↗</a>}
      </Card>
    </div>
  );
}

const STEPS = ["Unpack", "Runtime", "Install", "Build", "Start", "Health check", "Switch traffic"];
/** Laravel: composer, a database backup and migrations, then the folder swap. */
const LARAVEL_STEPS = ["Unpack", "Runtime", "Install", "Backup", "Migrate", "Switch", "Optimize"];
const STATIC_STEPS = ["Unpack", "Check", "Switch"];

function stepStates(p: DeployProgress | undefined, site: Site) {
  const app = site.app;
  const skip = new Set<string>();
  if (app && !app.install_cmd) skip.add("Install");
  if (app && !app.build_cmd) skip.add("Build");
  const seen = (p?.log ?? "").split("\n").filter((l) => l.startsWith("==> ")).map((l) => l.slice(4));
  const reached = (s: string) => seen.some((x) => x.startsWith(s));
  const steps = (app ? STEPS : site.kind === "static" ? STATIC_STEPS : LARAVEL_STEPS).filter((s) => !skip.has(s));
  const lastIdx = Math.max(-1, ...steps.map((s, i) => (reached(s) ? i : -1)));
  return steps.map((s, i) => {
    let st: "done" | "run" | "fail" | "todo" = "todo";
    if (i < lastIdx) st = "done";
    else if (i === lastIdx) st = p?.release.state === "running" ? "run" : p?.release.state === "ok" ? "done" : "fail";
    return { name: s, st };
  });
}

function LiveDeploy({ site, id, onDone }: { site: Site; id: string; onDone: () => void }) {
  const q = useQuery({
    queryKey: ["deploy", site.name, id],
    queryFn: () => api.get<DeployProgress>(`/sites/${site.name}/deploys/${id}`),
    refetchInterval: (qq) => (qq.state.data?.release.state === "running" || !qq.state.data ? 1000 : false),
  });
  const pre = useRef<HTMLPreElement>(null);
  const told = useRef(false);
  const state = q.data?.release.state;
  useEffect(() => { if (pre.current) pre.current.scrollTop = pre.current.scrollHeight; }, [q.data?.log]);
  useEffect(() => {
    if (state && state !== "running" && !told.current) {
      told.current = true;
      onDone();
    }
  }, [state, onDone]);
  const steps = stepStates(q.data, site);
  return (
    <Card>
      <CardTitle action={state ? <Badge tone={state === "ok" ? "green" : state === "failed" ? "red" : "amber"}>{state === "ok" ? "Live" : state === "failed" ? "Failed" : "Deploying"}</Badge> : undefined}>
        Deploy {id}
      </CardTitle>
      <ol className="mb-4 grid gap-2 sm:grid-cols-4" data-testid="deploy-steps">
        {steps.map((s) => (
          <li key={s.name} className="flex items-center gap-2 text-sm" data-state={s.st}>
            {s.st === "done" ? <CheckCircle2 className="size-4 text-ok" /> : s.st === "run" ? <Loader2 className="size-4 animate-spin text-accent" />
              : s.st === "fail" ? <XCircle className="size-4 text-danger" /> : <Circle className="size-4 text-[var(--muted)]" />}
            <span className={cn(s.st === "todo" && "text-[var(--muted)]")}>{s.name}</span>
          </li>
        ))}
      </ol>
      {state === "failed" && <div className="mb-3"><ErrorBox error={{ message: q.data!.release.message, hint: "The previous version keeps running." }} /></div>}
      <pre ref={pre} data-testid="deploy-log" className="max-h-80 overflow-auto rounded-[var(--r-ctl)] bg-neutral-950 p-3 font-mono text-xs leading-relaxed whitespace-pre-wrap text-neutral-200">
        {q.data?.log || "Waiting..."}
      </pre>
    </Card>
  );
}

export function Deploy({ site }: { site: Site }) {
  const qc = useQueryClient();
  const toast = useToast();
  const [file, setFile] = useState<File | null>(null);
  const [progress, setProgress] = useState(0);
  const [current, setCurrent] = useState<string | null>(() => qc.getQueryData<string>(deployStartKey(site.name)) ?? null);
  const [rollingTo, setRollingTo] = useState<ReleaseInfo | null>(null);
  const [deleting, setDeleting] = useState<ReleaseInfo | null>(null);
  const releases = useQuery({ queryKey: ["releases", site.name], queryFn: () => api.get<ReleaseInfo[]>(`/sites/${site.name}/releases`) });
  const refresh = () => { qc.invalidateQueries({ queryKey: ["releases", site.name] }); qc.invalidateQueries({ queryKey: ["app", site.name] }); };
  const running = releases.data?.find((r) => r.state === "running");
  const shown = current ?? running?.id ?? null;
  const send = useMutation({
    mutationFn: () => upload<ReleaseInfo>(`/sites/${site.name}/deploy`, file!, setProgress),
    onSuccess: (r) => { setCurrent(r.id); setFile(null); setProgress(0); refresh(); },
  });
  const rollback = useMutation({
    mutationFn: (r: ReleaseInfo) => api.post<{ message: string }>(`/sites/${site.name}/releases/${r.id}/rollback`),
    onSuccess: (r) => { toast("ok", r.message); setRollingTo(null); refresh(); },
  });
  const remove = useMutation({
    mutationFn: (r: ReleaseInfo) => api.del<{ message: string }>(`/sites/${site.name}/releases/${r.id}`),
    onSuccess: (r, rel) => { toast("ok", r.message); setDeleting(null); if (current === rel.id) setCurrent(null); refresh(); },
  });
  return (
    <div className="space-y-6">
      <GithubDeploy site={site} running={!!running} onStarted={(r) => { setCurrent(r.id); refresh(); }} />
      <Card>
        <CardTitle icon={<Upload className="size-4" />}>Upload and deploy</CardTitle>
        {site.kind === "static" ? (
          <p className="mb-4 text-sm text-[var(--muted)]" data-testid="static-deploy-help">
            Upload your site as a .zip (max 500 MB). It needs an index.html at the top, or in a dist/, build/, public/, docs/, _site/ or out/ folder.
            The panel unpacks it next to the live site, then switches to it. If anything fails, the live site stays as it is.
            Files you changed by hand in the Files tab are replaced, but the old version is kept: press Restore to bring it back.
          </p>
        ) : site.kind === "laravel" ? (
          <p className="mb-4 text-sm text-[var(--muted)]" data-testid="laravel-deploy-help">
            Upload your Laravel project as a .zip (max 500 MB, vendor/ and node_modules/ not needed). The panel unpacks it next to the live site, keeps your
            .env and storage/ (uploads), runs composer install, backs up the database, runs migrations, then switches to the new code.
            If anything fails, the live site stays as it is. You can still change single files in the Files tab.
          </p>
        ) : (
          <p className="mb-4 text-sm text-[var(--muted)]">
            Upload your project as a .zip (max 500 MB, without node_modules or .venv). The panel installs, builds and starts it in a second slot,
            checks it, then switches traffic. If anything fails, the running version stays.
          </p>
        )}
        <form className="flex flex-wrap items-center gap-3" onSubmit={(e) => { e.preventDefault(); if (file) send.mutate(); }}>
          <input type="file" accept=".zip,application/zip" aria-label="Project zip" data-testid="zip-input"
            onChange={(e) => setFile(e.target.files?.[0] ?? null)}
            className="min-h-[var(--ctl-h)] flex-1 text-sm file:mr-3 file:min-h-[var(--ctl-h)] file:rounded-[var(--r-ctl)] file:border-0 file:bg-[var(--hover)] file:px-4 file:font-medium dark:file:bg-white/10" />
          <Button type="submit" disabled={!file || !!running} loading={send.isPending}><Upload className="size-4" /> Deploy</Button>
        </form>
        {send.isPending && progress > 0 && progress < 1 && (
          <div className="mt-3 h-2 overflow-hidden rounded-full bg-[var(--hover)]" role="progressbar" aria-valuenow={Math.round(progress * 100)}>
            <div className="h-full bg-accent transition-all" style={{ width: `${progress * 100}%` }} />
          </div>
        )}
        {send.error && <div className="mt-3"><ErrorBox error={send.error} /></div>}
      </Card>

      {shown && <LiveDeploy key={shown} site={site} id={shown} onDone={refresh} />}

      <Card>
        <CardTitle action={<Button variant="ghost" aria-label="Refresh releases" onClick={() => releases.refetch()} loading={releases.isFetching}><RefreshCw className="size-4" /></Button>}>Releases</CardTitle>
        {releases.error ? <ErrorBox error={releases.error} onRetry={() => releases.refetch()} /> : !releases.data ? <Skeleton className="h-24" /> : releases.data.length === 0 ? (
          <EmptyState icon={<Upload className="size-8" />} title="No deploys yet" />
        ) : (
          <ul className="divide-y divide-[var(--border)]" data-testid="releases">
            {releases.data.map((r) => (
              <li key={r.id} className="flex flex-wrap items-center gap-2 py-3">
                <button className="min-w-0 flex-1 text-left" onClick={() => setCurrent(r.id)}>
                  <p className="font-mono text-sm font-medium">{r.id}</p>
                  <p className="truncate text-xs text-[var(--muted)]">{timeAgo(r.created_at)} · {r.commit ? `${r.commit.sha.slice(0, 7)} ${r.commit.message} · ` : ""}{r.message}</p>
                </button>
                {r.live ? <Badge tone="green">Live</Badge> : r.state === "failed" ? <Badge tone="red">Failed</Badge> : r.state === "running" ? <Badge tone="amber">Deploying</Badge> : (
                  <Button variant="secondary" onClick={() => setRollingTo(r)}><RotateCcw className="size-4" /> Restore</Button>
                )}
                {!r.live && r.state !== "running" && (
                  <Button variant="ghost" aria-label={`Delete release ${r.id}`} title="Delete this release" onClick={() => setDeleting(r)} disabled={!!running}>
                    <Trash2 className="size-4 text-danger" />
                  </Button>
                )}
              </li>
            ))}
          </ul>
        )}
        <p className="mt-3 text-xs text-[var(--muted)]">
          {site.kind === "laravel"
            ? "The last 5 good releases are kept so you can restore one; older ones are deleted automatically. Restore and delete change only the code: .env, storage/ and the database stay as they are (each deploy backs the database up first, see Backups)."
            : "The last 5 good releases are kept so you can restore one; older ones are deleted automatically. Deleting a release removes only its code, never data/, .env or the database."}
        </p>
      </Card>
      <ConfirmDialog open={!!rollingTo} onClose={() => setRollingTo(null)} title="Restore release"
        text={site.kind === "laravel"
          ? `Put the code of release ${rollingTo?.id ?? ""} live again. .env and storage/ stay as they are now; the database is not rolled back.`
          : site.kind === "static"
          ? `Put the files of release ${rollingTo?.id ?? ""} live again. The files that are live now are kept as a release, so you can switch back.`
          : `Start release ${rollingTo?.id ?? ""} and switch ${site.kind === "bot" ? "the bot" : "traffic"} to it. Environment variables stay as they are now.`}
        word={site.name} action="Restore" onConfirm={() => rollingTo && rollback.mutate(rollingTo)} loading={rollback.isPending} error={rollback.error} />
      <ConfirmDialog open={!!deleting} onClose={() => setDeleting(null)} title="Delete release"
        text={`Release ${deleting?.id ?? ""} and its deploy log are removed from the server for good; it can no longer be restored. Your data/ folder, .env and database are not touched.`}
        word={site.name} action="Delete" onConfirm={() => deleting && remove.mutate(deleting)} loading={remove.isPending} error={remove.error} />
    </div>
  );
}

const ENV_KEY = /^[A-Z_][A-Z0-9_]*$/;

/** One variable per line, NAME=value. Blank lines and # comments are skipped. */
export function parseEnv(text: string): { vars: EnvVar[]; error: string | null } {
  const vars: EnvVar[] = [];
  const seen = new Set<string>();
  const lines = text.split(/\r?\n/);
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i].trim();
    if (!line || line.startsWith("#")) continue;
    const body = line.replace(/^export\s+/, "");
    const eq = body.indexOf("=");
    if (eq < 1) return { vars: [], error: `Line ${i + 1}: write it as NAME=value.` };
    const key = body.slice(0, eq).trim();
    if (key.length > 64 || !ENV_KEY.test(key)) return { vars: [], error: `Line ${i + 1}: "${key.slice(0, 40)}" is not a valid name (capital letters, digits and _ only).` };
    if (seen.has(key)) return { vars: [], error: `Line ${i + 1}: ${key} is listed twice.` };
    seen.add(key);
    vars.push({ key, value: body.slice(eq + 1) });
  }
  return { vars, error: null };
}

export const envText = (vars: EnvVar[]) => vars.map((v) => `${v.key}=${v.value}`).join("\n");
const maskEnvText = (raw: string) => raw.split("\n").map((line) => {
  const eq = line.indexOf("=");
  if (eq < 1) return line;
  const val = line.slice(eq + 1);
  return `${line.slice(0, eq)}=${val ? "\u2022".repeat(Math.min(val.length, 12)) : ""}`;
}).join("\n");

export function Environment({ site }: { site: Site }) {
  const toast = useToast();
  const q = useQuery({ queryKey: ["env", site.name], queryFn: () => api.get<EnvVar[]>(`/sites/${site.name}/env`) });
  const [text, setText] = useState<string | null>(null);
  const [show, setShow] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const saved = q.data ? envText(q.data) : "";
  const value = text ?? saved;
  const dirty = text !== null && text !== saved;
  const save = useMutation({
    mutationFn: (vars: EnvVar[]) => api.put<{ message: string }>(`/sites/${site.name}/env`, vars),
    onSuccess: (r) => { toast("ok", r.message); setText(null); setProblem(null); q.refetch(); },
  });
  const submit = () => {
    const p = parseEnv(value);
    setProblem(p.error);
    if (!p.error) save.mutate(p.vars);
  };
  return (
    <Card>
      <CardTitle action={<Button variant="ghost" onClick={() => setShow(!show)} aria-label={show ? "Hide values" : "Show values"}>{show ? <EyeOff className="size-4" /> : <Eye className="size-4" />}</Button>}>
        Environment Settings
      </CardTitle>
      <p className="mb-4 text-sm text-[var(--muted)]">
        One variable per line, like <span className="font-mono">NAME=value</span>. Stored in {site.home}/shared/.env (only the app user can read it). Saving restarts a running app. SQLite and other files in <span className="font-mono">data/</span> are kept automatically in <span className="font-mono">shared/data</span> on every deploy — download them from Files → shared → data.
      </p>
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !q.data ? <Skeleton className="h-40" /> : (
        <form onSubmit={(e) => { e.preventDefault(); submit(); }} className="space-y-3">
          {show ? (
            <textarea
              aria-label="Environment variables" data-testid="env" value={value} rows={14} spellCheck={false} autoComplete="off" autoCapitalize="off"
              onChange={(e) => { setText(e.target.value); setProblem(null); }}
              placeholder={"NODE_ENV=production\nPORT=3000"}
              className="w-full rounded-[var(--r-ctl)] border border-[var(--border)] bg-[var(--card)] p-3 font-mono text-sm leading-relaxed outline-none focus:border-accent focus:ring-2 focus:ring-accent/20"
            />
          ) : (
            <textarea
              aria-label="Environment variables (values hidden)" data-testid="env-hidden" value={maskEnvText(value)} rows={Math.max(4, Math.min(14, value.split("\n").length))} readOnly
              onClick={() => setShow(true)} placeholder="No variables yet. Press the eye to add some."
              className="w-full cursor-pointer rounded-[var(--r-ctl)] border border-[var(--border)] bg-[var(--card)] p-3 font-mono text-sm leading-relaxed text-[var(--muted)] outline-none"
            />
          )}
          {!show && <p className="text-xs text-[var(--muted)]">Values are hidden. Press the eye (or the box) to show and edit them.</p>}
          {problem && <ErrorBox error={{ message: problem }} />}
          {save.error && <ErrorBox error={save.error} />}
          <div className="flex justify-end gap-2">
            {dirty && <Button type="button" variant="ghost" onClick={() => { setText(null); setProblem(null); }}>Discard</Button>}
            <Button type="submit" loading={save.isPending} disabled={!dirty}>Save</Button>
          </div>
        </form>
      )}
    </Card>
  );
}

const NODE_VERSIONS: NodeVersion[] = ["24", "22", "20", "18"];

export function AppSettings({ site }: { site: Site }) {
  const qc = useQueryClient();
  const toast = useToast();
  const a = site.app!;
  const [node, setNode] = useState<NodeVersion>(a.node ?? "22");
  const [install, setInstall] = useState(a.install_cmd);
  const [build, setBuild] = useState(a.build_cmd);
  const [start, setStart] = useState(a.start_cmd);
  const [health, setHealth] = useState(a.health_path);
  const [worker, setWorker] = useState(a.worker_cmd ?? "");
  const [scheduler, setScheduler] = useState(a.scheduler_cmd ?? "");
  const rust = site.kind === "rust";
  const save = useMutation({
    mutationFn: () => api.put<Site>(`/sites/${site.name}/app`, { node: a.node ? node : null, install_cmd: install, build_cmd: build, start_cmd: start, health_path: health, worker_cmd: worker, scheduler_cmd: scheduler }),
    onSuccess: (s) => { qc.setQueryData(["site", site.name], s); toast("ok", "Saved. Deploy again to use the new commands."); },
  });
  return (
    <Card>
      <CardTitle>Deploy configuration</CardTitle>
      <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); save.mutate(); }}>
        {a.node && (
          <Field label="Node.js version" htmlFor="app-node">
            <Select id="app-node" value={node} onChange={(e) => setNode(e.target.value as NodeVersion)}>
              {NODE_VERSIONS.map((v) => <option key={v} value={v}>Node.js {v}</option>)}
            </Select>
          </Field>
        )}
        {!rust && <Field label="Install command" htmlFor="app-install"><Input id="app-install" value={install} onChange={(e) => setInstall(e.target.value)} className="font-mono" /></Field>}
        <Field label="Build command" htmlFor="app-build" help={rust ? "Empty: you upload a finished Linux program. To build from GitHub on the server use cargo install --path . --root . --locked and start ./bin/<program>." : undefined}><Input id="app-build" value={build} onChange={(e) => setBuild(e.target.value)} className="font-mono" /></Field>
        <Field label="Start command" htmlFor="app-start"><Input id="app-start" value={start} onChange={(e) => setStart(e.target.value)} className="font-mono" required /></Field>
        {site.kind !== "bot" && (
          <Field label="Health check path" htmlFor="app-health" help={`Ports: ${a.port_a} and ${a.port_b} (two slots for zero-downtime deploys).`}>
            <Input id="app-health" value={health} onChange={(e) => setHealth(e.target.value)} className="font-mono" />
          </Field>
        )}
        {site.kind !== "bot" && (
          <Field label="Queue worker command" htmlFor="app-worker" help="Optional. Runs as its own service next to the app, for example ./laravel-store queue:work. Empty means no worker.">
            <Input id="app-worker" value={worker} onChange={(e) => setWorker(e.target.value)} className="font-mono" placeholder="./laravel-store queue:work" autoComplete="off" />
          </Field>
        )}
        {site.kind !== "bot" && (
          <Field label="Scheduler command" htmlFor="app-scheduler" help="Optional. Runs your scheduled tasks as its own service, for example ./laravel-store schedule:work. Empty means none.">
            <Input id="app-scheduler" value={scheduler} onChange={(e) => setScheduler(e.target.value)} className="font-mono" placeholder="./laravel-store schedule:work" autoComplete="off" />
          </Field>
        )}
        {save.error && <ErrorBox error={save.error} />}
        <Button type="submit" loading={save.isPending}>Save</Button>
      </form>
    </Card>
  );
}
