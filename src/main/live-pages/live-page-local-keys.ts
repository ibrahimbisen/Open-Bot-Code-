import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { createCodeBotLogger, toLogValue } from "@codebot/logging";
import { Effect, Schema, Semaphore } from "effect";
import { writeJsonFileAtomically } from "../../backend/atomic-json-file";
import type { LiveStorage } from "./live-page-types";

const logger = createCodeBotLogger("live-page-local-keys");
const MAX_PAGE_BYTES = 1_000_000;
const MAX_TOTAL_BYTES = 20_000_000;
const MAX_FILE_CHARS = 130_000_000;
const SAVE_DELAY = "500 millis";

const fileSchema = Schema.Struct({
  version: Schema.Literal(1),
  pages: Schema.Array(
    Schema.Struct({
      key: Schema.NonEmptyString,
      savedAt: Schema.Number,
      values: Schema.Array(Schema.Tuple([Schema.String, Schema.String])),
    }),
  ),
});

interface SavedPage {
  savedAt: number;
  values: LiveStorage;
  bytes: number;
}

export interface LivePageAccount {
  serverUrl: string;
  userId: string;
}

export interface LivePageLocalKeys {
  read(account: LivePageAccount, path: string): LiveStorage;
  save(account: LivePageAccount, path: string, values: LiveStorage): void;
  flush(): Effect.Effect<void>;
}

function pageKey(account: LivePageAccount, path: string): string {
  return createHash("sha256")
    .update(JSON.stringify([account.serverUrl, account.userId, path]))
    .digest("hex");
}

function storageBytes(values: LiveStorage): number {
  let bytes = 0;
  for (const [key, value] of values) bytes += Buffer.byteLength(key) + Buffer.byteLength(value);
  return bytes;
}

export class LivePageLocalKeysFile implements LivePageLocalKeys {
  readonly #path: string;
  readonly #pages = new Map<string, SavedPage>();
  readonly #writing = Semaphore.makeUnsafe(1);
  #dirty = false;
  #scheduled = false;

  constructor(path: string) {
    this.#path = path;
  }

  readonly load = Effect.fn("LivePageLocalKeys.load")(function* (this: LivePageLocalKeysFile) {
    yield* Effect.tryPromise(async () => {
      const source = await readFile(this.#path, "utf8").catch((error: unknown) => {
        if (error instanceof Error && "code" in error && error.code === "ENOENT") return null;
        throw error;
      });
      if (source === null) return;
      if (source.length > MAX_FILE_CHARS) throw new Error("The live page file is too large.");
      const file = Schema.decodeUnknownSync(fileSchema)(JSON.parse(source));
      for (const { key, savedAt, values } of file.pages) {
        const storage = new Map(values);
        this.#pages.set(key, { savedAt, values: storage, bytes: storageBytes(storage) });
      }
    }).pipe(
      Effect.catch(({ cause }) =>
        Effect.sync(() => logger.warn("The live page file could not be read.", { cause: toLogValue(cause) })),
      ),
    );
  }).bind(this);

  read(account: LivePageAccount, path: string): LiveStorage {
    return this.#pages.get(pageKey(account, path))?.values ?? new Map();
  }

  save(account: LivePageAccount, path: string, values: LiveStorage): void {
    const bytes = storageBytes(values);
    if (bytes >= MAX_PAGE_BYTES) return;
    this.#pages.set(pageKey(account, path), { savedAt: Date.now(), values, bytes });
    this.#dropOldest();
    this.#dirty = true;
    if (this.#scheduled) return;
    this.#scheduled = true;
    Effect.runFork(Effect.andThen(Effect.sleep(SAVE_DELAY), this.flush()));
  }

  readonly flush = Effect.fn("LivePageLocalKeys.flush")(
    function* (this: LivePageLocalKeysFile) {
      this.#scheduled = false;
      if (!this.#dirty) return;
      this.#dirty = false;
      const pages = Array.from(this.#pages, ([key, { savedAt, values }]) => ({ key, savedAt, values: [...values] }));
      yield* writeJsonFileAtomically(this.#path, { version: 1, pages }, { createDirectory: true }).pipe(
        Effect.catch(({ cause }) =>
          Effect.sync(() => logger.warn("The live page file could not be saved.", { cause: toLogValue(cause) })),
        ),
      );
    },
    (operation) => this.#writing.withPermit(operation).pipe(Effect.uninterruptible),
  ).bind(this);

  #dropOldest(): void {
    let total = 0;
    for (const page of this.#pages.values()) total += page.bytes;
    if (total <= MAX_TOTAL_BYTES) return;
    const oldest = [...this.#pages].sort(([, left], [, right]) => left.savedAt - right.savedAt);
    for (const [key, page] of oldest) {
      if (total <= MAX_TOTAL_BYTES) return;
      this.#pages.delete(key);
      total -= page.bytes;
    }
  }
}
