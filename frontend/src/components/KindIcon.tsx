import type { BotPlatform, SiteKind } from "../lib/api";
import { cn } from "../lib/utils";
import { LOGOS, type LogoName } from "./logos";

/** A brand logo as an inline SVG (no network request, CSP-safe). */
export function Logo({ name, className, title }: { name: LogoName; className?: string; title?: string }) {
  const l = LOGOS[name];
  // very dark marks (MariaDB) switch to a light tone in dark mode
  const dark = name === "mariadb";
  return (
    <svg viewBox="0 0 24 24" role="img" aria-label={title} aria-hidden={title ? undefined : true} className={cn("size-5", dark && "dark:!fill-slate-200", className)} style={{ fill: l.hex }}>
      {title && <title>{title}</title>}
      <path d={l.path} />
    </svg>
  );
}

const KIND_LOGO: Record<SiteKind, { logo: LogoName; badge?: LogoName }> = {
  wordpress: { logo: "wordpress" },
  laravel: { logo: "laravel" },
  static: { logo: "html5" },
  node: { logo: "nodedotjs" },
  python: { logo: "python" },
  bot: { logo: "python" },
};

/** A project's icon. A bot shows its platform (Telegram / Discord) as a badge. */
export function KindIcon({ kind, platform, node, className }: { kind: SiteKind; platform?: BotPlatform | null; node?: boolean; className?: string }) {
  let k = KIND_LOGO[kind];
  if (kind === "bot") k = { logo: node ? "nodedotjs" : "python", badge: platform ?? undefined };
  const hex = LOGOS[k.logo].hex;
  return (
    <span className={cn("relative flex size-11 shrink-0 items-center justify-center rounded-xl", className)} style={{ backgroundColor: `${hex}1a` }} data-kind={kind} data-platform={k.badge}>
      <Logo name={k.logo} className="size-6" />
      {k.badge && (
        <span className="absolute -bottom-1 -right-1 flex size-5 items-center justify-center rounded-full bg-[var(--card,white)] ring-2 ring-[var(--card,white)]">
          <Logo name={k.badge} className="size-4" />
        </span>
      )}
    </span>
  );
}

/** Logo for a managed service name as the panel shows it. */
export function serviceLogo(name: string): LogoName | null {
  const n = name.toLowerCase();
  if (n.includes("nginx")) return "nginx";
  if (n.includes("mariadb") || n.includes("mysql")) return "mariadb";
  if (n.includes("postgres")) return "postgresql";
  if (n.includes("redis")) return "redis";
  if (n.includes("php")) return "php";
  return null;
}
