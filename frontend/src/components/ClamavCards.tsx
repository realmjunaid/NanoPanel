import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ScanSearch, ShieldAlert, ShieldCheck } from "lucide-react";
import { api, type ClamavLastScan, type ClamavStatus, type Site, type SiteClamav } from "../lib/api";
import { Button, Card, CardTitle, ErrorBox, Field, Select, Skeleton, useToast } from "./ui";
import { formatTime, timeAgo } from "../lib/utils";

/** Intervals the panel accepts (hours); 0 is off. */
export const SCAN_HOURS: [number, string][] = [[0, "Off"], [6, "Every 6 hours"], [12, "Every 12 hours"], [24, "Every day"], [72, "Every 3 days"], [168, "Every week"]];
const hoursLabel = (h: number) => SCAN_HOURS.find((x) => x[0] === h)?.[1] ?? `Every ${h} hours`;

export function LastScanLine({ scan, scanning, showSite }: { scan: ClamavLastScan | null; scanning?: string[]; showSite?: boolean }) {
  return (
    <div className="space-y-1 text-sm" data-testid="clamav-last-scan">
      {!!scanning?.length && <p className="text-[var(--muted)]" role="status">Scanning {scanning.join(", ")}...</p>}
      {scan ? (
        <p className={scan.ok ? "text-ok" : "text-danger"} title={formatTime(scan.ts)}>
          {scan.ok ? <ShieldCheck className="mr-1 inline size-4" /> : <ShieldAlert className="mr-1 inline size-4" />}
          Last scan{showSite ? ` (${scan.target})` : ""}, {timeAgo(scan.ts)}: {scan.detail}
        </p>
      ) : <p className="text-[var(--muted)]">No scan yet.</p>}
    </div>
  );
}

/** Services page: scan one project now, and the interval for every project. */
export function ClamavScanPanel({ clam }: { clam: ClamavStatus }) {
  const qc = useQueryClient();
  const toast = useToast();
  const sites = useQuery({ queryKey: ["sites"], queryFn: () => api.get<Site[]>("/sites") });
  const [site, setSite] = useState("");
  const pick = site || sites.data?.[0]?.name || "";
  const scan = useMutation({
    mutationFn: () => api.post<{ message: string }>("/server/clamav/scan", { site: pick }),
    onSuccess: (r) => { toast("ok", r.message); qc.invalidateQueries({ queryKey: ["clamav"] }); },
    onError: (e) => toast("error", e instanceof Error ? e.message : "Could not start the scan."),
  });
  const auto = useMutation({
    mutationFn: (hours: number) => api.put<ClamavStatus>("/server/clamav/auto", { hours }),
    onSuccess: (r) => { qc.setQueryData(["clamav"], r); toast("ok", r.auto_hours ? `Every project is scanned ${hoursLabel(r.auto_hours).toLowerCase()}.` : "Automatic scans are off."); },
    onError: (e) => toast("error", e instanceof Error ? e.message : "Could not save."),
  });
  return (
    <div className="w-full space-y-3 border-t border-[var(--border)] pt-3" data-testid="clamav-scan">
      <div className="flex flex-wrap items-end gap-2">
        <div className="min-w-40 flex-1">
          <Field label="Scan a project now" htmlFor="clamav-site">
            <Select id="clamav-site" value={pick} onChange={(e) => setSite(e.target.value)} disabled={!sites.data?.length}>
              {sites.data?.map((s) => <option key={s.name} value={s.name}>{s.display_name || s.name}</option>)}
            </Select>
          </Field>
        </div>
        <Button variant="ghost" disabled={!pick || !clam.running} loading={scan.isPending} onClick={() => scan.mutate()}><ScanSearch className="size-4" /> Scan now</Button>
      </div>
      <Field label="Automatic scans" htmlFor="clamav-auto" help="For every project, unless a project sets its own in Settings. Only while ClamAV is on.">
        <Select id="clamav-auto" value={clam.auto_hours} onChange={(e) => auto.mutate(Number(e.target.value))} disabled={auto.isPending}>
          {SCAN_HOURS.map(([h, l]) => <option key={h} value={h}>{l}</option>)}
        </Select>
      </Field>
      <LastScanLine scan={clam.last_scan} scanning={clam.scanning} showSite />
    </div>
  );
}

/** Project Settings: scan this project now, and its own interval. */
export function ClamavProjectCard({ site }: { site: Site }) {
  const qc = useQueryClient();
  const toast = useToast();
  const key = ["site-clamav", site.name];
  const q = useQuery({ queryKey: key, queryFn: () => api.get<SiteClamav>(`/sites/${site.name}/clamav`), refetchInterval: (d) => (d.state.data?.scanning ? 4000 : false) });
  const scan = useMutation({
    mutationFn: () => api.post<{ message: string }>("/server/clamav/scan", { site: site.name }),
    onSuccess: (r) => { toast("ok", r.message); qc.invalidateQueries({ queryKey: key }); },
    onError: (e) => toast("error", e instanceof Error ? e.message : "Could not start the scan."),
  });
  const save = useMutation({
    mutationFn: (hours: number | null) => api.put<SiteClamav>(`/sites/${site.name}/clamav`, { hours }),
    onSuccess: (r) => { qc.setQueryData(key, r); toast("ok", "Scan schedule saved."); },
    onError: (e) => toast("error", e instanceof Error ? e.message : "Could not save."),
  });
  if (q.error) return <ErrorBox error={q.error} onRetry={() => q.refetch()} />;
  const d = q.data;
  return (
    <Card data-testid="clamav-project">
      <CardTitle icon={<ScanSearch className="size-4" />} action={d?.installed && <Button variant="ghost" disabled={!d.running || d.scanning} loading={scan.isPending || d.scanning} onClick={() => scan.mutate()}>Scan now</Button>}>Virus scan (ClamAV)</CardTitle>
      {!d ? <Skeleton className="h-16" /> : !d.installed ? (
        <p className="text-sm text-[var(--muted)]">Install ClamAV on the Services page to scan this project's files.</p>
      ) : (
        <div className="space-y-3">
          {!d.running && <p className="text-sm text-[var(--muted)]">ClamAV is off. Turn it on on the Services page to scan.</p>}
          <Field label="Automatic scans" htmlFor="clamav-project-auto" help={`The server setting is: ${hoursLabel(d.server_hours).toLowerCase()}.`}>
            <Select id="clamav-project-auto" value={d.auto_hours === null ? "server" : String(d.auto_hours)} disabled={save.isPending}
              onChange={(e) => save.mutate(e.target.value === "server" ? null : Number(e.target.value))}>
              <option value="server">Use the server setting</option>
              {SCAN_HOURS.map(([h, l]) => <option key={h} value={h}>{l}</option>)}
            </Select>
          </Field>
          <LastScanLine scan={d.last_scan} scanning={d.scanning ? [site.name] : []} />
        </div>
      )}
    </Card>
  );
}
