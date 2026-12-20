// GitHub: connection card for Settings (GitHub App, or a token), and the GitHub source card on an app's Deploy tab.
import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { FolderGit2 as Github, GitBranch, Rocket } from "lucide-react";
import { api, type ReleaseInfo, type Site } from "../lib/api";
import { SettingsHead } from "../components/SettingsCard";
import { Badge, Button, Card, CardTitle, ErrorBox, Field, Input, Select, Skeleton, useToast } from "../components/ui";

interface GithubView { connected: boolean; login: string | null; method: "app" | "token" | null; app: { slug: string; installed: boolean } | null }
interface Repo { full_name: string; private: boolean; default_branch: string }
interface CommitView { sha: string; message: string; author: string; date: string }
interface GitStatus { source: { repo: string; branch: string } | null; connected: boolean; deployed_sha: string | null; commits: CommitView[]; update_available: boolean; error: string | null }

const BACK_ERRORS: Record<string, string> = {
  state: "That GitHub step expired or was opened twice. Press Connect GitHub again.",
  exchange: "GitHub did not hand the app over to the panel. Press Connect GitHub again.",
  install: "GitHub did not confirm the installation. Press Install on GitHub again.",
};

/** The browser must POST the manifest to GitHub itself (that is how GitHub's app creation works). */
function postTo(action: string, fields: Record<string, string>) {
  const f = document.createElement("form");
  f.method = "post";
  f.action = action;
  for (const [k, v] of Object.entries(fields)) {
    const i = document.createElement("input");
    i.type = "hidden";
    i.name = k;
    i.value = v;
    f.appendChild(i);
  }
  document.body.appendChild(f);
  f.submit();
}

export function GithubSettings() {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["github"], queryFn: () => api.get<GithubView>("/settings/github") });
  const [token, setToken] = useState("");
  const [name, setName] = useState("");
  const [org, setOrg] = useState("");

  // GitHub sends the browser back to /settings?github=connected or ?github_error=...
  useEffect(() => {
    const p = new URLSearchParams(window.location.search);
    const err = p.get("github_error");
    if (p.get("github") === "connected") toast("ok", "GitHub is connected.");
    else if (err) toast("error", BACK_ERRORS[err] ?? "GitHub could not be connected.");
    if (p.has("github") || p.has("github_error")) {
      p.delete("github");
      p.delete("github_error");
      const rest = p.toString();
      window.history.replaceState(null, "", window.location.pathname + (rest ? `?${rest}` : ""));
      qc.invalidateQueries({ queryKey: ["github"] });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const connect = useMutation({
    mutationFn: () => api.post<{ action_url: string; manifest: string }>("/github/app/manifest", { origin: window.location.origin, name: name.trim() || undefined, org: org.trim() || undefined }),
    onSuccess: (m) => postTo(m.action_url, { manifest: m.manifest }),
  });
  const install = useMutation({
    mutationFn: () => api.post<{ url: string }>("/github/app/install"),
    onSuccess: (d) => window.location.assign(d.url),
  });
  const save = useMutation({
    mutationFn: () => api.put<GithubView>("/settings/github", { token }),
    onSuccess: (d) => { qc.setQueryData(["github"], d); setToken(""); toast("ok", `Connected as ${d.login}.`); },
  });
  const remove = useMutation({
    mutationFn: () => api.del<GithubView>("/settings/github"),
    onSuccess: (d) => { qc.setQueryData(["github"], d); toast("ok", "GitHub disconnected."); },
  });
  const d = q.data;
  const err = connect.error || install.error || save.error || remove.error;
  return (
    <Card>
      <SettingsHead icon={<Github />} title="GitHub" text="Deploy projects from your repositories. Read-only, and only when you press Deploy."
        status={d ? (d.connected ? <Badge tone="green">{d.login}</Badge> : d.app ? <Badge tone="amber">Not installed yet</Badge> : <Badge>Not connected</Badge>) : null} />
      {q.error ? <ErrorBox error={q.error} /> : !d ? <Skeleton className="h-24" /> : (
        <div className="space-y-4">
          {d.method === "app" && d.app ? (
            <>
              <p className="text-sm text-[var(--muted)]">
                Connected through your GitHub App <span className="font-mono">{d.app.slug}</span>. NanoPanel can read the repositories you chose (read-only), and only when you press Deploy.
                Nothing is deployed automatically.
              </p>
              <div className="flex flex-wrap gap-2">
                <Button variant="secondary" onClick={() => install.mutate()} loading={install.isPending}>Add or remove repositories</Button>
                <Button variant="ghost" onClick={() => remove.mutate()} loading={remove.isPending}>Disconnect</Button>
              </div>
              <p className="text-xs text-[var(--muted)]">Disconnecting only makes the panel forget the app. To delete it completely, remove the app in your GitHub settings under Developer settings, GitHub Apps.</p>
            </>
          ) : d.app && !d.app.installed ? (
            <>
              <p className="text-sm text-[var(--muted)]">
                The GitHub App <span className="font-mono">{d.app.slug}</span> is created. One step is left: install it and choose <b>all repositories</b> or only some.
              </p>
              <div className="flex flex-wrap gap-2">
                <Button onClick={() => install.mutate()} loading={install.isPending}>Install on GitHub</Button>
                <Button variant="ghost" onClick={() => remove.mutate()} loading={remove.isPending}>Start over</Button>
              </div>
            </>
          ) : d.method === "token" ? (
            <p className="text-sm text-[var(--muted)]">Connected with an access token (hidden). You can switch to a GitHub App below, or paste a new token to replace it.</p>
          ) : (
            <>
              <p className="text-sm text-[var(--muted)]">
                Press <b>Connect GitHub</b>. GitHub asks you to create a small private app for this panel (read-only access to <b>Contents</b> and <b>Metadata</b>, no webhook),
                then to install it on all or some of your repositories. You are brought back here and can pick any of them when you deploy.
              </p>
            </>
          )}
          {!d.connected && !(d.app && !d.app.installed) || d.method === "token" ? (
            <>
              <details className="text-sm">
                <summary className="cursor-pointer text-[var(--muted)]">Options for the app (name, organization)</summary>
                <div className="mt-3 grid gap-3 sm:grid-cols-2">
                  <Field label="App name on GitHub" htmlFor="gh-app-name" help="Optional. Must be unique on GitHub.">
                    <Input id="gh-app-name" value={name} onChange={(e) => setName(e.target.value)} placeholder="NanoPanel-xxxx" maxLength={34} />
                  </Field>
                  <Field label="Organization" htmlFor="gh-app-org" help="Optional. Leave empty to create it under your own account.">
                    <Input id="gh-app-org" value={org} onChange={(e) => setOrg(e.target.value)} placeholder="my-org" maxLength={39} />
                  </Field>
                </div>
              </details>
              <div className="flex flex-wrap items-center gap-2">
                <Button onClick={() => connect.mutate()} loading={connect.isPending}>{d.method === "token" ? "Switch to a GitHub App" : "Connect GitHub"}</Button>
                {d.method === "token" && <Button variant="ghost" onClick={() => remove.mutate()} loading={remove.isPending}>Disconnect</Button>}
              </div>
              <details className="text-sm">
                <summary className="cursor-pointer text-[var(--muted)]">Use an access token instead</summary>
                <form className="mt-3 space-y-3" onSubmit={(e) => { e.preventDefault(); save.mutate(); }}>
                  <p className="text-[var(--muted)]">Create a fine-grained personal access token on GitHub with read-only access to <b>Contents</b> and <b>Metadata</b>. It is stored encrypted.</p>
                  <Field label="Access token" htmlFor="gh-token" help={d.method === "token" ? "A token is saved (hidden). Paste a new one to replace it." : undefined}>
                    <Input id="gh-token" type="password" value={token} onChange={(e) => setToken(e.target.value)} autoComplete="off" placeholder="github_pat_..." />
                  </Field>
                  <Button type="submit" variant="secondary" disabled={!token.trim()} loading={save.isPending}>Save and check</Button>
                </form>
              </details>
            </>
          ) : null}
          {err ? <ErrorBox error={err} /> : null}
        </div>
      )}
    </Card>
  );
}

function SourcePicker({ site, current, onSaved }: { site: Site; current: GitStatus["source"]; onSaved: () => void }) {
  const toast = useToast();
  const repos = useQuery({ queryKey: ["gh-repos"], queryFn: () => api.get<Repo[]>("/github/repos") });
  const [repo, setRepo] = useState(current?.repo ?? "");
  const [branch, setBranch] = useState(current?.branch ?? "");
  useEffect(() => {
    setRepo(current?.repo ?? "");
    setBranch(current?.branch ?? "");
  }, [current?.repo, current?.branch]);
  const [owner, name] = repo.split("/");
  const branches = useQuery({ queryKey: ["gh-branches", repo], queryFn: () => api.get<string[]>(`/github/repos/${owner}/${name}/branches`), enabled: !!owner && !!name });
  const save = useMutation({ mutationFn: () => api.put(`/sites/${site.name}/git`, { repo, branch }), onSuccess: () => { onSaved(); toast("ok", "Repository saved."); } });
  const changed = repo !== (current?.repo ?? "") || branch !== (current?.branch ?? "");
  return (
    <form className="space-y-3" onSubmit={(e) => { e.preventDefault(); save.mutate(); }}>
      {repos.error ? <ErrorBox error={repos.error} /> : null}
      <Field label="Repository" htmlFor="gh-repo">
        <Select id="gh-repo" value={repo} onChange={(e) => { setRepo(e.target.value); setBranch(repos.data?.find((r) => r.full_name === e.target.value)?.default_branch ?? ""); }}>
          <option value="">{repos.isLoading ? "Loading..." : "Choose a repository"}</option>
          {repo && !repos.data?.some((r) => r.full_name === repo) && <option value={repo}>{repo}</option>}
          {repos.data?.map((r) => <option key={r.full_name} value={r.full_name}>{r.full_name}{r.private ? " (private)" : ""}</option>)}
        </Select>
      </Field>
      <Field label="Branch" htmlFor="gh-branch">
        <Select id="gh-branch" value={branch} onChange={(e) => setBranch(e.target.value)} disabled={!repo}>
          {!branch && <option value="">Choose a branch</option>}
          {branch && !branches.data?.includes(branch) && <option value={branch}>{branch}</option>}
          {branches.data?.map((b) => <option key={b} value={b}>{b}</option>)}
        </Select>
      </Field>
      {save.error ? <ErrorBox error={save.error} /> : null}
      {(changed || !current) && <Button type="submit" disabled={!repo || !branch || !changed} loading={save.isPending}>Save</Button>}
    </form>
  );
}

/** GitHub source card on the Deploy tab. Manual deploys only. */
export function GithubDeploy({ site, running, onStarted }: { site: Site; running: boolean; onStarted: (r: ReleaseInfo) => void }) {
  const q = useQuery({ queryKey: ["git", site.name], queryFn: () => api.get<GitStatus>(`/sites/${site.name}/git`) });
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
        <p className="text-sm text-[var(--muted)]">Connect GitHub in <Link to="/settings" className="text-accent">Settings</Link> first.</p>
      ) : (
        <div className="space-y-4">
          <SourcePicker site={site} current={s.source} onSaved={() => q.refetch()} />
          {s.source && (
            <div className="space-y-3 border-t border-[var(--border)] pt-4" data-testid="git-source">
              <p className="flex flex-wrap items-center gap-2 text-sm">
                <span className="font-mono font-medium">{s.source.repo}</span>
                <span className="flex items-center gap-1 text-[var(--muted)]"><GitBranch className="size-4" />{s.source.branch}</span>
                <a href={`https://github.com/${s.source.repo}`} target="_blank" rel="noreferrer noopener" className="text-accent">View repository ↗</a>
                <Button variant="ghost" onClick={() => unlink.mutate()} loading={unlink.isPending}>Unlink</Button>
              </p>
              {s.error && <p className="text-sm text-warn">{s.error}</p>}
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
        </div>
      )}
    </Card>
  );
}
