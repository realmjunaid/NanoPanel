// Files tab (browser + editor), Cron tab, Logs tab, and the Laravel .env editor.
import { useEffect, useMemo, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  ArrowUp, Clock, Download, File as FileIcon, FilePlus, Folder, FolderPlus, Link2, Pencil, Play, RefreshCw, Save, Search, Shield, Trash2, Upload, X,
} from "lucide-react";
import { api, ApiError, isApp, upload, type Site } from "../lib/api";
import { Badge, Button, Card, CardTitle, ConfirmDialog, Dialog, EmptyState, ErrorBox, Field, Input, Meter, Select, Skeleton, Toggle, useToast } from "../components/ui";
import { cn, formatBytes, formatTime, timeAgo } from "../lib/utils";

interface FileEntry { name: string; kind: "file" | "dir" | "symlink" | "other"; size: number; mode: number; mtime: number }
type FileOpReq =
  | { op: "mkdir"; path: string } | { op: "create"; path: string } | { op: "rename"; from: string; to: string }
  | { op: "delete"; paths: string[] } | { op: "chmod"; path: string; mode: number }
  | { op: "zip"; paths: string[]; dest: string } | { op: "unzip"; path: string; dest: string };

const join = (dir: string, name: string) => (dir ? `${dir}/${name}` : name);
const enc = encodeURIComponent;
const octal = (m: number) => (m & 0o777).toString(8).padStart(3, "0");

/** A small text editor: textarea with Tab, Ctrl/Cmd+S and unsaved-change guard. */
function Editor({ site, path, onClose }: { site: string; path: string; onClose: () => void }) {
  const toast = useToast();
  const q = useQuery({ queryKey: ["file", site, path], queryFn: () => api.get<{ text: string }>(`/sites/${site}/files/read?path=${enc(path)}`), staleTime: Infinity });
  const [text, setText] = useState<string | null>(null);
  const cur = text ?? q.data?.text ?? "";
  const dirty = text !== null && text !== q.data?.text;
  const save = useMutation({
    mutationFn: () => upload<{ message?: string }>(`/sites/${site}/files/upload?path=${enc(path)}`, new Blob([cur], { type: "text/plain" }), undefined, "application/octet-stream"),
    // the agent may add a note, e.g. that Laravel's cached settings were refreshed
    onSuccess: (r) => { q.refetch().then(() => setText(null)); toast("ok", r?.message || "Saved."); },
  });
  const [askClose, setAskClose] = useState(false);
  const close = () => (dirty ? setAskClose(true) : onClose());
  return (
    <Card>
      <CardTitle icon={<Pencil className="size-4" />} action={
        <div className="flex gap-2">
          <Button onClick={() => save.mutate()} loading={save.isPending} disabled={!dirty}><Save className="size-4" /> Save</Button>
          <Button variant="ghost" aria-label="Close editor" onClick={close}><X className="size-4" /></Button>
        </div>
      }>
        <span className="font-mono text-sm">{path}</span> {dirty && <Badge tone="amber">unsaved</Badge>}
      </CardTitle>
      {q.error ? <ErrorBox error={q.error} /> : !q.data ? <Skeleton className="h-64" /> : (
        <textarea
          aria-label="File content"
          spellCheck={false}
          value={cur}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            if ((e.ctrlKey || e.metaKey) && e.key === "s") { e.preventDefault(); if (dirty) save.mutate(); }
            if (e.key === "Tab" && !e.shiftKey) {
              e.preventDefault();
              const t = e.currentTarget; const s = t.selectionStart; const v = t.value;
              setText(v.slice(0, s) + "  " + v.slice(t.selectionEnd));
              requestAnimationFrame(() => { t.selectionStart = t.selectionEnd = s + 2; });
            }
          }}
          className="h-[60vh] w-full resize-y rounded-[var(--r-ctl)] border border-[var(--border)] bg-neutral-950 p-3 font-mono text-xs leading-relaxed text-neutral-100 outline-none focus:border-accent"
        />
      )}
      {save.error ? <ErrorBox error={save.error} /> : null}
      <Dialog open={askClose} onClose={() => setAskClose(false)} title="Discard changes?">
        <p className="mb-4 text-sm text-[var(--muted)]">You have unsaved changes in {path}.</p>
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={() => setAskClose(false)}>Keep editing</Button>
          <Button variant="danger" onClick={() => { setAskClose(false); onClose(); }}>Discard</Button>
        </div>
      </Dialog>
    </Card>
  );
}

type Prompt = { kind: "mkdir" | "create" | "rename" | "chmod" | "zip" | "unzip"; entry?: FileEntry };

/** A project's file manager. Container projects use it too (only the name and Linux user are needed). */
export function FilesTab({ site }: { site: Pick<Site, "name" | "linux_user"> }) {
  const toast = useToast();
  const qc = useQueryClient();
  const [dir, setDir] = useState("");
  const [editing, setEditing] = useState<string | null>(null);
  const [sel, setSel] = useState<Set<string>>(new Set());
  const [prompt, setPrompt] = useState<Prompt | null>(null);
  const [value, setValue] = useState("");
  const [del, setDel] = useState<string[] | null>(null);
  const [progress, setProgress] = useState<number | null>(null);
  const fileRef = useRef<HTMLInputElement>(null);
  const q = useQuery({ queryKey: ["files", site.name, dir], queryFn: () => api.get<FileEntry[]>(`/sites/${site.name}/files?path=${enc(dir)}`) });
  const refresh = () => { setSel(new Set()); qc.invalidateQueries({ queryKey: ["files", site.name] }); };
  const op = useMutation({
    mutationFn: (o: FileOpReq) => api.post(`/sites/${site.name}/files/op`, o),
    onSuccess: () => { setPrompt(null); setDel(null); refresh(); toast("ok", "Done."); },
  });
  const up = useMutation({
    mutationFn: async (files: File[]) => {
      for (const [i, f] of files.entries()) {
        await upload(`/sites/${site.name}/files/upload?path=${enc(join(dir, f.name))}`, f, (p) => setProgress((i + p) / files.length), "application/octet-stream");
      }
    },
    onSuccess: () => { refresh(); toast("ok", "Uploaded."); },
    onSettled: () => setProgress(null),
  });
  const crumbs = dir ? dir.split("/") : [];
  const openPrompt = (p: Prompt) => {
    setPrompt(p);
    const e = p.entry;
    setValue(p.kind === "rename" ? e!.name : p.kind === "chmod" ? octal(e!.mode) : p.kind === "zip" ? `${e ? e.name : "archive"}.zip` : p.kind === "unzip" ? e!.name.replace(/\.zip$/i, "") : "");
  };
  const submitPrompt = () => {
    if (!prompt) return;
    const e = prompt.entry;
    const v = value.trim();
    switch (prompt.kind) {
      case "mkdir": return op.mutate({ op: "mkdir", path: join(dir, v) });
      case "create": return op.mutate({ op: "create", path: join(dir, v) });
      case "rename": return op.mutate({ op: "rename", from: join(dir, e!.name), to: join(dir, v) });
      case "chmod": {
        const mode = /^[0-7]{3,4}$/.test(v) ? parseInt(v, 8) : NaN;
        if (!Number.isInteger(mode) || mode > 0o777) {
          toast("error", "Use an octal mode from 000 to 777, for example 644.");
          return;
        }
        return op.mutate({ op: "chmod", path: join(dir, e!.name), mode });
      }
      case "zip": return op.mutate({ op: "zip", paths: e ? [join(dir, e.name)] : [...sel].map((n) => join(dir, n)), dest: join(dir, v) });
      case "unzip": return op.mutate({ op: "unzip", path: join(dir, e!.name), dest: join(dir, v) });
    }
  };
  if (editing) return <Editor site={site.name} path={editing} onClose={() => { setEditing(null); refresh(); }} />;
  const entries = q.data ?? [];
  const allSel = entries.length > 0 && sel.size === entries.length;
  const title: Record<Prompt["kind"], string> = { mkdir: "New folder", create: "New file", rename: "Rename", chmod: "Permissions", zip: "Create zip", unzip: "Extract zip into folder" };
  return (
    <Card
      onDragOver={(e) => e.preventDefault()}
      onDrop={(e) => { e.preventDefault(); const f = [...e.dataTransfer.files]; if (f.length) up.mutate(f); }}
    >
      <CardTitle icon={<Folder className="size-4" />} action={
        <div className="flex flex-wrap gap-1">
          <Button variant="ghost" aria-label="New folder" onClick={() => openPrompt({ kind: "mkdir" })}><FolderPlus className="size-4" /></Button>
          <Button variant="ghost" aria-label="New file" onClick={() => openPrompt({ kind: "create" })}><FilePlus className="size-4" /></Button>
          <Button variant="ghost" aria-label="Upload files" onClick={() => fileRef.current?.click()} loading={up.isPending}><Upload className="size-4" /></Button>
          <Button variant="ghost" aria-label="Refresh files" onClick={() => q.refetch()} loading={q.isFetching}><RefreshCw className="size-4" /></Button>
        </div>
      }>Files</CardTitle>
      <input ref={fileRef} type="file" multiple className="hidden" data-testid="file-upload"
        onChange={(e) => { const f = [...(e.target.files ?? [])]; e.target.value = ""; if (f.length) up.mutate(f); }} />
      <nav aria-label="Folder path" className="mb-3 flex flex-wrap items-center gap-1 text-sm">
        <button className="rounded px-1 font-mono text-accent" onClick={() => { setDir(""); setSel(new Set()); }}>{site.linux_user}</button>
        {crumbs.map((c, i) => (
          <span key={i} className="flex items-center gap-1">
            <span className="text-[var(--muted)]">/</span>
            <button className="rounded px-1 font-mono text-accent" onClick={() => { setDir(crumbs.slice(0, i + 1).join("/")); setSel(new Set()); }}>{c}</button>
          </span>
        ))}
      </nav>
      {progress !== null && <div className="mb-3"><Meter value={progress * 100} label="Upload" /></div>}
      {up.error ? <ErrorBox error={up.error} /> : null}
      {sel.size > 0 && (
        <div className="mb-3 flex flex-wrap items-center gap-2 rounded-[var(--r-ctl)] bg-[var(--hover)] p-2 text-sm">
          <span>{sel.size} selected</span>
          <Button variant="ghost" onClick={() => openPrompt({ kind: "zip" })}>Zip</Button>
          <Button variant="ghost" className="text-danger" onClick={() => setDel([...sel].map((n) => join(dir, n)))}><Trash2 className="size-4" /> Delete</Button>
        </div>
      )}
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !q.data ? <Skeleton className="h-40" /> : (
        <div className="overflow-x-auto">
          <table className="w-full text-left text-sm" data-testid="file-list">
            <thead className="text-xs text-[var(--muted)]">
              <tr>
                <th className="w-8 py-1"><input type="checkbox" aria-label="Select all" checked={allSel} onChange={() => setSel(allSel ? new Set() : new Set(entries.map((e) => e.name)))} /></th>
                <th className="font-medium">Name</th><th className="font-medium">Size</th><th className="hidden font-medium sm:table-cell">Modified</th><th className="font-medium">Mode</th><th />
              </tr>
            </thead>
            <tbody>
              {dir && (
                <tr className="border-t border-[var(--border)]">
                  <td />
                  <td colSpan={5} className="py-2"><button className="flex items-center gap-2 text-accent" onClick={() => setDir(crumbs.slice(0, -1).join("/"))}><ArrowUp className="size-4" /> Up</button></td>
                </tr>
              )}
              {entries.length === 0 && <tr><td colSpan={6} className="py-6 text-center text-[var(--muted)]">Empty folder. Drop files here to upload.</td></tr>}
              {entries.map((e) => {
                const p = join(dir, e.name);
                return (
                  <tr key={e.name} className="border-t border-[var(--border)]" data-testid={`file-${e.name}`}>
                    <td className="py-2"><input type="checkbox" aria-label={`Select ${e.name}`} checked={sel.has(e.name)} onChange={() => { const s = new Set(sel); if (s.has(e.name)) s.delete(e.name); else s.add(e.name); setSel(s); }} /></td>
                    <td className="max-w-64 truncate">
                      {e.kind === "dir" ? (
                        <button className="flex items-center gap-2 font-medium" onClick={() => { setDir(p); setSel(new Set()); }}><Folder className="size-4 text-accent" />{e.name}</button>
                      ) : e.kind === "file" ? (
                        <button className="flex items-center gap-2" onClick={() => setEditing(p)}><FileIcon className="size-4 text-[var(--muted)]" />{e.name}</button>
                      ) : (
                        <span className="flex items-center gap-2 text-[var(--muted)]" title="Links are shown but never followed"><Link2 className="size-4" />{e.name}</span>
                      )}
                    </td>
                    <td className="whitespace-nowrap text-[var(--muted)]">{e.kind === "file" ? formatBytes(e.size) : ""}</td>
                    <td className="hidden whitespace-nowrap text-[var(--muted)] sm:table-cell">{timeAgo(e.mtime)}</td>
                    <td className="font-mono text-xs">{e.kind === "symlink" ? "" : octal(e.mode)}</td>
                    <td className="whitespace-nowrap text-right">
                      {e.kind === "file" && <a aria-label={`Download ${e.name}`} href={`/api/sites/${site.name}/files/download?path=${enc(p)}`} download className="inline-flex size-9 items-center justify-center rounded-[var(--r-ctl)] hover:bg-[var(--hover)]"><Download className="size-4" /></a>}
                      {e.kind === "file" && /\.zip$/i.test(e.name) && <Button variant="ghost" aria-label={`Extract ${e.name}`} onClick={() => openPrompt({ kind: "unzip", entry: e })}>Extract</Button>}
                      <Button variant="ghost" aria-label={`Rename ${e.name}`} onClick={() => openPrompt({ kind: "rename", entry: e })}><Pencil className="size-4" /></Button>
                      {e.kind !== "symlink" && <Button variant="ghost" aria-label={`Permissions of ${e.name}`} onClick={() => openPrompt({ kind: "chmod", entry: e })}><Shield className="size-4" /></Button>}
                      <Button variant="ghost" aria-label={`Delete ${e.name}`} onClick={() => setDel([p])}><Trash2 className="size-4" /></Button>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
      <Dialog open={!!prompt} onClose={() => setPrompt(null)} title={prompt ? title[prompt.kind] : ""}>
        <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); submitPrompt(); }}>
          <Field label={prompt?.kind === "chmod" ? "Permissions (octal, e.g. 644)" : prompt?.kind === "unzip" ? "Folder (empty = here)" : "Name"} htmlFor="fm-value">
            <Input id="fm-value" value={value} onChange={(e) => setValue(e.target.value)} autoFocus autoComplete="off" className="font-mono" />
          </Field>
          {op.error ? <ErrorBox error={op.error} /> : null}
          <div className="flex justify-end gap-2">
            <Button type="button" variant="ghost" onClick={() => setPrompt(null)}>Cancel</Button>
            <Button type="submit" loading={op.isPending} disabled={!value.trim() && prompt?.kind !== "unzip"}>OK</Button>
          </div>
        </form>
      </Dialog>
      <ConfirmDialog open={!!del} onClose={() => setDel(null)} title="Delete files" word="delete" action="Delete"
        text={del ? `Delete ${del.length === 1 ? del[0] : `${del.length} items`}? Folders are deleted with everything inside. This cannot be undone; take a backup first if unsure.` : ""}
        onConfirm={() => op.mutate({ op: "delete", paths: del! })} loading={op.isPending} error={op.error} />
    </Card>
  );
}

/** Laravel: edit app/.env as text. */
export function EnvFileTab({ site }: { site: Site }) {
  const toast = useToast();
  const path = "app/.env";
  const q = useQuery({
    queryKey: ["file", site.name, path],
    queryFn: () => api.get<{ text: string }>(`/sites/${site.name}/files/read?path=${enc(path)}`).catch((e) => {
      if (e instanceof ApiError && /not found/.test(e.message)) return null;
      throw e;
    }),
  });
  const create = useMutation({
    mutationFn: async () => {
      await api.post(`/sites/${site.name}/files/op`, { op: "mkdir", path: "app" }).catch(() => undefined);
      await api.post(`/sites/${site.name}/files/op`, { op: "create", path });
    },
    onSuccess: () => { q.refetch(); toast("ok", ".env created (only the site user can read it)."); },
  });
  if (q.error) return <ErrorBox error={q.error} onRetry={() => q.refetch()} />;
  if (q.data === undefined) return <Skeleton className="h-40" />;
  if (q.data === null) {
    return (
      <Card>
        <CardTitle>Environment (.env)</CardTitle>
        <p className="mb-3 text-sm text-[var(--muted)]">This project has no app/.env yet. Laravel reads its settings (APP_KEY, database, mail) from it.</p>
        {create.error ? <ErrorBox error={create.error} /> : null}
        <Button onClick={() => create.mutate()} loading={create.isPending}>Create .env</Button>
      </Card>
    );
  }
  return <Editor site={site.name} path={path} onClose={() => q.refetch()} />;
}

// ---- cron ----

interface CronJobView { id: number; schedule: string; command: string; enabled: boolean; timeout_secs: number; last_result: string; last_run: number | null; next_run: number | null }

const PRESETS = [
  { label: "Every minute", v: "* * * * *" }, { label: "Every 5 minutes", v: "*/5 * * * *" }, { label: "Every 15 minutes", v: "*/15 * * * *" },
  { label: "Hourly", v: "0 * * * *" }, { label: "Daily at 03:00", v: "0 3 * * *" }, { label: "Weekly (Sunday 03:00)", v: "0 3 * * 0" }, { label: "Monthly (1st, 03:00)", v: "0 3 1 * *" },
];

function exampleCommand(site: Site) {
  if (site.kind === "laravel") return "php artisan schedule:run";
  if (site.kind === "wordpress") return "wp cron event run --due-now";
  if (site.kind === "node" || site.app?.node) return "node scripts/cleanup.js";
  if (site.kind === "rust") return "./laravel-store schedule:run";
  if (site.kind === "python" || site.kind === "bot") return "python manage.py clearsessions";
  return "";
}

function JobForm({ site, job, onDone }: { site: Site; job?: CronJobView; onDone: () => void }) {
  const toast = useToast();
  const [schedule, setSchedule] = useState(job?.schedule ?? "*/5 * * * *");
  const [command, setCommand] = useState(job?.command ?? exampleCommand(site));
  const [timeout, setTimeoutMin] = useState(String((job?.timeout_secs ?? 3600) / 60));
  const m = useMutation({
    mutationFn: () => {
      const body = { schedule, command, enabled: job?.enabled ?? true, timeout_secs: Math.round(Number(timeout) * 60) };
      return job ? api.put(`/sites/${site.name}/cron/${job.id}`, body) : api.post(`/sites/${site.name}/cron`, body);
    },
    onSuccess: () => { onDone(); toast("ok", job ? "Cron job saved." : "Cron job added."); },
  });
  return (
    <form className="space-y-3" onSubmit={(e) => { e.preventDefault(); m.mutate(); }}>
      <Field label="Schedule" htmlFor={`cron-s-${job?.id ?? "new"}`} help="Five fields: minute hour day month weekday. Server time zone.">
        <div className="flex gap-2">
          <Input id={`cron-s-${job?.id ?? "new"}`} value={schedule} onChange={(e) => setSchedule(e.target.value)} className="font-mono" />
          <Select aria-label="Common schedules" value="" onChange={(e) => e.target.value && setSchedule(e.target.value)} className="w-44">
            <option value="">Common...</option>
            {PRESETS.map((p) => <option key={p.v} value={p.v}>{p.label}</option>)}
          </Select>
        </div>
      </Field>
      <Field label="Command" htmlFor={`cron-c-${job?.id ?? "new"}`} help={`Runs as ${site.linux_user} without a shell (no ;, | or &&). ${site.php ? "php and wp use this project's PHP." : ""}`}>
        <Input id={`cron-c-${job?.id ?? "new"}`} value={command} onChange={(e) => setCommand(e.target.value)} className="font-mono" placeholder="php artisan schedule:run" />
      </Field>
      <Field label="Time limit (minutes)" htmlFor={`cron-t-${job?.id ?? "new"}`}>
        <Input id={`cron-t-${job?.id ?? "new"}`} type="number" min={1} max={1440} value={timeout} onChange={(e) => setTimeoutMin(e.target.value)} className="w-32" />
      </Field>
      {m.error ? <ErrorBox error={m.error} /> : null}
      <Button type="submit" loading={m.isPending} disabled={!command.trim()}>{job ? "Save job" : "Add job"}</Button>
    </form>
  );
}

function resultBadge(j: CronJobView) {
  if (!j.enabled) return <Badge>Paused</Badge>;
  if (j.last_result === "running") return <Badge tone="amber">Running</Badge>;
  if (j.last_result === "success") return <Badge tone="green">Last run OK</Badge>;
  if (j.last_result === "failed") return <Badge tone="red">Last run failed</Badge>;
  return <Badge>Not run yet</Badge>;
}

export function CronTab({ site, onShowLog }: { site: Site; onShowLog: (id: number) => void }) {
  const toast = useToast();
  const q = useQuery({ queryKey: ["cron", site.name], queryFn: () => api.get<CronJobView[]>(`/sites/${site.name}/cron`), refetchInterval: 15000 });
  const [edit, setEdit] = useState<number | null>(null);
  const [del, setDel] = useState<CronJobView | null>(null);
  const done = () => { setEdit(null); q.refetch(); };
  const toggle = useMutation({
    mutationFn: (j: CronJobView) => api.put(`/sites/${site.name}/cron/${j.id}`, { schedule: j.schedule, command: j.command, enabled: !j.enabled, timeout_secs: j.timeout_secs }),
    onSuccess: () => q.refetch(),
  });
  const run = useMutation({ mutationFn: (id: number) => api.post(`/sites/${site.name}/cron/${id}/run`), onSuccess: () => { toast("ok", "Job started."); setTimeout(() => q.refetch(), 1500); } });
  const remove = useMutation({ mutationFn: (id: number) => api.del(`/sites/${site.name}/cron/${id}`), onSuccess: () => { setDel(null); q.refetch(); toast("ok", "Cron job deleted."); } });
  return (
    <div className="space-y-4">
      <Card>
        <CardTitle icon={<Clock className="size-4" />}>Cron jobs</CardTitle>
        {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !q.data ? <Skeleton className="h-16" /> : q.data.length === 0 ? (
          <EmptyState icon={<Clock className="size-6" />} title="No cron jobs" text="Add one below. Each job runs as this project's user with its resource limits." />
        ) : (
          <ul className="divide-y divide-[var(--border)]">
            {q.data.map((j) => (
              <li key={j.id} className="space-y-2 py-3" data-testid={`cron-${j.id}`}>
                <div className="flex flex-wrap items-center gap-2">
                  <code className="rounded bg-[var(--hover)] px-1.5 py-0.5 font-mono text-xs">{j.schedule}</code>
                  <code className="font-mono text-sm">{j.command}</code>
                  {resultBadge(j)}
                </div>
                <p className="text-xs text-[var(--muted)]">
                  {j.last_run ? `Last run ${formatTime(j.last_run)}. ` : ""}{j.enabled && j.next_run ? `Next run ${formatTime(j.next_run)}.` : ""}
                </p>
                <div className="flex flex-wrap gap-1">
                  <Button variant="ghost" onClick={() => run.mutate(j.id)} loading={run.isPending && run.variables === j.id}><Play className="size-4" /> Run now</Button>
                  <Button variant="ghost" onClick={() => onShowLog(j.id)}>Log</Button>
                  <Button variant="ghost" onClick={() => setEdit(edit === j.id ? null : j.id)}><Pencil className="size-4" /> Edit</Button>
                  <Toggle id={`cron-on-${j.id}`} label="On" checked={j.enabled} onChange={() => toggle.mutate(j)} />
                  <Button variant="ghost" className="text-danger" aria-label={`Delete job ${j.id}`} onClick={() => setDel(j)}><Trash2 className="size-4" /></Button>
                </div>
                {edit === j.id && <div className="rounded-[var(--r-ctl)] border border-[var(--border)] p-3"><JobForm site={site} job={j} onDone={done} /></div>}
              </li>
            ))}
          </ul>
        )}
        {run.error || toggle.error ? <ErrorBox error={run.error || toggle.error} /> : null}
      </Card>
      <Card>
        <CardTitle>Add a cron job</CardTitle>
        <JobForm key={q.data?.length ?? 0} site={site} onDone={done} />
      </Card>
      <ConfirmDialog open={!!del} onClose={() => setDel(null)} title="Delete cron job" word="delete" action="Delete job"
        text={del ? `Stop running "${del.command}" (${del.schedule})?` : ""} onConfirm={() => remove.mutate(del!.id)} loading={remove.isPending} error={remove.error} />
    </div>
  );
}

// ---- logs ----

export type LogSel = { source: string; id?: number };

function sourcesFor(site: Site, jobs: CronJobView[]): { key: string; label: string; sel: LogSel }[] {
  const out: { key: string; label: string; sel: LogSel }[] = [];
  if (isApp(site.kind)) out.push({ key: "app", label: site.kind === "bot" ? "Bot output" : "App output", sel: { source: "app" } });
  if (site.kind !== "bot") {
    out.push({ key: "nginx_access", label: "Nginx access", sel: { source: "nginx_access" } });
    out.push({ key: "nginx_error", label: "Nginx errors", sel: { source: "nginx_error" } });
  }
  if (site.php) {
    out.push({ key: "php_error", label: "PHP / OpenLiteSpeed errors", sel: { source: "php_error" } });
    out.push({ key: "php_access", label: "OpenLiteSpeed access", sel: { source: "php_access" } });
  }
  for (const j of jobs) out.push({ key: `cron-${j.id}`, label: `Cron: ${j.command.slice(0, 40)}`, sel: { source: "cron", id: j.id } });
  return out;
}

export function LogsTab({ site, initial }: { site: Site; initial?: LogSel }) {
  const jobs = useQuery({ queryKey: ["cron", site.name], queryFn: () => api.get<CronJobView[]>(`/sites/${site.name}/cron`) });
  const sources = useMemo(() => sourcesFor(site, jobs.data ?? []), [site, jobs.data]);
  const want = initial ? (initial.source === "cron" ? `cron-${initial.id}` : initial.source) : null;
  const [key, setKey] = useState(want ?? sources[0]?.key ?? "nginx_access");
  const applied = useRef(false);
  useEffect(() => {
    if (applied.current || !want) return;
    if (sources.some((s) => s.key === want)) {
      setKey(want);
      applied.current = true;
    }
  }, [want, sources]);
  const src = sources.find((s) => s.key === key) ?? sources[0];
  const [lines, setLines] = useState(200);
  const [follow, setFollow] = useState(true);
  const [search, setSearch] = useState("");
  const [filter, setFilter] = useState("");
  const qs = src ? `source=${src.sel.source}${src.sel.id ? `&id=${src.sel.id}` : ""}` : "";
  const q = useQuery({
    queryKey: ["log", site.name, qs, lines, filter],
    queryFn: () => api.get<{ text: string }>(`/sites/${site.name}/log?${qs}&lines=${lines}${filter ? `&filter=${enc(filter)}` : ""}`),
    refetchInterval: follow ? 2000 : false,
    enabled: !!src,
  });
  const pre = useRef<HTMLPreElement>(null);
  useEffect(() => { if (follow && pre.current) pre.current.scrollTop = pre.current.scrollHeight; }, [q.data, follow]);
  return (
    <Card>
      <CardTitle action={
        <div className="flex items-center gap-1">
          <a aria-label="Download log" href={`/api/sites/${site.name}/log/download?${qs}`} download className="inline-flex size-[var(--ctl-h)] items-center justify-center rounded-[var(--r-ctl)] hover:bg-[var(--hover)]"><Download className="size-4" /></a>
          <Button variant="ghost" aria-label="Refresh logs" onClick={() => q.refetch()} loading={q.isFetching}><RefreshCw className="size-4" /></Button>
        </div>
      }>Logs</CardTitle>
      <div className="mb-3 grid gap-2 sm:grid-cols-[1fr_auto]">
        <Select aria-label="Log" value={src?.key} onChange={(e) => setKey(e.target.value)}>
          {sources.map((s) => <option key={s.key} value={s.key}>{s.label}</option>)}
        </Select>
        <Select aria-label="Lines" value={lines} onChange={(e) => setLines(Number(e.target.value))} className="sm:w-32">
          {[100, 200, 500, 1000, 2000, 5000].map((n) => <option key={n} value={n}>{n} lines</option>)}
        </Select>
      </div>
      <form className="mb-3 flex gap-2" onSubmit={(e) => { e.preventDefault(); setFilter(search.trim()); }}>
        <Input aria-label="Search logs" placeholder="Show only lines containing..." value={search} onChange={(e) => setSearch(e.target.value)} />
        <Button type="submit" variant="ghost" aria-label="Search"><Search className="size-4" /></Button>
        {filter && <Button type="button" variant="ghost" onClick={() => { setSearch(""); setFilter(""); }}>Clear</Button>}
      </form>
      <div className="mb-3"><Toggle id="follow" checked={follow} onChange={setFollow} label="Live (refresh every 2 seconds)" /></div>
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : (
        <pre ref={pre} data-testid="app-logs" className={cn("max-h-[60vh] min-h-40 overflow-auto rounded-[var(--r-ctl)] bg-neutral-950 p-3 font-mono text-xs leading-relaxed whitespace-pre-wrap text-neutral-200")}>
          {q.data ? q.data.text || (filter ? "No matching lines." : "No output yet.") : "Loading..."}
        </pre>
      )}
    </Card>
  );
}
