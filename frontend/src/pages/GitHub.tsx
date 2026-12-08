// GitHub: token card for Settings, and the GitHub source card on an app's Deploy tab.
import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { FolderGit2 as Github, GitBranch, Rocket } from "lucide-react";
import { api, type ReleaseInfo, type Site } from "../lib/api";
import { Badge, Button, Card, CardTitle, ErrorBox, Field, Input, Select, Skeleton, useToast } from "../components/ui";

interface GithubView { connected: boolean; login: string | null }
interface Repo { full_name: string; private: boolean; default_branch: string }
interface CommitView { sha: string; message: string; author: string; date: string }
interface GitStatus { source: { repo: string; branch: string } | null; connected: boolean; deployed_sha: string | null; commits: CommitView[]; update_available: boolean; error: string | null }

export function GithubSettings() {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["github"], queryFn: () => api.get<GithubView>("/settings/github") });
  const [token, setToken] = useState("");
  const save = useMutation({
    mutationFn: () => api.put<GithubView>("/settings/github", { token }),
    onSuccess: (d) => { qc.setQueryData(["github"], d); setToken(""); toast("ok", `Connected as ${d.login}.`); },
  });
  const remove = useMutation({
    mutationFn: () => api.del<GithubView>("/settings/github"),
    onSuccess: (d) => { qc.setQueryData(["github"], d); toast("ok", "GitHub disconnected."); },
  });
  return (
    <Card>
      <CardTitle icon={<Github className="size-4" />} action={q.data?.connected ? <Badge tone="green">{q.data.login}</Badge> : <Badge>Not connected</Badge>}>GitHub</CardTitle>
      {q.error ? <ErrorBox error={q.error} /> : !q.data ? <Skeleton className="h-24" /> : (
        <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); save.mutate(); }}>
          <p className="text-sm text-[var(--muted)]">
            Create a fine-grained personal access token on GitHub with read-only access to <b>Contents</b> and <b>Metadata</b> for the repositories you deploy.
            It is stored encrypted and only used when you press Deploy.
          </p>
          <Field label="Access token" htmlFor="gh-token" help={q.data.connected ? "A token is saved (hidden). Paste a new one to replace it." : undefined}>
            <Input id="gh-token" type="password" value={token} onChange={(e) => setToken(e.target.value)} autoComplete="off" placeholder="github_pat_..." />
          </Field>
          {save.error || remove.error ? <ErrorBox error={save.error || remove.error} /> : null}
          <div className="flex flex-wrap gap-2">
            <Button type="submit" disabled={!token.trim()} loading={save.isPending}>Save and check</Button>
            {q.data.connected && <Button type="button" variant="ghost" onClick={() => remove.mutate()} loading={remove.isPending}>Disconnect</Button>}
          </div>
        </form>
      )}
    </Card>
  );
}

function SourcePicker({ site, current, onSaved }: { site: Site; current: GitStatus["source"]; onSaved: () => void }) {
  const toast = useToast();
  const repos = useQuery({ queryKey: ["gh-repos"], queryFn: () => api.get<Repo[]>("/github/repos") });
  const [repo, setRepo] = useState(current?.repo ?? "");
  const [branch, setBranch] = useState(current?.branch ?? "");
  const [owner, name] = repo.split("/");
  const branches = useQuery({ queryKey: ["gh-branches", repo], queryFn: () => api.get<string[]>(`/github/repos/${owner}/${name}/branches`), enabled: !!owner && !!name });
  const save = useMutation({ mutationFn: () => api.put(`/sites/${site.name}/git`, { repo, branch }), onSuccess: () => { onSaved(); toast("ok", "Repository saved."); } });
  return (
    <form className="space-y-3" onSubmit={(e) => { e.preventDefault(); save.mutate(); }}>
      {repos.error ? <ErrorBox error={repos.error} /> : null}
      <Field label="Repository" htmlFor="gh-repo">
        <Select id="gh-repo" value={repo} onChange={(e) => { setRepo(e.target.value); setBranch(repos.data?.find((r) => r.full_name === e.target.value)?.default_branch ?? ""); }}>
          <option value="">{repos.isLoading ? "Loading..." : "Choose a repository"}</option>
          {repos.data?.map((r) => <option key={r.full_name} value={r.full_name}>{r.full_name}{r.private ? " (private)" : ""}</option>)}
        </Select>
      </Field>
      <Field label="Branch" htmlFor="gh-branch">
        <Select id="gh-branch" value={branch} onChange={(e) => setBranch(e.target.value)} disabled={!repo}>
          {branch && !branches.data?.includes(branch) && <option value={branch}>{branch}</option>}
          {branches.data?.map((b) => <option key={b} value={b}>{b}</option>)}
        </Select>
      </Field>
      {save.error ? <ErrorBox error={save.error} /> : null}
      <Button type="submit" disabled={!repo || !branch} loading={save.isPending}>Use this repository</Button>
    </form>
  );
}

/** GitHub source card on the Deploy tab. Manual deploys only. */
export function GithubDeploy({ site, running, onStarted }: { site: Site; running: boolean; onStarted: (r: ReleaseInfo) => void }) {
  const q = useQuery({ queryKey: ["git", site.name], queryFn: () => api.get<GitStatus>(`/sites/${site.name}/git`) });
  const [picking, setPicking] = useState(false);
  const [sha, setSha] = useState("");
  const deploy = useMutation({
    mutationFn: () => api.post<ReleaseInfo>(`/sites/${site.name}/git/deploy`, sha ? { sha } : {}),
    onSuccess: (r) => { onStarted(r); q.refetch(); },
  });
  const unlink = useMutation({ mutationFn: () => api.del(`/sites/${site.name}/git`), onSuccess: () => q.refetch() });
  const s = q.data;
  return (
    <Card>
      <CardTitle icon={<Github className="size-4" />} action={s?.update_available ? <Badge tone="amber">Update available</Badge> : null}>Deploy from GitHub</CardTitle>
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !s ? <Skeleton className="h-16" /> : !s.connected ? (
        <p className="text-sm text-[var(--muted)]">Connect GitHub with an access token in <Link to="/settings" className="text-accent">Settings</Link> first.</p>
      ) : !s.source || picking ? (
        <SourcePicker site={site} current={s.source} onSaved={() => { setPicking(false); q.refetch(); }} />
      ) : (
        <div className="space-y-3" data-testid="git-source">
          <p className="flex flex-wrap items-center gap-2 text-sm">
            <span className="font-mono font-medium">{s.source.repo}</span>
            <span className="flex items-center gap-1 text-[var(--muted)]"><GitBranch className="size-4" />{s.source.branch}</span>
            <Button variant="ghost" onClick={() => setPicking(true)}>Change</Button>
            <Button variant="ghost" onClick={() => unlink.mutate()} loading={unlink.isPending}>Unlink</Button>
          </p>
          {s.error && <p className="text-sm text-amber-600">{s.error}</p>}
          {s.commits.length > 0 && (
            <Field label="Commit" htmlFor="gh-commit">
              <Select id="gh-commit" value={sha} onChange={(e) => setSha(e.target.value)}>
                <option value="">Newest on {s.source.branch}: {s.commits[0].sha.slice(0, 7)} {s.commits[0].message}</option>
                {s.commits.map((c) => (
                  <option key={c.sha} value={c.sha}>{c.sha.slice(0, 7)} {c.message}{c.sha === s.deployed_sha ? " (live)" : ""}</option>
                ))}
              </Select>
            </Field>
          )}
          {deploy.error ? <ErrorBox error={deploy.error} /> : null}
          <Button onClick={() => deploy.mutate()} loading={deploy.isPending} disabled={running}><Rocket className="size-4" /> Deploy</Button>
          <p className="text-xs text-[var(--muted)]">Nothing is deployed automatically: the panel only asks GitHub when this page opens and when you press Deploy.</p>
        </div>
      )}
    </Card>
  );
}
