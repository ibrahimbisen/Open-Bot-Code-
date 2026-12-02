import type { LivePagePhase } from "@codebot/contracts/ipc";
import { createCodeBotLogger } from "@codebot/logging";
import { Cause, Effect, Exit, Fiber, Latch, Option, Result, Scope } from "effect";
import {
  decodeLiveText,
  encodeLiveApp,
  LIVE_STORAGE_MAX_BYTES,
  liveStorageSize,
  mergeLiveStorage,
  parseLiveApp,
  sameLiveStorage,
} from "./live-app-file";
import type {
  LiveAppPage,
  LiveAppSession,
  LiveFile,
  LivePagesDav,
  LivePagesError,
  LiveSessionStatus,
  LiveStorage,
} from "./live-page-types";
import { livePhaseOfFailure } from "./live-pages-dav";

const logger = createCodeBotLogger("live-pages");
const FLUSH_DUMP_MS = 1500;
const FLUSH_WAIT_MS = 5000;
const PAGE_ANSWER_MS = 5000;
const SYNC_ROUNDS = 5;
const MISSING_TICKS = 10;
const CRASH_WINDOW_MS = 60_000;
const MAX_CRASHES = 3;
const MAX_UI_STATE_BYTES = 2_000_000;

export interface LiveAppSessionOptions {
  dav: LivePagesDav;
  page: LiveAppPage;
  path: string;
  file: LiveFile;
  onStatus: (status: LiveSessionStatus) => void;
  pollMs?: number;
}

interface UnconfirmedSave {
  sent: LiveStorage;
  base: LiveStorage;
}

type Captured = { kind: "data"; storage: LiveStorage } | { kind: "none" } | { kind: "late" };

function isUiState(value: string): boolean {
  if (Buffer.byteLength(value, "utf8") >= MAX_UI_STATE_BYTES) return false;
  try {
    return value.trimStart().startsWith("{") && JSON.parse(value) !== null;
  } catch {
    return false;
  }
}

function withSave(base: LiveStorage, save: UnconfirmedSave): LiveStorage {
  return mergeLiveStorage(save.base, save.sent, base);
}

function withLandedSave(base: LiveStorage, save: UnconfirmedSave, remote: LiveStorage): LiveStorage {
  const remoteWithoutSave = mergeLiveStorage(withSave(base, save), remote, base);
  return mergeLiveStorage(remoteWithoutSave, base, remote);
}

class LiveAppSync implements LiveAppSession {
  readonly #options: LiveAppSessionOptions;
  readonly #scope = Scope.makeUnsafe();
  readonly #idle = Latch.makeUnsafe(true);
  #html = "";
  #etag: string;
  #server: LiveStorage = new Map();
  #base: LiveStorage;
  #page: LiveStorage;
  #unconfirmed: UnconfirmedSave[] = [];
  #canEdit = true;
  #busy = false;
  #syncs = 0;
  #pageGen = 0;
  #documents = 0;
  #reloading = false;
  #reloadPending = false;
  #codeChanged = false;
  #unreadable = false;
  #pageStale = false;
  #blockMissing = false;
  #oversize = false;
  #missing = 0;
  #crashes: number[] = [];
  #crashedOut = false;
  #gone = false;
  #shown: LiveSessionStatus | null = null;

  constructor(options: LiveAppSessionOptions) {
    this.#options = options;
    this.#etag = options.file.etag;
    const text = decodeLiveText(options.file.bytes);
    const contents = parseLiveApp(text);
    if (contents.kind === "app") this.#server = contents.storage;
    this.#unreadable = contents.kind === "unreadable";
    this.#html = contents.kind === "page" ? text : contents.html;
    this.#base = this.#server;
    this.#page = this.#server;
  }

  readonly start = Effect.fn("LiveApp.start")(function* (this: LiveAppSync) {
    this.#load(this.#server);
    this.#status("loading");
    const poll = Effect.forever(
      Effect.andThen(this.#guarded(this.#tick()), Effect.sleep(this.#options.pollMs ?? 1000)),
    );
    yield* Effect.forkIn(poll, this.#scope);
  }).bind(this);

  readonly flush = Effect.fn("LiveApp.flush")(function* (this: LiveAppSync) {
    if (this.#gone || this.#unreadable) return;
    yield* this.#capture(FLUSH_DUMP_MS);
    yield* this.#whenIdle();
    if (this.#gone || !this.#canEdit || this.#unreadable || this.#busy || !this.#unsaved()) return;
    yield* this.#sync(false);
    yield* this.#whenIdle();
  }).bind(this);

  readonly reload = Effect.fn("LiveApp.reload")(function* (this: LiveAppSync) {
    yield* this.flush();
    if (this.#gone) return;
    if (this.#pageStale || (!this.#busy && sameLiveStorage(this.#page, this.#server))) this.#load(this.#server);
    else this.#load(this.#page, { keepBase: true });
    this.#idleStatus();
  }).bind(this);

  readonly dispose = Effect.fn("LiveApp.dispose")(function* (this: LiveAppSync) {
    this.#gone = true;
    yield* Scope.close(this.#scope, Exit.void);
  }).bind(this);

  storageChanged(storage: LiveStorage): void {
    if (this.#gone || this.#pageStale) return;
    if (!this.#accept(storage)) {
      this.#status("too-large");
      return;
    }
    if (this.#canEdit && !this.#unreadable && this.#unsaved()) this.#run(this.#sync(false));
  }

  pageIdle(): void {
    this.#run(this.#reloadIfIdle());
  }

  pageReloadRequested(): void {
    this.#run(
      Effect.gen({ self: this }, function* () {
        yield* this.#capture(PAGE_ANSWER_MS);
        if (!this.#gone) this.#load(this.#page, { keepBase: true });
      }),
    );
  }

  pageCrashed(): void {
    if (this.#gone) return;
    const now = Date.now();
    this.#crashes = [...this.#crashes.filter((at) => now - at < CRASH_WINDOW_MS), now];
    if (this.#crashes.length > MAX_CRASHES) {
      this.#crashedOut = true;
      this.#status("crashed");
      return;
    }
    this.#load(this.#page, { keepBase: true });
  }

  #unsaved(): boolean {
    return this.#blockMissing || !sameLiveStorage(this.#page, this.#server);
  }

  #status(phase: LivePagePhase): void {
    const next: LiveSessionStatus = {
      phase: this.#crashedOut ? "crashed" : phase,
      canEdit: this.#canEdit && !this.#unreadable,
    };
    if (this.#gone || (this.#shown?.phase === next.phase && this.#shown.canEdit === next.canEdit)) return;
    this.#shown = next;
    this.#options.onStatus(next);
  }

  #idleStatus(ok: "live" | "saved" = "live"): void {
    if (this.#unreadable) this.#status("unreadable");
    else if (!this.#canEdit) this.#status("read-only");
    else this.#status(this.#oversize ? "too-large" : ok);
  }

  #failureStatus({ reason }: LivePagesError): void {
    this.#status(livePhaseOfFailure(reason, this.#canEdit && !this.#unreadable && this.#unsaved()));
  }

  #accept(storage: LiveStorage): boolean {
    this.#oversize = liveStorageSize(storage) > LIVE_STORAGE_MAX_BYTES;
    if (this.#oversize) return false;
    this.#page = storage;
    return true;
  }

  #load(data: LiveStorage, options: { restore?: string; keepBase?: boolean } = {}): void {
    const keepBase = options.keepBase ?? false;
    if (!keepBase) {
      this.#base = data;
      this.#pageGen += 1;
    }
    this.#documents += 1;
    this.#page = data;
    this.#oversize = false;
    this.#pageStale = this.#unreadable;
    this.#codeChanged = false;
    this.#reloadPending =
      keepBase && !this.#unreadable && !sameLiveStorage(mergeLiveStorage(this.#base, data, this.#server), data);
    this.#options.page.load({ html: this.#html, storage: data, restore: options.restore ?? null });
  }

  #capture(waitMs: number): Effect.Effect<Captured> {
    return Effect.gen({ self: this }, function* () {
      if (this.#pageStale || this.#gone) return { kind: "none" } as const;
      const fiber = yield* Effect.forkIn(this.#takePage(), this.#scope);
      const taken = yield* Effect.timeoutOption(Fiber.await(fiber), waitMs);
      if (Option.isNone(taken)) return { kind: "late" } as const;
      return Exit.isSuccess(taken.value) ? taken.value.value : ({ kind: "none" } as const);
    });
  }

  #takePage(): Effect.Effect<Captured> {
    return Effect.gen({ self: this }, function* () {
      for (;;) {
        const document = this.#documents;
        const storage = yield* this.#options.page.dump();
        if (this.#pageStale) return { kind: "none" } as const;
        if (document !== this.#documents) continue;
        if (storage === null || !this.#accept(storage)) return { kind: "none" } as const;
        return { kind: "data", storage } as const;
      }
    });
  }

  #asked<A>(question: Effect.Effect<A>): Effect.Effect<Option.Option<A>> {
    return Effect.timeoutOption(question, PAGE_ANSWER_MS);
  }

  #reloadIfIdle(): Effect.Effect<void> {
    return Effect.suspend(() => {
      if (!this.#reloadPending || this.#gone || this.#reloading || this.#busy || this.#unreadable) return Effect.void;
      this.#reloading = true;
      return Effect.ensuring(
        this.#bringUpdate(),
        Effect.sync(() => {
          this.#reloading = false;
        }),
      );
    });
  }

  #bringUpdate(): Effect.Effect<void> {
    return Effect.gen({ self: this }, function* () {
      const round = this.#syncs;
      const document = this.#documents;
      const moved = () =>
        this.#busy || this.#syncs !== round || this.#gone || this.#unreadable || this.#documents !== document;
      const editing = yield* this.#asked(this.#options.page.editing());
      if (this.#documents !== document || this.#gone) return;
      if (Option.getOrElse(editing, () => true)) {
        this.#status("update-waiting");
        return;
      }
      const fresh = yield* this.#capture(PAGE_ANSWER_MS);
      if (fresh.kind === "late" || !this.#reloadPending || moved()) return;
      if (this.#canEdit) {
        if (this.#oversize) {
          this.#status("too-large");
          return;
        }
        if (!sameLiveStorage(mergeLiveStorage(this.#base, this.#page, this.#server), this.#server)) return;
        if (!this.#codeChanged && sameLiveStorage(this.#page, this.#server)) {
          this.#base = this.#page;
          this.#reloadPending = false;
          return;
        }
      } else if (
        !this.#codeChanged &&
        (sameLiveStorage(this.#base, this.#server) || sameLiveStorage(this.#page, this.#server))
      ) {
        this.#base = this.#server;
        this.#reloadPending = false;
        return;
      }
      const next = this.#server;
      const previous = this.#page;
      if (!this.#codeChanged && fresh.kind === "data") {
        const answer = yield* this.#asked(this.#options.page.tryLive(next, previous));
        if (this.#documents !== document || this.#gone || Option.isNone(answer)) return;
        if (answer.value === "live") {
          this.#base = next;
          this.#page = next;
          this.#pageGen += 1;
          this.#documents += 1;
          this.#reloadPending = !sameLiveStorage(next, this.#server);
          this.#idleStatus();
          return;
        }
        if (answer.value === "changed" && this.#canEdit) {
          const edited = yield* this.#capture(PAGE_ANSWER_MS);
          if (edited.kind === "late" || this.#documents !== document) return;
          if (edited.kind === "data" && !sameLiveStorage(edited.storage, previous)) return;
        }
      }
      const answer = yield* this.#asked(this.#options.page.uiState());
      if (Option.isNone(answer) || this.#documents !== document) return;
      const restore = answer.value !== null && isUiState(answer.value) ? answer.value : undefined;
      if (this.#canEdit) {
        const last = yield* this.#capture(PAGE_ANSWER_MS);
        if (last.kind === "late" || this.#oversize) return;
        if (last.kind === "data" && !sameLiveStorage(last.storage, previous)) return;
      }
      if (moved()) return;
      this.#load(next, restore === undefined ? {} : { restore });
      this.#idleStatus();
    });
  }

  #tick(): Effect.Effect<void> {
    return Effect.gen({ self: this }, function* () {
      if (this.#busy || this.#gone) return;
      if (this.#missing > 0) {
        this.#missing += 1;
        if (this.#missing % MISSING_TICKS !== 1) return;
      }
      if (this.#reloadPending) yield* Effect.forkIn(this.#guarded(this.#reloadIfIdle()), this.#scope);
      const head = yield* Effect.result(this.#options.dav.head(this.#options.path));
      if (this.#gone) return;
      if (Result.isFailure(head)) {
        if (head.failure.reason === "not-found") this.#missing = Math.max(this.#missing, 1);
        this.#failureStatus(head.failure);
        return;
      }
      this.#missing = 0;
      this.#canEdit = head.success.canEdit;
      if (head.success.etag !== this.#etag) yield* this.#sync(true);
      else if (this.#canEdit && !this.#unreadable && this.#unsaved()) yield* this.#sync(false);
      else if (!this.#reloadPending && !this.#busy) this.#idleStatus();
    });
  }

  #sync(fetch: boolean): Effect.Effect<void> {
    return Effect.suspend(() => {
      if (this.#busy || this.#gone) return Effect.void;
      this.#busy = true;
      this.#idle.closeUnsafe();
      return Effect.ensuring(
        this.#rounds(fetch),
        Effect.sync(() => {
          this.#busy = false;
          this.#idle.openUnsafe();
          if (this.#reloadPending) this.#run(this.#reloadIfIdle());
        }),
      );
    });
  }

  #rounds(initialFetch: boolean): Effect.Effect<void> {
    return Effect.gen({ self: this }, function* () {
      let fetch = initialFetch;
      for (let round = 0; round < SYNC_ROUNDS && !this.#gone; round++) {
        const outcome = yield* Effect.result(this.#round(fetch));
        if (Result.isSuccess(outcome)) return;
        const error = outcome.failure;
        fetch = error.reason === "precondition";
        if (fetch) continue;
        if (error.reason === "forbidden") this.#canEdit = false;
        if (error.reason === "not-found") this.#missing = Math.max(this.#missing, 1);
        this.#failureStatus(error);
        return;
      }
    });
  }

  #round(fetch: boolean): Effect.Effect<void, LivePagesError> {
    return Effect.gen({ self: this }, function* () {
      if (fetch) {
        this.#syncs += 1;
        this.#take(yield* this.#options.dav.get(this.#options.path));
      }
      if (this.#unreadable) {
        this.#idleStatus();
        return;
      }
      const target = mergeLiveStorage(this.#base, this.#page, this.#server);
      if (this.#canEdit && (this.#blockMissing || !sameLiveStorage(target, this.#server))) {
        if (liveStorageSize(target) > LIVE_STORAGE_MAX_BYTES) {
          this.#status("too-large");
          return;
        }
        this.#syncs += 1;
        this.#status("saving");
        const save = { sent: this.#page, base: this.#base };
        const pageGen = this.#pageGen;
        this.#unconfirmed.push(save);
        this.#etag = yield* this.#options.dav.put(
          this.#options.path,
          encodeLiveApp(this.#html, target),
          this.#etag === "" ? null : this.#etag,
        );
        this.#missing = 0;
        this.#unconfirmed = [];
        this.#blockMissing = false;
        this.#server = target;
        this.#base = pageGen === this.#pageGen ? save.sent : withSave(this.#base, save);
      }
      if (sameLiveStorage(this.#page, this.#server)) {
        this.#base = this.#page;
        if (!this.#codeChanged) this.#reloadPending = false;
      } else if (!sameLiveStorage(mergeLiveStorage(this.#base, this.#page, this.#server), this.#page)) {
        this.#reloadPending = true;
      }
      if (this.#reloadPending) this.#status("updating");
      else this.#idleStatus("saved");
    });
  }

  #take(file: LiveFile): void {
    const text = decodeLiveText(file.bytes);
    const contents = parseLiveApp(text);
    const oldHtml = this.#html;
    const wasUnreadable = this.#unreadable;
    this.#etag = file.etag;
    this.#missing = 0;
    this.#html = contents.kind === "page" ? text : contents.html;
    this.#unreadable = contents.kind === "unreadable";
    this.#blockMissing = contents.kind === "page";
    if (contents.kind === "unreadable") {
      this.#pageStale = true;
      this.#reloadPending = false;
      return;
    }
    if (contents.kind === "app") {
      this.#server = contents.storage;
      for (const save of this.#unconfirmed) this.#base = withLandedSave(this.#base, save, this.#server);
    }
    this.#unconfirmed = [];
    if (wasUnreadable || this.#html !== oldHtml) {
      this.#reloadPending = true;
      this.#codeChanged = true;
    }
  }

  #whenIdle(): Effect.Effect<void> {
    return Effect.gen({ self: this }, function* () {
      while (this.#busy) yield* this.#idle.await;
    }).pipe(Effect.timeoutOption(FLUSH_WAIT_MS), Effect.asVoid);
  }

  #guarded(operation: Effect.Effect<void>): Effect.Effect<void> {
    return Effect.catchCause(operation, (cause) =>
      Cause.hasInterruptsOnly(cause)
        ? Effect.failCause(cause)
        : Effect.sync(() => logger.warn("A live page step failed.")),
    );
  }

  #run(operation: Effect.Effect<void>): void {
    if (this.#gone) return;
    Effect.runFork(Effect.forkIn(this.#guarded(operation), this.#scope));
  }
}

export function createLiveAppSession(options: LiveAppSessionOptions): LiveAppSession {
  return new LiveAppSync(options);
}
