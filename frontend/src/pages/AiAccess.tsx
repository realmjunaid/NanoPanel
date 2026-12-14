import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { BookOpen, Bot, Copy, ExternalLink, KeyRound, Plug, ShieldAlert, Trash2 } from "lucide-react";
import { api, type AiKey, type AiKeyCreated, type AiScope } from "../lib/api";
import { Badge, Button, Card, CardTitle, ConfirmDialog, Dialog, EmptyState, ErrorBox, Field, Input, Select, Skeleton, Tabs, useToast } from "../components/ui";
import { PageHeader } from "../components/Layout";
import { formatTime, timeAgo } from "../lib/utils";
import { Logo } from "../components/KindIcon";
import type { LogoName } from "../components/logos";

const SCOPES: { value: AiScope; label: string; text: string }[] = [
  { value: "read", label: "Read", text: "Look only: projects, logs, metrics, status. No secrets, no changes." },
  { value: "operate", label: "Operate", text: "Also create, deploy, restart, env vars, containers up/down, SSL, backups, databases. Cannot delete." },
  { value: "full", label: "Full", text: "Everything, including delete, restore and the firewall. Delete still needs the name typed again." },
];

const scopeTone = (s: string) => (s === "full" ? "red" : s === "operate" ? "amber" : "green") as "red" | "amber" | "green";

const CLIENTS = ["Claude Code", "Cursor", "Codex", "Antigravity", "OpenCode", "Hermes Agent", "Other"] as const;
type Client = (typeof CLIENTS)[number];

const CLIENT_LOGO: Partial<Record<Client, LogoName>> = { "Claude Code": "claude", Cursor: "cursor", Codex: "openai", OpenCode: "opencode" };

/** Each agent's own mark next to its name (Hermes ships as an image). */
function ClientLogo({ c }: { c: Client }) {
  const l = CLIENT_LOGO[c];
  if (l) return <Logo name={l} className="size-4" />;
  if (c === "Hermes Agent") return <img src="/logos/hermes.svg" alt="" aria-hidden className="size-4 object-contain" />;
  if (c === "Antigravity") return <img src="/logos/antigravity.webp" alt="" aria-hidden className="size-4 object-contain" />;
  return <Plug className="size-4" aria-hidden />;
}

const SKILL_REPO = "https://github.com/realmjunaid/NanoPanel-Skill";
const SKILL_MIRROR = "https://gitlab.com/realmjunaid/NanoPanel-Skill";

/** Agent id for `npx skills add -a` and the agent's global skills folder (vercel-labs/skills). */
const SKILL_AGENT: Partial<Record<Client, { id: string; dir: string }>> = {
  "Claude Code": { id: "claude-code", dir: "~/.claude/skills" },
  Cursor: { id: "cursor", dir: "~/.cursor/skills" },
  Codex: { id: "codex", dir: "~/.agents/skills" },
  Antigravity: { id: "antigravity", dir: "~/.gemini/config/skills" },
  OpenCode: { id: "opencode", dir: "~/.config/opencode/skills" },
  "Hermes Agent": { id: "hermes-agent", dir: "~/.hermes/skills" },
};

function skillInstall(client: Client): { cmd: string; clone?: string } {
  const a = SKILL_AGENT[client];
  if (!a) return { cmd: "npx skills add realmjunaid/NanoPanel-Skill -g" };
  return { cmd: `npx skills add realmjunaid/NanoPanel-Skill -g -a ${a.id}`, clone: `git clone ${SKILL_REPO} ${a.dir}/nanopanel` };
}

function snippet(client: Client, url: string, key: string): { file?: string; code: string; note?: string } {
  switch (client) {
    case "Claude Code":
      return { code: `claude mcp add --transport http nanopanel ${url} --header "Authorization: Bearer ${key}"`, note: "Run in a terminal. Add --scope user to use it in every project." };
    case "Cursor":
      return { file: "~/.cursor/mcp.json", code: JSON.stringify({ mcpServers: { nanopanel: { url, headers: { Authorization: `Bearer ${key}` } } } }, null, 2) };
    case "Codex":
      return {
        file: "~/.codex/config.toml",
        code: `[mcp_servers.nanopanel]\nurl = "${url}"\nbearer_token_env_var = "NANOPANEL_AI_KEY"`,
        note: `Then set the key in your shell: export NANOPANEL_AI_KEY="${key}"`,
      };
    case "Antigravity":
      return {
        file: "~/.gemini/config/mcp_config.json",
        code: JSON.stringify({ mcpServers: { nanopanel: { serverUrl: url, headers: { Authorization: `Bearer ${key}` } } } }, null, 2),
        note: "In Antigravity: Customizations > Installed > MCP Servers > Copy Config File Path shows this file. For one project only, use <project>/.agents/mcp_config.json.",
      };
    case "OpenCode":
      return { file: "opencode.json", code: JSON.stringify({ $schema: "https://opencode.ai/config.json", mcp: { nanopanel: { type: "remote", url, enabled: true, headers: { Authorization: `Bearer ${key}` } } } }, null, 2) };
    case "Hermes Agent":
      return { file: "~/.hermes/config.yaml", code: `mcp_servers:\n  nanopanel:\n    url: "${url}"\n    headers:\n      Authorization: "Bearer ${key}"` };
    default:
      return { code: `Transport: Streamable HTTP\nURL: ${url}\nHeader: Authorization: Bearer ${key}`, note: "Any MCP client that supports remote (HTTP) servers and custom headers works." };
  }
}

function CopyBlock({ code, label, testId }: { code: string; label: string; testId?: string }) {
  const toast = useToast();
  return (
    <div className="relative">
      <pre data-testid={testId} className="overflow-x-auto rounded-[var(--r-ctl)] border border-[var(--border)] bg-[var(--hover)] p-3 pr-12 font-mono text-xs leading-relaxed whitespace-pre-wrap break-all">{code}</pre>
      <button
        type="button"
        aria-label={label}
        title={label}
        onClick={() => navigator.clipboard?.writeText(code).then(() => toast("ok", "Copied."), () => toast("error", "Copy failed. Select the text and copy it."))}
        className="absolute top-2 right-2 flex size-8 items-center justify-center rounded-[var(--r-ctl)] text-[var(--muted)] hover:bg-[var(--card)] hover:text-[var(--fg)]"
      >
        <Copy className="size-4" />
      </button>
    </div>
  );
}

function NewKey({ onCreated }: { onCreated: (k: AiKeyCreated) => void }) {
  const qc = useQueryClient();
  const [name, setName] = useState("");
  const [scope, setScope] = useState<AiScope>("operate");
  const [days, setDays] = useState("90");
  const m = useMutation({
    mutationFn: () => api.post<AiKeyCreated>("/settings/ai-keys", { name: name.trim(), scope, expires_in_days: days === "never" ? null : Number(days) }),
    onSuccess: (k) => { setName(""); qc.invalidateQueries({ queryKey: ["ai-keys"] }); onCreated(k); },
  });
  return (
    <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); m.mutate(); }}>
      <div className="grid gap-4 sm:grid-cols-3">
        <Field label="Key name" htmlFor="ai-name" help="Which AI or computer uses it.">
          <Input id="ai-name" value={name} onChange={(e) => setName(e.target.value)} placeholder="Claude Code laptop" maxLength={40} required />
        </Field>
        <Field label="Scope" htmlFor="ai-scope">
          <Select id="ai-scope" value={scope} onChange={(e) => setScope(e.target.value as AiScope)}>
            {SCOPES.map((s) => <option key={s.value} value={s.value}>{s.label}</option>)}
          </Select>
        </Field>
        <Field label="Expires" htmlFor="ai-exp">
          <Select id="ai-exp" value={days} onChange={(e) => setDays(e.target.value)}>
            <option value="30">In 30 days</option>
            <option value="90">In 90 days</option>
            <option value="365">In 1 year</option>
            <option value="never">Never</option>
          </Select>
        </Field>
      </div>
      <p className="text-sm text-[var(--muted)]" data-testid="scope-help">{SCOPES.find((s) => s.value === scope)!.text}</p>
      {m.error && <ErrorBox error={m.error} />}
      <Button type="submit" loading={m.isPending} data-testid="create-ai-key"><KeyRound className="size-4" /> Create key</Button>
    </form>
  );
}

function KeyList() {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["ai-keys"], queryFn: () => api.get<AiKey[]>("/settings/ai-keys") });
  const [revoking, setRevoking] = useState<AiKey | null>(null);
  const revoke = useMutation({
    mutationFn: (k: AiKey) => api.del(`/settings/ai-keys/${k.id}`),
    onSuccess: () => { toast("ok", "Key revoked. It stops working now."); setRevoking(null); qc.invalidateQueries({ queryKey: ["ai-keys"] }); },
  });
  if (q.error) return <ErrorBox error={q.error} onRetry={() => q.refetch()} />;
  if (!q.data) return <Skeleton className="h-24" />;
  if (q.data.length === 0) return <EmptyState icon={<KeyRound className="size-5" />} title="No AI keys yet" text="Create one above to connect an AI agent." />;
  const now = Date.now() / 1000;
  return (
    <>
      <ul className="divide-y divide-[var(--border)]" aria-label="AI keys">
        {q.data.map((k) => {
          const expired = k.expires_at !== null && k.expires_at <= now;
          return (
            <li key={k.id} className="flex flex-wrap items-center justify-between gap-3 py-3" data-testid="ai-key-row">
              <div className="min-w-0 space-y-1">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="font-medium">{k.name}</span>
                  <Badge tone={scopeTone(k.scope)}>{k.scope}</Badge>
                  {expired && <Badge tone="red">expired</Badge>}
                </div>
                <p className="text-xs text-[var(--muted)]">
                  <code className="font-mono">{k.prefix}…</code> · created {timeAgo(k.created_at)} · {k.last_used_at ? `last used ${timeAgo(k.last_used_at)}` : "never used"} · {k.expires_at ? (expired ? `expired ${formatTime(k.expires_at)}` : `expires ${formatTime(k.expires_at)}`) : "does not expire"}
                </p>
              </div>
              <Button variant="ghost" size="sm" onClick={() => setRevoking(k)} aria-label={`Revoke ${k.name}`}><Trash2 className="size-4" /> Revoke</Button>
            </li>
          );
        })}
      </ul>
      <ConfirmDialog
        open={revoking !== null}
        onClose={() => setRevoking(null)}
        title="Revoke AI key"
        text={`Any AI using “${revoking?.name ?? ""}” loses access at once. This cannot be undone.`}
        word={revoking?.name ?? ""}
        action="Revoke"
        onConfirm={() => revoking && revoke.mutate(revoking)}
        loading={revoke.isPending}
        error={revoke.error}
      />
    </>
  );
}

export function AiAccessPage() {
  const url = `${window.location.origin}/mcp`;
  const [client, setClient] = useState<Client>("Claude Code");
  const [created, setCreated] = useState<AiKeyCreated | null>(null);
  const [lastKey, setLastKey] = useState<string | null>(null);
  const key = lastKey ?? "YOUR_AI_KEY";
  const s = snippet(client, url, key);
  const k = skillInstall(client);
  return (
    <>
      <PageHeader title="AI access (MCP)" subtitle="Let AI agents (Claude Code, Cursor, Codex, Antigravity, OpenCode, Hermes Agent) manage this panel through MCP." />
      <div className="space-y-6">
        <div role="note" className="flex gap-3 rounded-[var(--r-card)] border border-amber-500/40 bg-amber-500/10 p-4 text-sm" data-testid="ai-warning">
          <ShieldAlert className="mt-0.5 size-5 shrink-0 text-amber-600" />
          <div className="space-y-1">
            <p className="font-medium">An AI key is as powerful as its scope. Keep it secret and keep the panel port private.</p>
            <p className="text-[var(--muted)]">Reach the panel only over Tailscale or from allowed IPs (Security → Firewall). Give each AI its own key with the smallest scope it needs, and revoke keys you no longer use. Every AI action is in the audit log under “ai:&lt;key name&gt;”.</p>
          </div>
        </div>

        <Card>
          <CardTitle icon={<KeyRound className="size-4" />}>New AI key</CardTitle>
          <NewKey onCreated={(k) => { setCreated(k); setLastKey(k.key); }} />
        </Card>

        <Card>
          <CardTitle icon={<Bot className="size-4" />}>AI keys</CardTitle>
          <KeyList />
        </Card>

        <Card>
          <CardTitle icon={<Plug className="size-4" />}>Connect an AI agent</CardTitle>
          <div className="space-y-6">
            <Tabs items={CLIENTS} value={client} onChange={setClient} icon={(c) => <ClientLogo c={c} />} />

            <section className="space-y-3" aria-labelledby="step-skill" data-testid="skill-step">
              <h3 id="step-skill" className="flex items-center gap-2 font-medium"><BookOpen className="size-4" aria-hidden /> Step 1: First install the NanoPanel skill in your agent</h3>
              <p className="text-sm text-[var(--muted)]">
                The skill teaches your agent how this panel works: project types, deploys, safe rules, exact settings for each framework and what each error means. With it, the agent does the job right the first time.
              </p>
              <p className="flex flex-wrap gap-x-4 gap-y-1 text-sm">
                <a href={SKILL_REPO} target="_blank" rel="noreferrer noopener" className="inline-flex items-center gap-1 font-medium text-accent">NanoPanel skill on GitHub <ExternalLink className="size-3.5" aria-hidden /></a>
                <a href={SKILL_MIRROR} target="_blank" rel="noreferrer noopener" className="inline-flex items-center gap-1 text-accent">GitLab mirror <ExternalLink className="size-3.5" aria-hidden /></a>
              </p>
              <p className="text-sm text-[var(--muted)]">Run in a terminal (needs Node.js 22.20 or later):</p>
              <CopyBlock code={k.cmd} label={`Copy skill install command for ${client}`} testId="skill-command" />
              {k.clone ? (
                <>
                  <p className="text-sm text-[var(--muted)]">No Node.js? Clone it into the agent's skills folder instead:</p>
                  <CopyBlock code={k.clone} label={`Copy skill clone command for ${client}`} testId="skill-clone" />
                </>
              ) : (
                <p className="text-sm text-[var(--muted)]">The installer asks which agents to add it to. The skill's GitHub page lists the folder for each agent.</p>
              )}
              <p className="text-xs text-[var(--muted)]">Update it later with <code className="font-mono">npx skills update</code>. Agents without skills still get the same guide from the MCP server (the nanopanel_guide tool).</p>
            </section>

            <section className="space-y-4" aria-labelledby="step-mcp">
              <h3 id="step-mcp" className="flex items-center gap-2 font-medium"><Plug className="size-4" aria-hidden /> Step 2: Add the panel's MCP server</h3>
              <Field label="MCP URL" htmlFor="mcp-url" help="Streamable HTTP. The key goes in the Authorization header.">
                <Input id="mcp-url" readOnly value={url} onFocus={(e) => e.currentTarget.select()} />
              </Field>
              {s.file && <p className="text-sm text-[var(--muted)]">Put this in <code className="font-mono">{s.file}</code>:</p>}
              <CopyBlock code={s.code} label={`Copy ${client} setup`} testId="client-snippet" />
              {s.note && <p className="text-sm text-[var(--muted)]">{s.note}</p>}
              {!lastKey && <p className="text-xs text-[var(--muted)]">Replace YOUR_AI_KEY with a key you created. Keys are shown once.</p>}
              <p className="text-xs text-[var(--muted)]">If the panel uses a self-signed certificate, AI tools may refuse it. Give the panel a domain with a real certificate (Settings → Panel domain), or connect over Tailscale.</p>
            </section>

            <p className="text-sm text-[var(--muted)]">Then ask your agent: <span className="font-medium text-[var(--fg)]">“Give me an overview of my NanoPanel server.”</span></p>
          </div>
        </Card>
      </div>

      <Dialog open={created !== null} onClose={() => setCreated(null)} title="Copy your new AI key">
        <div className="space-y-4">
          <p className="text-sm">This is the only time the key “{created?.name}” is shown. Copy it now and keep it somewhere safe.</p>
          {created && <CopyBlock code={created.key} label="Copy key" testId="new-ai-key" />}
          <p className="text-sm text-[var(--muted)]">The setup snippets below now include this key.</p>
          <div className="flex justify-end"><Button onClick={() => setCreated(null)}>Done</Button></div>
        </div>
      </Dialog>
    </>
  );
}
