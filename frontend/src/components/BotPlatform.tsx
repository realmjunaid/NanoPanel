import { Check } from "lucide-react";
import type { BotPlatform } from "../lib/api";
import { cn } from "../lib/utils";
import { Logo } from "./KindIcon";

export const BOT_PLATFORMS: { id: BotPlatform; label: string }[] = [
  { id: "telegram", label: "Telegram" },
  { id: "discord", label: "Discord" },
];

/** "Telegram bot" / "Discord bot", or `fallback` (the panel's "Node.js bot" / "Python bot") when not chosen. */
export const botLabel = (p: BotPlatform | null, fallback = "Bot") => (p === "telegram" ? "Telegram bot" : p === "discord" ? "Discord bot" : fallback);

/** Telegram / Discord choice. A label only: the bot runs the same either way. */
export function BotPlatformPicker({ value, onChange }: { value: BotPlatform | null; onChange: (p: BotPlatform) => void }) {
  return (
    <div className="grid grid-cols-2 gap-3" role="radiogroup" aria-label="Bot platform">
      {BOT_PLATFORMS.map((p) => (
        <button key={p.id} type="button" role="radio" aria-checked={value === p.id} onClick={() => onChange(p.id)} data-testid={`bot-${p.id}`}
          className={cn("flex min-h-[var(--ctl-h)] items-center gap-2 rounded-[var(--r-ctl)] border px-3 py-2.5 text-left text-sm font-medium transition",
            value === p.id ? "border-accent ring-2 ring-accent/20" : "border-[var(--border)] hover:border-accent/40")}>
          <Logo name={p.id} className="size-5" />
          <span className="flex-1">{p.label}</span>
          {value === p.id && <Check className="size-4 text-accent" />}
        </button>
      ))}
    </div>
  );
}
