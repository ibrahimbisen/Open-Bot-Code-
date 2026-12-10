// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are plain JSON.
// biome-ignore-all lint/plugin: results cross the bridge as generic JSON.
// CODEBOT_RUST_DB_MAILBOX: the statements next to the mailbox (history transfer, provider history import and
// persistence, Claude session resume) call the Rust helper only when the switch is on AND the TS connection is not
// inside a transaction. (a) on, outside: every statement of the catalogue gives the rows of a TS-only copy; (b) on,
// inside a TS transaction: TS runs, no Rust call, no hang, and the uncommitted row is visible; (c) off: nothing reaches
// Rust. "recorded mailbox statements" writes the same calls as a fixture (crates/db/tests/slices_a/mailbox.json) that
// `crates/db/tests/slices_a.rs` replays without Node: the seed statements, then every `db:mailbox.q` call with the rows
// the TypeScript statement gave. Run with CODEBOT_DB_WRITE_SLICE_FIXTURES=1 to write it; without it the test checks the
// file is current (this part needs no helper binary).
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { afterAll, afterEach, describe, expect, it } from "vitest";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { type MailboxStatement, mailboxRow, mailboxRows, setMailboxRust } from "../../backend/database/mailbox-route";
import { withTransaction } from "../../backend/database/sqlite-transaction";
import { createSyncRustDb, resolveMainDbBinary, type SyncRustDb } from "./db-sync";

const binary = resolveMainDbBinary();
const AT = "2026-12-01T08:00:00.000Z";
const FIXTURES = join(import.meta.dirname, "..", "..", "..", "crates", "db", "tests", "slices_a", "mailbox.json");

type Arg = string | number | null;
type Step =
  | { kind: "sql"; sql: string; params: Arg[] }
  | { kind: "call"; method: string; params: unknown; result: unknown };

/** The catalogue entries that answer one row or null (`mailboxRow`); the others answer a list. */
const SINGLE_ROW = new Set<MailboxStatement>([
  "historyImportSession",
  "providerSession",
  "turnWaiting",
  "storedTurnReport",
  "storedPromptTurnId",
]);

const plain = <T>(value: T): T => JSON.parse(JSON.stringify(value ?? null));

/** The rows of the mailbox tables; `record` gets every statement for the recorded script. */
function seed(database: CodeBotDatabase, record?: Step[]): void {
  const run = (sql: string, ...params: Arg[]): void => {
    database.connection.prepare(sql).run(...params);
    record?.push({ kind: "sql", sql, params });
  };
  for (const [thread, agent] of [
    ["t1", "a1"],
    ["t2", "a2"],
  ] as const)
    run(
      "INSERT INTO projection_threads (thread_id, agent_id, title, created_at, updated_at, last_event_sequence) VALUES (?, ?, 'T', ?, ?, 0)",
      thread,
      agent,
      AT,
      AT,
    );
  const messages: [string, string, string, string, string | null, string][] = [
    ["t1", "m1", "user", "message", "turn1", '{"id":"m1","text":"héllo"}'],
    [
      "t1",
      "turn1:assistant",
      "assistant",
      "message",
      "turn1",
      '{"id":"turn1:assistant","text":"done","attachments":[{"id":"x"}]}',
    ],
    ["t1", "turn1:reasoning", "assistant", "reasoning", "turn1", '{"id":"turn1:reasoning"}'],
    ["t1", "turn1:narration:1", "assistant", "commentary", "turn1", '{"id":"turn1:narration:1"}'],
    ["t1", "turn2:assistant", "assistant", "question_prompt", "turn2", '{"id":"turn2:assistant"}'],
    ["t1", "m3", "user", "message", null, '{"id":"m3"}'],
  ];
  for (const [index, [thread, id, author, itemType, turn, json]] of messages.entries())
    run(
      `INSERT INTO projection_thread_messages (thread_id, message_id, author, status, item_type, created_at, ordinal,
         message_json, last_event_sequence, group_start, group_first, group_id, turn_rank, turn_id)
       VALUES (?, ?, ?, 'completed', ?, ?, ?, ?, 0, ?, 1, ?, 0, ?)`,
      thread,
      id,
      author,
      itemType,
      `2026-12-01T08:0${index}:00.000Z`,
      index,
      json,
      `2026-12-01T08:0${index}:00.000Z`,
      `g${index}`,
      turn,
    );
  for (const [id, thread, provider, external, state, updated] of [
    ["s1", "t1", "claude", "ext-1", "active", "2026-12-01T09:00:00.000Z"],
    ["s2", "t2", "claude", "ext-2", "inactive", "2026-12-01T09:01:00.000Z"],
    ["s3", "t2", "codex", "ext-3", "active", "2026-12-01T09:02:00.000Z"],
  ] as const)
    run(
      "INSERT INTO projection_provider_sessions (id, thread_id, provider, external_session_id, model, effort, state, created_at, updated_at, last_event_sequence) VALUES (?, ?, ?, ?, 'm', 'e', ?, ?, ?, 0)",
      id,
      thread,
      provider,
      external,
      state,
      AT,
      updated,
    );
  for (const [id, thread, provider, external, state] of [
    ["h1", "t1", "claude", "ext-1", "complete"],
    ["h2", "t2", "codex", "ext-3", "active"],
  ] as const)
    run(
      "INSERT INTO provider_history_imports (session_id, thread_id, provider, external_session_id, cursor_json, state, created_at, updated_at) VALUES (?, ?, ?, ?, NULL, ?, ?, ?)",
      id,
      thread,
      provider,
      external,
      state,
      AT,
      AT,
    );
  for (const [session, turn, complete, imported] of [
    ["h1", "turn1", 1, 1],
    ["h2", "turn9", 1, 0],
    ["h2", "turn8", 0, 0],
  ] as const)
    run(
      "INSERT INTO provider_history_turns (session_id, turn_id, turn_status, turn_started_at, complete, imported, updated_at) VALUES (?, ?, NULL, NULL, ?, ?, ?)",
      session,
      turn,
      complete,
      imported,
      AT,
    );
}

/** Every statement of the catalogue with arguments that match rows and ones that do not. */
function work(database: CodeBotDatabase, record?: Step[]): unknown[] {
  seed(database, record);
  const out: unknown[] = [];
  out.push(mailboxRows(database, "threadMessages", ["t1"]), mailboxRows(database, "threadMessages", ["none"]));
  out.push(
    mailboxRows(database, "chatsOfSessions", ["a1", "claude"]),
    mailboxRows(database, "chatsOfSessions", ["a2", "claude"]),
  );
  out.push(mailboxRows(database, "chatsOfSessions", ["a2", "codex"]));
  out.push(
    mailboxRow(database, "historyImportSession", ["claude", "ext-1"]),
    mailboxRow(database, "historyImportSession", ["claude", "nope"]),
  );
  out.push(
    mailboxRow(database, "providerSession", ["claude", "ext-2"]),
    mailboxRow(database, "providerSession", ["grok", "x"]),
  );
  out.push(mailboxRow(database, "turnWaiting", ["h1"]), mailboxRow(database, "turnWaiting", ["h2"]));
  out.push(
    mailboxRow(database, "storedTurnReport", ["t1", "turn1"]),
    mailboxRow(database, "storedTurnReport", ["t1", "turn2"]),
  );
  out.push(mailboxRow(database, "storedTurnReport", ["t1", "turn3"]));
  out.push(
    mailboxRow(database, "storedPromptTurnId", ["t1", "m1"]),
    mailboxRow(database, "storedPromptTurnId", ["t1", "m3"]),
  );
  out.push(mailboxRow(database, "storedPromptTurnId", ["t1", "turn1:assistant"]));
  out.push(mailboxRows(database, "narrationIdentity", ["t1", "turn1", "turn1:narration:".length, "turn1:narration:"]));
  out.push(mailboxRows(database, "narrationIdentity", ["t1", "turn2", "turn2:narration:".length, "turn2:narration:"]));
  out.push(mailboxRows(database, "storedTurnMessages", ["t1", "turn1:assistant", "turn1:reasoning", "m9"]));
  out.push(mailboxRows(database, "storedTurnMessages", ["t1", "m1"]));
  return out;
}

describe.skipIf(!existsSync(binary))("mailbox-area routing rule (CODEBOT_RUST_DB_MAILBOX)", () => {
  const dirs: string[] = [];
  let helper: SyncRustDb;
  let calls: string[] = [];
  const rust = {
    call: <T>(method: string, params?: unknown): T => {
      calls.push(method);
      return helper.call<T>(method, params);
    },
  };
  const newDir = () => {
    const dir = mkdtempSync(join(tmpdir(), "codebot-mailbox-route-"));
    dirs.push(dir);
    return dir;
  };

  afterEach(() => {
    setMailboxRust(null);
    calls = [];
  });
  afterAll(() => {
    helper?.close();
    for (const dir of dirs) rmSync(dir, { recursive: true, force: true });
  });

  async function open(dir: string, withHelper: boolean): Promise<CodeBotDatabase> {
    if (withHelper) {
      helper?.close();
      helper = createSyncRustDb({ binary, env: { CODEBOT_USER_DATA: dir, CODEBOT_RUST_DB_MAILBOX: "1" } });
      helper.call("db:init", { userData: dir, appVersion: "test" });
    }
    const database = new CodeBotDatabase(dir);
    await Effect.runPromise(database.initialize());
    return database;
  }

  it("(a) every statement goes to Rust and matches a TS-only copy", async () => {
    const ts = await open(newDir(), false);
    const rs = await open(newDir(), true);
    try {
      setMailboxRust(null);
      const expected = work(ts);
      expect(calls).toEqual([]);
      setMailboxRust(rust);
      const actual = work(rs);
      expect(calls.length).toBe(21);
      expect(new Set(calls)).toEqual(new Set(["db:mailbox.q"]));
      expect(actual).toEqual(expected);
      // A guard against comparing two empty copies.
      expect(JSON.stringify(expected).length).toBeGreaterThan(800);
    } finally {
      ts.close();
      rs.close();
    }
  });

  it("(b) inside a TS transaction: TS runs on the open transaction, no Rust call", async () => {
    const database = await open(newDir(), true);
    try {
      seed(database);
      setMailboxRust(rust);
      const rollback = new Error("undo");
      expect(() =>
        withTransaction(database.connection, () => {
          database.connection
            .prepare(
              "UPDATE provider_history_imports SET state = 'failed', updated_at = '2026-12-02T00:00:00.000Z' WHERE session_id = 'h1'",
            )
            .run();
          expect(mailboxRow(database, "historyImportSession", ["claude", "ext-1"])?.state).toBe("failed");
          expect(mailboxRows(database, "threadMessages", ["t1"])).toHaveLength(6);
          throw rollback;
        }),
      ).toThrow(rollback);
      expect(calls).toEqual([]);
      expect(mailboxRow(database, "historyImportSession", ["claude", "ext-1"])?.state).toBe("complete");
      expect(calls).toEqual(["db:mailbox.q"]);
    } finally {
      database.close();
    }
  });

  it("(c) switch off: no Rust call", async () => {
    const database = await open(newDir(), true);
    try {
      setMailboxRust(null);
      work(database);
      expect(calls).toEqual([]);
    } finally {
      database.close();
    }
  });
});

/** `work` as a script: the seed statements, then each `db:mailbox.q` call with what the TypeScript statement gave. */
async function recordMailboxReads(): Promise<{ name: string; steps: Step[] }> {
  const dir = mkdtempSync(join(tmpdir(), "codebot-mailbox-record-"));
  const database = new CodeBotDatabase(dir);
  await Effect.runPromise(database.initialize());
  const steps: Step[] = [];
  const recorder = {
    call: <T>(method: string, params?: unknown): T => {
      const { op, args } = params as { op: MailboxStatement; args: Arg[] };
      setMailboxRust(null);
      const rows = mailboxRows(database, op, args);
      setMailboxRust(recorder);
      const result = SINGLE_ROW.has(op) ? (rows[0] ?? null) : rows;
      steps.push({ kind: "call", method, params: plain(params), result: plain(result) });
      return result as T;
    },
  };
  try {
    setMailboxRust(recorder);
    work(database, steps);
    return { name: "mailbox-reads", steps };
  } finally {
    setMailboxRust(null);
    database.close();
    rmSync(dir, { recursive: true, force: true });
  }
}

describe("recorded mailbox statements for the Rust replay (crates/db/tests/slices_a/mailbox.json)", () => {
  it("are current (or are written with CODEBOT_DB_WRITE_SLICE_FIXTURES=1)", async () => {
    const scenarios = [await recordMailboxReads()];
    const text = `${JSON.stringify(scenarios, null, 1)}\n`;
    if (process.env.CODEBOT_DB_WRITE_SLICE_FIXTURES === "1") {
      writeFileSync(FIXTURES, text);
      return;
    }
    expect(JSON.parse(readFileSync(FIXTURES, "utf8"))).toEqual(JSON.parse(text));
  });
});
