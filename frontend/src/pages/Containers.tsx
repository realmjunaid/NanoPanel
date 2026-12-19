import { useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useNavigate, useParams } from "@tanstack/react-router";
import { ArrowUpCircle, Bot, Boxes, Check, Code2, Download, ExternalLink, FileCode2, Hammer, Lock, Play, Plus, RotateCw, ShieldCheck, Square, Trash2, Upload } from "lucide-react";
import {
  api, type AgentTemplate, type CatalogCompose, type CatalogEntry, type ContainerAction, type ContainerProject, type ProjectStatus, type ResourceLimits, type RuntimeStatus, type TemplateView,
} from "../lib/api";
import { Badge, Button, Card, CardTitle, ConfirmDialog, EmptyState, ErrorBox, Field, Input, Meter, Select, Skeleton, Tabs, Toggle, useToast } from "../components/ui";
import { ProjectBandwidthCard } from "../components/Bandwidth";
import { PageHeader } from "../components/Layout";
import { Logo } from "../components/KindIcon";
import type { LogoName } from "../components/logos";
import { cn, formatBytes, genPassword } from "../lib/utils";
import { METRIC } from "../lib/brand";
import { slugify } from "./NewProject";
import { SiteBackupSchedule, SiteRemoteBackups } from "./Backups";
import { LocalBackups } from "./Project";
import { FilesTab } from "./Files";

export const CONTAINER_COLOR = { compose: "#2496ED", n8n: "#EA4B71", hermes: "#7C3AED", openclaw: "#E8590C" } as const;

// Real logos: Simple Icons marks (CC0) inline; Hermes and OpenClaw from
// their own repositories (MIT); Rakazo's mark from its repository
// (Apache-2.0); nanobot, Manifest and TierGates marks from their
// repositories (MIT).
// Served from /logos.
const TEMPLATE_LOGO: Record<string, { mark: LogoName } | { src: string; color: string }> = {
  n8n: { mark: "n8n" },
  "uptime-kuma": { mark: "uptimekuma" },
  gitea: { mark: "gitea" },
  wordpress: { mark: "wordpress" },
  hermes: { src: "/logos/hermes.svg", color: "#7C3AED" },
  openclaw: { src: "/logos/openclaw.svg", color: "#E8590C" },
  rakazo: { src: "/logos/rakazo.webp", color: "#F97316" },
  nanobot: { src: "/logos/nanobot.svg", color: "#0EA5E9" },
  manifest: { src: "/logos/manifest.webp", color: "#2430F0" },
  tiergates: { src: "/logos/tiergates.svg", color: "#2BE1B7" },
  nod: { src: "/logos/nod.png", color: "#FF91AC" },
};

/** The logo of a template (compose app or AI agent) on a tinted tile. */
export function TemplateLogo({ id, className }: { id: string; className?: string }) {
  const l = TEMPLATE_LOGO[id];
  if (!l) return <ContainerIcon kind="compose" template={null} className={className} />;
  const color = "mark" in l ? (id === "n8n" ? CONTAINER_COLOR.n8n : undefined) : l.color;
  return (
    <span className={cn("np-tint relative flex size-10 shrink-0 items-center justify-center rounded-[var(--r-card)]", className)} style={{ "--c": color ?? "#64748b" } as React.CSSProperties} data-logo={id}>
      {"mark" in l ? <Logo name={l.mark} className="size-5" /> : <img src={l.src} alt="" className="size-6 rounded-[5px]" />}
    </span>
  );
}

export function containerColor(p: { kind: string; template: AgentTemplate | null }) {
  return p.template ? CONTAINER_COLOR[p.template] : CONTAINER_COLOR.compose;
}

/** Icon tile of a container project (Compose: boxes; agents: bot). */
export function ContainerIcon({ kind, template, name, className }: { kind: string; template: AgentTemplate | null; name?: string; className?: string }) {
  if (template && TEMPLATE_LOGO[template]) return <TemplateLogo id={template} className={className} />;
  // a compose app made from a catalog template keeps no template id; its usual name is the id
  if (kind === "compose" && name && TEMPLATE_LOGO[name]) return <TemplateLogo id={name} className={className} />;
  const Icon = kind === "agent" ? Bot : Boxes;
  return (
    <span className={cn("np-tint relative flex size-10 shrink-0 items-center justify-center rounded-[var(--r-card)]", className)} style={{ "--c": containerColor({ kind, template }) } as React.CSSProperties} data-kind={kind} data-template={template ?? undefined}>
      <Icon className="size-5" style={{ color: containerColor({ kind, template }) }} />
    </span>
  );
}

const IDENT = /^[a-z][a-z0-9]{2,19}$/;
const SAMPLE = `services:
  web:
    image: docker.io/library/nginx:1.27
    ports:
      - "127.0.0.1:18080:80"
    volumes:
      - ./html:/usr/share/nginx/html:ro
`;

/** Install Podman, or show what is still missing. */
export function RuntimeCard() {
  const qc = useQueryClient();
  const rt = useQuery({ queryKey: ["container-runtime"], queryFn: () => api.get<RuntimeStatus>("/containers/runtime") });
  const install = useMutation({
    mutationFn: () => api.post<{ message: string }>("/containers/runtime/install"),
    onSettled: () => qc.invalidateQueries({ queryKey: ["container-runtime"] }),
  });
  if (rt.isLoading) return <Skeleton className="h-24" />;
  if (rt.error) return <ErrorBox error={rt.error} onRetry={() => rt.refetch()} />;
  const s = rt.data!;
  if (s.installed && s.problems.length === 0) {
    return (
      <p className="flex items-center gap-2 text-sm text-[var(--muted)]" data-testid="runtime-ready">
        <ShieldCheck className="size-4 text-ok" /> Podman{/^\d/.test(s.version) ? ` ${s.version.match(/^[\d.]+/)![0]}` : ""} is ready. Containers run rootless, each project as its own Linux user.
      </p>
    );
  }
  return (
    <Card data-testid="runtime-card">
      <CardTitle icon={<Boxes className="size-4" />}>Container runtime</CardTitle>
      <p className="mb-3 text-sm text-[var(--muted)]">
        Compose apps and AI agents run in rootless Podman. It is installed once, only when you need it.
      </p>
      {s.problems.length > 0 && (
        <ul className="mb-3 list-inside list-disc text-sm" data-testid="runtime-problems">
          {s.problems.map((p) => <li key={p}>{p}</li>)}
        </ul>
      )}
      {install.error ? <ErrorBox error={install.error} /> : null}
      {install.data && <p className="mb-2 text-sm text-ok">{install.data.message}</p>}
      <Button onClick={() => install.mutate()} loading={install.isPending} data-testid="install-podman">
        <Download className="size-4" /> {s.installed ? "Repair Podman setup" : "Install Podman"}
      </Button>
      {install.isPending && <p className="mt-2 text-sm text-[var(--muted)]">Installing packages, this can take a few minutes.</p>}
    </Card>
  );
}

function readFile(f: File | undefined, set: (s: string) => void) {
  if (!f) return;
  if (f.size > 64 * 1024) return set("# file is larger than 64 KB");
  f.text().then(set);
}

/** The Containers page (sidebar): runtime status and every container project. */
export function ContainersPage() {
  const q = useQuery({ queryKey: ["containers"], queryFn: () => api.get<ContainerProject[]>("/containers") });
  return (
    <>
      <PageHeader title="Containers" subtitle="Compose apps and AI agents in rootless Podman."
        action={<Link to="/containers/new" className="inline-flex h-9 items-center gap-1.5 rounded-[var(--r-ctl)] bg-accent px-3.5 text-sm font-medium text-white" data-testid="new-container"><Plus className="size-4" /> New container project</Link>} />
      <div className="mb-6"><RuntimeCard /></div>
      {q.isLoading ? <Skeleton className="h-32" /> : q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : q.data!.length === 0 ? (
        <EmptyState icon={<Boxes className="size-5" />} title="No container projects yet" text="Start from a template (Uptime Kuma, WordPress, Gitea, Rakazo, n8n, Hermes, OpenClaw) or your own compose file." />
      ) : <ContainerList items={q.data!} />}
    </>
  );
}

/** What the project starts from: a blank compose file, a ready-made
 * compose app, or an AI agent template (hardened form, or its compose). */
type Pick = { kind: "blank" } | { kind: "compose"; id: string; label: string } | { kind: "agent"; id: AgentTemplate; label: string };

function samePick(a: Pick, b: Pick) {
  return a.kind === b.kind && (a.kind === "blank" || (a as { id: string }).id === (b as { id: string }).id);
}

export function NewContainerPage() {
  const nav = useNavigate();
  const qc = useQueryClient();
  const tpl = useQuery({ queryKey: ["container-templates"], queryFn: () => api.get<TemplateView[]>("/containers/templates") });
  const catalog = useQuery({ queryKey: ["container-catalog"], queryFn: () => api.get<CatalogEntry[]>("/containers/catalog") });
  const existing = useQuery({ queryKey: ["containers"], queryFn: () => api.get<ContainerProject[]>("/containers") });
  const sites = useQuery({ queryKey: ["sites"], queryFn: () => api.get<{ name: string }[]>("/sites") });
  const taken = useMemo(() => new Set([...(existing.data ?? []), ...(sites.data ?? [])].map((x) => x.name)), [existing.data, sites.data]);
  const [pick, setPick] = useState<Pick>({ kind: "blank" });
  // agents: false = hardened form (no YAML), true = edit its compose
  const [asCompose, setAsCompose] = useState(false);
  const [showCompose, setShowCompose] = useState(false);
  const [domain, setDomain] = useState("");
  const [tempDomain, setTempDomain] = useState(false);
  const ws = useQuery({ queryKey: ["webstack"], queryFn: () => api.get<{ server_ips: string[] }>("/server/webstack") });
  const serverV4 = (ws.data?.server_ips ?? []).find((ip) => /^\d+\.\d+\.\d+\.\d+$/.test(ip));
  const [title, setTitle] = useState("");
  const [compose, setCompose] = useState(SAMPLE);
  const [env, setEnv] = useState("");
  const [port, setPort] = useState("");
  const [password, setPassword] = useState(genPassword());
  const [secrets, setSecrets] = useState<Record<string, string>>({});
  const [tz, setTz] = useState(Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC");
  const [preset, setPreset] = useState("medium");
  const [start, setStart] = useState(true);
  const agent = pick.kind === "agent" ? pick.id : null;
  const t = tpl.data?.find((x) => x.id === agent);
  const composeMode = pick.kind !== "agent" || asCompose;
  const fallback = pick.kind === "blank" ? "" : pick.label.replace(/\(.*\)/, "");
  const effTitle = title || (tempDomain ? "" : domain.split(".")[0]) || fallback;
  const ident = slugify(effTitle.replace(/[^a-zA-Z0-9]/g, "").toLowerCase(), taken);
  const tempName = `${ident || "name"}.${serverV4 ? serverV4.replaceAll(".", "-") : "<server-ip>"}.sslip.io`;
  const identProblem = !effTitle ? "" : !IDENT.test(ident) ? "Use 3-20 lowercase letters or digits." : "";
  // the compose of a template, with a free port and generated secrets filled in
  const load = useMutation({
    mutationFn: (id: string) => api.get<CatalogCompose>(`/containers/catalog/${id}${domain.trim() ? `?domain=${encodeURIComponent(domain.trim().toLowerCase())}` : ""}`),
    onSuccess: (c) => { setCompose(c.compose); setEnv(c.env); setPort(String(c.port)); },
  });
  const preview = useQuery({
    queryKey: ["container-catalog", agent, "preview"],
    queryFn: () => api.get<CatalogCompose>(`/containers/catalog/${agent}`),
    enabled: !!agent && showCompose && !asCompose,
  });
  const choose = (p: Pick) => {
    setPick(p);
    setAsCompose(false);
    setShowCompose(false);
    setPreset(p.kind === "agent" ? "large" : "medium");
    if (p.kind === "blank") { setCompose(SAMPLE); setEnv(""); setPort(""); }
    if (p.kind === "compose") load.mutate(p.id);
  };
  const editAgentCompose = () => { if (agent) { setAsCompose(true); load.mutate(agent); } };
  const create = useMutation({
    mutationFn: () => {
      const body: Record<string, unknown> = { name: ident, display_name: effTitle, domain: tempDomain ? "" : domain.trim(), temp_domain: tempDomain, preset, start };
      if (composeMode) Object.assign(body, { mode: "compose", compose, env, port: port ? Number(port) : null });
      else Object.assign(body, {
        mode: "agent", template: agent, dashboard_password: password,
        settings: [["timezone", tz]],
        secrets: Object.entries(secrets).filter(([, v]) => v.trim()).map(([k, v]) => [k, v.trim()]),
      });
      return api.post<ContainerProject>("/containers", body);
    },
    onSuccess: (p) => {
      qc.invalidateQueries({ queryKey: ["containers"] });
      nav({ to: "/containers/$name", params: { name: p.name } });
    },
  });
  const choices: { pick: Pick; title: string; text: string; icon: React.ReactNode }[] = [
    { pick: { kind: "blank" }, title: "Your own compose", text: "Write or upload a compose.yml. Checked before it runs: no root access to the server.", icon: <ContainerIcon kind="compose" template={null} /> },
    ...(catalog.data ?? []).map((c) => ({ pick: { kind: "compose", id: c.id, label: c.label } as Pick, title: c.label, text: `${c.description} Compose you can edit.`, icon: <TemplateLogo id={c.id} /> })),
    ...(tpl.data ?? []).map((x) => ({ pick: { kind: "agent", id: x.id, label: x.label } as Pick, title: x.label, text: "AI agent, newest release. Hardened template; its compose can be viewed or edited.", icon: <TemplateLogo id={x.id} /> })),
  ];
  const testId = (p: Pick) => (p.kind === "blank" ? "pick-compose" : p.kind === "compose" ? `pick-tpl-${p.id}` : `pick-${p.id}`);
  return (
    <>
      <PageHeader title="New container project" subtitle="Rootless Podman. Each project gets its own Linux user, network and data folder." action={<Link to="/projects/new" className="text-sm text-accent">Other project types</Link>} />
      <div className="mb-6"><RuntimeCard /></div>
      <form className="grid gap-6 lg:grid-cols-3" onSubmit={(e) => { e.preventDefault(); create.mutate(); }}>
        <div className="space-y-6 lg:col-span-2">
          <Card>
            <CardTitle>Start from</CardTitle>
            <div className="grid gap-3 sm:grid-cols-2" role="radiogroup" aria-label="Container type">
              {choices.map((c) => {
                const on = samePick(pick, c.pick);
                return (
                  <button key={testId(c.pick)} type="button" role="radio" aria-checked={on} onClick={() => choose(c.pick)} data-testid={testId(c.pick)}
                    className={cn("flex items-start gap-3 rounded-[var(--r-card)] border p-3.5 text-left transition-[border-color,box-shadow]",
                      on ? "border-accent bg-accent/[0.04] ring-[3px] ring-accent/15" : "border-[var(--border)] hover:border-[color-mix(in_srgb,var(--fg)_20%,var(--border))]")}>
                    {c.icon}
                    <div className="flex-1"><p className="font-medium">{c.title}</p><p className="text-sm text-[var(--muted)]">{c.text}</p></div>
                    {on && <Check className="size-4.5 text-accent" />}
                  </button>
                );
              })}
            </div>
            {catalog.error ? <div className="mt-3"><ErrorBox error={catalog.error} onRetry={() => catalog.refetch()} /></div> : null}
          </Card>
          <Card>
            <CardTitle>Name and domain</CardTitle>
            <div className="space-y-4">
              <Field label="Title" htmlFor="c-title" help={identProblem || `Path name: ${ident || "-"} (Linux user np_${ident || "..."})`}>
                <Input id="c-title" value={title} onChange={(e) => setTitle(e.target.value)} placeholder={effTitle || "My app"} autoComplete="off" />
              </Field>
              <Toggle id="c-temp" checked={tempDomain} onChange={setTempDomain} label="Use a free temporary domain (works at once, HTTPS by itself)" />
              {tempDomain ? (
                <div className="rounded-[var(--r-ctl)] bg-[var(--hover)] p-3 text-sm" data-testid="c-temp-domain">
                  <p className="font-mono break-all">{tempName}</p>
                  <p className="mt-1 text-xs text-[var(--muted)]">Made from the path name. Add your own domain later in the Domain tab.</p>
                </div>
              ) : (
                <Field label="Domain (optional)" htmlFor="c-domain" help="Can be added later in the project's Domain tab. Nginx sends it to the container; HTTPS is turned on after creating.">
                  <Input id="c-domain" value={domain} onChange={(e) => setDomain(e.target.value)} placeholder="app.example.com" autoComplete="off" />
                </Field>
              )}
            </div>
          </Card>
          {composeMode ? (
            <Card>
              <CardTitle action={
                <label className="inline-flex cursor-pointer items-center gap-1 text-sm text-accent">
                  <Upload className="size-4" /> Upload
                  <input type="file" accept=".yml,.yaml" className="hidden" onChange={(e) => readFile(e.target.files?.[0], setCompose)} data-testid="upload-compose" />
                </label>}>compose.yml</CardTitle>
              {agent && (
                <div className="mb-3 rounded-[var(--r-ctl)] border border-amber-500/30 bg-amber-500/[0.06] p-3 text-sm" data-testid="agent-as-compose">
                  This {pick.kind === "agent" ? pick.label : ""} compose keeps the hardening (read-only, no capabilities, its own user) as lines you can see.
                  It runs as a normal compose app: the panel still blocks root access, but removing those lines is up to you, and the dashboard has no extra panel password.
                  <button type="button" className="ml-1 text-accent" onClick={() => setAsCompose(false)}>Back to the hardened template</button>
                </div>
              )}
              {load.error ? <div className="mb-3"><ErrorBox error={load.error} /></div> : null}
              <textarea aria-label="compose.yml" value={compose} onChange={(e) => setCompose(e.target.value)} spellCheck={false} disabled={load.isPending}
                className="h-80 w-full rounded-[var(--r-ctl)] border border-[var(--border)] bg-[var(--bg)] p-3 font-mono text-[13px]" />
              <p className="mt-2 text-sm text-[var(--muted)]">
                Publish ports as <code className="font-mono">127.0.0.1:PORT:CONTAINER_PORT</code>. Folders are relative to the project's data folder.
                A service with <code className="font-mono">user: "1000:1000"</code> gets its folders handed to that user.
                <code className="font-mono">${"{NP_DOMAIN}"}</code> and <code className="font-mono">${"{NP_URL}"}</code> are filled in by the panel and follow the domain and HTTPS.
                Not allowed: privileged, host network/pid/ipc, added capabilities, devices, Docker/Podman sockets, server folders.
              </p>
              <div className="mt-4 grid gap-4 sm:grid-cols-2">
                <Field label="Port the domain goes to" htmlFor="c-port" help="Leave empty when only one port is published.">
                  <Input id="c-port" inputMode="numeric" value={port} onChange={(e) => setPort(e.target.value.replace(/\D/g, ""))} placeholder="18080" />
                </Field>
              </div>
              <div className="mt-4">
                <CardTitle action={
                  <label className="inline-flex cursor-pointer items-center gap-1 text-sm text-accent">
                    <Upload className="size-4" /> Upload
                    <input type="file" className="hidden" onChange={(e) => readFile(e.target.files?.[0], setEnv)} />
                  </label>}>.env (stored encrypted)</CardTitle>
                <textarea aria-label=".env" value={env} onChange={(e) => setEnv(e.target.value)} spellCheck={false} placeholder="KEY=value"
                  className="h-28 w-full rounded-[var(--r-ctl)] border border-[var(--border)] bg-[var(--bg)] p-3 font-mono text-[13px]" />
              </div>
            </Card>
          ) : (
            <>
              <Card>
                <CardTitle icon={<Lock className="size-4" />}>{t?.label} settings</CardTitle>
                <div className="space-y-4">
                  <Field label="Dashboard password (user: admin)" htmlFor="c-pass" help="The dashboard is only reachable through the panel's Nginx with this login.">
                    <Input id="c-pass" value={password} onChange={(e) => setPassword(e.target.value)} className="font-mono" autoComplete="new-password" />
                  </Field>
                  {t?.secrets.filter((s) => !s.generated).map((s) => (
                    <Field key={s.name} label={s.label} htmlFor={`sec-${s.name}`} help={`${s.name}. Stored encrypted, never shown again.`}>
                      <Input id={`sec-${s.name}`} type="password" autoComplete="off" value={secrets[s.name] ?? ""} onChange={(e) => setSecrets({ ...secrets, [s.name]: e.target.value })} />
                    </Field>
                  ))}
                  {t?.secrets.some((s) => s.generated) && (
                    <p className="text-sm text-[var(--muted)]">{t.secrets.filter((s) => s.generated).map((s) => s.label).join(", ")}: made by the panel automatically.</p>
                  )}
                  <Field label="Timezone" htmlFor="c-tz"><Input id="c-tz" value={tz} onChange={(e) => setTz(e.target.value)} /></Field>
                </div>
              </Card>
              <Card>
                <CardTitle icon={<FileCode2 className="size-4" />} action={
                  <button type="button" className="text-sm text-accent" onClick={() => setShowCompose(!showCompose)} data-testid="show-agent-compose">{showCompose ? "Hide" : "Show compose"}</button>}>Compose</CardTitle>
                <p className="text-sm text-[var(--muted)]">The template runs with this compose (secrets stay in the encrypted .env). Edit it to change images, folders or settings the form does not have.</p>
                {showCompose && (preview.isLoading ? <Skeleton className="mt-3 h-40" /> : preview.error ? <div className="mt-3"><ErrorBox error={preview.error} /></div> : (
                  <textarea aria-label="Template compose" readOnly value={preview.data?.compose ?? ""} spellCheck={false}
                    className="mt-3 h-72 w-full rounded-[var(--r-ctl)] border border-[var(--border)] bg-[var(--bg)] p-3 font-mono text-[13px] text-[var(--muted)]" />
                ))}
                <Button type="button" variant="secondary" className="mt-3" onClick={editAgentCompose} data-testid="edit-agent-compose"><Code2 className="size-4" /> Edit compose and deploy</Button>
              </Card>
            </>
          )}
        </div>
        <div className="space-y-6">
          <Card>
            <CardTitle>Resources</CardTitle>
            <Field label="Limit for the whole project" htmlFor="c-preset">
              <Select id="c-preset" value={preset} onChange={(e) => setPreset(e.target.value)}>
                <option value="tiny">Tiny: 256 MB RAM, 25% CPU</option>
                <option value="small">Small: 512 MB RAM, 50% CPU</option>
                <option value="medium">Medium: 1 GB RAM, 1 CPU</option>
                <option value="large">Large: 2 GB RAM, 2 CPUs</option>
              </Select>
            </Field>
            <div className="mt-3"><Toggle id="c-start" checked={start} onChange={setStart} label="Start right after creating" /></div>
          </Card>
          {create.error ? <ErrorBox error={create.error} /> : null}
          <Button type="submit" className="w-full" loading={create.isPending} disabled={!ident || !!identProblem || load.isPending} data-testid="create-container">{composeMode ? "Deploy" : "Create project"}</Button>
        </div>
      </form>
    </>
  );
}

// ---------------------------------------------------------------- project page

const ACTIONS: { id: ContainerAction; label: string; icon: React.ReactNode; tone?: "danger" }[] = [
  { id: "up", label: "Up", icon: <Play className="size-4" /> },
  { id: "down", label: "Down", icon: <Square className="size-4" /> },
  { id: "restart", label: "Restart", icon: <RotateCw className="size-4" /> },
  { id: "pull", label: "Pull", icon: <Download className="size-4" /> },
  { id: "rebuild", label: "Rebuild", icon: <Hammer className="size-4" /> },
  { id: "update", label: "Update", icon: <ArrowUpCircle className="size-4" /> },
];

const TAB_NAMES = ["Overview", "Logs", "Files", "Settings", "Domain", "Resources", "Backups", "Danger zone"] as const;
type TabName = (typeof TAB_NAMES)[number];

function stateTone(s: string): "green" | "red" | "amber" | "neutral" {
  return s === "active" ? "green" : s === "failed" ? "red" : s === "activating" || s === "deactivating" ? "amber" : "neutral";
}

export function ContainerProjectPage() {
  const { name } = useParams({ strict: false }) as { name: string };
  const q = useQuery({ queryKey: ["container", name], queryFn: () => api.get<ContainerProject>(`/containers/${name}`) });
  const [tab, setTab] = useState<TabName>("Overview");
  if (q.isLoading) return <Skeleton className="h-40" />;
  if (q.error) return <ErrorBox error={q.error} onRetry={() => q.refetch()} />;
  const p = q.data!;
  return (
    <>
      <PageHeader title={p.display_name} subtitle={`${p.template_label ?? p.kind_label}${p.version ? ` ${p.version}` : ""} · ${p.primary_domain || "no domain yet"}`}
        action={p.primary_domain
          ? <a href={`${p.ssl ? "https" : "http"}://${p.primary_domain}`} target="_blank" rel="noreferrer" className="inline-flex items-center gap-1 text-sm text-accent">Open <ExternalLink className="size-3.5" /></a>
          : <button type="button" className="text-sm text-accent" onClick={() => setTab("Domain")} data-testid="add-domain">Add a domain</button>} />
      <Tabs items={TAB_NAMES} value={tab} onChange={setTab} className="mb-6" />
      {tab === "Overview" && <Overview p={p} />}
      {tab === "Logs" && <Logs p={p} />}
      {tab === "Files" && (
        <div className="space-y-3">
          <p className="text-sm text-[var(--muted)]">The project's own folder on the server: its compose file, <code>.env</code> and the data folders it mounts. Files inside a container's image are not here. Some files a container wrote as another user cannot be changed from here.</p>
          <FilesTab site={{ name: p.name, linux_user: p.linux_user }} />
        </div>
      )}
      {tab === "Settings" && (p.kind === "compose" ? <ComposeEditor p={p} /> : <AgentSettings p={p} />)}
      {tab === "Domain" && <DomainTab p={p} />}
      {tab === "Resources" && <ResourcesTab p={p} />}
      {tab === "Backups" && (
        <div className="grid gap-6 lg:grid-cols-2">
          <p className="text-sm text-[var(--muted)] lg:col-span-2">A running project is stopped for a moment while its data folder is copied, so databases inside it are saved in a consistent state. Downloaded images are not part of a backup.</p>
          <div className="lg:col-span-2"><SiteBackupSchedule site={{ name: p.name, kind: p.kind }} /></div>
          <LocalBackups site={{ name: p.name, kind: p.kind }} />
          <SiteRemoteBackups site={{ name: p.name, kind: p.kind }} />
        </div>
      )}
      {tab === "Danger zone" && <DeleteTab p={p} />}
    </>
  );
}

function Overview({ p }: { p: ContainerProject }) {
  const toast = useToast();
  const qc = useQueryClient();
  const st = useQuery({ queryKey: ["container-status", p.name], queryFn: () => api.get<ProjectStatus>(`/containers/${p.name}/status`), refetchInterval: 5000 });
  const act = useMutation({
    mutationFn: (a: ContainerAction) => api.post<{ message: string; background: boolean }>(`/containers/${p.name}/action/${a}`),
    onSuccess: (r) => { toast("ok", r.message); qc.invalidateQueries({ queryKey: ["container-status", p.name] }); },
  });
  return (
    <div className="space-y-6">
      <Card>
        <CardTitle>Controls</CardTitle>
        <div className="flex flex-wrap gap-2">
          {ACTIONS.filter((a) => a.id !== "rebuild" || p.kind === "compose").map((a) => (
            <Button key={a.id} variant={a.id === "up" ? "primary" : "secondary"} onClick={() => act.mutate(a.id)} loading={act.isPending && act.variables === a.id} data-testid={`action-${a.id}`}>
              {a.icon} {a.label}
            </Button>
          ))}
        </div>
        {act.error ? <div className="mt-3"><ErrorBox error={act.error} /></div> : null}
        <p className="mt-3 text-sm text-[var(--muted)]">Up starts every container and keeps it running after reboots. Pull downloads the images again; Rebuild builds services with a build folder. Update makes a backup, downloads new images and checks that the project comes back healthy; if not, the previous version and its data are put back. The result is in the audit log on the Security page (and on Telegram when it fails).</p>
      </Card>
      <Card>
        <CardTitle action={st.data && <Badge tone={st.data.running ? "green" : "neutral"}>{st.data.running ? "Up" : "Down"}</Badge>}>Containers</CardTitle>
        {st.isLoading && <Skeleton className="h-20" />}
        {st.error ? <ErrorBox error={st.error} /> : null}
        <div className="space-y-4" data-testid="container-services">
          {st.data?.services.map((s) => {
            const memPct = s.memory_limit_bytes ? (s.memory_bytes / s.memory_limit_bytes) * 100 : 0;
            const cpuPct = s.cpu_limit_percent ? (s.cpu_percent / s.cpu_limit_percent) * 100 : 0;
            return (
              <div key={s.name} className="rounded-[var(--r-ctl)] border border-[var(--border)] p-3">
                <div className="mb-2 flex flex-wrap items-center gap-2">
                  <span className="font-mono font-medium">{s.name}</span>
                  <Badge tone={stateTone(s.state)}>{s.state}{s.sub && s.sub !== s.state ? ` (${s.sub})` : ""}</Badge>
                  {s.health && <Badge tone={s.health === "healthy" ? "green" : s.health === "unhealthy" ? "red" : "amber"}>{s.health}</Badge>}
                  {s.restarts > 0 && <Badge tone="amber">{s.restarts} restarts</Badge>}
                  {s.oom_kills > 0 && <Badge tone="red">out of memory {s.oom_kills}x</Badge>}
                </div>
                <div className="grid gap-3 text-sm sm:grid-cols-3">
                  <div><p className="mb-1 text-[var(--muted)]">CPU {s.cpu_percent}%{s.cpu_limit_percent ? ` of ${s.cpu_limit_percent}%` : ""}</p><Meter value={cpuPct} label={`CPU of ${s.name}`} color={METRIC.cpu} /></div>
                  <div><p className="mb-1 text-[var(--muted)]">RAM {formatBytes(s.memory_bytes)}{s.memory_limit_bytes ? ` of ${formatBytes(s.memory_limit_bytes)}` : ""}</p><Meter value={memPct} label={`RAM of ${s.name}`} color={METRIC.memory} /></div>
                  <div><p className="mb-1 text-[var(--muted)]">Processes {s.pids}{s.pids_limit ? ` of ${s.pids_limit}` : ""}</p><Meter value={s.pids_limit ? (s.pids / s.pids_limit) * 100 : 0} label={`Processes of ${s.name}`} /></div>
                </div>
              </div>
            );
          })}
        </div>
        {st.data && <p className="mt-3 text-sm text-[var(--muted)]">Data folder: {formatBytes(st.data.disk_bytes)} in <span className="font-mono">{p.home}/data</span></p>}
      </Card>
    </div>
  );
}

function Logs({ p }: { p: ContainerProject }) {
  const st = useQuery({ queryKey: ["container-status", p.name], queryFn: () => api.get<ProjectStatus>(`/containers/${p.name}/status`) });
  const services = st.data?.services.map((s) => s.name) ?? [];
  const [svc, setSvc] = useState("");
  const [live, setLive] = useState(true);
  const chosen = svc || services[0] || "";
  const logs = useQuery({
    queryKey: ["container-logs", p.name, chosen],
    queryFn: () => api.get<{ text: string }>(`/containers/${p.name}/logs?service=${encodeURIComponent(chosen)}&lines=300`),
    enabled: !!chosen, refetchInterval: live ? 3000 : false,
  });
  return (
    <Card>
      <CardTitle action={<Toggle id="logs-live" checked={live} onChange={setLive} label="Live" />}>Logs</CardTitle>
      <div className="mb-3 max-w-xs">
        <Select aria-label="Service" value={chosen} onChange={(e) => setSvc(e.target.value)}>
          {services.map((s) => <option key={s} value={s}>{s}</option>)}
        </Select>
      </div>
      {logs.error ? <ErrorBox error={logs.error} /> : null}
      <pre className="max-h-[60vh] overflow-auto whitespace-pre-wrap rounded-[var(--r-ctl)] bg-[var(--bg)] p-3 font-mono text-xs" data-testid="container-logs">{logs.data?.text ?? "Loading..."}</pre>
    </Card>
  );
}

function ComposeEditor({ p }: { p: ContainerProject }) {
  const toast = useToast();
  const qc = useQueryClient();
  const [open, setOpen] = useState(false);
  const src = useQuery({ queryKey: ["container-source", p.name], queryFn: () => api.get<{ compose: string; env: string }>(`/containers/${p.name}/source`), enabled: open });
  const [compose, setCompose] = useState<string | null>(null);
  const [env, setEnv] = useState<string | null>(null);
  const [port, setPort] = useState(String(p.port));
  const save = useMutation({
    mutationFn: () => api.put<ContainerProject>(`/containers/${p.name}/source`, { compose: compose ?? src.data!.compose, env: env ?? src.data!.env, port: Number(port) }),
    onSuccess: () => { toast("ok", "Saved. Press Restart (or Up) to apply."); qc.invalidateQueries({ queryKey: ["container", p.name] }); },
  });
  if (!open) {
    return (
      <Card>
        <CardTitle>compose.yml and .env</CardTitle>
        <p className="mb-3 text-sm text-[var(--muted)]">The .env may hold passwords; opening it is written to the audit log.</p>
        <Button onClick={() => setOpen(true)} data-testid="open-compose">Open editor</Button>
      </Card>
    );
  }
  if (src.isLoading) return <Skeleton className="h-60" />;
  if (src.error) return <ErrorBox error={src.error} />;
  return (
    <Card>
      <CardTitle>compose.yml</CardTitle>
      <textarea aria-label="compose.yml" value={compose ?? src.data!.compose} onChange={(e) => setCompose(e.target.value)} spellCheck={false}
        className="h-80 w-full rounded-[var(--r-ctl)] border border-[var(--border)] bg-[var(--bg)] p-3 font-mono text-[13px]" />
      <div className="mt-4"><CardTitle>.env</CardTitle></div>
      <textarea aria-label=".env" value={env ?? src.data!.env} onChange={(e) => setEnv(e.target.value)} spellCheck={false}
        className="h-32 w-full rounded-[var(--r-ctl)] border border-[var(--border)] bg-[var(--bg)] p-3 font-mono text-[13px]" />
      <div className="mt-4 max-w-xs"><Field label="Port the domain goes to" htmlFor="e-port"><Input id="e-port" value={port} onChange={(e) => setPort(e.target.value.replace(/\D/g, ""))} /></Field></div>
      {save.error ? <div className="mt-3"><ErrorBox error={save.error} /></div> : null}
      <Button className="mt-4" onClick={() => save.mutate()} loading={save.isPending} data-testid="save-compose">Check and save</Button>
    </Card>
  );
}

function AgentSettings({ p }: { p: ContainerProject }) {
  const toast = useToast();
  const qc = useQueryClient();
  const [secrets, setSecrets] = useState<Record<string, string>>({});
  const [password, setPassword] = useState("");
  const [tz, setTz] = useState(p.settings.find(([k]) => k === "timezone")?.[1] ?? "UTC");
  const save = useMutation({
    mutationFn: () => api.put<ContainerProject>(`/containers/${p.name}/agent`, {
      settings: [["timezone", tz]],
      secrets: Object.entries(secrets).filter(([, v]) => v !== "").map(([k, v]) => [k, v.trim()]),
      dashboard_password: password || null,
    }),
    onSuccess: () => { setSecrets({}); setPassword(""); toast("ok", "Saved. Press Restart to apply."); qc.invalidateQueries({ queryKey: ["container", p.name] }); },
  });
  const clear = useMutation({
    mutationFn: (k: string) => api.put<ContainerProject>(`/containers/${p.name}/agent`, { secrets: [[k, ""]] }),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["container", p.name] }),
  });
  return (
    <Card>
      <CardTitle icon={<Lock className="size-4" />}>Secrets and settings</CardTitle>
      <div className="space-y-4">
        {p.secrets.map((s) => (
          <Field key={s.name} label={`${s.label}${s.set ? " (saved)" : ""}`} htmlFor={`as-${s.name}`} help={s.generated ? "Made by the panel. Enter a value only to replace it." : s.name}>
            <div className="flex gap-2">
              <Input id={`as-${s.name}`} type="password" autoComplete="off" placeholder={s.set ? "••••••••  (hidden)" : "not set"} value={secrets[s.name] ?? ""} onChange={(e) => setSecrets({ ...secrets, [s.name]: e.target.value })} />
              {s.set && !s.required && <Button type="button" variant="ghost" onClick={() => clear.mutate(s.name)}>Clear</Button>}
            </div>
          </Field>
        ))}
        <Field label="New dashboard password (user: admin)" htmlFor="as-pass" help="Leave empty to keep the current one.">
          <Input id="as-pass" value={password} onChange={(e) => setPassword(e.target.value)} autoComplete="new-password" />
        </Field>
        <Field label="Timezone" htmlFor="as-tz"><Input id="as-tz" value={tz} onChange={(e) => setTz(e.target.value)} /></Field>
        {p.public_paths.length > 0 && <p className="text-sm text-[var(--muted)]">Open without the dashboard password: <span className="font-mono">{p.public_paths.join(" ")}</span> (webhooks and forms).</p>}
      </div>
      {save.error ? <div className="mt-3"><ErrorBox error={save.error} /></div> : null}
      <Button className="mt-4" onClick={() => save.mutate()} loading={save.isPending} data-testid="save-agent">Save</Button>
    </Card>
  );
}

function DomainTab({ p }: { p: ContainerProject }) {
  const toast = useToast();
  const qc = useQueryClient();
  const [text, setText] = useState(p.domains.join("\n"));
  const save = useMutation({
    mutationFn: () => api.put<ContainerProject>(`/containers/${p.name}/domains`, { domains: text.split(/\s+/).filter(Boolean), www_redirect: false }),
    onSuccess: () => { toast("ok", "Domains saved."); qc.invalidateQueries({ queryKey: ["container", p.name] }); },
  });
  const temp = useMutation({
    mutationFn: () => api.post<ContainerProject>(`/containers/${p.name}/domains/temp`),
    onSuccess: (np) => { setText(np.domains.join("\n")); toast("ok", "Temporary domain added. HTTPS is being set up."); qc.invalidateQueries({ queryKey: ["container", p.name] }); },
    onError: (e: Error) => toast("error", e.message),
  });
  const hasTemp = p.domains.some((d) => d.endsWith(".sslip.io"));
  const ssl = useMutation({
    mutationFn: () => api.post<ContainerProject>(`/containers/${p.name}/ssl`, {}),
    onSuccess: () => { toast("ok", "HTTPS is on."); qc.invalidateQueries({ queryKey: ["container", p.name] }); },
  });
  return (
    <div className="space-y-6">
      <Card>
        <CardTitle>Domains</CardTitle>
        <textarea aria-label="Domains" value={text} onChange={(e) => setText(e.target.value)} className="h-24 w-full rounded-[var(--r-ctl)] border border-[var(--border)] bg-[var(--bg)] p-3 font-mono text-sm" />
        <p className="mt-1 text-sm text-[var(--muted)]">One per line; the first is the main domain. Proxied to 127.0.0.1:{p.port}. Leave empty for no domain (only while HTTPS is off).</p>
        {save.error ? <div className="mt-3"><ErrorBox error={save.error} /></div> : null}
        <div className="mt-3 flex flex-wrap gap-2">
          <Button onClick={() => save.mutate()} loading={save.isPending}>Save domains</Button>
          {!hasTemp && <Button variant="secondary" onClick={() => temp.mutate()} loading={temp.isPending}>Get temporary domain</Button>}
        </div>
        <p className="mt-2 text-xs text-[var(--muted)]">A temporary domain is name.server-ip.sslip.io: free, works without DNS. To remove one, delete its line and save.</p>
      </Card>
      <Card>
        <CardTitle action={<Badge tone={p.ssl ? "green" : "amber"}>{p.ssl ? "HTTPS" : "HTTP"}</Badge>}>HTTPS</CardTitle>
        <p className="mb-3 text-sm text-[var(--muted)]">Let's Encrypt, the same as for other projects. The domain's DNS must point to this server.</p>
        {ssl.error ? <div className="mb-3"><ErrorBox error={ssl.error} /></div> : null}
        {p.domains.length === 0 && <p className="mb-3 text-sm text-[var(--muted)]">Add a domain above first.</p>}
        <Button onClick={() => ssl.mutate()} loading={ssl.isPending} disabled={p.domains.length === 0} data-testid="container-ssl">{p.ssl ? "Renew certificate" : "Turn on HTTPS"}</Button>
      </Card>
    </div>
  );
}

function ResourcesTab({ p }: { p: ContainerProject }) {
  const toast = useToast();
  const qc = useQueryClient();
  const [l, setL] = useState<ResourceLimits>(p.limits);
  const num = (k: "memory_mb" | "cpu_percent" | "tasks") => (e: React.ChangeEvent<HTMLInputElement>) => setL({ ...l, preset: "custom", [k]: Number(e.target.value.replace(/\D/g, "")) || 0 });
  const save = useMutation({
    mutationFn: () => api.put<ContainerProject>(`/containers/${p.name}/limits`, l),
    onSuccess: () => { toast("ok", "Limits saved."); qc.invalidateQueries({ queryKey: ["container", p.name] }); },
  });
  return (
    <div className="grid gap-6 lg:grid-cols-2">
    <Card>
      <CardTitle>Limits (whole project)</CardTitle>
      <div className="grid gap-4 sm:grid-cols-3">
        <Field label="RAM (MB)" htmlFor="l-mem"><Input id="l-mem" value={l.memory_mb} onChange={num("memory_mb")} /></Field>
        <Field label="CPU (%; 100 = one core)" htmlFor="l-cpu"><Input id="l-cpu" value={l.cpu_percent} onChange={num("cpu_percent")} /></Field>
        <Field label="Processes" htmlFor="l-tasks"><Input id="l-tasks" value={l.tasks} onChange={num("tasks")} /></Field>
      </div>
      <p className="mt-2 text-sm text-[var(--muted)]">Every container gets these limits and no swap. They cannot be removed from the compose file.</p>
      {save.error ? <div className="mt-3"><ErrorBox error={save.error} /></div> : null}
      <Button className="mt-4" onClick={() => save.mutate()} loading={save.isPending} data-testid="save-limits">Save limits</Button>
    </Card>
    <ProjectBandwidthCard name={p.name} container />
    </div>
  );
}

function DeleteTab({ p }: { p: ContainerProject }) {
  const nav = useNavigate();
  const qc = useQueryClient();
  const [open, setOpen] = useState(false);
  const del = useMutation({
    mutationFn: () => api.del(`/containers/${p.name}`, { confirm: p.name }),
    onSuccess: () => { qc.invalidateQueries({ queryKey: ["containers"] }); nav({ to: "/containers" }); },
  });
  return (
    <Card>
      <CardTitle>Delete project</CardTitle>
      <p className="mb-3 text-sm text-[var(--muted)]">Deletes everything of this project from the server: containers, downloaded images, data folder, Linux user, Nginx config, certificate and its backups on this server. Copies in your off-server backup storage stay there.</p>
      <Button variant="danger" onClick={() => setOpen(true)} data-testid="delete-container"><Trash2 className="size-4" /> Delete</Button>
      <ConfirmDialog open={open} onClose={() => setOpen(false)} title={`Delete ${p.name}?`} text="Nothing of it is kept on the server. This cannot be undone." word={p.name} action="Delete" onConfirm={() => del.mutate()} loading={del.isPending} error={del.error} />
    </Card>
  );
}

/** Container projects on the Projects page. */
export function ContainerList({ items }: { items: ContainerProject[] }) {
  return (
    <section className="space-y-3" data-testid="container-projects">
      <h2 className="flex items-center gap-2 text-[15px] font-semibold tracking-[-0.01em]"><Boxes className="size-4 text-[var(--muted)]" /> Containers</h2>
      <ul className="grid gap-3 sm:grid-cols-2 xl:grid-cols-3">
        {items.map((p) => (
          <li key={p.name}>
            <Link to="/containers/$name" params={{ name: p.name }} className="block">
              <Card className="transition-[border-color,transform] duration-200 hover:-translate-y-0.5 hover:border-[color-mix(in_srgb,var(--fg)_18%,var(--border))]">
                <div className="flex items-start gap-3">
                  <ContainerIcon kind={p.kind} template={p.template} name={p.name} />
                  <div className="min-w-0 flex-1">
                    <p className="truncate font-semibold">{p.display_name}</p>
                    <p className="truncate font-mono text-xs text-[var(--muted)]">{p.primary_domain || "no domain yet"}</p>
                  </div>
                </div>
                <div className="mt-3 flex flex-wrap gap-2">
                  <Badge color={containerColor(p)}>{p.template_label ?? p.kind_label}</Badge>
                  {p.version && <Badge>{p.version}</Badge>}
                  {p.ssl ? <Badge tone="green">HTTPS</Badge> : <Badge tone="amber">HTTP</Badge>}
                </div>
              </Card>
            </Link>
          </li>
        ))}
      </ul>
    </section>
  );
}
