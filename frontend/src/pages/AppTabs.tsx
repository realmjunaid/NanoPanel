// Tabs for Node / Python / bot projects: overview with service control,
// deploy (zip upload, live steps, releases, rollback), env vars, logs, settings.
import { useEffect, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { CheckCircle2, Circle, Eye, EyeOff, Loader2, Play, Plus, RefreshCw, RotateCcw, Square, Trash2, Upload, XCircle } from "lucide-react";
import { api, upload, type AppRunState, type DeployProgress, type EnvVar, type NodeVersion, type ReleaseInfo, type Site } from "../lib/api";
import { Badge, Button, Card, CardTitle, ConfirmDialog, EmptyState, ErrorBox, Field, Input, Select, Skeleton, Toggle, useToast } from "../components/ui";
import { cn, formatBytes, formatTime, timeAgo } from "../lib/utils";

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

export function AppOverview({ site, onDeploy }: { site: Site; onDeploy: () => void }) {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useAppStatus(site);
  const ctl = useMutation({
    mutationFn: (a: "start" | "stop" | "restart") => api.post<{ message: string }>(`/sites/${site.name}/app/${a}`),
    onSuccess: (r) => { toast("ok", r.message); qc.invalidateQueries({ queryKey: ["app", site.name] }); },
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
          </dl>
        )}
        <div className="mt-4 flex flex-wrap gap-2">
          {!deployed ? <Button onClick={onDeploy}><Upload className="size-4" /> Deploy</Button> : (
            <>
              {st?.state === "active"
                ? <Button variant="secondary" onClick={() => ctl.mutate("stop")} loading={ctl.isPending && ctl.variables === "stop"}><Square className="size-4" /> Stop</Button>
                : <Button onClick={() => ctl.mutate("start")} loading={ctl.isPending && ctl.variables === "start"}><Play className="size-4" /> Start</Button>}
              <Button variant="secondary" onClick={() => ctl.mutate("restart")} loading={ctl.isPending && ctl.variables === "restart"}><RotateCcw className="size-4" /> Restart</Button>
            </>
          )}
        </div>
      </Card>
      <Card>
        <CardTitle>Details</CardTitle>
        <dl className="space-y-2 text-sm">
          {[
            ["Type", site.kind_label],
            ...(site.primary_domain ? [["Primary domain", site.primary_domain]] : []),
            ["Runtime", app.node ? `Node.js ${app.node}` : "Python 3 (venv)"],
            ["Start", app.start_cmd],
            ["Served by", site.kind === "bot" ? "systemd (no web traffic)" : "Nginx → app port"],
            ...(site.kind !== "bot" ? [["HTTPS", site.ssl ? "on" : "off (Domains tab)"]] : []),
            ["Linux user", site.linux_user],
            ["Files", `${site.home}/current`],
            ["Created", formatTime(site.created_at)],
          ].map(([k, v]) => (
            <div key={k} className="flex justify-between gap-3"><dt className="shrink-0 text-[var(--muted)]">{k}</dt><dd className="truncate font-medium">{v}</dd></div>
          ))}
        </dl>
        {url && <a href={url} target="_blank" rel="noreferrer noopener" className="mt-4 inline-flex min-h-11 items-center text-sm font-medium text-accent">Open {site.primary_domain} ↗</a>}
      </Card>
    </div>
  );
}

const STEPS = ["Unpack", "Runtime", "Install", "Build", "Start", "Health check", "Switch traffic"];

function stepStates(p: DeployProgress | undefined, site: Site) {
  const app = site.app!;
  const skip = new Set<string>();
  if (!app.install_cmd) skip.add("Install");
  if (!app.build_cmd) skip.add("Build");
  const seen = (p?.log ?? "").split("\n").filter((l) => l.startsWith("==> ")).map((l) => l.slice(4));
  const reached = (s: string) => seen.some((x) => x.startsWith(s));
  const steps = STEPS.filter((s) => !skip.has(s));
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
  const state = q.data?.release.state;
  useEffect(() => { if (pre.current) pre.current.scrollTop = pre.current.scrollHeight; }, [q.data?.log]);
  useEffect(() => { if (state && state !== "running") onDone(); }, [state, onDone]);
  const steps = stepStates(q.data, site);
  return (
    <Card>
      <CardTitle action={state ? <Badge tone={state === "ok" ? "green" : state === "failed" ? "red" : "amber"}>{state === "ok" ? "Live" : state === "failed" ? "Failed" : "Deploying"}</Badge> : undefined}>
        Deploy {id}
      </CardTitle>
      <ol className="mb-4 grid gap-2 sm:grid-cols-4" data-testid="deploy-steps">
        {steps.map((s) => (
          <li key={s.name} className="flex items-center gap-2 text-sm" data-state={s.st}>
            {s.st === "done" ? <CheckCircle2 className="size-4 text-emerald-600" /> : s.st === "run" ? <Loader2 className="size-4 animate-spin text-accent" />
              : s.st === "fail" ? <XCircle className="size-4 text-red-600" /> : <Circle className="size-4 text-[var(--muted)]" />}
            <span className={cn(s.st === "todo" && "text-[var(--muted)]")}>{s.name}</span>
          </li>
        ))}
      </ol>
      {state === "failed" && <div className="mb-3"><ErrorBox error={{ message: q.data!.release.message, hint: "The previous version keeps running." }} /></div>}
      <pre ref={pre} data-testid="deploy-log" className="max-h-80 overflow-auto rounded-xl bg-neutral-950 p-3 font-mono text-xs leading-relaxed whitespace-pre-wrap text-neutral-200">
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
  const [current, setCurrent] = useState<string | null>(null);
  const [rollingTo, setRollingTo] = useState<ReleaseInfo | null>(null);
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
  return (
    <div className="space-y-6">
      <Card>
        <CardTitle icon={<Upload className="size-4" />}>Upload and deploy</CardTitle>
        <p className="mb-4 text-sm text-[var(--muted)]">
          Upload your project as a .zip (max 500 MB, without node_modules or .venv). The panel installs, builds and starts it in a second slot,
          checks it, then switches traffic. If anything fails, the running version stays.
        </p>
        <form className="flex flex-wrap items-center gap-3" onSubmit={(e) => { e.preventDefault(); if (file) send.mutate(); }}>
          <input type="file" accept=".zip,application/zip" aria-label="Project zip" data-testid="zip-input"
            onChange={(e) => setFile(e.target.files?.[0] ?? null)}
            className="min-h-11 flex-1 text-sm file:mr-3 file:min-h-11 file:rounded-xl file:border-0 file:bg-black/5 file:px-4 file:font-medium dark:file:bg-white/10" />
          <Button type="submit" disabled={!file || !!running} loading={send.isPending}><Upload className="size-4" /> Deploy</Button>
        </form>
        {send.isPending && progress > 0 && progress < 1 && (
          <div className="mt-3 h-2 overflow-hidden rounded-full bg-black/5 dark:bg-white/10" role="progressbar" aria-valuenow={Math.round(progress * 100)}>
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
                  <p className="truncate text-xs text-[var(--muted)]">{timeAgo(r.created_at)} · {r.message}</p>
                </button>
                {r.live ? <Badge tone="green">Live</Badge> : r.state === "failed" ? <Badge tone="red">Failed</Badge> : r.state === "running" ? <Badge tone="amber">Deploying</Badge> : (
                  <Button variant="secondary" onClick={() => setRollingTo(r)}><RotateCcw className="size-4" /> Roll back</Button>
                )}
              </li>
            ))}
          </ul>
        )}
        <p className="mt-3 text-xs text-[var(--muted)]">The last 5 good releases are kept for rollback.</p>
      </Card>
      <ConfirmDialog open={!!rollingTo} onClose={() => setRollingTo(null)} title="Roll back"
        text={`Start release ${rollingTo?.id ?? ""} and switch traffic to it. Environment variables stay as they are now.`}
        word={site.name} action="Roll back" onConfirm={() => rollingTo && rollback.mutate(rollingTo)} loading={rollback.isPending} error={rollback.error} />
    </div>
  );
}

export function Environment({ site }: { site: Site }) {
  const toast = useToast();
  const q = useQuery({ queryKey: ["env", site.name], queryFn: () => api.get<EnvVar[]>(`/sites/${site.name}/env`) });
  const [rows, setRows] = useState<EnvVar[] | null>(null);
  const [show, setShow] = useState(false);
  const vars = rows ?? q.data ?? [];
  const set = (i: number, k: keyof EnvVar, v: string) => setRows(vars.map((r, j) => (j === i ? { ...r, [k]: k === "key" ? v.toUpperCase() : v } : r)));
  const save = useMutation({
    mutationFn: () => api.put<{ message: string }>(`/sites/${site.name}/env`, vars.filter((r) => r.key.trim())),
    onSuccess: (r) => { toast("ok", r.message); setRows(null); q.refetch(); },
  });
  return (
    <Card>
      <CardTitle action={<Button variant="ghost" onClick={() => setShow(!show)} aria-label={show ? "Hide values" : "Show values"}>{show ? <EyeOff className="size-4" /> : <Eye className="size-4" />}</Button>}>
        Environment variables
      </CardTitle>
      <p className="mb-4 text-sm text-[var(--muted)]">Stored in {site.home}/shared/.env (only the app user can read it). Saving restarts a running app.</p>
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !q.data ? <Skeleton className="h-24" /> : (
        <form onSubmit={(e) => { e.preventDefault(); save.mutate(); }} className="space-y-3">
          <ul className="space-y-2" data-testid="env">
            {vars.map((r, i) => (
              <li key={i} className="flex gap-2">
                <Input aria-label="Name" value={r.key} onChange={(e) => set(i, "key", e.target.value)} placeholder="NAME" className="w-2/5 font-mono" autoComplete="off" />
                <Input aria-label="Value" value={r.value} onChange={(e) => set(i, "value", e.target.value)} type={show ? "text" : "password"} className="flex-1 font-mono" autoComplete="off" />
                <Button type="button" variant="ghost" aria-label={`Remove ${r.key}`} onClick={() => setRows(vars.filter((_, j) => j !== i))}><Trash2 className="size-4" /></Button>
              </li>
            ))}
          </ul>
          {vars.length === 0 && <p className="text-sm text-[var(--muted)]">No variables yet.</p>}
          {save.error && <ErrorBox error={save.error} />}
          <div className="flex gap-2">
            <Button type="button" variant="secondary" onClick={() => setRows([...vars, { key: "", value: "" }])}><Plus className="size-4" /> Add</Button>
            <Button type="submit" loading={save.isPending} disabled={rows === null}>Save</Button>
          </div>
        </form>
      )}
    </Card>
  );
}

export function Logs({ site }: { site: Site }) {
  const [lines, setLines] = useState(200);
  const [follow, setFollow] = useState(true);
  const q = useQuery({
    queryKey: ["logs", site.name, lines],
    queryFn: () => api.get<{ text: string }>(`/sites/${site.name}/logs?lines=${lines}`),
    refetchInterval: follow ? 3000 : false,
  });
  const pre = useRef<HTMLPreElement>(null);
  useEffect(() => { if (follow && pre.current) pre.current.scrollTop = pre.current.scrollHeight; }, [q.data, follow]);
  return (
    <Card>
      <CardTitle action={
        <div className="flex items-center gap-2">
          <Select aria-label="Lines" value={lines} onChange={(e) => setLines(Number(e.target.value))} className="w-28">
            {[100, 200, 500, 1000, 2000].map((n) => <option key={n} value={n}>{n} lines</option>)}
          </Select>
          <Button variant="ghost" aria-label="Refresh logs" onClick={() => q.refetch()} loading={q.isFetching}><RefreshCw className="size-4" /></Button>
        </div>
      }>App logs</CardTitle>
      <div className="mb-3"><Toggle id="follow" checked={follow} onChange={setFollow} label="Follow (refresh every 3 seconds)" /></div>
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : (
        <pre ref={pre} data-testid="app-logs" className="max-h-[60vh] min-h-40 overflow-auto rounded-xl bg-neutral-950 p-3 font-mono text-xs leading-relaxed whitespace-pre-wrap text-neutral-200">
          {q.data ? q.data.text || "No output yet." : "Loading..."}
        </pre>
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
  const save = useMutation({
    mutationFn: () => api.put<Site>(`/sites/${site.name}/app`, { node: a.node ? node : null, install_cmd: install, build_cmd: build, start_cmd: start, health_path: health }),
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
        <Field label="Install command" htmlFor="app-install"><Input id="app-install" value={install} onChange={(e) => setInstall(e.target.value)} className="font-mono" /></Field>
        <Field label="Build command" htmlFor="app-build"><Input id="app-build" value={build} onChange={(e) => setBuild(e.target.value)} className="font-mono" /></Field>
        <Field label="Start command" htmlFor="app-start"><Input id="app-start" value={start} onChange={(e) => setStart(e.target.value)} className="font-mono" required /></Field>
        {site.kind !== "bot" && (
          <Field label="Health check path" htmlFor="app-health" help={`Ports: ${a.port_a} and ${a.port_b} (two slots for zero-downtime deploys).`}>
            <Input id="app-health" value={health} onChange={(e) => setHealth(e.target.value)} className="font-mono" />
          </Field>
        )}
        {save.error && <ErrorBox error={save.error} />}
        <Button type="submit" loading={save.isPending}>Save</Button>
      </form>
    </Card>
  );
}
