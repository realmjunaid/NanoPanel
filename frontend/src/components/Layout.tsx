import { Link, Outlet, useRouterState } from "@tanstack/react-router";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Activity, Archive, Boxes, Database, FolderGit2, Home, LogOut, Moon, ServerCog, Settings, Shield, Sun, Monitor } from "lucide-react";
import { NewProjectLink } from "../pages/Projects";
import { useEffect, useState } from "react";
import { api, type Me } from "../lib/api";
import { getTheme, setTheme, type Theme } from "../lib/theme";
import { cn } from "../lib/utils";
import { Logo } from "./Logo";

// Only pages that exist are listed (no dead links). New sections are added as each phase ships.
const NAV = [
  { to: "/", label: "Home", icon: Home },
  { to: "/projects", label: "Projects", icon: FolderGit2 },
  { to: "/monitoring", label: "Monitoring", icon: Activity },
  { to: "/backups", label: "Backups", icon: Archive },
  { to: "/databases", label: "Databases", icon: Database },
  { to: "/services", label: "Services", icon: Boxes },
  { to: "/server", label: "Server", icon: ServerCog },
  { to: "/security", label: "Security", icon: Shield },
  { to: "/settings", label: "Settings", icon: Settings },
] as const;

function ThemeToggle() {
  const [t, setT] = useState<Theme>(getTheme());
  useEffect(() => {
    const sync = () => setT(getTheme());
    window.addEventListener("np-theme", sync);
    return () => window.removeEventListener("np-theme", sync);
  }, []);
  const next: Record<Theme, Theme> = { system: "light", light: "dark", dark: "system" };
  const Icon = t === "light" ? Sun : t === "dark" ? Moon : Monitor;
  return (
    <button
      aria-label={`Theme: ${t}. Switch theme`}
      title={`Theme: ${t}`}
      className="flex size-11 items-center justify-center rounded-xl hover:bg-black/5 dark:hover:bg-white/5"
      onClick={() => {
        const n = next[t];
        setTheme(n);
        setT(n);
      }}
    >
      <Icon className="size-5" />
    </button>
  );
}

export function Layout({ me }: { me: Me }) {
  const qc = useQueryClient();
  const path = useRouterState({ select: (s) => s.location.pathname });
  const logout = useMutation({
    mutationFn: () => api.post("/auth/logout"),
    onSettled: () => qc.invalidateQueries(),
  });
  const active = (to: string) => (to === "/" ? path === "/" : path.startsWith(to));

  return (
    <div className="flex min-h-full">
      {/* desktop sidebar */}
      <aside className="sticky top-0 hidden h-screen w-60 shrink-0 flex-col border-r border-[var(--border)] bg-[var(--card)] p-4 md:flex">
        <div className="mb-6 flex items-center gap-2 px-2">
          <Logo />
          <span className="text-lg font-semibold">{me.product}</span>
        </div>
        <nav className="flex flex-1 flex-col gap-1" aria-label="Main">
          {NAV.map(({ to, label, icon: Icon }) => (
            <Link
              key={to}
              to={to}
              className={cn(
                "flex min-h-11 items-center gap-3 rounded-xl px-3 text-sm font-medium transition",
                active(to) ? "bg-black/5 dark:bg-white/10" : "text-[var(--muted)] hover:bg-black/5 hover:text-[var(--fg)] dark:hover:bg-white/5",
              )}
            >
              <Icon className="size-5" />
              {label}
            </Link>
          ))}
        </nav>
        <NewProjectLink className="mb-3 w-full" />
        <div className="flex items-center gap-1 border-t border-[var(--border)] pt-3">
          <div className="min-w-0 flex-1 px-2">
            <p className="truncate text-sm font-medium">{me.username}</p>
            <p className="text-xs text-[var(--muted)]">v{me.version}</p>
          </div>
          <ThemeToggle />
          <button
            aria-label="Sign out"
            title="Sign out"
            onClick={() => logout.mutate()}
            className="flex size-11 items-center justify-center rounded-xl hover:bg-black/5 dark:hover:bg-white/5"
          >
            <LogOut className="size-5" />
          </button>
        </div>
      </aside>

      <div className="flex min-w-0 flex-1 flex-col">
        {/* mobile header */}
        <header className="sticky top-0 z-30 flex items-center justify-between border-b border-[var(--border)] bg-[var(--card)]/90 px-4 py-2 backdrop-blur md:hidden">
          <div className="flex items-center gap-2">
            <Logo className="size-7" />
            <span className="font-semibold">{me.product}</span>
          </div>
          <div className="flex items-center">
            <ThemeToggle />
            <button aria-label="Sign out" onClick={() => logout.mutate()} className="flex size-11 items-center justify-center rounded-xl">
              <LogOut className="size-5" />
            </button>
          </div>
        </header>

        <main className="mx-auto w-full max-w-6xl flex-1 p-4 pb-28 md:p-8">
          <Outlet />
        </main>

        {/* mobile bottom bar */}
        <nav
          aria-label="Main mobile"
          className="fixed inset-x-0 bottom-0 z-30 flex overflow-x-auto border-t border-[var(--border)] bg-[var(--card)]/95 pb-[env(safe-area-inset-bottom)] backdrop-blur md:hidden"
        >
          {NAV.map(({ to, label, icon: Icon }) => (
            <Link
              key={to}
              to={to}
              className={cn("flex min-h-14 min-w-16 flex-1 flex-col items-center justify-center gap-0.5 text-[11px]", active(to) ? "text-accent" : "text-[var(--muted)]")}
            >
              <Icon className="size-5" />
              {label}
            </Link>
          ))}
        </nav>
      </div>
    </div>
  );
}

export function PageHeader({ title, subtitle, action }: { title: string; subtitle?: string; action?: React.ReactNode }) {
  return (
    <div className="mb-6 flex flex-wrap items-end justify-between gap-3">
      <div>
        <h1 className="text-2xl font-semibold tracking-tight">{title}</h1>
        {subtitle && <p className="mt-1 text-sm text-[var(--muted)]">{subtitle}</p>}
      </div>
      {action}
    </div>
  );
}
