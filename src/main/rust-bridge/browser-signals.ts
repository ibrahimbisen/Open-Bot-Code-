// Starts the Rust browser host for the in-use tab signal (`CODEBOT_RUST_BROWSER`, off by default) and gives BrowserHost
// its `RustTabSignals`. Idle close and sleep of single tabs are NOT switched on in `launch`: the TypeScript BrowserHost
// still owns every tab's page, so the host only mirrors tab state (owner, limits, hold) until the page operations are
// routed.
//
// The agents' browser (manager decision 2026-12-09, settings below): an installed Brave, else Chrome, else Edge or
// Chromium, always with the app's own profile folder (never the person's). With none installed, the app keeps its own
// browser for that session and asks the person whether to download Chrome Headless Shell; nothing is downloaded
// without that. The browser starts with the first tab and closes after a few minutes without tabs (it starts again
// when needed), and a host or browser that dies is replaced.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { rustBrowserPagesEnabled } from "../../backend/browser-rust-pages";
import { type RustTabHostPort, RustTabSignals } from "../../backend/browser-rust-signals";
import { type BrowserLaunchParams, RustBrowserHost, rustBrowserEnabled } from "./browser";

let shared: RustBrowserHost | undefined;

/** The order of installed browsers (`CODEBOT_BROWSER_ORDER` changes it, e.g. `chrome,edge`). */
export const DEFAULT_BROWSER_ORDER = "brave,chrome,edge,chromium";
/** Minutes without tabs before the agents' browser closes (`CODEBOT_BROWSER_IDLE_MINUTES`; 0 = never). */
export const DEFAULT_BROWSER_IDLE_MINUTES = 5;
/** A "Not now" to the download question is kept this long; then the app asks again. */
const DECLINE_KEPT_MS = 30 * 24 * 60 * 60 * 1000;

export interface RustBrowserSignalsOptions {
  env?: NodeJS.ProcessEnv;
  /** Folder for the host's own Chrome profile (never the app's real profile, never the person's browser profile). */
  profile: string;
  languages?: readonly string[];
  systemVersion?: string;
  downloadDir?: string;
  /** Folder of the downloaded browser (default: `chrome-for-testing` next to `profile`, i.e. in the app data folder). */
  chromeRoot?: string;
  onError?: (what: string, error: unknown) => void;
  /**
   * Asks the person whether to download Chrome Headless Shell (no browser installed). Default: a message box in the
   * Electron app, and "no" elsewhere.
   */
  askBrowserDownload?: () => Promise<boolean>;
  /** Tests: a ready host. */
  host?: RustTabHostPort;
}

/**
 * Installed browsers (Brave, Chrome, Edge, Chromium) are used unless `CODEBOT_BROWSER_SYSTEM` is off, and by default
 * not when `CODEBOT_CHROME_ROOT` names a browser folder (tests and e2e: only the test browser there, never the person's).
 */
export function systemBrowsersAllowed(env: NodeJS.ProcessEnv): boolean {
  const value = env.CODEBOT_BROWSER_SYSTEM?.trim().toLowerCase();
  if (value === "0" || value === "false" || value === "off") return false;
  if (value === "1" || value === "true" || value === "on") return true;
  return !env.CODEBOT_CHROME_ROOT?.trim();
}

/** `CODEBOT_BROWSER_COOKIE_IMPORT=0` (or `false`, `off`): the agents' browser does not take the in-app browser's cookies. */
function electronCookieImportAllowed(env: NodeJS.ProcessEnv): boolean {
  const value = env.CODEBOT_BROWSER_COOKIE_IMPORT?.trim().toLowerCase();
  return !(value === "0" || value === "false" || value === "off");
}

/** `CODEBOT_CHROME_DOWNLOAD=0` (or `false`, `off`): never offer the download of Chrome Headless Shell. */
function downloadOfferAllowed(env: NodeJS.ProcessEnv): boolean {
  const value = env.CODEBOT_CHROME_DOWNLOAD?.trim().toLowerCase();
  return !(value === "0" || value === "false" || value === "off");
}

/** `CODEBOT_BROWSER_IDLE_MINUTES` in ms (default 5 minutes); undefined = the browser never closes for being idle. */
export function browserIdleCloseMs(env: NodeJS.ProcessEnv = process.env): number | undefined {
  const raw = env.CODEBOT_BROWSER_IDLE_MINUTES?.trim();
  const minutes = raw === undefined || raw === "" ? DEFAULT_BROWSER_IDLE_MINUTES : Number(raw);
  if (!Number.isFinite(minutes) || minutes < 0) return DEFAULT_BROWSER_IDLE_MINUTES * 60_000;
  return minutes === 0 ? undefined : Math.round(minutes * 60_000);
}

function rustBrowserChromeRoot(profile: string, chromeRoot: string | undefined, env: NodeJS.ProcessEnv): string {
  return env.CODEBOT_CHROME_ROOT?.trim() || chromeRoot || join(dirname(profile), "chrome-for-testing");
}

/**
 * The launch parameters, pure for tests: no idle close of single tabs, no sleep (see the header), identity from the
 * system. Which browser: `CODEBOT_CHROME_PATH` (a program) wins; else an installed browser in the order of
 * `CODEBOT_BROWSER_ORDER` (default Brave, Chrome, Edge, Chromium); else the one downloaded under `chromeRoot`
 * (`CODEBOT_CHROME_ROOT`, the option, or `chrome-for-testing` in the app data folder). Never a download (`download`
 * stays false: the app asks first, see `startRustBrowserSignals`). The browser starts with the first tab (`lazy`) and
 * closes after `CODEBOT_BROWSER_IDLE_MINUTES` without tabs.
 */
export function rustBrowserLaunchParams(
  options: Pick<RustBrowserSignalsOptions, "profile" | "languages" | "systemVersion" | "downloadDir" | "chromeRoot"> & {
    env?: NodeJS.ProcessEnv;
  },
): BrowserLaunchParams {
  const env = options.env ?? process.env;
  const chromePath = env.CODEBOT_CHROME_PATH?.trim();
  const idle = browserIdleCloseMs(env);
  return {
    profile: options.profile,
    headless: true,
    lazy: true,
    chromeRoot: rustBrowserChromeRoot(options.profile, options.chromeRoot, env),
    ...(chromePath ? { chromePath } : {}),
    systemChrome: systemBrowsersAllowed(env),
    browserOrder: env.CODEBOT_BROWSER_ORDER?.trim() || DEFAULT_BROWSER_ORDER,
    download: false,
    ...(idle === undefined ? {} : { browserIdleCloseMs: idle }),
    // The sign-ins of the in-app browser (`<userData>/Partitions`), once per profile; the profile is `<userData>/...`.
    ...(electronCookieImportAllowed(env) ? { importElectronCookies: dirname(options.profile) } : {}),
    // The HTTP sign-in of sites is answered by the app only where pages are shown by this browser (it costs a round trip per document).
    ...(rustBrowserPagesEnabled(env) ? { siteSignIn: true } : {}),
    ...(options.languages === undefined ? {} : { languages: [...options.languages] }),
    ...(options.systemVersion === undefined ? {} : { systemVersion: options.systemVersion }),
    ...(options.downloadDir === undefined ? {} : { downloadDir: options.downloadDir }),
  };
}

/** The question in the Electron app (English for now). Outside Electron (tests, tools) the answer is no. */
async function electronBrowserDownloadQuestion(): Promise<boolean> {
  if (!process.versions.electron) return false;
  const { dialog } = await import("electron");
  const { response } = await dialog.showMessageBox({
    type: "question",
    buttons: ["Download", "Not now"],
    defaultId: 0,
    cancelId: 1,
    title: "Browser for agents",
    message: "No browser for the agents was found.",
    detail:
      "Agents browse in their own browser, separate from yours. Install Brave, Google Chrome, Microsoft Edge or Chromium, or download Chrome Headless Shell now (about 100 MB, once).",
  });
  return response === 0;
}

/** When the person last said "Not now" (ms), from `file`; 0 when never. */
/** When the download was last declined; minus infinity when never (or the file is unreadable). */
function declinedAt(file: string): number {
  try {
    const found = /"declinedAt":\s*(\d+)/u.exec(readFileSync(file, "utf8"));
    return found?.[1] === undefined ? Number.NEGATIVE_INFINITY : Number(found[1]);
  } catch {
    return Number.NEGATIVE_INFINITY;
  }
}

/**
 * Asks (one question at a time) whether to download Chrome Headless Shell, then downloads it. True = a browser is there
 * now. A "Not now" is remembered in `file`, and the question waits `DECLINE_KEPT_MS` before it comes again.
 */
export function browserDownloadOffer(options: {
  host: Pick<RustBrowserHost, "downloadBrowser">;
  chromeRoot: string;
  file: string;
  env: NodeJS.ProcessEnv;
  ask: () => Promise<boolean>;
  onError: (what: string, error: unknown) => void;
  now?: () => number;
}): () => Promise<boolean> {
  const now = options.now ?? Date.now;
  let running: Promise<boolean> | null = null;
  const offer = async (): Promise<boolean> => {
    if (!downloadOfferAllowed(options.env)) return false;
    if (now() - declinedAt(options.file) < DECLINE_KEPT_MS) return false;
    if (!(await options.ask())) {
      try {
        mkdirSync(dirname(options.file), { recursive: true });
        writeFileSync(options.file, `${JSON.stringify({ declinedAt: now() })}\n`);
      } catch (error) {
        options.onError("downloadBrowser", error);
      }
      return false;
    }
    await options.host.downloadBrowser(options.chromeRoot);
    return true;
  };
  return () => {
    running ??= offer()
      .catch((error: unknown) => {
        options.onError("downloadBrowser", error);
        return false;
      })
      .finally(() => {
        running = null;
      });
    return running;
  };
}

/** Null when the flag is off, the host cannot start, or there is no browser yet (the download is offered meanwhile). */
export async function startRustBrowserSignals(options: RustBrowserSignalsOptions): Promise<RustTabSignals | null> {
  const env = options.env ?? process.env;
  if (!rustBrowserEnabled(env)) return null;
  const onError = options.onError ?? (() => {});
  if (options.host) return new RustTabSignals(options.host, onError);
  try {
    // A host that dies is replaced (the browser it started is ended), and the launch runs again on the new one.
    const host = new RustBrowserHost(undefined, { restart: true });
    shared = host;
    const launched = await host.launch(rustBrowserLaunchParams({ ...options, env }));
    const offer = browserDownloadOffer({
      host,
      chromeRoot: rustBrowserChromeRoot(options.profile, options.chromeRoot, env),
      file: join(dirname(options.profile), "browser-download-offer.json"),
      env,
      ask: options.askBrowserDownload ?? electronBrowserDownloadQuestion,
      onError,
    });
    host.onNoBrowser(offer);
    if (launched.lazy && launched.browser === null) {
      // No browser installed and none downloaded: this session keeps the app's own browser (as with the flag off), and
      // the question does not hold up the start. After a "Download" the next start uses the downloaded browser.
      shared = undefined;
      void offer().finally(() => host.close());
      return null;
    }
    // Nothing of the agents' browser stays in memory until it is used: the check above was the host's only work at
    // start. The first call that needs the host starts it again (`RustBrowserHost.park`), the browser comes with the first tab.
    if (launched.lazy) host.park();
    const signals = new RustTabSignals(host, onError);
    // The browser ended (crash, host restart; an idle close has no tabs): its tabs are gone. With the pages flag the
    // BrowserHost closes the hosted tabs itself (`rustHostEvent`), which needs the mapping first.
    if (!rustBrowserPagesEnabled(env))
      host.onEvent((event) => {
        if (event.kind === "exited") signals.detachAll();
      });
    return signals;
  } catch (error) {
    onError("launch", error);
    stopRustBrowserSignals();
    return null;
  }
}

export function stopRustBrowserSignals(): void {
  const host = shared;
  shared = undefined;
  host?.close();
}

/** The running host (after `startRustBrowserSignals`), for the page routing of `CODEBOT_RUST_BROWSER_PAGES`. */
export function rustBrowserHost(): RustBrowserHost | undefined {
  return shared;
}
