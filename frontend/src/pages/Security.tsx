import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { History, Laptop, Smartphone } from "lucide-react";
import { api, type AuditRow, type Session } from "../lib/api";
import { Badge, Button, Card, CardTitle, EmptyState, ErrorBox, Skeleton, useToast } from "../components/ui";
import { PageHeader } from "../components/Layout";
import { formatTime, timeAgo } from "../lib/utils";
import { AlertsCard, BruteForceCard, FirewallCard, SecurityOverview, SshCard, WafCard, WebShieldCard } from "../components/SecurityCards";

function deviceName(ua: string) {
  const os = /Android/.test(ua) ? "Android" : /iPhone|iPad/.test(ua) ? "iOS" : /Windows/.test(ua) ? "Windows" : /Mac OS/.test(ua) ? "macOS" : /Linux/.test(ua) ? "Linux" : "Unknown device";
  const br = /Edg\//.test(ua) ? "Edge" : /Chrome\//.test(ua) ? "Chrome" : /Firefox\//.test(ua) ? "Firefox" : /Safari\//.test(ua) ? "Safari" : "";
  return br ? `${br} on ${os}` : os;
}

function Sessions() {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["sessions"], queryFn: () => api.get<Session[]>("/auth/sessions") });
  const revoke = useMutation({
    mutationFn: (id: string) => api.del(`/auth/sessions/${id}`),
    onSuccess: () => { toast("ok", "Session signed out."); qc.invalidateQueries({ queryKey: ["sessions"] }); },
    onError: (e: Error) => toast("error", e.message),
  });
  return (
    <Card>
      <CardTitle icon={<Laptop className="size-4" />}>Active sessions</CardTitle>
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !q.data ? <Skeleton className="h-24" /> : (
        <ul className="divide-y divide-[var(--border)]" data-testid="sessions">
          {q.data.map((s) => {
            const mobile = /Mobile|Android|iPhone/.test(s.user_agent);
            return (
              <li key={s.id} className="flex items-center gap-3 py-3">
                {mobile ? <Smartphone className="size-5 text-[var(--muted)]" /> : <Laptop className="size-5 text-[var(--muted)]" />}
                <div className="min-w-0 flex-1">
                  <p className="flex items-center gap-2 text-sm font-medium">
                    {deviceName(s.user_agent)} {s.current && <Badge tone="green">This device</Badge>}
                  </p>
                  <p className="text-xs text-[var(--muted)]">{s.ip} · active {timeAgo(s.last_seen_at)}</p>
                </div>
                {!s.current && (
                  <Button variant="secondary" loading={revoke.isPending && revoke.variables === s.id} onClick={() => revoke.mutate(s.id)}>
                    Sign out
                  </Button>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </Card>
  );
}

const FILTERS = [
  { v: "", label: "All" },
  { v: "auth.", label: "Sign-in" },
  { v: "settings.", label: "Settings" },
  { v: "security.", label: "Security" },
  { v: "session.", label: "Sessions" },
];

function AuditLog() {
  const [filter, setFilter] = useState("");
  const q = useQuery({
    queryKey: ["audit", filter],
    queryFn: () => api.get<AuditRow[]>(`/audit?limit=100${filter ? `&action=${encodeURIComponent(filter)}` : ""}`),
  });
  return (
    <Card>
      <CardTitle icon={<History className="size-4" />}>Audit log</CardTitle>
      <div className="mb-3 inline-flex gap-0.5 rounded-[var(--r-ctl)] bg-[var(--hover)] p-0.5 flex-wrap" role="tablist">
        {FILTERS.map((f) => (
          <button
            key={f.v}
            role="tab"
            aria-selected={filter === f.v}
            onClick={() => setFilter(f.v)}
            className={filter === f.v ? "min-h-8 rounded-[5px] px-3 text-[13px] font-medium transition-[background-color,color,box-shadow] bg-[var(--card)] text-[var(--fg)] shadow-[0_1px_2px_rgb(0_0_0/0.08)]" : "min-h-8 rounded-[5px] px-3 text-[13px] font-medium transition-[background-color,color,box-shadow] text-[var(--muted)] hover:text-[var(--fg)]"}
          >
            {f.label}
          </button>
        ))}
      </div>
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !q.data ? <Skeleton className="h-40" /> : q.data.length === 0 ? (
        <EmptyState icon={<History className="size-8" />} title="No events yet" />
      ) : (
        <ul className="divide-y divide-[var(--border)]" data-testid="audit">
          {q.data.map((r) => (
            <li key={r.id} className="flex flex-col gap-1 py-3 sm:flex-row sm:items-center sm:gap-3">
              <Badge tone={r.ok ? "green" : "red"}>{r.ok ? "OK" : "Failed"}</Badge>
              <span className="font-mono text-sm">{r.action}</span>
              <span className="text-sm text-[var(--muted)] sm:flex-1">
                {r.actor}{r.target ? ` → ${r.target}` : ""}{r.detail ? ` · ${r.detail}` : ""}
              </span>
              <span className="text-xs text-[var(--muted)]" title={formatTime(r.ts)}>{r.ip} · {timeAgo(r.ts)}</span>
            </li>
          ))}
        </ul>
      )}
    </Card>
  );
}

export function SecurityPage() {
  return (
    <>
      <PageHeader title="Security" subtitle="Firewall, brute-force protection, SSH, the WAF, who is signed in and everything that happened." />
      <div className="grid gap-6">
        <SecurityOverview />
        <div className="grid items-start gap-6 lg:grid-cols-2">
          <div className="grid gap-6"><FirewallCard /><WebShieldCard /><AlertsCard /></div>
          <div className="grid gap-6"><BruteForceCard /><SshCard /></div>
        </div>
        <WafCard />
        <Sessions />
        <AuditLog />
      </div>
    </>
  );
}
