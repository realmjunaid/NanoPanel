// Security page cards: overview, firewall, brute-force protection, web
// protection, SSH, WAF and alerts. Settings live in the root agent; every
// change goes through /api/security/* and lands in the audit log.
import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertTriangle, Ban, Bell, BrickWall, CheckCircle2, Copy, Globe, KeyRound, Plus, ShieldAlert, ShieldHalf, Terminal, Trash2,
} from "lucide-react";
import {
  api, type BruteForce, type Fail2banStatus, type FirewallReq, type FirewallView, type OpenPort, type PanelDomainView, type SecurityView,
  type SshStatus, type WafMode, type WebShield,
} from "../lib/api";
import { Badge, Button, Card, CardTitle, ConfirmDialog, ErrorBox, Field, Input, Select, Skeleton, Toggle, useToast } from "./ui";
import { cn } from "../lib/utils";

const textarea =
  "w-full rounded-[var(--r-ctl)] border border-[var(--border)] bg-transparent px-3 py-2 text-sm outline-none transition-shadow focus:border-accent focus:ring-[3px] focus:ring-accent/20";

function Loading<T>({ q, children }: { q: { data?: T; error: unknown; refetch: () => unknown }; children: (d: T) => React.ReactNode }) {
  if (q.error) return <ErrorBox error={q.error} onRetry={() => q.refetch()} />;
  if (!q.data) return <Skeleton className="h-24" />;
  return <>{children(q.data)}</>;
}

export function useSecurity() {
  return useQuery({ queryKey: ["security"], queryFn: () => api.get<SecurityView>("/security") });
}

/** Mutation that stores the new Security view and toasts. */
function useSave<T>(path: string, method: "put" | "post", ok: string) {
  const qc = useQueryClient();
  const toast = useToast();
  return useMutation({
    mutationFn: (body: T) => (method === "put" ? api.put<SecurityView>(path, body) : api.post<SecurityView>(path, body)),
    onSuccess: (v) => { qc.setQueryData(["security"], v); toast("ok", ok); },
  });
}

// ---------------- overview ----------------

export function SecurityOverview() {
  const q = useSecurity();
  const fw = useQuery({ queryKey: ["firewall"], queryFn: () => api.get<FirewallView>("/server/firewall") });
  const f2b = useQuery({ queryKey: ["fail2ban"], queryFn: () => api.get<Fail2banStatus>("/server/fail2ban") });
  if (!q.data || !fw.data || !f2b.data) return <Card><Skeleton className="h-20" /></Card>;
  const v = q.data;
  const checks: { ok: boolean; label: string; fix: string }[] = [
    { ok: fw.data.status.active, label: "Firewall is on", fix: "Apply the firewall below." },
    { ok: f2b.data.running, label: "Brute-force protection is running", fix: "Save the brute-force settings below." },
    { ok: !v.ssh.password_login, label: "SSH accepts keys only", fix: "Add your SSH key, then turn off password login." },
    { ok: !v.ssh.ports.includes(22), label: "SSH is not on port 22", fix: "Move SSH to another port: most attacks only try 22." },
    { ok: v.settings.web.rate_limit, label: "Rate limits protect your sites", fix: "Turn on rate limits under Web protection." },
  ];
  if (v.behind_cloudflare) checks.push({ ok: v.settings.web.cloudflare_real_ip, label: "Real visitor IPs behind Cloudflare", fix: "Turn on Cloudflare real IP, or bans hit Cloudflare instead of the attacker." });
  if (v.sites.length) checks.push({ ok: v.sites.some((s) => s.waf !== "off"), label: "A WAF guards your sites", fix: "Turn the WAF on for your sites (start with Watch)." });
  const good = checks.filter((c) => c.ok).length;
  const pct = Math.round((good / checks.length) * 100);
  return (
    <Card data-testid="security-overview">
      <div className="flex flex-wrap items-center gap-4">
        <div className={cn("np-num flex size-14 shrink-0 items-center justify-center rounded-full text-lg font-semibold", pct >= 80 ? "bg-ok/12 text-ok" : pct >= 50 ? "bg-warn/12 text-warn" : "bg-danger/12 text-danger")}>{good}/{checks.length}</div>
        <div className="min-w-0 flex-1">
          <p className="font-semibold tracking-[-0.01em]">{pct >= 80 ? "This server is well protected" : pct >= 50 ? "Good start, a few things to do" : "This server needs attention"}</p>
          <p className="text-sm text-[var(--muted)]">{checks.length - good ? `${checks.length - good} suggestion${checks.length - good === 1 ? "" : "s"} below.` : "Every check passes."}</p>
        </div>
      </div>
      <ul className="mt-4 grid gap-x-6 gap-y-2 sm:grid-cols-2">
        {checks.map((c) => (
          <li key={c.label} className="flex gap-2 text-sm">
            {c.ok ? <CheckCircle2 className="mt-0.5 size-4 shrink-0 text-ok" /> : <AlertTriangle className="mt-0.5 size-4 shrink-0 text-warn" />}
            <span>{c.label}{!c.ok && <span className="block text-xs text-[var(--muted)]">{c.fix}</span>}</span>
          </li>
        ))}
      </ul>
    </Card>
  );
}

// ---------------- firewall ----------------

export function FirewallCard() {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["firewall"], queryFn: () => api.get<FirewallView>("/server/firewall") });
  const [d, setD] = useState<FirewallReq>({ panel_from: [], tailscale: false, extra: [] });
  const [from, setFrom] = useState("");
  useEffect(() => {
    if (!q.data) return;
    const c = q.data.config ?? { panel_from: [], tailscale: false, extra: [] };
    setD(c);
    setFrom(c.panel_from.join("\n"));
  }, [q.data]);
  const save = useMutation({
    mutationFn: () => api.put<FirewallView>("/server/firewall", { ...d, panel_from: from.split(/[\s,]+/).filter(Boolean) }),
    onSuccess: (v) => { qc.setQueryData(["firewall"], v); toast("ok", "Firewall rules applied."); },
  });
  const setPort = (i: number, p: Partial<OpenPort>) => setD({ ...d, extra: d.extra.map((x, j) => (j === i ? { ...x, ...p } : x)) });
  return (
    <Card>
      <CardTitle icon={<BrickWall className="size-4" />} action={q.data && (q.data.status.active ? <Badge tone="green">On</Badge> : <Badge tone="amber">Off</Badge>)}>Firewall</CardTitle>
      <Loading q={q}>{(v) => (
        <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); save.mutate(); }} data-testid="firewall">
          {!v.status.installed && <p className="text-sm text-warn">UFW is not installed. Applying installs it.</p>}
          <p className="text-sm text-[var(--muted)]">Web (80, 443) is always open. SSH (port {v.status.ssh_port}) is always open and rate limited, so you cannot lock yourself out of SSH.</p>
          <Field label={`Who can open the panel (port ${v.panel_port})`} htmlFor="fw-from" help={`One IP or range per line. Empty means anyone. You are on ${v.your_ip}.`}>
            <textarea id="fw-from" rows={3} value={from} onChange={(e) => setFrom(e.target.value)} placeholder={v.your_ip} className={textarea} />
          </Field>
          {!from.includes(v.your_ip) && (
            <Button type="button" variant="secondary" onClick={() => setFrom((from.trim() ? from.trim() + "\n" : "") + v.your_ip)}>Add my IP</Button>
          )}
          <Toggle id="fw-ts" label="Also allow Tailscale devices (100.64.0.0/10)" checked={d.tailscale} onChange={(t) => setD({ ...d, tailscale: t })} />
          <div className="space-y-2">
            <p className="text-sm font-medium">Other open ports</p>
            {d.extra.map((p, i) => (
              <div key={i} className="flex flex-wrap items-end gap-2">
                <Input aria-label="Port" type="number" min={1} max={65535} className="w-28" value={p.port || ""} onChange={(e) => setPort(i, { port: Number(e.target.value) })} />
                <Select aria-label="Protocol" className="w-24" value={p.proto} onChange={(e) => setPort(i, { proto: e.target.value as OpenPort["proto"] })}>
                  <option value="tcp">TCP</option><option value="udp">UDP</option>
                </Select>
                <Input aria-label="Note" className="w-40 flex-1" placeholder="What is it for" value={p.note} onChange={(e) => setPort(i, { note: e.target.value })} />
                <Button type="button" variant="ghost" aria-label="Remove port" onClick={() => setD({ ...d, extra: d.extra.filter((_, j) => j !== i) })}><Trash2 className="size-4" /></Button>
              </div>
            ))}
            <Button type="button" variant="secondary" onClick={() => setD({ ...d, extra: [...d.extra, { port: 0, proto: "tcp", note: "" }] })}><Plus className="size-4" />Add port</Button>
          </div>
          {save.error && <ErrorBox error={save.error} />}
          <Button type="submit" loading={save.isPending}>Apply firewall</Button>
          {v.status.rules.length > 0 && (
            <details className="text-sm"><summary className="cursor-pointer text-[var(--muted)]">Current rules ({v.status.rules.length})</summary>
              <pre className="mt-2 overflow-x-auto rounded-[var(--r-ctl)] bg-[var(--hover)] p-3 font-mono text-xs">{v.status.rules.join("\n")}</pre>
            </details>
          )}
        </form>
      )}</Loading>
    </Card>
  );
}

// ---------------- brute force ----------------

const BAN_TIMES = [[10, "10 minutes"], [60, "1 hour"], [360, "6 hours"], [1440, "1 day"], [10080, "1 week"], [43200, "30 days"]] as const;
const WINDOWS = [[5, "5 minutes"], [10, "10 minutes"], [30, "30 minutes"], [60, "1 hour"], [1440, "1 day"]] as const;

function minutesLabel(m: number) {
  return m % 1440 === 0 ? `${m / 1440} day${m === 1440 ? "" : "s"}` : m % 60 === 0 ? `${m / 60} hour${m === 60 ? "" : "s"}` : `${m} minutes`;
}

function withCurrent(list: readonly (readonly [number, string])[], cur: number) {
  return list.some(([v]) => v === cur) ? list : [...list, [cur, minutesLabel(cur)] as const].sort((a, b) => a[0] - b[0]);
}

export function BruteForceCard() {
  const qc = useQueryClient();
  const toast = useToast();
  const s = useSecurity();
  const q = useQuery({ queryKey: ["fail2ban"], queryFn: () => api.get<Fail2banStatus>("/server/fail2ban"), refetchInterval: 30000 });
  const [bf, setBf] = useState<BruteForce | null>(null);
  const [ignore, setIgnore] = useState("");
  useEffect(() => {
    if (!s.data) return;
    setBf(s.data.settings.brute_force);
    setIgnore(s.data.settings.brute_force.ignore.join("\n"));
  }, [s.data]);
  const save = useMutation({
    mutationFn: () => api.put<SecurityView>("/security/brute-force", { ...bf, ignore: ignore.split(/[\s,]+/).filter(Boolean) }),
    onSuccess: (v) => {
      qc.setQueryData(["security"], v);
      qc.invalidateQueries({ queryKey: ["fail2ban"] });
      toast("ok", "Brute-force protection saved.");
    },
  });
  const unban = useMutation({
    mutationFn: (x: { jail: string; ip: string }) => api.post<Fail2banStatus>("/server/fail2ban/unban", x),
    onSuccess: (v, x) => { qc.setQueryData(["fail2ban"], v); toast("ok", `${x.ip} unbanned.`); },
  });
  const banned = (q.data?.jails ?? []).flatMap((j) => j.banned.map((ip) => ({ jail: j.name, ip })));
  const myIp = s.data?.your_ip ?? "";
  return (
    <Card>
      <CardTitle icon={<ShieldAlert className="size-4" />} action={q.data && (q.data.running ? <Badge tone="green">Running</Badge> : <Badge tone="amber">Not running</Badge>)}>Brute-force protection</CardTitle>
      {!bf || !q.data ? <Skeleton className="h-40" /> : (
        <form className="space-y-4" data-testid="brute-force" onSubmit={(e) => { e.preventDefault(); save.mutate(); }}>
          <p className="text-sm text-[var(--muted)]">Fail2ban blocks an IP that keeps failing to log in to SSH, this panel or a WordPress site, floods a site past the rate limit, or scans for files like <code>.env</code>.</p>
          <div className="grid gap-3 sm:grid-cols-3">
            <Field label="Failed tries before a ban" htmlFor="bf-retry">
              <Input id="bf-retry" type="number" min={2} max={50} value={bf.max_retry} onChange={(e) => setBf({ ...bf, max_retry: Number(e.target.value) })} />
            </Field>
            <Field label="Counted within" htmlFor="bf-find">
              <Select id="bf-find" value={bf.find_minutes} onChange={(e) => setBf({ ...bf, find_minutes: Number(e.target.value) })}>
                {withCurrent(WINDOWS, bf.find_minutes).map(([v, l]) => <option key={v} value={v}>{l}</option>)}
              </Select>
            </Field>
            <Field label="Ban for" htmlFor="bf-ban">
              <Select id="bf-ban" value={bf.ban_minutes} onChange={(e) => setBf({ ...bf, ban_minutes: Number(e.target.value) })}>
                {withCurrent(BAN_TIMES, bf.ban_minutes).map(([v, l]) => <option key={v} value={v}>{l}</option>)}
              </Select>
            </Field>
          </div>
          <Toggle id="bf-rec" label="Ban repeat offenders for a week (5 bans in a day)" checked={bf.repeat_offenders} onChange={(t) => setBf({ ...bf, repeat_offenders: t })} />
          <Field label="Never ban these IPs" htmlFor="bf-ignore" help="One IP or range per line, for example your home or office.">
            <textarea id="bf-ignore" rows={2} value={ignore} onChange={(e) => setIgnore(e.target.value)} placeholder={myIp} className={textarea} />
          </Field>
          {myIp && !ignore.includes(myIp) && (
            <Button type="button" variant="secondary" onClick={() => setIgnore((ignore.trim() ? ignore.trim() + "\n" : "") + myIp)}>Add my IP ({myIp})</Button>
          )}
          {save.error && <ErrorBox error={save.error} />}
          <Button type="submit" loading={save.isPending}>{q.data.running ? "Save" : "Turn on"}</Button>
          <div className="border-t border-[var(--border)] pt-3">
            <p className="mb-2 text-sm font-medium">Banned now ({banned.length})</p>
            {banned.length === 0 ? <p className="text-sm text-[var(--muted)]">Nobody is banned right now.</p> : (
              <ul className="max-h-56 divide-y divide-[var(--border)] overflow-y-auto" data-testid="banned">
                {banned.map((b) => (
                  <li key={b.jail + b.ip} className="flex items-center gap-2 py-1.5 text-sm">
                    <code className="font-mono">{b.ip}</code><Badge>{b.jail}</Badge>
                    <Button type="button" variant="ghost" size="sm" className="ml-auto" onClick={() => unban.mutate(b)} loading={unban.isPending && unban.variables?.ip === b.ip}><Ban className="size-4" />Unban</Button>
                  </li>
                ))}
              </ul>
            )}
            {unban.error && <ErrorBox error={unban.error} />}
            {q.data.jails.length > 0 && (
              <p className="mt-2 text-xs text-[var(--muted)]">{q.data.jails.map((j) => `${j.name}: ${j.total_banned} banned in total`).join(" · ")}</p>
            )}
          </div>
        </form>
      )}
    </Card>
  );
}

// ---------------- web protection ----------------

export function WebShieldCard() {
  const s = useSecurity();
  const [w, setW] = useState<WebShield | null>(null);
  useEffect(() => { if (s.data) setW(s.data.settings.web); }, [s.data]);
  const save = useSave<WebShield>("/security/web", "put", "Web protection saved.");
  return (
    <Card>
      <CardTitle icon={<Globe className="size-4" />}>Web protection</CardTitle>
      {!w || !s.data ? <Skeleton className="h-40" /> : (
        <form className="space-y-3" data-testid="web-shield" onSubmit={(e) => { e.preventDefault(); save.mutate(w); }}>
          <p className="text-sm text-[var(--muted)]">For every website on this server. Spammers and bots that hammer a site get <code>429 Too Many Requests</code>, then a ban.</p>
          <Toggle id="ws-cf" label="Real visitor IPs behind Cloudflare" checked={w.cloudflare_real_ip} onChange={(t) => setW({ ...w, cloudflare_real_ip: t })} />
          {s.data.behind_cloudflare && !w.cloudflare_real_ip && (
            <p className="rounded-[var(--r-ctl)] bg-warn/10 px-3 py-2 text-xs text-[color-mix(in_srgb,var(--warn)_75%,var(--fg))]">You opened the panel through Cloudflare. Without this, logs, limits and bans see Cloudflare's address instead of the visitor's.</p>
          )}
          <Toggle id="ws-rl" label="Rate limits (pages per second per IP)" checked={w.rate_limit} onChange={(t) => setW({ ...w, rate_limit: t })} />
          {w.rate_limit && (
            <div className="grid gap-3 sm:grid-cols-3">
              <Field label="Pages per second" htmlFor="ws-rps" help="Images, CSS and JS do not count.">
                <Input id="ws-rps" type="number" min={1} max={1000} value={w.requests_per_second} onChange={(e) => setW({ ...w, requests_per_second: Number(e.target.value) })} />
              </Field>
              <Field label="Burst" htmlFor="ws-burst" help="Extra requests at once.">
                <Input id="ws-burst" type="number" min={0} max={5000} value={w.burst} onChange={(e) => setW({ ...w, burst: Number(e.target.value) })} />
              </Field>
              <Field label="Login tries per minute" htmlFor="ws-login" help="wp-login, xmlrpc, /login">
                <Input id="ws-login" type="number" min={1} max={600} value={w.logins_per_minute} onChange={(e) => setW({ ...w, logins_per_minute: Number(e.target.value) })} />
              </Field>
            </div>
          )}
          <Toggle id="ws-bots" label="Block attack tools (sqlmap, nikto, wpscan …)" checked={w.block_bad_bots} onChange={(t) => setW({ ...w, block_bad_bots: t })} />
          {save.error && <ErrorBox error={save.error} />}
          <Button type="submit" loading={save.isPending}>Save web protection</Button>
        </form>
      )}
    </Card>
  );
}

// ---------------- SSH ----------------

function Countdown({ deadline }: { deadline: number }) {
  const [now, setNow] = useState(Date.now() / 1000);
  useEffect(() => { const t = setInterval(() => setNow(Date.now() / 1000), 1000); return () => clearInterval(t); }, []);
  const left = Math.max(0, Math.round(deadline - now));
  return <span className="np-num font-medium">{Math.floor(left / 60)}:{String(left % 60).padStart(2, "0")}</span>;
}

/** An SSH action: the answer is the new SSH status. */
function useSsh(path: string, ok: string, method: "post" | "put" = "post") {
  const qc = useQueryClient();
  const toast = useToast();
  return useMutation({
    mutationFn: (body?: unknown) => (method === "put" ? api.put<SshStatus>(path, body) : api.post<SshStatus>(path, body)),
    onSuccess: (v) => { qc.setQueryData<SecurityView>(["security"], (old) => (old ? { ...old, ssh: v } : old)); toast("ok", ok); },
  });
}

export function SshCard() {
  const toast = useToast();
  const s = useSecurity();
  const dom = useQuery({ queryKey: ["panel-domain"], queryFn: () => api.get<PanelDomainView>("/settings/panel-domain") });
  const [port, setPort] = useState("");
  const [key, setKey] = useState("");
  const [pwOff, setPwOff] = useState(false);
  const [del, setDel] = useState<string | null>(null);
  const ssh = s.data?.ssh;
  const start = useSsh("/security/ssh/port", "SSH now listens on both ports. Test the new one, then confirm.");
  const confirm = useSsh("/security/ssh/confirm", "SSH port changed.");
  const cancel = useSsh("/security/ssh/cancel", "Port change cancelled.");
  const pw = useSsh("/security/ssh/password", "SSH login setting saved.", "put");
  const add = useSsh("/security/ssh/keys", "Key added.");
  const remove = useSsh("/security/ssh/keys/remove", "Key removed.");
  const ip = dom.data?.server_ips[0] ?? "your-server-ip";
  const err = start.error ?? confirm.error ?? cancel.error ?? pw.error ?? add.error ?? remove.error;
  return (
    <Card>
      <CardTitle icon={<Terminal className="size-4" />} action={ssh && <Badge tone={ssh.password_login ? "amber" : "green"}>{ssh.password_login ? "Passwords allowed" : "Keys only"}</Badge>}>SSH</CardTitle>
      {!ssh ? <Skeleton className="h-40" /> : (
        <div className="space-y-4" data-testid="ssh">
          <p className="text-sm">SSH listens on port <strong className="np-num">{ssh.ports.join(" and ")}</strong>. Root login: <strong>{ssh.root_login === "prohibit-password" ? "keys only" : ssh.root_login}</strong>.</p>
          {ssh.pending ? (
            <div className="space-y-3 rounded-[var(--r-card)] border border-warn/40 bg-warn/8 p-3 text-sm" data-testid="ssh-pending">
              <p className="font-medium">Test the new port before it is final</p>
              <p>Open a new terminal and log in on port {ssh.pending.new_port}:</p>
              <div className="flex items-center gap-2">
                <code className="flex-1 overflow-x-auto rounded-[var(--r-ctl)] bg-[var(--card)] px-2 py-1.5 font-mono text-xs">ssh -p {ssh.pending.new_port} root@{ip}</code>
                <Button variant="ghost" size="sm" aria-label="Copy command" onClick={() => { void navigator.clipboard?.writeText(`ssh -p ${ssh.pending!.new_port} root@${ip}`); toast("ok", "Copied."); }}><Copy className="size-4" /></Button>
              </div>
              <p className="text-xs text-[var(--muted)]">If it works, confirm. If not, cancel. Without an answer, port {ssh.pending.old_port} alone comes back in <Countdown deadline={ssh.pending.deadline} />.</p>
              <div className="flex gap-2">
                <Button onClick={() => confirm.mutate(undefined)} loading={confirm.isPending}>It works, confirm</Button>
                <Button variant="secondary" onClick={() => cancel.mutate(undefined)} loading={cancel.isPending}>Cancel</Button>
              </div>
            </div>
          ) : (
            <form className="flex flex-wrap items-end gap-2" onSubmit={(e) => { e.preventDefault(); start.mutate({ port: Number(port) }); }}>
              <Field label="Move SSH to port" htmlFor="ssh-port" help="22 or 1024 to 65535. Open it in your VPS provider's firewall too, if it has one.">
                <Input id="ssh-port" type="number" min={22} max={65535} className="w-36" placeholder="2222" value={port} onChange={(e) => setPort(e.target.value)} />
              </Field>
              <Button type="submit" variant="secondary" loading={start.isPending} disabled={!port}>Change port</Button>
            </form>
          )}
          <div className="border-t border-[var(--border)] pt-3">
            <Toggle id="ssh-pw" label="Allow password login" checked={ssh.password_login} onChange={(t) => (t ? pw.mutate({ enabled: true }) : setPwOff(true))} />
            {ssh.password_login && ssh.keys.length === 0 && <p className="text-xs text-[var(--muted)]">Add your SSH key below first; then you can turn passwords off.</p>}
          </div>
          <div className="space-y-2 border-t border-[var(--border)] pt-3">
            <p className="text-sm font-medium">Root's SSH keys ({ssh.keys.length})</p>
            <ul className="divide-y divide-[var(--border)]" data-testid="ssh-keys">
              {ssh.keys.map((k) => (
                <li key={k.fingerprint} className="flex items-center gap-2 py-1.5 text-sm">
                  <KeyRound className="size-4 shrink-0 text-[var(--muted)]" />
                  <div className="min-w-0 flex-1">
                    <p className="truncate">{k.comment || k.kind}</p>
                    <p className="truncate font-mono text-[11px] text-[var(--muted)]">{k.fingerprint}</p>
                  </div>
                  <Button variant="ghost" size="sm" aria-label={`Remove key ${k.comment || k.fingerprint}`} onClick={() => setDel(k.fingerprint)}><Trash2 className="size-4" /></Button>
                </li>
              ))}
            </ul>
            <form className="space-y-2" onSubmit={(e) => { e.preventDefault(); add.mutate({ key }, { onSuccess: () => setKey("") }); }}>
              <label htmlFor="ssh-key" className="sr-only">Public key</label>
              <textarea id="ssh-key" rows={2} value={key} onChange={(e) => setKey(e.target.value)} placeholder="ssh-ed25519 AAAA… you@laptop  (the .pub file, never the private key)" className={cn(textarea, "font-mono text-xs")} />
              <Button type="submit" variant="secondary" disabled={!key.trim()} loading={add.isPending}><Plus className="size-4" />Add key</Button>
            </form>
          </div>
          {err && <ErrorBox error={err} />}
        </div>
      )}
      <ConfirmDialog open={pwOff} onClose={() => setPwOff(false)} title="Turn off SSH passwords"
        text="Only SSH keys will work. Log in once with your key in a new terminal before you continue. Your VPS provider's web console still works with the password."
        word="keys" action="Keys only" onConfirm={() => { pw.mutate({ enabled: false }); setPwOff(false); }} />
      <ConfirmDialog open={!!del} onClose={() => setDel(null)} title="Remove this key"
        text="Whoever logs in with this key will not be able to any more." word="remove" action="Remove key" onConfirm={() => { if (del) remove.mutate({ fingerprint: del }); setDel(null); }} />
    </Card>
  );
}

// ---------------- WAF ----------------

const WAF_LABEL: Record<WafMode, string> = { off: "Off", detect: "Watch (log only)", on: "Block attacks" };

export function WafCard() {
  const s = useSecurity();
  const qc = useQueryClient();
  const toast = useToast();
  const [busy, setBusy] = useState<string | null>(null);
  const set = useMutation({
    mutationFn: (x: { name: string; mode: WafMode }) => { setBusy(x.name); return api.put<SecurityView>(`/sites/${x.name}/waf`, { mode: x.mode }); },
    onSuccess: (v, x) => { qc.setQueryData(["security"], v); toast("ok", `WAF for ${x.name}: ${WAF_LABEL[x.mode]}.`); },
    onSettled: () => setBusy(null),
  });
  return (
    <Card>
      <CardTitle icon={<ShieldHalf className="size-4" />} action={s.data && (s.data.waf.installed ? <Badge tone="green">Installed</Badge> : <Badge>Not installed</Badge>)}>WAF (web application firewall)</CardTitle>
      {!s.data ? <Skeleton className="h-32" /> : (
        <div className="space-y-3" data-testid="waf">
          <p className="text-sm text-[var(--muted)]">ModSecurity with the OWASP Core Rule Set stops SQL injection, XSS and other attacks before they reach the site. Start with <strong>Watch</strong>: it only writes what it would block to <code>/var/log/nginx/np-modsec-audit.log</code>. Switch to <strong>Block</strong> once the site works normally. The first use installs it (a minute or two); each site with the WAF uses about 30 MB more memory.</p>
          {s.data.sites.length === 0 ? <p className="text-sm">No websites with a domain yet.</p> : (
            <ul className="divide-y divide-[var(--border)]">
              {s.data.sites.map((x) => (
                <li key={x.name} className="flex flex-wrap items-center gap-2 py-2">
                  <span className="min-w-0 flex-1 truncate text-sm font-medium">{x.name}</span>
                  <Select aria-label={`WAF for ${x.name}`} className="w-48" value={x.waf} disabled={busy !== null} onChange={(e) => set.mutate({ name: x.name, mode: e.target.value as WafMode })}>
                    {(["off", "detect", "on"] as WafMode[]).map((m) => <option key={m} value={m}>{WAF_LABEL[m]}</option>)}
                  </Select>
                  {busy === x.name && <span className="text-xs text-[var(--muted)]">Applying…</span>}
                </li>
              ))}
            </ul>
          )}
          {set.error && <ErrorBox error={set.error} />}
        </div>
      )}
    </Card>
  );
}

// ---------------- alerts ----------------

export function AlertsCard() {
  const s = useSecurity();
  const save = useSave<SecurityView["alerts"]>("/security/alerts", "put", "Alert settings saved.");
  const a = s.data?.alerts;
  return (
    <Card>
      <CardTitle icon={<Bell className="size-4" />}>Security alerts</CardTitle>
      {!a ? <Skeleton className="h-20" /> : (
        <div className="space-y-1" data-testid="security-alerts">
          <p className="mb-2 text-sm text-[var(--muted)]">Sent to Telegram (set it up in Settings). Panel sign-ins are always reported.</p>
          <Toggle id="al-ssh" label="Someone logs in over SSH" checked={a.ssh_login} onChange={(t) => save.mutate({ ...a, ssh_login: t })} />
          <Toggle id="al-ban" label="IPs get banned (grouped in one message)" checked={a.bans} onChange={(t) => save.mutate({ ...a, bans: t })} />
          {save.error && <ErrorBox error={save.error} />}
        </div>
      )}
    </Card>
  );
}

