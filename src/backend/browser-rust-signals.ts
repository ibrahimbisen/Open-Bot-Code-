// Pushes what only the TypeScript BrowserHost knows (tab in use, control sessions, flags, memory) to the Rust browser host
// (`CODEBOT_RUST_BROWSER`). Without this the host's own sweeps could close or sleep a tab an agent is using.
// Every method does nothing for a tab the host does not know, and `hold`/`flags`/`control`/`memory` only call the host
// when the value changed. With the flag off BrowserHost gets no instance, so no host call happens.
import type { BrowserOpenTabOptions, BrowserTabFlags, RustBrowserHost } from "../main/rust-bridge/browser";

export type RustTabHostPort = Pick<
  RustBrowserHost,
  | "openTab"
  | "closeTab"
  | "challengeTakeover"
  | "tabsHold"
  | "tabsControl"
  | "tabsTouch"
  | "tabsFlags"
  | "tabsMemory"
  | "tabsRelease"
  | "tabsShare"
  | "tabsApplyLimit"
>;

export interface RustHoldParts {
  viewShown: boolean;
  busy: boolean;
  httpSignIn: boolean;
  takeoverSignIn: boolean;
  teachRecording: boolean;
}

/** TS `#tabHeld` without the control sessions part (they are pushed on their own). */
export function rustTabHeld(parts: RustHoldParts): boolean {
  return parts.viewShown || parts.busy || parts.httpSignIn || parts.takeoverSignIn || parts.teachRecording;
}

export interface RustControlSession {
  tabId: string | null;
  threadId: string;
}

export class RustTabSignals {
  readonly #host: RustTabHostPort;
  readonly #onError: (what: string, error: unknown) => void;
  /** TypeScript tab id to host tab id. */
  readonly #hostIds = new Map<string, string>();
  readonly #held = new Map<string, boolean>();
  readonly #flags = new Map<string, string>();
  #control: string | null = null;
  #memoryLow: boolean | null = null;

  constructor(host: RustTabHostPort, onError: (what: string, error: unknown) => void = () => {}) {
    this.#host = host;
    this.#onError = onError;
  }

  /** The host opened a tab for this TypeScript tab: later pushes go there. Last pushed values start empty. */
  attach(tabId: string, hostTabId: string): void {
    this.#hostIds.set(tabId, hostTabId);
    this.#held.delete(tabId);
    this.#flags.delete(tabId);
  }

  detach(tabId: string): void {
    this.#hostIds.delete(tabId);
    this.#held.delete(tabId);
    this.#flags.delete(tabId);
  }

  /** The host's browser ended (crash, host restart): none of its tabs exist any more, so nothing is pushed to them. */
  detachAll(): void {
    this.#hostIds.clear();
    this.#held.clear();
    this.#flags.clear();
    this.forgetPushed();
  }

  /** The host may have lost its own state (a replaced host process): the next control and memory values are sent again. */
  forgetPushed(): void {
    this.#control = null;
    this.#memoryLow = null;
  }

  hostTabId(tabId: string): string | undefined {
    return this.#hostIds.get(tabId);
  }

  /** The TypeScript tab that owns a host tab (events of the host carry host ids). */
  tabIdOf(hostTabId: string): string | undefined {
    for (const [tabId, hostId] of this.#hostIds) if (hostId === hostTabId) return tabId;
    return undefined;
  }

  attached(tabId: string): boolean {
    return this.#hostIds.has(tabId);
  }

  /** `held` = view shown, tab busy, sign-in, take-over sign-in or teach recording (TS `#tabHeld` without the control part). */
  hold(tabId: string, held: boolean): void {
    const hostId = this.#hostIds.get(tabId);
    if (hostId === undefined || this.#held.get(tabId) === held) return;
    this.#held.set(tabId, held);
    this.#send("tabsHold", this.#host.tabsHold(hostId, held), () => {
      if (this.#held.get(tabId) === held) this.#held.delete(tabId);
    });
  }

  /** The last value pushed with `hold`, for tests and logging. */
  lastHeld(tabId: string): boolean | undefined {
    return this.#held.get(tabId);
  }

  touch(tabId: string): void {
    const hostId = this.#hostIds.get(tabId);
    if (hostId !== undefined) this.#send("tabsTouch", this.#host.tabsTouch(hostId));
  }

  share(tabId: string, threadId: string): void {
    const hostId = this.#hostIds.get(tabId);
    if (hostId !== undefined) this.#send("tabsShare", this.#host.tabsShare(hostId, threadId));
  }

  flags(tabId: string, flags: Omit<BrowserTabFlags, "held">): void {
    const hostId = this.#hostIds.get(tabId);
    if (hostId === undefined) return;
    const key = JSON.stringify([flags.sharedContext, flags.uploads, flags.secret, flags.takeover, flags.userControl]);
    if (this.#flags.get(tabId) === key) return;
    this.#flags.set(tabId, key);
    this.#send("tabsFlags", this.#host.tabsFlags(hostId, flags), () => {
      if (this.#flags.get(tabId) === key) this.#flags.delete(tabId);
    });
  }

  control(sessions: readonly RustControlSession[], runningThreadIds: Iterable<string>): void {
    const mapped = sessions.map((session) => ({
      tabId: session.tabId === null ? null : (this.#hostIds.get(session.tabId) ?? session.tabId),
      threadId: session.threadId,
    }));
    const running = [...new Set(runningThreadIds)].sort();
    const key = JSON.stringify([mapped, running]);
    if (this.#control === key) return;
    this.#control = key;
    this.#send("tabsControl", this.#host.tabsControl(mapped, running), () => {
      if (this.#control === key) this.#control = null;
    });
  }

  memory(low: boolean): void {
    if (this.#memoryLow === low) return;
    this.#memoryLow = low;
    this.#send("tabsMemory", this.#host.tabsMemory(low), () => {
      if (this.#memoryLow === low) this.#memoryLow = null;
    });
  }

  release(runningThreadIds: Iterable<string>): void {
    this.#send("tabsRelease", this.#host.tabsRelease([...new Set(runningThreadIds)].sort()));
  }

  /** The user changed the agent tab limit. Tabs the host closed for it stop receiving pushes. */
  applyLimit(limit: number): void {
    this.#send(
      "tabsApplyLimit",
      this.#host.tabsApplyLimit(limit).then(({ closed }) => {
        for (const hostId of closed) {
          for (const [tabId, id] of this.#hostIds) if (id === hostId) this.detach(tabId);
        }
      }),
    );
  }

  /** Reserve a host tab with its owner and the limits (the page itself stays `about:blank`). Rejects with the host's text. */
  async open(options: BrowserOpenTabOptions): Promise<string> {
    const { tabId } = await this.#host.openTab("about:blank", options);
    return tabId;
  }

  /** The TypeScript tab is gone: close its host tab and stop pushing. */
  close(tabId: string): void {
    const hostId = this.#hostIds.get(tabId);
    if (hostId === undefined) return;
    this.detach(tabId);
    this.#send("closeTab", this.#host.closeTab(hostId));
  }

  /** Close a host tab that has no app tab (a popup the app refused). */
  closeHost(hostTabId: string): void {
    this.#send("closeTab", this.#host.closeTab(hostTabId));
  }

  /** The user finished a take-over: a check that is still there afterwards is a block. */
  challengeTakeover(tabId: string): void {
    const hostId = this.#hostIds.get(tabId);
    if (hostId !== undefined) this.#send("challengeTakeover", this.#host.challengeTakeover(hostId));
  }

  #send(what: string, call: Promise<unknown>, undo?: () => void): void {
    call.catch((error: unknown) => {
      undo?.();
      this.#onError(what, error);
    });
  }
}

/** A Set that tells its owner when it changed, so no add/delete call site can forget to push the in-use signal. */
export class NotifySet<T> extends Set<T> {
  readonly #changed: () => void;
  constructor(changed: () => void) {
    super();
    this.#changed = changed;
  }
  override add(value: T): this {
    const had = this.has(value);
    super.add(value);
    if (!had) this.#changed();
    return this;
  }
  override delete(value: T): boolean {
    const removed = super.delete(value);
    if (removed) this.#changed();
    return removed;
  }
  override clear(): void {
    const had = this.size > 0;
    super.clear();
    if (had) this.#changed();
  }
}

/** A Map that tells its owner when it changed (see NotifySet). */
export class NotifyMap<K, V> extends Map<K, V> {
  readonly #changed: () => void;
  constructor(changed: () => void) {
    super();
    this.#changed = changed;
  }
  override set(key: K, value: V): this {
    super.set(key, value);
    this.#changed();
    return this;
  }
  override delete(key: K): boolean {
    const removed = super.delete(key);
    if (removed) this.#changed();
    return removed;
  }
  override clear(): void {
    const had = this.size > 0;
    super.clear();
    if (had) this.#changed();
  }
}

/** A thread started or stopped running: the event that says so, or null for every other event (a continuing turn still runs). */
export function turnRunningChange(event: {
  type: string;
  threadId?: string;
  continues?: true;
}): { threadId: string; running: boolean } | null {
  if (typeof event.threadId !== "string") return null;
  if (event.type === "turn-started") return { threadId: event.threadId, running: true };
  if (event.type === "turn-completed" && event.continues !== true) return { threadId: event.threadId, running: false };
  return null;
}
