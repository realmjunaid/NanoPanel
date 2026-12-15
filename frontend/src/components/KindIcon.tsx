import { Cog } from "lucide-react";
import type { BotPlatform, SiteKind } from "../lib/api";
import { cn } from "../lib/utils";
import { LOGOS, type LogoName } from "./logos";
import { kindColor } from "../lib/brand";

/** A brand logo as an inline SVG (no network request, CSP-safe). */
export function Logo({ name, className, title }: { name: LogoName; className?: string; title?: string }) {
  const l = LOGOS[name];
  // very dark marks (MariaDB) switch to a light tone in dark mode
  const dark = name === "mariadb" || l.hex === "#000000";
  return (
    <svg viewBox="0 0 24 24" role="img" aria-label={title} aria-hidden={title ? undefined : true} className={cn("size-5", dark && "dark:!fill-slate-200", className)} style={{ fill: l.hex }}>
      {title && <title>{title}</title>}
      <path d={l.path} />
    </svg>
  );
}

const KIND_LOGO: Record<Exclude<SiteKind, "rust">, { logo: LogoName; badge?: LogoName }> = {
  wordpress: { logo: "wordpress" },
  laravel: { logo: "laravel" },
  static: { logo: "html5" },
  node: { logo: "nodedotjs" },
  python: { logo: "python" },
  bot: { logo: "python" },
};

/** A project's icon: its logo on a soft tile of its brand colour. A bot shows its platform (Telegram / Discord) as a badge. */
export function KindIcon({ kind, platform, node, className }: { kind: SiteKind; platform?: BotPlatform | null; node?: boolean; className?: string }) {
  if (kind === "rust") {
    return (
      <span className={cn("np-tint relative flex size-10 shrink-0 items-center justify-center rounded-[var(--r-card)]", className)} style={{ "--c": kindColor(kind) } as React.CSSProperties} data-kind={kind}>
        <Cog className="size-5" style={{ color: kindColor(kind) }} aria-hidden />
      </span>
    );
  }
  let k = KIND_LOGO[kind];
  if (kind === "bot") k = { logo: node ? "nodedotjs" : "python", badge: platform ?? undefined };
  const color = kindColor(kind, node, platform);
  return (
    <span className={cn("np-tint relative flex size-10 shrink-0 items-center justify-center rounded-[var(--r-card)]", className)} style={{ "--c": color } as React.CSSProperties} data-kind={kind} data-platform={k.badge}>
      <Logo name={k.logo} className="size-5" />
      {k.badge && (
        <span className="absolute -bottom-1 -right-1 flex size-[18px] items-center justify-center rounded-full bg-[var(--card)] ring-2 ring-[var(--card)]">
          <Logo name={k.badge} className="size-3.5" />
        </span>
      )}
    </span>
  );
}

/** Logo for a managed service name as the panel shows it. */
/** The official OpenLiteSpeed mark (openlitespeed.org; used only to name the software). */
export function OlsLogo({ className }: { className?: string }) {
  return <img src="/logos/openlitespeed.png" alt="" aria-hidden className={cn("size-5 object-contain", className)} />;
}

/** Services whose logo is an image file in public/logos. */
const SERVICE_IMG: Record<string, string> = { clamav: "/logos/clamav.png", fail2ban: "/logos/fail2ban.svg" };

export function ServiceImg({ service, className }: { service: string; className?: string }) {
  const src = SERVICE_IMG[service];
  return src ? <img src={src} alt="" aria-hidden className={cn("size-4 object-contain", className)} /> : null;
}

export const hasServiceImg = (service: string) => service in SERVICE_IMG;

export function serviceLogo(name: string): LogoName | null {
  const n = name.toLowerCase();
  if (n.includes("nginx")) return "nginx";
  if (n.includes("mariadb") || n.includes("mysql")) return "mariadb";
  if (n.includes("postgres")) return "postgresql";
  if (n.includes("redis")) return "redis";
  if (n.includes("php")) return "php";
  return null;
}
