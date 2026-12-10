import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Copy, KeyRound, LogIn, Plug } from "lucide-react";
import { api, type OkMsg, type Site } from "../lib/api";
import { Button, Card, CardTitle, ErrorBox, Field, Input, Skeleton, useToast } from "../components/ui";
import { genPassword } from "../lib/utils";

interface AdminInfo { users: string[]; users_error: string | null; reset_cmd: string; connector: string; login_path: string; ttl_secs: number }

/** Admin sign-in and password reset for Laravel, Node.js and Python projects. */
export function AppAdminTab({ site }: { site: Site }) {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["app-admin", site.name], queryFn: () => api.get<AdminInfo>(`/sites/${site.name}/admin`) });
  const [as, setAs] = useState("");
  const [pw, setPw] = useState({ user: "", password: genPassword() });
  const [cmd, setCmd] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const laravel = site.kind === "laravel";
  const users = q.data?.users ?? [];
  const loginAs = as || users[0] || "";

  const open = async () => {
    const w = window.open("about:blank", "_blank");
    setBusy(true);
    try {
      const r = await api.post<{ url: string }>(`/sites/${site.name}/admin/login`, { user: loginAs });
      if (w) { w.opener = null; w.location.href = r.url; } else { window.location.href = r.url; }
    } catch (e) {
      w?.close();
      toast("error", e instanceof Error ? e.message : "Could not sign in.");
    } finally {
      setBusy(false);
    }
  };
  const reset = useMutation({
    mutationFn: () => api.post<OkMsg>(`/sites/${site.name}/admin/password`, pw),
    onSuccess: (r) => toast("ok", r.message || `Password changed for ${pw.user}. Copy it now.`),
  });
  const saveCmd = useMutation({
    mutationFn: () => api.put(`/sites/${site.name}/admin`, { reset_cmd: cmd ?? "" }),
    onSuccess: () => { qc.invalidateQueries({ queryKey: ["app-admin", site.name] }); setCmd(null); toast("ok", "Saved."); },
  });

  if (q.error) return <ErrorBox error={q.error} onRetry={() => q.refetch()} />;
  if (!q.data) return <Skeleton className="h-40" />;
  const d = q.data;
  const cmdValue = cmd ?? d.reset_cmd;
  return (
    <div className="grid gap-6 lg:grid-cols-2">
      <Card>
        <CardTitle icon={<LogIn className="size-4" />}>Admin sign-in</CardTitle>
        <div className="space-y-3 text-sm">
          <p className="text-[var(--muted)]">Opens your app's admin area already signed in. The link works once, for {d.ttl_secs} seconds. Your app needs the connector below (add it once).</p>
          <Field label="Sign in as" htmlFor="adm-user" help={laravel ? (d.users_error ? `Could not read the users: ${d.users_error}` : "Email or name of a user in your app.") : "The user name or email your connector looks up."}>
            <Input id="adm-user" list="adm-users" value={as || loginAs} onChange={(e) => setAs(e.target.value)} autoComplete="off" placeholder="admin@example.com" />
            <datalist id="adm-users">{users.map((u) => <option key={u} value={u} />)}</datalist>
          </Field>
          <Button onClick={open} loading={busy} disabled={!loginAs || !site.primary_domain}><LogIn className="size-4" /> Open admin</Button>
        </div>
      </Card>

      <Card>
        <CardTitle icon={<KeyRound className="size-4" />}>Reset an admin password</CardTitle>
        {!laravel && (
          <form className="mb-4 space-y-2" onSubmit={(e) => { e.preventDefault(); saveCmd.mutate(); }}>
            <Field label="Reset command" htmlFor="adm-cmd" help="Runs in the live release as the app user. It gets the user in NANOPANEL_ADMIN_USER and the new password on stdin. No shell.">
              <Input id="adm-cmd" value={cmdValue} onChange={(e) => setCmd(e.target.value)} placeholder={site.kind === "node" ? "node scripts/reset-password.js" : "python manage.py reset_password"} className="font-mono" />
            </Field>
            {saveCmd.error && <ErrorBox error={saveCmd.error} />}
            <Button type="submit" variant="ghost" loading={saveCmd.isPending} disabled={cmd === null || cmd === d.reset_cmd}>Save command</Button>
          </form>
        )}
        <form className="space-y-3" onSubmit={(e) => { e.preventDefault(); reset.mutate(); }}>
          <Field label="User (email or name)" htmlFor="adm-ru"><Input id="adm-ru" list="adm-users" value={pw.user} onChange={(e) => setPw({ ...pw, user: e.target.value })} autoComplete="off" /></Field>
          <Field label="New password" htmlFor="adm-rp" help="At least 12 characters. Copy it before you save.">
            <div className="flex gap-2">
              <Input id="adm-rp" value={pw.password} onChange={(e) => setPw({ ...pw, password: e.target.value })} className="font-mono" autoComplete="new-password" />
              <Button type="button" variant="ghost" onClick={() => setPw({ ...pw, password: genPassword() })}>Generate</Button>
            </div>
          </Field>
          {reset.error && <ErrorBox error={reset.error} />}
          <Button type="submit" loading={reset.isPending} disabled={!pw.user || pw.password.length < 12 || (!laravel && !d.reset_cmd)}>Set password</Button>
          {laravel && <p className="text-xs text-[var(--muted)]">Uses your app's own User model and Hash, so the new password works with your normal login.</p>}
        </form>
      </Card>

      {d.connector && (
        <Card className="lg:col-span-2">
          <CardTitle icon={<Plug className="size-4" />} action={<Button variant="ghost" onClick={() => { void navigator.clipboard?.writeText(d.connector); toast("ok", "Copied."); }}><Copy className="size-4" /> Copy</Button>}>Connector (add once)</CardTitle>
          <p className="mb-3 text-sm text-[var(--muted)]">
            {laravel ? "Add this to routes/web.php and change /admin to your admin page." : site.kind === "node" ? "Add this to your Express app and sign the user in with your own auth where the comment says." : "Add this to your Flask app (FastAPI and Django work the same way) and sign the user in where the comment says."}
            {" "}It reads the one-time file the panel writes in the project folder, so nothing else is exposed.
          </p>
          <pre className="max-h-96 overflow-auto rounded-[var(--r-ctl)] bg-[var(--hover)] p-3 font-mono text-xs" data-testid="connector">{d.connector}</pre>
        </Card>
      )}
    </div>
  );
}
