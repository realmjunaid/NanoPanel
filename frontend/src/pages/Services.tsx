import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { Bot, Download, ShieldCheck, Zap } from "lucide-react";
import { api, type DbServer, type Fail2banStatus, type NodeVersion, type PhpVersion, type RedisStatus, type ServicesResp, type ServiceState, type WebStackResp } from "../lib/api";
import { Badge, Button, Card, Dialog, ErrorBox, Skeleton, useToast } from "../components/ui";
import { PageHeader } from "../components/Layout";
import { Logo } from "../components/KindIcon";
import type { LogoName } from "../components/logos";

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

interface Pending { title: string; text: string; run: () => Promise<{ message?: string } | unknown> }

function Row({ logo, icon, name, text, status, children }: { logo?: LogoName; icon?: React.ReactNode; name: string; text: string; status?: Status; children?: React.ReactNode }) {
  return (
    <Card className="flex flex-col">
      <div className="flex items-start gap-3">
        <span className="flex size-11 shrink-0 items-center justify-center rounded-xl bg-black/5 dark:bg-white/10">{logo ? <Logo name={logo} className="size-6" /> : icon}</span>
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <p className="font-semibold">{name}</p>
            {status && <Badge tone={TONE[status]}>{LABEL[status]}</Badge>}
          </div>
          <p className="mt-1 text-sm text-[var(--muted)]">{text}</p>
        </div>
      </div>
      {children && <div className="mt-4 flex flex-wrap items-center gap-2">{children}</div>}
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
  const [pending, setPending] = useState<Pending | null>(null);
  const run = useMutation({
    mutationFn: (p: Pending) => p.run(),
    onSuccess: (r) => {
      for (const k of ["webstack", "services", "db-server", "pg-server", "redis", "fail2ban"]) qc.invalidateQueries({ queryKey: [k] });
      const m = (r as { message?: string } | undefined)?.message;
      toast("ok", m || "Installed.");
      setPending(null);
    },
  });
  const ask = (title: string, text: string, call: () => Promise<unknown>) => { run.reset(); setPending({ title, text, run: call }); };
  const comp = (c: object) => () => api.post<{ message: string }>("/server/components/install", c);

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
              <Row icon={<Zap className="size-6 text-sky-500" />} name="OpenLiteSpeed" text="Runs PHP sites (WordPress, Laravel) behind Nginx, on 127.0.0.1 only." status={ols ? (fromState(state("open_lite_speed")) === "unknown" ? "installed" : fromState(state("open_lite_speed"))) : "missing"}>
                {!ols && <Button onClick={() => ask("Install OpenLiteSpeed?", "Adds LiteSpeed's package repository, installs OpenLiteSpeed and locks it to 127.0.0.1 behind Nginx. Takes a few minutes.", comp({ component: "openlitespeed" }))}><Download className="size-4" /> Install</Button>}
              </Row>
            </div>
          </section>

          <section className="space-y-3">
            <h2 className="text-lg font-semibold">Languages</h2>
            <div className="grid gap-4 md:grid-cols-2" data-testid="svc-lang">
              <Row logo="php" name="PHP" text={ols ? "One or more versions. Each project picks its own in Settings." : "Install OpenLiteSpeed first."} status={stack.php.length ? "installed" : "missing"}>
                {PHP.map((v) => stack.php.includes(v) ? <Badge key={v} tone="green">PHP {v}</Badge> : (
                  <Button key={v} variant="ghost" disabled={!ols} onClick={() => ask(`Install PHP ${v}?`, `Installs lsphp${v.replace(".", "")} with MySQL, curl, intl, imagick and redis extensions.`, comp({ component: "php", version: v }))}><Download className="size-4" /> {v}</Button>
                ))}
              </Row>
              <Row logo="nodedotjs" name="Node.js" text="Official builds, checked with their SHA-256. Apps pick a version." status={stack.node.length ? "installed" : "missing"}>
                {NODE.map((v) => stack.node.includes(v) ? <Badge key={v} tone="green">Node {v}</Badge> : (
                  <Button key={v} variant="ghost" onClick={() => ask(`Install Node.js ${v}?`, "Downloads the official Linux build and checks it before use.", comp({ component: "node", version: v }))}><Download className="size-4" /> {v}</Button>
                ))}
              </Row>
              <Row logo="python" name="Python 3" text="With venv and pip, for Python web apps and bots." status={stack.python ? "installed" : "missing"}>
                {!stack.python && <Button onClick={() => ask("Install Python 3?", "Installs python3, python3-venv and python3-pip from Ubuntu.", comp({ component: "python" }))}><Download className="size-4" /> Install</Button>}
              </Row>
            </div>
          </section>

          <section className="space-y-3">
            <h2 className="text-lg font-semibold">Databases and cache</h2>
            <div className="grid gap-4 md:grid-cols-2" data-testid="svc-data">
              <Row logo="mariadb" name="MariaDB (MySQL)" text="Databases for WordPress, Laravel and apps. Listens on 127.0.0.1 only." status={!db.data ? "unknown" : db.data.running ? "running" : db.data.installed ? "stopped" : "missing"}>
                {db.data && !db.data.installed && <Button onClick={() => ask("Install MariaDB?", "Installs MariaDB, binds it to 127.0.0.1 and tunes it for this server's memory.", () => api.post("/databases/server"))}><Download className="size-4" /> Install</Button>}
                {db.data?.installed && <Link to="/databases" className="text-sm font-medium text-accent">Open Databases</Link>}
              </Row>
              <Row logo="postgresql" name="PostgreSQL" text="For apps that need PostgreSQL. Your own databases on the Databases page. Listens on 127.0.0.1 only." status={!pg.data ? "unknown" : pg.data.running ? "running" : pg.data.installed ? "stopped" : "missing"}>
                {pg.data && !pg.data.installed && <Button onClick={() => ask("Install PostgreSQL?", "Installs PostgreSQL, binds it to 127.0.0.1 and tunes it for this server's memory. It takes a minute or two.", () => api.post("/databases/postgres"))}><Download className="size-4" /> Install</Button>}
                {pg.data?.installed && <Link to="/databases" className="text-sm font-medium text-accent">Open Databases</Link>}
              </Row>
              <Row logo="redis" name="Redis" text="Object cache with a separate user per project." status={!redis.data ? "unknown" : redis.data.running ? "running" : redis.data.configured ? "stopped" : "missing"}>
                {redis.data && !redis.data.configured && <Button onClick={() => ask("Set up Redis?", "Installs Redis if needed, 128 MB memory cap, and turns off the default user.", () => api.post("/server/redis/setup", { max_mb: 128 }))}><Download className="size-4" /> Install</Button>}
                {redis.data?.configured && <Link to="/server" className="text-sm font-medium text-accent">Settings on the Server page</Link>}
              </Row>
            </div>
          </section>

          <section className="space-y-3">
            <h2 className="text-lg font-semibold">Security</h2>
            <div className="grid gap-4 md:grid-cols-2">
              <Row icon={<ShieldCheck className="size-6 text-emerald-600" />} name="Fail2ban" text="Blocks IPs that keep failing SSH, panel or wp-login sign-ins." status={!f2b.data ? "unknown" : f2b.data.running ? "running" : f2b.data.installed ? "stopped" : "missing"}>
                {f2b.data && !f2b.data.running && <Button onClick={() => ask("Set up Fail2ban?", "Installs fail2ban with jails for SSH, the panel and WordPress logins.", () => api.post("/server/fail2ban/setup"))}><Download className="size-4" /> Install</Button>}
              </Row>
              <Row icon={<Bot className="size-6 text-violet-500" />} name="NanoPanel" text="This panel and its root agent." status={fromState(state("nano_panel")) === "unknown" ? "running" : fromState(state("nano_panel"))}>
                <Link to="/settings" className="text-sm font-medium text-accent">Updates in Settings</Link>
              </Row>
            </div>
          </section>
        </div>
      )}
      <Dialog open={!!pending} onClose={() => !busy && setPending(null)} title={pending?.title ?? ""}>
        <div className="space-y-4">
          <p className="text-sm">{pending?.text}</p>
          {busy && <p className="text-sm text-[var(--muted)]" role="status">Installing... this can take a few minutes. Keep this page open.</p>}
          {run.error && <ErrorBox error={run.error} />}
          <div className="flex justify-end gap-2">
            <Button variant="ghost" disabled={busy} onClick={() => setPending(null)}>Cancel</Button>
            <Button loading={busy} onClick={() => pending && run.mutate(pending)}><Download className="size-4" /> Install</Button>
          </div>
        </div>
      </Dialog>
    </>
  );
}
