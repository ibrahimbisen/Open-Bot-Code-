// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are plain JSON.
// CODEBOT_RUST_DB_THREADS on (piece 1, thread summaries): the summaries go through the real `codebot-main-db` helper on a
// temp folder while the TS connection stays open on the same file. Skipped when the helper is not built.
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { setThreadSummariesBackend } from "../../backend/database/thread-summaries";
import { createSyncRustDb, resolveMainDbBinary, type SyncRustDb } from "./db-sync";
import { RustThreadSummaries } from "./db-threads";

const binary = resolveMainDbBinary();

describe.skipIf(!existsSync(binary))("thread summaries on the Rust database (CODEBOT_RUST_DB_THREADS)", () => {
  let dir: string;
  let helper: SyncRustDb;
  let database: CodeBotDatabase;

  beforeAll(async () => {
    dir = mkdtempSync(join(tmpdir(), "codebot-threads-"));
    helper = createSyncRustDb({ binary, env: { CODEBOT_USER_DATA: dir, CODEBOT_RUST_DB_THREADS: "1" } });
    helper.call("db:init", { userData: dir, appVersion: "test" });
    database = new CodeBotDatabase(dir);
    await Effect.runPromise(database.initialize());
    database.connection
      .prepare(
        "INSERT INTO projection_threads (thread_id, agent_id, title, active_turn_id, created_at, updated_at, last_event_sequence) VALUES ('th1', 'ag', 'T', NULL, 'x', 'x', 0)",
      )
      .run();
  });

  afterAll(() => {
    setThreadSummariesBackend(null);
    database?.close();
    helper?.close();
    rmSync(dir, { recursive: true, force: true });
  });

  it("saves and reads summaries through Rust; TypeScript sees the same rows and events", () => {
    setThreadSummariesBackend(new RustThreadSummaries(helper));
    const first = database.saveThreadSummary("th1", "m1", "first", 10);
    expect(first.text).toBe("first");
    expect(database.latestThreadSummary("th1")).toEqual(first);
    setThreadSummariesBackend(null);
    // The TS reader (no backend) sees the row Rust wrote, and the event carries the same JSON.
    expect(database.latestThreadSummary("th1")).toEqual(first);
    const event = database.connection
      .prepare("SELECT event_type, aggregate_id, payload_json FROM orchestration_events WHERE command_id = ?")
      .get(`thread-summary:${first.id}`);
    // The helper's reply has sorted keys, so compare the stored text with the TS key order spelled out.
    const { id, threadId, throughMessageId, text, estimatedTokens, createdAt } = first;
    expect(event).toEqual({
      event_type: "thread.summary-created",
      aggregate_id: "th1",
      payload_json: JSON.stringify({ id, threadId, throughMessageId, text, estimatedTokens, createdAt }),
    });
    expect(database.latestThreadSummary("none")).toBeNull();
  });
});
