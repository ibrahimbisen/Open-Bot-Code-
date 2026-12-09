// Sign-in of a tab whose page lives in the Rust browser (hosted): the HTTP sign-in prompt (Basic, Digest) and the import of a
// sign-in made in the local sign-in window (cookies, local storage). The same rules as the Electron tab in browser-host.ts
// (`#siteSignIn`, `importSignIn`); the host only does what Electron did for the page: ask, store the answer, set cookies.
import { isNumber } from "@codebot/contracts/runtime-values";
import type { BrowserSignInStorage } from "@codebot/contracts/team-protocol/browser-sign-in-storage-v1";
import {
  type BrowserSignInCookie,
  browserSignInCookieFitsHost,
} from "@codebot/contracts/team-protocol/browser-sign-in-v1";
import type { RustBrowserHost } from "../main/rust-bridge/browser";

export type RustSignInHostPort = Pick<RustBrowserHost, "httpSignInAnswer" | "signInCookies" | "evaluate">;

/** What the host reports for a tab whose main document asked for an HTTP sign-in (`tab.httpSignIn`). */
export interface HostedSignInChallenge {
  url: string;
  origin: string;
  scheme: string;
  realm: string;
  refused: boolean;
}

/**
 * The prompt to show the person, or undefined when nobody is asked (TS `#siteSignIn`): only Basic and Digest, only a page
 * on https (a password must not cross a plain connection), and never while a typed secret is on the page. The origin is the
 * one the host reported: the answer is matched against it there.
 */
export function hostedSignInPrompt(
  challenge: HostedSignInChallenge,
  secret: boolean,
): { origin: string; realm: string; refused: boolean } | undefined {
  const scheme = challenge.scheme.toLowerCase();
  const url = URL.canParse(challenge.url) ? new URL(challenge.url) : null;
  if ((scheme !== "basic" && scheme !== "digest") || url?.protocol !== "https:" || secret) return undefined;
  return { origin: challenge.origin, realm: challenge.realm, refused: challenge.refused };
}

/** Writes the entries into `localStorage` of the page when it is on `origin`; the value is how many were written. */
export function signInStorageScript(storage: BrowserSignInStorage): string {
  return `((origin, entries) => { if (location.origin !== origin) return 0; let set = 0; for (const [name, value] of entries) { try { localStorage.setItem(name, value); set += 1; } catch {} } return set; })(${JSON.stringify(storage.origin)}, ${JSON.stringify(storage.entries.map((entry) => [entry.name, entry.value]))})`;
}

/**
 * Sets the cookies that fit the page's host and the local storage of its origin in a hosted tab; how many were set. A cookie
 * or an entry the browser refuses is not counted, a host that fails counts as none (the sign-in window's work is never lost
 * to an error: the caller reloads only when something was set). `page` is the address the tab shows now.
 */
export async function importHostedSignIn(
  host: Pick<RustSignInHostPort, "signInCookies" | "evaluate">,
  hostTabId: string,
  page: URL,
  cookies: readonly BrowserSignInCookie[],
  storage: BrowserSignInStorage | null,
  storageTimeoutMs: number,
): Promise<{ cookies: number; storage: number }> {
  const fitting = cookies.filter((cookie) => browserSignInCookieFitsHost(cookie.domain, page.hostname));
  const cookieCount =
    fitting.length === 0
      ? 0
      : await host.signInCookies(hostTabId, fitting).then(
          (result) => result.set,
          () => 0,
        );
  const storageCount =
    storage && storage.entries.length > 0 && storage.origin === page.origin
      ? await host.evaluate(hostTabId, signInStorageScript(storage), { timeoutMs: storageTimeoutMs }).then(
          (result) => (isNumber(result.value) ? result.value : 0),
          () => 0,
        )
      : 0;
  return { cookies: cookieCount, storage: storageCount };
}
