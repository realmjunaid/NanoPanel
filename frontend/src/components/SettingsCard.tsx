// Pieces shared by the cards on the Settings page (Settings.tsx, GitHub.tsx, Update.tsx).
import type { ReactNode } from "react";
import { cn } from "../lib/utils";

/** Card header: icon in a small box, title, one line of explanation, and a status badge on the right. */
export function SettingsHead({ icon, title, text, status }: { icon: ReactNode; title: string; text?: ReactNode; status?: ReactNode }) {
  return (
    <div className="mb-5 flex items-start gap-3">
      <div className="flex size-8 shrink-0 items-center justify-center rounded-[var(--r-ctl)] border border-[var(--border)] bg-[var(--side)] text-[var(--muted)] [&>svg]:size-4">{icon}</div>
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
          <h3 className="text-sm font-semibold tracking-[-0.01em]">{title}</h3>
          {status}
        </div>
        {text && <p className="mt-1 text-sm text-[var(--muted)]">{text}</p>}
      </div>
    </div>
  );
}

/** The row of buttons at the bottom of a card (inside Card's p-5), set apart by a line. */
export function SettingsActions({ children, note, className }: { children: ReactNode; note?: ReactNode; className?: string }) {
  return (
    <div className={cn("-mx-5 -mb-5 mt-5 flex flex-wrap items-center justify-end gap-2 rounded-b-[var(--r-card)] border-t border-[var(--border)] bg-[var(--side)] px-5 py-3", className)}>
      {note && <p className="mr-auto text-xs text-[var(--muted)]">{note}</p>}
      {children}
    </div>
  );
}
