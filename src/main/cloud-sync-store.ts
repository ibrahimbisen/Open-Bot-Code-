import { readFile, rm } from "node:fs/promises";
import { Effect, Schema, Semaphore } from "effect";
import { writeJsonFileAtomically } from "../backend/atomic-json-file";
import {
  type CloudSyncOperationError,
  cloudSyncCall,
  cloudSyncDecode,
  toCloudSyncOperationError,
} from "./cloud-sync-effects";
import type { SecretCipher } from "./provider-credential-store";

const recordSchema = Schema.Struct({
  serverUrl: Schema.NonEmptyString,
  loginName: Schema.NonEmptyString,
  userId: Schema.NonEmptyString,
  appPassword: Schema.NonEmptyString,
});
const envelopeSchema = Schema.Struct({ version: Schema.Literal(1), record: Schema.String });

export type CloudSyncRecord = typeof recordSchema.Type;

const MAX_ENVELOPE_BYTES = 64 * 1024;

export class CloudSyncStore {
  readonly #path: string;
  readonly #cipher: SecretCipher;
  #record: CloudSyncRecord | null = null;
  readonly #queue = Semaphore.makeUnsafe(1);

  constructor(path: string, cipher: SecretCipher) {
    this.#path = path;
    this.#cipher = cipher;
  }

  read(): CloudSyncRecord | null {
    return this.#record;
  }

  readonly load = Effect.fn("CloudSyncStore.load")(function* (
    this: CloudSyncStore,
  ): Effect.fn.Return<void, CloudSyncOperationError> {
    const source = yield* cloudSyncCall(() => readFile(this.#path, "utf8")).pipe(
      Effect.catch((failure) =>
        failure.cause instanceof Error && "code" in failure.cause && failure.cause.code === "ENOENT"
          ? Effect.succeed(null)
          : Effect.fail(failure),
      ),
    );
    if (source === null) return;
    this.#record = yield* cloudSyncDecode(() => {
      if (source.length > MAX_ENVELOPE_BYTES) throw new Error("The Cloud Sync file is too large.");
      const envelope = Schema.decodeUnknownSync(envelopeSchema)(JSON.parse(source));
      return Schema.decodeUnknownSync(recordSchema)(
        JSON.parse(this.#cipher.decrypt(Buffer.from(envelope.record, "base64"))),
      );
    });
  });

  readonly write = Effect.fn("CloudSyncStore.write")(
    function* (this: CloudSyncStore, record: CloudSyncRecord): Effect.fn.Return<void, CloudSyncOperationError> {
      const encrypted = yield* cloudSyncDecode(() => this.#cipher.encrypt(JSON.stringify(record)).toString("base64"));
      yield* writeJsonFileAtomically(this.#path, { version: 1, record: encrypted }, { createDirectory: true }).pipe(
        toCloudSyncOperationError,
      );
      this.#record = record;
    },
    (operation) => this.#queue.withPermit(operation).pipe(Effect.uninterruptible),
  );

  readonly clear = Effect.fn("CloudSyncStore.clear")(
    function* (this: CloudSyncStore): Effect.fn.Return<void, CloudSyncOperationError> {
      yield* cloudSyncCall(() => rm(this.#path, { force: true }));
      this.#record = null;
    },
    (operation) => this.#queue.withPermit(operation).pipe(Effect.uninterruptible),
  );
}
