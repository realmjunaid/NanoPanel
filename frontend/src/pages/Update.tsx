// Settings card: panel self-update and rollback.
import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { RefreshCw, RotateCcw } from "lucide-react";
import { api, type UpdateView } from "../lib/api";
import { Badge, Button, Card, CardTitle, Dialog, ErrorBox, Field, Input, Skeleton, useToast } from "../components/ui";
import { timeAgo } from "../lib/utils";

function PasswordDialog({ open, title, text, action, onClose, onConfirm, loading, error }: {
  open: boolean; title: string; text: string; action: string; onClose: () => void; onConfirm: (pw: string) => void; loading: boolean; error: unknown;
}) {
  const [pw, setPw] = useState("");
  useEffect(() => { if (open) setPw(""); }, [open]);
  return (
    <Dialog open={open} onClose={onClose} title={title}>
      <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); onConfirm(pw); }}>
        <p className="text-sm text-[var(--muted)]">{text}</p>
        <Field label="Your password" htmlFor="upd-pw"><Input id="upd-pw" type="password" autoComplete="current-password" value={pw} onChange={(e) => setPw(e.target.value)} autoFocus /></Field>
        {error ? <ErrorBox error={error} /> : null}
        <div className="flex justify-end gap-2">
          <Button type="button" variant="secondary" onClick={onClose}>Cancel</Button>
          <Button type="submit" loading={loading} disabled={!pw}>{action}</Button>
        </div>
      </form>
    </Dialog>
  );
}

export function UpdateCard() {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["update"], queryFn: () => api.get<UpdateView>("/update") });
  const [url, setUrl] = useState("");
  const [dlg, setDlg] = useState<"apply" | "rollback" | null>(null);
  useEffect(() => { setUrl(q.data?.source ?? ""); }, [q.data?.source]);
  const set = (v: UpdateView) => qc.setQueryData(["update"], v);
  const saveSource = useMutation({ mutationFn: () => api.put<UpdateView>("/update/source", { url }), onSuccess: (v) => { set(v); toast("ok", "Update address saved."); } });
  const check = useMutation({ mutationFn: () => api.post<UpdateView>("/update/check"), onSuccess: set });
  const done = (r: { message: string }) => { setDlg(null); toast("ok", r.message); qc.invalidateQueries({ queryKey: ["update"] }); };
  const apply = useMutation({ mutationFn: (password: string) => api.post<{ message: string }>("/update/apply", { password }), onSuccess: done });
  const rollback = useMutation({ mutationFn: (password: string) => api.post<{ message: string }>("/update/rollback", { password }), onSuccess: done });
  const v = q.data;
  const last = v?.agent?.last;
  return (
    <Card>
      <CardTitle icon={<RefreshCw className="size-5" />} action={v && (v.available ? <Badge tone="amber">{v.available.version} available</Badge> : <Badge>v{v.current}</Badge>)}>Panel updates</CardTitle>
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !v ? <Skeleton className="h-24" /> : (
        <div className="space-y-4 text-sm" data-testid="update">
          <p className="text-[var(--muted)]">You run NanoPanel {v.current}. Updates are checked against their SHA-256, the panel is backed up first, and if the new version does not start, the old one comes back by itself.</p>
          {v.agent?.pending && <p className="text-amber-600">Updating to {v.agent.pending.to}: waiting for the new panel to start.</p>}
          {last && <p className={last.ok ? "text-green-700 dark:text-green-400" : "text-red-600"}>{last.message} <span className="text-[var(--muted)]">({timeAgo(last.at)})</span></p>}
          <form className="flex flex-wrap items-end gap-2" onSubmit={(e) => { e.preventDefault(); saveSource.mutate(); }}>
            <div className="min-w-60 flex-1">
              <Field label="Release address (latest.json)" htmlFor="upd-url" help="Official releases from GitHub by default. Change it only if you publish your own builds (scripts/package.sh).">
                <Input id="upd-url" value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://example.com/nanopanel/latest.json" />
              </Field>
            </div>
            <Button type="submit" variant="secondary" loading={saveSource.isPending} disabled={url === (v.source ?? "")}>Save</Button>
          </form>
          {saveSource.error && <ErrorBox error={saveSource.error} />}
          {v.check?.error && <p className="text-red-600">Last check failed: {v.check.error}</p>}
          {v.available ? (
            <div className="space-y-2 rounded-xl border border-[var(--border)] p-3">
              <p className="font-medium">NanoPanel {v.available.version}</p>
              {v.available.notes && <p className="whitespace-pre-wrap text-[var(--muted)]">{v.available.notes}</p>}
              <Button onClick={() => setDlg("apply")}>Update to {v.available.version}</Button>
            </div>
          ) : v.check?.manifest ? <p>You run the newest version (checked {timeAgo(v.check.checked_at)}).</p> : null}
          <div className="flex flex-wrap gap-2">
            {v.source && <Button variant="secondary" onClick={() => check.mutate()} loading={check.isPending}>Check now</Button>}
            {v.agent?.previous && (v.agent.pending || v.agent.previous !== v.current) && (
              <Button variant="ghost" onClick={() => setDlg("rollback")}><RotateCcw className="size-4" />Go back to {v.agent.previous}</Button>
            )}
          </div>
          {check.error && <ErrorBox error={check.error} />}
        </div>
      )}
      <PasswordDialog open={dlg === "apply"} onClose={() => { setDlg(null); apply.reset(); }} title={`Update to ${v?.available?.version ?? ""}?`}
        text="The panel is backed up, the release is checked and installed, and the panel restarts. You may need to reload this page."
        action="Update now" onConfirm={(pw) => apply.mutate(pw)} loading={apply.isPending} error={apply.error} />
      <PasswordDialog open={dlg === "rollback"} onClose={() => { setDlg(null); rollback.reset(); }} title={`Go back to ${v?.agent?.previous ?? ""}?`}
        text="The kept binaries are put back and the panel restarts." action="Go back" onConfirm={(pw) => rollback.mutate(pw)} loading={rollback.isPending} error={rollback.error} />
    </Card>
  );
}
