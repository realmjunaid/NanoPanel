// Parts the MariaDB and PostgreSQL pages share: warnings, confirm dialogs,
// number fields with ranges, the per-database limit and the slow query log.
import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { ArrowLeft, ChevronDown, FileText, Lock, RotateCw, TriangleAlert, Users } from "lucide-react";
import { api, type NumRange, type OkMsg } from "../lib/api";
import { PageHeader } from "./Layout";
import { Logo } from "./KindIcon";
import { Button, Card, CardTitle, Dialog, ErrorBox, Field, Input, Skeleton, Toggle, useToast } from "./ui";

/** A whole number as typed, or NaN. */
export const int = (v: string) => (/^\d{1,6}$/.test(v.trim()) ? Number(v) : NaN);
export const inRange = (v: number, r: NumRange) => v >= r.min && v <= r.max;

/** Cache hits in %, or null while there are too few reads to say anything. */
export const hitRate = (hits: number, reads: number) => (hits + reads < 10_000 ? null : Math.max(0, Math.floor((hits / (hits + reads)) * 1000) / 10));

export function Warn({ children, testid }: { children: React.ReactNode; testid?: string }) {
  return (
    <div className="flex items-start gap-2 rounded-[var(--r-ctl)] border border-warn/30 bg-warn/10 p-3 text-sm" data-testid={testid}>
      <TriangleAlert className="mt-0.5 size-4 shrink-0 text-warn" aria-hidden />
      <p className="min-w-0 break-words">{children}</p>
    </div>
  );
}

/** A yes/no question before something touches the live server. `check` is a risk the owner must accept first. */
export function Ask({ open, onClose, title, text, action, danger, check, run }: {
  open: boolean; onClose: () => void; title: string; text: string; action: string; danger?: boolean; check?: string;
  run: { mutate: () => void; isPending: boolean; error: unknown };
}) {
  const [accepted, setAccepted] = useState(false);
  useEffect(() => { if (open) setAccepted(false); }, [open]);
  return (
    <Dialog open={open} onClose={onClose} title={title}>
      <div className="space-y-4">
        <p className="text-sm text-[var(--muted)]">{text}</p>
        {check && <Toggle id="ask-check" label={check} checked={accepted} onChange={setAccepted} />}
        {run.error ? <ErrorBox error={run.error} /> : null}
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={onClose}>Cancel</Button>
          <Button variant={danger ? "danger" : "primary"} loading={run.isPending} disabled={!!check && !accepted} onClick={() => run.mutate()}>{action}</Button>
        </div>
      </div>
    </Dialog>
  );
}

export function Stat({ label, value, hint, bad, children }: { label: string; value: string; hint?: string; bad?: boolean; children?: React.ReactNode }) {
  return (
    <div className="space-y-1 rounded-[var(--r-ctl)] border border-[var(--border)] p-3">
      <p className="text-xs text-[var(--muted)]">{label}</p>
      <p className={`text-lg font-semibold tabular-nums ${bad ? "text-danger" : ""}`}>{value}</p>
      {children}
      {hint && <p className="text-xs text-[var(--muted)]">{hint}</p>}
    </div>
  );
}

export function NumField({ id, label, help, value, onChange, bad, range, live, badge }: {
  id: string; label: string; help: string; value: string; onChange: (v: string) => void; bad: boolean; range: NumRange; live?: string; badge?: string;
}) {
  return (
    <Field label={label} htmlFor={id} help={help}>
      <Input id={id} inputMode="decimal" autoComplete="off" value={value} aria-invalid={bad} onChange={(e) => onChange(e.target.value)} />
      {bad
        ? <p role="alert" className="text-xs text-danger">Enter a number from {range.min} to {range.max}.</p>
        : <p className="text-xs text-[var(--muted)]">{range.min} to {range.max}{live ? ` · live now: ${live}` : ""}{badge ? <span className="text-warn"> · {badge}</span> : null}</p>}
    </Field>
  );
}

/** Values the owner can see but not change. */
export function FixedFields({ items }: { items: readonly (readonly [id: string, label: string, value: string])[] }) {
  return (
    <div className="grid gap-4 sm:grid-cols-3">
      {items.map(([id, label, v]) => (
        <Field key={id} label={label} htmlFor={`ro-${id}`}>
          <div className="relative">
            <Input id={`ro-${id}`} value={v} readOnly disabled title={v} className="pr-8 font-mono text-xs" />
            <Lock className="absolute right-2.5 top-1/2 size-3.5 -translate-y-1/2 text-[var(--muted)]" aria-hidden />
          </div>
        </Field>
      ))}
    </div>
  );
}

/** A closed section; says so when a value inside needs attention. */
export function Section({ title, problem, children }: { title: string; problem: boolean; children: React.ReactNode }) {
  const [open, setOpen] = useState(false);
  return (
    <div className="rounded-[var(--r-ctl)] border border-[var(--border)]">
      <button type="button" aria-expanded={open} onClick={() => setOpen(!open)} className="flex min-h-[var(--ctl-h)] w-full items-center justify-between px-3 text-sm font-medium">
        <span>{title}{!open && problem ? <span className="ml-2 text-danger">has a value out of range</span> : null}</span>
        <ChevronDown className={`size-4 transition-transform ${open ? "rotate-180" : ""}`} aria-hidden />
      </button>
      {open && <div className="space-y-4 border-t border-[var(--border)] p-3">{children}</div>}
    </div>
  );
}

export const limitText = (connections: number, limit: number | null) => (limit === null ? "-" : limit === 0 ? `${connections} (no limit)` : `${connections} / ${limit}`);

export function LimitCard({ path, testid, engine, limit, range, count, running, onSaved }: {
  path: string; testid: string; engine: string; limit: number; range: NumRange; count: number; running: boolean; onSaved: () => void;
}) {
  const toast = useToast();
  const [v, setV] = useState(String(limit));
  const [confirm, setConfirm] = useState(false);
  useEffect(() => setV(String(limit)), [limit]);
  const ok = inRange(int(v), range);
  const save = useMutation({
    mutationFn: () => api.post<OkMsg>(`${path}/limit`, { limit: int(v) }),
    onSuccess: (m) => { setConfirm(false); onSaved(); toast("ok", m.message || "Saved."); },
  });
  return (
    <Card data-testid={testid}>
      <CardTitle icon={<Users className="size-4" />}>Connections per database</CardTitle>
      <div className="space-y-4">
        <p className="text-sm text-[var(--muted)]">So one busy shop cannot take every connection: each database user can open at most this many. Set it at least as high as a shop's connection pool. WordPress and Laravel use one connection per PHP process, so a busy PHP site can need more than 10.</p>
        <Field label="Limit per database" htmlFor="m-limit">
          <Input id="m-limit" inputMode="numeric" autoComplete="off" className="max-w-40" value={v} aria-invalid={!ok} onChange={(e) => setV(e.target.value)} />
          {ok ? <p className="text-xs text-[var(--muted)]">{range.min} to {range.max}</p> : <p role="alert" className="text-xs text-danger">Enter a number from {range.min} to {range.max}.</p>}
        </Field>
        <Button disabled={!ok || !running} onClick={() => { save.reset(); setConfirm(true); }}>Apply to all databases</Button>
      </div>
      <Ask open={confirm} onClose={() => setConfirm(false)} title="Set the limit on every database?" action="Apply limit" run={save}
        text={`Each of the ${count} ${engine} database(s) in this panel, and every new one, can then open at most ${v} connections. A shop that needs more gets a connection error.`} />
    </Card>
  );
}

function SlowLogDialog({ path, open, onClose }: { path: string; open: boolean; onClose: () => void }) {
  const q = useQuery({ queryKey: ["slow-log", path], queryFn: () => api.get<{ text: string }>(`${path}/slow-log`), enabled: open, gcTime: 0 });
  return (
    <Dialog open={open} onClose={onClose} title="Slow query log (last 50 lines)">
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !q.data ? <Skeleton className="h-24" /> : q.data.text ? (
        <pre className="max-h-[60vh] overflow-auto whitespace-pre-wrap break-all rounded-[var(--r-ctl)] bg-[var(--side)] p-3 font-mono text-xs" data-testid="slow-log">{q.data.text}</pre>
      ) : <p className="text-sm text-[var(--muted)]" data-testid="slow-log">Nothing logged yet. Queries show up here while Slow query log is on.</p>}
    </Dialog>
  );
}

interface PageData { installed: boolean; restart_needed: string[] }

/** The page around it: title, restart and slow log buttons, loading and "not installed". */
export function DbPage<T extends PageData>({ path, queryKey, name, logo, children }: {
  path: string; queryKey: string; name: string; logo: React.ReactNode; children: (d: T, refresh: () => void) => React.ReactNode;
}) {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: [queryKey], queryFn: () => api.get<T>(path), refetchInterval: 10_000 });
  const [restart, setRestart] = useState(false);
  const [log, setLog] = useState(false);
  const refresh = () => { for (const k of [queryKey, "db-server", "pg-server"]) qc.invalidateQueries({ queryKey: [k] }); };
  const doRestart = useMutation({
    mutationFn: () => api.post<OkMsg>(`${path}/restart`),
    onSuccess: (m) => { setRestart(false); toast("ok", m.message || `${name} restarted.`); },
    onSettled: refresh,
  });
  const askRestart = () => { doRestart.reset(); setRestart(true); };
  const d = q.data;
  return (
    <div className="space-y-4">
      <Link to="/databases" className="inline-flex items-center gap-1 text-sm text-[var(--muted)] hover:text-[var(--fg)]"><ArrowLeft className="size-4" aria-hidden /> Databases</Link>
      <PageHeader title={<span className="flex items-center gap-2.5"><Logo name={name === "PostgreSQL" ? "postgresql" : "mariadb"} className="size-6" />{name}</span>} subtitle="Live status and settings of the database server your shops share." action={d?.installed ? (
        <div className="flex flex-wrap gap-2">
          <Button variant="secondary" onClick={() => setLog(true)}><FileText className="size-4" /> View slow query log</Button>
          <Button variant="secondary" onClick={askRestart}><RotateCw className="size-4" /> Restart {name}</Button>
        </div>
      ) : undefined} />
      {!d ? (q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : <Skeleton className="h-64" />) : !d.installed ? (
        <Card>
          <div className="flex flex-wrap items-center gap-3 text-sm">
            {logo}
            <p>{name} is not installed.</p>
            <Link to="/services" className="font-medium text-accent">Install it on the Services page</Link>
          </div>
        </Card>
      ) : (
        <>
          {d.restart_needed.length > 0 && (
            <div className="space-y-2">
              <Warn testid="restart-needed">Restart required. Saved, but not in use yet: {d.restart_needed.join(", ")}.</Warn>
              <Button onClick={askRestart}>Restart now</Button>
            </div>
          )}
          {children(d, refresh)}
        </>
      )}
      <Ask open={restart} onClose={() => setRestart(false)} title={`Restart ${name}?`} action="Restart" danger run={doRestart}
        text={`Every shop loses its database connection for a moment. If ${name} cannot start with the new settings, the panel puts the old ones back.`} />
      <SlowLogDialog path={path} open={log} onClose={() => setLog(false)} />
    </div>
  );
}
