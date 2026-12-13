import * as React from "react";
import { createContext, useCallback, useContext, useState } from "react";
import { createPortal } from "react-dom";
import { AlertCircle, CheckCircle2, Loader2, X } from "lucide-react";
import { cn } from "../lib/utils";

type ButtonProps = React.ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: "primary" | "secondary" | "ghost" | "danger";
  size?: "sm" | "md";
  loading?: boolean;
};

export function Button({ variant = "primary", size = "md", loading, className, children, disabled, ...rest }: ButtonProps) {
  return (
    <button
      {...rest}
      disabled={disabled || loading}
      className={cn(
        "inline-flex shrink-0 select-none items-center justify-center gap-2 whitespace-nowrap rounded-[var(--r-ctl)] text-sm font-medium",
        "transition-[background-color,border-color,color,opacity,transform] duration-150 active:scale-[0.98]",
        "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent disabled:pointer-events-none disabled:opacity-50",
        size === "md" ? "min-h-[var(--ctl-h)] px-3.5" : "min-h-8 px-2.5 text-[13px]",
        variant === "primary" && "bg-accent text-white shadow-[0_1px_2px_rgb(0_0_0/0.12)] hover:bg-[color-mix(in_srgb,var(--accent)_88%,black)]",
        variant === "secondary" && "border border-[var(--border)] bg-[var(--card)] shadow-[0_1px_2px_rgb(0_0_0/0.04)] hover:bg-[var(--hover)]",
        variant === "ghost" && "text-[var(--fg)] hover:bg-[var(--hover)]",
        variant === "danger" && "bg-danger text-white hover:bg-[color-mix(in_srgb,var(--danger)_88%,black)]",
        className,
      )}
    >
      {loading && <Loader2 className="size-4 animate-spin" aria-hidden />}
      {children}
    </button>
  );
}

export function Card({ className, ...rest }: React.HTMLAttributes<HTMLDivElement>) {
  return <div {...rest} className={cn("rounded-[var(--r-card)] border border-[var(--border)] bg-[var(--card)] p-5 shadow-[0_1px_2px_rgb(0_0_0/0.03)]", className)} />;
}

export function CardTitle({ children, icon, action }: { children: React.ReactNode; icon?: React.ReactNode; action?: React.ReactNode }) {
  return (
    <div className="mb-4 flex items-center justify-between gap-3">
      <h2 className="flex items-center gap-2 text-sm font-semibold tracking-[-0.01em] [&>svg]:text-[var(--muted)]">{icon}{children}</h2>
      {action}
    </div>
  );
}

export const Input = React.forwardRef<HTMLInputElement, React.InputHTMLAttributes<HTMLInputElement>>(
  ({ className, ...rest }, ref) => (
    <input
      ref={ref}
      {...rest}
      className={cn(
        "min-h-[var(--ctl-h)] w-full rounded-[var(--r-ctl)] border border-[var(--border)] bg-[var(--card)] px-3 text-sm outline-none",
        "shadow-[0_1px_2px_rgb(0_0_0/0.03)] transition-[border-color,box-shadow] duration-150 hover:border-[color-mix(in_srgb,var(--fg)_20%,var(--border))]",
        "focus:border-accent focus:ring-3 focus:ring-accent/15 placeholder:text-[var(--muted)] disabled:opacity-60 read-only:bg-[var(--side)]",
        className,
      )}
    />
  ),
);

export function Field({ label, children, help, htmlFor }: { label: string; children: React.ReactNode; help?: string; htmlFor: string }) {
  return (
    <div className="space-y-1.5">
      <label htmlFor={htmlFor} className="block text-[13px] font-medium">{label}</label>
      {children}
      {help && <p className="text-xs text-[var(--muted)]">{help}</p>}
    </div>
  );
}

/** A small label. `color` makes a soft brand-tinted tag (WordPress blue, Redis red...). */
export function Badge({ tone = "neutral", color, children }: { tone?: "neutral" | "green" | "red" | "amber" | "blue"; color?: string; children: React.ReactNode }) {
  if (color) {
    return (
      <span className="np-tint inline-flex items-center gap-1.5 rounded-[5px] px-2 py-0.5 text-xs font-medium" style={{ "--c": color } as React.CSSProperties}>
        {children}
      </span>
    );
  }
  return (
    <span
      className={cn(
        "inline-flex items-center gap-1.5 rounded-full border px-2 py-0.5 text-xs font-medium",
        tone === "neutral" && "border-[var(--border)] bg-[var(--side)] text-[var(--muted)]",
        tone === "green" && "border-ok/25 bg-ok/10 text-[color-mix(in_srgb,var(--ok)_80%,var(--fg))]",
        tone === "red" && "border-danger/25 bg-danger/10 text-[color-mix(in_srgb,var(--danger)_80%,var(--fg))]",
        tone === "amber" && "border-warn/30 bg-warn/10 text-[color-mix(in_srgb,var(--warn)_75%,var(--fg))]",
        tone === "blue" && "border-info/25 bg-info/10 text-[color-mix(in_srgb,var(--info)_80%,var(--fg))]",
      )}
    >
      {children}
    </span>
  );
}

/** A status dot; `live` pulses softly (running things). */
export function Dot({ color, live }: { color: string; live?: boolean }) {
  return <span aria-hidden className={cn("inline-block size-1.5 shrink-0 rounded-full", live && "np-pulse")} style={{ background: color }} />;
}

export function Skeleton({ className }: { className?: string }) {
  return <div className={cn("np-shimmer rounded-[var(--r-card)]", className)} />;
}

export function ErrorBox({ error, onRetry }: { error: unknown; onRetry?: () => void }) {
  const e = error as { message?: string; hint?: string };
  return (
    <div role="alert" className="np-enter flex items-start gap-3 rounded-[var(--r-card)] border border-danger/25 bg-danger/[0.06] p-3 text-sm">
      <AlertCircle className="mt-0.5 size-4 shrink-0 text-danger" aria-hidden />
      <div className="flex-1">
        <p className="font-medium text-[color-mix(in_srgb,var(--danger)_85%,var(--fg))]">{e?.message ?? "Something went wrong."}</p>
        {e?.hint && <p className="mt-0.5 text-[var(--muted)]">{e.hint}</p>}
      </div>
      {onRetry && <Button variant="ghost" size="sm" onClick={onRetry}>Retry</Button>}
    </div>
  );
}

export function EmptyState({ icon, title, text }: { icon: React.ReactNode; title: string; text?: string }) {
  return (
    <div className="np-enter flex flex-col items-center justify-center gap-2 py-10 text-center">
      <div className="mb-1 flex size-12 items-center justify-center rounded-[var(--r-dlg)] border border-[var(--border)] bg-[var(--side)] text-[var(--muted)] [&>svg]:size-5">{icon}</div>
      <p className="font-medium">{title}</p>
      {text && <p className="max-w-sm text-sm text-[var(--muted)]">{text}</p>}
    </div>
  );
}

// ---- toasts ----
type Toast = { id: number; kind: "ok" | "error"; text: string };
const ToastCtx = createContext<(kind: Toast["kind"], text: string) => void>(() => {});

export function ToastProvider({ children }: { children: React.ReactNode }) {
  const [items, setItems] = useState<Toast[]>([]);
  const push = useCallback((kind: Toast["kind"], text: string) => {
    const id = Date.now() + Math.random();
    setItems((x) => [...x, { id, kind, text }]);
    setTimeout(() => setItems((x) => x.filter((t) => t.id !== id)), 4000);
  }, []);
  return (
    <ToastCtx.Provider value={push}>
      {children}
      <div className="pointer-events-none fixed inset-x-0 bottom-20 z-50 flex flex-col items-center gap-2 px-4 md:bottom-6 md:items-end">
        {items.map((t) => (
          <div
            key={t.id}
            role="status"
            className="np-toast pointer-events-auto relative flex w-full max-w-sm items-center gap-2.5 overflow-hidden rounded-[var(--r-card)] border border-[var(--border)] bg-[var(--card)] px-3.5 py-3 text-sm shadow-[var(--shadow-pop)]"
          >
            {t.kind === "ok" ? <CheckCircle2 className="size-4 shrink-0 text-ok" /> : <AlertCircle className="size-4 shrink-0 text-danger" />}
            <span className="flex-1">{t.text}</span>
            <button aria-label="Dismiss" className="rounded-[4px] p-0.5 text-[var(--muted)] transition-colors hover:bg-[var(--hover)] hover:text-[var(--fg)]" onClick={() => setItems((x) => x.filter((i) => i.id !== t.id))}>
              <X className="size-4" />
            </button>
            <span aria-hidden className={cn("np-toast-bar absolute inset-x-0 bottom-0 h-0.5", t.kind === "ok" ? "bg-ok/50" : "bg-danger/50")} />
          </div>
        ))}
      </div>
    </ToastCtx.Provider>
  );
}

export const useToast = () => useContext(ToastCtx);

/** A thin bar. `color` sets its colour (CPU blue, memory violet...); 75%+ turns amber, 90%+ red. */
export function Meter({ value, label, color }: { value: number; label: string; color?: string }) {
  const bg = value >= 90 ? "var(--danger)" : value >= 75 ? "var(--warn)" : color ?? "var(--accent)";
  return (
    <div className="h-1.5 w-full overflow-hidden rounded-full bg-[var(--hover)]" role="meter" aria-label={label} aria-valuenow={value} aria-valuemin={0} aria-valuemax={100}>
      <div className="np-meter-fill h-full rounded-full transition-[width,background-color] duration-500 ease-out" style={{ width: `${Math.min(100, Math.max(0, value))}%`, background: bg }} />
    </div>
  );
}

export function Dialog({ open, onClose, title, children }: { open: boolean; onClose: () => void; title: string; children: React.ReactNode }) {
  React.useEffect(() => {
    if (!open) return;
    const h = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, [open, onClose]);
  if (!open) return null;
  // rendered on <body>: a page's entry animation would otherwise make
  // "fixed" relative to the page area, not the whole window
  return createPortal(
    <div className="np-backdrop fixed inset-0 z-50 flex items-end justify-center bg-black/40 p-0 backdrop-blur-[2px] sm:items-center sm:p-4" onClick={onClose}>
      <div
        role="dialog"
        aria-modal="true"
        aria-label={title}
        className="np-dialog max-h-[90vh] w-full overflow-auto rounded-t-[var(--r-dlg)] border border-[var(--border)] bg-[var(--card)] p-5 shadow-[var(--shadow-pop)] sm:max-w-lg sm:rounded-[var(--r-dlg)]"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="mb-4 flex items-center justify-between gap-3">
          <h2 className="text-base font-semibold tracking-[-0.01em]">{title}</h2>
          <button aria-label="Close" onClick={onClose} className="-mr-1.5 flex size-[var(--ctl-h)] items-center justify-center rounded-[var(--r-ctl)] text-[var(--muted)] transition-colors hover:bg-[var(--hover)] hover:text-[var(--fg)]">
            <X className="size-4" />
          </button>
        </div>
        {children}
      </div>
    </div>,
    document.body,
  );
}

/** Confirm a destructive action by typing a word. */
export function ConfirmDialog({ open, onClose, title, text, word, action, onConfirm, loading, error }: {
  open: boolean; onClose: () => void; title: string; text: string; word: string; action: string;
  onConfirm: () => void; loading?: boolean; error?: unknown;
}) {
  const [typed, setTyped] = useState("");
  React.useEffect(() => { if (open) setTyped(""); }, [open]);
  return (
    <Dialog open={open} onClose={onClose} title={title}>
      <form className="space-y-4" onSubmit={(e) => { e.preventDefault(); if (typed === word) onConfirm(); }}>
        <p className="text-sm text-[var(--muted)]">{text}</p>
        <Field label={`Type ${word} to confirm`} htmlFor="confirm-word">
          <Input id="confirm-word" value={typed} onChange={(e) => setTyped(e.target.value)} autoComplete="off" autoFocus />
        </Field>
        {error ? <ErrorBox error={error} /> : null}
        <div className="flex justify-end gap-2">
          <Button type="button" variant="ghost" onClick={onClose}>Cancel</Button>
          <Button type="submit" variant="danger" disabled={typed !== word} loading={loading}>{action}</Button>
        </div>
      </form>
    </Dialog>
  );
}

export function Toggle({ checked, onChange, label, id }: { checked: boolean; onChange: (v: boolean) => void; label: string; id: string }) {
  return (
    <label htmlFor={id} className="flex min-h-[var(--ctl-h)] cursor-pointer items-center justify-between gap-3">
      <span className="text-sm">{label}</span>
      <button
        id={id}
        type="button"
        role="switch"
        aria-checked={checked}
        aria-label={label}
        onClick={() => onChange(!checked)}
        className={cn("relative h-5 w-9 shrink-0 rounded-full transition-colors duration-200 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent", checked ? "bg-accent" : "bg-[color-mix(in_srgb,var(--fg)_18%,transparent)]")}
      >
        <span className={cn("absolute top-0.5 left-0.5 size-4 rounded-full bg-white shadow-[0_1px_2px_rgb(0_0_0/0.25)] transition-transform duration-200 ease-out", checked && "translate-x-4")} />
      </button>
    </label>
  );
}

export function Select({ className, ...rest }: React.SelectHTMLAttributes<HTMLSelectElement>) {
  return (
    <select
      {...rest}
      className={cn("min-h-[var(--ctl-h)] w-full rounded-[var(--r-ctl)] border border-[var(--border)] bg-[var(--card)] px-3 text-sm shadow-[0_1px_2px_rgb(0_0_0/0.03)] outline-none focus:border-accent", className)}
    />
  );
}

// ---- tables ----
/** A bordered table in a card. Rows in `stagger` bodies fade in one after another. */
export function Table({ className, children, ...rest }: React.TableHTMLAttributes<HTMLTableElement>) {
  return (
    <div className="overflow-x-auto rounded-[var(--r-card)] border border-[var(--border)] bg-[var(--card)]">
      <table {...rest} className={cn("w-full border-collapse text-sm", className)}>{children}</table>
    </div>
  );
}
export function THead({ children }: { children: React.ReactNode }) {
  return <thead className="border-b border-[var(--border)] bg-[var(--side)] text-left text-xs text-[var(--muted)] [&_th]:px-3 [&_th]:py-2 [&_th]:font-medium">{children}</thead>;
}
export function TBody({ children, stagger }: { children: React.ReactNode; stagger?: boolean }) {
  return <tbody className={cn("[&>tr:last-child]:border-0", stagger && "np-stagger")}>{children}</tbody>;
}
export function TRow({ className, i, ...rest }: React.HTMLAttributes<HTMLTableRowElement> & { i?: number }) {
  return <tr {...rest} style={{ ...rest.style, ...(i !== undefined ? { "--i": i } : {}) } as React.CSSProperties} className={cn("border-b border-[var(--border)] transition-colors hover:bg-[var(--hover)]", className)} />;
}
export function TCell({ className, ...rest }: React.TdHTMLAttributes<HTMLTableCellElement>) {
  return <td {...rest} className={cn("px-3 py-2.5 align-middle", className)} />;
}

// ---- tabs ----
/** Underlined tabs (role tablist/tab). */
export function Tabs<T extends string>({ items, value, onChange, className, icon }: { items: readonly T[] | T[]; value: T; onChange: (v: T) => void; className?: string; icon?: (t: T) => React.ReactNode }) {
  return (
    <div className={cn("flex gap-1 overflow-x-auto border-b border-[var(--border)]", className)} role="tablist">
      {items.map((t) => (
        <button key={t} type="button" role="tab" aria-selected={value === t} onClick={() => onChange(t)}
          className={cn(
            "relative inline-flex min-h-[var(--ctl-h)] shrink-0 items-center gap-1.5 rounded-t-[var(--r-ctl)] px-3 text-sm font-medium transition-colors",
            "after:absolute after:inset-x-2 after:-bottom-px after:h-0.5 after:rounded-full after:transition-colors",
            value === t ? "text-[var(--fg)] after:bg-accent" : "text-[var(--muted)] hover:text-[var(--fg)] after:bg-transparent",
          )}>
          {icon?.(t)}
          {t}
        </button>
      ))}
    </div>
  );
}
