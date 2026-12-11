// Backups page: off-server storage, the encryption key, the panel's own
// backup and every project's schedule, last backup and restore test.
// Also the schedule and off-server copies cards of a project's Backups tab.
import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { CheckCircle2, Cloud, CloudUpload, Download, HardDrive, KeyRound, Play, ShieldCheck, Trash2, XCircle } from "lucide-react";
import {
  api, type BackupOverview, type BackupOwner, type BackupSchedule, type BackupStatus, type Msg, type PanelFiles, type RemoteFile,
  type S3Provider, type StorageSaved, type StorageView,
} from "../lib/api";
import { Badge, Button, Card, CardTitle, ConfirmDialog, Dialog, EmptyState, ErrorBox, Field, Input, Select, Skeleton, Toggle, useToast } from "../components/ui";
import { PageHeader } from "../components/Layout";
import { formatBytes, formatTime, timeAgo } from "../lib/utils";

const DAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/** "03:00 UTC (9:00 AM your time)" */
function hourLabel(h: number) {
  const local = new Date(Date.UTC(2026, 0, 5, h)).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
  return `${String(h).padStart(2, "0")}:00 UTC (${local} your time)`;
}

export function describeSchedule(s: BackupSchedule) {
  if (s.frequency === "off") return "Off";
  const at = `${String(s.hour).padStart(2, "0")}:00 UTC`;
  return s.frequency === "daily" ? `Daily at ${at}` : `${DAYS[s.weekday]}s at ${at}`;
}

function StatusBadges({ s }: { s: BackupStatus }) {
  return (
    <div className="flex flex-wrap items-center gap-2 text-xs">
      {s.last_run_at ? (
        s.last_ok ? <Badge tone="green">Backup OK {timeAgo(s.last_run_at)}</Badge> : <Badge tone="red">Backup failed {timeAgo(s.last_run_at)}</Badge>
      ) : <Badge>No backup run yet</Badge>}
      {s.last_remote_at ? <Badge tone="green">Off-server {timeAgo(s.last_remote_at)}</Badge> : null}
      {s.verified_at ? (
        s.verify_ok ? <Badge tone="green">Restore test OK {timeAgo(s.verified_at)}</Badge> : <Badge tone="red">Restore test failed</Badge>
      ) : null}
    </div>
  );
}

/** Schedule form for a project or the panel. */
export function ScheduleForm({ value, onSave, saving, remoteReady, idPrefix }: {
  value: BackupSchedule; onSave: (s: BackupSchedule) => void; saving: boolean; remoteReady: boolean; idPrefix: string;
}) {
  const [s, setS] = useState(value);
  useEffect(() => setS(value), [value]);
  const dirty = JSON.stringify(s) !== JSON.stringify(value);
  const set = <K extends keyof BackupSchedule>(k: K, v: BackupSchedule[K]) => setS({ ...s, [k]: v });
  return (
    <form className="space-y-3" onSubmit={(e) => { e.preventDefault(); onSave(s); }}>
      <div className="grid gap-3 sm:grid-cols-3">
        <Field label="Automatic backup" htmlFor={`${idPrefix}-freq`}>
          <Select id={`${idPrefix}-freq`} value={s.frequency} onChange={(e) => set("frequency", e.target.value as BackupSchedule["frequency"])}>
            <option value="off">Off</option><option value="daily">Every day</option><option value="weekly">Every week</option>
          </Select>
        </Field>
        {s.frequency === "weekly" && (
          <Field label="Day" htmlFor={`${idPrefix}-day`}>
            <Select id={`${idPrefix}-day`} value={s.weekday} onChange={(e) => set("weekday", Number(e.target.value))}>
              {DAYS.map((d, i) => <option key={d} value={i}>{d}</option>)}
            </Select>
          </Field>
        )}
        {s.frequency !== "off" && (
          <Field label="Time" htmlFor={`${idPrefix}-hour`}>
            <Select id={`${idPrefix}-hour`} value={s.hour} onChange={(e) => set("hour", Number(e.target.value))}>
              {Array.from({ length: 24 }, (_, h) => <option key={h} value={h}>{hourLabel(h)}</option>)}
            </Select>
          </Field>
        )}
      </div>
      <div className="grid gap-3 sm:grid-cols-3">
        <Field label="Keep on this server" htmlFor={`${idPrefix}-kl`} help="Newest automatic backups.">
          <Input id={`${idPrefix}-kl`} type="number" min={1} max={100} value={s.keep_local} onChange={(e) => set("keep_local", Number(e.target.value) || 1)} />
        </Field>
        <Field label="Keep off the server" htmlFor={`${idPrefix}-kr`} help="Newest encrypted copies.">
          <Input id={`${idPrefix}-kr`} type="number" min={1} max={365} value={s.keep_remote} onChange={(e) => set("keep_remote", Number(e.target.value) || 1)} />
        </Field>
        <div className="sm:pt-6">
          <Toggle id={`${idPrefix}-remote`} label="Copy off the server" checked={s.remote} onChange={(v) => set("remote", v)} />
        </div>
      </div>
      {s.remote && !remoteReady && (
        <p className="text-xs text-warn">No off-server storage is set up yet, so backups stay on this server only. <Link to="/backups" className="underline">Set it up</Link>.</p>
      )}
      <Button type="submit" disabled={!dirty} loading={saving}>Save schedule</Button>
    </form>
  );
}

const PROVIDERS: { id: S3Provider; label: string; endpoint: string; region: string }[] = [
  { id: "cloudflare", label: "Cloudflare R2", endpoint: "https://<account id>.r2.cloudflarestorage.com", region: "auto" },
  { id: "aws", label: "Amazon S3", endpoint: "", region: "us-east-1" },
  { id: "backblaze", label: "Backblaze B2", endpoint: "https://s3.us-west-004.backblazeb2.com", region: "us-west-004" },
  { id: "wasabi", label: "Wasabi", endpoint: "https://s3.wasabisys.com", region: "us-east-1" },
  { id: "other", label: "Other S3-compatible", endpoint: "https://", region: "" },
];

type Draft = {
  type: "s3" | "drive" | "folder"; provider: S3Provider; endpoint: string; region: string; bucket: string; access_key: string; secret_key: string;
  token: string; folder_id: string; path: string; prefix: string;
};

function draftFrom(v: StorageView | undefined): Draft {
  const d: Draft = { type: "s3", provider: "cloudflare", endpoint: "", region: "auto", bucket: "", access_key: "", secret_key: "", token: "", folder_id: "", path: "/mnt/backup", prefix: "nanopanel" };
  const k = v?.kind;
  if (!k) return d;
  d.prefix = v!.prefix;
  if (k.type === "s3") return { ...d, type: "s3", provider: k.provider, endpoint: k.endpoint, region: k.region, bucket: k.bucket };
  if (k.type === "drive") return { ...d, type: "drive", folder_id: k.folder_id };
  return { ...d, type: "folder", path: k.path };
}

function RecoveryKeyDialog({ value, onClose }: { value: string | null; onClose: () => void }) {
  const [saved, setSaved] = useState(false);
  useEffect(() => setSaved(false), [value]);
  const href = value ? `data:text/plain;charset=utf-8,${encodeURIComponent(`# NanoPanel backup recovery key\n# Needed to read off-server backups if this server is lost.\n${value}\n`)}` : "";
  return (
    <Dialog open={!!value} onClose={() => saved && onClose()} title="Save your recovery key">
      <div className="space-y-4">
        <p className="text-sm text-[var(--muted)]">Off-server backups are encrypted with this key. If this server is lost, you need it to read them. Keep it in your password manager, not on this server.</p>
        <pre className="overflow-x-auto rounded-[var(--r-ctl)] bg-[var(--hover)] p-3 text-xs" data-testid="recovery-key">{value}</pre>
        <div className="flex flex-wrap gap-2">
          <a href={href} download="nanopanel-recovery-key.txt" className="inline-flex min-h-[var(--ctl-h)] items-center gap-2 rounded-[var(--r-ctl)] border border-[var(--border)] px-4 text-sm font-medium hover:bg-[var(--hover)]"><Download className="size-4" />Download</a>
          <Button type="button" variant="secondary" onClick={() => value && navigator.clipboard?.writeText(value)}>Copy</Button>
        </div>
        <label className="flex items-center gap-2 text-sm"><input type="checkbox" checked={saved} onChange={(e) => setSaved(e.target.checked)} className="size-4" />I saved the key somewhere safe</label>
        <div className="flex justify-end"><Button type="button" disabled={!saved} onClick={onClose}>Done</Button></div>
      </div>
    </Dialog>
  );
}

function RevealKey() {
  const [open, setOpen] = useState(false);
  const [pw, setPw] = useState("");
  const [key, setKey] = useState<string | null>(null);
  const reveal = useMutation({
    mutationFn: () => api.post<{ recovery_key: string }>("/backups/key", { password: pw }),
    onSuccess: (r) => { setOpen(false); setPw(""); setKey(r.recovery_key); },
  });
  return (
    <>
      <Button variant="ghost" onClick={() => setOpen(true)}><KeyRound className="size-4" />Show recovery key</Button>
      <Dialog open={open} onClose={() => setOpen(false)} title="Show recovery key">
        <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); reveal.mutate(); }}>
          <Field label="Your password" htmlFor="rk-pw"><Input id="rk-pw" type="password" value={pw} onChange={(e) => setPw(e.target.value)} autoFocus autoComplete="current-password" /></Field>
          {reveal.error && <ErrorBox error={reveal.error} />}
          <div className="flex justify-end"><Button type="submit" loading={reveal.isPending} disabled={!pw}>Show</Button></div>
        </form>
      </Dialog>
      <RecoveryKeyDialog value={key} onClose={() => setKey(null)} />
    </>
  );
}

function StorageCard({ v }: { v: StorageView }) {
  const qc = useQueryClient();
  const toast = useToast();
  const [d, setD] = useState<Draft>(() => draftFrom(v));
  const [editing, setEditing] = useState(!v.configured);
  const [key, setKey] = useState<string | null>(null);
  const [removing, setRemoving] = useState(false);
  const set = <K extends keyof Draft>(k: K, val: Draft[K]) => setD({ ...d, [k]: val });
  const prov = PROVIDERS.find((p) => p.id === d.provider)!;
  const refresh = () => qc.invalidateQueries({ queryKey: ["backups"] });
  const save = useMutation({
    mutationFn: () => {
      const kind = d.type === "s3"
        ? { type: "s3", provider: d.provider, endpoint: d.provider === "aws" ? "" : d.endpoint, region: d.region, bucket: d.bucket, access_key: d.access_key, secret_key: d.secret_key }
        : d.type === "drive" ? { type: "drive", token: d.token, folder_id: d.folder_id } : { type: "folder", path: d.path };
      return api.put<StorageSaved>("/backups/storage", { kind, prefix: d.prefix });
    },
    onSuccess: (r) => { refresh(); setEditing(false); setD({ ...d, access_key: "", secret_key: "", token: "" }); toast("ok", r.message); if (r.recovery_key) setKey(r.recovery_key); },
  });
  const test = useMutation({ mutationFn: () => api.post<Msg>("/backups/storage/test"), onSuccess: (r) => toast("ok", r.message), onError: (e: Error) => toast("error", e.message) });
  const remove = useMutation({ mutationFn: () => api.del("/backups/storage"), onSuccess: () => { refresh(); setRemoving(false); setEditing(true); toast("ok", "Off-server storage removed. Copies already there were kept."); } });
  const keep = v.configured ? "Leave empty to keep the saved one." : undefined;

  return (
    <Card>
      <CardTitle icon={<Cloud className="size-4" />} action={v.configured && !editing ? (
        <div className="flex gap-1">
          <Button variant="secondary" onClick={() => test.mutate()} loading={test.isPending}>Test</Button>
          <Button variant="ghost" onClick={() => { setD(draftFrom(v)); setEditing(true); }}>Change</Button>
        </div>
      ) : undefined}>Off-server storage</CardTitle>
      {v.configured && !editing ? (
        <div className="space-y-3">
          <p className="text-sm" data-testid="storage-describe"><span className="font-medium">{v.describe}</span></p>
          <p className="text-xs text-[var(--muted)]">Backups are encrypted on this server before they are copied there. Key made {v.key_created_at ? formatTime(v.key_created_at) : ""}.</p>
          <div className="flex flex-wrap gap-2">
            <RevealKey />
            <Button variant="ghost" onClick={() => setRemoving(true)}><Trash2 className="size-4" />Remove</Button>
          </div>
        </div>
      ) : (
        <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); save.mutate(); }}>
          <div role="tablist" aria-label="Storage type" className="inline-flex gap-0.5 rounded-[var(--r-ctl)] bg-[var(--hover)] p-0.5">
            {([["s3", "S3-compatible"], ["drive", "Google Drive"], ["folder", "Mounted disk"]] as const).map(([id, label]) => (
              <button key={id} type="button" role="tab" aria-selected={d.type === id} onClick={() => set("type", id)}
                className={d.type === id ? "min-h-8 rounded-[5px] px-3 text-[13px] font-medium transition-[background-color,color,box-shadow] bg-[var(--card)] text-[var(--fg)] shadow-[0_1px_2px_rgb(0_0_0/0.08)]" : "min-h-8 rounded-[5px] px-3 text-[13px] font-medium transition-[background-color,color,box-shadow] text-[var(--muted)] hover:text-[var(--fg)]"}>{label}</button>
            ))}
          </div>
          {d.type === "s3" && (
            <div className="grid gap-3 sm:grid-cols-2">
              <Field label="Provider" htmlFor="s3-prov">
                <Select id="s3-prov" value={d.provider} onChange={(e) => { const p = PROVIDERS.find((x) => x.id === e.target.value)!; setD({ ...d, provider: p.id, region: p.region, endpoint: p.endpoint.includes("<") ? "" : p.endpoint }); }}>
                  {PROVIDERS.map((p) => <option key={p.id} value={p.id}>{p.label}</option>)}
                </Select>
              </Field>
              <Field label="Bucket" htmlFor="s3-bucket"><Input id="s3-bucket" value={d.bucket} onChange={(e) => set("bucket", e.target.value)} placeholder="my-backups" /></Field>
              {d.provider !== "aws" && (
                <Field label="Endpoint" htmlFor="s3-endpoint" help={prov.endpoint}><Input id="s3-endpoint" value={d.endpoint} onChange={(e) => set("endpoint", e.target.value)} placeholder="https://" /></Field>
              )}
              <Field label="Region" htmlFor="s3-region"><Input id="s3-region" value={d.region} onChange={(e) => set("region", e.target.value)} /></Field>
              <Field label="Access key" htmlFor="s3-ak" help={keep}><Input id="s3-ak" value={d.access_key} onChange={(e) => set("access_key", e.target.value)} autoComplete="off" /></Field>
              <Field label="Secret key" htmlFor="s3-sk" help={keep}><Input id="s3-sk" type="password" value={d.secret_key} onChange={(e) => set("secret_key", e.target.value)} autoComplete="off" /></Field>
            </div>
          )}
          {d.type === "drive" && (
            <div className="space-y-3">
              <ol className="list-decimal space-y-1 pl-5 text-sm text-[var(--muted)]">
                <li>Install rclone on your own computer (rclone.org/downloads).</li>
                <li>Run <code className="rounded bg-[var(--hover)] px-1">rclone authorize "drive" "eyJzY29wZSI6ImRyaXZlLmZpbGUifQ"</code> and sign in with Google.</li>
                <li>Paste the token it prints (the part in braces) below. NanoPanel only sees files it made.</li>
              </ol>
              <Field label="Token" htmlFor="drive-token" help={keep}>
                <textarea id="drive-token" value={d.token} onChange={(e) => set("token", e.target.value)} rows={3} className="w-full rounded-[var(--r-ctl)] border border-[var(--border)] bg-[var(--card)] p-3 font-mono text-xs outline-none focus:border-accent" placeholder='{"access_token":"...","refresh_token":"..."}' />
              </Field>
              <Field label="Folder id (optional)" htmlFor="drive-folder" help="From the folder's link in Drive. Empty = My Drive."><Input id="drive-folder" value={d.folder_id} onChange={(e) => set("folder_id", e.target.value)} /></Field>
            </div>
          )}
          {d.type === "folder" && (
            <Field label="Folder" htmlFor="folder-path" help="A second disk or network share mounted under /mnt, /media, /srv or /backup. It must exist.">
              <Input id="folder-path" value={d.path} onChange={(e) => set("path", e.target.value)} />
            </Field>
          )}
          <Field label="Folder inside the storage" htmlFor="st-prefix" help="Keeps this server's backups apart, such as nanopanel/vps1.">
            <Input id="st-prefix" value={d.prefix} onChange={(e) => set("prefix", e.target.value)} />
          </Field>
          {save.error && <ErrorBox error={save.error} />}
          <div className="flex gap-2">
            <Button type="submit" loading={save.isPending}>Save and test</Button>
            {v.configured && <Button type="button" variant="ghost" onClick={() => setEditing(false)}>Cancel</Button>}
          </div>
        </form>
      )}
      <RecoveryKeyDialog value={key} onClose={() => setKey(null)} />
      <ConfirmDialog open={removing} onClose={() => setRemoving(false)} title="Remove off-server storage" word="remove" action="Remove"
        text="New backups will stay on this server only. Copies already in the storage are not deleted, and the encryption key is kept."
        onConfirm={() => remove.mutate()} loading={remove.isPending} error={remove.error} />
    </Card>
  );
}

function FileRow({ name, size, at, href, badge }: { name: string; size: number; at: number; href?: string; badge?: React.ReactNode }) {
  return (
    <li className="flex items-center gap-2 py-2 text-sm">
      <div className="min-w-0 flex-1"><p className="font-medium">{formatTime(at)}</p><p className="truncate text-xs text-[var(--muted)]">{name} · {formatBytes(size)}</p></div>
      {badge}
      {href && <a href={href} download aria-label={`Download ${name}`} className="inline-flex size-9 items-center justify-center rounded-[var(--r-ctl)] hover:bg-[var(--hover)]"><Download className="size-4" /></a>}
    </li>
  );
}

function PanelCard({ o, remoteReady }: { o: BackupOwner; remoteReady: boolean }) {
  const qc = useQueryClient();
  const toast = useToast();
  const files = useQuery({ queryKey: ["backups", "panel-files"], queryFn: () => api.get<PanelFiles>("/backups/panel") });
  const refresh = () => qc.invalidateQueries({ queryKey: ["backups"] });
  const save = useMutation({ mutationFn: (s: BackupSchedule) => api.put("/backups/panel/schedule", s), onSuccess: () => { refresh(); toast("ok", "Schedule saved."); }, onError: (e: Error) => toast("error", e.message) });
  const run = useMutation({ mutationFn: () => api.post<Msg>("/backups/panel"), onSuccess: (r) => { refresh(); toast("ok", r.message); }, onError: (e: Error) => { refresh(); toast("error", e.message); } });
  const verify = useMutation({ mutationFn: () => api.post<Msg>("/backups/panel/verify"), onSuccess: (r) => { refresh(); toast("ok", r.message); }, onError: (e: Error) => { refresh(); toast("error", e.message); } });
  return (
    <Card>
      <CardTitle icon={<ShieldCheck className="size-4" />} action={<div className="flex gap-1">
        <Button variant="secondary" onClick={() => run.mutate()} loading={run.isPending}><Play className="size-4" />Backup now</Button>
        {remoteReady && <Button variant="ghost" onClick={() => verify.mutate()} loading={verify.isPending}>Restore test</Button>}
      </div>}>Panel backup</CardTitle>
      <p className="mb-3 text-sm text-[var(--muted)]">The panel's database (projects, settings, users), its master key and config. With the recovery key this is enough to rebuild the panel on a new server.</p>
      <div className="mb-4" data-testid="panel-status"><StatusBadges s={o.status} /></div>
      {o.status.last_ok === false && o.status.last_error && <p className="mb-3 text-xs text-danger">{o.status.last_error}</p>}
      <ScheduleForm idPrefix="panel" value={o.schedule} onSave={(s) => save.mutate(s)} saving={save.isPending} remoteReady={remoteReady} />
      <div className="mt-4 grid gap-4 sm:grid-cols-2">
        <div>
          <p className="text-xs font-medium text-[var(--muted)]">On this server</p>
          <ul className="divide-y divide-[var(--border)]" data-testid="panel-local">
            {files.data?.local.map((b) => <FileRow key={b.file} name={b.file} size={b.size} at={b.created_at} href={`/api/backups/panel/${b.file}/download`} />)}
            {files.data && files.data.local.length === 0 && <li className="py-2 text-sm text-[var(--muted)]">None yet</li>}
          </ul>
        </div>
        <div>
          <p className="text-xs font-medium text-[var(--muted)]">Off the server (encrypted)</p>
          <ul className="divide-y divide-[var(--border)]" data-testid="panel-remote">
            {files.data?.remote.map((b) => <FileRow key={b.file} name={b.file} size={b.size} at={b.created_at} />)}
            {files.data && files.data.remote.length === 0 && <li className="py-2 text-sm text-[var(--muted)]">None yet</li>}
          </ul>
        </div>
      </div>
    </Card>
  );
}

function ProjectsTable({ sites, everyDays }: { sites: BackupOwner[]; everyDays: number }) {
  return (
    <Card className="overflow-hidden">
      <CardTitle icon={<HardDrive className="size-4" />}>Projects</CardTitle>
      {sites.length === 0 ? <p className="text-sm text-[var(--muted)]">No projects yet.</p> : (
        <div className="-mx-5 overflow-x-auto">
          <table className="w-full min-w-[640px] text-sm" data-testid="backup-projects">
            <thead className="text-left text-xs text-[var(--muted)]">
              <tr><th className="px-5 py-2 font-medium">Project</th><th className="px-2 py-2 font-medium">Schedule</th><th className="px-2 py-2 font-medium">Last backup</th><th className="px-2 py-2 font-medium">Off-server</th><th className="px-5 py-2 font-medium">Restore test</th></tr>
            </thead>
            <tbody>
              {sites.map((o) => (
                <tr key={o.name} className="border-t border-[var(--border)]">
                  <td className="px-5 py-2.5"><Link to="/projects/$name" params={{ name: o.name }} className="font-medium hover:underline">{o.name}</Link></td>
                  <td className="px-2 py-2.5">{describeSchedule(o.schedule)}</td>
                  <td className="px-2 py-2.5">{o.status.last_run_at ? (
                    <span className="inline-flex items-center gap-1.5">{o.status.last_ok ? <CheckCircle2 className="size-4 text-ok" aria-label="OK" /> : <XCircle className="size-4 text-danger" aria-label="Failed" />}{timeAgo(o.status.last_run_at)}</span>
                  ) : "–"}</td>
                  <td className="px-2 py-2.5">{o.status.last_remote_at ? timeAgo(o.status.last_remote_at) : "–"}</td>
                  <td className="px-5 py-2.5">{o.status.verified_at ? (
                    <span className="inline-flex items-center gap-1.5">{o.status.verify_ok ? <CheckCircle2 className="size-4 text-ok" aria-label="Passed" /> : <XCircle className="size-4 text-danger" aria-label="Failed" />}{timeAgo(o.status.verified_at)}</span>
                  ) : "–"}</td>
                </tr>
              ))}
            </tbody>
          </table>
          <p className="px-5 pt-3 text-xs text-[var(--muted)]">A restore test downloads the newest off-server copy, decrypts it and reads every file. It runs by itself every {everyDays} days per project; a failure is sent to Telegram.</p>
        </div>
      )}
    </Card>
  );
}

export function BackupsPage() {
  const q = useQuery({ queryKey: ["backups", "overview"], queryFn: () => api.get<BackupOverview>("/backups") });
  return (
    <>
      <PageHeader title="Backups" subtitle="Encrypted copies off the server, schedules and restore tests" />
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !q.data ? <Skeleton className="h-64" /> : (
        <div className="space-y-6">
          {!q.data.storage.configured && (
            <Card className="border-warn/30 bg-amber-500/5 text-sm">A backup kept only on the same server is lost with the server. Set up off-server storage below.</Card>
          )}
          <StorageCard v={q.data.storage} />
          <PanelCard o={q.data.panel} remoteReady={q.data.storage.configured} />
          <ProjectsTable sites={q.data.sites} everyDays={q.data.verify_every_days} />
        </div>
      )}
    </>
  );
}

// ---------------- project Backups tab ----------------

/** A site or a container project: backups only need its name. */
export type BackupTarget = { name: string; kind?: string };

export function SiteBackupSchedule({ site }: { site: BackupTarget }) {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["backups", "site", site.name], queryFn: () => api.get<BackupOwner>(`/sites/${site.name}/backups/schedule`) });
  const storage = useQuery({ queryKey: ["backups", "storage"], queryFn: () => api.get<StorageView>("/backups/storage") });
  const refresh = () => qc.invalidateQueries({ queryKey: ["backups"] });
  const save = useMutation({ mutationFn: (s: BackupSchedule) => api.put(`/sites/${site.name}/backups/schedule`, s), onSuccess: () => { refresh(); toast("ok", "Schedule saved."); }, onError: (e: Error) => toast("error", e.message) });
  const run = useMutation({ mutationFn: () => api.post<Msg>(`/sites/${site.name}/backups/run`), onSuccess: (r) => { refresh(); toast("ok", r.message); }, onError: (e: Error) => { refresh(); toast("error", e.message); } });
  const verify = useMutation({ mutationFn: () => api.post<Msg>(`/sites/${site.name}/backups/verify`), onSuccess: (r) => { refresh(); toast("ok", r.message); }, onError: (e: Error) => { refresh(); toast("error", e.message); } });
  const ready = !!storage.data?.configured;
  return (
    <Card>
      <CardTitle icon={<ShieldCheck className="size-4" />} action={<div className="flex gap-1">
        <Button variant="secondary" onClick={() => run.mutate()} loading={run.isPending}><Play className="size-4" />Run schedule now</Button>
        {ready && <Button variant="ghost" onClick={() => verify.mutate()} loading={verify.isPending}>Restore test</Button>}
      </div>}>Schedule</CardTitle>
      {q.error ? <ErrorBox error={q.error} /> : !q.data ? <Skeleton className="h-32" /> : (
        <div className="space-y-4">
          <div data-testid="site-backup-status"><StatusBadges s={q.data.status} /></div>
          {q.data.status.last_ok === false && q.data.status.last_error && <p className="text-xs text-danger">{q.data.status.last_error}</p>}
          {q.data.status.verify_message && <p className="text-xs text-[var(--muted)]">{q.data.status.verify_message}</p>}
          <ScheduleForm idPrefix="site" value={q.data.schedule} onSave={(s) => save.mutate(s)} saving={save.isPending} remoteReady={ready} />
        </div>
      )}
    </Card>
  );
}

export function SiteRemoteBackups({ site }: { site: BackupTarget }) {
  const qc = useQueryClient();
  const toast = useToast();
  const storage = useQuery({ queryKey: ["backups", "storage"], queryFn: () => api.get<StorageView>("/backups/storage") });
  const q = useQuery({ queryKey: ["backups", "remote", site.name], queryFn: () => api.get<RemoteFile[]>(`/sites/${site.name}/backups/remote`), enabled: !!storage.data?.configured });
  const [restoring, setRestoring] = useState<RemoteFile | null>(null);
  const refresh = () => { qc.invalidateQueries({ queryKey: ["backups"] }); };
  const restore = useMutation({
    mutationFn: (f: RemoteFile) => api.post<Msg>(`/sites/${site.name}/backups/remote/${f.file}/restore`),
    onSuccess: (r) => { refresh(); setRestoring(null); toast("ok", r.message); },
  });
  const del = useMutation({ mutationFn: (f: RemoteFile) => api.del(`/sites/${site.name}/backups/remote/${f.file}`), onSuccess: () => { refresh(); toast("ok", "Remote copy deleted."); }, onError: (e: Error) => toast("error", e.message) });
  if (storage.data && !storage.data.configured) {
    return (
      <Card>
        <CardTitle icon={<Cloud className="size-4" />}>Off the server</CardTitle>
        <EmptyState icon={<Cloud className="size-8" />} title="No off-server storage" text="Backups only on this server are lost with the server." />
        <div className="mt-3 text-center"><Link to="/backups" className="text-sm font-medium text-accent underline">Set up storage</Link></div>
      </Card>
    );
  }
  return (
    <Card>
      <CardTitle icon={<Cloud className="size-4" />}>Off the server</CardTitle>
      <p className="mb-3 text-xs text-[var(--muted)]">{storage.data?.describe} · encrypted</p>
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !q.data ? <Skeleton className="h-20" /> : q.data.length === 0 ? (
        <p className="text-sm text-[var(--muted)]">No copies yet. Turn on "Copy off the server" in the schedule, or copy a backup with its upload button.</p>
      ) : (
        <ul className="divide-y divide-[var(--border)]" data-testid="remote-backups">
          {q.data.map((f) => (
            <li key={f.file} className="flex flex-wrap items-center gap-2 py-3">
              <div className="min-w-0 flex-1"><p className="text-sm font-medium">{formatTime(f.created_at)}</p><p className="text-xs text-[var(--muted)]">{formatBytes(f.size)} · {timeAgo(f.created_at)}</p></div>
              <Button variant="secondary" onClick={() => setRestoring(f)}>Restore</Button>
              <Button variant="ghost" aria-label="Delete remote copy" onClick={() => del.mutate(f)} loading={del.isPending && del.variables?.file === f.file}><Trash2 className="size-4" /></Button>
            </li>
          ))}
        </ul>
      )}
      <ConfirmDialog open={!!restoring} onClose={() => setRestoring(null)} title="Restore from off-server copy"
        text={`The copy from ${restoring ? formatTime(restoring.created_at) : ""} is downloaded and decrypted, then all files${site.kind === "static" ? "" : " and databases"} of ${site.name} are replaced. The current state is backed up first.`}
        word={site.name} action="Restore" onConfirm={() => restoring && restore.mutate(restoring)} loading={restore.isPending} error={restore.error} />
    </Card>
  );
}

export function UploadBackupButton({ site, file }: { site: BackupTarget; file: string }) {
  const qc = useQueryClient();
  const toast = useToast();
  const up = useMutation({
    mutationFn: () => api.post<Msg>(`/sites/${site.name}/backups/${file}/upload`),
    onSuccess: (r) => { qc.invalidateQueries({ queryKey: ["backups"] }); toast("ok", r.message); },
    onError: (e: Error) => toast("error", e.message),
  });
  return <Button variant="ghost" aria-label="Copy off the server" title="Copy off the server" onClick={() => up.mutate()} loading={up.isPending}><CloudUpload className="size-4" /></Button>;
}
