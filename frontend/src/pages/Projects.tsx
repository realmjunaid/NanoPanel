import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { FolderGit2, Globe, Plus } from "lucide-react";
import { api, type Site } from "../lib/api";
import { Badge, Card, EmptyState, ErrorBox, Skeleton } from "../components/ui";
import { PageHeader } from "../components/Layout";
import { KindIcon } from "../components/KindIcon";
import { timeAgo } from "../lib/utils";

export function NewProjectLink({ className = "" }: { className?: string }) {
  return (
    <Link to="/projects/new" className={`inline-flex min-h-11 items-center justify-center gap-2 rounded-xl bg-gradient-to-r from-indigo-600 to-violet-600 px-4 text-sm font-medium text-white shadow-sm hover:opacity-95 ${className}`}>
      <Plus className="size-4" /> New Project
    </Link>
  );
}

export function ProjectsPage() {
  const q = useQuery({ queryKey: ["sites"], queryFn: () => api.get<Site[]>("/sites") });
  return (
    <>
      <PageHeader title="Projects" subtitle="Every site on this server." action={<NewProjectLink />} />
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !q.data ? (
        <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">{[0, 1, 2].map((i) => <Skeleton key={i} className="h-32" />)}</div>
      ) : q.data.length === 0 ? (
        <Card><EmptyState icon={<FolderGit2 className="size-10" />} title="No projects yet" text="Create your first project: WordPress, Laravel, Node.js, Python, a bot or a static site." /></Card>
      ) : (
        <ul className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3" data-testid="projects">
          {q.data.map((s) => (
            <li key={s.name}>
              <Link to="/projects/$name" params={{ name: s.name }} className="block">
                <Card className="transition hover:border-accent/50 hover:shadow-md">
                  <div className="flex items-start gap-3">
                    <KindIcon kind={s.kind} />
                    <div className="min-w-0 flex-1">
                      <p className="truncate font-semibold">{s.name}</p>
                      <p className="flex items-center gap-1 truncate text-sm text-[var(--muted)]"><Globe className="size-3.5" />{s.primary_domain || "no domain (background service)"}</p>
                    </div>
                  </div>
                  <div className="mt-4 flex flex-wrap items-center gap-2">
                    <Badge>{s.kind_label}</Badge>
                    {s.php && <Badge>PHP {s.php}</Badge>}
                    {s.kind === "bot" ? null : s.ssl ? <Badge tone="green">HTTPS</Badge> : <Badge tone="amber">HTTP</Badge>}
                    <span className="ml-auto text-xs text-[var(--muted)]">created {timeAgo(s.created_at)}</span>
                  </div>
                </Card>
              </Link>
            </li>
          ))}
        </ul>
      )}
    </>
  );
}
