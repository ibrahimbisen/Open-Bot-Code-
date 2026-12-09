// Downloads of tabs whose page lives in the Rust browser host (`CODEBOT_RUST_BROWSER_PAGES`, off by default).
//
// The Electron path reports a download through `will-download` (BrowserHost: a note per download for the agent, a
// diagnostics entry, the shared limit of active downloads, files in the downloads folder). The host reports the same
// life cycle with `download` events (started `inProgress`, then `completed` or `canceled`). This tracker turns those
// events into calls on the SAME reporter BrowserHost uses for Electron downloads, so notes, diagnostics and counters are
// the same entries. The tracker only knows guids; BrowserHost supplies the reporter for a tab.
import { basename, join } from "node:path";
import type { BrowserHostEvent } from "./browser";

export type HostDownloadEvent = Extract<BrowserHostEvent, { kind: "download" }>;

/** What BrowserHost does with one download of a tab (the closures of its `will-download` handler). */
export interface DownloadReporter {
  /** Create the note of this download, or update its text. */
  note(text: string): void;
  /** The download did not finish (limit, failure): diagnostics entry plus note. */
  stopped(message: string): void;
  /** The download finished: diagnostics entry plus note (`Download complete: saved at ...`). */
  completed(path: string, bytes: number): void;
  /** Number of downloads in progress changed by this much (shared with the Electron downloads). */
  active(delta: 1 | -1): void;
  /** Downloads in progress now, hosted and Electron together (the 4-active limit counts all of them). */
  activeCount(): number;
}

/** The download limits of the browser (TS `MAX_ACTIVE_DOWNLOADS`, `MAX_DOWNLOAD_BYTES` and their texts). */
export interface DownloadLimits {
  maxActive: number;
  maxBytes: number;
  /** The note when a file is larger than `maxBytes`. */
  tooLarge: string;
}

export interface HostedDownloadsOptions {
  /** The reporter for the tab that started a download; undefined = the download belongs to no known tab (ignored). */
  reporter(event: HostDownloadEvent): DownloadReporter | "refuse" | undefined;
  /** Stop a download in the host (the file is dropped). */
  cancel?(guid: string): Promise<unknown>;
  limits?: DownloadLimits;
  /** A failed cancel (the download keeps running; logged by the caller). */
  onCancelError?(error: unknown): void;
  /** Where the host saves (the downloads folder it was launched with); only used to name the file when the host sent no path. */
  directory?: string;
}

interface Entry {
  reporter: DownloadReporter;
  path: string | null;
  done: boolean;
}

/** One entry per guid. Safe against repeated and out-of-order events (a finished download never reports again). */
export class HostedDownloads {
  readonly #options: HostedDownloadsOptions;
  readonly #entries = new Map<string, Entry>();
  /** Downloads this tracker canceled before they were reported: later events of the same guid are ignored. */
  readonly #refused = new Set<string>();

  constructor(options: HostedDownloadsOptions) {
    this.#options = options;
  }

  get inProgress() {
    let count = 0;
    for (const entry of this.#entries.values()) if (!entry.done) count += 1;
    return count;
  }

  #refuse(guid: string): void {
    this.#refused.add(guid);
    this.#cancel(guid);
  }

  #cancel(guid: string): void {
    this.#options.cancel?.(guid).catch((error: unknown) => this.#options.onCancelError?.(error));
  }

  handle(event: HostDownloadEvent): void {
    if (this.#refused.has(event.guid)) {
      if (event.state !== "inProgress") this.#refused.delete(event.guid);
      return;
    }
    let entry = this.#entries.get(event.guid);
    if (!entry) {
      if (event.state !== "inProgress") return;
      const reporter = this.#options.reporter(event);
      if (reporter === "refuse") {
        // A secure input is running in the tab: the download is dropped without a note (TS `will-download` with `tab.secret`).
        this.#refuse(event.guid);
        return;
      }
      if (!reporter) return;
      const { limits } = this.#options;
      if (limits && reporter.activeCount() >= limits.maxActive) {
        this.#refuse(event.guid);
        reporter.stopped(
          `Download refused: ${limits.maxActive} downloads are already in progress. No file was saved. Try again when one is done.`,
        );
        return;
      }
      if (limits && event.total > limits.maxBytes) {
        this.#refuse(event.guid);
        reporter.stopped(limits.tooLarge);
        return;
      }
      const name = safeName(event.filename) || `download-${Date.now()}`;
      const path = this.#options.directory ? join(this.#options.directory, name) : null;
      entry = { reporter, path, done: false };
      this.#entries.set(event.guid, entry);
      reporter.active(1);
      reporter.note(
        path
          ? `started. The file saves at ${path}. A later browser tool result says when it is complete.`
          : "started. A later browser tool result says when it is complete.",
      );
      return;
    }
    if (entry.done) return;
    const { limits } = this.#options;
    if (limits && event.state === "inProgress" && (event.received > limits.maxBytes || event.total > limits.maxBytes)) {
      // The size was not known at the start (Chrome reports it with the first progress): stop the file once it passes the limit.
      entry.done = true;
      entry.reporter.active(-1);
      this.#cancel(event.guid);
      entry.reporter.stopped(limits.tooLarge);
      return;
    }
    if (event.state === "completed") {
      entry.done = true;
      entry.reporter.active(-1);
      const path = event.path ?? entry.path ?? "";
      entry.reporter.completed(path, Math.max(0, Math.round(event.received)));
    } else if (event.state === "canceled") {
      entry.done = true;
      entry.reporter.active(-1);
      entry.reporter.stopped("Download failed before the file was complete. Try again.");
    }
    if (entry.done && this.#entries.size > 200) {
      for (const [guid, old] of this.#entries) {
        if (old.done) this.#entries.delete(guid);
        if (this.#entries.size <= 100) break;
      }
    }
  }
}

function safeName(name: string): string {
  return basename(name).replace(/[^a-zA-Z0-9._ -]/g, "_");
}
