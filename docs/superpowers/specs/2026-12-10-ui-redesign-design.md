# NanoPanel UI redesign — design

Date: 2026-12-10. Status: draft v2 (soft service colours added), waiting for the owner's approval.

## Intent

Everything in the panel works; it looks basic. The owner wants it to look premium and professional. Nobody who sees it should think "vibe coded". It should also feel smooth, with small, tasteful animation. The owner picked the "restrained" direction from the samples (`.superpowers/brainstorm/.../refined.html`). That direction is greys, one accent, crisp 1px borders, tight type and subtle motion, in light and dark. It is in the spirit of Vercel, Linear and Stripe dashboards.

## Goals

- A coherent design system: tokens (colour, radius, shadow, type, motion) and refreshed shared components. All 19 pages pick it up.
- Hand-polish the pages people see most: Layout (sidebar, mobile bars), Home, Projects, Project header/tabs, Server, Services, New Project, Login.
- Smooth feel:
  - page enter transitions;
  - dialog and toast enter/exit;
  - list stagger;
  - meters that fill;
  - hover and press feedback;
  - skeletons that shimmer.
- A Ctrl K / ⌘K command palette that jumps to pages and projects. It is shown in the sample and is a strong "professional tool" signal.

## Non-goals

- No behaviour changes: same endpoints, same flows, same texts and button names, so the Playwright e2e keeps working.
- No new heavy dependencies:
  - no animation library;
  - no component framework swap;
  - the idle RAM target and bundle size stay small.

## Anti-goals (fails even if it "works")

- Gradient text, glows, purple gradients, glassmorphism, emoji, bouncy or long animations: the "AI-made" look.
- Animation that delays work:
  - no transition longer than about 250 ms on interaction;
  - nothing blocks a click.
- Worse on mobile:
  - touch targets stay at least 44 px on touch screens;
  - the bottom bar stays.
- Worse accessibility:
  - focus rings stay visible;
  - contrast holds in both themes;
  - `prefers-reduced-motion` turns motion off.

## Approaches considered

1. **Tokens + shared components + polish of key pages, CSS-only motion (chosen).** Most of the look lives in `index.css`, `components/ui.tsx` and `components/Layout.tsx`. Pages mostly use them, plus about 100 ad-hoc classes (`rounded-xl`, `bg-black/5`, `text-accent`) that get swept to tokens. Motion uses CSS keyframes, transitions and the View Transitions API for route changes, all of which degrade gracefully. Small, fast, low risk.
2. Adopt a full component library (shadcn/Radix) and rebuild every page. Matches AGENTS.md's mention of shadcn, but it is a rewrite of 5,400 lines with high risk for the e2e tests. The visual result is no better than 1.
3. Add Framer Motion for animation. Nicer exit animations and layout animation, but about 40 KB+ of JavaScript for effects CSS can do. Rejected for size and the RAM goal.

## Design decisions

### Colour

- **Light:** bg `#ffffff`, sidebar `#fafafa`, card `#ffffff`, border `#e8e8ec`, text `#18181b`, muted `#71717a`, hover `#f4f4f5`, active `#ececef`.
- **Dark:** bg `#0a0a0b`, sidebar `#0d0d0f`, card `#111113`, border `#232327`, text `#ededef`, muted `#8b8b94`, hover `#18181b`, active `#1f1f23`.
- **Status colours:** ok green, warn amber, danger red, info blue, as muted tones with soft tinted backgrounds.
- **Accent:** a calm blue (light `#2563eb`, dark `#3b82f6`), replacing indigo. It is used for the primary button, active nav item, focus ring, links and selection.
- **Soft brand tints (owner's request, sample `refined-color.html`):** not only black and white. Each project type and service carries its own colour as a light tint (about 11–18% background, full-colour text or icon) on:
  - logo tiles;
  - type tags;
  - service tiles;
  - hover borders.
- **Brand colours:** WordPress `#21759B`, Laravel `#FF2D20`, Node.js `#5FA04E`, Python `#3776AB`, Telegram `#26A5E4`, Discord `#5865F2`, Nginx `#009639`, MariaDB teal `#0f766e`, PostgreSQL `#4169E1`, Redis `#FF4438`, PHP `#777BB4`, OpenLiteSpeed and fail2ban from their logos.
- **Metrics have their own colours:** CPU blue, memory violet, disk teal, network orange. The colours are reused in charts.
- **Tints stay soft:**
  - no full-strength fills behind text;
  - no gradients;
  - tints are a bit stronger in dark mode so they remain visible.

### Shape and type

- **Radius:** 6 px for controls, 8 px for cards and tables, 10–12 px for dialogs. No `rounded-2xl` pills except status badges.
- **Shadow:** nearly none. Cards use a border plus at most a 1 px soft shadow. Dialogs and popovers get one real shadow.
- **Type:** Inter (already bundled) with `cv11`/`ss01`, tight tracking on headings, and `tabular-nums` for every number.
- **Sizes:**
  - page title 20–22 px / 600;
  - section title 14 px / 600;
  - body 13–14 px;
  - meta 12 px.
- Monospace for domains, IDs and paths.
- **Density:** desktop controls are 36 px tall; touch screens keep 44 px (`pointer: coarse`).

### Layout

- **Sidebar:**
  - brand mark;
  - search button with a Ctrl K hint;
  - grouped nav (main group, then "Server": Services, Server, Security, Settings);
  - New project button;
  - user row with the theme toggle and sign-out.
- **Top bar:**
  - breadcrumb (Projects / name);
  - the "All systems normal" indicator, from existing service status;
  - it reads "Attention needed" when a service is failed, and links to Services.
- **Mobile:** same top bar (compact) and the bottom bar, restyled.

### Components

Button, Card, Input, Select, Field, Badge, Dialog, ConfirmDialog, Toast, Toggle, Meter, Skeleton, EmptyState, ErrorBox and tabs are restyled to the tokens. Two components are new:

- **Table:** used where lists are tabular (Projects list view, releases, backups, databases).
- **Command palette.**

Projects gets a table view as the default on desktop, with the card grid on mobile.

### Motion (all CSS, all off under reduced motion)

- **Page enter:** 180 ms fade + 4 px rise.
- **Route change:** View Transitions crossfade where supported.
- **Lists:** stagger 30 ms per row, capped.
- **Dialogs:** 160 ms scale 0.98 → 1 + fade. The backdrop fades.
- **Toasts:** slide in from the bottom-right, auto-dismiss with a progress line.
- **Meters:** fill in 700 ms.
- **Status dots:** a soft pulse only on "running".
- **Buttons:** a 0.98 press scale.
- **Skeleton:** a shimmer.
- **Theme switch:** a smooth colour transition.

## Left to the builder

- Exact per-page layouts within these rules.
- Which lists become tables.
- Empty-state wording that already exists stays.

## Checks

- `npm run build` and typecheck pass.
- Every page is screenshotted in light and dark, desktop and mobile, in the built-in browser against a local panel. These are reviewed before release.
- The Playwright e2e suite passes unchanged (texts and button names kept).
- Bundle size is reported before and after.
- Release as the next version after the owner sees it.
