import { createHash, randomUUID } from "node:crypto";
import { mkdir, readdir, readFile, rename, rm, stat, utimes, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { type LivePagePreview, parseLivePagePreview } from "@codebot/contracts/ipc";
import { Effect, Semaphore } from "effect";
import type { SecretCipher } from "../provider-credential-store";

const MAX_FILES = 200;
const MAX_BYTES = 20_000_000;
const MAX_FILE_BYTES = 600_000;

export interface LivePagePreviewKey {
  account: string;
  file: string;
  version: string;
}

export interface LivePagePreviewCacheOptions {
  maxFiles?: number;
  maxBytes?: number;
}

interface CachedFile {
  name: string;
  bytes: number;
  time: number;
}

function hash(value: string): string {
  return createHash("sha256").update(value).digest("hex").slice(0, 32);
}

function fileName({ file, version }: LivePagePreviewKey): string {
  return `${hash(file)}.${hash(version)}.json`;
}

export class LivePagePreviewCache {
  readonly #root: string;
  readonly #cipher: SecretCipher;
  readonly #maxFiles: number;
  readonly #maxBytes: number;
  readonly #changes = Semaphore.makeUnsafe(1);
  #epoch = 0;

  constructor(root: string, cipher: SecretCipher, options: LivePagePreviewCacheOptions = {}) {
    this.#root = root;
    this.#cipher = cipher;
    this.#maxFiles = options.maxFiles ?? MAX_FILES;
    this.#maxBytes = options.maxBytes ?? MAX_BYTES;
  }

  epoch(): number {
    return this.#epoch;
  }

  readonly read = Effect.fn("LivePagePreviewCache.read")(function* (
    this: LivePagePreviewCache,
    key: LivePagePreviewKey,
  ): Effect.fn.Return<LivePagePreview | null> {
    const path = join(this.#root, hash(key.account), fileName(key));
    return yield* Effect.tryPromise(async () => {
      if ((await stat(path)).size > MAX_FILE_BYTES) return null;
      const preview = parseLivePagePreview(JSON.parse(this.#cipher.decrypt(await readFile(path))));
      const now = new Date();
      await utimes(path, now, now).catch(() => undefined);
      return preview;
    }).pipe(Effect.catch(() => Effect.succeed(null)));
  });

  readonly write = Effect.fn("LivePagePreviewCache.write")(function* (
    this: LivePagePreviewCache,
    key: LivePagePreviewKey,
    preview: LivePagePreview,
    epoch: number,
  ) {
    yield* this.#changes.withPermit(
      Effect.tryPromise(async () => {
        if (epoch !== this.#epoch) return;
        const content = this.#cipher.encrypt(JSON.stringify(preview));
        const account = hash(key.account);
        const directory = join(this.#root, account);
        await mkdir(directory, { recursive: true, mode: 0o700 });
        await this.#removeOtherAccounts(account);
        const name = fileName(key);
        const temporary = join(directory, `${randomUUID()}.tmp`);
        try {
          await writeFile(temporary, content, { mode: 0o600 });
          await rename(temporary, join(directory, name));
        } finally {
          await rm(temporary, { force: true });
        }
        await this.#prune(directory, name);
      }).pipe(Effect.ignore),
    );
  });

  readonly retain = Effect.fn("LivePagePreviewCache.retain")(function* (
    this: LivePagePreviewCache,
    account: string,
    files: readonly string[],
    epoch: number,
  ) {
    yield* this.#changes.withPermit(
      Effect.tryPromise(async () => {
        if (epoch !== this.#epoch) return;
        const directory = hash(account);
        await this.#removeOtherAccounts(directory);
        const kept = new Set(files.map(hash));
        for (const name of await readdir(join(this.#root, directory)))
          if (!kept.has(name.slice(0, name.indexOf(".")))) await rm(join(this.#root, directory, name), { force: true });
      }).pipe(Effect.ignore),
    );
  });

  clear(): Effect.Effect<void> {
    return Effect.suspend(() => {
      this.#epoch += 1;
      return this.#changes.withPermit(
        Effect.tryPromise(() => rm(this.#root, { recursive: true, force: true })).pipe(Effect.ignore),
      );
    });
  }

  async #removeOtherAccounts(account: string): Promise<void> {
    for (const entry of await readdir(this.#root))
      if (entry !== account) await rm(join(this.#root, entry), { recursive: true, force: true });
  }

  async #prune(directory: string, newest: string): Promise<void> {
    const samePage = newest.slice(0, newest.indexOf(".") + 1);
    const files: CachedFile[] = [];
    for (const name of await readdir(directory)) {
      if (name !== newest && (name.startsWith(samePage) || !name.endsWith(".json"))) {
        await rm(join(directory, name), { force: true });
        continue;
      }
      const { size, mtimeMs } = await stat(join(directory, name));
      files.push({ name, bytes: size, time: name === newest ? Number.POSITIVE_INFINITY : mtimeMs });
    }
    files.sort((left, right) => right.time - left.time);
    let bytes = 0;
    for (const [index, file] of files.entries()) {
      bytes += file.bytes;
      if (index > 0 && (index >= this.#maxFiles || bytes > this.#maxBytes))
        await rm(join(directory, file.name), { force: true });
    }
  }
}
