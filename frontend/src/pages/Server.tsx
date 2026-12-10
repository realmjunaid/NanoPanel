// Server page: firewall, fail2ban, swap, OS updates, journal size and
// restarting the services the panel manages.
import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Ban, BrickWall, HardDrive, Plus, RefreshCw, RotateCw, ScrollText, ServerCog, ShieldAlert, ShieldCheck, Trash2, Zap } from "lucide-react";
import {
  api, type Fail2banStatus, type FirewallReq, type FirewallView, type JournalStatus, type Msg, type OpenPort, type RedisStatus, type ServicesResp,
  type SwapStatus, type UpdatesStatus,
} from "../lib/api";
import { Badge, Button, Card, CardTitle, Dialog, ErrorBox, Field, Input, Select, Skeleton, Toggle, useToast } from "../components/ui";
import { PageHeader } from "../components/Layout";
import { Logo, serviceLogo } from "../components/KindIcon";
import { formatBytes, timeAgo } from "../lib/utils";

function Loading<T>({ q, children }: { q: { data?: T; error: unknown; refetch: () => unknown }; children: (d: T) => React.ReactNode }) {
  if (q.error) return <ErrorBox error={q.error} onRetry={() => q.refetch()} />;
  if (!q.data) return <Skeleton className="h-24" />;
  return <>{children(q.data)}</>;
}

function FirewallCard() {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["firewall"], queryFn: () => api.get<FirewallView>("/server/firewall") });
  const [d, setD] = useState<FirewallReq>({ panel_from: [], tailscale: false, extra: [] });
  const [from, setFrom] = useState("");
  useEffect(() => {
    if (!q.data) return;
    const c = q.data.config ?? { panel_from: [], tailscale: false, extra: [] };
    setD(c);
    setFrom(c.panel_from.join("\n"));
  }, [q.data]);
  const save = useMutation({
    mutationFn: () => api.put<FirewallView>("/server/firewall", { ...d, panel_from: from.split(/[\s,]+/).filter(Boolean) }),
    onSuccess: (v) => { qc.setQueryData(["firewall"], v); toast("ok", "Firewall rules applied."); },
  });
  const setPort = (i: number, p: Partial<OpenPort>) => setD({ ...d, extra: d.extra.map((x, j) => (j === i ? { ...x, ...p } : x)) });
  return (
    <Card>
      <CardTitle icon={<BrickWall className="size-5" />} action={q.data && (q.data.status.active ? <Badge tone="green">On</Badge> : <Badge tone="amber">Off</Badge>)}>Firewall</CardTitle>
      <Loading q={q}>{(v) => (
        <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); save.mutate(); }} data-testid="firewall">
          {!v.status.installed && <p className="text-sm text-amber-600">UFW is not installed. Run <code>apt install ufw</code> first.</p>}
          <p className="text-sm text-[var(--muted)]">Web (80, 443) is always open. SSH (port {v.status.ssh_port}) is always open and rate limited, so you cannot lock yourself out of SSH.</p>
          <Field label={`Who can open the panel (port ${v.panel_port})`} htmlFor="fw-from" help={`One IP or range per line. Empty means anyone. You are on ${v.your_ip}.`}>
            <textarea id="fw-from" rows={3} value={from} onChange={(e) => setFrom(e.target.value)} placeholder={v.your_ip}
              className="w-full rounded-[var(--r-ctl)] border border-[var(--border)] bg-transparent px-3 py-2 text-sm outline-none transition-shadow focus:border-accent focus:ring-[3px] focus:ring-accent/20" />
          </Field>
          {!from.includes(v.your_ip) && (
            <Button type="button" variant="secondary" onClick={() => setFrom((from.trim() ? from.trim() + "\n" : "") + v.your_ip)}>Add my IP</Button>
          )}
          <Toggle id="fw-ts" label="Also allow Tailscale devices (100.64.0.0/10)" checked={d.tailscale} onChange={(t) => setD({ ...d, tailscale: t })} />
          <div className="space-y-2">
            <p className="text-sm font-medium">Other open ports</p>
            {d.extra.map((p, i) => (
              <div key={i} className="flex flex-wrap items-end gap-2">
                <Input aria-label="Port" type="number" min={1} max={65535} className="w-28" value={p.port || ""} onChange={(e) => setPort(i, { port: Number(e.target.value) })} />
                <Select aria-label="Protocol" className="w-24" value={p.proto} onChange={(e) => setPort(i, { proto: e.target.value as OpenPort["proto"] })}>
                  <option value="tcp">TCP</option><option value="udp">UDP</option>
                </Select>
                <Input aria-label="Note" className="w-40 flex-1" placeholder="What is it for" value={p.note} onChange={(e) => setPort(i, { note: e.target.value })} />
                <Button type="button" variant="ghost" aria-label="Remove port" onClick={() => setD({ ...d, extra: d.extra.filter((_, j) => j !== i) })}><Trash2 className="size-4" /></Button>
              </div>
            ))}
            <Button type="button" variant="secondary" onClick={() => setD({ ...d, extra: [...d.extra, { port: 0, proto: "tcp", note: "" }] })}><Plus className="size-4" />Add port</Button>
          </div>
          {save.error && <ErrorBox error={save.error} />}
          <Button type="submit" loading={save.isPending}>Apply firewall</Button>
          {v.status.rules.length > 0 && (
            <details className="text-sm"><summary className="cursor-pointer text-[var(--muted)]">Current rules ({v.status.rules.length})</summary>
              <pre className="mt-2 overflow-x-auto rounded-[var(--r-ctl)] bg-[var(--hover)] p-3 font-mono text-xs">{v.status.rules.join("\n")}</pre>
            </details>
          )}
        </form>
      )}</Loading>
    </Card>
  );
}

function Fail2banCard() {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["fail2ban"], queryFn: () => api.get<Fail2banStatus>("/server/fail2ban"), refetchInterval: 30000 });
  const setup = useMutation({ mutationFn: () => api.post<Fail2banStatus>("/server/fail2ban/setup"), onSuccess: (v) => { qc.setQueryData(["fail2ban"], v); toast("ok", "Fail2ban is set up."); } });
  const unban = useMutation({
    mutationFn: (x: { jail: string; ip: string }) => api.post<Fail2banStatus>("/server/fail2ban/unban", x),
    onSuccess: (v, x) => { qc.setQueryData(["fail2ban"], v); toast("ok", `${x.ip} unbanned.`); },
  });
  return (
    <Card>
      <CardTitle icon={<ShieldAlert className="size-5" />} action={q.data && (q.data.running ? <Badge tone="green">Running</Badge> : <Badge tone="amber">Not running</Badge>)}>Fail2ban</CardTitle>
      <Loading q={q}>{(v) => (
        <div className="space-y-3" data-testid="fail2ban">
          <p className="text-sm text-[var(--muted)]">Bans an IP for an hour after 5 failed logins to SSH, this panel or a WordPress site.</p>
          {!v.installed && <p className="text-sm text-amber-600">Fail2ban is not installed. Run <code>apt install fail2ban</code> first.</p>}
          {v.jails.length === 0 ? <p className="text-sm">No jails yet.</p> : (
            <ul className="divide-y divide-[var(--border)]">
              {v.jails.map((j) => (
                <li key={j.name} className="py-2">
                  <div className="flex flex-wrap items-center gap-2 text-sm"><span className="font-medium">{j.name}</span>
                    <Badge>{j.banned.length} banned now</Badge><span className="text-xs text-[var(--muted)]">{j.total_banned} total, {j.currently_failed} failing</span></div>
                  {j.banned.map((ip) => (
                    <div key={ip} className="mt-1 flex items-center gap-2 text-sm"><code>{ip}</code>
                      <Button variant="ghost" onClick={() => unban.mutate({ jail: j.name, ip })} loading={unban.isPending && unban.variables?.ip === ip}><Ban className="size-4" />Unban</Button></div>
                  ))}
                </li>
              ))}
            </ul>
          )}
          {(setup.error || unban.error) && <ErrorBox error={setup.error ?? unban.error} />}
          <Button variant="secondary" onClick={() => setup.mutate()} loading={setup.isPending}>{v.jails.length ? "Re-apply settings" : "Set up fail2ban"}</Button>
        </div>
      )}</Loading>
    </Card>
  );
}

const SWAP_SIZES = [0, 512, 1024, 2048, 4096, 8192];

function SwapCard() {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["swap"], queryFn: () => api.get<SwapStatus>("/server/swap") });
  const [size, setSize] = useState(0);
  const [sw, setSw] = useState(10);
  useEffect(() => {
    if (!q.data) return;
    setSize(Math.round((q.data.panel_swap_bytes ?? 0) / 1048576));
    setSw(q.data.swappiness);
  }, [q.data]);
  const save = useMutation({ mutationFn: () => api.put<SwapStatus>("/server/swap", { size_mb: size, swappiness: sw }), onSuccess: (v) => { qc.setQueryData(["swap"], v); toast("ok", "Swap updated."); } });
  return (
    <Card>
      <CardTitle icon={<HardDrive className="size-5" />}>Swap</CardTitle>
      <Loading q={q}>{(v) => (
        <form className="space-y-3" onSubmit={(e) => { e.preventDefault(); save.mutate(); }} data-testid="swap">
          <p className="text-sm text-[var(--muted)]">{v.total_bytes ? `${formatBytes(v.used_bytes)} of ${formatBytes(v.total_bytes)} used.` : "No swap."} Swap keeps a small server from killing apps when memory runs out. {formatBytes(v.disk_free_bytes)} disk free.</p>
          {v.other.length > 0 && <p className="text-xs text-[var(--muted)]">Other swap, not managed here: {v.other.join(", ")}</p>}
          <div className="grid gap-3 sm:grid-cols-2">
            <Field label="Swap file size" htmlFor="swap-size">
              <Select id="swap-size" value={size} onChange={(e) => setSize(Number(e.target.value))}>
                {[...new Set([...SWAP_SIZES, size])].sort((a, b) => a - b).map((s) => <option key={s} value={s}>{s === 0 ? "Off" : s >= 1024 ? `${s / 1024} GB` : `${s} MB`}</option>)}
              </Select>
            </Field>
            <Field label="Swappiness" htmlFor="swap-sw" help="Lower uses swap only when memory is nearly full. 10 suits a server.">
              <Input id="swap-sw" type="number" min={0} max={100} value={sw} onChange={(e) => setSw(Number(e.target.value))} />
            </Field>
          </div>
          {save.error && <ErrorBox error={save.error} />}
          <Button type="submit" loading={save.isPending}>Save swap</Button>
        </form>
      )}</Loading>
    </Card>
  );
}

function UpdatesCard() {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["updates"], queryFn: () => api.get<UpdatesStatus>("/server/updates") });
  const refresh = useMutation({ mutationFn: () => api.get<UpdatesStatus>("/server/updates?refresh=true"), onSuccess: (v) => qc.setQueryData(["updates"], v) });
  const auto = useMutation({
    mutationFn: (enabled: boolean) => api.put<UpdatesStatus>("/server/updates", { enabled }),
    onSuccess: (v) => { qc.setQueryData(["updates"], v); toast("ok", v.auto_enabled ? "Security updates install by themselves now." : "Automatic updates are off."); },
  });
  return (
    <Card>
      <CardTitle icon={<RefreshCw className="size-5" />}>OS updates</CardTitle>
      <Loading q={q}>{(v) => (
        <div className="space-y-3" data-testid="updates">
          <div className="flex flex-wrap gap-2">
            {v.pending === 0 ? <Badge tone="green">Up to date</Badge> : <Badge tone={v.security ? "red" : "amber"}>{v.pending} updates, {v.security} security</Badge>}
            {v.reboot_required && <Badge tone="amber">Reboot needed</Badge>}
          </div>
          {v.reboot_required && <p className="text-sm">Reboot from SSH (<code>sudo reboot</code>) when it suits you{v.reboot_packages.length ? `, to finish: ${v.reboot_packages.join(", ")}` : ""}.</p>}
          {v.packages.length > 0 && (
            <details className="text-sm"><summary className="cursor-pointer text-[var(--muted)]">Packages</summary>
              <p className="mt-2 text-xs">{v.packages.join(", ")}</p></details>
          )}
          <Toggle id="auto-up" label="Install security updates automatically" checked={v.auto_enabled} onChange={(t) => auto.mutate(t)} />
          {!v.unattended_installed && <p className="text-xs text-amber-600">unattended-upgrades is not installed; turning this on installs it.</p>}
          <p className="text-xs text-[var(--muted)]">Last checked {v.checked_at ? timeAgo(v.checked_at) : "never"}.</p>
          {(refresh.error || auto.error) && <ErrorBox error={refresh.error ?? auto.error} />}
          <Button variant="secondary" onClick={() => refresh.mutate()} loading={refresh.isPending}>Check now</Button>
        </div>
      )}</Loading>
    </Card>
  );
}

function JournalCard() {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["journal"], queryFn: () => api.get<JournalStatus>("/server/journal") });
  const [max, setMax] = useState(500);
  useEffect(() => { if (q.data?.max_mb) setMax(q.data.max_mb); }, [q.data]);
  const save = useMutation({
    mutationFn: (vacuum: boolean) => api.put<JournalStatus>("/server/journal", { max_mb: max, vacuum }),
    onSuccess: (v) => { qc.setQueryData(["journal"], v); toast("ok", "Log size limit saved."); },
  });
  return (
    <Card>
      <CardTitle icon={<ScrollText className="size-5" />}>System logs</CardTitle>
      <Loading q={q}>{(v) => (
        <form className="space-y-3" onSubmit={(e) => { e.preventDefault(); save.mutate(false); }} data-testid="journal">
          <p className="text-sm text-[var(--muted)]">The system journal uses {formatBytes(v.disk_bytes)}. {v.max_mb ? `Limit: ${v.max_mb} MB.` : "No limit set."} Project logs rotate daily and keep 14 days.</p>
          <Field label="Journal limit (MB)" htmlFor="j-max">
            <Input id="j-max" type="number" min={100} max={10000} value={max} onChange={(e) => setMax(Number(e.target.value))} />
          </Field>
          {save.error && <ErrorBox error={save.error} />}
          <div className="flex flex-wrap gap-2">
            <Button type="submit" loading={save.isPending && !save.variables}>Save limit</Button>
            <Button type="button" variant="secondary" onClick={() => save.mutate(true)} loading={save.isPending && !!save.variables}>Save and clean up now</Button>
          </div>
        </form>
      )}</Loading>
    </Card>
  );
}

function ServicesCard() {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["services"], queryFn: () => api.get<ServicesResp>("/server/services"), refetchInterval: 15000 });
  const [pending, setPending] = useState<{ service: string; label: string; action: "restart" | "reload" } | null>(null);
  const act = useMutation({
    mutationFn: (p: { service: string; action: string }) => api.post<Msg>(`/server/services/${p.service}/${p.action}`),
    onSuccess: (m) => { toast("ok", m.message); setPending(null); qc.invalidateQueries({ queryKey: ["services"] }); },
  });
  return (
    <Card>
      <CardTitle icon={<ServerCog className="size-5" />}>Services</CardTitle>
      <Loading q={q}>{(v) => (
        <ul className="divide-y divide-[var(--border)]" data-testid="services">
          {v.services.filter((s) => s.service !== "nano_panel" && s.state !== "not_installed").map((s) => (
            <li key={s.service} className="flex flex-wrap items-center gap-2 py-2">
              <span className="flex size-5 items-center justify-center">{serviceLogo(s.label) ? <Logo name={serviceLogo(s.label)!} className="size-4" /> : s.service === "open_lite_speed" ? <Zap className="size-4 text-sky-500" /> : s.service === "fail2ban" ? <ShieldCheck className="size-4 text-emerald-600" /> : null}</span>
              <span className="flex-1 text-sm font-medium">{s.label}</span>
              <Badge tone={s.state === "active" ? "green" : s.state === "failed" ? "red" : "neutral"}>{s.state}</Badge>
              <Button variant="ghost" onClick={() => setPending({ service: s.service, label: s.label, action: "reload" })}>Reload</Button>
              <Button variant="ghost" onClick={() => setPending({ service: s.service, label: s.label, action: "restart" })}><RotateCw className="size-4" />Restart</Button>
            </li>
          ))}
        </ul>
      )}</Loading>
      <Dialog open={!!pending} onClose={() => { setPending(null); act.reset(); }} title={pending ? `${pending.action === "restart" ? "Restart" : "Reload"} ${pending.label}?` : ""}>
        <div className="space-y-4">
          <p className="text-sm text-[var(--muted)]">{pending?.action === "restart" ? "Sites using it are down for a few seconds." : "Reload applies new settings without dropping connections."}</p>
          {act.error ? <ErrorBox error={act.error} /> : null}
          <div className="flex justify-end gap-2">
            <Button variant="secondary" onClick={() => { setPending(null); act.reset(); }}>Cancel</Button>
            <Button onClick={() => pending && act.mutate(pending)} loading={act.isPending}>{pending?.action === "restart" ? "Restart" : "Reload"}</Button>
          </div>
        </div>
      </Dialog>
    </Card>
  );
}

function RedisServerCard() {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["redis"], queryFn: () => api.get<RedisStatus>("/server/redis") });
  const [mb, setMb] = useState(128);
  useEffect(() => { if (q.data?.max_mb) setMb(q.data.max_mb); }, [q.data]);
  const setup = useMutation({
    mutationFn: () => api.post<RedisStatus>("/server/redis/setup", { max_mb: mb }),
    onSuccess: (v) => { qc.setQueryData(["redis"], v); toast("ok", "Redis is ready."); },
  });
  return (
    <Card>
      <CardTitle icon={<Logo name="redis" className="size-5" />} action={q.data && (q.data.running ? <Badge tone="green">Running</Badge> : q.data.configured ? <Badge tone="red">Not running</Badge> : <Badge>Not set up</Badge>)}>Redis</CardTitle>
      <Loading q={q}>{(v) => (
        <form className="space-y-3" onSubmit={(e) => { e.preventDefault(); setup.mutate(); }} data-testid="redis-server">
          <p className="text-sm text-[var(--muted)]">
            A cache shared by projects, each with its own login and key prefix. Localhost only.
            {v.version ? ` Version ${v.version}.` : ""}{v.used_bytes != null ? ` Using ${formatBytes(v.used_bytes)}.` : ""}
            {v.sites.length ? ` Used by: ${v.sites.join(", ")}.` : ""}
          </p>
          <Field label="Memory for Redis (MB)" htmlFor="redis-mb" help="When full, the least used keys are dropped.">
            <Input id="redis-mb" type="number" min={32} max={16384} value={mb} onChange={(e) => setMb(Number(e.target.value))} />
          </Field>
          {setup.error && <ErrorBox error={setup.error} />}
          <Button type="submit" loading={setup.isPending}>{v.configured ? "Save" : v.installed ? "Set up Redis" : "Install and set up Redis"}</Button>
        </form>
      )}</Loading>
    </Card>
  );
}

export function ServerPage() {
  return (
    <div className="space-y-6">
      <PageHeader title="Server" subtitle="Firewall, brute-force protection, swap, updates and services." />
      <div className="grid gap-6 lg:grid-cols-2">
        <FirewallCard />
        <div className="space-y-6"><Fail2banCard /><UpdatesCard /></div>
        <SwapCard />
        <JournalCard />
        <RedisServerCard />
        <ServicesCard />
      </div>
    </div>
  );
}
