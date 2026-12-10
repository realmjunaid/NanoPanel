import { useState } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { KeyRound } from "lucide-react";
import { api, type LoginResp } from "../lib/api";
import { Button, Card, ErrorBox, Field, Input } from "../components/ui";
import { Logo } from "../components/Logo";

function Shell({ title, subtitle, children }: { title: string; subtitle: string; children: React.ReactNode }) {
  return (
    <div className="flex min-h-full items-center justify-center bg-[var(--side)] p-4 [background-image:radial-gradient(var(--border)_1px,transparent_1px)] [background-size:20px_20px]">
      <Card className="np-dialog w-full max-w-sm p-6 shadow-[0_8px_30px_-12px_rgb(0_0_0/0.15)] sm:p-8">
        <div className="mb-6 flex flex-col items-center gap-3 text-center">
          <Logo className="size-10" />
          <div>
            <h1 className="text-xl font-semibold tracking-[-0.02em]">{title}</h1>
            <p className="mt-1 text-sm text-[var(--muted)]">{subtitle}</p>
          </div>
        </div>
        {children}
      </Card>
    </div>
  );
}

export function SetupPage({ product }: { product: string }) {
  const qc = useQueryClient();
  const [token, setToken] = useState("");
  const [username, setUsername] = useState("admin");
  const [pw, setPw] = useState("");
  const [pw2, setPw2] = useState("");
  const m = useMutation({
    mutationFn: () => api.post("/setup", { setup_token: token, username, password: pw }),
    onSuccess: () => qc.invalidateQueries(),
  });
  const mismatch = pw2.length > 0 && pw !== pw2;
  return (
    <Shell title={`Welcome to ${product}`} subtitle="Create your admin account. This page works only once.">
      <form
        className="space-y-4"
        onSubmit={(e) => {
          e.preventDefault();
          if (!mismatch) m.mutate();
        }}
      >
        <Field label="Setup token" htmlFor="token" help="Shown at the end of the installer. Also in /var/lib/nanopanel/setup-token.">
          <Input id="token" value={token} onChange={(e) => setToken(e.target.value)} autoComplete="off" required />
        </Field>
        <Field label="Username" htmlFor="username" help="Lowercase letters, digits, dot, dash or underscore.">
          <Input id="username" value={username} onChange={(e) => setUsername(e.target.value)} autoComplete="username" required />
        </Field>
        <Field label="Password" htmlFor="pw" help="At least 12 characters. A long phrase is best.">
          <Input id="pw" type="password" value={pw} onChange={(e) => setPw(e.target.value)} autoComplete="new-password" required minLength={12} />
        </Field>
        <Field label="Repeat password" htmlFor="pw2">
          <Input id="pw2" type="password" value={pw2} onChange={(e) => setPw2(e.target.value)} autoComplete="new-password" required />
        </Field>
        {mismatch && <p className="text-sm text-danger">Passwords do not match.</p>}
        {m.error && <ErrorBox error={m.error} />}
        <Button type="submit" className="w-full" loading={m.isPending} disabled={mismatch}>
          Create admin account
        </Button>
      </form>
    </Shell>
  );
}

export function LoginPage({ product }: { product: string }) {
  const qc = useQueryClient();
  const [username, setUsername] = useState("");
  const [pw, setPw] = useState("");
  const [tfToken, setTfToken] = useState<string | null>(null);
  const [code, setCode] = useState("");

  const login = useMutation({
    mutationFn: () => api.post<LoginResp>("/auth/login", { username, password: pw }),
    onSuccess: (r) => {
      if (r.two_factor_token) setTfToken(r.two_factor_token);
      else qc.invalidateQueries();
    },
  });
  const verify = useMutation({
    mutationFn: () => api.post<LoginResp>("/auth/login/2fa", { two_factor_token: tfToken, code }),
    onSuccess: () => qc.invalidateQueries(),
    onError: (e: { status?: number; hint?: string }) => {
      if (e.hint?.includes("expired")) {
        setTfToken(null);
        setCode("");
      }
    },
  });

  if (tfToken) {
    return (
      <Shell title="Two-factor code" subtitle="Enter the 6-digit code from your authenticator app.">
        <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); verify.mutate(); }}>
          <Field label="Code" htmlFor="code">
            <Input
              id="code"
              inputMode="numeric"
              autoComplete="one-time-code"
              pattern="[0-9]{6}"
              maxLength={6}
              value={code}
              onChange={(e) => setCode(e.target.value.replace(/\D/g, ""))}
              className="text-center text-lg tracking-[0.4em]"
              autoFocus
              required
            />
          </Field>
          {verify.error && <ErrorBox error={verify.error} />}
          <Button type="submit" className="w-full" loading={verify.isPending} disabled={code.length !== 6}>
            <KeyRound className="size-4" /> Verify
          </Button>
          <Button type="button" variant="ghost" className="w-full" onClick={() => { setTfToken(null); setCode(""); }}>
            Back
          </Button>
        </form>
      </Shell>
    );
  }

  return (
    <Shell title={`Sign in to ${product}`} subtitle="Admin access only.">
      <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); login.mutate(); }}>
        <Field label="Username" htmlFor="username">
          <Input id="username" value={username} onChange={(e) => setUsername(e.target.value)} autoComplete="username" autoFocus required />
        </Field>
        <Field label="Password" htmlFor="password">
          <Input id="password" type="password" value={pw} onChange={(e) => setPw(e.target.value)} autoComplete="current-password" required />
        </Field>
        {login.error && <ErrorBox error={login.error} />}
        <Button type="submit" className="w-full" loading={login.isPending}>Sign in</Button>
        <p className="text-center text-xs text-[var(--muted)]">
          Locked out? Run <code className="rounded bg-black/5 px-1 dark:bg-white/10">sudo -u nanopanel nanopanel reset-admin</code> over SSH.
        </p>
      </form>
    </Shell>
  );
}
