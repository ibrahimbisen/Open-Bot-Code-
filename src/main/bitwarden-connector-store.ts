import { readFile, rm } from "node:fs/promises";
import { sourceText } from "@codebot/i18n/source";
import { Effect, Result, Schema, Semaphore } from "effect";
import { writeJsonFileAtomically } from "../backend/atomic-json-file";
import { causeHelpers } from "../backend/effect-boundary";
import { PasswordVaultError } from "../backend/password-vault";
import type { SecretCipher } from "./provider-credential-store";
import {
  loadConnectorInRust,
  type MaybeRustCipher,
  ranInRust,
  rustServicesClient,
  type ServicesSource,
  writeConnectorRecord,
} from "./rust-bridge/services";

const { io: vaultCall, sync: vaultDecode } = causeHelpers(PasswordVaultError);

const recordSchema = Schema.Struct({
  serverUrl: Schema.String,
  clientId: Schema.String,
  clientSecret: Schema.String,
  masterPassword: Schema.String,
  connectedAt: Schema.Number,
});

export type BitwardenConnectorRecord = typeof recordSchema.Type;

const envelopeSchema = Schema.Struct({ version: Schema.Literal(1), record: Schema.String });

const MAX_ENVELOPE_BYTES = 64 * 1024;

export class BitwardenConnectorStore {
  readonly #path: string;
  readonly #cipher: SecretCipher & MaybeRustCipher;
  readonly #rust: ServicesSource;
  #record: BitwardenConnectorRecord | null = null;
  readonly #queue = Semaphore.makeUnsafe(1);

  /** `rust`: CODEBOT_RUST_SERVICES reads and writes the file in Rust (`services:connectors.*`), else TypeScript. */
  constructor(path: string, cipher: SecretCipher & MaybeRustCipher, rust: ServicesSource = rustServicesClient) {
    this.#path = path;
    this.#cipher = cipher;
    this.#rust = rust;
  }

  load(): Effect.Effect<Error | null> {
    return Effect.gen({ self: this }, function* () {
      this.#record = null;
      const loaded = yield* loadConnectorInRust<BitwardenConnectorRecord>(
        this.#rust,
        this.#cipher,
        "bitwarden",
        this.#path,
      );
      if (loaded) {
        this.#record = loaded.record;
        return loaded.error;
      }
      const result = yield* Effect.result(this.#read());
      if (Result.isFailure(result)) {
        const error = result.failure.cause;
        return error instanceof Error ? error : new Error(sourceText("error.connector.bitwardenFileUnreadable"));
      }
      this.#record = result.success;
      return null;
    });
  }

  read(): BitwardenConnectorRecord | null {
    return this.#record;
  }

  write(record: BitwardenConnectorRecord, current: () => boolean): Effect.Effect<boolean, PasswordVaultError> {
    return this.#serialize(
      Effect.gen({ self: this }, function* () {
        if (!current()) return false;
        const inRust = yield* ranInRust(
          this.#rust,
          this.#cipher,
          (api) => writeConnectorRecord(api, "bitwarden", this.#path, record),
          (cause) => new PasswordVaultError({ cause }),
        );
        if (!inRust) {
          const encrypted = yield* vaultDecode(() => this.#cipher.encrypt(JSON.stringify(record)).toString("base64"));
          yield* writeJsonFileAtomically(this.#path, { version: 1, record: encrypted }, { createDirectory: true }).pipe(
            Effect.mapError(({ cause }) => new PasswordVaultError({ cause })),
          );
        }
        if (!current()) {
          yield* this.#removeFile();
          this.#record = null;
          return false;
        }
        this.#record = record;
        return true;
      }),
    );
  }

  clear(): Effect.Effect<void, PasswordVaultError> {
    return Effect.suspend(() => {
      this.#record = null;
      return this.#serialize(
        Effect.gen({ self: this }, function* () {
          yield* this.#removeFile();
          this.#record = null;
        }),
      );
    });
  }

  #removeFile(): Effect.Effect<void, PasswordVaultError> {
    return Effect.gen({ self: this }, function* () {
      const inRust = yield* ranInRust(
        this.#rust,
        this.#cipher,
        (api) => api.connectors.clear("bitwarden", this.#path),
        (cause) => new PasswordVaultError({ cause }),
      );
      if (!inRust) yield* vaultCall(() => rm(this.#path, { force: true }));
    });
  }

  #serialize<A>(change: Effect.Effect<A, PasswordVaultError>): Effect.Effect<A, PasswordVaultError> {
    return this.#queue.withPermit(change).pipe(Effect.uninterruptible);
  }

  readonly #read = Effect.fn("BitwardenConnectorStore.read")(function* (
    this: BitwardenConnectorStore,
  ): Effect.fn.Return<BitwardenConnectorRecord | null, PasswordVaultError> {
    const source = yield* vaultCall(() => readFile(this.#path, "utf8")).pipe(
      Effect.catch(({ cause }) =>
        cause instanceof Error && "code" in cause && cause.code === "ENOENT"
          ? Effect.succeed(null)
          : Effect.fail(new PasswordVaultError({ cause })),
      ),
    );
    if (source === null) return null;
    if (source.length > MAX_ENVELOPE_BYTES)
      return yield* new PasswordVaultError({ cause: new Error(sourceText("error.connector.bitwardenFileUnreadable")) });
    return yield* vaultDecode(() => {
      const envelope = Schema.decodeUnknownSync(envelopeSchema)(JSON.parse(source));
      return Schema.decodeUnknownSync(recordSchema)(
        JSON.parse(this.#cipher.decrypt(Buffer.from(envelope.record, "base64"))),
      );
    }).pipe(
      Effect.mapError(
        () => new PasswordVaultError({ cause: new Error(sourceText("error.connector.bitwardenFileUnreadable")) }),
      ),
    );
  });
}
