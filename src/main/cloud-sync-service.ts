import type { CloudSyncConnectInput, CloudSyncState, CloudSyncStatus } from "@codebot/contracts/ipc";
import { sourceText } from "@codebot/i18n/source";
import { createCodeBotLogger, registerSecretValue, toLogValue } from "@codebot/logging";
import { Effect, Exit, Result, Scope } from "effect";
import { CloudSyncOperationError, cloudSyncCall, cloudSyncDecode } from "./cloud-sync-effects";
import {
  type CloudSyncFetch,
  type CloudSyncLogin,
  normalizeCloudSyncUrl,
  pollCloudSyncLogin,
  readCloudSyncUser,
  revokeCloudSyncPassword,
  startCloudSyncLogin,
} from "./cloud-sync-login";
import type { CloudSyncRecord, CloudSyncStore } from "./cloud-sync-store";

const logger = createCodeBotLogger("cloud-sync");
const POLL_INTERVAL = "2 seconds";

type CloudSyncCredentials = Pick<CloudSyncRecord, "loginName" | "appPassword">;

interface PendingSignIn {
  controller: AbortController;
  serverUrl: string;
}

export interface CloudSyncServiceOptions {
  store: CloudSyncStore;
  fetch: CloudSyncFetch;
  openExternal: (url: string) => Promise<void>;
}

export class CloudSyncService {
  readonly #store: CloudSyncStore;
  readonly #fetch: CloudSyncFetch;
  readonly #openExternal: (url: string) => Promise<void>;
  readonly #scope = Scope.makeUnsafe();
  readonly #listeners = new Set<(status: CloudSyncStatus) => void>();
  readonly #beforeSignOut = new Set<() => Effect.Effect<void>>();
  #pending: PendingSignIn | null = null;
  #expired = false;
  #error: string | null = null;

  constructor(options: CloudSyncServiceOptions) {
    this.#store = options.store;
    this.#fetch = options.fetch;
    this.#openExternal = options.openExternal;
  }

  readonly load = Effect.fn("CloudSync.load")(function* (this: CloudSyncService) {
    const result = yield* Effect.result(this.#store.load());
    if (Result.isFailure(result)) {
      this.#error = sourceText("error.cloudSync.fileUnreadable");
      logger.warn("The Cloud Sync file could not be read.", { cause: toLogValue(result.failure.cause) });
      return;
    }
    const record = this.#store.read();
    if (!record) return;
    registerSecretValue(record.appPassword);
    yield* Effect.forkIn(this.#checkAccess(), this.#scope);
  }).bind(this);

  status(): CloudSyncStatus {
    const record = this.#store.read();
    return {
      state: this.#state(),
      serverUrl: this.#pending?.serverUrl ?? record?.serverUrl ?? null,
      account: record?.loginName ?? null,
      error: this.#error,
    };
  }

  onChanged(listener: (status: CloudSyncStatus) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  record(): CloudSyncRecord | null {
    return this.#store.read();
  }

  reportUnauthorized(record: CloudSyncRecord | null): void {
    if (record === null || this.#store.read() !== record || this.#expired) return;
    this.#expired = true;
    this.#emit();
  }

  onBeforeSignOut(listener: () => Effect.Effect<void>): () => void {
    this.#beforeSignOut.add(listener);
    return () => this.#beforeSignOut.delete(listener);
  }

  readonly connect = Effect.fn("CloudSync.connect")(function* (
    this: CloudSyncService,
    input: CloudSyncConnectInput,
  ): Effect.fn.Return<CloudSyncStatus, CloudSyncOperationError> {
    const serverUrl = yield* cloudSyncDecode(() => normalizeCloudSyncUrl(input.serverUrl));
    this.#pending?.controller.abort();
    const pending: PendingSignIn = { controller: new AbortController(), serverUrl };
    this.#pending = pending;
    this.#error = null;
    this.#emit();
    const started = yield* Effect.result(
      startCloudSyncLogin({ fetch: this.#fetch, serverUrl, signal: pending.controller.signal }),
    );
    if (Result.isFailure(started)) {
      this.#fail(pending, started.failure.cause);
      return this.status();
    }
    if (this.#pending !== pending) return this.status();
    yield* Effect.forkIn(this.#finish(pending, started.success), this.#scope);
    return this.status();
  }).bind(this);

  cancel(): CloudSyncStatus {
    this.#pending?.controller.abort();
    this.#pending = null;
    this.#error = null;
    this.#emit();
    return this.status();
  }

  readonly disconnect = Effect.fn("CloudSync.disconnect")(function* (
    this: CloudSyncService,
  ): Effect.fn.Return<CloudSyncStatus, CloudSyncOperationError> {
    this.#pending?.controller.abort();
    this.#pending = null;
    yield* this.#prepareSignOut();
    const record = this.#store.read();
    yield* this.#store.clear();
    this.#expired = false;
    this.#error = null;
    if (record) {
      const revoked = yield* Effect.result(revokeCloudSyncPassword({ fetch: this.#fetch, record }));
      if (Result.isFailure(revoked)) {
        this.#error = sourceText("error.cloudSync.revokeFailed");
        logger.warn("The Cloud Sync app password could not be revoked.", { cause: toLogValue(revoked.failure.cause) });
      }
    }
    this.#emit();
    return this.status();
  }).bind(this);

  readonly dispose = Effect.fn("CloudSync.dispose")(function* (this: CloudSyncService) {
    this.#pending?.controller.abort();
    this.#pending = null;
    this.#listeners.clear();
    this.#beforeSignOut.clear();
    yield* Scope.close(this.#scope, Exit.void);
  }).bind(this);

  #finish(pending: PendingSignIn, login: CloudSyncLogin): Effect.Effect<void> {
    const signal = pending.controller.signal;
    return Effect.gen({ self: this }, function* () {
      yield* cloudSyncCall(() => this.#openExternal(login.loginUrl));
      while (this.#pending === pending) {
        if (Date.now() >= login.expiresAt)
          return yield* new CloudSyncOperationError({ cause: new Error(sourceText("error.cloudSync.signInExpired")) });
        yield* Effect.sleep(POLL_INTERVAL);
        if (this.#pending !== pending) return;
        const credentials = yield* pollCloudSyncLogin({ fetch: this.#fetch, login, signal });
        if (credentials === null) continue;
        const saved = yield* this.#saveSignIn(pending, credentials).pipe(
          Effect.onError(() => this.#discard(pending, credentials)),
        );
        if (!saved) return yield* this.#discard(pending, credentials);
        this.#pending = null;
        this.#expired = false;
        this.#emit();
      }
    }).pipe(Effect.catch(({ cause }) => Effect.sync(() => this.#fail(pending, cause))));
  }

  #saveSignIn(
    pending: PendingSignIn,
    credentials: CloudSyncCredentials,
  ): Effect.Effect<boolean, CloudSyncOperationError> {
    return Effect.gen({ self: this }, function* () {
      const user = yield* readCloudSyncUser({
        fetch: this.#fetch,
        serverUrl: pending.serverUrl,
        credentials,
      });
      if (user.kind === "refused")
        return yield* new CloudSyncOperationError({ cause: new Error(sourceText("error.cloudSync.signInRefused")) });
      if (this.#pending !== pending) return false;
      yield* this.#prepareSignOut();
      if (this.#pending !== pending) return false;
      yield* this.#store.write({ serverUrl: pending.serverUrl, userId: user.userId, ...credentials });
      if (this.#pending === pending) return true;
      yield* this.#store.clear();
      this.#emit();
      return false;
    });
  }

  #discard(pending: PendingSignIn, credentials: CloudSyncCredentials): Effect.Effect<void> {
    const record = { serverUrl: pending.serverUrl, userId: credentials.loginName, ...credentials };
    return revokeCloudSyncPassword({ fetch: this.#fetch, record }).pipe(
      Effect.catch(({ cause }) =>
        Effect.sync(() => logger.warn("An unused app password could not be revoked.", { cause: toLogValue(cause) })),
      ),
    );
  }

  #prepareSignOut(): Effect.Effect<void> {
    return Effect.forEach([...this.#beforeSignOut], (listener) => listener(), { discard: true });
  }

  #checkAccess(): Effect.Effect<void> {
    return Effect.gen({ self: this }, function* () {
      const record = this.#store.read();
      if (!record) return;
      const user = yield* readCloudSyncUser({
        fetch: this.#fetch,
        serverUrl: record.serverUrl,
        credentials: record,
      });
      if (this.#store.read() !== record) return;
      this.#expired = user.kind === "refused";
      if (this.#expired) this.#emit();
    }).pipe(
      Effect.catch(({ cause }) =>
        Effect.sync(() => logger.warn("Cloud Sync could not be checked.", { cause: toLogValue(cause) })),
      ),
    );
  }

  #state(): CloudSyncState {
    if (this.#pending) return "pending";
    if (!this.#store.read()) return "signed-out";
    return this.#expired ? "expired" : "signed-in";
  }

  #fail(pending: PendingSignIn, cause: unknown): void {
    if (this.#pending !== pending || pending.controller.signal.aborted) return;
    this.#pending = null;
    this.#error = cause instanceof Error ? cause.message : sourceText("error.cloudSync.unexpectedAnswer");
    this.#emit();
  }

  #emit(): void {
    const status = this.status();
    for (const listener of this.#listeners) listener(status);
  }
}
