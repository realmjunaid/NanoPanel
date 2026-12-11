import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useNavigate } from "@tanstack/react-router";
import { Folder as FolderIcon, FolderGit2, FolderPlus, Globe, Pencil, Plus, Trash2 } from "lucide-react";
import { api, type Folder, type Site } from "../lib/api";
import { Badge, Button, Card, Dialog, EmptyState, ErrorBox, Field, Input, Skeleton, Table, TBody, TCell, THead, TRow, useToast } from "../components/ui";
import { kindColor } from "../lib/brand";
import { PageHeader } from "../components/Layout";
import { KindIcon } from "../components/KindIcon";
import { botLabel } from "../components/BotPlatform";
import { timeAgo } from "../lib/utils";
import { ContainerList } from "./Containers";
import type { ContainerProject } from "../lib/api";

export function NewProjectLink({ className = "", folder }: { className?: string; folder?: string }) {
  return (
    <Link to="/projects/new" search={folder ? { folder } : {}} className={`inline-flex min-h-[var(--ctl-h)] items-center justify-center gap-2 rounded-[var(--r-ctl)] bg-accent px-3.5 text-sm font-medium text-white shadow-[0_1px_2px_rgb(0_0_0/0.12)] transition-[background-color,transform] duration-150 hover:bg-[color-mix(in_srgb,var(--accent)_88%,black)] active:scale-[0.98] ${className}`}>
      <Plus className="size-4" /> New Project
    </Link>
  );
}

function typeLabel(s: Site) {
  return s.kind === "bot" ? botLabel(s.bot_platform, s.kind_label) : s.kind_label;
}
function SiteColor(s: Site) {
  return kindColor(s.kind, !!s.app?.node, s.bot_platform);
}
function Access({ s }: { s: Site }) {
  if (s.kind === "bot") return <Badge>Service</Badge>;
  return s.ssl ? <Badge tone="green">HTTPS</Badge> : <Badge tone="amber">HTTP</Badge>;
}

function SiteCard({ s }: { s: Site }) {
  return (
    <Link to="/projects/$name" params={{ name: s.name }} className="block">
      <Card className="transition-[border-color,transform,box-shadow] duration-200 hover:-translate-y-0.5 hover:border-[color-mix(in_srgb,var(--fg)_18%,var(--border))] hover:shadow-[0_6px_20px_-8px_rgb(0_0_0/0.12)]">
        <div className="flex items-start gap-3">
          <KindIcon kind={s.kind} platform={s.bot_platform} node={!!s.app?.node} />
          <div className="min-w-0 flex-1">
            <p className="truncate font-semibold tracking-[-0.01em]">{s.display_name}{s.display_name !== s.name && <span className="ml-2 font-mono text-xs font-normal text-[var(--muted)]">{s.name}</span>}</p>
            <p className="flex items-center gap-1 truncate font-mono text-xs text-[var(--muted)]"><Globe className="size-3.5 shrink-0" />{s.primary_domain || "no domain (background service)"}</p>
          </div>
        </div>
        <div className="mt-4 flex flex-wrap items-center gap-2">
          <Badge color={SiteColor(s)}>{typeLabel(s)}</Badge>
          {s.php && <Badge>PHP {s.php}</Badge>}
          <Access s={s} />
          <span className="ml-auto text-xs text-[var(--muted)]">created {timeAgo(s.created_at)}</span>
        </div>
      </Card>
    </Link>
  );
}

/** True on screens at least `px` wide (follows resizes). */
function useWide(px = 768) {
  const q = `(min-width: ${px}px)`;
  const [wide, setWide] = useState(() => typeof window !== "undefined" && window.matchMedia(q).matches);
  useEffect(() => {
    const m = window.matchMedia(q);
    const h = () => setWide(m.matches);
    m.addEventListener("change", h);
    return () => m.removeEventListener("change", h);
  }, [q]);
  return wide;
}

/** Projects as a table on wide screens, as cards on phones. */
function Grid({ sites, testId }: { sites: Site[]; testId?: string }) {
  const wide = useWide();
  const nav = useNavigate();
  if (!wide) {
    return (
      <ul className="np-stagger grid gap-3" data-testid={testId}>
        {sites.map((s, i) => <li key={s.name} style={{ "--i": i } as React.CSSProperties}><SiteCard s={s} /></li>)}
      </ul>
    );
  }
  return (
    <div data-testid={testId}>
      <Table>
        <THead><tr><th>Name</th><th>Type</th><th>Access</th><th className="text-right">Created</th></tr></THead>
        <TBody stagger>
          {sites.map((s, i) => (
            <TRow key={s.name} i={i} className="cursor-pointer" onClick={(e) => { if (!(e.target as HTMLElement).closest("a")) nav({ to: "/projects/$name", params: { name: s.name } }); }}>
              <TCell>
                <div className="flex min-w-0 items-center gap-3">
                  <KindIcon kind={s.kind} platform={s.bot_platform} node={!!s.app?.node} className="size-8 [&>svg]:size-4" />
                  <div className="min-w-0">
                    <Link to="/projects/$name" params={{ name: s.name }} className="block truncate font-medium hover:underline">{s.display_name}</Link>
                    <p className="truncate font-mono text-xs text-[var(--muted)]">{[s.display_name !== s.name ? s.name : "", s.primary_domain].filter(Boolean).join(" · ") || "background service"}</p>
                  </div>
                </div>
              </TCell>
              <TCell><div className="flex flex-wrap gap-1.5"><Badge color={SiteColor(s)}>{typeLabel(s)}</Badge>{s.php && <Badge>PHP {s.php}</Badge>}</div></TCell>
              <TCell><Access s={s} /></TCell>
              <TCell className="np-num text-right text-xs whitespace-nowrap text-[var(--muted)]">{timeAgo(s.created_at)}</TCell>
            </TRow>
          ))}
        </TBody>
      </Table>
    </div>
  );
}

/** Create (no `edit`) or rename a folder. */
function FolderDialog({ open, onClose, edit }: { open: boolean; onClose: () => void; edit?: Folder }) {
  const qc = useQueryClient();
  const toast = useToast();
  const [name, setName] = useState(edit?.name ?? "");
  const [desc, setDesc] = useState(edit?.description ?? "");
  const m = useMutation({
    mutationFn: () => edit ? api.put(`/folders/${encodeURIComponent(edit.name)}`, { name, description: desc }) : api.post("/folders", { name, description: desc }),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["folders"] });
      qc.invalidateQueries({ queryKey: ["sites"] });
      toast("ok", edit ? "Folder saved." : `Folder ${name.trim()} created.`);
      onClose();
      if (!edit) { setName(""); setDesc(""); }
    },
  });
  return (
    <Dialog open={open} onClose={onClose} title={edit ? `Edit ${edit.name}` : "New folder"}>
      <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); m.mutate(); }}>
        <Field label="Folder name" htmlFor="folder-name" help="For example a client or a product: Client A, My Shop, Bots.">
          <Input id="folder-name" value={name} onChange={(e) => setName(e.target.value)} autoFocus required maxLength={40} />
        </Field>
        <Field label="Description (optional)" htmlFor="folder-desc">
          <Input id="folder-desc" value={desc} onChange={(e) => setDesc(e.target.value)} maxLength={200} />
        </Field>
        {m.error && <ErrorBox error={m.error} />}
        <div className="flex justify-end gap-2">
          <Button type="button" variant="ghost" onClick={onClose}>Cancel</Button>
          <Button type="submit" loading={m.isPending} disabled={!name.trim()}>{edit ? "Save" : "Create folder"}</Button>
        </div>
      </form>
    </Dialog>
  );
}

function FolderSection({ f, sites }: { f: Folder; sites: Site[] }) {
  const qc = useQueryClient();
  const toast = useToast();
  const [edit, setEdit] = useState(false);
  const [del, setDel] = useState(false);
  const remove = useMutation({
    mutationFn: () => api.del(`/folders/${encodeURIComponent(f.name)}`),
    onSuccess: () => { qc.invalidateQueries({ queryKey: ["folders"] }); qc.invalidateQueries({ queryKey: ["sites"] }); toast("ok", `Folder ${f.name} deleted.`); setDel(false); },
  });
  return (
    <section className="space-y-3" data-testid={`folder-${f.name}`}>
      <div className="flex flex-wrap items-center gap-2">
        <FolderIcon className="size-4 text-[var(--muted)]" />
        <h2 className="text-[15px] font-semibold tracking-[-0.01em]">{f.name}</h2>
        <span className="text-sm text-[var(--muted)]">{sites.length} {sites.length === 1 ? "project" : "projects"}</span>
        {f.description && <span className="w-full text-sm text-[var(--muted)] sm:w-auto">· {f.description}</span>}
        <div className="ml-auto flex gap-1">
          <NewProjectLink folder={f.name} className="!min-h-8 !px-2.5 !text-xs" />
          <Button variant="ghost" aria-label={`Edit folder ${f.name}`} onClick={() => setEdit(true)}><Pencil className="size-4" /></Button>
          <Button variant="ghost" aria-label={`Delete folder ${f.name}`} onClick={() => setDel(true)}><Trash2 className="size-4" /></Button>
        </div>
      </div>
      {sites.length ? <Grid sites={sites} /> : (
        <Card><p className="text-sm text-[var(--muted)]">Empty folder. Create a project here, or move one in from its Settings tab.</p></Card>
      )}
      <FolderDialog open={edit} onClose={() => setEdit(false)} edit={f} />
      <Dialog open={del} onClose={() => setDel(false)} title={`Delete folder ${f.name}`}>
        <p className="mb-4 text-sm">Only the folder goes away. {sites.length ? `Its ${sites.length} project(s) stay and move to "No folder".` : ""}</p>
        {remove.error && <ErrorBox error={remove.error} />}
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={() => setDel(false)}>Cancel</Button>
          <Button variant="danger" loading={remove.isPending} onClick={() => remove.mutate()}>Delete folder</Button>
        </div>
      </Dialog>
    </section>
  );
}

export function ProjectsPage() {
  const q = useQuery({ queryKey: ["sites"], queryFn: () => api.get<Site[]>("/sites") });
  const folders = useQuery({ queryKey: ["folders"], queryFn: () => api.get<Folder[]>("/folders") });
  const containers = useQuery({ queryKey: ["containers"], queryFn: () => api.get<ContainerProject[]>("/containers") });
  const [newFolder, setNewFolder] = useState(false);
  const fl = folders.data ?? [];
  const loose = (q.data ?? []).filter((s) => !s.folder || !fl.some((f) => f.name === s.folder));
  return (
    <>
      <PageHeader title="Projects" subtitle="Every site and app on this server, grouped in folders." action={
        <div className="flex gap-2">
          <Button variant="ghost" onClick={() => setNewFolder(true)}><FolderPlus className="size-4" /> New folder</Button>
          <NewProjectLink />
        </div>
      } />
      <FolderDialog open={newFolder} onClose={() => setNewFolder(false)} />
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !q.data || folders.isPending ? (
        <Skeleton className="h-48" />
      ) : q.data.length === 0 && fl.length === 0 && !containers.data?.length ? (
        <Card><EmptyState icon={<FolderGit2 />} title="No projects yet" text="Create your first project: WordPress, Laravel, Node.js, Python, a bot, a static site, a Compose app or an AI agent. Folders keep them grouped, for example one per client." /></Card>
      ) : (
        <div className="space-y-8">
          {fl.map((f) => <FolderSection key={f.name} f={f} sites={q.data!.filter((s) => s.folder === f.name)} />)}
          {loose.length > 0 && (
            <section className="space-y-3">
              {fl.length > 0 && <h2 className="text-[15px] font-semibold tracking-[-0.01em] text-[var(--muted)]">No folder</h2>}
              <Grid sites={loose} testId="projects" />
            </section>
          )}
          {!!containers.data?.length && <ContainerList items={containers.data} />}
        </div>
      )}
    </>
  );
}
