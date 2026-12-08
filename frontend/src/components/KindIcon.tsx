import { FileCode2, Globe2, Layers } from "lucide-react";
import type { SiteKind } from "../lib/api";
import { cn } from "../lib/utils";

const STYLE: Record<SiteKind, { icon: typeof Globe2; cls: string }> = {
  wordpress: { icon: Globe2, cls: "bg-sky-500/10 text-sky-600" },
  laravel: { icon: Layers, cls: "bg-rose-500/10 text-rose-600" },
  static: { icon: FileCode2, cls: "bg-emerald-500/10 text-emerald-600" },
};

export function KindIcon({ kind, className }: { kind: SiteKind; className?: string }) {
  const { icon: Icon, cls } = STYLE[kind];
  return (
    <span className={cn("flex size-11 shrink-0 items-center justify-center rounded-xl", cls, className)}>
      <Icon className="size-5" />
    </span>
  );
}
