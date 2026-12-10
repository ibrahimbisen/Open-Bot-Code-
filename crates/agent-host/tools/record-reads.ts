// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Conversation read store recorder (AGENT-STORE). Records tests/fixtures/read-store-scenarios.json from the REAL
// ConversationReadStore on a REAL CodeBotDatabase in a temporary folder (no Electron). Each scenario starts from an
// empty database; its steps are data (the Rust replay in tests/reads.rs runs the same steps on
// codebot_agent_host::reads::read_store). After each step the file keeps:
//   result | error {message, reference}   the value or the error the app would see
//   events, receipts                      the new rows of orchestration_events / orchestration_command_receipts
//   reads                                 the rows of projection_thread_reads (sorted), when changed
// Values are normalized the same way on both sides: each UUID is `<uuid:n>` (n in the order of first appearance), each
// ISO time is `<time>`.
// Run from the repo root:  bun crates/agent-host/tools/record-reads.ts
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect } from "effect";

const { CodeBotDatabase } = await import("../../../src/backend/codebot-database");
const { ConversationReadStore } = await import("../../../src/backend/conversation-read-store");
const { errorReference } = await import("../../../packages/user-errors/src/reference");

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const AT = "2026-01-01T00:00:00.000Z";
const thread = (id: string, agent = "a1") =>
  `INSERT INTO projection_threads (thread_id, agent_id, title, active_turn_id, created_at, updated_at, last_event_sequence) VALUES ('${id}', '${agent}', 'T', NULL, '${AT}', '${AT}', 0);`;
// A message on its own (no turn): its shown-order keys are those of `thread-message-order.ts` for such a row.
const message = (threadId: string, id: string, ordinal: number, author: string, itemType: string | null = null, minute = ordinal) => {
  const created = `2026-01-01T00:${String(minute).padStart(2, "0")}:00.000Z`;
  const type = itemType === null ? "NULL" : `'${itemType}'`;
  const json = JSON.stringify({ id, author, text: id, createdAt: created, ...(itemType === null ? {} : { itemType }) }).replace(/'/g, "''");
  return `INSERT INTO projection_thread_messages (thread_id, message_id, turn_id, author, status, item_type, created_at, ordinal, message_json, last_event_sequence, group_start, group_first, group_id, turn_rank) VALUES ('${threadId}', '${id}', NULL, '${author}', 'completed', ${type}, '${created}', ${ordinal}, '${json}', 0, '${created}', ${ordinal}, 'message:${id}', 0);`;
};
const conversation = [
  thread("t1"),
  message("t1", "m1", 1, "user"),
  message("t1", "m2", 2, "assistant"),
  message("t1", "m3", 3, "assistant", "commentary"),
  message("t1", "m4", 4, "assistant"),
  message("t1", "m5", 5, "assistant", "visual-reply:chart"),
  message("t1", "m6", 6, "assistant", "agent_welcome"),
  message("t1", "m7", 7, "system"),
].join("\n");
const snapshot = (threadId: string | null, ids: Array<[string, string, string?]>) => ({
  agentId: "a1",
  threadId,
  activeTurnId: null,
  revision: 1,
  messages: ids.map(([id, author, itemType]) => ({ id, author, text: id, createdAt: AT, ...(itemType ? { itemType } : {}) })),
});
const SNAP = snapshot("t1", [["m1", "user"], ["m2", "assistant"], ["m3", "assistant", "commentary"], ["m4", "assistant"], ["m5", "assistant", "visual-reply:chart"]]);

type Step = { op: string; args?: unknown[] };
const scenarios: Array<{ name: string; steps: Step[] }> = [
  {
    name: "thread-cursors",
    steps: [
      { op: "sql", args: [conversation] },
      { op: "readStateForThread", args: ["alice", null] },
      { op: "readStateForThread", args: ["alice", ""] },
      { op: "readStateForThread", args: ["alice", "t1"] },
      { op: "readStateForThread", args: ["alice", "t1"] },
      { op: "readStateForThread", args: ["alice", "missing-thread"] },
      { op: "markReadForThread", args: ["alice", "t1", "m2"] },
      { op: "markReadForThread", args: ["alice", "t1", "m1"] },
      { op: "markReadForThread", args: ["alice", "t1", "gone"] },
      { op: "markReadForThread", args: ["alice", "t1", null] },
      { op: "markReadForThread", args: ["alice", "t1", "m4"] },
      { op: "markReadForThread", args: ["alice", "t1", "m6"] },
      { op: "markReadForThread", args: ["alice", "t1", "m6", { excludeRoutineEvents: true }] },
      { op: "markReadForThread", args: ["alice", null, "m2"] },
      { op: "markUnreadForThread", args: ["alice", "t1", "m4"] },
      { op: "markUnreadForThread", args: ["alice", "t1", "gone"] },
      { op: "markUnreadForThread", args: ["alice", "t1", "m1"] },
      { op: "markUnreadForThread", args: ["alice", "t1", null] },
      { op: "markReadForThread", args: ["bob", "t1", ""] },
      { op: "markReadForThread", args: ["bob", "t1", "m7"] },
      { op: "listStates", args: ["alice", [{ id: "a1", threadId: "t1" }, { id: "a2", threadId: null }, { id: "7", threadId: "t1" }]] },
      { op: "listStates", args: ["alice", [{ id: "a1", threadId: "t1" }, { id: "a3", threadId: "t-none" }]] },
    ],
  },
  {
    name: "adopt",
    steps: [
      { op: "sql", args: [conversation] },
      { op: "sql", args: [[thread("t2", "a2"), message("t2", "n1", 1, "assistant")].join("\n")] },
      { op: "markReadForThread", args: ["local-user:acct", "t1", "m4"] },
      { op: "markReadForThread", args: ["local-user:acct", "t2", "n1"] },
      { op: "markReadForThread", args: ["member-1", "t2", null] },
      { op: "adoptMemberState", args: ["local-user:acct", "local-user:acct"] },
      { op: "adoptMemberState", args: ["local-user:acct", "member-1"] },
      { op: "adoptMemberState", args: ["nobody", "member-1"] },
      { op: "readStateForThread", args: ["member-1", "t1"] },
      { op: "readStateForThread", args: ["member-1", "t2"] },
    ],
  },
  {
    name: "baselines-and-gone-cursors",
    steps: [
      { op: "sql", args: [conversation] },
      { op: "sql", args: [[thread("t2", "a2"), message("t2", "n1", 1, "assistant"), message("t2", "n2", 2, "assistant")].join("\n")] },
      { op: "sql", args: ["INSERT INTO projection_thread_read_baselines (thread_id, through_message_id, initialized_at) VALUES ('t1', 'm2', '2026-01-01T00:00:00.000Z'), ('t2', 'gone', '2026-01-01T00:00:00.000Z');"] },
      { op: "readStateForThread", args: ["carol", "t1"] },
      { op: "readStateForThread", args: ["carol", "t2"] },
      { op: "markReadForThread", args: ["dave", "t1", "m4"] },
      { op: "sql", args: ["DELETE FROM projection_thread_messages WHERE message_id = 'm4';"] },
      { op: "readStateForThread", args: ["dave", "t1"] },
      { op: "sql", args: ["UPDATE projection_thread_reads SET through_message_id = '' WHERE member_id = 'dave';"] },
      { op: "readStateForThread", args: ["dave", "t1"] },
      { op: "sql", args: ["UPDATE projection_thread_reads SET through_message_id = NULL WHERE member_id = 'dave';"] },
      { op: "readStateForThread", args: ["dave", "t1"] },
    ],
  },
  {
    name: "snapshots",
    steps: [
      { op: "sql", args: [conversation] },
      { op: "readState", args: ["erin", snapshot(null, [["m1", "user"]])] },
      { op: "readState", args: ["erin", SNAP] },
      { op: "readState", args: ["erin", SNAP] },
      { op: "markRead", args: ["erin", SNAP, "m2"] },
      { op: "markRead", args: ["erin", SNAP, "m1"] },
      { op: "markRead", args: ["erin", SNAP, null] },
      { op: "markRead", args: ["erin", SNAP, "gone"] },
      { op: "markRead", args: ["erin", SNAP, "m5"] },
      { op: "markRead", args: ["erin", snapshot(null, []), "m5"] },
      { op: "markUnread", args: ["erin", SNAP] },
      { op: "markUnread", args: ["erin", snapshot(null, [])] },
      { op: "sql", args: ["INSERT INTO projection_thread_read_baselines (thread_id, through_message_id, initialized_at) VALUES ('t1', 'm9', '2026-01-01T00:00:00.000Z');"] },
      { op: "readState", args: ["frank", SNAP] },
      { op: "readState", args: ["gina", snapshot("t1", [])] },
      { op: "markReadForThread", args: ["hank", "t1", "m7"] },
      { op: "readState", args: ["hank", SNAP] },
    ],
  },
];

// ---------- the runner ----------

const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/gi;
const TIME = /\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z/g;

function normalizer() {
  const ids = new Map<string, number>();
  const text = (value: string) =>
    value
      .replace(UUID, (id) => {
        const key = id.toLowerCase();
        if (!ids.has(key)) ids.set(key, ids.size + 1);
        return `<uuid:${ids.get(key)}>`;
      })
      .replace(TIME, "<time>");
  const norm = (value: unknown): unknown => {
    if (typeof value === "string") return text(value);
    if (Array.isArray(value)) return value.map(norm);
    if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).map(([key, item]) => [text(key), norm(item)]));
    return value;
  };
  return norm;
}

async function runScenario(scenario: { name: string; steps: Step[] }) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "read-store-")));
  const userData = join(root, "userData");
  mkdirSync(userData, { recursive: true });
  const norm = normalizer();
  const db = new CodeBotDatabase(userData);
  const initialized = db.initialize() as unknown;
  if (Effect.isEffect(initialized)) await Effect.runPromise(initialized as Effect.Effect<unknown, unknown>);
  const reads = new ConversationReadStore(db);
  const connection = db.connection;
  let lastSequence = 0;
  const seenReceipts = new Set<string>();
  let previousReads = "";
  const steps: any[] = [];
  for (const step of scenario.steps) {
    const args = step.args ?? [];
    const entry: any = { op: step.op };
    if (step.args) entry.args = step.args;
    try {
      const result = runOp(step.op, args);
      entry.result = norm(result === undefined ? null : result);
    } catch (error) {
      const text = error instanceof Error ? error.message : String(error);
      entry.error = norm({ message: text, reference: errorReference(error) });
    }
    const events = connection
      .prepare("SELECT sequence, command_id, aggregate_type, aggregate_id, event_type, payload_json FROM orchestration_events WHERE sequence > ? ORDER BY sequence")
      .all(lastSequence) as any[];
    if (events.length > 0) lastSequence = Number(events[events.length - 1].sequence);
    entry.events = norm(events.map((row) => [row.command_id, row.aggregate_type, row.aggregate_id, row.event_type, JSON.parse(row.payload_json)]));
    const receipts = (connection.prepare("SELECT command_id, result_json FROM orchestration_command_receipts ORDER BY first_sequence, command_id").all() as any[]).filter(
      (row) => !seenReceipts.has(row.command_id),
    );
    for (const row of receipts) seenReceipts.add(row.command_id);
    entry.receipts = norm(receipts.map((row) => [row.command_id, JSON.parse(row.result_json)]));
    const rows = (connection.prepare("SELECT thread_id, member_id, through_message_id, updated_at FROM projection_thread_reads ORDER BY thread_id, member_id").all() as any[]).map(
      (row) => [row.thread_id, row.member_id, row.through_message_id, row.updated_at],
    );
    const raw = JSON.stringify(rows);
    if (raw !== previousReads) {
      previousReads = raw;
      entry.reads = norm(rows);
    }
    steps.push(entry);
  }
  db.close();
  rmSync(root, { recursive: true, force: true });
  return { name: scenario.name, steps };

  function runOp(op: string, args: any[]): unknown {
    switch (op) {
      case "sql":
        connection.exec(args[0]);
        return null;
      case "readStateForThread":
        return reads.readStateForThread(args[0], args[1], args[2]);
      case "markReadForThread":
        return reads.markReadForThread(args[0], args[1], args[2], args[3]);
      case "markUnreadForThread":
        return reads.markUnreadForThread(args[0], args[1], args[2], args[3]);
      case "adoptMemberState":
        return reads.adoptMemberState(args[0], args[1]);
      case "listStates":
        return reads.listStates(args[0], args[1], args[2]);
      case "readState":
        return reads.readState(args[0], args[1]);
      case "markRead":
        return reads.markRead(args[0], args[1], args[2], args[3]);
      case "markUnread":
        return reads.markUnread(args[0], args[1]);
      default:
        throw new Error(`unknown op ${op}`);
    }
  }
}

const recorded = [];
for (const scenario of scenarios) recorded.push(await runScenario(scenario));
const file = join(out, "read-store-scenarios.json");
writeFileSync(file, `${JSON.stringify({ generator: "crates/agent-host/tools/record-reads.ts", scenarios: recorded }, null, 1)}\n`);
console.log(`wrote ${file}: ${recorded.length} scenarios, ${recorded.reduce((sum, scenario) => sum + scenario.steps.length, 0)} steps`);
