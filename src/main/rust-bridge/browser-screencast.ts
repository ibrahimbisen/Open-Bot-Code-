// One screencast per hosted tab, shared by every viewer (`CODEBOT_RUST_BROWSER_PAGES`, off by default).
//
// The Rust host runs at most one screencast per tab ("A screencast is already running for this tab."), but a hosted tab
// can have several viewers: the panel's live pane (browser-pane.ts), a remote team viewer and the picture-in-picture or
// preview views that go through `BrowserHost.startView` (the engine's `startScreencast`, see browser-rust-pages.ts).
// The hub counts them: the host cast starts with the first viewer, runs with the largest box any viewer asked for, is
// restarted when a viewer starts (so the newcomer gets a first frame even from a static page) and stops with the last one.
// The pane keeps reading `screencast.frame` host events itself; viewers of the engine get their frames from `subscribe`.
import type { BrowserHostEvent, RustBrowserHost } from "./browser";

export type ScreencastHostPort = Pick<RustBrowserHost, "screencastStart" | "screencastStop">;

export interface ScreencastBox {
  quality: number;
  maxWidth: number;
  maxHeight: number;
}

export interface ScreencastImage {
  image: Uint8Array;
  width: number;
  height: number;
}

interface Viewer {
  box: ScreencastBox;
  onFrame?: (frame: ScreencastImage) => void;
  onEnded?: (reason: string) => void;
}

interface TabCast {
  viewers: Map<string, Viewer>;
  running: boolean;
  chain: Promise<void>;
}

export class HostScreencastHub {
  readonly #host: ScreencastHostPort;
  readonly #tabs = new Map<string, TabCast>();
  #next = 0;

  constructor(host: ScreencastHostPort) {
    this.#host = host;
  }

  /** `screencastStart`/`screencastStop` for the pane, which counts as one viewer named "pane". */
  paneControl(): ScreencastHostPort {
    return {
      screencastStart: (tabId, options = {}) =>
        this.#start(tabId, "pane", {
          box: {
            quality: options.quality ?? 70,
            maxWidth: options.maxWidth ?? 1_280,
            maxHeight: options.maxHeight ?? 800,
          },
        }).then(() => ({ ok: true as const })),
      screencastStop: (tabId) => this.#stop(tabId, "pane").then(() => ({ ok: true as const })),
    };
  }

  /** A viewer that wants the frames (a remote viewer, a preview). Resolves to its stop function. */
  async subscribe(
    hostTabId: string,
    box: ScreencastBox,
    onFrame: (frame: ScreencastImage) => void,
    onEnded?: (reason: string) => void,
  ): Promise<() => Promise<void>> {
    this.#next += 1;
    const key = `viewer-${this.#next}`;
    await this.#start(hostTabId, key, { box, onFrame, ...(onEnded ? { onEnded } : {}) });
    return () => this.#stop(hostTabId, key);
  }

  /** Number of viewers of a host tab (tests). */
  viewers(hostTabId: string): number {
    return this.#tabs.get(hostTabId)?.viewers.size ?? 0;
  }

  handleHostEvent(event: BrowserHostEvent): void {
    if (event.kind === "screencast.frame") {
      const cast = this.#tabs.get(event.tabId);
      if (!cast?.running) return;
      let image: Uint8Array | undefined;
      for (const viewer of [...cast.viewers.values()]) {
        if (!viewer.onFrame) continue;
        image ??= new Uint8Array(Buffer.from(event.data, "base64"));
        viewer.onFrame({ image, width: event.width, height: event.height });
      }
    } else if (event.kind === "tab.closed" || event.kind === "tab.crashed") {
      const cast = this.#tabs.get(event.tabId);
      if (!cast) return;
      this.#tabs.delete(event.tabId);
      const reason = event.kind === "tab.crashed" ? "The page crashed." : "Browser tab was closed.";
      for (const viewer of cast.viewers.values()) viewer.onEnded?.(reason);
    }
  }

  #cast(hostTabId: string): TabCast {
    let cast = this.#tabs.get(hostTabId);
    if (!cast) {
      cast = { viewers: new Map(), running: false, chain: Promise.resolve() };
      this.#tabs.set(hostTabId, cast);
    }
    return cast;
  }

  #enqueue(cast: TabCast, run: () => Promise<void>): Promise<void> {
    const next = cast.chain.then(run, run);
    cast.chain = next.catch(() => undefined);
    return next;
  }

  #start(hostTabId: string, key: string, viewer: Viewer): Promise<void> {
    const cast = this.#cast(hostTabId);
    return this.#enqueue(cast, async () => {
      cast.viewers.set(key, viewer);
      try {
        if (cast.running) {
          cast.running = false;
          await this.#host.screencastStop(hostTabId);
        }
        cast.running = true;
        await this.#host.screencastStart(hostTabId, merged(cast));
      } catch (error) {
        cast.viewers.delete(key);
        cast.running = false;
        // The others that were running were stopped for the restart: start them again, best effort.
        if (cast.viewers.size > 0) {
          cast.running = true;
          await this.#host.screencastStart(hostTabId, merged(cast)).catch(() => {
            cast.running = false;
          });
        }
        throw error;
      }
    });
  }

  #stop(hostTabId: string, key: string): Promise<void> {
    const cast = this.#tabs.get(hostTabId);
    if (!cast) return Promise.resolve();
    return this.#enqueue(cast, async () => {
      if (!cast.viewers.delete(key)) return;
      if (cast.viewers.size > 0 || !cast.running) return;
      cast.running = false;
      await this.#host.screencastStop(hostTabId).catch(() => undefined);
    });
  }
}

function merged(cast: TabCast): ScreencastBox {
  let box: ScreencastBox = { quality: 1, maxWidth: 1, maxHeight: 1 };
  for (const viewer of cast.viewers.values()) {
    box = {
      quality: Math.max(box.quality, viewer.box.quality),
      maxWidth: Math.max(box.maxWidth, viewer.box.maxWidth),
      maxHeight: Math.max(box.maxHeight, viewer.box.maxHeight),
    };
  }
  return box;
}
