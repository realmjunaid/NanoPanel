// Settings card: panel self-update and rollback.
import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { RefreshCw, RotateCcw } from "lucide-react";
import { api, type UpdateView } from "../lib/api";
import { SettingsHead } from "../components/SettingsCard";
import { Badge, Button, Card, Dialog, ErrorBox, Skeleton, useToast } from "../components/ui";
import { timeAgo } from "../lib/utils";

function ConfirmDialog({ open, title, text, action, onClose, onConfirm, loading, error }: {
  open: boolean; title: string; text: string; action: string; onClose: () => void; onConfirm: () => void; loading: boolean; error: unknown;
}) {
  return (
    <Dialog open={open} onClose={() => !loading && onClose()} title={title}>
      <div className="space-y-4">
        <p className="text-sm text-[var(--muted)]">{text}</p>
        {loading && <p className="text-sm text-[var(--muted)]" role="status">Working... keep this page open.</p>}
        {error ? <ErrorBox error={error} /> : null}
        <div className="flex justify-end gap-2">
          <Button type="button" variant="secondary" disabled={loading} onClick={onClose}>Cancel</Button>
          <Button type="button" loading={loading} onClick={onConfirm}>{action}</Button>
        </div>
      </div>
    </Dialog>
  );
}

export function UpdateCard() {
  const qc = useQueryClient();
  const toast = useToast();
  const q = useQuery({ queryKey: ["update"], queryFn: () => api.get<UpdateView>("/update") });
  const [dlg, setDlg] = useState<"apply" | "rollback" | null>(null);
  const set = (v: UpdateView) => qc.setQueryData(["update"], v);
  const check = useMutation({ mutationFn: () => api.post<UpdateView>("/update/check"), onSuccess: set });
  const done = (r: { message: string }) => { setDlg(null); toast("ok", r.message); qc.invalidateQueries({ queryKey: ["update"] }); };
  const apply = useMutation({ mutationFn: () => api.post<{ message: string }>("/update/apply"), onSuccess: done });
  const rollback = useMutation({ mutationFn: () => api.post<{ message: string }>("/update/rollback"), onSuccess: done });
  const v = q.data;
  const last = v?.agent?.last;
  return (
    <Card id="settings-update" className="scroll-mt-20">
      <SettingsHead icon={<RefreshCw />} title="Panel updates" text="Checked against their SHA-256, with a backup first. If the new version does not start, the old one comes back by itself."
        status={v && (v.available ? <Badge tone="amber">{v.available.version} available</Badge> : <Badge>v{v.current}</Badge>)} />
      {q.error ? <ErrorBox error={q.error} onRetry={() => q.refetch()} /> : !v ? <Skeleton className="h-24" /> : (
        <div className="space-y-4 text-sm" data-testid="update">
          {v.agent?.pending && <p className="text-warn">Updating to {v.agent.pending.to}: waiting for the new panel to start.</p>}
          {last && <p className={last.ok ? "text-green-700" : "text-danger"}>{last.message} <span className="text-[var(--muted)]">({timeAgo(last.at)})</span></p>}
          {v.check?.error && <p className="text-danger">Last check failed: {v.check.error}</p>}
          {v.available ? (
            <div className="space-y-2 rounded-[var(--r-ctl)] border border-[var(--border)] p-3">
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
      <ConfirmDialog open={dlg === "apply"} onClose={() => { setDlg(null); apply.reset(); }} title={`Update to ${v?.available?.version ?? ""}?`}
        text="The panel is backed up, the release is checked and installed, and the panel restarts. You may need to reload this page."
        action="Update now" onConfirm={() => apply.mutate()} loading={apply.isPending} error={apply.error} />
      <ConfirmDialog open={dlg === "rollback"} onClose={() => { setDlg(null); rollback.reset(); }} title={`Go back to ${v?.agent?.previous ?? ""}?`}
        text="The kept binaries are put back and the panel restarts." action="Go back" onConfirm={() => rollback.mutate()} loading={rollback.isPending} error={rollback.error} />
    </Card>
  );
}
