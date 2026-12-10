import { useState } from "react";
import { Copy } from "lucide-react";
import { Button, Dialog } from "./ui";

/** "View records" dialog: exactly what to set at the DNS provider. */
export function DnsRecordsButton({ hosts, serverIps }: { hosts: string[]; serverIps: string[] }) {
  const [open, setOpen] = useState(false);
  const rows = hosts.flatMap((h) =>
    serverIps.length
      ? serverIps.map((ip) => ({ type: ip.includes(":") ? "AAAA" : "A", name: h, value: ip }))
      : [{ type: "A", name: h, value: "your server IP" }],
  );
  return (
    <>
      <Button type="button" variant="secondary" onClick={() => setOpen(true)}>View records</Button>
      <Dialog open={open} onClose={() => setOpen(false)} title="DNS records to add">
        <p className="mb-3 text-sm text-[var(--muted)]">
          Add these records at your domain provider (for example Cloudflare). Changes can take a few minutes. With Cloudflare,
          use "DNS only" (grey cloud) until SSL is issued.
        </p>
        <div className="overflow-hidden rounded-[var(--r-ctl)] border border-[var(--border)]">
          <table className="w-full text-sm">
            <thead className="bg-[var(--hover)] text-left">
              <tr><th className="p-2">Type</th><th className="p-2">Name</th><th className="p-2">Value</th><th /></tr>
            </thead>
            <tbody>
              {rows.map((r) => (
                <tr key={r.type + r.name + r.value} className="border-t border-[var(--border)]">
                  <td className="p-2 font-mono">{r.type}</td>
                  <td className="p-2 font-mono break-all">{r.name}</td>
                  <td className="p-2 font-mono break-all">{r.value}</td>
                  <td className="p-1">
                    <button aria-label={`Copy ${r.value}`} className="flex size-9 items-center justify-center rounded-[var(--r-ctl)] hover:bg-[var(--hover)]"
                      onClick={() => navigator.clipboard?.writeText(r.value)}>
                      <Copy className="size-4" />
                    </button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
        {!serverIps.length && <p className="mt-3 text-xs text-warn">Could not detect a public IP. Set public_ips in /etc/nanopanel/config.toml.</p>}
      </Dialog>
    </>
  );
}
