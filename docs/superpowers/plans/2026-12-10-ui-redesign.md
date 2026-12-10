# NanoPanel UI Redesign Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Restyle every panel screen in the approved restrained light/dark design with soft per-service colours and subtle CSS motion. Add a Ctrl K command palette and a system-status indicator. No behaviour changes.

**Architecture:** The look moves into design tokens (`frontend/src/index.css`) and the shared kit (`components/ui.tsx`, `Layout.tsx`, `KindIcon.tsx`). A new `lib/brand.ts` holds per-kind/per-service colours. Pages are then swept from ad-hoc classes (`rounded-xl`, `bg-black/5`, `text-accent`) to tokens, and the most-used pages get hand polish. Motion is CSS only (keyframes, transitions, View Transitions) and is off under `prefers-reduced-motion`.

**Tech Stack:** React 19, Vite 8, Tailwind CSS 4 (`@theme`, `@custom-variant dark`), TanStack Router/Query, lucide-react, Playwright.

**Spec:** `docs/superpowers/specs/2026-12-10-ui-redesign-design.md`

## Global Constraints

- Keep every visible text, button name, label, `aria-label`, `role` and `data-testid` that `frontend/e2e/*.spec.ts` uses. Restyle only.
- No new runtime dependencies. The JS bundle (`dist/assets/index-*.js`, 645,612 bytes before) grows by at most 15 KB. CSS stays under 70 KB.
- **Colour tokens:**
  - **Light:** bg `#ffffff`, side `#fafafa`, card `#ffffff`, border `#e8e8ec`, fg `#18181b`, muted `#71717a`, hover `#f4f4f5`, active `#ececef`, accent `#2563eb`.
  - **Dark:** bg `#0a0a0b`, side `#0d0d0f`, card `#111113`, border `#232327`, fg `#ededef`, muted `#8b8b94`, hover `#18181b`, active `#1f1f23`, accent `#3b82f6`.
- **Brand colours:** wordpress `#21759B`, laravel `#FF2D20`, node `#5FA04E`, python `#3776AB`, static `#E34F26`, telegram `#26A5E4`, discord `#5865F2`, nginx `#009639`, mariadb `#0f766e`, postgresql `#4169E1`, redis `#FF4438`, php `#777BB4`, openlitespeed `#2ba7df`, fail2ban `#b91c1c`, nanopanel = accent.
- **Metric colours:** cpu `#3b82f6`, memory `#8b5cf6`, disk `#14b8a6`, network `#f97316`.
- **Tints:** `color-mix(in srgb, <c> 11%, transparent)` in light and 18% in dark, with full-colour text or icon. No gradients, glows or glass.
- **Radius:** 6 px for controls, 8 px for cards and tables, 12 px for dialogs, pill shape for status badges only.
- **Control height:** 36 px under `(pointer: fine)`, 44 px otherwise.
- **Type:**
  - Inter with `font-feature-settings: "cv11","ss01"`;
  - `tabular-nums` on numbers;
  - page title 22 px / 600 / tracking −0.02em;
  - section title 14 px / 600.
- **Motion:**
  - interactions ≤ 200 ms;
  - page enter 180 ms (fade + 4 px rise);
  - list stagger 30 ms per row, at most 10 rows;
  - dialog 160 ms (scale .98→1 + fade);
  - meter fill 700 ms.
  - All of it is disabled under `prefers-reduced-motion: reduce`.
- Ship as one release after the owner has seen screenshots: bump the version, then follow the manual release flow in AGENTS.md / PROGRESS.md.

## Review Focus

1. **Dark mode contrast of tints:**
   - the muted text on tinted tags must stay readable;
   - check every badge, tag and tile in dark mode.
   - Test: Task 7 screenshot review lists every page in dark mode.
2. **Phone layout:**
   - the bottom bar, 44 px targets and the command palette must work at 375 px;
   - the top bar must not overflow.
   - Test: the e2e `phone` project runs the whole suite, and `ui.spec.ts` opens the palette on the phone project via its button.
3. **Reduced motion:** with `prefers-reduced-motion`, nothing animates and nothing stays hidden (`opacity: 0` start states). Test: `ui.spec.ts` emulates reduced motion and asserts that the project list rows are visible immediately.
4. **Command palette keyboard use:**
   - Ctrl K / ⌘K opens it;
   - arrows move the selection;
   - Enter navigates;
   - Esc closes;
   - focus returns to where it was;
   - typing a project name finds it.
   - Test: `ui.spec.ts`.
5. **Status indicator on failure:** when `/server/services` reports a failed or inactive core service, the top bar says "Attention needed" and links to /services. While loading, or on error, it shows nothing misleading. Test: `ui.spec.ts` stops a toggleable service in the e2e panel (Redis or fail2ban if present), or else asserts the "All systems normal" state and the link target.

---

### Task 1: Tokens, base CSS and motion

**Files:**
- Modify: `frontend/src/index.css`

**Interfaces:**
- Produces CSS variables:
  - layout: `--bg --side --card --border --fg --muted --hover --active --accent --ok --warn --danger --info`;
  - Tailwind colours `accent`, `ok`, `warn`, `danger`;
  - radii `--r-ctl:6px --r-card:8px --r-dlg:12px`.
- Produces utility classes:
  - `.np-enter` (page enter);
  - `.np-stagger > *` (row stagger via `--i`);
  - `.np-meter-fill`;
  - `.np-shimmer`;
  - `.np-pulse` (status dot);
  - `.np-tint` (uses `--c`: background tint plus `color: var(--c)`);
  - `.np-num` (tabular-nums).
- Produces `@keyframes np-in, np-grow, np-shimmer, np-pulse, np-dialog, np-backdrop, np-toast-in`.

- [ ] Step 1: Replace the `@theme` and `:root`/`.dark` blocks with the Global Constraints tokens. Keep `--series-*` but map series-1 to the cpu colour and series-2 to the memory colour. Keep the existing `select` block, recoloured to the new accent.
- [ ] Step 2: Add the motion utilities and keyframes listed above, plus `@media (prefers-reduced-motion: reduce) { *,*::before,*::after { animation: none !important; transition: none !important } }`. Start states must not leave content hidden when animation is off: use `animation-fill-mode: both` only on keyframes whose `from` is the hidden state.
- [ ] Step 3: Add the control-height rule: `@media (pointer: coarse)` sets `--ctl-h: 44px`, otherwise `36px`. Add `::view-transition-old/new(root)` with a 150 ms crossfade, a body colour transition for theme switching, and `::selection` in the accent tint.
- [ ] Step 4: Run `npm run build` (cwd `frontend`). Expected: it succeeds and the CSS asset is under 70 KB.
- [ ] Step 5: Commit `ui: design tokens and motion utilities`.

### Task 2: Shared kit and brand colours

**Files:**
- Create: `frontend/src/lib/brand.ts`
- Modify: `frontend/src/components/ui.tsx`, `frontend/src/components/KindIcon.tsx`, `frontend/src/components/Chart.tsx` (colours only)

**Interfaces:**
- Consumes: Task 1 variables and classes.
- Produces:
  - `brand.ts`:
    - `export const BRAND: Record<string,string>` (keys as in Global Constraints);
    - `kindColor(kind: SiteKind, node?: boolean, platform?: BotPlatform|null): string` (a bot uses the platform colour when set, else Node or Python);
    - `serviceColor(name: string): string` (by substring, as `serviceLogo`);
    - `METRIC = { cpu, memory, disk, network }`.
  - `ui.tsx`, keeping every existing export and prop and only adding props:
    - `Button` gets `size?: "sm"|"md"`; variant `primary` uses the accent;
    - `Badge` adds tone `"blue"` and `color?: string` (a tinted tag);
    - `Meter` adds `color?: string`;
    - new `Table`, `THead`, `TRow`, `TCell` (thin wrappers with the token styles and an optional `stagger` on the body);
    - new `Tabs({ items: {id,label}[], value, onChange })` with `role="tablist"`/`role="tab"`, matching what Project.tsx renders now;
    - `Dialog` gets enter animation and backdrop fade;
    - toasts get the slide-in plus a 4 s progress line;
    - `Skeleton` uses `.np-shimmer`.
  - `KindIcon` becomes a tinted tile in `kindColor`, with the existing logo inside and the existing badge behaviour.

- [ ] Step 1: Write `brand.ts` with the exact colours from Global Constraints.
- [ ] Step 2: Restyle the `ui.tsx` components to the tokens:
  - radius `--r-ctl`/`--r-card`/`--r-dlg`;
  - height `var(--ctl-h)`;
  - hover `var(--hover)`;
  - focus ring 2 px accent at 35%;
  - press `active:scale-[.98]`.
  - Add the new props and components. Do not rename anything, and keep `role`, `aria-*` and texts exactly ("Retry", "Cancel", "Close", "Dismiss", "Type {word} to confirm").
- [ ] Step 3: Change `KindIcon` to the tinted tile. Change `Chart.tsx` series colours to `METRIC`.
- [ ] Step 4: Run `npx tsc -b --noEmit` and `npm run build`. Expected: both pass.
- [ ] Step 5: Commit `ui: restyled kit, brand colours, table and tabs`.

### Task 3: Layout, top bar and status indicator

**Files:**
- Modify: `frontend/src/components/Layout.tsx`

**Interfaces:**
- Consumes:
  - `ServicesResp` from `/server/services`, through query key `["services"]`, shared with Home and Server;
  - `CommandPalette` from Task 4, opened by the sidebar search button.
- Produces:
  - `PageHeader` with the same signature, restyled;
  - `useSystemHealth(): "ok"|"attention"|null` exported from Layout, where `"attention"` means some service whose state is `failed`, or an enabled core service (nginx, mariadb, openlitespeed) that is not active.

- [ ] Step 1: Sidebar:
  - brand row;
  - search button ("Search", with a `kbd` hint showing Ctrl K or ⌘K by platform);
  - nav split into a main group (Home, Projects, Monitoring, Backups, Databases) and a "Server" group (Services, Server, Security, Settings);
  - the active item in the accent tint;
  - New project button;
  - user row unchanged in function.
- [ ] Step 2: Top bar (desktop and mobile):
  - breadcrumb from the route ("Projects / {name}" on a project page);
  - the health pill: "All systems normal" with a pulsing ok dot, or "Attention needed" in amber, linking to `/services`;
  - nothing while the query is loading or erroring.
- [ ] Step 3: Wrap `<Outlet />` in a keyed `.np-enter` container (key = pathname). Use `document.startViewTransition` for navigation when available, through the router's `defaultViewTransition: true` option in `main.tsx`.
- [ ] Step 4: Restyle the mobile bottom bar (accent for the active item) and keep its `aria-label="Main mobile"`.
- [ ] Step 5: Run typecheck and build. Expected: both pass.
- [ ] Step 6: Commit `ui: layout, breadcrumb and system status`.

### Task 4: Command palette

**Files:**
- Create: `frontend/src/components/CommandPalette.tsx`
- Modify: `frontend/src/components/Layout.tsx` (mount it and add the shortcut)
- Test: `frontend/e2e/ui.spec.ts` (new)

**Interfaces:**
- Produces `CommandPalette({ open, onClose })`:
  - a `role="dialog"` with `aria-label="Search"`;
  - a combobox input with `aria-label="Search pages and projects"`;
  - a `role="listbox"` of `role="option"` entries.
- Entries: the 9 nav pages, "New project", every project from query key `["sites"]` (display name, domain, KindIcon) and "Toggle theme".

- [ ] Step 1: Write the `ui.spec.ts` tests (desktop project):

  ```ts
  test("command palette finds a project and a page", async ({ page }) => {
    // logged-in fixture as in phase specs; create static site "palette1"
    await page.keyboard.press("Control+k");
    const dlg = page.getByRole("dialog", { name: "Search" });
    await expect(dlg).toBeVisible();
    await dlg.getByRole("combobox", { name: "Search pages and projects" }).fill("palette1");
    await page.keyboard.press("Enter");
    await expect(page.getByRole("heading", { name: "palette1" })).toBeVisible();
    await page.keyboard.press("Control+k");
    await page.getByRole("combobox", { name: "Search pages and projects" }).fill("databases");
    await page.keyboard.press("ArrowDown"); await page.keyboard.press("ArrowUp"); await page.keyboard.press("Enter");
    await expect(page).toHaveURL(/\/databases$/);
    await page.keyboard.press("Control+k"); await page.keyboard.press("Escape");
    await expect(page.getByRole("dialog", { name: "Search" })).toHaveCount(0);
  });
  test("status pill and reduced motion", async ({ page }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.goto("/projects");
    await expect(page.getByRole("link", { name: /All systems normal|Attention needed/ })).toHaveAttribute("href", "/services");
    await expect(page.getByText("palette1")).toBeVisible();
  });
  ```

  Add a phone variant: the search button (`getByRole("button", { name: "Search" })`) opens the same dialog.
- [ ] Step 2: Run `npx playwright test e2e/ui.spec.ts` in WSL (cwd `frontend`, `PW_CHROME` if needed). Expected: FAIL, because there is no dialog named Search yet.
- [ ] Step 3: Implement the palette:
  - fuzzy match is a case-insensitive substring on title plus domain;
  - the first match is selected;
  - arrow keys wrap;
  - Enter runs the selected entry;
  - Esc or a backdrop click closes it and focus returns to the trigger;
  - the 160 ms dialog animation applies.
  - The global shortcut is `keydown` with `(e.ctrlKey||e.metaKey) && e.key.toLowerCase()==="k"` and `preventDefault`.
- [ ] Step 4: Re-run `ui.spec.ts`. Expected: PASS on desktop and phone.
- [ ] Step 5: Commit `ui: command palette (Ctrl K)`.

### Task 5: Polish the most-used pages

**Files:**
- Modify: `frontend/src/pages/Home.tsx`, `Projects.tsx`, `Project.tsx`, `Server.tsx`, `Services.tsx`, `NewProject.tsx`, `Auth.tsx`

**Interfaces:**
- Consumes `Table*`, `Tabs`, `Badge color`, `Meter color`, `brand.ts`, `.np-stagger`, `.np-num`.

- [ ] Step 1: **Home:**
  - KPI strip as one bordered card split into cells (CPU, memory, disk, network in METRIC colours, `.np-num`, `Meter color`);
  - service tiles tinted by `serviceColor` with a pulsing dot when running;
  - recent projects list.
- [ ] Step 2: **Projects:**
  - on desktop (`md:`) a `Table` with columns Name (KindIcon + display name + mono domain), Type (tinted tag in `kindColor`), Status, Created, with staggered rows;
  - below `md` the existing cards, restyled;
  - folder grouping and every existing control kept.
- [ ] Step 3: **Project:**
  - header: KindIcon, title, mono subline;
  - tabs through `Tabs` with the same labels and roles;
  - overview key/value rows in a bordered definition list.
- [ ] Step 4: **Server and Services:** service rows and tiles tinted by `serviceColor`. Status badges use the ok, warn and danger tones. Switches and buttons are unchanged in function.
- [ ] Step 5: **NewProject:**
  - kind picker tiles tinted by `kindColor`;
  - the selected tile has an accent ring;
  - the summary card is a definition list.
- [ ] Step 6: **Auth (login/setup):**
  - a centred 380 px card on `--bg` with a subtle dotted grid background (CSS `radial-gradient` dots at 4% opacity: texture, not a colour gradient);
  - brand mark;
  - same fields and texts.
- [ ] Step 7: Run typecheck, build and the full Playwright suite in WSL. Expected: all pass (the known `python_bot_runs_in_venv` concerns cargo, not e2e).
- [ ] Step 8: Commit `ui: polish home, projects, project, server, services, new project, login`.

### Task 6: Sweep the remaining pages to tokens

**Files:**
- Modify: `frontend/src/pages/{Monitoring,Backups,Databases,Security,Settings,Files,AppTabs,AppAdmin,GitHub,Resources,ProjectExtras,Update}.tsx`, `frontend/src/components/{DnsRecords,BotPlatform,Chart}.tsx`

- [ ] Step 1: Replace the ad-hoc classes:
  - `rounded-2xl` / `rounded-xl` → `rounded-[var(--r-card)]` for containers, `rounded-[var(--r-ctl)]` for controls;
  - `bg-black/5 dark:bg-white/5|10` → `bg-[var(--hover)]`;
  - bare `text-accent` stays (the accent token changed).
- [ ] Step 2: Convert tabular lists (backups, databases, releases, firewall rules) to `Table` where they are already row lists. Use `Badge color` for engine and type tags (MariaDB, PostgreSQL, SQLite in their brand colours).
- [ ] Step 3: Run `grep -rn "rounded-2xl\|bg-black/5" src`. Expected: no hits outside `ui.tsx` comments.
- [ ] Step 4: Run typecheck, build and the full Playwright suite. Expected: all pass.
- [ ] Step 5: Commit `ui: remaining pages on the new tokens`.

### Task 7: Visual review, owner preview, release

**Files:**
- Modify: `docs/PROGRESS.md`, root `Cargo.toml` (version)

- [ ] Step 1: Start the throwaway panel (`scripts/e2e-server.sh` in WSL). Create:
  - one project of each kind;
  - a Telegram bot and a Discord bot;
  - a MariaDB and a PostgreSQL database.

  In the built-in browser, screenshot every page in light and dark at 1440×900 and at 375×812 (mobile preset). Check:
  - contrast of tags and muted text;
  - overflow;
  - focus rings (Tab through the sidebar);
  - animation feel.

  Fix what is found.
- [ ] Step 2: Report the bundle sizes before and after. Expected: JS +≤15 KB, CSS < 70 KB.
- [ ] Step 3: Show the owner screenshots of Home, Projects, a Project, Server and Login (light and dark). Wait for their OK.
- [ ] Step 4: Add a PROGRESS.md entry, bump the version, build the frontend, run `cargo test --workspace` in WSL (only the known python-venv failure is allowed), build the release, commit, push, package, `gh release create`, and verify `latest.json`.
