// Resources tab: presets, custom limits, live usage next to each limit.
import { useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Cpu, Gauge, HardDrive, Info, MemoryStick, RefreshCw, Workflow } from "lucide-react";
import { api, isApp, type LimitsView, type Preset, type ResourceLimits, type ResourceUsage, type Site } from "../lib/api";
import { Badge, Button, Card, CardTitle, ErrorBox, Field, Input, Meter, Skeleton, useToast } from "../components/ui";
import { cn, formatBytes, timeAgo } from "../lib/utils";
import { SiteCharts } from "./Monitoring";
import { ProjectBandwidthCard } from "../components/Bandwidth";

const PRESET_LABEL: Record<Preset, string> = { tiny: "Tiny", small: "Small", medium: "Medium", large: "Large", unlimited: "Unlimited", custom: "Custom" };

function describe(l: ResourceLimits) {
  if (l.preset === "unlimited") return "No limits";
  return `${l.memory_mb >= 1024 ? `${l.memory_mb / 1024} GB` : `${l.memory_mb} MB`} RAM · ${l.cpu_percent}% CPU`;
}

function UsageRow({ icon, label, used, limit, text }: { icon: React.ReactNode; label: string; used: number; limit: number; text: string }) {
  const pct = limit > 0 ? (used / limit) * 100 : 0;
  return (
    <div className="space-y-1.5">
      <div className="flex items-center gap-2 text-sm">
        {icon}<span className="font-medium">{label}</span>
        <span className="ml-auto text-[var(--muted)]">{text}</span>
      </div>
      <Meter value={limit > 0 ? pct : 0} label={label} />
    </div>
  );
}

function Usage({ site }: { site: Site }) {
  const disk = useRef(false);
  const [measuring, setMeasuring] = useState(false);
  const q = useQuery({
    queryKey: ["usage", site.name],
    queryFn: () => {
      const once = disk.current;
      disk.current = false;
      return api.get<ResourceUsage>(`/sites/${site.name}/usage${once ? "?refresh_disk=true" : ""}`);
    },
    refetchInterval: 5000,
  });
  const l = site.limits;
  const u = q.data;
  const mb = (n: number) => (n === 0 ? "no limit" : n >= 1024 ? `${n / 1024} GB` : `${n} MB`);
  return (
    <Card>
      <CardTitle icon={<Gauge className="size-4" />} action={<Button variant="ghost" aria-label="Measure disk again" onClick={async () => { disk.current = true; setMeasuring(true); try { await q.refetch(); } finally { setMeasuring(false); } }} loading={measuring}><RefreshCw className="size-4" /></Button>}>
        Live usage
      </CardTitle>
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !u ? <Skeleton className="h-40" /> : (
        <div className="space-y-4" data-testid="usage">
          <UsageRow icon={<MemoryStick className="size-4" />} label="RAM" used={u.memory_bytes / 1048576} limit={l.memory_mb}
            text={`${formatBytes(u.memory_bytes)} of ${mb(l.memory_mb)}${site.php ? " per PHP process" : ""}`} />
          <UsageRow icon={<Cpu className="size-4" />} label="CPU" used={u.cpu_percent} limit={l.cpu_percent}
            text={`${u.cpu_percent}% of ${l.cpu_percent === 0 ? "no limit" : `${l.cpu_percent}%`}`} />
          <UsageRow icon={<Workflow className="size-4" />} label="Processes" used={u.tasks} limit={l.tasks}
            text={`${u.tasks} of ${l.tasks === 0 ? "no limit" : l.tasks}`} />
          <UsageRow icon={<HardDrive className="size-4" />} label="Disk" used={(u.disk_bytes ?? 0) / 1048576} limit={l.disk_mb}
            text={`${formatBytes(u.disk_bytes ?? 0)} of ${l.disk_mb === 0 ? "no quota" : mb(l.disk_mb)}`} />
          <p className="text-xs text-[var(--muted)]">
            {u.source === "cgroup" ? "Measured from the app's systemd cgroup." : "Sum over the processes of this project's Linux user."}
            {u.disk_checked_at ? ` Disk measured ${timeAgo(u.disk_checked_at)}.` : ""}
          </p>
          {(u.oom_kills > 0 || u.cpu_throttled_usec > 0) && (
            <div className="flex flex-wrap gap-2">
              {u.oom_kills > 0 && <Badge tone="red">OOM killed {u.oom_kills}×</Badge>}
              {u.cpu_throttled_usec > 0 && <Badge tone="amber">CPU throttled {(u.cpu_throttled_usec / 1e6).toFixed(1)} s</Badge>}
            </div>
          )}
        </div>
      )}
    </Card>
  );
}

export function Resources({ site }: { site: Site }) {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["limits", site.name], queryFn: () => api.get<LimitsView>(`/sites/${site.name}/limits`) });
  const [draft, setDraft] = useState<ResourceLimits | null>(null);
  const cur = draft ?? q.data?.limits;
  const save = useMutation({
    mutationFn: (l: ResourceLimits) => api.put<Site>(`/sites/${site.name}/limits`, l),
    onSuccess: (s) => { qc.setQueryData(["site", site.name], s); setDraft(null); q.refetch(); toast("ok", "Limits saved and applied."); },
  });
  const set = (k: keyof ResourceLimits, v: string) => cur && setDraft({ ...cur, preset: "custom", [k]: Number(v) || 0 });
  const app = isApp(site.kind);
  return (
    <div className="grid gap-6 lg:grid-cols-2">
      <SiteCharts site={site} />
      <Usage site={site} />
      <ProjectBandwidthCard name={site.name} />
      <Card>
        <CardTitle>Limits</CardTitle>
        {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !q.data || !cur ? <Skeleton className="h-64" /> : (
          <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); save.mutate(cur); }}>
            <div className="grid grid-cols-2 gap-2 sm:grid-cols-3" role="radiogroup" aria-label="Preset">
              {q.data.presets.map((p) => (
                <button key={p.preset} type="button" role="radio" aria-checked={cur.preset === p.preset} onClick={() => setDraft({ ...p, build_memory_mb: cur.build_memory_mb, build_cpu_percent: cur.build_cpu_percent, build_timeout_secs: cur.build_timeout_secs })}
                  className={cn("rounded-[var(--r-ctl)] border p-3 text-left text-sm transition", cur.preset === p.preset ? "border-accent ring-2 ring-accent/20" : "border-[var(--border)] hover:border-accent/40")}>
                  <p className="font-medium">{PRESET_LABEL[p.preset]}{p.preset === q.data!.defaults.preset ? " (default)" : ""}</p>
                  <p className="text-xs text-[var(--muted)]">{describe(p)}</p>
                </button>
              ))}
              <div className={cn("rounded-[var(--r-ctl)] border p-3 text-sm", cur.preset === "custom" ? "border-accent ring-2 ring-accent/20" : "border-dashed border-[var(--border)]")}>
                <p className="font-medium">Custom</p><p className="text-xs text-[var(--muted)]">Edit any value below</p>
              </div>
            </div>
            <div className="grid gap-3 sm:grid-cols-2">
              <Field label={site.php ? "RAM per PHP process (MB)" : "RAM (MB)"} htmlFor="l-mem" help="0 = no limit. Soft limit is 90%.">
                <Input id="l-mem" type="number" min={0} value={cur.memory_mb} onChange={(e) => set("memory_mb", e.target.value)} />
              </Field>
              <Field label="CPU (%)" htmlFor="l-cpu" help="100 = one core. 0 = no limit.">
                <Input id="l-cpu" type="number" min={0} value={cur.cpu_percent} onChange={(e) => set("cpu_percent", e.target.value)} />
              </Field>
              <Field label={site.php ? "PHP processes" : "Processes"} htmlFor="l-tasks" help="0 = no limit.">
                <Input id="l-tasks" type="number" min={0} value={cur.tasks} onChange={(e) => set("tasks", e.target.value)} />
              </Field>
              <Field label="Disk quota (MB)" htmlFor="l-disk" help="Alert at 80% and 100%. 0 = none.">
                <Input id="l-disk" type="number" min={0} value={cur.disk_mb} onChange={(e) => set("disk_mb", e.target.value)} />
              </Field>
              {app && (
                <>
                  <Field label="Open files" htmlFor="l-nofile" help="Applies after a restart.">
                    <Input id="l-nofile" type="number" min={256} value={cur.nofile} onChange={(e) => set("nofile", e.target.value)} />
                  </Field>
                  <Field label="Disk priority" htmlFor="l-io" help="1-10000, normal is 100.">
                    <Input id="l-io" type="number" min={1} value={cur.io_weight} onChange={(e) => set("io_weight", e.target.value)} />
                  </Field>
                </>
              )}
            </div>
            {app && (
              <fieldset className="space-y-3 rounded-[var(--r-ctl)] border border-[var(--border)] p-3">
                <legend className="px-1 text-sm font-medium">Build steps (install, build)</legend>
                <div className="grid gap-3 sm:grid-cols-3">
                  <Field label="Build RAM (MB)" htmlFor="l-bmem"><Input id="l-bmem" type="number" value={cur.build_memory_mb} onChange={(e) => set("build_memory_mb", e.target.value)} /></Field>
                  <Field label="Build CPU (%)" htmlFor="l-bcpu"><Input id="l-bcpu" type="number" value={cur.build_cpu_percent} onChange={(e) => set("build_cpu_percent", e.target.value)} /></Field>
                  <Field label="Build timeout (s)" htmlFor="l-btime"><Input id="l-btime" type="number" value={cur.build_timeout_secs} onChange={(e) => set("build_timeout_secs", e.target.value)} /></Field>
                </div>
              </fieldset>
            )}
            {app ? (
              <p className="text-xs text-[var(--muted)]" data-testid="capacity">
                Server RAM {q.data.capacity.ram_total_mb} MB: {q.data.capacity.reserve_mb} MB kept for the system, {q.data.capacity.other_apps_mb} MB given to other apps,
                up to {q.data.capacity.available_mb} MB for this one. CPU: {q.data.capacity.cpu_cores} cores.
              </p>
            ) : (
              <div className="flex gap-2 rounded-[var(--r-ctl)] bg-[var(--hover)] p-3 text-xs">
                <Info className="size-4 shrink-0" />
                <span>{site.php
                  ? "PHP sites share one OpenLiteSpeed server, so limits apply per PHP process (RAM) and to the number of PHP processes, not as one total. CPU is shown but not capped."
                  : "Static files are served by Nginx: only the disk quota applies."}</span>
              </div>
            )}
            {app && cur.cpu_percent + q.data.capacity.other_apps_cpu_percent > q.data.capacity.cpu_cores * 100 && (
              <p className="text-xs text-warn">CPU limits of all apps add up to more than the server has. That is allowed, but they will share.</p>
            )}
            {save.error && <ErrorBox error={save.error} />}
            <div className="flex gap-2">
              <Button type="submit" loading={save.isPending} disabled={!draft}>Save and apply</Button>
              {draft && <Button type="button" variant="ghost" onClick={() => setDraft(null)}>Cancel</Button>}
            </div>
          </form>
        )}
      </Card>
    </div>
  );
}
