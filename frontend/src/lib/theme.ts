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

matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => applyTheme());
