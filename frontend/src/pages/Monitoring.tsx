// Monitoring: server history charts and a table of every project's latest
// sample with its traffic over the last 24 hours.
import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { Activity, Server } from "lucide-react";
import { api, isApp, type MetricSeries, type MonitoringOverview, type ServerStats, type ServiceState, type Site } from "../lib/api";
import { Badge, Card, CardTitle, ErrorBox, Skeleton } from "../components/ui";
import { PageHeader } from "../components/Layout";
import { LineChart, RangePicker, type Range } from "../components/Chart";
import { formatBytes, formatUptime } from "../lib/utils";
import { ProjectsBandwidth, ServerBandwidth } from "../components/Bandwidth";

export const fmtPct = (v: number) => `${Math.round(v * 10) / 10}%`;
/** Bytes with one decimal below 10 units, so axis steps stay distinct. */
export const fmtBytes = (v: number) => {
  if (v < 1024) return `${Math.round(v)} B`;
  const u = ["KB", "MB", "GB", "TB"];
  let i = -1;
  while (v >= 1024 && i < u.length - 1) { v /= 1024; i++; }
  return `${v < 10 ? Math.round(v * 10) / 10 : Math.round(v)} ${u[i]}`;
};
export const fmtRate = (v: number) => `${fmtBytes(v)}/s`;
export const fmtPerMin = (v: number) => `${v >= 10 ? Math.round(v) : Math.round(v * 100) / 100}/min`;

function useSeries(path: string, range: Range) {
  return useQuery({ queryKey: ["metrics", path, range], queryFn: () => api.get<MetricSeries>(`${path}?range=${range}`), refetchInterval: range === "1h" ? 30_000 : 120_000 });
}

export function ServerCharts() {
  const [range, setRange] = useState<Range>("1h");
  const q = useSeries("/monitoring/server", range);
  const stats = useQuery({ queryKey: ["stats"], queryFn: () => api.get<ServerStats>("/server/stats"), refetchInterval: 5000 });
  const d = q.data;
  const s = stats.data;
  return (
    <Card>
      <CardTitle icon={<Server className="size-4" />} action={<RangePicker value={range} onChange={setRange} />}>Server</CardTitle>
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !d ? <Skeleton className="h-96" /> : (
        <div className="grid gap-6 lg:grid-cols-2">
          <LineChart testId="chart-cpu" title="CPU" ts={d.ts} step={d.step} yMax={100} format={fmtPct} series={[{ name: "CPU", values: d.cpu, slot: 1 }]} />
          <LineChart testId="chart-ram" title="RAM" ts={d.ts} step={d.step} bytes format={fmtBytes} series={[{ name: "RAM used", values: d.mem, slot: 2 }]}
            limit={s ? { value: s.mem_total, label: `Total ${formatBytes(s.mem_total)}` } : undefined} />
          <LineChart testId="chart-net" title="Network" ts={d.ts} step={d.step} bytes format={fmtRate}
            series={[{ name: "In", values: d.net_rx, slot: 1 }, { name: "Out", values: d.net_tx, slot: 2 }]} />
          <LineChart testId="chart-disk" title="Disk" ts={d.ts} step={d.step} bytes format={fmtBytes} series={[{ name: "Disk used", values: d.disk, slot: 3 }]}
            limit={s ? { value: s.disk_total, label: `Size ${formatBytes(s.disk_total)}` } : undefined} />
          <LineChart testId="chart-load" title="Load (1 min)" ts={d.ts} step={d.step} format={(v) => v.toFixed(2)} series={[{ name: "Load", values: d.load1, slot: 4 }]}
            limit={s ? { value: s.cpu_cores, label: `${s.cpu_cores} cores` } : undefined} />
          <ServerBandwidth />
        </div>
      )}
    </Card>
  );
}

const stateBadge = (st: ServiceState | null) => {
  if (!st) return null;
  const tone = st === "active" ? "green" : st === "failed" ? "red" : st === "activating" ? "amber" : "neutral";
  const label = st === "active" ? "Running" : st === "failed" ? "Down" : st === "activating" ? "Starting" : "Stopped";
  return <Badge tone={tone}>{label}</Badge>;
};

function SitesTable() {
  const q = useQuery({ queryKey: ["monitoring-sites"], queryFn: () => api.get<MonitoringOverview>("/monitoring/sites"), refetchInterval: 15_000 });
  return (
    <Card className="overflow-hidden">
      <CardTitle icon={<Activity className="size-4" />}>Projects</CardTitle>
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !q.data ? <Skeleton className="h-40" /> : q.data.sites.length === 0 ? (
        <p className="text-sm text-[var(--muted)]">No projects yet.</p>
      ) : (
        <div className="-mx-5 overflow-x-auto">
          <table className="w-full min-w-[720px] text-sm tabular-nums" data-testid="monitoring-sites">
            <thead className="text-left text-xs text-[var(--muted)]">
              <tr>
                <th className="px-5 py-2 font-medium">Project</th><th className="px-2 py-2 font-medium">Status</th>
                <th className="px-2 py-2 text-right font-medium">CPU</th><th className="px-2 py-2 text-right font-medium">RAM</th>
                <th className="px-2 py-2 text-right font-medium">Disk</th><th className="px-2 py-2 text-right font-medium">Requests 24h</th>
                <th className="px-2 py-2 text-right font-medium">5xx 24h</th><th className="px-2 py-2 text-right font-medium">Traffic 24h</th>
                <th className="px-5 py-2 text-right font-medium">Restarts</th>
              </tr>
            </thead>
            <tbody>
              {q.data.sites.map((s) => {
                const l = s.latest;
                return (
                  <tr key={s.name} className="border-t border-[var(--border)]">
                    <td className="px-5 py-2.5"><Link to="/projects/$name" params={{ name: s.name }} className="font-medium hover:underline">{s.name}</Link></td>
                    <td className="px-2 py-2.5">
                      <div className="flex items-center gap-2">
                        {isApp(s.kind) ? stateBadge(l?.app_state ?? null) ?? <Badge>Not deployed</Badge> : <Badge>Web</Badge>}
                        {l?.since && l.app_state === "active" && <span className="text-xs text-[var(--muted)]">up {formatUptime(Date.now() / 1000 - l.since)}</span>}
                      </div>
                    </td>
                    <td className="px-2 py-2.5 text-right">{l ? fmtPct(l.cpu) : "–"}</td>
                    <td className="px-2 py-2.5 text-right">{l ? formatBytes(l.memory_bytes) : "–"}</td>
                    <td className="px-2 py-2.5 text-right">{l?.disk_bytes != null ? formatBytes(l.disk_bytes) : "–"}</td>
                    <td className="px-2 py-2.5 text-right">{s.kind === "bot" ? "–" : s.requests_24h.toLocaleString()}</td>
                    <td className="px-2 py-2.5 text-right">{s.kind === "bot" ? "–" : s.errors_24h > 0 ? <span className="font-medium text-danger">{s.errors_24h.toLocaleString()}</span> : "0"}</td>
                    <td className="px-2 py-2.5 text-right">{s.kind === "bot" ? "–" : formatBytes(s.bytes_24h)}</td>
                    <td className="px-5 py-2.5 text-right">{l?.app_state ? l.restarts : "–"}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
          <p className="px-5 pt-3 text-xs text-[var(--muted)]">Sampled every {q.data.interval_secs} seconds. Telegram alerts go out when an app crashes or goes down, a system service fails, or the disk is 90% full.</p>
        </div>
      )}
    </Card>
  );
}

export function MonitoringPage() {
  return (
    <>
      <PageHeader title="Monitoring" subtitle="History of the last hour up to 30 days" />
      <div className="space-y-6">
        <ServerCharts />
        <ProjectsBandwidth />
        <SitesTable />
      </div>
    </>
  );
}

/** Per-project history, shown on the project's Resources tab. */
export function SiteCharts({ site }: { site: Site }) {
  const [range, setRange] = useState<Range>("1h");
  const q = useSeries(`/sites/${site.name}/metrics`, range);
  const d = q.data;
  const l = site.limits;
  const web = site.kind !== "bot";
  return (
    <Card className="lg:col-span-2">
      <CardTitle icon={<Activity className="size-4" />} action={<RangePicker value={range} onChange={setRange} />}>History</CardTitle>
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !d ? <Skeleton className="h-80" /> : (
        <div className="grid gap-6 lg:grid-cols-2" data-testid="site-charts">
          <LineChart testId="site-chart-cpu" title="CPU" ts={d.ts} step={d.step} format={fmtPct} series={[{ name: "CPU", values: d.cpu, slot: 1 }]}
            limit={isApp(site.kind) && l.cpu_percent > 0 ? { value: l.cpu_percent, label: `Limit ${l.cpu_percent}%` } : undefined} />
          <LineChart testId="site-chart-ram" title="RAM" ts={d.ts} step={d.step} bytes format={fmtBytes} series={[{ name: "RAM", values: d.mem, slot: 2 }]}
            limit={isApp(site.kind) && l.memory_mb > 0 ? { value: l.memory_mb * 1048576, label: `Limit ${formatBytes(l.memory_mb * 1048576)}` } : undefined} />
          {web && <LineChart testId="site-chart-requests" title="Requests" ts={d.ts} step={d.step} format={fmtPerMin}
            series={[{ name: "All", values: d.requests, slot: 1 }, { name: "5xx errors", values: d.errors, slot: 5 }]} />}
          {web && <LineChart testId="site-chart-bandwidth" title="Bandwidth out" ts={d.ts} step={d.step} bytes format={fmtRate} series={[{ name: "Sent", values: d.bandwidth, slot: 4 }]} />}
          <LineChart testId="site-chart-disk" title="Disk" ts={d.ts} step={d.step} bytes format={fmtBytes} series={[{ name: "Disk", values: d.disk, slot: 3 }]}
            limit={l.disk_mb > 0 ? { value: l.disk_mb * 1048576, label: `Quota ${formatBytes(l.disk_mb * 1048576)}` } : undefined} />
        </div>
      )}
    </Card>
  );
}
