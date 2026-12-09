// Starts the Rust browser host for the in-use tab signal (`CODEBOT_RUST_BROWSER`, off by default) and gives BrowserHost
// its `RustTabSignals`. Idle close and sleep are NOT switched on in `launch`: the TypeScript BrowserHost still owns every
// tab's page, so the host only mirrors tab state (owner, limits, hold) until the page operations are routed.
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
  onError?: (what: string, error: unknown) => void;
  /** Tests: a ready host. */
  host?: RustTabHostPort;
}

/** The launch parameters, pure for tests: no idle close, no sleep (see the header), identity from the system. */
export function rustBrowserLaunchParams(
  options: Pick<RustBrowserSignalsOptions, "profile" | "languages" | "systemVersion" | "downloadDir">,
): BrowserLaunchParams {
  return {
    profile: options.profile,
    headless: true,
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
    await shared.launch(rustBrowserLaunchParams(options));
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
