import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { Clock, Cpu, HardDrive, MemoryStick, ShieldAlert, Activity, Server } from "lucide-react";
import { api, type Me, type ServerStats, type ServicesResp, type ServiceState } from "../lib/api";
import { Badge, Card, CardTitle, ErrorBox, Meter, Skeleton } from "../components/ui";
import { PageHeader } from "../components/Layout";
import { Logo, serviceLogo } from "../components/KindIcon";
import { formatBytes, formatUptime, pct } from "../lib/utils";

function StatCard({ icon, label, value, sub, percent }: { icon: React.ReactNode; label: string; value: string; sub: string; percent?: number }) {
  return (
    <Card className="flex flex-col gap-3">
      <div className="flex items-center gap-2 text-sm text-[var(--muted)]">{icon}{label}</div>
      <div className="text-2xl font-semibold tabular-nums">{value}</div>
      {percent !== undefined && <Meter value={percent} label={label} />}
      <div className="text-xs text-[var(--muted)]">{sub}</div>
    </Card>
  );
}

const stateTone: Record<ServiceState, "green" | "red" | "amber" | "neutral"> = {
  active: "green", failed: "red", activating: "amber", inactive: "neutral", not_installed: "neutral", unknown: "neutral",
};
const stateLabel: Record<ServiceState, string> = {
  active: "Running", failed: "Failed", activating: "Starting", inactive: "Stopped", not_installed: "Not installed", unknown: "Unknown",
};

export function HomePage({ me }: { me: Me }) {
  const stats = useQuery({ queryKey: ["stats"], queryFn: () => api.get<ServerStats>("/server/stats"), refetchInterval: 5000 });
  const services = useQuery({ queryKey: ["services"], queryFn: () => api.get<ServicesResp>("/server/services"), refetchInterval: 15000 });
  const s = stats.data;

  return (
    <>
      <PageHeader title="Home" subtitle={s ? `${s.hostname} · ${s.os}` : "Server overview"} />

      {!me.two_factor_enabled && (
        <Card className="mb-6 flex flex-col gap-3 border-amber-500/40 bg-amber-500/5 sm:flex-row sm:items-center">
          <ShieldAlert className="size-6 shrink-0 text-amber-600" />
          <div className="flex-1">
            <p className="font-medium">Turn on two-factor sign-in</p>
            <p className="text-sm text-[var(--muted)]">Your panel is protected by a password only. Add an authenticator app.</p>
          </div>
          <Link to="/settings" className="inline-flex min-h-11 items-center justify-center rounded-xl bg-neutral-900 px-4 text-sm font-medium text-white dark:bg-white dark:text-neutral-900">
            Set up 2FA
          </Link>
        </Card>
      )}

      {stats.error ? (
        <ErrorBox error={stats.error} onRetry={() => stats.refetch()} />
      ) : !s ? (
        <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-4">
          {[0, 1, 2, 3].map((i) => <Skeleton key={i} className="h-36" />)}
        </div>
      ) : (
        <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-4" data-testid="stats">
          <StatCard icon={<Cpu className="size-4" />} label="CPU" value={`${s.cpu_percent.toFixed(1)}%`} percent={s.cpu_percent} sub={`${s.cpu_cores} cores`} />
          <StatCard icon={<MemoryStick className="size-4" />} label="Memory" value={`${pct(s.mem_used, s.mem_total)}%`} percent={pct(s.mem_used, s.mem_total)}
            sub={`${formatBytes(s.mem_used)} of ${formatBytes(s.mem_total)}${s.swap_total ? ` · swap ${formatBytes(s.swap_used)}` : " · no swap"}`} />
          <StatCard icon={<HardDrive className="size-4" />} label="Disk" value={`${pct(s.disk_used, s.disk_total)}%`} percent={pct(s.disk_used, s.disk_total)}
            sub={`${formatBytes(s.disk_used)} of ${formatBytes(s.disk_total)}`} />
          <StatCard icon={<Activity className="size-4" />} label="Load" value={s.load[0].toFixed(2)} sub={`5m ${s.load[1].toFixed(2)} · 15m ${s.load[2].toFixed(2)}`} />
        </div>
      )}

      <div className="mt-6 grid grid-cols-1 gap-4 lg:grid-cols-3">
        <Card className="lg:col-span-2">
          <CardTitle icon={<Server className="size-4" />}>Services</CardTitle>
          {services.error ? (
            <ErrorBox error={services.error} onRetry={() => services.refetch()} />
          ) : !services.data ? (
            <div className="flex flex-wrap gap-2">{[0, 1, 2, 3].map((i) => <Skeleton key={i} className="h-8 w-28" />)}</div>
          ) : (
            <>
              {!services.data.agent_ok && (
                <div className="mb-3">
                  <ErrorBox error={{ message: "The root agent is not running.", hint: "Run: sudo systemctl restart nanopanel-agent" }} />
                </div>
              )}
              <ul className="flex flex-wrap gap-2" data-testid="services">
                {services.data.services.map((x) => (
                  <li key={x.service}>
                    <Badge tone={stateTone[x.state]}>
                      {serviceLogo(x.label) && <Logo name={serviceLogo(x.label)!} className="size-3.5" />}
                      <span className="font-semibold text-[var(--fg)]">{x.label}</span> {stateLabel[x.state]}
                    </Badge>
                  </li>
                ))}
              </ul>
            </>
          )}
        </Card>
        <Card>
          <CardTitle icon={<Clock className="size-4" />}>Server</CardTitle>
          {s ? (
            <dl className="space-y-2 text-sm">
              <div className="flex justify-between gap-2"><dt className="text-[var(--muted)]">Uptime</dt><dd>{formatUptime(s.uptime_secs)}</dd></div>
              <div className="flex justify-between gap-2"><dt className="text-[var(--muted)]">Kernel</dt><dd className="truncate">{s.kernel}</dd></div>
              <div className="flex justify-between gap-2"><dt className="text-[var(--muted)]">Panel</dt><dd>{me.product} {me.version}</dd></div>
            </dl>
          ) : <Skeleton className="h-20" />}
        </Card>
      </div>
    </>
  );
}
