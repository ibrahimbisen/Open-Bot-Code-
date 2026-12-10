import { randomUUID } from "node:crypto";
import { appendFileSync, existsSync } from "node:fs";
import { chmod, copyFile, mkdir, readFile } from "node:fs/promises";
import { basename, dirname, join } from "node:path";
import { DatabaseSync, type StatementSync } from "node:sqlite";
import { Effect, Result } from "effect";
import {
  assertQuickCheckResult,
  codeBotDatabaseNeedsMigration,
  migrateCodeBotDatabase,
} from "../codebot-database-schema";
import { migrateProjectTables } from "../projects/project-schema";
import { storedIO, storedSync } from "../stored-state-effects";
import { databaseRow, errorCode, requiredNumberColumn, requiredStringColumn } from "./database-rows";
import { withTransaction } from "./sqlite-transaction";
import { cachedStatement, forgetStatements } from "./statement-cache";

export interface OrchestrationEventInput {
  aggregateType: string;
  aggregateId: string;
  eventType: string;
  payload: unknown;
  occurredAt?: string;
}

const SELECT_RECEIPT_SQL = "SELECT last_sequence, result_json FROM orchestration_command_receipts WHERE command_id = ?";
const RESERVED_SEQUENCE_BLOCK = 256;

interface ReceiptRow {
  last_sequence: number;
  result_json: string;
}

export const COLLAPSE_WHITESPACE_FUNCTION = "codebot_collapse_whitespace";

export const LOWERCASE_FUNCTION = "codebot_lowercase";

/**
 * Areas whose Rust port is complete. `threads` stays false: its methods are routed to Rust (CODEBOT_RUST_DB_THREADS) only
 * outside TS transactions (rule "threads go to Rust only outside TS save steps", database/threads-route.ts), and 44 TS
 * modules still use this file's `.connection`, so TS must keep opening it. Lifted when those stores are ported.
 */
const THREADS_AREA_PORTED = false;

/**
 * True when every area switch (`CODEBOT_RUST_DB_MEMORY|ROSTER|USAGE|THREADS`) is on and every area is ported:
 * only then does TS stop opening `codebot.db`. With any area still on TS, TS keeps its connection (WAL, 5 s busy
 * timeout) next to the Rust helper's; Rust has migrated the file first (see main-db-plan.md, "Sharing the file").
 */
export function rustOwnsMainDatabase(env: NodeJS.ProcessEnv = process.env): boolean {
  const on = (name: string) => ["1", "true", "on"].includes(env[name]?.trim().toLowerCase() ?? "");
  return (
    THREADS_AREA_PORTED &&
    on("CODEBOT_RUST_DB_MEMORY") &&
    on("CODEBOT_RUST_DB_ROSTER") &&
    on("CODEBOT_RUST_DB_USAGE") &&
    on("CODEBOT_RUST_DB_THREADS")
  );
}

export interface DatabaseCoreOptions {
  userDataPath: string;
  /** Skip opening the file (Rust owns all of it). Defaults to `rustOwnsMainDatabase()`. */
  rustOwned?: boolean | undefined;
  checkIntegrity?: ((databasePath: string) => Effect.Effect<readonly unknown[] | null>) | undefined;
}

export class DatabaseCore {
  readonly path: string;
  readonly #legacyBackupRoot: string;
  readonly #checkIntegrity: DatabaseCoreOptions["checkIntegrity"];
  readonly #rustOwned: boolean;
  #db: DatabaseSync | null = null;
  #sequenceReservedThrough = 0;
  #lastReservedSequence = 0;

  constructor(options: DatabaseCoreOptions) {
    this.path = join(options.userDataPath, "codebot.db");
    this.#legacyBackupRoot = join(options.userDataPath, "legacy-backup-v1");
    this.#checkIntegrity = options.checkIntegrity;
    this.#rustOwned = options.rustOwned ?? rustOwnsMainDatabase();
  }

  /** True when the Rust core owns the file: this class never opens it and has no connection. */
  get rustOwned(): boolean {
    return this.#rustOwned;
  }

  initialize = Effect.fn("DatabaseCore.initialize")(function* (this: DatabaseCore) {
    if (this.#db || this.#rustOwned) return;
    yield* storedIO(() => mkdir(dirname(this.path), { recursive: true, mode: 0o700 }));
    const closedCleanly = yield* storedSync(() => !existsSync(`${this.path}-wal`));
    const db = yield* storedSync(() => new DatabaseSync(this.path));
    const configured = yield* Effect.result(
      Effect.gen({ self: this }, function* () {
        yield* storedSync(() => {
          db.exec("PRAGMA journal_mode = WAL");
          db.exec("PRAGMA foreign_keys = ON");
          db.exec("PRAGMA busy_timeout = 5000");
          db.exec("PRAGMA synchronous = NORMAL");
          db.function(COLLAPSE_WHITESPACE_FUNCTION, { deterministic: true }, (value) =>
            typeof value === "string" ? value.replace(/\s+/gu, " ") : value,
          );
          db.function(LOWERCASE_FUNCTION, { deterministic: true }, (value) =>
            typeof value === "string" ? value.toLocaleLowerCase() : value,
          );
        });
        const checkIntegrity = this.#checkIntegrity;
        const problems =
          closedCleanly || !checkIntegrity || (yield* storedSync(() => codeBotDatabaseNeedsMigration(db)))
            ? null
            : yield* checkIntegrity(this.path);
        if (problems) yield* storedSync(() => assertQuickCheckResult(problems));
        yield* storedSync(() => {
          this.#db = db;
          this.#migrate(closedCleanly || problems !== null);
        });
        yield* storedIO(() => chmod(this.path, 0o600));
      }),
    );
    if (Result.isFailure(configured)) {
      yield* storedSync(() => {
        db.close();
        this.#db = null;
      });
      yield* storedSync(() => appendFileSync(`${this.path}-wal`, "", { mode: 0o600 })).pipe(Effect.ignore);
      return yield* configured.failure;
    }
  }, Effect.uninterruptible);

  close(): void {
    if (this.#db) forgetStatements(this.#db);
    this.#db?.close();
    this.#db = null;
  }

  get connection(): DatabaseSync {
    if (!this.#db) {
      throw new Error(
        this.#rustOwned
          ? "CodeBot database is owned by the Rust core (CODEBOT_RUST_DB_*); this code path is not ported yet."
          : "CodeBot database is not initialized.",
      );
    }
    return this.#db;
  }

  statement(sql: string): StatementSync {
    return cachedStatement(this.connection, sql);
  }

  dispatch<T>(
    commandId: string,
    events: OrchestrationEventInput[],
    project: (db: DatabaseSync, sequences: number[]) => T,
  ): T {
    const db = this.connection;
    const receipt = decodeReceiptRow(this.statement(SELECT_RECEIPT_SQL).get(commandId));
    if (receipt) return JSON.parse(receipt.result_json);

    return withTransaction(db, () => {
      const sequences: number[] = [];
      const append = this.statement(`
        INSERT INTO orchestration_events (
          event_id, command_id, aggregate_type, aggregate_id, event_type, occurred_at, payload_json
        ) VALUES (?, ?, ?, ?, ?, ?, ?)
      `);
      for (const event of events) {
        const result = append.run(
          randomUUID(),
          commandId,
          event.aggregateType,
          event.aggregateId,
          event.eventType,
          event.occurredAt ?? new Date().toISOString(),
          JSON.stringify(event.payload),
        );
        sequences.push(Number(result.lastInsertRowid));
      }
      const result = project(db, sequences);
      const keepsEvent = this.statement("SELECT 1 FROM orchestration_events WHERE command_id = ? LIMIT 1").get(
        commandId,
      );
      if (keepsEvent) {
        this.statement(
          `INSERT INTO orchestration_command_receipts
            (command_id, accepted_at, first_sequence, last_sequence, result_json)
           VALUES (?, ?, ?, ?, ?)`,
        ).run(
          commandId,
          new Date().toISOString(),
          sequences[0] ?? 0,
          sequences.at(-1) ?? 0,
          JSON.stringify(result ?? null),
        );
      }
      return result;
    });
  }

  reserveSequence(): number {
    const stored = this.#storedSequence();
    const next = (stored > this.#sequenceReservedThrough ? stored : this.#lastReservedSequence) + 1;
    if (next > this.#sequenceReservedThrough) {
      const through = next + RESERVED_SEQUENCE_BLOCK - 1;
      withTransaction(this.connection, () => {
        const moved = this.statement("UPDATE sqlite_sequence SET seq = ? WHERE name = 'orchestration_events'").run(
          through,
        );
        if (Number(moved.changes) === 0)
          this.statement("INSERT INTO sqlite_sequence (name, seq) VALUES ('orchestration_events', ?)").run(through);
      });
      this.#sequenceReservedThrough = through;
    }
    this.#lastReservedSequence = next;
    return next;
  }

  #storedSequence(): number {
    const row = databaseRow(
      this.statement("SELECT seq FROM sqlite_sequence WHERE name = 'orchestration_events'").get(),
    );
    return row ? requiredNumberColumn(row, "seq") : 0;
  }

  commandResult(commandId: string): unknown | undefined {
    const receipt = decodeReceiptRow(this.statement(SELECT_RECEIPT_SQL).get(commandId));
    return receipt ? JSON.parse(receipt.result_json) : undefined;
  }

  deleteEventsAndReceipt(commandId: string): void {
    const db = this.connection;
    withTransaction(db, () => {
      db.prepare("DELETE FROM orchestration_events WHERE command_id = ?").run(commandId);
      db.prepare("DELETE FROM orchestration_command_receipts WHERE command_id = ?").run(commandId);
    });
  }

  backupLegacyFile = Effect.fn("DatabaseCore.backupLegacyFile")(function* (this: DatabaseCore, path: string) {
    const found = yield* Effect.result(storedIO(() => readFile(path)));
    if (Result.isFailure(found)) {
      if (errorCode(found.failure.cause) === "ENOENT") return;
      return yield* found.failure;
    }
    yield* storedIO(() => mkdir(this.#legacyBackupRoot, { recursive: true, mode: 0o700 }));
    const target = join(this.#legacyBackupRoot, basename(path));
    yield* storedIO(() => copyFile(path, target, 1)).pipe(
      Effect.catch((failure) => (errorCode(failure.cause) === "EEXIST" ? Effect.void : Effect.fail(failure))),
    );
    yield* storedIO(() => chmod(target, 0o600));
  }, Effect.uninterruptible);

  hasAggregateEvents(aggregateType: string, aggregateId: string): boolean {
    return Boolean(
      this.connection
        .prepare("SELECT 1 FROM orchestration_events WHERE aggregate_type = ? AND aggregate_id = ? LIMIT 1")
        .get(aggregateType, aggregateId),
    );
  }

  #migrate(closedCleanly: boolean): void {
    migrateCodeBotDatabase(this.connection, { closedCleanly });
    migrateProjectTables(this.connection);
  }
}

function decodeReceiptRow(value: unknown): ReceiptRow | null {
  const row = databaseRow(value);
  if (!row) return null;
  return {
    last_sequence: requiredNumberColumn(row, "last_sequence"),
    result_json: requiredStringColumn(row, "result_json"),
  };
}

export function deleteReceiptsOf(db: DatabaseSync, commandIds: readonly string[]): void {
  if (commandIds.length === 0) return;
  const deleteReceipt = cachedStatement(
    db,
    `DELETE FROM orchestration_command_receipts
     WHERE command_id = ?
       AND NOT EXISTS (SELECT 1 FROM orchestration_events WHERE command_id = ?)`,
  );
  for (const commandId of commandIds) deleteReceipt.run(commandId, commandId);
}

export function deleteAggregateHistory(db: DatabaseSync, aggregateType: string, aggregateIds: readonly string[]): void {
  if (!aggregateIds.length) return;
  const placeholders = aggregateIds.map(() => "?").join(", ");
  db.prepare(
    `DELETE FROM orchestration_command_receipts WHERE command_id IN (
       SELECT DISTINCT command_id FROM orchestration_events
       WHERE aggregate_type = ? AND aggregate_id IN (${placeholders})
     )`,
  ).run(aggregateType, ...aggregateIds);
  db.prepare(`DELETE FROM orchestration_events WHERE aggregate_type = ? AND aggregate_id IN (${placeholders})`).run(
    aggregateType,
    ...aggregateIds,
  );
}

export function deleteThreadAttachments(db: DatabaseSync, threadId: string): void {
  db.prepare(
    "DELETE FROM projection_attachments WHERE owner_kind = 'thread-message' AND owner_id >= ? AND owner_id < ?",
  ).run(`${threadId}:`, `${threadId};`);
}
