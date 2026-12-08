import { useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { Check, Info, Rocket } from "lucide-react";
import { api, type PhpVersion, type Site, type SiteKind, type WebStackResp } from "../lib/api";
import { Button, Card, CardTitle, ErrorBox, Field, Input, Select, Skeleton, Toggle } from "../components/ui";
import { PageHeader } from "../components/Layout";
import { KindIcon } from "../components/KindIcon";
import { DnsRecordsButton } from "../components/DnsRecords";
import { cn } from "../lib/utils";

// Only types that can be built today are shown (Node, Python and bots arrive in Phase 4).
const TABS = [
  { id: "php", label: "PHP", kinds: ["wordpress", "laravel"] as SiteKind[] },
  { id: "static", label: "Static", kinds: ["static"] as SiteKind[] },
];
const INFO: Record<SiteKind, { title: string; text: string }> = {
  wordpress: { title: "WordPress", text: "PHP on OpenLiteSpeed with LSCache support." },
  laravel: { title: "Laravel", text: "PHP on OpenLiteSpeed, document root app/public." },
  static: { title: "Static", text: "HTML, CSS and JS served directly by Nginx." },
};

function nameFromDomain(d: string) {
  const base = d.toLowerCase().replace(/^www\./, "").split(".")[0] ?? "";
  let n = base.replace(/[^a-z0-9]/g, "");
  if (!/^[a-z]/.test(n)) n = "site" + n;
  return n.slice(0, 20);
}

export function NewProjectPage() {
  const nav = useNavigate();
  const qc = useQueryClient();
  const ws = useQuery({ queryKey: ["webstack"], queryFn: () => api.get<WebStackResp>("/server/webstack") });
  const [tab, setTab] = useState("php");
  const [kind, setKind] = useState<SiteKind>("wordpress");
  const [domain, setDomain] = useState("");
  const [name, setName] = useState("");
  const [nameTouched, setNameTouched] = useState(false);
  const [www, setWww] = useState(true);
  const [php, setPhp] = useState<PhpVersion | "">("");

  const stack = ws.data?.stack;
  const phpVersions = stack?.php ?? [];
  const chosenPhp = (php || phpVersions[phpVersions.length - 1] || "") as PhpVersion | "";
  const isPhp = kind !== "static";
  const phpBlocked = isPhp && !!stack && (!stack.openlitespeed || phpVersions.length === 0);
  const effName = nameTouched ? name : nameFromDomain(domain);
  const hosts = useMemo(() => {
    const d = domain.trim().toLowerCase();
    if (!d) return [];
    return www && !d.startsWith("www.") ? [d, `www.${d}`] : [d];
  }, [domain, www]);

  const create = useMutation({
    mutationFn: () => api.post<Site>("/sites", { name: effName, kind, domain: domain.trim(), www_redirect: www, php: isPhp ? chosenPhp : null }),
    onSuccess: (s) => {
      qc.invalidateQueries({ queryKey: ["sites"] });
      nav({ to: "/projects/$name", params: { name: s.name } });
    },
  });

  return (
    <>
      <PageHeader title="New Project" subtitle="Pick a type, add a domain, and create." />
      <form className="grid gap-6 lg:grid-cols-3" onSubmit={(e) => { e.preventDefault(); create.mutate(); }}>
        <div className="space-y-6 lg:col-span-2">
          <Card>
            <CardTitle>Type</CardTitle>
            <div className="mb-4 flex gap-2" role="tablist">
              {TABS.map((t) => (
                <button key={t.id} type="button" role="tab" aria-selected={tab === t.id}
                  onClick={() => { setTab(t.id); setKind(t.kinds[0]); }}
                  className={cn("min-h-11 rounded-full px-4 text-sm font-medium", tab === t.id ? "bg-neutral-900 text-white dark:bg-white dark:text-neutral-900" : "bg-black/5 dark:bg-white/10")}>
                  {t.label}
                </button>
              ))}
            </div>
            <div className="grid gap-3 sm:grid-cols-2" role="radiogroup" aria-label="Project type">
              {TABS.find((t) => t.id === tab)!.kinds.map((k) => (
                <button key={k} type="button" role="radio" aria-checked={kind === k} onClick={() => setKind(k)}
                  className={cn("flex items-start gap-3 rounded-2xl border p-4 text-left transition",
                    kind === k ? "border-accent ring-2 ring-accent/20" : "border-[var(--border)] hover:border-accent/40")}>
                  <KindIcon kind={k} />
                  <div className="flex-1">
                    <p className="font-medium">{INFO[k].title}</p>
                    <p className="text-sm text-[var(--muted)]">{INFO[k].text}</p>
                  </div>
                  {kind === k && <Check className="size-5 text-accent" />}
                </button>
              ))}
            </div>
            {phpBlocked && (
              <div className="mt-4 flex gap-2 rounded-xl bg-amber-500/10 p-3 text-sm" role="alert">
                <Info className="size-4 shrink-0 text-amber-600" />
                <span>OpenLiteSpeed and PHP are not installed. On the server run <code className="font-mono">sudo ./scripts/install.sh --with-ols</code>, then reload this page.</span>
              </div>
            )}
          </Card>

          {isPhp && (
            <Card>
              <CardTitle>Configuration</CardTitle>
              <Field label="PHP version" htmlFor="php">
                <Select id="php" value={chosenPhp} onChange={(e) => setPhp(e.target.value as PhpVersion)} disabled={!phpVersions.length}>
                  {phpVersions.length === 0 && <option value="">No PHP installed</option>}
                  {phpVersions.map((v) => <option key={v} value={v}>PHP {v}</option>)}
                </Select>
              </Field>
            </Card>
          )}
        </div>

        <div className="space-y-6">
          <Card>
            <CardTitle>Domain</CardTitle>
            <div className="space-y-4">
              <Field label="Domain" htmlFor="domain" help="Without http:// (for example example.com).">
                <Input id="domain" value={domain} onChange={(e) => setDomain(e.target.value)} placeholder="example.com" autoComplete="off" required inputMode="url" />
              </Field>
              <Toggle id="www" checked={www} onChange={setWww} label="Also answer on www (redirects to the domain)" />
              <Field label="Project name" htmlFor="pname" help="3-20 lowercase letters or digits. Used for the Linux user and folder.">
                <Input id="pname" value={effName} onChange={(e) => { setNameTouched(true); setName(e.target.value); }} autoComplete="off" required />
              </Field>
              {ws.isPending ? <Skeleton className="h-11" /> : hosts.length > 0 && <DnsRecordsButton hosts={hosts} serverIps={ws.data?.server_ips ?? []} />}
            </div>
          </Card>

          <Card>
            <CardTitle>Summary</CardTitle>
            <dl className="mb-4 space-y-2 text-sm" data-testid="summary">
              <div className="flex justify-between gap-2"><dt className="text-[var(--muted)]">Type</dt><dd>{INFO[kind].title}</dd></div>
              <div className="flex justify-between gap-2"><dt className="text-[var(--muted)]">Domain</dt><dd className="truncate">{domain || "-"}</dd></div>
              <div className="flex justify-between gap-2"><dt className="text-[var(--muted)]">Name</dt><dd>{effName || "-"}</dd></div>
              {isPhp && <div className="flex justify-between gap-2"><dt className="text-[var(--muted)]">PHP</dt><dd>{chosenPhp || "-"}</dd></div>}
              <div className="flex justify-between gap-2"><dt className="text-[var(--muted)]">Served by</dt><dd>{isPhp ? "Nginx → OpenLiteSpeed" : "Nginx"}</dd></div>
            </dl>
            {create.error && <div className="mb-3"><ErrorBox error={create.error} /></div>}
            <Button type="submit" className="w-full" loading={create.isPending} disabled={phpBlocked || !domain}>
              <Rocket className="size-4" /> Create project
            </Button>
          </Card>
        </div>
      </form>
    </>
  );
}
