import type { BotPlatform, SiteKind } from "./api";

/** Brand colours, used only as soft tints (see .np-tint in index.css). */
export const BRAND = {
  wordpress: "#21759B",
  laravel: "#FF2D20",
  node: "#5FA04E",
  python: "#3776AB",
  rust: "#CE412B",
  static: "#E34F26",
  telegram: "#26A5E4",
  discord: "#5865F2",
  nginx: "#009639",
  mariadb: "#0f766e",
  postgresql: "#4169E1",
  redis: "#FF4438",
  php: "#777BB4",
  openlitespeed: "#2ba7df",
  fail2ban: "#b91c1c",
  clamav: "#c2410c",
  nanopanel: "var(--accent)",
} as const;

/** Colours of the server metrics, also used by the charts. */
export const METRIC = { cpu: "#3b82f6", memory: "#8b5cf6", disk: "#14b8a6", network: "#f97316" } as const;

/** A project's colour: a bot takes its platform's colour when one is chosen. */
export function kindColor(kind: SiteKind, node?: boolean, platform?: BotPlatform | null): string {
  if (kind === "bot") return platform ? BRAND[platform] : node ? BRAND.node : BRAND.python;
  return BRAND[kind];
}

/** A managed service's colour by its name as the panel shows it. */
export function serviceColor(name: string): string {
  const n = name.toLowerCase();
  if (n.includes("nginx")) return BRAND.nginx;
  if (n.includes("mariadb") || n.includes("mysql")) return BRAND.mariadb;
  if (n.includes("postgres")) return BRAND.postgresql;
  if (n.includes("redis")) return BRAND.redis;
  if (n.includes("litespeed") || n.includes("lshttpd")) return BRAND.openlitespeed;
  if (n.includes("fail2ban")) return BRAND.fail2ban;
  if (n.includes("clamav")) return BRAND.clamav;
  if (n.includes("php")) return BRAND.php;
  if (n.includes("node")) return BRAND.node;
  if (n.includes("python")) return BRAND.python;
  return BRAND.nanopanel;
}
