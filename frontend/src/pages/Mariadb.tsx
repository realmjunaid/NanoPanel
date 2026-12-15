// MariaDB details: live status on top, settings below. Opened from the
// MariaDB card on the Databases and Services pages.
import { useEffect, useState } from "react";
import { useMutation } from "@tanstack/react-query";
import { Activity, RotateCcw, Save, SlidersHorizontal } from "lucide-react";
import { api, type MariadbPage, type MariadbSettings, type NumRange, type OkMsg } from "../lib/api";
import { Badge, Button, Card, CardTitle, Field, Meter, Select, Toggle, useToast } from "../components/ui";
import { Ask, DbPage, FixedFields, hitRate, inRange, int, LimitCard, limitText, NumField, Section, Stat, Warn } from "../components/DbSettings";
import { Logo } from "../components/KindIcon";
import { formatBytes, formatUptime, pct } from "../lib/utils";

const PATH = "/databases/mariadb";
/** What one connection can use, roughly. Same as CONNECTION_MB in crates/core/src/mariadb.rs. */
const CONNECTION_MB = 2;

const NUMS = ["max_connections", "buffer_pool_mb", "max_allowed_packet_mb", "wait_timeout", "long_query_s", "tmp_table_mb"] as const;
type NumKey = (typeof NUMS)[number];
/** The form keeps what was typed; slow query time is in seconds here. */
type Form = Record<NumKey, string> & Pick<MariadbSettings, "slow_query_log" | "flush_log" | "performance_schema">;

const toForm = (s: MariadbSettings): Form => ({
  max_connections: String(s.max_connections),
  buffer_pool_mb: String(s.buffer_pool_mb),
  max_allowed_packet_mb: String(s.max_allowed_packet_mb),
  wait_timeout: String(s.wait_timeout),
  long_query_s: String(s.long_query_ms / 1000),
  tmp_table_mb: String(s.tmp_table_mb),
  slow_query_log: s.slow_query_log,
  flush_log: s.flush_log,
  performance_schema: s.performance_schema,
});

const millis = (v: string) => (/^\d{1,3}(\.\d{1,3})?$/.test(v.trim()) ? Math.round(Number(v) * 1000) : NaN);

const toSettings = (f: Form): MariadbSettings => ({
  max_connections: int(f.max_connections),
  buffer_pool_mb: int(f.buffer_pool_mb),
  max_allowed_packet_mb: int(f.max_allowed_packet_mb),
  wait_timeout: int(f.wait_timeout),
  slow_query_log: f.slow_query_log,
  long_query_ms: millis(f.long_query_s),
  tmp_table_mb: int(f.tmp_table_mb),
  flush_log: f.flush_log,
  performance_schema: f.performance_schema,
});

function StatusCard({ d }: { d: MariadbPage }) {
  const l = d.live;
  const hit = l ? hitRate(l.pool_read_requests - l.pool_reads, l.pool_reads) : null;
  const total = l?.databases.reduce((a, b) => a + b.size_bytes, 0) ?? 0;
  return (
    <Card data-testid="mariadb-status">
      <CardTitle icon={<Activity className="size-4" />}>Live status</CardTitle>
      <div className="mb-4 flex flex-wrap items-center gap-2 text-sm">
        {d.running ? <Badge tone="green">Running</Badge> : <Badge tone="red">Stopped</Badge>}
        {d.version && <span className="text-[var(--muted)]">{d.version}</span>}
        {l && <span className="text-[var(--muted)]">· up {formatUptime(l.uptime_secs)}</span>}
      </div>
      {!l ? <p className="text-sm text-[var(--muted)]">Live numbers show up when MariaDB is running.</p> : (
        <>
          <div className="grid grid-cols-2 gap-3 lg:grid-cols-5">
            <Stat label="Connections now" value={`${l.connections} / ${l.max_connections}`}><Meter value={pct(l.connections, l.max_connections)} label="Connections in use" /></Stat>
            <Stat label="Most at once" value={String(l.max_used_connections)} hint="since the last start" bad={l.max_used_connections >= l.max_connections} />
            <Stat label="Slow queries" value={l.slow_queries.toLocaleString()} hint="since the last start" />
            <Stat label="Buffer pool hit rate" value={hit === null ? "Warming up" : `${hit}%`} bad={hit !== null && hit < 95} hint={hit === null ? "too few reads since the start" : hit < 95 ? "Under 95%: a larger buffer pool can help" : "reads served from memory"} />
            <Stat label="Total data" value={formatBytes(total)} hint={`${l.databases.length} database(s)`} />
          </div>
          {l.databases.length > 0 && (
            <div className="mt-4 overflow-x-auto">
              <table className="w-full text-sm" data-testid="mariadb-databases">
                <thead>
                  <tr className="text-left text-xs text-[var(--muted)]">
                    <th className="py-2 pr-3 font-medium">Database</th>
                    <th className="py-2 pr-3 font-medium">Size</th>
                    <th className="py-2 font-medium">Connections / limit</th>
                  </tr>
                </thead>
                <tbody>
                  {l.databases.map((b) => (
                    <tr key={b.name} className="border-t border-[var(--border)]">
                      <td className="py-2 pr-3 font-mono">{b.name}</td>
                      <td className="py-2 pr-3 tabular-nums">{formatBytes(b.size_bytes)}</td>
                      <td className="py-2 tabular-nums">{limitText(b.connections, b.limit)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </>
      )}
    </Card>
  );
}

function SettingsCard({ d, onSaved }: { d: MariadbPage; onSaved: () => void }) {
  const toast = useToast();
  const [form, setForm] = useState<Form>(() => toForm(d.settings));
  const [confirm, setConfirm] = useState(false);
  const saved = JSON.stringify(d.settings);
  // only when the saved values change: the status refreshes while someone types
  useEffect(() => { setForm(toForm(JSON.parse(saved) as MariadbSettings)); }, [saved]);

  const s = toSettings(form);
  const ranges: Record<NumKey, NumRange> = {
    ...d.ranges,
    long_query_s: { min: d.ranges.long_query_ms.min / 1000, max: d.ranges.long_query_ms.max / 1000 },
  };
  const num: Record<NumKey, number> = { ...s, long_query_s: s.long_query_ms / 1000 };
  const bad = (k: NumKey) => !inRange(num[k], ranges[k]);
  const ok = !NUMS.some(bad);
  const changed = JSON.stringify(form) !== JSON.stringify(toForm(d.settings));
  const save = useMutation({
    mutationFn: () => api.post<OkMsg>(`${PATH}/settings`, s),
    onSuccess: (m) => { setConfirm(false); onSaved(); toast("ok", m.message || "Saved."); },
  });

  const need = s.buffer_pool_mb + s.max_connections * CONNECTION_MB;
  const shopsNeed = d.panel_databases * d.db_limit;
  const perf = form.performance_schema !== d.settings.performance_schema;

  const field = (k: NumKey, label: string, help: string, variable: string) => (
    <NumField id={`m-${k}`} label={label} help={help} value={form[k]} onChange={(v) => setForm({ ...form, [k]: v })} bad={bad(k)} range={ranges[k]}
      live={d.live?.values.find(([name]) => name === variable)?.[1]} />
  );

  return (
    <Card data-testid="mariadb-settings">
      <CardTitle icon={<SlidersHorizontal className="size-4" />}>Settings</CardTitle>
      <div className="space-y-5">
        {!d.complete && <Warn testid="not-saved-yet">These settings were never saved from the panel. Where nothing was set before, you see the recommended value, and "live now" is what MariaDB really uses. Press Save to use them.</Warn>}
        <div className="grid gap-4 sm:grid-cols-2">
          {field("max_connections", "Max connections", "How many connections MariaDB accepts at the same time, all shops together.", "max_connections")}
          {field("buffer_pool_mb", "Buffer pool (MB)", "Memory that keeps table data, so it is not read from disk again.", "innodb_buffer_pool_size")}
          {field("max_allowed_packet_mb", "Max allowed packet (MB)", "The largest single query or row. Raise it when a large import fails.", "max_allowed_packet")}
          {field("wait_timeout", "Wait timeout (seconds)", "An idle connection is closed after this time. Counts for new connections.", "wait_timeout")}
        </div>

        <Section title="Advanced" problem={bad("long_query_s") || bad("tmp_table_mb")}>
          <Toggle id="m-slow" label="Slow query log" checked={form.slow_query_log} onChange={(v) => setForm({ ...form, slow_query_log: v })} />
          <div className="grid gap-4 sm:grid-cols-2">
            {field("long_query_s", "Slow query time (seconds)", "A query that takes longer than this goes to the slow query log.", "long_query_time")}
            {field("tmp_table_mb", "Temporary table size (MB)", "Larger temporary tables go to disk. Sets tmp_table_size and max_heap_table_size.", "tmp_table_size")}
          </div>
          <Field label="Write to disk" htmlFor="m-flush">
            <Select id="m-flush" value={form.flush_log} onChange={(e) => setForm({ ...form, flush_log: e.target.value as MariadbSettings["flush_log"] })}>
              <option value="safe">Safe: every order is on disk at once (recommended)</option>
              <option value="faster">Faster: written to disk once per second</option>
            </Select>
          </Field>
          {form.flush_log === "faster" && <Warn>With Faster, a power loss or server crash can lose up to 1 second of orders.</Warn>}
          <Toggle id="m-perf" label="Performance schema" checked={form.performance_schema} onChange={(v) => setForm({ ...form, performance_schema: v })} />
          {perf && <Warn>Performance schema only changes after you restart MariaDB. It uses extra memory while it is on.</Warn>}
        </Section>

        {ok && d.ram_mb > 0 && need > d.ram_mb * 0.7 && (
          <Warn testid="warn-ram">This can use about {need} MB, more than 70% of this server's {d.ram_mb} MB of RAM. The server can run out of memory. Lower the buffer pool or max connections.</Warn>
        )}
        {ok && s.max_connections < shopsNeed && (
          <Warn testid="warn-shops">{d.panel_databases} database(s) × {d.db_limit} connections each = {shopsNeed}, but max connections is {s.max_connections}. If every shop is busy at once, some get "too many connections".</Warn>
        )}

        <FixedFields items={[["bind", "Listens on (fixed)", "127.0.0.1"], ["charset", "Character set (fixed)", "utf8mb4"], ["file", "Config file", d.config_file]]} />

        <div className="flex flex-wrap gap-2">
          <Button disabled={!ok || !d.running || (!changed && d.complete)} onClick={() => { save.reset(); setConfirm(true); }}><Save className="size-4" /> Save</Button>
          <Button variant="secondary" onClick={() => { setForm(toForm(d.recommended)); toast("ok", "Recommended values for this server's RAM are filled in. Press Save to use them."); }}><RotateCcw className="size-4" /> Reset to recommended</Button>
        </div>
      </div>
      <Ask open={confirm} onClose={() => setConfirm(false)} title="Save MariaDB settings?" action="Apply now" run={save}
        text={`This applies to the live MariaDB that every shop on this server uses. Shops keep their connections; nothing restarts.${perf ? " Performance schema changes later, when you restart MariaDB." : ""}`} />
    </Card>
  );
}

export function MariadbDetailsPage() {
  return (
    <DbPage<MariadbPage> path={PATH} queryKey="mariadb" name="MariaDB" logo={<Logo name="mariadb" className="size-6" />}>
      {(d, refresh) => (
        <>
          <StatusCard d={d} />
          <SettingsCard d={d} onSaved={refresh} />
          <LimitCard path={PATH} testid="mariadb-limit" engine="MariaDB" limit={d.db_limit} range={d.ranges.db_limit} count={d.panel_databases} running={d.running} onSaved={refresh} />
        </>
      )}
    </DbPage>
  );
}
