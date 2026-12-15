import { Link, Outlet, useRouterState } from "@tanstack/react-router";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Activity, Archive, Bot, Boxes, ChevronRight, Container, Search, Database, FolderGit2, Home, LogOut, Moon, ServerCog, Settings, Shield, Sun, Monitor } from "lucide-react";
import { NewProjectLink } from "../pages/Projects";
import { lazy, Suspense, useCallback, useEffect, useState } from "react";
import { api, type Me, type ServicesResp, type Site } from "../lib/api";
import { getTheme, setTheme, type Theme } from "../lib/theme";
import { cn } from "../lib/utils";
import { Logo } from "./Logo";
type PaletteMod = typeof import("./CommandPalette");
let paletteMod: PaletteMod | null = null;
const loadPalette = () => import("./CommandPalette").then((m) => (paletteMod = m));
const LazyPalette = lazy(() => loadPalette().then((m) => ({ default: m.CommandPalette })));

/** Ctrl K / ⌘K anywhere opens the palette. */
function useCommandShortcut(open: () => void) {
  useEffect(() => {
    const h = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") { e.preventDefault(); open(); }
    };
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, [open]);
}

// Only pages that exist are listed (no dead links). New sections are added as each phase ships.
export const NAV = [
  { to: "/", label: "Home", icon: Home, group: "main" },
  { to: "/projects", label: "Projects", icon: FolderGit2, group: "main" },
  { to: "/containers", label: "Containers", icon: Container, group: "main" },
  { to: "/monitoring", label: "Monitoring", icon: Activity, group: "main" },
  { to: "/backups", label: "Backups", icon: Archive, group: "main" },
  { to: "/databases", label: "Databases", icon: Database, group: "main" },
  { to: "/services", label: "Services", icon: Boxes, group: "server" },
  { to: "/server", label: "Server", icon: ServerCog, group: "server" },
  { to: "/security", label: "Security", icon: Shield, group: "server" },
  { to: "/ai-access", label: "AI access", icon: Bot, group: "server" },
  { to: "/settings", label: "Settings", icon: Settings, group: "server" },
] as const;

// Services the panel cannot work without when they are installed.
const CORE = new Set(["nginx", "mariadb", "openlitespeed", "nanopanel"]);

/** "ok" when every installed core service runs and none failed, "attention" otherwise, null while unknown. */
export function useSystemHealth(): "ok" | "attention" | null {
  const q = useQuery({ queryKey: ["services"], queryFn: () => api.get<ServicesResp>("/server/services"), refetchInterval: 15000 });
  if (!q.data) return null;
  if (!q.data.agent_ok) return "attention";
  const bad = q.data.services.some((s) => s.state === "failed" || (CORE.has(s.service) && s.state === "inactive"));
  return bad ? "attention" : "ok";
}

function HealthPill({ compact }: { compact?: boolean }) {
  const h = useSystemHealth();
  if (!h) return null;
  const ok = h === "ok";
  const text = ok ? "All systems normal" : "Attention needed";
  if (compact) {
    return (
      <Link to="/services" aria-label={text} title={text} className="flex size-[var(--ctl-h)] items-center justify-center rounded-[var(--r-ctl)]">
        <span aria-hidden className={cn("size-2 rounded-full", ok ? "np-pulse bg-ok" : "bg-warn")} />
      </Link>
    );
  }
  return (
    <Link to="/services" className="inline-flex min-h-8 items-center gap-2 rounded-full px-2.5 text-xs text-[var(--muted)] transition-colors hover:bg-[var(--hover)] hover:text-[var(--fg)]">
      <span aria-hidden className={cn("size-1.5 rounded-full", ok ? "np-pulse bg-ok" : "bg-warn")} />
      <span className={cn(!ok && "font-medium text-[color-mix(in_srgb,var(--warn)_80%,var(--fg))]")}>{text}</span>
    </Link>
  );
}

/** "Projects / Al Hadi" from the current path. */
function Breadcrumb({ path }: { path: string }) {
  const parts = path.split("/").filter(Boolean);
  const top = NAV.find((n) => n.to !== "/" && path.startsWith(n.to));
  const name = parts[0] === "projects" && parts[1] && parts[1] !== "new" ? decodeURIComponent(parts[1]) : null;
  const site = useQuery({ queryKey: ["site", name], queryFn: () => api.get<Site>(`/sites/${name}`), enabled: !!name });
  const leaf = parts[0] === "projects" && parts[1] === "new" ? "New project" : name ? (site.data?.display_name ?? name) : null;
  return (
    <nav aria-label="Breadcrumb" className="flex min-w-0 items-center gap-1.5 text-sm">
      {top ? (
        leaf ? <Link to={top.to} className="text-[var(--muted)] transition-colors hover:text-[var(--fg)]">{top.label}</Link> : <span className="font-medium">{top.label}</span>
      ) : <span className="font-medium">Home</span>}
      {leaf && <><ChevronRight className="size-3.5 shrink-0 text-[var(--muted)]" aria-hidden /><span className="truncate font-medium">{leaf}</span></>}
    </nav>
  );
}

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
      className="flex size-[var(--ctl-h)] items-center justify-center rounded-[var(--r-ctl)] text-[var(--muted)] transition-colors hover:bg-[var(--hover)] hover:text-[var(--fg)]"
      onClick={() => {
        const n = next[t];
        setTheme(n);
        setT(n);
      }}
    >
      <Icon className="size-4" />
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

  const [palette, setPalette] = useState(false);
  const openPalette = useCallback(() => setPalette(true), []);
  const closePalette = useCallback(() => setPalette(false), []);
  useCommandShortcut(openPalette);
  // fetch the palette while idle so the first Ctrl K opens at once and keeps every key typed
  useEffect(() => { const t = setTimeout(() => void loadPalette(), 1500); return () => clearTimeout(t); }, []);
  const mac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);

  const navLink = (to: string, label: string, Icon: typeof Home) => (
    <Link
      key={to}
      to={to}
      className={cn(
        "group flex min-h-8 items-center gap-2.5 rounded-[var(--r-ctl)] px-2.5 text-[13px] font-medium transition-colors",
        active(to) ? "bg-accent/10 text-accent" : "text-[var(--muted)] hover:bg-[var(--hover)] hover:text-[var(--fg)]",
      )}
    >
      <Icon className="size-4 shrink-0" strokeWidth={1.9} />
      {label}
    </Link>
  );

  return (
    <div className="flex min-h-full">
      {/* desktop sidebar */}
      <aside className="sticky top-0 hidden h-screen w-60 shrink-0 flex-col border-r border-[var(--border)] bg-[var(--side)] px-3 py-4 md:flex">
        <div className="mb-5 flex items-center gap-2.5 px-2">
          <Logo className="size-6" />
          <span className="text-[15px] font-semibold tracking-[-0.01em]">{me.product}</span>
        </div>
        <button type="button" onClick={openPalette} aria-label="Search"
          className="mb-4 flex min-h-8 items-center gap-2 rounded-[var(--r-ctl)] border border-[var(--border)] bg-[var(--card)] px-2.5 text-[13px] text-[var(--muted)] shadow-[0_1px_2px_rgb(0_0_0/0.03)] transition-colors hover:text-[var(--fg)]">
          <Search className="size-3.5" aria-hidden />
          <span className="flex-1 text-left">Search</span>
          <kbd className="rounded-[4px] border border-[var(--border)] px-1 text-[10px]">{mac ? "⌘K" : "Ctrl K"}</kbd>
        </button>
        <nav className="flex flex-1 flex-col gap-0.5 overflow-y-auto" aria-label="Main">
          {NAV.filter((n) => n.group === "main").map(({ to, label, icon }) => navLink(to, label, icon))}
          <p className="px-2.5 pt-5 pb-1.5 text-[11px] font-medium text-[var(--muted)]">Server</p>
          {NAV.filter((n) => n.group === "server").map(({ to, label, icon }) => navLink(to, label, icon))}
        </nav>
        <NewProjectLink className="mb-3 w-full" />
        <div className="flex items-center gap-1 border-t border-[var(--border)] pt-3">
          <div className="flex size-7 shrink-0 items-center justify-center rounded-full bg-accent/12 text-xs font-semibold text-accent uppercase" aria-hidden>{me.username.slice(0, 1)}</div>
          <div className="min-w-0 flex-1 px-1.5">
            <p className="truncate text-[13px] font-medium">{me.username}</p>
            <p className="np-num text-[11px] text-[var(--muted)]">v{me.version}</p>
          </div>
          <ThemeToggle />
          <button
            aria-label="Sign out"
            title="Sign out"
            onClick={() => logout.mutate()}
            className="flex size-[var(--ctl-h)] items-center justify-center rounded-[var(--r-ctl)] text-[var(--muted)] transition-colors hover:bg-[var(--hover)] hover:text-[var(--fg)]"
          >
            <LogOut className="size-4" />
          </button>
        </div>
      </aside>

      <div className="flex min-w-0 flex-1 flex-col">
        {/* top bar (desktop) */}
        <header className="sticky top-0 z-30 hidden h-12 items-center justify-between gap-3 border-b border-[var(--border)] bg-[color-mix(in_srgb,var(--bg)_85%,transparent)] px-8 backdrop-blur md:flex">
          <Breadcrumb path={path} />
          <HealthPill />
        </header>
        {/* mobile header */}
        <header className="sticky top-0 z-30 flex items-center justify-between gap-2 border-b border-[var(--border)] bg-[color-mix(in_srgb,var(--bg)_85%,transparent)] px-4 py-1.5 backdrop-blur md:hidden">
          <div className="flex min-w-0 items-center gap-2">
            <Logo className="size-6 shrink-0" />
            <span className="truncate font-semibold tracking-[-0.01em]">{me.product}</span>
          </div>
          <div className="flex items-center">
            <HealthPill compact />
            <button type="button" aria-label="Search" onClick={openPalette} className="flex size-[var(--ctl-h)] items-center justify-center rounded-[var(--r-ctl)] text-[var(--muted)]">
              <Search className="size-4" />
            </button>
            <ThemeToggle />
            <button aria-label="Sign out" onClick={() => logout.mutate()} className="flex size-[var(--ctl-h)] items-center justify-center rounded-[var(--r-ctl)] text-[var(--muted)]">
              <LogOut className="size-4" />
            </button>
          </div>
        </header>

        <main className="mx-auto w-full max-w-6xl flex-1 p-4 pb-28 md:px-8 md:py-7">
          <div key={path} className="np-enter">
            <Outlet />
          </div>
        </main>

        {palette && (paletteMod ? <paletteMod.CommandPalette open onClose={closePalette} /> : <Suspense fallback={null}><LazyPalette open onClose={closePalette} /></Suspense>)}

        {/* mobile bottom bar */}
        <nav
          aria-label="Main mobile"
          className="fixed inset-x-0 bottom-0 z-30 flex overflow-x-auto border-t border-[var(--border)] bg-[color-mix(in_srgb,var(--card)_92%,transparent)] pb-[env(safe-area-inset-bottom)] backdrop-blur md:hidden"
        >
          {NAV.map(({ to, label, icon: Icon }) => (
            <Link
              key={to}
              to={to}
              className={cn("flex min-h-14 min-w-16 flex-1 flex-col items-center justify-center gap-1 text-[11px] font-medium transition-colors", active(to) ? "text-accent" : "text-[var(--muted)]")}
            >
              <Icon className="size-5" strokeWidth={active(to) ? 2.2 : 1.8} />
              {label}
            </Link>
          ))}
        </nav>
      </div>
    </div>
  );
}

export function PageHeader({ title, subtitle, action }: { title: React.ReactNode; subtitle?: string; action?: React.ReactNode }) {
  return (
    <div className="mb-6 flex flex-wrap items-end justify-between gap-3">
      <div>
        <h1 className="text-[22px] font-semibold tracking-[-0.02em]">{title}</h1>
        {subtitle && <p className="mt-1 text-sm text-[var(--muted)]">{subtitle}</p>}
      </div>
      {action}
    </div>
  );
}
