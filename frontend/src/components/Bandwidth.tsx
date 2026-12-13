// Bandwidth: this billing month's traffic for the server (Monitoring) and a
// project (its Resources tab), the server quota and a project's monthly limit.
import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { ArrowDownUp, Gauge, Pencil } from "lucide-react";
import { api, type BandwidthLimit, type BandwidthPlan, type ProjectBandwidth, type TrafficDay, type TrafficOverview } from "../lib/api";
import { Badge, Button, Card, CardTitle, Dialog, ErrorBox, Field, Input, Meter, Select, Skeleton, Toggle, useToast } from "./ui";
import { formatQuota, formatTraffic } from "../lib/utils";

const day = (ts: number) => new Date(ts * 1000).toLocaleDateString(undefined, { day: "numeric", month: "short", timeZone: "UTC" });

/** One bar per day of the billing month: sent on top of received. */
export function DailyBars({ daily, testId, sentOnly }: { daily: TrafficDay[]; testId?: string; sentOnly?: boolean }) {
  const max = Math.max(1, ...daily.map((d) => (sentOnly ? d.tx : d.rx + d.tx)));
  const n = Math.max(daily.length, 1);
  const empty = daily.every((d) => (sentOnly ? d.tx : d.rx + d.tx) === 0);
  return (
    <div data-testid={testId} className="relative">
      {empty && <p className="absolute inset-0 flex items-center justify-center text-xs text-[var(--muted)]">No traffic yet this month</p>}
      <svg viewBox={`0 0 ${n * 10} 60`} preserveAspectRatio="none" className="h-24 w-full" role="img" aria-label="Traffic per day">
        {daily.map((d, i) => {
          const rx = sentOnly ? 0 : (d.rx / max) * 58;
          const tx = (d.tx / max) * 58;
          return (
            <g key={d.ts}>
              <title>{`${day(d.ts)}: ${sentOnly ? `sent ${formatTraffic(d.tx)}` : `in ${formatTraffic(d.rx)}, out ${formatTraffic(d.tx)}`}`}</title>
              {rx > 0 && <rect x={i * 10 + 1.5} y={60 - rx} width={7} height={rx} rx={1} style={{ fill: "var(--series-1)" }} opacity={0.45} />}
              {tx > 0 && <rect x={i * 10 + 1.5} y={60 - rx - tx} width={7} height={tx} rx={1} style={{ fill: "var(--series-2)" }} />}
            </g>
          );
        })}
      </svg>
      {daily.length > 0 && (
        <div className="mt-1 flex justify-between text-[11px] text-[var(--muted)]">
          <span>{day(daily[0].ts)}</span>
          <span>{day(daily[daily.length - 1].ts)}</span>
        </div>
      )}
    </div>
  );
}

function PlanDialog({ open, onClose, plan }: { open: boolean; onClose: () => void; plan: BandwidthPlan }) {
  const qc = useQueryClient();
  const toast = useToast();
  const [tb, setTb] = useState(plan.quota_gb ? String(plan.quota_gb / 1000) : "");
  const [reset, setReset] = useState(String(plan.reset_day));
  useEffect(() => {
    if (open) {
      setTb(plan.quota_gb ? String(plan.quota_gb / 1000) : "");
      setReset(String(plan.reset_day));
    }
  }, [open, plan]);
  const m = useMutation({
    mutationFn: () => api.put<BandwidthPlan>("/settings/bandwidth", { quota_gb: Math.round((Number(tb) || 0) * 1000), reset_day: Number(reset) }),
    onSuccess: () => { qc.invalidateQueries({ queryKey: ["traffic"] }); toast("ok", "Saved."); onClose(); },
  });
  return (
    <Dialog open={open} onClose={onClose} title="Server bandwidth">
      <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); m.mutate(); }}>
        <p className="text-sm text-[var(--muted)]">VPS providers do not tell the server its monthly bandwidth, so enter it from your provider's plan page. Leave it empty if your plan has none.</p>
        <Field label="Monthly bandwidth (TB)" htmlFor="bw-quota" help="For example 1, 4 or 16. 1 TB = 1000 GB.">
          <Input id="bw-quota" inputMode="decimal" value={tb} onChange={(e) => setTb(e.target.value.replace(/[^0-9.]/g, ""))} placeholder="No limit" />
        </Field>
        <Field label="Count starts again on day" htmlFor="bw-reset" help="The day of the month your provider resets the count. Project limits use the same month.">
          <Select id="bw-reset" value={reset} onChange={(e) => setReset(e.target.value)}>
            {Array.from({ length: 28 }, (_, i) => i + 1).map((d) => <option key={d} value={d}>{d}</option>)}
          </Select>
        </Field>
        {m.error && <ErrorBox error={m.error} />}
        <div className="flex justify-end gap-2">
          <Button type="button" variant="ghost" onClick={onClose}>Cancel</Button>
          <Button type="submit" loading={m.isPending} data-testid="save-bandwidth-plan">Save</Button>
        </div>
      </form>
    </Dialog>
  );
}

/** Server: this month's total, quota, port speed and daily bars. */
export function ServerBandwidth() {
  const q = useQuery({ queryKey: ["traffic"], queryFn: () => api.get<TrafficOverview>("/traffic"), refetchInterval: 60_000 });
  const [edit, setEdit] = useState(false);
  const d = q.data;
  const used = d ? d.rx + d.tx : 0;
  const pct = d && d.plan.quota_gb ? Math.min(100, (used / (d.plan.quota_gb * 1e9)) * 100) : null;
  return (
    <div data-testid="server-bandwidth">
      <div className="mb-2 flex items-center justify-between gap-2">
        <p className="text-[13px] font-medium">Bandwidth this month</p>
        <Button variant="ghost" size="sm" onClick={() => setEdit(true)} disabled={!d} aria-label="Set the server's monthly bandwidth"><Pencil className="size-3.5" /> Quota</Button>
      </div>
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !d ? <Skeleton className="h-36" /> : (
        <>
          <div className="flex flex-wrap items-baseline gap-x-2">
            <span className="np-num text-2xl font-semibold tracking-[-0.02em]" data-testid="bandwidth-used">{formatTraffic(used)}</span>
            <span className="text-sm text-[var(--muted)]">{d.plan.quota_gb ? `of ${formatQuota(d.plan.quota_gb)}` : "no quota set"}</span>
          </div>
          {pct !== null && <div className="mt-2"><Meter value={pct} label="Bandwidth used" /></div>}
          <p className="np-num mt-2 text-xs text-[var(--muted)]">
            In {formatTraffic(d.rx)} · out {formatTraffic(d.tx)} · today {formatTraffic(d.today_rx + d.today_tx)} · resets {day(d.period_end)}
            {d.port_mbps ? ` · port ${d.port_mbps >= 1000 ? `${d.port_mbps / 1000} Gbit/s` : `${d.port_mbps} Mbit/s`}` : ""}
          </p>
          <div className="mt-3"><DailyBars daily={d.daily} testId="bandwidth-days" /></div>
          <PlanDialog open={edit} onClose={() => setEdit(false)} plan={d.plan} />
        </>
      )}
    </div>
  );
}

/** Monitoring: every project's traffic this month, with its limit. */
export function ProjectsBandwidth() {
  const q = useQuery({ queryKey: ["traffic"], queryFn: () => api.get<TrafficOverview>("/traffic"), refetchInterval: 60_000 });
  const d = q.data;
  return (
    <Card className="overflow-hidden">
      <CardTitle icon={<ArrowDownUp className="size-4" />}>Bandwidth by project this month</CardTitle>
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !d ? <Skeleton className="h-32" /> : d.projects.length === 0 ? (
        <p className="text-sm text-[var(--muted)]">No projects yet.</p>
      ) : (
        <ul className="space-y-3" data-testid="bandwidth-projects">
          {d.projects.map((p) => {
            const pct = p.limit_gb ? Math.min(100, (p.sent / (p.limit_gb * 1e9)) * 100) : null;
            return (
              <li key={`${p.kind}-${p.name}`} className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-3 gap-y-1">
                <span className="flex min-w-0 items-center gap-2">
                  {p.kind === "container"
                    ? <Link to="/containers/$name" params={{ name: p.name }} className="truncate text-sm font-medium hover:underline">{p.name}</Link>
                    : <Link to="/projects/$name" params={{ name: p.name }} className="truncate text-sm font-medium hover:underline">{p.name}</Link>}
                  {p.paused && <Badge tone="red">Paused</Badge>}
                </span>
                <span className="np-num text-sm">{formatTraffic(p.sent)}{p.limit_gb ? <span className="text-[var(--muted)]"> / {formatQuota(p.limit_gb)}</span> : null}</span>
                {pct !== null && <div className="col-span-2"><Meter value={pct} label={`${p.name} bandwidth`} /></div>}
              </li>
            );
          })}
        </ul>
      )}
      <p className="pt-3 text-xs text-[var(--muted)]">A project's bandwidth is what it sends: pages and files to visitors, plus its own outgoing traffic (bots, API calls, downloads).</p>
    </Card>
  );
}

const STEPS = [0, 10, 25, 50, 100, 250, 500, 1000, 2000, 5000];

/** A project's bandwidth this month and its monthly limit. */
export function ProjectBandwidthCard({ name, container }: { name: string; container?: boolean }) {
  const base = container ? `/containers/${name}/bandwidth` : `/sites/${name}/bandwidth`;
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["bandwidth", base], queryFn: () => api.get<ProjectBandwidth>(base), refetchInterval: 60_000 });
  const [gb, setGb] = useState("0");
  const [custom, setCustom] = useState("");
  const [stop, setStop] = useState(false);
  const d = q.data;
  useEffect(() => {
    if (!d) return;
    const g = d.limit.monthly_gb;
    setGb(STEPS.includes(g) ? String(g) : "custom");
    setCustom(STEPS.includes(g) ? "" : String(g));
    setStop(d.limit.stop);
  }, [d]);
  const limitGb = gb === "custom" ? Math.round(Number(custom) || 0) : Number(gb);
  const m = useMutation({
    mutationFn: (l: BandwidthLimit) => api.put<ProjectBandwidth>(base, l),
    onSuccess: (r) => {
      qc.setQueryData(["bandwidth", base], r);
      qc.invalidateQueries({ queryKey: ["traffic"] });
      toast("ok", r.paused ? "Saved. The project is paused: it already used this limit." : "Saved.");
    },
  });
  const pct = d && d.limit.monthly_gb ? Math.min(100, (d.sent / (d.limit.monthly_gb * 1e9)) * 100) : null;
  return (
    <Card data-testid="project-bandwidth">
      <CardTitle icon={<Gauge className="size-4" />} action={d?.paused ? <Badge tone="red">Paused: limit reached</Badge> : undefined}>Bandwidth</CardTitle>
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !d ? <Skeleton className="h-40" /> : (
        <div className="space-y-4">
          <div>
            <div className="flex flex-wrap items-baseline gap-x-2">
              <span className="np-num text-2xl font-semibold tracking-[-0.02em]" data-testid="project-bandwidth-used">{formatTraffic(d.sent)}</span>
              <span className="text-sm text-[var(--muted)]">{d.limit.monthly_gb ? `of ${formatQuota(d.limit.monthly_gb)} this month` : "sent this month"}</span>
            </div>
            {pct !== null && <div className="mt-2"><Meter value={pct} label="Bandwidth used" /></div>}
            <p className="mt-1 text-xs text-[var(--muted)]">{day(d.period_start)} to {day(d.period_end - 86400)}. Pages and files sent to visitors, plus the project's own outgoing traffic.</p>
          </div>
          <DailyBars daily={d.daily} sentOnly testId="project-bandwidth-days" />
          <form className="space-y-3 border-t border-[var(--border)] pt-4" onSubmit={(e) => { e.preventDefault(); m.mutate({ monthly_gb: limitGb, stop: limitGb > 0 && stop }); }}>
            <Field label="Monthly limit" htmlFor={`bw-limit-${name}`} help="Telegram alerts at 80% and 100%.">
              <div className="flex gap-2">
                <Select id={`bw-limit-${name}`} value={gb} onChange={(e) => setGb(e.target.value)} data-testid="bandwidth-limit">
                  {STEPS.map((s) => <option key={s} value={s}>{s === 0 ? "No limit" : formatQuota(s)}</option>)}
                  <option value="custom">Custom…</option>
                </Select>
                {gb === "custom" && <Input aria-label="Limit in GB" inputMode="numeric" value={custom} onChange={(e) => setCustom(e.target.value.replace(/\D/g, ""))} placeholder="GB" className="w-28" />}
              </div>
            </Field>
            {limitGb > 0 && (
              <Toggle id={`bw-stop-${name}`} checked={stop} onChange={setStop}
                label={container ? "Stop the project when the limit is reached (until next month)" : "Pause the project when the limit is reached (visitors see a 'limit reached' page until next month)"} />
            )}
            {m.error && <ErrorBox error={m.error} />}
            <div className="flex justify-end"><Button type="submit" loading={m.isPending} data-testid="save-bandwidth-limit">Save limit</Button></div>
          </form>
        </div>
      )}
    </Card>
  );
}
