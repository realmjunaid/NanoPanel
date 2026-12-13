export type Theme = "light" | "dark" | "system";

export function getTheme(): Theme {
  return (localStorage.getItem("np-theme") as Theme) || "system";
}

export function applyTheme(t: Theme = getTheme()) {
  const dark = t === "dark" || (t === "system" && matchMedia("(prefers-color-scheme: dark)").matches);
  document.documentElement.classList.toggle("dark", dark);
}

export function setTheme(t: Theme) {
  localStorage.setItem("np-theme", t);
  applyTheme(t);
  window.dispatchEvent(new Event("np-theme"));
}

/** Accent colours for buttons, links and highlights (index.css has the values). Kept in this browser. */
export const ACCENTS = [
  { id: "blue", label: "Blue", light: "#2563eb", dark: "#3b82f6" },
  { id: "violet", label: "Violet", light: "#7c3aed", dark: "#8b5cf6" },
  { id: "indigo", label: "Indigo", light: "#4f46e5", dark: "#6366f1" },
  { id: "teal", label: "Teal", light: "#0d9488", dark: "#14b8a6" },
  { id: "green", label: "Green", light: "#16a34a", dark: "#22c55e" },
  { id: "orange", label: "Orange", light: "#ea580c", dark: "#f97316" },
  { id: "rose", label: "Rose", light: "#e11d48", dark: "#f43f5e" },
  { id: "pink", label: "Pink", light: "#db2777", dark: "#ec4899" },
  { id: "slate", label: "Graphite", light: "#3f3f46", dark: "#a1a1aa" },
] as const;
export type Accent = (typeof ACCENTS)[number]["id"];

export function getAccent(): Accent {
  const a = localStorage.getItem("np-accent");
  return (ACCENTS.some((x) => x.id === a) ? a : "blue") as Accent;
}

export function applyAccent(a: Accent = getAccent()) {
  if (a === "blue") document.documentElement.removeAttribute("data-accent");
  else document.documentElement.setAttribute("data-accent", a);
}

export function setAccent(a: Accent) {
  localStorage.setItem("np-accent", a);
  applyAccent(a);
  window.dispatchEvent(new Event("np-theme"));
}

matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => applyTheme());
