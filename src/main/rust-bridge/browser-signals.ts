// Starts the Rust browser host for the in-use tab signal (`CODEBOT_RUST_BROWSER`, off by default) and gives BrowserHost
// its `RustTabSignals`. Idle close and sleep are NOT switched on in `launch`: the TypeScript BrowserHost still owns every
// tab's page, so the host only mirrors tab state (owner, limits, hold) until the page operations are routed.
import { dirname, join } from "node:path";
import { rustBrowserPagesEnabled } from "../../backend/browser-rust-pages";
import { type RustTabHostPort, RustTabSignals } from "../../backend/browser-rust-signals";
import { type BrowserLaunchParams, RustBrowserHost, rustBrowserEnabled } from "./browser";

let shared: RustBrowserHost | undefined;

export interface RustBrowserSignalsOptions {
  env?: NodeJS.ProcessEnv;
  /** Folder for the host's own Chrome profile (never the app's real profile). */
  profile: string;
  languages?: readonly string[];
  systemVersion?: string;
  downloadDir?: string;
  /** Folder of the pinned Chrome for Testing (default: `chrome-for-testing` next to `profile`, i.e. in the app data folder). */
  chromeRoot?: string;
  onError?: (what: string, error: unknown) => void;
  /** Tests: a ready host. */
  host?: RustTabHostPort;
}

/** `CODEBOT_CHROME_DOWNLOAD=0` (or `false`, `off`) stops the host from downloading Chrome for Testing when no browser is found. */
function chromeDownloadAllowed(env: NodeJS.ProcessEnv): boolean {
  const value = env.CODEBOT_CHROME_DOWNLOAD?.trim().toLowerCase();
  return !(value === "0" || value === "false" || value === "off");
}

/**
 * The launch parameters, pure for tests: no idle close, no sleep (see the header), identity from the system.
 * Which browser: `CODEBOT_CHROME_PATH` (a program) wins; else the pinned Chrome for Testing under `chromeRoot`
 * (`CODEBOT_CHROME_ROOT`, the option, or `chrome-for-testing` in the app data folder: the host's own default is the same
 * folder); else an installed Chrome, Chromium or Edge (`systemChrome`, also the only way on Linux arm64 and macOS x64,
 * which have no pinned build); else the host downloads the pinned one (`download`, SHA-256 checked) unless
 * `CODEBOT_CHROME_DOWNLOAD=0`.
 */
export function rustBrowserLaunchParams(
  options: Pick<RustBrowserSignalsOptions, "profile" | "languages" | "systemVersion" | "downloadDir" | "chromeRoot"> & {
    env?: NodeJS.ProcessEnv;
  },
): BrowserLaunchParams {
  const env = options.env ?? process.env;
  const chromePath = env.CODEBOT_CHROME_PATH?.trim();
  return {
    profile: options.profile,
    headless: true,
    chromeRoot:
      env.CODEBOT_CHROME_ROOT?.trim() || options.chromeRoot || join(dirname(options.profile), "chrome-for-testing"),
    ...(chromePath ? { chromePath } : {}),
    systemChrome: true,
    download: chromeDownloadAllowed(env),
    // The HTTP sign-in of sites is answered by the app only where pages are shown by this browser (it costs a round trip per document).
    ...(rustBrowserPagesEnabled(env) ? { siteSignIn: true } : {}),
    ...(options.languages === undefined ? {} : { languages: [...options.languages] }),
    ...(options.systemVersion === undefined ? {} : { systemVersion: options.systemVersion }),
    ...(options.downloadDir === undefined ? {} : { downloadDir: options.downloadDir }),
  };
}

/** Null when the flag is off or the host cannot start (the app then runs as before). */
export async function startRustBrowserSignals(options: RustBrowserSignalsOptions): Promise<RustTabSignals | null> {
  const env = options.env ?? process.env;
  if (!rustBrowserEnabled(env)) return null;
  const onError = options.onError ?? (() => {});
  if (options.host) return new RustTabSignals(options.host, onError);
  try {
    shared ??= new RustBrowserHost();
    await shared.launch(rustBrowserLaunchParams({ ...options, env }));
    return new RustTabSignals(shared, onError);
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
