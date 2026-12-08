import { Bot, FileCode2, Globe2, Hexagon, Layers, Terminal } from "lucide-react";
import type { SiteKind } from "../lib/api";
import { cn } from "../lib/utils";

const STYLE: Record<SiteKind, { icon: typeof Globe2; cls: string }> = {
  wordpress: { icon: Globe2, cls: "bg-sky-500/10 text-sky-600" },
  laravel: { icon: Layers, cls: "bg-rose-500/10 text-rose-600" },
  static: { icon: FileCode2, cls: "bg-emerald-500/10 text-emerald-600" },
  node: { icon: Hexagon, cls: "bg-lime-500/10 text-lime-700 dark:text-lime-400" },
  python: { icon: Terminal, cls: "bg-amber-500/10 text-amber-600" },
  bot: { icon: Bot, cls: "bg-violet-500/10 text-violet-600" },
};

export function KindIcon({ kind, className }: { kind: SiteKind; className?: string }) {
  const { icon: Icon, cls } = STYLE[kind];
  return (
    <span className={cn("flex size-11 shrink-0 items-center justify-center rounded-xl", cls, className)}>
      <Icon className="size-5" />
    </span>
  );
}
