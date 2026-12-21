// PostgreSQL details: the same layout as the MariaDB page. Opened from the
// PostgreSQL card on the Databases and Services pages.
import { useEffect, useState } from "react";
import { useMutation } from "@tanstack/react-query";
import { Activity, Download, RotateCcw, Save, SlidersHorizontal, Upload } from "lucide-react";
import { api, type NumRange, type OkMsg, type PgPage, type PgSettings } from "../lib/api";
import { Badge, Button, Card, CardTitle, Meter, Toggle, useToast } from "../components/ui";
import { Ask, DbPage, FixedFields, hitRate, inRange, int, LimitCard, limitText, NumField, Section, Stat, Warn } from "../components/DbSettings";
import { Logo } from "../components/KindIcon";
import { formatBytes, formatUptime, pct, timeAgo } from "../lib/utils";

const PATH = "/databases/postgresql";
/** PostgreSQL runs one process per connection: roughly this much each, also when idle. */
const CONNECTION_MB = 10;

const NUMS = ["max_connections", "shared_buffers_mb", "effective_cache_mb", "work_mem_mb", "maintenance_mem_mb", "statement_timeout_s", "idle_tx_timeout_s", "slow_query_ms"] as const;
type NumKey = (typeof NUMS)[number];
type Form = Record<NumKey, string> & Pick<PgSettings, "slow_query_log">;

const toForm = (s: PgSettings): Form => ({
  ...(Object.fromEntries(NUMS.map((k) => [k, String(s[k])])) as Record<NumKey, string>),
  slow_query_log: s.slow_query_log,
});
const toSettings = (f: Form): PgSettings => ({
  ...(Object.fromEntries(NUMS.map((k) => [k, int(f[k])])) as Record<NumKey, number>),
  slow_query_log: f.slow_query_log,
});

function StatusCard({ d, onChanged }: { d: PgPage; onChanged: () => void }) {
  const toast = useToast();
  const l = d.live;
  const [kill, setKill] = useState<{ pid: number; db: string } | null>(null);
  const doKill = useMutation({
    mutationFn: () => api.post<OkMsg>(`${PATH}/kill`, kill),
    onSuccess: (m) => { setKill(null); toast("ok", m.message || "Query stopped."); },
    onSettled: onChanged,
  });
  const hit = l ? hitRate(l.cache_hits, l.cache_reads) : null;
  const overdue = l?.databases.filter((b) => b.vacuum_overdue > 0) ?? [];
  return (
    <Card data-testid="pg-status">
      <CardTitle icon={<Activity className="size-4" />}>Live status</CardTitle>
      <div className="mb-4 flex flex-wrap items-center gap-2 text-sm">
        {d.running ? <Badge tone="green">Running</Badge> : <Badge tone="red">Stopped</Badge>}
        {d.version && <span className="text-[var(--muted)]">PostgreSQL {d.version}</span>}
        {l && <span className="text-[var(--muted)]">· up {formatUptime(l.uptime_secs)}</span>}
      </div>
      {!l ? <p className="text-sm text-[var(--muted)]">Live numbers show up when PostgreSQL is running.</p> : (
        <div className="space-y-4">
          <div className="grid grid-cols-2 gap-3 lg:grid-cols-5">
            <Stat label="Connections now" value={`${l.connections} / ${l.max_connections}`}><Meter value={pct(l.connections, l.max_connections)} label="Connections in use" /></Stat>
            <Stat label="Idle in transaction" value={String(l.idle_in_transaction)} hint="should be near 0" bad={l.idle_in_transaction > 5} />
            <Stat label="Cache hit rate" value={hit === null ? "Warming up" : `${hit}%`} bad={hit !== null && hit < 99} hint={hit === null ? "too few reads yet" : hit < 99 ? "Under 99%: larger shared buffers can help" : "reads served from memory"} />
            <Stat label="Autovacuum" value={l.autovacuum ? "On" : "Off"} bad={!l.autovacuum} hint={l.autovacuum ? "cleans dead rows by itself" : "was turned off outside the panel"} />
            <Stat label="Total data" value={formatBytes(l.databases.reduce((a, b) => a + b.size_bytes, 0))} hint={`${l.databases.length} database(s)`} />
          </div>
          <div className="rounded-[var(--r-ctl)] border border-[var(--border)] p-3 text-sm" data-testid="pg-longest">
            <p className="text-xs text-[var(--muted)]">Longest running query</p>
            {!l.longest ? <p>None right now.</p> : (
              <div className="mt-1 flex flex-wrap items-start justify-between gap-2">
                <div className="min-w-0 flex-1">
                  <p><span className="font-semibold tabular-nums">{l.longest.seconds}s</span> in <span className="font-mono">{l.longest.database}</span></p>
                  <p className="break-all font-mono text-xs text-[var(--muted)]">{l.longest.query}</p>
                </div>
                {d.panel_names.includes(l.longest.database) && (
                  <Button variant="danger" size="sm" onClick={() => { doKill.reset(); setKill({ pid: l.longest!.pid, db: l.longest!.database }); }}>Stop query</Button>
                )}
              </div>
            )}
          </div>
          {overdue.length > 0 && <Warn testid="warn-vacuum">Autovacuum has not cleaned {overdue.map((b) => b.name).join(", ")} for more than a day, although many dead rows are waiting. A transaction that stays open for a long time is the usual reason.</Warn>}
          {l.databases.length > 0 && (
            <div className="overflow-x-auto">
              <table className="w-full text-sm" data-testid="pg-databases">
                <thead>
                  <tr className="text-left text-xs text-[var(--muted)]">
                    <th className="py-2 pr-3 font-medium">Database</th>
                    <th className="py-2 pr-3 font-medium">Size</th>
                    <th className="py-2 pr-3 font-medium">Connections / limit</th>
                    <th className="py-2 pr-3 font-medium">Dead rows</th>
                    <th className="py-2 font-medium">Last autovacuum</th>
                  </tr>
                </thead>
                <tbody>
                  {l.databases.map((b) => (
                    <tr key={b.name} className="border-t border-[var(--border)]">
                      <td className="py-2 pr-3 font-mono">{b.name}</td>
                      <td className="py-2 pr-3 tabular-nums">{formatBytes(b.size_bytes)}</td>
                      <td className="py-2 pr-3 tabular-nums">{limitText(b.connections, b.limit)}</td>
                      <td className="py-2 pr-3 tabular-nums">{b.dead_rows.toLocaleString()}</td>
                      <td className="py-2">{b.last_autovacuum === null ? "not needed yet" : timeAgo(b.last_autovacuum)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </div>
      )}
      <Ask open={!!kill} onClose={() => setKill(null)} title="Stop this query?" action="Stop query" danger run={doKill}
        text={`The shop using ${kill?.db ?? ""} loses that one connection, and what the query was changing is undone.`} />
    </Card>
  );
}

function SettingsCard({ d, onSaved }: { d: PgPage; onSaved: () => void }) {
  const toast = useToast();
  const [form, setForm] = useState<Form>(() => toForm(d.settings));
  const [confirm, setConfirm] = useState(false);
  const saved = JSON.stringify(d.settings);
  // only when the saved values change: the status refreshes while someone types
  useEffect(() => { setForm(toForm(JSON.parse(saved) as PgSettings)); }, [saved]);

  const s = toSettings(form);
  const ranges: Record<NumKey, NumRange> = d.ranges;
  const noTimeout = s.statement_timeout_s === 0;
  const bad = (k: NumKey) => !inRange(s[k], ranges[k]) && !(k === "statement_timeout_s" && noTimeout);
  const ok = !NUMS.some(bad);
  const changed = JSON.stringify(form) !== JSON.stringify(toForm(d.settings));
  const liveOf = (name: string) => d.live?.values.find(([n]) => n === name)?.[1];
  const needsRestart = ok && (liveOf("max_connections") !== `${s.max_connections}` || liveOf("shared_buffers") !== `${s.shared_buffers_mb}MB`);
  const save = useMutation({
    mutationFn: () => api.post<OkMsg>(`${PATH}/settings`, s),
    onSuccess: (m) => { setConfirm(false); onSaved(); toast("ok", m.message || "Saved."); },
  });

  const need = s.max_connections * CONNECTION_MB;
  const shopsNeed = d.panel_databases * d.db_limit;

  const field = (k: NumKey, label: string, help: string, variable: string, badge?: string) => (
    <NumField id={`p-${k}`} label={label} help={help} value={form[k]} onChange={(v) => setForm({ ...form, [k]: v })} bad={bad(k)} range={ranges[k]} live={liveOf(variable)} badge={badge} />
  );

  return (
    <Card data-testid="pg-settings">
      <CardTitle icon={<SlidersHorizontal className="size-4" />}>Settings</CardTitle>
      <div className="space-y-5">
        {!d.complete && <Warn testid="not-saved-yet">These settings were never saved from the panel. Where nothing was set before, you see the recommended value, and "live now" is what PostgreSQL really uses. Press Save to use them.</Warn>}
        <div className="grid gap-4 sm:grid-cols-2">
          {field("max_connections", "Max connections", "How many connections PostgreSQL accepts at the same time, all shops together.", "max_connections", "needs a restart")}
          {field("shared_buffers_mb", "Shared buffers (MB)", "Memory that keeps table data, so it is not read from disk again.", "shared_buffers", "needs a restart")}
          {field("effective_cache_mb", "Cache size hint (MB)", "How much memory PostgreSQL may expect for caching. It does not reserve any.", "effective_cache_size")}
          {field("work_mem_mb", "Work memory (MB)", "For one sort in one query. Many shops sort at once, so keep it small.", "work_mem")}
          {field("maintenance_mem_mb", "Maintenance memory (MB)", "For cleaning tables and building indexes.", "maintenance_work_mem")}
        </div>
        {ok && s.work_mem_mb > 16 && (
          <Warn testid="warn-workmem">Work memory counts for every sort of every query. With {s.work_mem_mb} MB and {s.max_connections} connections RAM use can jump. 4 to 16 MB is enough for most shops.</Warn>
        )}

        <Section title="Safety timeouts and slow query log" problem={bad("statement_timeout_s") || bad("idle_tx_timeout_s") || bad("slow_query_ms")}>
          <div className="grid gap-4 sm:grid-cols-2">
            {field("statement_timeout_s", "Statement timeout (seconds)", "A query that runs longer is stopped. 0 turns it off. Large migrations can need more. Imports and backups from the panel are not stopped.", "statement_timeout")}
            {field("idle_tx_timeout_s", "Idle-in-transaction timeout (seconds)", "Closes a connection that started a change and then does nothing. It holds locks other queries wait for.", "idle_in_transaction_session_timeout")}
          </div>
          {noTimeout && <Warn testid="warn-no-timeout">Without a statement timeout, one stuck query can keep a connection and its locks forever.</Warn>}
          <Toggle id="p-slow" label="Slow query log" checked={form.slow_query_log} onChange={(v) => setForm({ ...form, slow_query_log: v })} />
          {field("slow_query_ms", "Slow query time (ms)", "A query that takes longer than this goes to the slow query log.", "log_min_duration_statement")}
        </Section>

        {ok && d.ram_mb > 0 && need > d.ram_mb * 0.4 && (
          <Warn testid="warn-ram">{s.max_connections} connections × about {CONNECTION_MB} MB = {need} MB, more than 40% of this server's {d.ram_mb} MB of RAM. PostgreSQL runs one process per connection, also for idle ones. Lower max connections.</Warn>
        )}
        {ok && s.max_connections < shopsNeed && (
          <Warn testid="warn-shops">{d.panel_databases} database(s) × {d.db_limit} connections each = {shopsNeed}, but max connections is {s.max_connections}. If every shop is busy at once, some get "too many clients".</Warn>
        )}

        <FixedFields items={[["listen", "Listens on (fixed)", "127.0.0.1"], ["file", "Config file", d.config_file], ["data", "Data folder", d.live?.data_dir ?? "-"]]} />

        <div className="flex flex-wrap gap-2">
          <Button disabled={!ok || !d.running || (!changed && d.complete)} onClick={() => { save.reset(); setConfirm(true); }}><Save className="size-4" /> Save</Button>
          <Button variant="secondary" onClick={() => { setForm(toForm(d.recommended)); toast("ok", "Recommended values for this server's RAM are filled in. Press Save to use them."); }}><RotateCcw className="size-4" /> Reset to recommended</Button>
        </div>
      </div>
      <Ask open={confirm} onClose={() => setConfirm(false)} title="Save PostgreSQL settings?" action="Apply now" run={save}
        check={noTimeout && d.settings.statement_timeout_s !== 0 ? "Yes, turn the statement timeout off" : undefined}
        text={needsRestart
          ? "This applies to the live PostgreSQL that every shop on this server uses. Max connections and shared buffers only change after a restart, which you start yourself. The rest applies now and shops keep their connections."
          : "This applies to the live PostgreSQL that every shop on this server uses. Shops keep their connections; nothing restarts."} />
    </Card>
  );
}

/** The client tools the panel can add (matches NEWER_CLIENT_MAJOR in the backend). */
const NEWER_CLIENT = 18;

function ImportToolsCard({ d, onChanged }: { d: PgPage; onChanged: () => void }) {
  const toast = useToast();
  const [confirm, setConfirm] = useState(false);
  const have = d.restore_tools ?? 0;
  const ready = have >= NEWER_CLIENT;
  const install = useMutation({
    mutationFn: () => api.post<OkMsg>(`/databases/postgres/client`),
    onSuccess: (m) => { setConfirm(false); toast("ok", m.message || "Installed."); },
    onSettled: onChanged,
  });
  return (
    <Card data-testid="pg-import-tools">
      <CardTitle icon={<Upload className="size-4" />}>Import tools</CardTitle>
      <div className="space-y-3 text-sm">
        <p className="text-[var(--muted)]">
          Imports take plain SQL (<span className="font-mono">.sql</span>, <span className="font-mono">.sql.gz</span>) and custom-format dumps (<span className="font-mono">pg_dump -Fc</span>).
          A custom-format dump can only be read by tools at least as new as the PostgreSQL that made it.
        </p>
        <p>Tools on this server: {have > 0 ? <span className="font-medium">PostgreSQL {have}</span> : <span className="font-medium">none found</span>}{ready && <> · <Badge tone="green">reads dumps up to PostgreSQL {have}</Badge></>}</p>
        {!ready && (
          <>
            <p className="text-[var(--muted)]">
              Add the PostgreSQL {NEWER_CLIENT} client tools from the PostgreSQL apt repository to import dumps of PostgreSQL {have > 0 ? have + 1 : 17} to {NEWER_CLIENT}.
              The repository is pinned to the client tools: your PostgreSQL {d.version?.split(" ")[0] ?? ""} server is not changed.
            </p>
            <Button disabled={!d.installed} onClick={() => { install.reset(); setConfirm(true); }}><Download className="size-4" /> Install PostgreSQL {NEWER_CLIENT} client tools</Button>
          </>
        )}
      </div>
      <Ask open={confirm} onClose={() => setConfirm(false)} title={`Install the PostgreSQL ${NEWER_CLIENT} client tools?`} action="Install" run={install}
        text={`Adds the PostgreSQL apt repository (apt.postgresql.org), allowed to give only PostgreSQL ${NEWER_CLIENT} packages and the libraries they need, then installs postgresql-client-${NEWER_CLIENT}. The running PostgreSQL server and your databases are not touched. It takes a minute.`} />
    </Card>
  );
}

export function PostgresDetailsPage() {
  return (
    <DbPage<PgPage> path={PATH} queryKey="postgresql" name="PostgreSQL" logo={<Logo name="postgresql" className="size-6" />}>
      {(d, refresh) => (
        <>
          <StatusCard d={d} onChanged={refresh} />
          <SettingsCard d={d} onSaved={refresh} />
          <LimitCard path={PATH} testid="pg-limit" engine="PostgreSQL" limit={d.db_limit} range={d.ranges.db_limit} count={d.panel_databases} running={d.running} onSaved={refresh} />
          <ImportToolsCard d={d} onChanged={refresh} />
        </>
      )}
    </DbPage>
  );
}
