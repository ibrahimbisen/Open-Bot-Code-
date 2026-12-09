import { readFile, rm } from "node:fs/promises";
import { sourceText } from "@codebot/i18n/source";
import { Effect, Result, Semaphore } from "effect";
import { z } from "zod";
import { writeJsonFileAtomically } from "../backend/atomic-json-file";
import { GitHubOperationError, githubCall, githubDecode, toGitHubOperationError } from "./github-effects";
import type { SecretCipher } from "./provider-credential-store";
import {
  loadConnectorInRust,
  type MaybeRustCipher,
  ranInRust,
  rustServicesClient,
  type ServicesSource,
  writeConnectorRecord,
} from "./rust-bridge/services";

const githubConnectorRecordSchema = z.object({
  accessToken: z.string().min(1),
  accessTokenExpiresAt: z.number().nullable(),
  refreshToken: z.string().min(1).nullable(),
  refreshTokenExpiresAt: z.number().nullable(),
  login: z.string().min(1),
  userId: z.number(),
  avatarUrl: z.string().nullable(),
  mcpProxy: z.object({ port: z.number().int().min(1).max(65_535), secret: z.string().min(32) }).nullish(),
});

export type GitHubConnectorRecord = z.infer<typeof githubConnectorRecordSchema>;

const envelopeSchema = z.object({ version: z.literal(1), record: z.string() });

const MAX_ENVELOPE_BYTES = 64 * 1024;

export class GitHubConnectorStore {
  readonly #path: string;
  readonly #cipher: SecretCipher & MaybeRustCipher;
  readonly #rust: ServicesSource;
  #record: GitHubConnectorRecord | null = null;
  readonly #queue = Semaphore.makeUnsafe(1);

  /** `rust`: CODEBOT_RUST_SERVICES reads and writes the file in Rust (`services:connectors.*`), else TypeScript. */
  constructor(path: string, cipher: SecretCipher & MaybeRustCipher, rust: ServicesSource = rustServicesClient) {
    this.#path = path;
    this.#cipher = cipher;
    this.#rust = rust;
  }

  readonly load = Effect.fn("GitHubConnectorStore.load")(function* (this: GitHubConnectorStore) {
    this.#record = null;
    const loaded = yield* loadConnectorInRust<GitHubConnectorRecord>(this.#rust, this.#cipher, "github", this.#path);
    if (loaded) {
      this.#record = loaded.record;
      return loaded.error;
    }
    const result = yield* this.#readEffect().pipe(Effect.result);
    if (Result.isFailure(result)) {
      const error = result.failure.cause;
      return error instanceof Error ? error : new Error(sourceText("error.connector.githubFileUnreadable"));
    }
    this.#record = result.success;
    return null;
  });

  read(): GitHubConnectorRecord | null {
    return this.#record;
  }

  readonly write = Effect.fn("GitHubConnectorStore.write")(
    function* (this: GitHubConnectorStore, record: GitHubConnectorRecord) {
      const inRust = yield* ranInRust(
        this.#rust,
        this.#cipher,
        (api) => writeConnectorRecord(api, "github", this.#path, record),
        (cause) => new GitHubOperationError({ cause }),
      );
      if (!inRust) {
        const encrypted = yield* githubDecode(() => this.#cipher.encrypt(JSON.stringify(record)).toString("base64"));
        yield* writeJsonFileAtomically(this.#path, { version: 1, record: encrypted }, { createDirectory: true }).pipe(
          toGitHubOperationError,
        );
      }
      this.#record = record;
    },
    (operation) => this.#queue.withPermit(operation).pipe(Effect.uninterruptible),
  );

  readonly clear = Effect.fn("GitHubConnectorStore.clear")(
    function* (this: GitHubConnectorStore) {
      const inRust = yield* ranInRust(
        this.#rust,
        this.#cipher,
        (api) => api.connectors.clear("github", this.#path),
        (cause) => new GitHubOperationError({ cause }),
      );
      if (!inRust) yield* githubCall(() => rm(this.#path, { force: true }));
      this.#record = null;
    },
    (operation) => this.#queue.withPermit(operation).pipe(Effect.uninterruptible),
  );

  readonly #readEffect = Effect.fn("GitHubConnectorStore.read")(function* (
    this: GitHubConnectorStore,
  ): Effect.fn.Return<GitHubConnectorRecord | null, GitHubOperationError> {
    const result = yield* githubCall(() => readFile(this.#path, "utf8")).pipe(Effect.result);
    if (Result.isFailure(result)) {
      const error = result.failure.cause;
      if (error instanceof Error && "code" in error && error.code === "ENOENT") return null;
      return yield* result.failure;
    }
    const source = result.success;
    if (source.length > MAX_ENVELOPE_BYTES)
      return yield* new GitHubOperationError({ cause: new Error(sourceText("error.connector.githubFileTooLarge")) });
    return yield* githubDecode(() => {
      const envelope = envelopeSchema.parse(JSON.parse(source));
      return githubConnectorRecordSchema.parse(
        JSON.parse(this.#cipher.decrypt(Buffer.from(envelope.record, "base64"))),
      );
    }).pipe(
      Effect.mapError(
        () => new GitHubOperationError({ cause: new Error(sourceText("error.connector.githubFileUnreadable")) }),
      ),
    );
  });
}
