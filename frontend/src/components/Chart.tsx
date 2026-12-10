// Line chart for monitoring history: plain SVG, one y axis, 2px lines,
// recessive grid, a crosshair that snaps to the nearest sample with one
// tooltip for every series, a legend for two series, and a table view.
import { useEffect, useMemo, useRef, useState } from "react";
import { Table2, LineChart as LineIcon } from "lucide-react";
import { cn } from "../lib/utils";

export type ChartSeries = { name: string; values: (number | null)[]; slot: 1 | 2 | 3 | 4 | 5 };

type Props = {
  title: string;
  ts: number[];
  step: number;
  series: ChartSeries[];
  format: (v: number) => string;
  /** Dashed reference line, such as a project's RAM limit. */
  limit?: { value: number; label: string };
  /** Fixed top of the y axis (100 for percentages). */
  yMax?: number;
  /** Values are bytes: round the axis in powers of 1024. */
  bytes?: boolean;
  testId?: string;
};

const H = 168;
const M = { top: 10, right: 12, bottom: 22, left: 56 };

function niceMax(v: number, bytes = false): number {
  if (v <= 0) return 1;
  if (bytes) {
    const k = Math.max(0, Math.floor(Math.log(v) / Math.log(1024)));
    return niceMax(v / 1024 ** k) * 1024 ** k;
  }
  const p = 10 ** Math.floor(Math.log10(v));
  for (const m of [1, 2, 2.5, 5, 10]) if (m * p >= v) return m * p;
  return 10 * p;
}

function timeLabel(t: number, long: boolean) {
  const d = new Date(t * 1000);
  return long ? d.toLocaleDateString(undefined, { month: "short", day: "numeric" }) : d.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
}

export function LineChart({ title, ts, step, series, format, limit, yMax, bytes, testId }: Props) {
  const box = useRef<HTMLDivElement>(null);
  const [w, setW] = useState(600);
  const [hover, setHover] = useState<number | null>(null);
  const [table, setTable] = useState(false);

  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const ro = new ResizeObserver(([e]) => setW(Math.max(240, Math.floor(e.contentRect.width))));
    ro.observe(el);
    return () => ro.disconnect();
  }, [table, ts.length === 0]);

  const long = ts.length > 1 && ts[ts.length - 1] - ts[0] > 2 * 86400;
  const geo = useMemo(() => {
    const all = series.flatMap((s) => s.values.filter((v): v is number => v !== null));
    const top = yMax ?? niceMax(Math.max(...all, limit?.value ?? 0, 0) * 1.1, bytes);
    const t0 = ts[0] ?? 0;
    const t1 = Math.max(ts[ts.length - 1] ?? 1, t0 + step);
    const pw = w - M.left - M.right;
    const ph = H - M.top - M.bottom;
    const x = (t: number) => M.left + ((t - t0) / (t1 - t0)) * pw;
    const y = (v: number) => M.top + ph - (Math.min(v, top) / top) * ph;
    // a gap of more than two steps (panel was down) breaks the line;
    // a sample with no neighbour on either side is drawn as a dot
    const joined = (s: ChartSeries, i: number, j: number) =>
      j >= 0 && j < ts.length && s.values[i] !== null && s.values[j] !== null && Math.abs(ts[j] - ts[i]) <= step * 2.5;
    const paths = series.map((s) => {
      let d = "";
      s.values.forEach((v, i) => {
        if (v === null) return;
        d += `${joined(s, i, i - 1) ? "L" : "M"}${x(ts[i]).toFixed(1)},${y(v).toFixed(1)}`;
      });
      return d;
    });
    const dots = series.map((s) => s.values.flatMap((v, i) => (v !== null && !joined(s, i, i - 1) && !joined(s, i, i + 1) ? [[x(ts[i]), y(v)]] : [])));
    const ticks = [0, 0.25, 0.5, 0.75, 1].map((f) => f * top);
    const xt = ts.length > 1 ? [0, 1, 2, 3].map((i) => t0 + ((t1 - t0) * i) / 3) : [];
    return { top, x, y, paths, dots, ticks, xt, pw };
  }, [series, ts, step, w, yMax, limit]);

  const pick = (clientX: number) => {
    const r = box.current?.getBoundingClientRect();
    if (!r || ts.length === 0) return;
    const px = clientX - r.left;
    let best = 0;
    for (let i = 1; i < ts.length; i++) if (Math.abs(geo.x(ts[i]) - px) < Math.abs(geo.x(ts[best]) - px)) best = i;
    setHover(best);
  };

  const empty = ts.length === 0;
  const hx = hover !== null ? geo.x(ts[hover]) : 0;

  return (
    <figure className="space-y-2" data-testid={testId}>
      <figcaption className="flex items-center gap-3">
        <span className="text-sm font-medium">{title}</span>
        {series.length > 1 && (
          <span className="flex gap-3 text-xs text-[var(--muted)]" aria-hidden>
            {series.map((s) => (
              <span key={s.name} className="flex items-center gap-1.5">
                <span className="inline-block h-0.5 w-3 rounded" style={{ background: `var(--series-${s.slot})` }} />{s.name}
              </span>
            ))}
          </span>
        )}
        {!empty && (
          <button type="button" onClick={() => setTable(!table)} aria-pressed={table} aria-label={table ? `Show ${title} as a chart` : `Show ${title} as a table`}
            className="ml-auto flex size-8 items-center justify-center rounded-[var(--r-ctl)] text-[var(--muted)] hover:bg-[var(--hover)]">
            {table ? <LineIcon className="size-4" /> : <Table2 className="size-4" />}
          </button>
        )}
      </figcaption>
      {empty ? (
        <div className="flex h-[168px] items-center justify-center rounded-[var(--r-ctl)] border border-dashed border-[var(--border)] text-sm text-[var(--muted)]">
          No data yet. The first samples appear within a minute.
        </div>
      ) : table ? (
        <div className="max-h-[168px] overflow-auto rounded-[var(--r-ctl)] border border-[var(--border)]">
          <table className="w-full text-xs tabular-nums">
            <thead className="sticky top-0 bg-[var(--card)] text-left text-[var(--muted)]">
              <tr><th className="px-2 py-1 font-medium">Time</th>{series.map((s) => <th key={s.name} className="px-2 py-1 text-right font-medium">{s.name}</th>)}</tr>
            </thead>
            <tbody>
              {ts.map((_, i) => ts.length - 1 - i).map((i) => (
                <tr key={ts[i]} className="border-t border-[var(--border)]">
                  <td className="px-2 py-1">{new Date(ts[i] * 1000).toLocaleString()}</td>
                  {series.map((s) => <td key={s.name} className="px-2 py-1 text-right">{s.values[i] === null ? "–" : format(s.values[i]!)}</td>)}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : (
        <div ref={box} className="relative select-none" onPointerMove={(e) => pick(e.clientX)} onPointerLeave={() => setHover(null)}>
          <svg width={w} height={H} role="img" aria-label={`${title} chart. Use the table button for the values.`} tabIndex={0} className="block outline-none focus-visible:ring-2 focus-visible:ring-accent/40 rounded"
            onKeyDown={(e) => {
              if (e.key === "ArrowLeft") setHover((h) => Math.max(0, (h ?? ts.length) - 1));
              else if (e.key === "ArrowRight") setHover((h) => Math.min(ts.length - 1, (h ?? -1) + 1));
              else if (e.key === "Escape") setHover(null);
            }}
            onBlur={() => setHover(null)}>
            {geo.ticks.map((v) => (
              <g key={v}>
                <line x1={M.left} x2={w - M.right} y1={geo.y(v)} y2={geo.y(v)} stroke="var(--border)" strokeWidth={1} />
                <text x={M.left - 8} y={geo.y(v)} dy="0.32em" textAnchor="end" fontSize={11} fill="var(--muted)">{format(v)}</text>
              </g>
            ))}
            {geo.xt.map((t, i) => (
              <text key={t} x={geo.x(t)} y={H - 6} fontSize={11} fill="var(--muted)" textAnchor={i === 0 ? "start" : i === 3 ? "end" : "middle"}>{timeLabel(t, long)}</text>
            ))}
            {limit && limit.value > 0 && limit.value <= geo.top && (
              <g>
                <line x1={M.left} x2={w - M.right} y1={geo.y(limit.value)} y2={geo.y(limit.value)} stroke="var(--muted)" strokeWidth={1} strokeDasharray="4 4" />
                <text x={w - M.right} y={geo.y(limit.value) - 4} textAnchor="end" fontSize={11} fill="var(--muted)">{limit.label}</text>
              </g>
            )}
            {geo.paths.map((d, i) => (
              <path key={series[i].name} d={d} fill="none" stroke={`var(--series-${series[i].slot})`} strokeWidth={2} strokeLinejoin="round" strokeLinecap="round" />
            ))}
            {geo.dots.map((pts, i) => pts.map(([cx, cy]) => <circle key={`${i}-${cx}`} cx={cx} cy={cy} r={3} fill={`var(--series-${series[i].slot})`} />))}
            {hover !== null && (
              <g>
                <line x1={hx} x2={hx} y1={M.top} y2={H - M.bottom} stroke="var(--muted)" strokeWidth={1} />
                {series.map((s) => s.values[hover] !== null && (
                  <circle key={s.name} cx={hx} cy={geo.y(s.values[hover]!)} r={4} fill={`var(--series-${s.slot})`} stroke="var(--card)" strokeWidth={2} />
                ))}
              </g>
            )}
          </svg>
          {hover !== null && (
            <div role="status" className={cn("pointer-events-none absolute top-1 z-10 min-w-36 rounded-[var(--r-ctl)] border border-[var(--border)] bg-[var(--card)] px-2.5 py-1.5 text-xs shadow-sm")}
              style={hx > w / 2 ? { right: w - hx + 10 } : { left: hx + 10 }}>
              <p className="mb-1 text-[var(--muted)]">{new Date(ts[hover] * 1000).toLocaleString()}</p>
              {series.map((s) => (
                <p key={s.name} className="flex items-center gap-2 tabular-nums">
                  <span className="inline-block size-2 rounded-full" style={{ background: `var(--series-${s.slot})` }} />
                  <span className="text-[var(--muted)]">{s.name}</span>
                  <span className="ml-auto font-medium">{s.values[hover] === null ? "–" : format(s.values[hover]!)}</span>
                </p>
              ))}
            </div>
          )}
        </div>
      )}
    </figure>
  );
}

export const RANGES = ["1h", "6h", "24h", "7d", "30d"] as const;
export type Range = (typeof RANGES)[number];

export function RangePicker({ value, onChange }: { value: Range; onChange: (r: Range) => void }) {
  return (
    <div role="radiogroup" aria-label="Time range" className="inline-flex gap-0.5 rounded-[var(--r-ctl)] bg-[var(--hover)] p-0.5">
      {RANGES.map((r) => (
        <button key={r} type="button" role="radio" aria-checked={value === r} onClick={() => onChange(r)}
          className={value === r ? "min-h-8 rounded-[5px] px-3 text-[13px] font-medium transition-[background-color,color,box-shadow] bg-[var(--card)] text-[var(--fg)] shadow-[0_1px_2px_rgb(0_0_0/0.08)]" : "min-h-8 rounded-[5px] px-3 text-[13px] font-medium transition-[background-color,color,box-shadow] text-[var(--muted)] hover:text-[var(--fg)]"}>
          {r}
        </button>
      ))}
    </div>
  );
}
