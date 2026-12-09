import { useState } from "react";
import { api } from "./api";

/** One-click sign-in to a WordPress dashboard. The tab is opened inside the
 *  click (so the browser does not block it), then sent to the one-time link. */
export function useWpLogin(site: string, onError: (msg: string) => void) {
  const [busy, setBusy] = useState(false);
  const open = async (user: string) => {
    const w = window.open("about:blank", "_blank");
    setBusy(true);
    try {
      const r = await api.post<{ url: string }>(`/sites/${site}/wordpress/login`, { user });
      if (w) { w.opener = null; w.location.href = r.url; } else { window.location.href = r.url; }
    } catch (e) {
      w?.close();
      onError(e instanceof Error ? e.message : "Could not sign in.");
    } finally {
      setBusy(false);
    }
  };
  return { open, busy };
}
