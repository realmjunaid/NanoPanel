import { useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useNavigate, useSearch } from "@tanstack/react-router";
import { Check, CheckCircle2, Copy, ExternalLink, Info, LogIn, Rocket } from "lucide-react";
import { api, isApp, type BotPlatform, type DbServer, type Folder, type NodeVersion, type PhpVersion, type Site, type SiteKind, type WebStackResp } from "../lib/api";
import { Button, Card, CardTitle, ErrorBox, Field, Input, Select, Skeleton, Toggle, useToast } from "../components/ui";
import { PageHeader } from "../components/Layout";
import { KindIcon } from "../components/KindIcon";
import { BotPlatformPicker, botLabel } from "../components/BotPlatform";
import { DnsRecordsButton } from "../components/DnsRecords";
import { cn, genPassword } from "../lib/utils";
import { useWpLogin } from "../lib/wpLogin";

/** What the form offers. "nodebot" is a bot (kind "bot") that runs on Node.js. */
type Choice = SiteKind | "nodebot";
const TABS = [
  { id: "php", label: "PHP", kinds: ["wordpress", "laravel"] as Choice[] },
  { id: "node", label: "Node.js", kinds: ["node", "nodebot"] as Choice[] },
  { id: "python", label: "Python", kinds: ["python", "bot"] as Choice[] },
  { id: "rust", label: "Rust", kinds: ["rust"] as Choice[] },
  { id: "static", label: "Static", kinds: ["static"] as Choice[] },
];
const INFO: Record<Choice, { title: string; text: string }> = {
  wordpress: { title: "WordPress", text: "PHP on OpenLiteSpeed with LSCache support." },
  laravel: { title: "Laravel", text: "PHP on OpenLiteSpeed, document root app/public." },
  static: { title: "Static", text: "HTML, CSS and JS served directly by Nginx." },
  node: { title: "Node.js app", text: "Express, Next.js, Nest, Fastify... behind Nginx, zero-downtime deploys." },
  python: { title: "Python web app", text: "Flask, Django, FastAPI with gunicorn or uvicorn, behind Nginx." },
  rust: { title: "Laravel Rust", text: "A Laravel-for-Rust app: one compiled Linux program behind Nginx, with an optional queue worker." },
  bot: { title: "Python bot", text: "Telegram or Discord bot. Runs as a service, no domain needed." },
  nodebot: { title: "Node.js bot", text: "Telegram or Discord bot (discord.js, Telegraf, grammY). Runs as a service, no domain needed." },
};
type Cmds = { install: string; build: string; start: string; health: string; worker: string; scheduler: string };
const PRESET: Partial<Record<Choice, Cmds>> = {
  node: { install: "npm ci", build: "", start: "npm start", health: "/", worker: "", scheduler: "" },
  python: { install: "pip install -r requirements.txt", build: "", start: "gunicorn -b 127.0.0.1:{port} app:app", health: "/", worker: "", scheduler: "" },
  rust: { install: "", build: "", start: "./laravel-store serve --port {port}", health: "/up", worker: "./laravel-store queue:work", scheduler: "" },
  bot: { install: "pip install -r requirements.txt", build: "", start: "python bot.py", health: "/", worker: "", scheduler: "" },
  nodebot: { install: "npm ci", build: "", start: "node index.js", health: "/", worker: "", scheduler: "" },
};
const NODE_VERSIONS: NodeVersion[] = ["24", "22", "20", "18"];

/** A first suggestion from the domain: "my-shop.example.com" becomes "myshop". */
function titleFromDomain(d: string) {
  const base = d.toLowerCase().replace(/^www\./, "").split(".")[0] ?? "";
  return base.replace(/[^a-z0-9]/g, "");
}

/** The short path name (Linux user and folder) the panel builds from a title: lowercase letters and digits, 3-20 characters. */
export function slugify(title: string, taken: Set<string>) {
  let n = title.normalize("NFKD").replace(/[\u0300-\u036f]/g, "").toLowerCase().replace(/[^a-z0-9]/g, "");
  if (!n) n = "site";
  if (!/^[a-z]/.test(n)) n = "p" + n;
  if (n.length < 3) n += "site";
  n = n.slice(0, 20);
  if (!taken.has(n)) return n;
  for (let i = 2; i < 1000; i++) {
    const c = n.slice(0, 20 - String(i).length) + i;
    if (!taken.has(c)) return c;
  }
  return n;
}
const IDENT = /^[a-z][a-z0-9]{2,19}$/;

/** The path name is made from the title; "edit" lets the owner change it. */
function PathName({ ident, edit, setEdit, setIdent, problem }: { ident: string; edit: boolean; setEdit: (v: boolean) => void; setIdent: (v: string) => void; problem: string }) {
  return (
    <div className="-mt-2 text-sm">
      {edit ? (
        <Field label="Path name" htmlFor="pident" help={problem || "3-20 lowercase letters or digits. Used for the Linux user and folder."}>
          <Input id="pident" value={ident} onChange={(e) => setIdent(e.target.value.toLowerCase())} autoComplete="off" className="font-mono" maxLength={20} />
        </Field>
      ) : (
        <p className="text-[var(--muted)]">
          Path name: <span className="font-mono text-[var(--fg)]" data-testid="path-name">{ident || "-"}</span>
          <button type="button" onClick={() => setEdit(true)} className="ml-2 text-accent">edit</button>
          {problem && <span className="block text-danger">{problem}</span>}
        </p>
      )}
    </div>
  );
}

export function NewProjectPage() {
  const nav = useNavigate();
  const qc = useQueryClient();
  const ws = useQuery({ queryKey: ["webstack"], queryFn: () => api.get<WebStackResp>("/server/webstack") });
  const search = useSearch({ strict: false }) as { folder?: string };
  const folders = useQuery({ queryKey: ["folders"], queryFn: () => api.get<Folder[]>("/folders") });
  const [folder, setFolder] = useState(search.folder ?? "");
  const [tab, setTab] = useState("php");
  const [kind, setKind] = useState<Choice>("wordpress");
  const [domain, setDomain] = useState("");
  // "temp": a free <name>.<server-ip>.sslip.io address; the own domain can be added later
  const [domainMode, setDomainMode] = useState<"custom" | "temp">("custom");
  const [name, setName] = useState("");
  const [nameTouched, setNameTouched] = useState(false);
  const [ident, setIdent] = useState("");
  const [identEdit, setIdentEdit] = useState(false);
  const existing = useQuery({ queryKey: ["sites"], queryFn: () => api.get<Site[]>("/sites") });
  const taken = useMemo(() => new Set((existing.data ?? []).map((x) => x.name)), [existing.data]);
  const [www, setWww] = useState(true);
  const [php, setPhp] = useState<PhpVersion | "">("");
  const [node, setNode] = useState<NodeVersion>("22");
  const [cmds, setCmds] = useState<Partial<Record<Choice, Cmds>>>(PRESET);
  const app = cmds[kind];
  // one-click WordPress (Softaculous style): create the project, then install
  const [wp, setWp] = useState({ on: true, title: "", user: "", password: genPassword(), email: "" });
  const [step, setStep] = useState("");
  const [done, setDone] = useState<{ site: Site; url: string; user: string; password: string } | null>(null);
  const setW = (k: "title" | "user" | "password" | "email") => (e: React.ChangeEvent<HTMLInputElement>) => setWp({ ...wp, [k]: e.target.value });
  const setCmd = (k: keyof Cmds, v: string) => setCmds((c) => ({ ...c, [kind]: { ...c[kind]!, [k]: v } }));

  const stack = ws.data?.stack;
  const phpVersions = stack?.php ?? [];
  const chosenPhp = (php || phpVersions[phpVersions.length - 1] || "") as PhpVersion | "";
  const isPhp = kind === "wordpress" || kind === "laravel";
  const apiKind: SiteKind = kind === "nodebot" ? "bot" : kind;
  const usesNode = kind === "node" || kind === "nodebot";
  const isBot = apiKind === "bot";
  const isRust = kind === "rust";
  const [platform, setPlatform] = useState<BotPlatform>("telegram");
  const phpBlocked = isPhp && !!stack && (!stack.openlitespeed || phpVersions.length === 0);
  // what the owner types ("My Telegram Bot"), and the short path name made from it
  const temp = domainMode === "temp" && !isBot;
  const effTitle = nameTouched || isBot || temp ? name : titleFromDomain(domain);
  const effName = identEdit ? ident : slugify(effTitle, taken);
  const nameProblem = !effName ? "" : !IDENT.test(effName) ? "Use 3-20 lowercase letters or digits, starting with a letter." : taken.has(effName) ? "A project with this path name already exists." : "";
  const serverV4 = (ws.data?.server_ips ?? []).find((ip) => /^\d+\.\d+\.\d+\.\d+$/.test(ip));
  // the same rule as the server: <path name>.<ip with dashes>.sslip.io
  const tempDomain = `${effName || "name"}.${serverV4 ? serverV4.replaceAll(".", "-") : "<server-ip>"}.sslip.io`;
  const hosts = useMemo(() => {
    if (temp) return [];
    const d = domain.trim().toLowerCase();
    if (!d) return [];
    return www && !d.startsWith("www.") ? [d, `www.${d}`] : [d];
  }, [domain, www, temp]);

  const oneClick = kind === "wordpress" && wp.on;
  const create = useMutation({
    mutationFn: async () => {
      setStep("Creating the project");
      const site = await api.post<Site>("/sites", {
        name: effName, display_name: effTitle.trim() || effName, kind: apiKind, bot_platform: isBot ? platform : null, domain: isBot || temp ? "" : domain.trim(), temp_domain: temp, www_redirect: www && !isBot && !temp, php: isPhp ? chosenPhp : null,
        app: isApp(apiKind) && app ? { node: usesNode ? node : null, install_cmd: app.install, build_cmd: app.build, start_cmd: app.start, health_path: app.health || "/", worker_cmd: app.worker.trim(), scheduler_cmd: app.scheduler.trim() } : null,
        folder: folder || null,
      });
      if (!oneClick) return { site, wp: null };
      try {
        const db = await api.get<DbServer>("/databases/server");
        if (!db.installed || !db.running) {
          setStep("Installing MariaDB (first time only, a few minutes)");
          await api.post("/databases/server");
        }
        setStep("Downloading and installing WordPress");
        const user = wp.user.trim() || `admin_${site.name}`;
        const password = wp.password;
        const r = await api.post<{ url: string }>(`/sites/${site.name}/wordpress/install`, {
          title: wp.title.trim() || site.display_name, admin_user: user, admin_email: wp.email.trim(), admin_password: password,
        });
        return { site, wp: { url: r.url, user, password } };
      } catch (e) {
        // the project stays; WordPress can be installed again from its WordPress tab
        throw new Error(`The project ${site.name} was created, but WordPress was not installed: ${e instanceof Error ? e.message : e}. Open the project and try again from its WordPress tab.`);
      }
    },
    onSuccess: ({ site, wp: w }) => {
      qc.invalidateQueries({ queryKey: ["sites"] });
      if (w) setDone({ site, url: w.url, user: w.user, password: w.password });
      else nav({ to: "/projects/$name", params: { name: site.name } });
    },
    onSettled: () => setStep(""),
  });
  const wpProblem = oneClick && (!wp.email.includes("@") ? "Enter the admin email." : wp.password.length < 12 ? "The password needs at least 12 characters." : "");

  if (done) return <WpDone {...done} />;

  return (
    <>
      <PageHeader title="New Project" subtitle="Pick a type, add a domain, and create." />
      <form className="grid gap-6 lg:grid-cols-3" onSubmit={(e) => { e.preventDefault(); create.mutate(); }}>
        <div className="space-y-6 lg:col-span-2">
          <Card>
            <CardTitle>Type</CardTitle>
            <div className="mb-4 inline-flex gap-0.5 rounded-[var(--r-ctl)] bg-[var(--hover)] p-0.5" role="tablist">
              {TABS.map((t) => (
                <button key={t.id} type="button" role="tab" aria-selected={tab === t.id}
                  onClick={() => { setTab(t.id); setKind(t.kinds[0]); }}
                  className={cn("min-h-8 rounded-[5px] px-3.5 text-[13px] font-medium transition-[background-color,color,box-shadow]", tab === t.id ? "bg-[var(--card)] text-[var(--fg)] shadow-[0_1px_2px_rgb(0_0_0/0.08)]" : "text-[var(--muted)] hover:text-[var(--fg)]")}>
                  {t.label}
                </button>
              ))}
              <Link to="/containers/new" role="tab" aria-selected={false} data-testid="tab-containers"
                className="inline-flex min-h-8 items-center rounded-[5px] px-3.5 text-[13px] font-medium text-[var(--muted)] hover:text-[var(--fg)]">
                Containers
              </Link>
            </div>
            <div key={tab} className="np-stagger grid gap-3 sm:grid-cols-2" role="radiogroup" aria-label="Project type">
              {TABS.find((t) => t.id === tab)!.kinds.map((k, i) => (
                <button key={k} type="button" role="radio" aria-checked={kind === k} onClick={() => setKind(k)} style={{ "--i": i } as React.CSSProperties}
                  className={cn("flex items-start gap-3 rounded-[var(--r-card)] border p-3.5 text-left transition-[border-color,box-shadow,background-color] duration-150",
                    kind === k ? "border-accent bg-accent/[0.04] ring-[3px] ring-accent/15" : "border-[var(--border)] hover:border-[color-mix(in_srgb,var(--fg)_20%,var(--border))]")}>
                  <KindIcon kind={k === "nodebot" ? "bot" : k} node={k === "nodebot"} platform={k === "bot" || k === "nodebot" ? platform : null} />
                  <div className="flex-1">
                    <p className="font-medium">{INFO[k].title}</p>
                    <p className="text-sm text-[var(--muted)]">{INFO[k].text}</p>
                  </div>
                  {kind === k && <Check className="np-enter size-4.5 text-accent" />}
                </button>
              ))}
            </div>
            {phpBlocked && (
              <div className="mt-4 flex gap-2 rounded-[var(--r-ctl)] border border-warn/30 bg-warn/[0.07] p-3 text-sm" role="alert">
                <Info className="mt-0.5 size-4 shrink-0 text-warn" />
                <span>OpenLiteSpeed and PHP are not installed. On the server run <code className="font-mono">sudo ./scripts/install.sh --with-ols</code>, then reload this page.</span>
              </div>
            )}
          </Card>

          {kind === "wordpress" && (
            <Card>
              <CardTitle>WordPress</CardTitle>
              <div className="space-y-4">
                <Toggle id="wp-on" checked={wp.on} onChange={(v) => setWp({ ...wp, on: v })} label="Install WordPress now (database, wp-config and admin account included)" />
                {wp.on && (
                  <div className="grid gap-4 sm:grid-cols-2">
                    <Field label="Site title" htmlFor="wp-title"><Input id="wp-title" value={wp.title} onChange={setW("title")} placeholder={effName || "My site"} /></Field>
                    <Field label="Admin user" htmlFor="wp-user" help={wp.user.trim().toLowerCase() === "admin" ? "\"admin\" is the first name attackers try. Pick another." : undefined}>
                      <Input id="wp-user" value={wp.user} onChange={setW("user")} placeholder={effName ? `admin_${effName}` : "admin user"} autoComplete="off" />
                    </Field>
                    <Field label="Admin email" htmlFor="wp-email"><Input id="wp-email" type="email" value={wp.email} onChange={setW("email")} placeholder="you@example.com" required /></Field>
                    <Field label="Admin password" htmlFor="wp-pass" help="Copy it now. At least 12 characters.">
                      <div className="flex gap-2">
                        <Input id="wp-pass" value={wp.password} onChange={setW("password")} className="font-mono" autoComplete="new-password" />
                        <Button type="button" variant="ghost" onClick={() => setWp({ ...wp, password: genPassword() })}>Generate</Button>
                      </div>
                    </Field>
                  </div>
                )}
              </div>
            </Card>
          )}

          {isApp(apiKind) && app && (
            <Card>
              <CardTitle>Deploy configuration</CardTitle>
              <div className="grid gap-4 sm:grid-cols-2">
                {usesNode ? (
                  <Field label="Node.js version" htmlFor="nodev" help={stack && !stack.node.includes(node) ? "Downloaded from nodejs.org on the first deploy." : "Installed."}>
                    <Select id="nodev" value={node} onChange={(e) => setNode(e.target.value as NodeVersion)}>
                      {NODE_VERSIONS.map((v) => <option key={v} value={v}>Node.js {v}{v === "22" ? " (LTS)" : ""}</option>)}
                    </Select>
                  </Field>
                ) : isRust ? (
                  <Field label="Runtime" htmlFor="rustv" help="Nothing is installed on the server: you upload the program built for Linux.">
                    <Input id="rustv" value="Compiled Linux program" readOnly />
                  </Field>
                ) : (
                  <Field label="Runtime" htmlFor="pyv" help="System Python 3 with a virtualenv per deploy.">
                    <Input id="pyv" value={stack && !stack.python ? "python3 not installed" : "Python 3 (venv)"} readOnly />
                  </Field>
                )}
                {!isBot && (
                  <Field label="Health check path" htmlFor="health" help="Must answer before traffic switches.">
                    <Input id="health" value={app.health} onChange={(e) => setCmd("health", e.target.value)} className="font-mono" />
                  </Field>
                )}
                {isRust && (
                  <div className="sm:col-span-2">
                    <Toggle id="rust-src" checked={!!app.build} onChange={(v) => setCmds((c) => ({ ...c, rust: v
                      ? { ...c.rust!, build: "cargo install --path . --root . --locked", start: "./bin/laravel-store serve --port {port}", worker: c.rust!.worker ? "./bin/laravel-store queue:work" : "" }
                      : { ...PRESET.rust!, scheduler: c.rust!.scheduler } }))} label="Build from source on the server (GitHub deploy). Needs about 2 GB of free memory; the first build takes several minutes." />
                    <p className="mt-1 text-xs text-[var(--muted)]">{app.build ? "The panel installs the Rust toolchain on the first deploy and builds with cargo. Connect the GitHub repo in the Deploy tab." : "Upload a program you built for Linux as a .zip in the Deploy tab. Nothing is built on the server."}</p>
                  </div>
                )}
                {isRust && !!app.build && (
                  <Field label="Build command" htmlFor="build" help="Builds the program into ./bin/ .">
                    <Input id="build" value={app.build} onChange={(e) => setCmd("build", e.target.value)} className="font-mono" autoComplete="off" />
                  </Field>
                )}
                {!isRust && <><Field label="Install command" htmlFor="install" help="Optional. Runs after every upload.">
                  <Input id="install" value={app.install} onChange={(e) => setCmd("install", e.target.value)} className="font-mono" autoComplete="off" />
                </Field>
                <Field label="Build command" htmlFor="build" help="Optional, for example npm run build.">
                  <Input id="build" value={app.build} onChange={(e) => setCmd("build", e.target.value)} className="font-mono" placeholder="npm run build" autoComplete="off" />
                </Field></>}
                <div className="sm:col-span-2">
                  <Field label="Start command" htmlFor="start" help={isBot ? "Runs your bot. It is restarted if it crashes." : "Your app must listen on the PORT environment variable (or use {port} here)."}>
                    <Input id="start" value={app.start} onChange={(e) => setCmd("start", e.target.value)} className="font-mono" required autoComplete="off" />
                  </Field>
                </div>
                {!isBot && (
                  <div className="sm:col-span-2">
                    <Field label="Queue worker command" htmlFor="worker" help="Optional. Runs as its own service next to the app (jobs, mail, events). Empty means no worker.">
                      <Input id="worker" value={app.worker} onChange={(e) => setCmd("worker", e.target.value)} className="font-mono" placeholder="./laravel-store queue:work" autoComplete="off" />
                    </Field>
                  </div>
                )}
                {!isBot && (
                  <div className="sm:col-span-2">
                    <Field label="Scheduler command" htmlFor="scheduler" help="Optional. Runs your scheduled tasks as its own service. Empty means none.">
                      <Input id="scheduler" value={app.scheduler} onChange={(e) => setCmd("scheduler", e.target.value)} className="font-mono" placeholder="./laravel-store schedule:work" autoComplete="off" />
                    </Field>
                  </div>
                )}
              </div>
              <p className="mt-3 text-xs text-[var(--muted)]">Commands run without a shell: one program and its arguments, so no &&, | or $VAR. Put more steps in a script (./build.sh) or package.json. Environment variables are set after creating the project.{isRust && " Upload your Linux build as a .zip (the program, public/, resources/, storage/) in the Deploy tab."}</p>
            </Card>
          )}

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
            <CardTitle>{isBot ? "Name" : "Domain"}</CardTitle>
            {isBot ? (
              <>
                <div className="mb-4 space-y-2">
                  <p className="text-sm font-medium">Bot for</p>
                  <BotPlatformPicker value={platform} onChange={setPlatform} />
                </div>
                <Field label="Project name" htmlFor="pname" help="Type it any way you like, with spaces.">
                  <Input id="pname" value={name} onChange={(e) => setName(e.target.value)} autoComplete="off" required placeholder={platform === "discord" ? "My Discord Bot" : "My Telegram Bot"} maxLength={60} />
                </Field>
                <PathName ident={effName} edit={identEdit} setEdit={(v) => { setIdentEdit(v); if (v) setIdent(effName); }} setIdent={setIdent} problem={nameProblem} />
              </>
            ) : (
            <div className="space-y-4">
              <div role="radiogroup" aria-label="Domain type" className="grid gap-2 sm:grid-cols-2">
                {([["custom", "My own domain", "example.com, pointed at this server"], ["temp", "Temporary domain", "Free address with HTTPS, no DNS needed"]] as const).map(([v, title, text]) => (
                  <button key={v} type="button" role="radio" aria-checked={domainMode === v} onClick={() => setDomainMode(v)}
                    className={`rounded-[var(--r-ctl)] border p-3 text-left transition-colors ${domainMode === v ? "border-accent bg-accent/10" : "border-[var(--border)] hover:bg-[var(--hover)]"}`}>
                    <span className="block text-sm font-medium">{title}</span>
                    <span className="block text-xs text-[var(--muted)]">{text}</span>
                  </button>
                ))}
              </div>
              {temp ? (
                <div className="rounded-[var(--r-ctl)] bg-[var(--hover)] p-3 text-sm" data-testid="temp-domain">
                  <p className="font-mono break-all">{tempDomain}</p>
                  <p className="mt-1 text-xs text-[var(--muted)]">Made from the project's path name. It works at once (sslip.io points it at this server) and HTTPS is turned on by itself. Add your own domain later in the Domains tab.</p>
                </div>
              ) : (
                <>
                  <Field label="Domain" htmlFor="domain" help="Without http:// (for example example.com).">
                    <Input id="domain" value={domain} onChange={(e) => setDomain(e.target.value)} placeholder="example.com" autoComplete="off" required inputMode="url" />
                  </Field>
                  <Toggle id="www" checked={www} onChange={setWww} label="Also answer on www (redirects to the domain)" />
                </>
              )}
              <Field label="Project name" htmlFor="pname" help="Type it any way you like, with spaces.">
                <Input id="pname" value={effTitle} onChange={(e) => { setNameTouched(true); setName(e.target.value); }} autoComplete="off" required maxLength={60} />
              </Field>
              <PathName ident={effName} edit={identEdit} setEdit={(v) => { setIdentEdit(v); if (v) setIdent(effName); }} setIdent={setIdent} problem={nameProblem} />
              {(folders.data?.length ?? 0) > 0 && (
                <Field label="Folder" htmlFor="pfolder">
                  <Select id="pfolder" value={folder} onChange={(e) => setFolder(e.target.value)}>
                    <option value="">No folder</option>
                    {folders.data!.map((f) => <option key={f.name} value={f.name}>{f.name}</option>)}
                  </Select>
                </Field>
              )}
              {ws.isPending ? <Skeleton className="h-11" /> : hosts.length > 0 && <DnsRecordsButton hosts={hosts} serverIps={ws.data?.server_ips ?? []} />}
            </div>
            )}
          </Card>

          <Card>
            <CardTitle>Summary</CardTitle>
            <dl className="mb-4 space-y-2 text-sm" data-testid="summary">
              <div className="flex justify-between gap-2"><dt className="text-[var(--muted)]">Type</dt><dd>{isBot ? `${botLabel(platform)} (${usesNode ? "Node.js" : "Python"})` : INFO[kind].title}</dd></div>
              {!isBot && <div className="flex justify-between gap-2"><dt className="text-[var(--muted)]">Domain</dt><dd className="truncate">{temp ? tempDomain : domain || "-"}</dd></div>}
              {usesNode && <div className="flex justify-between gap-2"><dt className="text-[var(--muted)]">Node.js</dt><dd>{node}</dd></div>}
              <div className="flex justify-between gap-2"><dt className="text-[var(--muted)]">Name</dt><dd className="truncate">{effTitle || "-"}</dd></div>
              <div className="flex justify-between gap-2"><dt className="text-[var(--muted)]">Path name</dt><dd className="font-mono">{effName || "-"}</dd></div>
              {folder && <div className="flex justify-between gap-2"><dt className="text-[var(--muted)]">Folder</dt><dd>{folder}</dd></div>}
              {isPhp && <div className="flex justify-between gap-2"><dt className="text-[var(--muted)]">PHP</dt><dd>{chosenPhp || "-"}</dd></div>}
              <div className="flex justify-between gap-2"><dt className="text-[var(--muted)]">Served by</dt><dd>{isPhp ? "Nginx → OpenLiteSpeed" : isBot ? "systemd service" : isApp(apiKind) ? "Nginx → app port" : "Nginx"}</dd></div>
            </dl>
            {create.error && <div className="mb-3"><ErrorBox error={create.error} /></div>}
            {wpProblem && (domain || temp) && <p className="mb-3 text-sm text-warn">{wpProblem}</p>}
            {step && <p className="mb-3 text-sm text-[var(--muted)]" role="status" data-testid="create-step">{step}...</p>}
            <Button type="submit" className="w-full" loading={create.isPending} disabled={phpBlocked || (isBot || temp ? !name.trim() : !domain) || !!wpProblem || !!nameProblem}>
              <Rocket className="size-4" /> {oneClick ? "Create and install WordPress" : "Create project"}
            </Button>
          </Card>
        </div>
      </form>
    </>
  );
}

function WpDone({ site, url, user, password }: { site: Site; url: string; user: string; password: string }) {
  const toast = useToast();
  const login = useWpLogin(site.name, (msg) => toast("error", msg));
  return (
    <>
      <PageHeader title="WordPress is ready" subtitle={url} />
      <Card className="max-w-xl">
        <div className="mb-4 flex items-center gap-2 font-medium text-ok"><CheckCircle2 className="size-5" /> Installed on {site.primary_domain}</div>
        <dl className="mb-5 space-y-2 text-sm">
          <div className="flex justify-between gap-2"><dt className="text-[var(--muted)]">Admin user</dt><dd className="font-mono">{user}</dd></div>
          <div className="flex items-center justify-between gap-2">
            <dt className="text-[var(--muted)]">Password</dt>
            <dd className="flex items-center gap-2 font-mono" data-testid="wp-done-password">{password}
              <button type="button" aria-label="Copy password" className="rounded-[5px] p-1 transition-colors hover:bg-[var(--hover)]" onClick={() => { void navigator.clipboard?.writeText(password); toast("ok", "Copied."); }}><Copy className="size-4" /></button>
            </dd>
          </div>
        </dl>
        <p className="mb-4 text-xs text-[var(--muted)]">Save the password now; it is not shown again. You can always reset it from the project's WordPress tab.</p>
        <div className="flex flex-wrap gap-2">
          <Button onClick={() => login.open(user)} loading={login.busy}><LogIn className="size-4" /> Log in to WP Admin</Button>
          <a href={url} target="_blank" rel="noreferrer" className="inline-flex min-h-[var(--ctl-h)] items-center gap-1 rounded-[var(--r-ctl)] px-3 text-sm font-medium text-accent transition-colors hover:bg-accent/10"><ExternalLink className="size-4" /> Open site</a>
          <Link to="/projects/$name" params={{ name: site.name }} className="inline-flex min-h-[var(--ctl-h)] items-center rounded-[var(--r-ctl)] px-3 text-sm font-medium transition-colors hover:bg-[var(--hover)]">Go to project</Link>
        </div>
      </Card>
    </>
  );
}
