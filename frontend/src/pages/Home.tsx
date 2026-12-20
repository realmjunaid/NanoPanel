import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { Clock, Cpu, HardDrive, MemoryStick, ShieldAlert, Activity, Server, ArrowUpCircle } from "lucide-react";
import { api, type Me, type ServerStats, type ServicesResp, type ServiceState, type TrafficOverview, type UpdateView } from "../lib/api";
import { Card, CardTitle, Dot, ErrorBox, Meter, Skeleton } from "../components/ui";
import { PageHeader } from "../components/Layout";
import { Logo, OlsLogo, ServiceImg, hasServiceImg, serviceLogo } from "../components/KindIcon";
import { cn, formatBytes, formatQuota, formatTraffic, formatUptime, pct } from "../lib/utils";
import { METRIC, serviceColor } from "../lib/brand";

/** One cell of the KPI strip. */
function StatCard({ icon, label, value, sub, percent, color }: { icon: React.ReactNode; label: string; value: string; sub: string; percent?: number; color: string }) {
  return (
    <div className="flex min-w-0 flex-col gap-2.5 p-4 sm:p-5">
      <div className="flex items-center gap-2 text-[13px] text-[var(--muted)]">
        <span className="np-tint flex size-6 items-center justify-center rounded-[5px] [&>svg]:size-3.5" style={{ "--c": color } as React.CSSProperties}>{icon}</span>
        {label}
      </div>
      <div className="np-num text-[22px] font-semibold sm:text-[26px] leading-none tracking-[-0.02em]">{value}</div>
      {percent !== undefined ? <Meter value={percent} label={label} color={color} /> : <div className="h-1.5" aria-hidden />}
      <div className="np-num truncate text-xs text-[var(--muted)]">{sub}</div>
    </div>
  );
}

const stateColor: Record<ServiceState, string> = {
  active: "var(--ok)", failed: "var(--danger)", activating: "var(--warn)", inactive: "var(--muted)", not_installed: "var(--border)", unknown: "var(--muted)",
};
const stateLabel: Record<ServiceState, string> = {
  active: "Running", failed: "Failed", activating: "Starting", inactive: "Stopped", not_installed: "Not installed", unknown: "Unknown",
};

export function HomePage({ me }: { me: Me }) {
  const stats = useQuery({ queryKey: ["stats"], queryFn: () => api.get<ServerStats>("/server/stats"), refetchInterval: 5000 });
  const services = useQuery({ queryKey: ["services"], queryFn: () => api.get<ServicesResp>("/server/services"), refetchInterval: 15000 });
  const traffic = useQuery({ queryKey: ["traffic"], queryFn: () => api.get<TrafficOverview>("/traffic"), refetchInterval: 60000 });
  // the panel itself looks for a new release every 6 hours; this only reads the result
  const update = useQuery({ queryKey: ["update"], queryFn: () => api.get<UpdateView>("/update"), refetchInterval: 10 * 60_000 });
  const newer = update.data?.available;
  const tr = traffic.data;
  const used = tr ? tr.rx + tr.tx : 0;
  const resets = tr ? new Date(tr.period_end * 1000).toLocaleDateString(undefined, { day: "numeric", month: "short", timeZone: "UTC" }) : "";
  const s = stats.data;

  return (
    <>
      <PageHeader title="Home" subtitle={s ? `${s.hostname} · ${s.os}` : "Server overview"} />

      {!me.two_factor_enabled && (
        <Card className="mb-6 flex flex-col gap-3 border-warn/30 bg-warn/[0.06] sm:flex-row sm:items-center">
          <span className="np-tint flex size-9 shrink-0 items-center justify-center rounded-[var(--r-card)]" style={{ "--c": "var(--warn)" } as React.CSSProperties}><ShieldAlert className="size-4.5" /></span>
          <div className="flex-1">
            <p className="font-medium">Turn on two-factor sign-in</p>
            <p className="text-sm text-[var(--muted)]">Your panel is protected by a password only. Add an authenticator app.</p>
          </div>
          <Link to="/settings" className="inline-flex min-h-[var(--ctl-h)] items-center justify-center rounded-[var(--r-ctl)] bg-accent px-3.5 text-sm font-medium text-white transition-colors hover:bg-[color-mix(in_srgb,var(--accent)_88%,black)]">
            Set up 2FA
          </Link>
        </Card>
      )}

      {stats.error ? (
        <ErrorBox error={stats.error} onRetry={() => stats.refetch()} />
      ) : !s ? (
        <Skeleton className="h-[132px]" />
      ) : (
        <Card className="grid grid-cols-2 gap-px overflow-hidden bg-[var(--border)] !p-0 lg:grid-cols-4 [&>*]:bg-[var(--card)]" data-testid="stats">
          <StatCard color={METRIC.cpu} icon={<Cpu />} label="CPU" value={`${s.cpu_percent.toFixed(1)}%`} percent={s.cpu_percent} sub={`${s.cpu_cores} cores`} />
          <StatCard color={METRIC.memory} icon={<MemoryStick />} label="Memory" value={`${pct(s.mem_used, s.mem_total)}%`} percent={pct(s.mem_used, s.mem_total)}
            sub={`${formatBytes(s.mem_used)} of ${formatBytes(s.mem_total)}${s.swap_total ? ` · swap ${formatBytes(s.swap_used)}` : " · no swap"}`} />
          <StatCard color={METRIC.disk} icon={<HardDrive />} label="Disk" value={`${pct(s.disk_used, s.disk_total)}%`} percent={pct(s.disk_used, s.disk_total)}
            sub={`${formatBytes(s.disk_used)} of ${formatBytes(s.disk_total)}`} />
          <Link to="/monitoring" className="block min-w-0 transition-colors duration-150 hover:!bg-[var(--hover)] focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-[var(--accent)]" data-testid="stat-bandwidth">
            <StatCard color={METRIC.network} icon={<Activity />} label="Bandwidth this month" value={tr ? formatTraffic(used) : "…"}
              percent={tr && tr.plan.quota_gb ? Math.min(100, (used / (tr.plan.quota_gb * 1e9)) * 100) : undefined}
              sub={!tr ? "" : tr.plan.quota_gb ? `of ${formatQuota(tr.plan.quota_gb)} · resets ${resets}` : `in ${formatTraffic(tr.rx)} · out ${formatTraffic(tr.tx)} · resets ${resets}`} />
          </Link>
        </Card>
      )}

      <div className="mt-6 grid grid-cols-1 gap-4 lg:grid-cols-3">
        <Card className="lg:col-span-2">
          <CardTitle icon={<Server className="size-4" />}>Services</CardTitle>
          {services.error ? (
            <ErrorBox error={services.error} onRetry={() => services.refetch()} />
          ) : !services.data ? (
            <div className="grid grid-cols-2 gap-2 sm:grid-cols-3 xl:grid-cols-4">{[0, 1, 2, 3].map((i) => <Skeleton key={i} className="h-12" />)}</div>
          ) : (
            <>
              {!services.data.agent_ok && (
                <div className="mb-3">
                  <ErrorBox error={{ message: "The root agent is not running.", hint: "Run: sudo systemctl restart nanopanel-agent" }} />
                </div>
              )}
              <ul className="np-stagger grid grid-cols-2 gap-2 sm:grid-cols-3 xl:grid-cols-4" data-testid="services">
                {services.data.services.map((x, i) => {
                  const logo = serviceLogo(x.label);
                  const c = serviceColor(x.label);
                  return (
                    <li key={x.service} style={{ "--i": i } as React.CSSProperties}>
                      <Link to="/services" className={cn("flex items-center gap-2.5 rounded-[var(--r-card)] border border-[var(--border)] px-2.5 py-2 transition-[border-color,transform] duration-150 hover:-translate-y-px hover:border-[color-mix(in_srgb,var(--c)_45%,var(--border))]", x.state === "not_installed" && "opacity-70")}
                        style={{ "--c": c } as React.CSSProperties}>
                        <span className="np-tint flex size-7 shrink-0 items-center justify-center rounded-[6px] text-[11px] font-bold">
                          {logo ? <Logo name={logo} className="size-4" /> : x.service === "open_lite_speed" ? <OlsLogo className="size-4" /> : hasServiceImg(x.service) ? <ServiceImg service={x.service} /> : x.label.slice(0, 1)}
                        </span>
                        <span className="min-w-0">
                          <span className="block truncate text-[13px] font-medium">{x.label}</span>
                          <span className="flex items-center gap-1.5 text-[11px] text-[var(--muted)]"><Dot color={stateColor[x.state]} live={x.state === "active"} />{stateLabel[x.state]}</span>
                        </span>
                      </Link>
                    </li>
                  );
                })}
              </ul>
            </>
          )}
        </Card>
        <Card>
          <CardTitle icon={<Clock className="size-4" />}>Server</CardTitle>
          {s ? (
            <dl className="divide-y divide-[var(--border)] text-sm">
              <div className="flex justify-between gap-3 py-2 first:pt-0"><dt className="text-[var(--muted)]">Uptime</dt><dd className="np-num">{formatUptime(s.uptime_secs)}</dd></div>
              <div className="flex justify-between gap-3 py-2"><dt className="text-[var(--muted)]">Kernel</dt><dd className="truncate font-mono text-xs leading-5">{s.kernel}</dd></div>
              <div className="flex items-center justify-between gap-3 py-2 last:pb-0">
                <dt className="text-[var(--muted)]">Panel</dt>
                <dd className="flex flex-wrap items-center justify-end gap-2">
                  <span className="np-num">{me.product} {me.version}</span>
                  {newer && (
                    <Link to="/settings" hash="settings-update" data-testid="update-available" title={`NanoPanel ${newer.version} is out. Open Settings to update.`}
                      className="inline-flex items-center gap-1 rounded-[5px] bg-warn/[0.12] px-2 py-0.5 text-xs font-medium text-warn transition-colors hover:bg-warn/[0.2] focus-visible:outline-2 focus-visible:outline-[var(--accent)] max-md:min-h-[var(--ctl-h)]">
                      <ArrowUpCircle className="size-3.5" />Update available
                    </Link>
                  )}
                </dd>
              </div>
            </dl>
          ) : <Skeleton className="h-20" />}
        </Card>
      </div>
    </>
  );
}
