import { createRouter } from "@tanstack/solid-router";
import { cspNonce } from "./lib/csp-nonce";
import { routeTree } from "./routeTree.gen";

const CHUNK_RELOAD_KEY = "codebot:chunk-reload-at";
const CHUNK_RELOAD_WINDOW_MS = 10_000;

if (typeof window !== "undefined") {
  window.addEventListener("vite:preloadError", (event) => {
    try {
      const lastReload = Number(sessionStorage.getItem(CHUNK_RELOAD_KEY));
      if (Date.now() - lastReload < CHUNK_RELOAD_WINDOW_MS) return;
      sessionStorage.setItem(CHUNK_RELOAD_KEY, String(Date.now()));
    } catch {
      return;
    }
    event.preventDefault();
    window.location.reload();
  });
}

export function getRouter() {
  const nonce = cspNonce();
  const router = createRouter({
    routeTree,
    defaultPreload: "intent",
    ssr: nonce === undefined ? {} : { nonce },
  });
  return router;
}

declare module "@tanstack/solid-router" {
  interface Register {
    router: ReturnType<typeof getRouter>;
  }
}
