import { useEffect, useMemo, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { CornerDownLeft, Moon, Plus, Search } from "lucide-react";
import { api, type Site } from "../lib/api";
import { getTheme, setTheme } from "../lib/theme";
import { cn } from "../lib/utils";
import { KindIcon } from "./KindIcon";
import { NAV } from "./Layout";

type Entry = { id: string; title: string; hint: string; icon: React.ReactNode; run: () => void };

/** Ctrl K / ⌘K: jump to a page or a project by typing. */
export function CommandPalette({ open, onClose }: { open: boolean; onClose: () => void }) {
  const nav = useNavigate();
  const [q, setQ] = useState("");
  const [sel, setSel] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const back = useRef<Element | null>(null);
  const sites = useQuery({ queryKey: ["sites"], queryFn: () => api.get<Site[]>("/sites"), enabled: open });

  useEffect(() => {
    if (!open) return;
    back.current = document.activeElement;
    setQ("");
    setSel(0);
    requestAnimationFrame(() => input.current?.focus());
    return () => { (back.current as HTMLElement | null)?.focus?.(); };
  }, [open]);

  const entries = useMemo<Entry[]>(() => {
    const go = (to: string) => () => { onClose(); nav({ to }); };
    const pages: Entry[] = NAV.map((n) => ({ id: `page:${n.to}`, title: n.label, hint: "Page", icon: <n.icon className="size-4" />, run: go(n.to) }));
    const projects: Entry[] = (sites.data ?? []).map((s) => ({
      id: `site:${s.name}`,
      title: s.display_name,
      hint: s.primary_domain || s.name,
      icon: <KindIcon kind={s.kind} platform={s.bot_platform} node={!!s.app?.node} className="size-6 [&>svg]:size-3.5" />,
      run: () => { onClose(); nav({ to: "/projects/$name", params: { name: s.name } }); },
    }));
    const actions: Entry[] = [
      { id: "new", title: "New project", hint: "Action", icon: <Plus className="size-4" />, run: go("/projects/new") },
      { id: "theme", title: "Toggle theme", hint: "Action", icon: <Moon className="size-4" />, run: () => { setTheme(getTheme() === "dark" ? "light" : "dark"); onClose(); } },
    ];
    const all = [...projects, ...pages, ...actions];
    const t = q.trim().toLowerCase();
    return t ? all.filter((e) => `${e.title} ${e.hint} ${e.id}`.toLowerCase().includes(t)) : all;
  }, [sites.data, q, nav, onClose]);

  useEffect(() => { setSel(0); }, [q]);
  if (!open) return null;

  const key = (e: React.KeyboardEvent) => {
    if (e.key === "ArrowDown") { e.preventDefault(); setSel((i) => (entries.length ? (i + 1) % entries.length : 0)); }
    else if (e.key === "ArrowUp") { e.preventDefault(); setSel((i) => (entries.length ? (i - 1 + entries.length) % entries.length : 0)); }
    else if (e.key === "Enter") { e.preventDefault(); entries[sel]?.run(); }
    else if (e.key === "Escape") { e.preventDefault(); onClose(); }
  };

  return (
    <div className="np-backdrop fixed inset-0 z-50 flex items-start justify-center bg-black/30 px-3 pt-[12vh] backdrop-blur-[2px]" onClick={onClose}>
      <div role="dialog" aria-modal="true" aria-label="Search" onClick={(e) => e.stopPropagation()}
        className="np-dialog w-full max-w-xl overflow-hidden rounded-[var(--r-dlg)] border border-[var(--border)] bg-[var(--card)] shadow-[var(--shadow-pop)]">
        <div className="flex items-center gap-2.5 border-b border-[var(--border)] px-4">
          <Search className="size-4 shrink-0 text-[var(--muted)]" aria-hidden />
          <input ref={input} role="combobox" aria-label="Search pages and projects" aria-expanded="true" aria-controls="np-cmd-list"
            aria-activedescendant={entries[sel] ? `np-cmd-${sel}` : undefined}
            value={q} onChange={(e) => setQ(e.target.value)} onKeyDown={key} placeholder="Search pages and projects…"
            className="h-12 flex-1 bg-transparent text-[15px] outline-none placeholder:text-[var(--muted)]" autoComplete="off" spellCheck={false} />
          <kbd className="rounded-[4px] border border-[var(--border)] px-1.5 text-[10px] text-[var(--muted)]">Esc</kbd>
        </div>
        <ul id="np-cmd-list" role="listbox" aria-label="Results" className="max-h-[50vh] overflow-y-auto p-1.5">
          {entries.length === 0 && <li className="px-3 py-6 text-center text-sm text-[var(--muted)]">No matches.</li>}
          {entries.map((e, i) => (
            <li key={e.id} id={`np-cmd-${i}`} role="option" aria-selected={i === sel}
              onMouseMove={() => setSel(i)} onClick={() => e.run()}
              className={cn("flex min-h-10 cursor-pointer items-center gap-3 rounded-[var(--r-ctl)] px-2.5 text-sm", i === sel ? "bg-[var(--hover)]" : "")}>
              <span className="flex size-6 shrink-0 items-center justify-center text-[var(--muted)]">{e.icon}</span>
              <span className="truncate font-medium">{e.title}</span>
              <span className="ml-auto truncate pl-3 text-xs text-[var(--muted)]">{e.hint}</span>
              {i === sel && <CornerDownLeft className="size-3.5 shrink-0 text-[var(--muted)]" aria-hidden />}
            </li>
          ))}
        </ul>
      </div>
    </div>
  );
}

/** Ctrl K / ⌘K anywhere opens the palette. */
export function useCommandShortcut(open: () => void) {
  useEffect(() => {
    const h = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") { e.preventDefault(); open(); }
    };
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, [open]);
}
