import { type DynamicRecord, isDynamicRecord } from "@codebot/contracts/runtime-values";
import type { CodeBotDatabase } from "../codebot-database";
import { type AreaStatements, areaStatements } from "../database/area-statements";
import { databaseRow, databaseRows, requiredNumberColumn, requiredStringColumn } from "../database/database-rows";
import { messagingGoToRust } from "../database/messaging-route";
import { withTransaction } from "../database/sqlite-transaction";
import type { ContextEntry, HistoryFilter, InboundFile } from "./messaging-types";

const CONTEXT_MESSAGES = 200;
const QUERY_WORDS = 8;
/** Rows per Rust read while `recent` looks for its limit. */
const RECENT_PAGE = 200;

export interface ThreadedEntry extends ContextEntry {
  threadKey: string;
}

export class MessagingHistoryStore {
  readonly #database: CodeBotDatabase;
  /** One catalogue statement on Rust (`db:messaging.q`) or the same SQL on the TS connection. */
  readonly #sql: AreaStatements;

  constructor(database: CodeBotDatabase) {
    this.#database = database;
    this.#sql = areaStatements(database, messagingGoToRust, "db:messaging.q");
  }

  save(
    connectionId: string,
    platformChannelId: string,
    threadKey: string,
    authorId: string,
    entry: ContextEntry,
    savedAt: string,
  ): boolean {
    return (
      this.#sql.exec(
        "hSave",
        `INSERT INTO projection_messaging_history
           (connection_id, platform_channel_id, message_id, thread_key, author_id, author_name, text, sent_at,
            files_json, saved_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(connection_id, platform_channel_id, message_id) DO NOTHING`,
        [
          connectionId,
          platformChannelId,
          entry.id,
          threadKey,
          authorId,
          entry.authorName,
          entry.text,
          entry.sentAt,
          JSON.stringify(entry.files ?? []),
          savedAt,
        ],
      ) > 0
    );
  }

  between(
    connectionId: string,
    platformChannelId: string,
    threadKey: string,
    afterId: string | null,
    beforeId: string,
  ): ContextEntry[] {
    const seqOf = (messageId: string | null) => {
      if (messageId === null) return null;
      const row = this.#sql.get(
        "hSeq",
        `SELECT seq FROM projection_messaging_history
             WHERE connection_id = ? AND platform_channel_id = ? AND message_id = ? AND thread_key = ?`,
        [connectionId, platformChannelId, messageId, threadKey],
      );
      return row ? requiredNumberColumn(row, "seq") : null;
    };
    const after = seqOf(afterId) ?? 0;
    const before = seqOf(beforeId) ?? Number.MAX_SAFE_INTEGER;
    return entries(
      this.#sql.all(
        "hBetween",
        `SELECT message_id, author_name, text, sent_at, files_json FROM projection_messaging_history
           WHERE connection_id = ? AND platform_channel_id = ? AND thread_key = ? AND seq > ? AND seq < ?
           ORDER BY seq DESC LIMIT ?`,
        [connectionId, platformChannelId, threadKey, after, before, CONTEXT_MESSAGES],
      ),
    );
  }

  latest(connectionId: string, platformChannelId: string, limit: number): ThreadedEntry[] {
    return this.#sql
      .all(
        "hLatest",
        `SELECT message_id, thread_key, author_name, text, sent_at, files_json FROM projection_messaging_history
           WHERE connection_id = ? AND platform_channel_id = ? ORDER BY seq DESC LIMIT ?`,
        [connectionId, platformChannelId, limit],
      )
      .map((row) => ({ ...entry(row), threadKey: requiredStringColumn(row, "thread_key") }))
      .reverse();
  }

  recent(
    connectionId: string,
    platformChannelId: string,
    threadKey: string | null,
    limit: number,
    filter: HistoryFilter = {},
  ): ContextEntry[] {
    const found: ContextEntry[] = [];
    for (const raw of this.#recentRows(connectionId, platformChannelId, threadKey, filter)) {
      const row = databaseRow(raw);
      if (!row) continue;
      const message = entry(row);
      const last = found.at(-1);
      if (found.length >= limit && last && message.sentAt !== last.sentAt) break;
      if (matchesHistoryFilter(message, filter)) found.push(message);
    }
    return found.reverse();
  }

  /** The rows of `recent`, newest first, read lazily: from Rust in pages, or from a TS cursor. */
  *#recentRows(
    connectionId: string,
    platformChannelId: string,
    threadKey: string | null,
    filter: HistoryFilter,
  ): Generator<unknown> {
    const rust = messagingGoToRust(this.#database);
    if (rust) {
      for (let offset = 0; ; offset += RECENT_PAGE) {
        const page = databaseRows(
          rust.call("db:messaging.historyRecent", {
            connectionId,
            platformChannelId,
            threadKey,
            before: filter.before ?? null,
            limit: RECENT_PAGE,
            offset,
          }),
        );
        yield* page;
        if (page.length < RECENT_PAGE) return;
      }
    }
    const conditions = ["connection_id = ?", "platform_channel_id = ?"];
    const values: string[] = [connectionId, platformChannelId];
    if (threadKey !== null) {
      conditions.push("thread_key = ?");
      values.push(threadKey);
    }
    if (filter.before) {
      conditions.push("sent_at < ?");
      values.push(filter.before);
    }
    yield* this.#database.connection
      .prepare(
        `SELECT message_id, author_name, text, sent_at, files_json FROM projection_messaging_history
         WHERE ${conditions.join(" AND ")} ORDER BY sent_at DESC, seq DESC`,
      )
      .iterate(...values);
  }

  saveFilePath(
    connectionId: string,
    platformChannelId: string,
    messageId: string,
    fileId: string,
    path: string,
    size: number,
  ): boolean {
    const files = this.#files(connectionId, platformChannelId, messageId);
    if (!files?.some((file) => file.id === fileId)) return false;
    return (
      this.#sql.exec(
        "hSetFiles",
        `UPDATE projection_messaging_history SET files_json = ?
         WHERE connection_id = ? AND platform_channel_id = ? AND message_id = ?`,
        [
          JSON.stringify(files.map((file) => (file.id === fileId ? { ...file, path, size } : file))),
          connectionId,
          platformChannelId,
          messageId,
        ],
      ) > 0
    );
  }

  savedFile(connectionId: string, platformChannelId: string, messageId: string, fileId: string): string | null {
    return this.#files(connectionId, platformChannelId, messageId)?.find((file) => file.id === fileId)?.path ?? null;
  }

  prune(savedBefore: string): string[] {
    return filePaths(
      this.#sql.all("hPrune", "DELETE FROM projection_messaging_history WHERE saved_at < ? RETURNING files_json", [
        savedBefore,
      ]),
    );
  }

  forgetMessage(connectionId: string, platformChannelId: string, messageId: string, authorId: string): string[] {
    return filePaths(
      this.#sql.all(
        "hForgetMessage",
        `DELETE FROM projection_messaging_history
           WHERE connection_id = ? AND platform_channel_id = ? AND message_id = ? AND author_id = ?
           RETURNING files_json`,
        [connectionId, platformChannelId, messageId, authorId],
      ),
    );
  }

  editMessage(
    connectionId: string,
    platformChannelId: string,
    messageId: string,
    authorId: string,
    text: string,
  ): void {
    this.#sql.exec(
      "hEdit",
      `UPDATE projection_messaging_history SET text = ?
         WHERE connection_id = ? AND platform_channel_id = ? AND message_id = ? AND author_id = ?`,
      [text, connectionId, platformChannelId, messageId, authorId],
    );
  }

  trimFiles(connectionId: string, maxBytes: number): string[] {
    const rust = messagingGoToRust(this.#database);
    if (rust) {
      const removed = rust.call<unknown>("db:messaging.historyTrimFiles", { connectionId, maxBytes });
      if (!Array.isArray(removed)) throw new Error("Invalid history trim result.");
      return removed.map(String);
    }
    const db = this.#database.connection;
    return withTransaction(db, () => {
      const rows = databaseRows(
        db
          .prepare(
            `SELECT seq, files_json FROM projection_messaging_history
             WHERE connection_id = ? AND files_json LIKE '%"path":%' ORDER BY seq`,
          )
          .all(connectionId),
      ).map((row) => ({
        seq: requiredNumberColumn(row, "seq"),
        files: decodeFiles(requiredStringColumn(row, "files_json")),
      }));
      let total = rows.reduce((sum, row) => sum + savedBytes(row.files), 0);
      const removed: string[] = [];
      const update = db.prepare("UPDATE projection_messaging_history SET files_json = ? WHERE seq = ?");
      for (const row of rows) {
        if (total <= maxBytes) break;
        total -= savedBytes(row.files);
        removed.push(...row.files.flatMap((file) => (file.path ? [file.path] : [])));
        update.run(JSON.stringify(row.files.map(({ path: _path, ...file }) => file)), row.seq);
      }
      return removed;
    });
  }

  forget(connectionId: string): string[] {
    return filePaths(
      this.#sql.all(
        "hForget",
        "DELETE FROM projection_messaging_history WHERE connection_id = ? RETURNING files_json",
        [connectionId],
      ),
    );
  }

  #files(connectionId: string, platformChannelId: string, messageId: string): InboundFile[] | null {
    const row = this.#sql.get(
      "hFiles",
      `SELECT files_json FROM projection_messaging_history
           WHERE connection_id = ? AND platform_channel_id = ? AND message_id = ?`,
      [connectionId, platformChannelId, messageId],
    );
    return row ? decodeFiles(requiredStringColumn(row, "files_json")) : null;
  }
}

export function matchesHistoryFilter(entry: ContextEntry, filter: HistoryFilter): boolean {
  if (filter.before && !(Date.parse(entry.sentAt) < Date.parse(filter.before))) return false;
  const haystack = `${entry.authorName}\n${entry.text}`.toLocaleLowerCase();
  return queryWords(filter.query).every((word) => haystack.includes(word.toLocaleLowerCase()));
}

function queryWords(query: string | undefined): string[] {
  return (query ?? "").split(/\s+/u).filter(Boolean).slice(0, QUERY_WORDS);
}

function entries(rows: unknown): ContextEntry[] {
  return databaseRows(rows).map(entry).reverse();
}

function entry(row: DynamicRecord): ContextEntry {
  const files = decodeFiles(requiredStringColumn(row, "files_json"));
  return {
    id: requiredStringColumn(row, "message_id"),
    authorName: requiredStringColumn(row, "author_name"),
    text: requiredStringColumn(row, "text"),
    sentAt: requiredStringColumn(row, "sent_at"),
    ...(files.length ? { files } : {}),
  };
}

function savedBytes(files: readonly InboundFile[]): number {
  return files.reduce((sum, file) => sum + (file.path ? file.size : 0), 0);
}

function filePaths(rows: unknown): string[] {
  return databaseRows(rows).flatMap((row) =>
    decodeFiles(requiredStringColumn(row, "files_json")).flatMap((file) => (file.path ? [file.path] : [])),
  );
}

function decodeFiles(json: string): InboundFile[] {
  let parsed: unknown;
  try {
    parsed = JSON.parse(json);
  } catch {
    return [];
  }
  if (!Array.isArray(parsed)) return [];
  return parsed.flatMap((value): InboundFile[] => {
    if (!isDynamicRecord(value)) return [];
    const { id, name, mimeType, size, url, path } = value;
    if (
      typeof id !== "string" ||
      typeof name !== "string" ||
      typeof mimeType !== "string" ||
      typeof size !== "number" ||
      typeof url !== "string"
    )
      return [];
    return [{ id, name, mimeType, size, url, ...(typeof path === "string" ? { path } : {}) }];
  });
}
