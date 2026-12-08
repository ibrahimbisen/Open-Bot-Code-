import type { LivePagePhase } from "@codebot/contracts/ipc";
import { createCodeBotLogger } from "@codebot/logging";
import { Cause, Effect, Exit, Latch, Option, Result, Scope } from "effect";
import { decodeLiveText, isLiveDoc } from "./live-app-file";
import type {
  LiveDocPage,
  LiveDocSession,
  LiveFile,
  LivePagesDav,
  LivePagesError,
  LiveSessionStatus,
} from "./live-page-types";
import { livePhaseOfFailure } from "./live-pages-dav";

const logger = createCodeBotLogger("live-pages");
const FLUSH_SERIALIZE_MS = 1500;
const FLUSH_WAIT_MS = 5000;
const PAGE_ANSWER_MS = 10_000;
const SAVE_ROUNDS = 6;
const MISSING_TICKS = 10;

export interface LiveDocSessionOptions {
  dav: LivePagesDav;
  page: LiveDocPage;
  path: string;
  title: string;
  file: LiveFile;
  canEdit: boolean;
  onStatus: (status: LiveSessionStatus) => void;
  pollMs?: number;
}

type Content = "known" | "unknown" | "damaged";
type Pulled = { kind: "merged" } | { kind: "refused" } | { kind: "failed"; error: LivePagesError };

const isKnown = (text: string): boolean => text === "" || isLiveDoc(text);

class LiveDocSync implements LiveDocSession {
  readonly #options: LiveDocSessionOptions;
  readonly #scope = Scope.makeUnsafe();
  readonly #idle = Latch.makeUnsafe(true);
  #etag: string;
  #canEdit: boolean;
  #content: Content = "known";
  #refusedEtag: string | null = null;
  #loaded = false;
  #saving = false;
  #dirty = false;
  #missing = 0;
  #lastSaved: string | null = null;
  #gone = false;
  #shown: LiveSessionStatus | null = null;

  constructor(options: LiveDocSessionOptions) {
    this.#options = options;
    this.#etag = options.file.etag;
    this.#canEdit = options.canEdit;
  }

  readonly start = Effect.fn("LiveDoc.start")(function* (this: LiveDocSync) {
    const { page, file, title } = this.#options;
    this.#status("loading");
    const text = decodeLiveText(file.bytes);
    const known = isKnown(text);
    if (!known) {
      this.#content = "unknown";
      this.#canEdit = false;
    }
    const opened = yield* Effect.result(page.load({ text, editable: this.#canEdit, title }));
    if (this.#gone) return;
    if (Result.isFailure(opened)) {
      this.#status("failed");
      return;
    }
    this.#lastSaved = yield* this.#serialize(PAGE_ANSWER_MS).pipe(Effect.orElseSucceed(() => null));
    if (this.#gone) return;
    this.#loaded = true;
    this.#idleStatus();
    const poll = Effect.forever(
      Effect.andThen(this.#guarded(this.#check()), Effect.sleep(this.#options.pollMs ?? 1000)),
    );
    yield* Effect.forkIn(poll, this.#scope);
  }).bind(this);

  readonly flush = Effect.fn("LiveDoc.flush")(function* (this: LiveDocSync) {
    if (!this.#loaded || !this.#writable() || this.#gone) return;
    const text = yield* this.#serialize(FLUSH_SERIALIZE_MS).pipe(Effect.orElseSucceed(() => null));
    if (text !== null && text !== this.#lastSaved) this.#dirty = true;
    yield* this.#whenIdle();
    if (!this.#dirty) return;
    yield* this.#save();
    yield* this.#whenIdle();
  }).bind(this);

  readonly dispose = Effect.fn("LiveDoc.dispose")(function* (this: LiveDocSync) {
    this.#gone = true;
    yield* Scope.close(this.#scope, Exit.void);
  }).bind(this);

  pageSaved(): void {
    if (this.#gone || !this.#canEdit) return;
    this.#dirty = true;
    Effect.runFork(Effect.forkIn(this.#guarded(this.#save()), this.#scope));
  }

  #writable(): boolean {
    return this.#canEdit && this.#content === "known";
  }

  #status(phase: LivePagePhase): void {
    const next: LiveSessionStatus = { phase, canEdit: this.#writable() };
    if (this.#gone || (this.#shown?.phase === next.phase && this.#shown.canEdit === next.canEdit)) return;
    this.#shown = next;
    this.#options.onStatus(next);
  }

  #idleStatus(): void {
    if (this.#content === "unknown") this.#status("unknown-format");
    else if (this.#content === "damaged") this.#status("unreadable");
    else this.#status(this.#canEdit ? "live" : "read-only");
  }

  #failureStatus({ reason }: LivePagesError): void {
    this.#status(livePhaseOfFailure(reason, this.#dirty && this.#writable()));
  }

  #serialize(waitMs: number): Effect.Effect<string | null, LivePagesError> {
    return Effect.timeoutOption(this.#options.page.serialize(), waitMs).pipe(Effect.map(Option.getOrNull));
  }

  #check(): Effect.Effect<void> {
    return Effect.gen({ self: this }, function* () {
      if (this.#saving || this.#gone) return;
      if (this.#missing > 0) {
        this.#missing += 1;
        if (this.#missing % MISSING_TICKS !== 1) return;
      }
      const head = yield* Effect.result(this.#options.dav.head(this.#options.path));
      if (this.#gone) return;
      if (Result.isFailure(head)) return this.#notePullFailure(head.failure);
      this.#missing = 0;
      const { etag } = head.success;
      if (etag === this.#refusedEtag) return this.#idleStatus();
      if (etag !== this.#etag) {
        const pulled = yield* this.#pull();
        if (pulled.kind === "failed") return this.#notePullFailure(pulled.error);
        if (pulled.kind === "refused") return this.#idleStatus();
      } else if (this.#refusedEtag !== null) {
        this.#refusedEtag = null;
        this.#content = "known";
      }
      if (this.#dirty) yield* this.#save();
      else if (!this.#saving) this.#idleStatus();
    });
  }

  #notePullFailure(error: LivePagesError): void {
    if (error.reason === "not-found") this.#missing = Math.max(this.#missing, 1);
    this.#failureStatus(error);
  }

  #pull(): Effect.Effect<Pulled> {
    return Effect.gen({ self: this }, function* () {
      const answer = yield* Effect.result(this.#options.dav.get(this.#options.path));
      if (Result.isFailure(answer)) return { kind: "failed", error: answer.failure } as const;
      const file = answer.success;
      const text = decodeLiveText(file.bytes);
      if (!isKnown(text)) return this.#refuse("unknown", file.etag);
      if (text !== "") {
        const merged = yield* Effect.result(this.#options.page.remote(text));
        if (Result.isFailure(merged)) return this.#refuse("damaged", file.etag);
      }
      this.#etag = file.etag;
      this.#missing = 0;
      this.#refusedEtag = null;
      this.#content = "known";
      return { kind: "merged" } as const;
    });
  }

  #refuse(content: Content, etag: string): Pulled {
    this.#content = content;
    this.#refusedEtag = etag;
    return { kind: "refused" };
  }

  #save(): Effect.Effect<void> {
    return Effect.suspend(() => {
      if (!this.#loaded || !this.#writable() || this.#saving || this.#gone) return Effect.void;
      this.#saving = true;
      this.#idle.closeUnsafe();
      return Effect.ensuring(
        this.#saveRounds(),
        Effect.sync(() => {
          this.#saving = false;
          this.#idle.openUnsafe();
        }),
      );
    });
  }

  #saveRounds(): Effect.Effect<void> {
    return Effect.gen({ self: this }, function* () {
      for (let round = 0; round < SAVE_ROUNDS && !this.#gone; round++) {
        this.#dirty = false;
        this.#status("saving");
        const saved = yield* Effect.result(this.#saveOnce());
        if (Result.isSuccess(saved)) {
          if (this.#dirty) continue;
          this.#status("saved");
          return;
        }
        const error = saved.failure;
        this.#dirty = true;
        if (error.reason !== "precondition") {
          if (error.reason === "forbidden") this.#canEdit = false;
          if (error.reason === "not-found") this.#missing = Math.max(this.#missing, 1);
          this.#failureStatus(error);
          return;
        }
        const pulled = yield* this.#pull();
        if (pulled.kind === "failed") return this.#notePullFailure(pulled.error);
        if (pulled.kind === "refused") return this.#idleStatus();
      }
    });
  }

  #saveOnce(): Effect.Effect<void, LivePagesError> {
    return Effect.gen({ self: this }, function* () {
      const etag = this.#etag;
      const text = yield* this.#serialize(PAGE_ANSWER_MS);
      if (text === null) {
        this.#dirty = true;
        return;
      }
      this.#etag = yield* this.#options.dav.put(this.#options.path, text, etag === "" ? null : etag);
      this.#missing = 0;
      this.#lastSaved = text;
    });
  }

  #whenIdle(): Effect.Effect<void> {
    return Effect.gen({ self: this }, function* () {
      while (this.#saving) yield* this.#idle.await;
    }).pipe(Effect.timeoutOption(FLUSH_WAIT_MS), Effect.asVoid);
  }

  #guarded(operation: Effect.Effect<void>): Effect.Effect<void> {
    return Effect.catchCause(operation, (cause) =>
      Cause.hasInterruptsOnly(cause)
        ? Effect.failCause(cause)
        : Effect.sync(() => logger.warn("A live page step failed.")),
    );
  }
}

export function createLiveDocSession(options: LiveDocSessionOptions): LiveDocSession {
  return new LiveDocSync(options);
}
