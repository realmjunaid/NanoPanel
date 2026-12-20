import { useEffect, useState, type ReactNode } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { ArrowRight, Bell, Bot, Check, CheckCircle2, Globe, KeyRound, Lock, Palette, ShieldCheck, Award, XCircle } from "lucide-react";
import { GithubSettings } from "./GitHub";
import { UpdateCard } from "./Update";
import { api, dnsText, type AcmeView, type Me, type PanelDomainView, type TelegramView, type TotpSetup } from "../lib/api";
import { Badge, Button, Card, ErrorBox, Field, Input, Skeleton, Toggle, useToast } from "../components/ui";
import { PageHeader } from "../components/Layout";
import { ACCENTS, getAccent, getTheme, setAccent, setTheme, type Accent, type Theme } from "../lib/theme";
import { cn } from "../lib/utils";
import { SettingsActions as Actions, SettingsHead as Head } from "../components/SettingsCard";

// ---- small building blocks for this page ----

/** A row of choices that look joined; each is a radio for screen readers. */
function Segmented<T extends string>({ label, value, options, onChange }: {
  label: string; value: T; onChange: (v: T) => void;
  options: { value: T; label: string; disabled?: boolean; title?: string }[];
}) {
  return (
    <div role="radiogroup" aria-label={label} className="inline-flex flex-wrap gap-1 rounded-[var(--r-ctl)] border border-[var(--border)] bg-[var(--side)] p-1">
      {options.map((o) => (
        <button key={o.value} type="button" role="radio" aria-checked={value === o.value} disabled={o.disabled} title={o.title}
          onClick={() => onChange(o.value)}
          className={cn(
            "min-h-[calc(var(--ctl-h)-8px)] rounded-[calc(var(--r-ctl)-2px)] px-3 text-sm font-medium transition-colors duration-150",
            "focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-accent disabled:pointer-events-none disabled:opacity-45",
            "max-md:min-h-[var(--ctl-h)]",
            value === o.value ? "bg-[var(--card)] text-[var(--fg)] shadow-[0_1px_2px_rgb(0_0_0/0.08)] ring-1 ring-[var(--border)]" : "text-[var(--muted)] hover:text-[var(--fg)]",
          )}>
          {o.label}
        </button>
      ))}
    </div>
  );
}

// ---- account ----

function TwoFactor({ me }: { me: Me }) {
  const qc = useQueryClient();
  const toast = useToast();
  const [setup, setSetup] = useState<TotpSetup | null>(null);
  const [code, setCode] = useState("");
  const [pw, setPw] = useState("");
  const start = useMutation({ mutationFn: () => api.post<TotpSetup>("/auth/2fa/setup"), onSuccess: setSetup });
  const enable = useMutation({
    mutationFn: () => api.post("/auth/2fa/enable", { code }),
    onSuccess: () => { toast("ok", "Two-factor sign-in is on."); setSetup(null); setCode(""); qc.invalidateQueries({ queryKey: ["me"] }); },
  });
  const disable = useMutation({
    mutationFn: () => api.post("/auth/2fa/disable", { password: pw, code }),
    onSuccess: () => { toast("ok", "Two-factor sign-in is off."); setPw(""); setCode(""); qc.invalidateQueries({ queryKey: ["me"] }); },
  });

  return (
    <Card>
      <Head
        icon={<ShieldCheck />}
        title="Two-factor sign-in"
        status={me.two_factor_enabled ? <Badge tone="green">On</Badge> : <Badge tone="amber">Off</Badge>}
        text={me.two_factor_enabled
          ? "Every sign-in asks for a 6-digit code from your authenticator app."
          : "Ask for a 6-digit code from an authenticator app (Google Authenticator, Aegis, 1Password, Authy) at every sign-in."}
      />
      {me.two_factor_enabled ? (
        <form onSubmit={(e) => { e.preventDefault(); disable.mutate(); }}>
          <p className="mb-4 text-sm">To turn it off, confirm with your password and a current code.</p>
          <div className="grid gap-4 sm:grid-cols-2">
            <Field label="Password" htmlFor="dis-pw"><Input id="dis-pw" type="password" value={pw} onChange={(e) => setPw(e.target.value)} required /></Field>
            <Field label="6-digit code" htmlFor="dis-code"><Input id="dis-code" inputMode="numeric" maxLength={6} value={code} onChange={(e) => setCode(e.target.value.replace(/\D/g, ""))} required /></Field>
          </div>
          {disable.error && <div className="mt-4"><ErrorBox error={disable.error} /></div>}
          <Actions><Button type="submit" variant="danger" loading={disable.isPending}>Turn off 2FA</Button></Actions>
        </form>
      ) : !setup ? (
        <>
          {start.error && <ErrorBox error={start.error} />}
          <Actions note="Recommended: the panel controls your whole server.">
            <Button onClick={() => start.mutate()} loading={start.isPending}><KeyRound className="size-4" /> Set up 2FA</Button>
          </Actions>
        </>
      ) : (
        <form onSubmit={(e) => { e.preventDefault(); enable.mutate(); }}>
          <div className="flex flex-col gap-5 sm:flex-row">
            <img
              src={`data:image/svg+xml;base64,${btoa(setup.qr_svg)}`}
              alt="2FA QR code"
              className="size-44 shrink-0 rounded-[var(--r-ctl)] border border-[var(--border)] bg-white p-2"
            />
            <div className="min-w-0 flex-1 space-y-4">
              <div>
                <p className="text-sm font-medium">1. Scan the QR code with your authenticator app</p>
                <p className="mt-1 text-xs text-[var(--muted)]">Can't scan? Enter this key: <code className="break-all font-mono text-[var(--fg)]" data-testid="totp-secret">{setup.secret}</code></p>
              </div>
              <Field label="2. Enter the 6-digit code" htmlFor="en-code">
                <Input id="en-code" className="max-w-40 font-mono tracking-widest" inputMode="numeric" autoComplete="one-time-code" maxLength={6} value={code} onChange={(e) => setCode(e.target.value.replace(/\D/g, ""))} required />
              </Field>
            </div>
          </div>
          {enable.error && <div className="mt-4"><ErrorBox error={enable.error} /></div>}
          <Actions>
            <Button type="button" variant="ghost" onClick={() => setSetup(null)}>Cancel</Button>
            <Button type="submit" loading={enable.isPending} disabled={code.length !== 6}>Turn on 2FA</Button>
          </Actions>
        </form>
      )}
    </Card>
  );
}

function Password() {
  const toast = useToast();
  const [cur, setCur] = useState("");
  const [nw, setNw] = useState("");
  const m = useMutation({
    mutationFn: () => api.post("/auth/password", { current_password: cur, new_password: nw }),
    onSuccess: () => { toast("ok", "Password changed. Other devices were signed out."); setCur(""); setNw(""); },
  });
  return (
    <Card>
      <Head icon={<Lock />} title="Password" text="Changing it signs out every other device." />
      <form onSubmit={(e) => { e.preventDefault(); m.mutate(); }}>
        <div className="grid gap-4 sm:grid-cols-2">
          <Field label="Current password" htmlFor="cur-pw"><Input id="cur-pw" type="password" autoComplete="current-password" value={cur} onChange={(e) => setCur(e.target.value)} required /></Field>
          <Field label="New password" htmlFor="new-pw" help="At least 12 characters."><Input id="new-pw" type="password" autoComplete="new-password" minLength={12} value={nw} onChange={(e) => setNw(e.target.value)} required /></Field>
        </div>
        {m.error && <div className="mt-4"><ErrorBox error={m.error} /></div>}
        <Actions><Button type="submit" loading={m.isPending}>Change password</Button></Actions>
      </form>
    </Card>
  );
}

// ---- panel address ----

function PanelDomain() {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["panel-domain"], queryFn: () => api.get<PanelDomainView>("/settings/panel-domain") });
  const [domain, setDomain] = useState("");
  const [method, setMethod] = useState<"http" | "cloudflare">("http");
  const [skipDns, setSkipDns] = useState(false);
  useEffect(() => { if (q.data?.domain) setDomain(q.data.domain); }, [q.data?.domain]);
  const save = useMutation({
    mutationFn: () => api.put<PanelDomainView>("/settings/panel-domain", { domain }),
    onSuccess: (d) => { qc.setQueryData(["panel-domain"], d); toast("ok", "Panel domain saved. Add an A record, then enable HTTPS."); },
  });
  const remove = useMutation({
    mutationFn: () => api.del<PanelDomainView>("/settings/panel-domain"),
    onSuccess: (d) => { qc.setQueryData(["panel-domain"], d); setDomain(""); toast("ok", "Panel domain removed."); },
  });
  const ssl = useMutation({
    mutationFn: () => api.post<PanelDomainView>("/settings/panel-domain/ssl", { method, skip_dns_check: skipDns }),
    onSuccess: (d) => { qc.setQueryData(["panel-domain"], d); toast("ok", d.url ? `Open ${d.url}` : "HTTPS is on."); },
  });
  const refresh = useMutation({
    mutationFn: () => api.get<PanelDomainView>("/settings/panel-domain"),
    onSuccess: (d) => qc.setQueryData(["panel-domain"], d),
  });
  const d = q.data;
  const ips = d?.server_ips.length ? d.server_ips.join(", ") : "";

  return (
    <Card>
      <Head
        icon={<Globe />}
        title="Panel domain"
        status={d?.ssl ? <Badge tone="green">HTTPS on</Badge> : d?.domain ? <Badge tone="amber">No HTTPS yet</Badge> : d ? <Badge>Not set</Badge> : null}
        text={<>Open the panel at a domain instead of the server's IP and port. Point an A record at this server{ips ? <> (<span className="font-mono text-[var(--fg)]">{ips}</span>)</> : ""}, then enable HTTPS.</>}
      />
      {q.error ? <ErrorBox error={q.error} /> : !d ? <Skeleton className="h-24" /> : (
        <div className="space-y-5">
          <form onSubmit={(e) => { e.preventDefault(); save.mutate(); }}>
            <Field label="Domain" htmlFor="panel-domain" help="Example: panel.example.com">
              <Input id="panel-domain" value={domain} onChange={(e) => setDomain(e.target.value.toLowerCase())} placeholder="panel.example.com" required />
            </Field>
            {(save.error || remove.error) && <div className="mt-4"><ErrorBox error={save.error || remove.error} /></div>}
            <div className="mt-4 flex flex-wrap gap-2">
              <Button type="submit" variant={d.domain ? "secondary" : "primary"} loading={save.isPending}>Save domain</Button>
              {d.domain && <Button type="button" variant="secondary" loading={refresh.isPending} onClick={() => refresh.mutate()}>Check DNS</Button>}
              {d.domain && <Button type="button" variant="ghost" loading={remove.isPending} onClick={() => remove.mutate()}>Remove</Button>}
            </div>
          </form>

          {d.domain && (d.dns || d.url) && (
            <div className="space-y-2 rounded-[var(--r-ctl)] border border-[var(--border)] bg-[var(--side)] p-3 text-sm">
              {d.dns && (
                <div className="flex items-start gap-2.5" data-testid="panel-dns">
                  {d.dns.points_here || d.dns.reached ? <CheckCircle2 className="mt-0.5 size-4 shrink-0 text-ok" /> : <XCircle className="mt-0.5 size-4 shrink-0 text-warn" />}
                  <div className="min-w-0">
                    <p className="font-medium">{d.domain}</p>
                    <p className="text-[var(--muted)]">{dnsText(d.dns)}</p>
                    <p className="text-xs text-[var(--muted)]">This server: {ips || "address not found"}</p>
                  </div>
                </div>
              )}
              {d.url && (
                <p className="pl-6.5">Panel URL: <a className="font-medium text-accent hover:underline" href={d.url}>{d.url}</a></p>
              )}
            </div>
          )}

          {d.domain && !d.ssl && (
            <form className="-mx-5 -mb-5 space-y-4 rounded-b-[var(--r-card)] border-t border-[var(--border)] bg-[var(--side)] px-5 py-4" onSubmit={(e) => { e.preventDefault(); ssl.mutate(); }}>
              <div>
                <p className="text-sm font-medium">Enable HTTPS</p>
                <p className="mt-0.5 text-xs text-[var(--muted)]">How Let's Encrypt checks that you own the domain.</p>
              </div>
              <Segmented label="Certificate check" value={method} onChange={setMethod} options={[
                { value: "http", label: "HTTP (port 80)" },
                { value: "cloudflare", label: "Cloudflare DNS", disabled: !d.cloudflare_available, title: d.cloudflare_available ? undefined : "Save a Cloudflare API token under SSL certificates first." },
              ]} />
              {method === "http" && <div className="max-w-xs"><Toggle id="panel-skipdns" checked={skipDns} onChange={setSkipDns} label="Skip the DNS check" /></div>}
              {ssl.error && <ErrorBox error={ssl.error} />}
              <Button type="submit" loading={ssl.isPending}>Get certificate</Button>
            </form>
          )}
        </div>
      )}
    </Card>
  );
}

function Certificates() {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["acme"], queryFn: () => api.get<AcmeView>("/settings/acme") });
  const [email, setEmail] = useState("");
  const [token, setToken] = useState("");
  useEffect(() => { if (q.data?.email) setEmail(q.data.email); }, [q.data?.email]);
  const save = useMutation({
    mutationFn: (removeToken?: boolean) => api.put<AcmeView>("/settings/acme", { email: email || null, cloudflare_token: removeToken ? "" : token || null }),
    onSuccess: (d) => { qc.setQueryData(["acme"], d); setToken(""); toast("ok", "Certificate settings saved."); },
  });
  return (
    <Card>
      <Head
        icon={<Award />}
        title="SSL certificates"
        text="Used for every certificate the panel requests, for your sites and for the panel itself."
        status={q.data?.cloudflare_token_set ? <Badge tone="blue">Cloudflare linked</Badge> : null}
      />
      {q.error ? <ErrorBox error={q.error} /> : !q.data ? <Skeleton className="h-24" /> : (
        <form onSubmit={(e) => { e.preventDefault(); save.mutate(false); }}>
          <div className="grid gap-4 sm:grid-cols-2">
            <Field label="Email for Let's Encrypt" htmlFor="acme-email" help="Optional. Let's Encrypt writes here if a certificate has a problem.">
              <Input id="acme-email" type="email" value={email} onChange={(e) => setEmail(e.target.value)} placeholder="you@example.com" />
            </Field>
            <Field label="Cloudflare API token" htmlFor="cf-token" help={q.data.cloudflare_token_set ? "A token is saved (hidden). Leave empty to keep it." : "Optional. For DNS checks through Cloudflare. Permission: Zone > DNS > Edit."}>
              <Input id="cf-token" type="password" autoComplete="off" value={token} onChange={(e) => setToken(e.target.value)} placeholder={q.data.cloudflare_token_set ? "••••••••" : ""} />
            </Field>
          </div>
          {save.error && <div className="mt-4"><ErrorBox error={save.error} /></div>}
          <Actions>
            {q.data.cloudflare_token_set && <Button type="button" variant="ghost" onClick={() => save.mutate(true)}>Remove token</Button>}
            <Button type="submit" loading={save.isPending}>Save</Button>
          </Actions>
        </form>
      )}
    </Card>
  );
}

// ---- alerts and connections ----

function Telegram() {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["telegram"], queryFn: () => api.get<TelegramView>("/settings/telegram") });
  const [token, setToken] = useState("");
  const [chat, setChat] = useState("");
  useEffect(() => { if (q.data?.chat_id) setChat(q.data.chat_id); }, [q.data?.chat_id]);
  const save = useMutation({
    mutationFn: () => api.put<TelegramView>("/settings/telegram", { bot_token: token || null, chat_id: chat }),
    onSuccess: (d) => { qc.setQueryData(["telegram"], d); setToken(""); toast("ok", "Telegram settings saved."); },
  });
  const test = useMutation({
    mutationFn: () => api.post("/settings/telegram/test"),
    onSuccess: () => toast("ok", "Test message sent. Check Telegram."),
  });
  const remove = useMutation({
    mutationFn: () => api.del<TelegramView>("/settings/telegram"),
    onSuccess: (d) => { qc.setQueryData(["telegram"], d); setChat(""); toast("ok", "Telegram alerts removed."); },
  });

  return (
    <Card>
      <Head
        icon={<Bell />}
        title="Telegram alerts"
        status={q.data ? (q.data.configured ? <Badge tone="green">Connected</Badge> : <Badge>Not set</Badge>) : null}
        text="Create a bot with @BotFather, send /start to it, then paste the bot token and your chat id."
      />
      {q.error ? <ErrorBox error={q.error} /> : !q.data ? <Skeleton className="h-24" /> : (
        <form onSubmit={(e) => { e.preventDefault(); save.mutate(); }}>
          <div className="grid gap-4 sm:grid-cols-2">
            <Field label="Bot token" htmlFor="tg-token" help={q.data.token_set ? "A token is saved (hidden). Leave empty to keep it." : undefined}>
              <Input id="tg-token" type="password" autoComplete="off" placeholder={q.data.token_set ? "••••••••" : "123456:ABC..."} value={token} onChange={(e) => setToken(e.target.value)} required={!q.data.token_set} />
            </Field>
            <Field label="Chat id" htmlFor="tg-chat"><Input id="tg-chat" inputMode="numeric" value={chat} onChange={(e) => setChat(e.target.value)} required /></Field>
          </div>
          {(save.error || test.error || remove.error) && <div className="mt-4"><ErrorBox error={save.error || test.error || remove.error} /></div>}
          <Actions>
            {q.data.configured && <Button type="button" variant="ghost" loading={remove.isPending} onClick={() => remove.mutate()}>Remove</Button>}
            {q.data.configured && <Button type="button" variant="secondary" loading={test.isPending} onClick={() => test.mutate()}>Send test</Button>}
            <Button type="submit" loading={save.isPending}>Save</Button>
          </Actions>
        </form>
      )}
    </Card>
  );
}

function AiAccessLink() {
  return (
    <Card className="flex flex-col gap-3 sm:flex-row sm:items-center">
      <div className="flex flex-1 items-start gap-3">
        <div className="flex size-8 shrink-0 items-center justify-center rounded-[var(--r-ctl)] border border-[var(--border)] bg-[var(--side)] text-[var(--muted)]"><Bot className="size-4" /></div>
        <div>
          <h3 className="text-sm font-semibold tracking-[-0.01em]">AI access (MCP)</h3>
          <p className="mt-1 text-sm text-[var(--muted)]">Let AI agents like Claude Code, Cursor or Codex manage this panel, each with its own key.</p>
        </div>
      </div>
      <Link to="/ai-access" className="inline-flex min-h-[var(--ctl-h)] shrink-0 items-center gap-1.5 self-start rounded-[var(--r-ctl)] px-3 text-sm font-medium text-accent transition-colors hover:bg-[var(--hover)] sm:self-center">
        Manage AI keys →
      </Link>
    </Card>
  );
}

// ---- panel ----

function Appearance() {
  const [t, setT] = useState<Theme>(getTheme());
  const [acc, setAcc] = useState<Accent>(getAccent());
  useEffect(() => {
    const sync = () => { setT(getTheme()); setAcc(getAccent()); };
    window.addEventListener("np-theme", sync);
    return () => window.removeEventListener("np-theme", sync);
  }, []);
  return (
    <Card>
      <Head icon={<Palette />} title="Appearance" text="Saved in this browser only." />
      <div className="grid gap-6 sm:grid-cols-[auto_1fr]">
        <div className="space-y-2">
          <p className="text-[13px] font-medium">Theme</p>
          <Segmented label="Theme" value={t} onChange={(x) => { setTheme(x); setT(x); }} options={[
            { value: "system", label: "System" }, { value: "light", label: "Light" }, { value: "dark", label: "Dark" },
          ]} />
        </div>
        <div className="space-y-2">
          <p className="text-[13px] font-medium">Theme colour</p>
          <div className="flex flex-wrap gap-2" role="radiogroup" aria-label="Theme colour" data-testid="accent-picker">
            {ACCENTS.map((a) => (
              <button key={a.id} type="button" role="radio" aria-checked={acc === a.id} aria-label={a.label} title={a.label}
                onClick={() => { setAccent(a.id); setAcc(a.id); }}
                className={cn(
                  "relative flex size-9 items-center justify-center rounded-full transition-[box-shadow,transform] duration-150 hover:scale-105 max-md:size-11",
                  "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[var(--fg)]",
                  acc === a.id ? "ring-2 ring-[var(--fg)] ring-offset-2 ring-offset-[var(--card)]" : "ring-1 ring-black/10",
                )}
                style={{ background: `linear-gradient(135deg, ${a.light} 50%, ${a.dark} 50%)` }}>
                {acc === a.id && <Check className="size-4 text-white drop-shadow" aria-hidden />}
              </button>
            ))}
          </div>
          <p className="text-xs text-[var(--muted)]">Buttons, links and highlights use this colour.</p>
        </div>
      </div>
    </Card>
  );
}

// ---- page ----

const SECTIONS = [
  { id: "account", title: "Account", text: "How you sign in to this panel." },
  { id: "address", title: "Panel address", text: "The domain the panel opens at, and how certificates are requested." },
  { id: "connections", title: "Alerts and connections", text: "Where the panel sends alerts and which outside services it may use." },
  { id: "panel", title: "Panel", text: "Version, updates and how the panel looks." },
] as const;
type SectionId = (typeof SECTIONS)[number]["id"];

function Section({ id, children }: { id: SectionId; children: ReactNode }) {
  const s = SECTIONS.find((x) => x.id === id)!;
  return (
    <section id={`settings-${id}`} aria-labelledby={`settings-${id}-h`} className="scroll-mt-20">
      <div className="mb-4">
        <h2 id={`settings-${id}-h`} className="text-base font-semibold tracking-[-0.01em]">{s.title}</h2>
        <p className="mt-0.5 text-sm text-[var(--muted)]">{s.text}</p>
      </div>
      <div className="space-y-4">{children}</div>
    </section>
  );
}

/** Desktop-only list of the sections; marks the one in view. */
function SectionNav() {
  const [active, setActive] = useState<SectionId>("account");
  useEffect(() => {
    const els = SECTIONS.map((s) => document.getElementById(`settings-${s.id}`)).filter((e): e is HTMLElement => !!e);
    const io = new IntersectionObserver((entries) => {
      const seen = entries.filter((e) => e.isIntersecting).sort((a, b) => a.boundingClientRect.top - b.boundingClientRect.top);
      if (seen[0]) setActive(seen[0].target.id.replace("settings-", "") as SectionId);
    }, { rootMargin: "-80px 0px -60% 0px" });
    els.forEach((e) => io.observe(e));
    return () => io.disconnect();
  }, []);
  return (
    <nav aria-label="Sections" className="sticky top-20 hidden self-start lg:block">
      <ul className="space-y-0.5 border-l border-[var(--border)]">
        {SECTIONS.map((s) => (
          <li key={s.id}>
            <a href={`#settings-${s.id}`}
              aria-current={active === s.id ? "true" : undefined}
              onClick={(e) => { e.preventDefault(); setActive(s.id); document.getElementById(`settings-${s.id}`)?.scrollIntoView({ behavior: "smooth", block: "start" }); }}
              className={cn(
                "-ml-px flex items-center gap-1.5 border-l-2 py-1.5 pl-3.5 text-sm transition-colors",
                active === s.id ? "border-accent font-medium text-[var(--fg)]" : "border-transparent text-[var(--muted)] hover:text-[var(--fg)]",
              )}>
              {s.title}
              {active === s.id && <ArrowRight className="size-3 opacity-50" aria-hidden />}
            </a>
          </li>
        ))}
      </ul>
    </nav>
  );
}

/** Opened as /settings#<card id> (Home's "Update available"): bring that card
 *  into view, again once the cards above it have loaded and moved it. */
function useScrollToHash() {
  useEffect(() => {
    const id = window.location.hash.slice(1);
    if (!/^settings-[a-z-]+$/.test(id)) return;
    const go = () => document.getElementById(id)?.scrollIntoView({ block: "start" });
    const t = [0, 400, 1000].map((ms) => window.setTimeout(go, ms));
    // the owner scrolls on their own: stop moving the page
    const stop = () => t.forEach(window.clearTimeout);
    const ev = ["wheel", "touchstart", "keydown"] as const;
    ev.forEach((e) => window.addEventListener(e, stop, { once: true, passive: true }));
    return () => { stop(); ev.forEach((e) => window.removeEventListener(e, stop)); };
  }, []);
}

export function SettingsPage({ me }: { me: Me }) {
  useScrollToHash();
  return (
    <>
      <PageHeader title="Settings" subtitle="Your account, the panel's address, alerts and updates." />
      <div className="grid gap-10 lg:grid-cols-[176px_minmax(0,1fr)]">
        <SectionNav />
        <div className="max-w-3xl space-y-12">
          <Section id="account">
            <TwoFactor me={me} />
            <Password />
          </Section>
          <Section id="address">
            <PanelDomain />
            <Certificates />
          </Section>
          <Section id="connections">
            <Telegram />
            <GithubSettings />
            <AiAccessLink />
          </Section>
          <Section id="panel">
            <UpdateCard />
            <Appearance />
          </Section>
        </div>
      </div>
    </>
  );
}
