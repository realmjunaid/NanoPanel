import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { Bell, Bot, Check, CheckCircle2, Globe, KeyRound, Lock, Palette, ShieldCheck, Award, XCircle } from "lucide-react";
import { GithubSettings } from "./GitHub";
import { UpdateCard } from "./Update";
import { api, type AcmeView, type Me, type PanelDomainView, type TelegramView, type TotpSetup } from "../lib/api";
import { Badge, Button, Card, CardTitle, ErrorBox, Field, Input, Skeleton, Toggle, useToast } from "../components/ui";
import { PageHeader } from "../components/Layout";
import { ACCENTS, getAccent, getTheme, setAccent, setTheme, type Accent, type Theme } from "../lib/theme";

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
      <CardTitle icon={<ShieldCheck className="size-4" />} action={me.two_factor_enabled ? <Badge tone="green">On</Badge> : <Badge tone="amber">Off</Badge>}>
        Two-factor sign-in
      </CardTitle>
      {me.two_factor_enabled ? (
        <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); disable.mutate(); }}>
          <p className="text-sm text-[var(--muted)]">To turn it off, confirm with your password and a current code.</p>
          <Field label="Password" htmlFor="dis-pw"><Input id="dis-pw" type="password" value={pw} onChange={(e) => setPw(e.target.value)} required /></Field>
          <Field label="6-digit code" htmlFor="dis-code"><Input id="dis-code" inputMode="numeric" maxLength={6} value={code} onChange={(e) => setCode(e.target.value.replace(/\D/g, ""))} required /></Field>
          {disable.error && <ErrorBox error={disable.error} />}
          <Button type="submit" variant="danger" loading={disable.isPending}>Turn off 2FA</Button>
        </form>
      ) : !setup ? (
        <div className="space-y-4">
          <p className="text-sm text-[var(--muted)]">Use an authenticator app (Google Authenticator, Aegis, 1Password, Authy) to get a 6-digit code at every sign-in.</p>
          {start.error && <ErrorBox error={start.error} />}
          <Button onClick={() => start.mutate()} loading={start.isPending}><KeyRound className="size-4" /> Set up 2FA</Button>
        </div>
      ) : (
        <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); enable.mutate(); }}>
          <p className="text-sm">1. Scan this QR code with your authenticator app.</p>
          <img
            src={`data:image/svg+xml;base64,${btoa(setup.qr_svg)}`}
            alt="2FA QR code"
            className="size-48 rounded-[var(--r-ctl)] border border-[var(--border)] bg-white p-2"
          />
          <p className="text-xs text-[var(--muted)]">Can't scan? Enter this key: <code className="break-all font-mono" data-testid="totp-secret">{setup.secret}</code></p>
          <Field label="2. Enter the 6-digit code" htmlFor="en-code">
            <Input id="en-code" inputMode="numeric" autoComplete="one-time-code" maxLength={6} value={code} onChange={(e) => setCode(e.target.value.replace(/\D/g, ""))} required />
          </Field>
          {enable.error && <ErrorBox error={enable.error} />}
          <div className="flex gap-2">
            <Button type="submit" loading={enable.isPending} disabled={code.length !== 6}>Turn on 2FA</Button>
            <Button type="button" variant="ghost" onClick={() => setSetup(null)}>Cancel</Button>
          </div>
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
      <CardTitle icon={<Lock className="size-4" />}>Password</CardTitle>
      <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); m.mutate(); }}>
        <Field label="Current password" htmlFor="cur-pw"><Input id="cur-pw" type="password" autoComplete="current-password" value={cur} onChange={(e) => setCur(e.target.value)} required /></Field>
        <Field label="New password" htmlFor="new-pw" help="At least 12 characters."><Input id="new-pw" type="password" autoComplete="new-password" minLength={12} value={nw} onChange={(e) => setNw(e.target.value)} required /></Field>
        {m.error && <ErrorBox error={m.error} />}
        <Button type="submit" loading={m.isPending}>Change password</Button>
      </form>
    </Card>
  );
}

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
      <CardTitle icon={<Bell className="size-4" />} action={q.data?.configured ? <Badge tone="green">Connected</Badge> : <Badge>Not set</Badge>}>
        Telegram alerts
      </CardTitle>
      {q.error ? <ErrorBox error={q.error} /> : !q.data ? <Skeleton className="h-32" /> : (
        <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); save.mutate(); }}>
          <p className="text-sm text-[var(--muted)]">Create a bot with @BotFather, send /start to it, then paste the token and your chat id.</p>
          <Field label="Bot token" htmlFor="tg-token" help={q.data.token_set ? "A token is saved (hidden). Leave empty to keep it." : undefined}>
            <Input id="tg-token" type="password" autoComplete="off" placeholder={q.data.token_set ? "••••••••" : "123456:ABC..."} value={token} onChange={(e) => setToken(e.target.value)} required={!q.data.token_set} />
          </Field>
          <Field label="Chat id" htmlFor="tg-chat"><Input id="tg-chat" inputMode="numeric" value={chat} onChange={(e) => setChat(e.target.value)} required /></Field>
          {(save.error || test.error || remove.error) && <ErrorBox error={save.error || test.error || remove.error} />}
          <div className="flex flex-wrap gap-2">
            <Button type="submit" loading={save.isPending}>Save</Button>
            {q.data.configured && <Button type="button" variant="secondary" loading={test.isPending} onClick={() => test.mutate()}>Send test</Button>}
            {q.data.configured && <Button type="button" variant="ghost" loading={remove.isPending} onClick={() => remove.mutate()}>Remove</Button>}
          </div>
        </form>
      )}
    </Card>
  );
}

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

  return (
    <Card>
      <CardTitle
        icon={<Globe className="size-4" />}
        action={q.data?.ssl ? <Badge tone="green">HTTPS</Badge> : q.data?.domain ? <Badge tone="amber">DNS</Badge> : <Badge>Off</Badge>}
      >
        Panel domain
      </CardTitle>
      {q.error ? <ErrorBox error={q.error} /> : !q.data ? <Skeleton className="h-32" /> : (
        <div className="space-y-4">
          <p className="text-sm text-[var(--muted)]">
            Open the panel at a domain instead of the VPS IP and port. Add an A record to this server
            {q.data.server_ips.length ? ` (${q.data.server_ips.join(", ")})` : ""}, then enable HTTPS.
          </p>
          <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); save.mutate(); }}>
            <Field label="Domain" htmlFor="panel-domain" help="Example: panel.example.com">
              <Input id="panel-domain" value={domain} onChange={(e) => setDomain(e.target.value.toLowerCase())} placeholder="panel.example.com" required />
            </Field>
            {(save.error || remove.error) && <ErrorBox error={save.error || remove.error} />}
            <div className="flex flex-wrap gap-2">
              <Button type="submit" loading={save.isPending}>Save domain</Button>
              {q.data.domain && <Button type="button" variant="ghost" loading={remove.isPending} onClick={() => remove.mutate()}>Remove</Button>}
              {q.data.domain && <Button type="button" variant="secondary" loading={refresh.isPending} onClick={() => refresh.mutate()}>Check DNS</Button>}
            </div>
          </form>
          {q.data.domain && q.data.dns && (
            <div className="flex items-start gap-2 text-sm" data-testid="panel-dns">
              {q.data.dns.points_here ? <CheckCircle2 className="mt-0.5 size-4 text-ok" /> : <XCircle className="mt-0.5 size-4 text-warn" />}
              <div>
                <p className="font-medium">{q.data.domain}</p>
                <p className="text-[var(--muted)]">
                  {q.data.dns.points_here
                    ? "points to this server"
                    : q.data.dns.addresses.length
                      ? `points to ${q.data.dns.addresses.join(", ")}`
                      : "no DNS record yet"}
                </p>
                <p className="text-xs text-[var(--muted)]">
                  This server: {q.data.server_ips.length ? q.data.server_ips.join(", ") : "address not found"}
                </p>
              </div>
            </div>
          )}
          {q.data.domain && q.data.url && (
            <p className="text-sm">Panel URL: <a className="text-accent" href={q.data.url}>{q.data.url}</a></p>
          )}
          {q.data.domain && !q.data.ssl && (
            <form className="space-y-3 border-t border-[var(--border)] pt-4" onSubmit={(e) => { e.preventDefault(); ssl.mutate(); }}>
              <p className="text-sm font-medium">Enable HTTPS</p>
              <div className="flex flex-wrap gap-2">
                <Button type="button" variant={method === "http" ? "primary" : "secondary"} onClick={() => setMethod("http")}>HTTP (port 80)</Button>
                <Button type="button" variant={method === "cloudflare" ? "primary" : "secondary"} disabled={!q.data.cloudflare_available} onClick={() => setMethod("cloudflare")}>
                  Cloudflare DNS
                </Button>
              </div>
              {method === "http" && <Toggle id="panel-skipdns" checked={skipDns} onChange={setSkipDns} label="Skip the DNS check" />}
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
      <CardTitle icon={<Award className="size-4" />}>SSL certificates</CardTitle>
      {q.error ? <ErrorBox error={q.error} /> : !q.data ? <Skeleton className="h-32" /> : (
        <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); save.mutate(false); }}>
          <Field label="Email for Let's Encrypt" htmlFor="acme-email" help="Optional. Let's Encrypt writes here if a certificate has a problem.">
            <Input id="acme-email" type="email" value={email} onChange={(e) => setEmail(e.target.value)} placeholder="you@example.com" />
          </Field>
          <Field label="Cloudflare API token" htmlFor="cf-token" help={q.data.cloudflare_token_set ? "A token is saved (hidden). Leave empty to keep it." : "Optional. For DNS checks through Cloudflare. Permission: Zone > DNS > Edit."}>
            <Input id="cf-token" type="password" autoComplete="off" value={token} onChange={(e) => setToken(e.target.value)} placeholder={q.data.cloudflare_token_set ? "••••••••" : ""} />
          </Field>
          {save.error && <ErrorBox error={save.error} />}
          <div className="flex flex-wrap gap-2">
            <Button type="submit" loading={save.isPending}>Save</Button>
            {q.data.cloudflare_token_set && <Button type="button" variant="ghost" onClick={() => save.mutate(true)}>Remove token</Button>}
          </div>
        </form>
      )}
    </Card>
  );
}

function AiAccessLink() {
  return (
    <Card>
      <CardTitle icon={<Bot className="size-4" />}>AI access (MCP)</CardTitle>
      <p className="mb-4 text-sm text-[var(--muted)]">Let AI agents like Claude Code, Cursor or Codex manage this panel with their own keys.</p>
      <Link to="/ai-access" className="text-sm font-medium text-accent hover:underline">Manage AI keys →</Link>
    </Card>
  );
}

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
      <CardTitle icon={<Palette className="size-4" />}>Appearance</CardTitle>
      <div className="flex flex-wrap gap-2" role="radiogroup" aria-label="Theme">
        {(["system", "light", "dark"] as Theme[]).map((x) => (
          <Button key={x} role="radio" aria-checked={t === x} variant={t === x ? "primary" : "secondary"} onClick={() => { setTheme(x); setT(x); }}>
            {x[0].toUpperCase() + x.slice(1)}
          </Button>
        ))}
      </div>
      <p className="mt-5 mb-2 text-[13px] font-medium">Theme colour</p>
      <div className="flex flex-wrap gap-2.5" role="radiogroup" aria-label="Theme colour" data-testid="accent-picker">
        {ACCENTS.map((a) => (
          <button key={a.id} type="button" role="radio" aria-checked={acc === a.id} aria-label={a.label} title={a.label}
            onClick={() => { setAccent(a.id); setAcc(a.id); }}
            className="relative flex size-9 items-center justify-center rounded-full border border-[var(--border)] transition-transform duration-150 hover:scale-105 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[var(--fg)]"
            style={{ background: `linear-gradient(135deg, ${a.light} 50%, ${a.dark} 50%)` }}>
            {acc === a.id && <Check className="size-4 text-white drop-shadow" aria-hidden />}
          </button>
        ))}
      </div>
      <p className="mt-2 text-xs text-[var(--muted)]">Buttons, links and highlights use this colour. Saved in this browser.</p>
    </Card>
  );
}

export function SettingsPage({ me }: { me: Me }) {
  return (
    <>
      <PageHeader title="Settings" subtitle="Your account, alerts, updates and appearance." />
      <div className="grid gap-6 lg:grid-cols-2">
        <TwoFactor me={me} />
        <Password />
        <PanelDomain />
        <Telegram />
        <GithubSettings />
        <Certificates />
        <UpdateCard />
        <AiAccessLink />
        <Appearance />
      </div>
    </>
  );
}
