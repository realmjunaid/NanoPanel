import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { Bot, Download, Power, Square, Trash2 } from "lucide-react";
import { api, type ClamavStatus, type DbServer, type Fail2banStatus, type NodeVersion, type PhpVersion, type RedisStatus, type ServicesResp, type ServiceState, type WebStackResp } from "../lib/api";
import { Badge, Button, Card, ConfirmDialog, Dialog, ErrorBox, Skeleton, Toggle, useToast } from "../components/ui";
import { PageHeader } from "../components/Layout";
import { Logo, OlsLogo, ServiceImg } from "../components/KindIcon";
import { serviceColor } from "../lib/brand";
import type { LogoName } from "../components/logos";
import { ClamavScanPanel } from "../components/ClamavCards";
import { cn, formatBytes } from "../lib/utils";

const PHP: PhpVersion[] = ["7.4", "8.0", "8.1", "8.2", "8.3", "8.4"];
const NODE: NodeVersion[] = ["18", "20", "22", "24"];

type Status = "running" | "installed" | "stopped" | "missing" | "unknown";
const TONE: Record<Status, "green" | "neutral" | "red" | "amber"> = { running: "green", installed: "green", stopped: "red", missing: "neutral", unknown: "amber" };
const LABEL: Record<Status, string> = { running: "Running", installed: "Installed", stopped: "Not running", missing: "Not installed", unknown: "Unknown" };

function fromState(s: ServiceState | undefined): Status {
  if (!s) return "unknown";
  if (s === "active") return "running";
  if (s === "not_installed") return "missing";
  if (s === "inactive" || s === "failed") return "stopped";
  return "unknown";
}

interface Pending { title: string; text: string; action: string; danger?: boolean; run: () => Promise<{ message?: string } | unknown> }
/** An Uninstall waiting for the typed name. `body` is the component JSON. */
interface Removal { label: string; word: string; text: string; body: object }

function Row({ logo, icon, name, text, status, children, testid, to }: { to?: "/databases/mariadb" | "/databases/postgresql"; logo?: LogoName; icon?: React.ReactNode; name: string; text: string; status?: Status; children?: React.ReactNode; testid?: string }) {
  return (
    <Card className={cn("flex flex-col", to && "relative transition-colors hover:bg-[var(--hover)]")} data-testid={testid}>
      <div className="flex items-start gap-3">
        <span className="np-tint flex size-10 shrink-0 items-center justify-center rounded-[var(--r-card)] [&>svg]:size-5" style={{ "--c": serviceColor(name) } as React.CSSProperties}>{logo ? <Logo name={logo} className="size-5" /> : icon}</span>
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <p className="font-semibold tracking-[-0.01em]">{to ? <Link to={to} className="after:absolute after:inset-0">{name}</Link> : name}</p>
            {status && <Badge tone={TONE[status]}>{LABEL[status]}</Badge>}
          </div>
          <p className="mt-1 text-sm text-[var(--muted)]">{text}</p>
        </div>
      </div>
      {children && <div className={cn("mt-4 flex flex-wrap items-center gap-2", to && "pointer-events-none relative z-10 [&>*]:pointer-events-auto")}>{children}</div>}
    </Card>
  );
}

export function ServicesPage() {
  const qc = useQueryClient();
  const toast = useToast();
  const ws = useQuery({ queryKey: ["webstack"], queryFn: () => api.get<WebStackResp>("/server/webstack") });
  const svc = useQuery({ queryKey: ["services"], queryFn: () => api.get<ServicesResp>("/server/services"), refetchInterval: 15000 });
  const db = useQuery({ queryKey: ["db-server"], queryFn: () => api.get<DbServer>("/databases/server") });
  const pg = useQuery({ queryKey: ["pg-server"], queryFn: () => api.get<DbServer>("/databases/postgres") });
  const redis = useQuery({ queryKey: ["redis"], queryFn: () => api.get<RedisStatus>("/server/redis") });
  const f2b = useQuery({ queryKey: ["fail2ban"], queryFn: () => api.get<Fail2banStatus>("/server/fail2ban") });
  const clam = useQuery({ queryKey: ["clamav"], queryFn: () => api.get<ClamavStatus>("/server/clamav"), refetchInterval: (q) => (q.state.data?.scanning.length ? 4000 : 30000) });
  const [pending, setPending] = useState<Pending | null>(null);
  const run = useMutation({
    mutationFn: (p: Pending) => p.run(),
    onSuccess: (r) => {
      for (const k of ["webstack", "services", "db-server", "pg-server", "redis", "fail2ban", "clamav"]) qc.invalidateQueries({ queryKey: [k] });
      const m = (r as { message?: string } | undefined)?.message;
      toast("ok", m || "Done.");
      setPending(null);
    },
  });
  const refresh = () => { for (const k of ["webstack", "services", "db-server", "pg-server", "redis", "fail2ban", "clamav"]) qc.invalidateQueries({ queryKey: [k] }); };
  const ask = (title: string, text: string, call: () => Promise<unknown>, action = "Install", danger = false) => { run.reset(); setPending({ title, text, run: call, action, danger }); };
  const comp = (c: object) => () => api.post<{ message: string }>("/server/components/install", c);
  // Start right away; Stop asks first, because it takes things offline
  const start = useMutation({
    mutationFn: (svc: string) => api.post<{ message: string }>(`/server/services/${svc}/start`),
    onSuccess: (r) => { refresh(); toast("ok", r.message); },
    onError: (e) => toast("error", e instanceof Error ? e.message : "Could not start it."),
  });
  const power = (id: string, svc: string, label: string, on: boolean, stopText: string) => (
    <div className="w-full sm:w-auto sm:min-w-44">
      <Toggle id={`svc-${id}`} checked={on} label={on ? `${label} is running` : `${label} is stopped`}
        onChange={(v) => v ? start.mutate(svc) : ask(`Stop ${label}?`, `${stopText} It stays stopped after a reboot until you start it again.`, () => api.post(`/server/services/${svc}/stop`), "Stop", true)} />
    </div>
  );
  const [removal, setRemoval] = useState<Removal | null>(null);
  const remove = useMutation({
    mutationFn: (r: Removal) => api.post<{ message: string }>("/server/components/uninstall", r.body),
    onSuccess: (r) => { refresh(); toast("ok", r.message); setRemoval(null); },
  });
  const askRemove = (label: string, word: string, text: string, body: object) => { remove.reset(); setRemoval({ label, word, text, body }); };
  const uninstallBtn = (label: string, word: string, text: string, body: object) => (
    <Button variant="ghost" className="text-danger" onClick={() => askRemove(label, word, text, body)}><Trash2 className="size-4" /> Uninstall</Button>
  );

  if (ws.error) return <ErrorBox error={ws.error} onRetry={() => ws.refetch()} />;
  const stack = ws.data?.stack;
  const state = (id: string) => svc.data?.services.find((s) => s.service === id)?.state;
  const ols = !!stack?.openlitespeed;
  const busy = run.isPending;

  return (
    <>
      <PageHeader title="Services" subtitle="Software on this server. Install what your projects need with one click." />
      {!stack ? <div className="grid gap-4 md:grid-cols-2">{[0, 1, 2, 3].map((i) => <Skeleton key={i} className="h-36" />)}</div> : (
        <div className="space-y-8">
          <section className="space-y-3">
            <h2 className="text-lg font-semibold">Web servers</h2>
            <div className="grid gap-4 md:grid-cols-2" data-testid="svc-web">
              <Row logo="nginx" name="Nginx" text="Front web server: every domain, HTTPS and redirects." status={fromState(state("nginx")) === "unknown" ? (stack.nginx ? "installed" : "missing") : fromState(state("nginx"))}>
                <Link to="/server" className="text-sm font-medium text-accent">Restart or reload on the Server page</Link>
              </Row>
              <Row icon={<OlsLogo />} name="OpenLiteSpeed" text="Runs PHP sites (WordPress, Laravel) behind Nginx, on 127.0.0.1 only." status={ols ? (fromState(state("open_lite_speed")) === "unknown" ? "installed" : fromState(state("open_lite_speed"))) : "missing"}>
                {!ols && <Button onClick={() => ask("Install OpenLiteSpeed?", "Adds LiteSpeed's package repository, installs OpenLiteSpeed and locks it to 127.0.0.1 behind Nginx. Takes a few minutes.", comp({ component: "openlitespeed" }))}><Download className="size-4" /> Install</Button>}
                {ols && power("ols", "open_lite_speed", "OpenLiteSpeed", fromState(state("open_lite_speed")) === "running", "Every WordPress and Laravel site goes offline while OpenLiteSpeed is stopped.")}
                {ols && uninstallBtn("OpenLiteSpeed", "openlitespeed", "Removes OpenLiteSpeed and every PHP version from the server. This is only possible when no WordPress or Laravel project is left.", { component: "openlitespeed" })}
              </Row>
            </div>
          </section>

          <section className="space-y-3">
            <h2 className="text-lg font-semibold">Languages</h2>
            <div className="grid gap-4 md:grid-cols-2" data-testid="svc-lang">
              <Row logo="php" name="PHP" text={ols ? "One or more versions. Each project picks its own in Settings." : "Install OpenLiteSpeed first."} status={stack.php.length ? "installed" : "missing"}>
                {PHP.map((v) => stack.php.includes(v) ? (
                  <span key={v} className="inline-flex items-center gap-1">
                    <Badge tone="green">PHP {v}</Badge>
                    <Button variant="ghost" className="min-h-8 px-2 text-danger" aria-label={`Uninstall PHP ${v}`} title={`Uninstall PHP ${v}`}
                      onClick={() => askRemove(`PHP ${v}`, `php${v}`, `Removes PHP ${v} (lsphp${v.replace(".", "")} and its extensions) from the server. Only possible when no project uses PHP ${v}.`, { component: "php", version: v })}><Trash2 className="size-3.5" /></Button>
                  </span>
                ) : (
                  <Button key={v} variant="ghost" disabled={!ols} onClick={() => ask(`Install PHP ${v}?`, `Installs lsphp${v.replace(".", "")} with MySQL, curl, intl, imagick and redis extensions.`, comp({ component: "php", version: v }))}><Download className="size-4" /> {v}</Button>
                ))}
              </Row>
              <Row logo="nodedotjs" name="Node.js" text="Official builds, checked with their SHA-256. Apps pick a version." status={stack.node.length ? "installed" : "missing"}>
                {NODE.map((v) => stack.node.includes(v) ? (
                  <span key={v} className="inline-flex items-center gap-1">
                    <Badge tone="green">Node {v}</Badge>
                    <Button variant="ghost" className="min-h-8 px-2 text-danger" aria-label={`Uninstall Node.js ${v}`} title={`Uninstall Node.js ${v}`}
                      onClick={() => askRemove(`Node.js ${v}`, `node${v}`, `Removes Node.js ${v} from the server. Only possible when no app uses Node.js ${v}.`, { component: "node", version: v })}><Trash2 className="size-3.5" /></Button>
                  </span>
                ) : (
                  <Button key={v} variant="ghost" onClick={() => ask(`Install Node.js ${v}?`, "Downloads the official Linux build and checks it before use.", comp({ component: "node", version: v }))}><Download className="size-4" /> {v}</Button>
                ))}
              </Row>
              <Row logo="python" name="Python 3" text="With venv and pip, for Python web apps and bots." status={stack.python ? "installed" : "missing"}>
                {!stack.python && <Button onClick={() => ask("Install Python 3?", "Installs python3, python3-venv and python3-pip from Ubuntu.", comp({ component: "python" }))}><Download className="size-4" /> Install</Button>}
                {stack.python && uninstallBtn("Python venv and pip", "python", "Removes python3-venv and python3-pip. Python 3 itself stays, because Ubuntu needs it. Only possible when no Python app or bot is left.", { component: "python_tools" })}
              </Row>
            </div>
          </section>

          <section className="space-y-3">
            <h2 className="text-lg font-semibold">Databases and cache</h2>
            <div className="grid gap-4 md:grid-cols-2" data-testid="svc-data">
              <Row testid="svc-mariadb" to={db.data?.installed ? "/databases/mariadb" : undefined} logo="mariadb" name="MariaDB (MySQL)" text="Databases for WordPress, Laravel and apps. Listens on 127.0.0.1 only." status={!db.data ? "unknown" : db.data.running ? "running" : db.data.installed ? "stopped" : "missing"}>
                {db.data && !db.data.installed && <Button onClick={() => ask("Install MariaDB?", "Installs MariaDB, binds it to 127.0.0.1 and tunes it for this server's memory.", () => api.post("/databases/server"))}><Download className="size-4" /> Install</Button>}
                {db.data?.installed && <Link to="/databases/mariadb" className="text-sm font-medium text-accent">Status and settings</Link>}
                {db.data?.installed && <Link to="/databases" className="text-sm font-medium text-accent">Open Databases</Link>}
              </Row>
              <Row testid="svc-postgresql" to={pg.data?.installed ? "/databases/postgresql" : undefined} logo="postgresql" name="PostgreSQL" text="For apps that need PostgreSQL. Your own databases on the Databases page. Listens on 127.0.0.1 only." status={!pg.data ? "unknown" : pg.data.running ? "running" : pg.data.installed ? "stopped" : "missing"}>
                {pg.data && !pg.data.installed && !pg.data.versions?.length && <Button onClick={() => ask("Install PostgreSQL?", "Installs PostgreSQL, binds it to 127.0.0.1 and tunes it for this server's memory. It takes a minute or two.", () => api.post("/databases/postgres"))}><Download className="size-4" /> Install</Button>}
                {pg.data && !pg.data.installed && (pg.data.versions ?? []).map((v, i) => (
                  <Button key={v} variant={i === 0 ? "primary" : "ghost"} data-testid={`pg-install-${v}`}
                    onClick={() => ask(`Install PostgreSQL ${v}?`, i === 0
                      ? `Installs PostgreSQL ${v}, the version of this system's own packages, binds it to 127.0.0.1 and tunes it for this server's memory. It takes a minute or two.`
                      : `Adds the PostgreSQL apt repository (apt.postgresql.org), allowed to give only PostgreSQL ${v} packages, installs PostgreSQL ${v}, binds it to 127.0.0.1 and tunes it for this server's memory. Updates come from that repository. One PostgreSQL version runs at a time: to change it later, remove it first (a backup of every database is kept).`,
                      () => api.post("/databases/postgres", { version: v }))}>
                    <Download className="size-4" /> {v}{i === 0 ? " (system)" : ""}
                  </Button>
                ))}
                {pg.data?.installed && power("pg", "postgresql", "PostgreSQL", !!pg.data.running, "Apps that use a PostgreSQL database stop working while it is stopped.")}
                {pg.data?.installed && <Link to="/databases/postgresql" className="text-sm font-medium text-accent">Status and settings</Link>}
                {pg.data?.installed && <Link to="/databases" className="text-sm font-medium text-accent">Open Databases</Link>}
                {pg.data?.installed && uninstallBtn("PostgreSQL", "postgresql", "Removes PostgreSQL and its data from the server. A backup of every database is saved first (PostgreSQL must be running). Only possible when the panel has no PostgreSQL database left.", { component: "postgresql" })}
              </Row>
              <Row logo="redis" name="Redis" text="Object cache with a separate user per project." status={!redis.data ? "unknown" : redis.data.running ? "running" : redis.data.configured ? "stopped" : redis.data.installed ? "installed" : "missing"}>
                {redis.data && !redis.data.configured && <Button onClick={() => ask(redis.data?.installed ? "Set up Redis?" : "Install Redis?", `${redis.data?.installed ? "Redis is installed but not set up for the panel yet. This sets" : "Installs Redis and sets"} a 128 MB memory cap and turns off the default user.`, () => api.post("/server/redis/setup", { max_mb: 128 }), redis.data?.installed ? "Set up" : "Install")}><Download className="size-4" /> {redis.data.installed ? "Set up" : "Install"}</Button>}
                {redis.data?.configured && power("redis", "redis", "Redis", !!redis.data.running, "Projects that use Redis as a cache lose it while it is stopped.")}
                {redis.data?.configured && <Link to="/server" className="text-sm font-medium text-accent">Settings on the Server page</Link>}
                {(redis.data?.configured || redis.data?.installed) && uninstallBtn("Redis", "redis", "Removes Redis from the server. Only possible when no project has Redis turned on.", { component: "redis" })}
              </Row>
            </div>
          </section>

          <section className="space-y-3">
            <h2 className="text-lg font-semibold">Security</h2>
            <div className="grid gap-4 md:grid-cols-2">
              <Row icon={<ServiceImg service="fail2ban" className="size-6" />} name="Fail2ban" text="Blocks IPs that keep failing SSH, panel or wp-login sign-ins." status={!f2b.data ? "unknown" : f2b.data.running ? "running" : f2b.data.installed ? "stopped" : "missing"}>
                {f2b.data && !f2b.data.installed && <Button onClick={() => ask("Set up Fail2ban?", "Installs fail2ban with jails for SSH, the panel and WordPress logins.", () => api.post("/server/fail2ban/setup"))}><Download className="size-4" /> Install</Button>}
                {f2b.data?.installed && power("f2b", "fail2ban", "Fail2ban", !!f2b.data.running, "IPs that keep failing sign-ins are no longer blocked while it is stopped.")}
                {f2b.data?.installed && uninstallBtn("Fail2ban", "fail2ban", "Removes fail2ban and the panel's jails. Failed sign-ins are no longer blocked.", { component: "fail2ban" })}
              </Row>
              <Row testid="svc-clamav" icon={<ServiceImg service="clamav" className="size-6" />} name="ClamAV" text="Antivirus: scans project files for malware and web shells. Signatures update by themselves (freshclam)."
                status={!clam.data ? "unknown" : clam.data.running ? "running" : clam.data.installed ? "stopped" : "missing"}>
                {clam.data && (
                  <div className="w-full space-y-1 text-sm text-[var(--muted)]" data-testid="clamav-info">
                    {clam.data.installed && <p>Signatures: {clam.data.db_date ? `${clam.data.db_date} (version ${clam.data.db_version})` : "not downloaded yet"}</p>}
                    {clam.data.running && clam.data.memory_bytes !== null && <p>Memory use: {formatBytes(clam.data.memory_bytes)}</p>}
                    {!clam.data.running && <p className="text-warn">Needs about 1 GB of RAM while on{clam.data.mem_available_mb !== null ? ` (${clam.data.mem_available_mb} MB free now)` : ""}.</p>}
                  </div>
                )}
                {clam.data && !clam.data.installed && <Button onClick={() => ask("Install ClamAV?", `Installs clamav, clamav-daemon and clamdscan from Ubuntu and downloads the virus signatures (about 400 MB of disk). The scanner (clamd) keeps the signatures in memory and uses about 1 GB of RAM${clam.data?.mem_available_mb !== null ? `; this server has ${clam.data?.mem_available_mb} MB free now` : ""}. It is only turned on when enough memory is free.`, () => api.post("/server/clamav/setup"))}><Download className="size-4" /> Install</Button>}
                {clam.data?.installed && (
                  <div className="w-full sm:w-auto sm:min-w-44">
                    <Toggle id="svc-clamav" checked={clam.data.running} label={clam.data.running ? "ClamAV is running" : "ClamAV is stopped"}
                      onChange={(v) => v
                        ? ask("Turn ClamAV on?", `The scanner uses about 1 GB of RAM while it is on${clam.data?.mem_available_mb !== null ? ` (${clam.data?.mem_available_mb} MB free now)` : ""}. Signature updates (freshclam) start too.`, () => api.post("/server/clamav/power", { on: true }), "Turn on")
                        : ask("Turn ClamAV off?", "Stops the scanner and the signature updates and frees their memory. Automatic scans wait until it is on again.", () => api.post("/server/clamav/power", { on: false }), "Turn off", true)} />
                  </div>
                )}
                {clam.data?.installed && uninstallBtn("ClamAV", "clamav", "Removes ClamAV, its scanner, signature updates and the virus signatures from the server. Scan schedules are kept for a later install.", { component: "clamav" })}
                {clam.data?.installed && <ClamavScanPanel clam={clam.data} />}
              </Row>
              <Row icon={<Bot />} name="NanoPanel" text="This panel and its root agent." status={fromState(state("nano_panel")) === "unknown" ? "running" : fromState(state("nano_panel"))}>
                <Link to="/settings" className="text-sm font-medium text-accent">Updates in Settings</Link>
              </Row>
            </div>
          </section>
        </div>
      )}
      <Dialog open={!!pending} onClose={() => !busy && setPending(null)} title={pending?.title ?? ""}>
        <div className="space-y-4">
          <p className="text-sm">{pending?.text}</p>
          {busy && <p className="text-sm text-[var(--muted)]" role="status">Working... this can take a few minutes. Keep this page open.</p>}
          {run.error && <ErrorBox error={run.error} />}
          <div className="flex justify-end gap-2">
            <Button variant="ghost" disabled={busy} onClick={() => setPending(null)}>Cancel</Button>
            <Button variant={pending?.danger ? "danger" : "primary"} loading={busy} onClick={() => pending && run.mutate(pending)}>
              {pending?.danger ? <Square className="size-4" /> : pending?.action === "Turn on" ? <Power className="size-4" /> : <Download className="size-4" />} {pending?.action ?? "Install"}
            </Button>
          </div>
        </div>
      </Dialog>
      <ConfirmDialog open={!!removal} onClose={() => !remove.isPending && setRemoval(null)} title={`Uninstall ${removal?.label ?? ""}?`}
        text={`${removal?.text ?? ""} This removes the software from the server and cannot be undone here.`} word={removal?.word ?? ""}
        action="Uninstall" onConfirm={() => removal && remove.mutate(removal)} loading={remove.isPending} error={remove.error} />
    </>
  );
}
