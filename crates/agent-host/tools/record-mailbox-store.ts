// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Mailbox recorder (AGENT-MAILBOX). Records tests/fixtures/mailbox-store.json from the REAL MailboxStore (with its
// MailboxDeliveryGate and AttachmentFiles) on a REAL CodeBotDatabase in a temporary folder (no Electron). Each scenario
// starts from an empty folder; its steps are data, and the Rust replay (tests/mailbox_store.rs) runs the same steps on
// the Rust mailbox. After each step the file keeps:
//   result | error {message, reference}   the value, or the error as the app sees it (the cause of StoredStateFailure)
//   events, receipts                      the new rows of orchestration_events / orchestration_command_receipts
//   messages, deliveries, attachments,    the rows of the mailbox tables, as stored (the JSON columns as text), when
//   queueState, reactions, outbox, files  they changed, and every path under the folder
// The clock is fake: it starts at 1765000000000 and each step moves it by one second ("advance" moves it more), so the
// times are compared as they are. Each UUID is `<uuid:n>` (n in the order of first appearance) and the folder is
// `<root>`, on both sides.
// Arguments may hold `${name}` or `${name.key.0.key}`: a value saved by `save` (the whole argument when it is only the
// placeholder, else its text), and `${root}`.
// The races ("race"): each step of the list starts at once, in order (a step runs until it waits for the disk), then
// they all end. The ones here end the same way in any order of the disk work.
// Run from the repo root:  ~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/agent-host/tools/record-mailbox-store.ts
import { lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, readlinkSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

// ---- fake clock (before the app code loads) ----
const START = 1_765_000_000_000;
let now = START;
const RealDate = Date;
class FakeDate extends RealDate {
  constructor(...args: any[]) {
    if (args.length === 0) super(now);
    else super(...(args as [any]));
  }
  static now() {
    return now;
  }
}
(globalThis as any).Date = FakeDate;

const { Effect } = await import("effect");
const { MailboxStore } = await import("../../../src/backend/mailbox-store");
const { CodeBotDatabase } = await import("../../../src/backend/codebot-database");
const { errorReference } = await import("../../../packages/user-errors/src/reference");
const inputs = await import("../../../src/main/ipc/agent-inputs");

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/gi;
const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
const user = { kind: "user" };
const agent = (agentId: string) => ({ kind: "agent", agentId });
const send = (recipientAgentIds: string[], text: string, more: Record<string, unknown> = {}) => ({
  sender: user,
  recipientAgentIds,
  text,
  ...more,
});

type Step = { op: string; args?: unknown[]; save?: string };
const scenarios: Array<{ name: string; steps: Step[] }> = [
  {
    name: "order-and-dedup",
    steps: [
      { op: "start" },
      { op: "enqueue", args: [send(["a1"], "  hello  ", { idempotencyKey: "k1" })], save: "r1" },
      { op: "enqueue", args: [send(["a1"], "again", { idempotencyKey: "k1" })] },
      { op: "enqueue", args: [send(["a1", "a2", "a1"], "two")], save: "r2" },
      { op: "enqueue", args: [{ sender: agent("a2"), recipientAgentIds: ["a1"], text: "from a2", requesterIds: ["a9"] }], save: "r3" },
      { op: "enqueue", args: [send(["a1"], "no reply", { expectsReply: false, replyToMessageId: "${r1.messageId}" })], save: "r4" },
      { op: "listQueue", args: ["a1"] },
      { op: "listQueue", args: ["a2"] },
      { op: "queuedPositions" },
      { op: "receiptForKey", args: ["k1"] },
      { op: "receiptForKey", args: ["missing"] },
      { op: "enqueue", args: [send([], "nobody")] },
      { op: "enqueue", args: [send(["a1"], "   ")] },
      { op: "enqueue", args: [send(["a1"], "key", { idempotencyKey: "k".repeat(129) })] },
      { op: "enqueue", args: [send(["a".repeat(129)], "long id")] },
      { op: "enqueue", args: [send(["a1", "a2"], "task", { taskId: "t1" })] },
      { op: "enqueue", args: [send(["a1"], "gone", { draftIds: ["missing-draft"] })] },
      { op: "enqueue", args: [send(["a1"], "x".repeat(100_001))] },
      { op: "forgetIdempotencyKey", args: ["k1"] },
      { op: "enqueue", args: [send(["a1"], "after forget", { idempotencyKey: "k1" })], save: "r5" },
      { op: "nextQueued", args: ["a1"] },
      {
        op: "reorderQueue",
        args: ["a1", ["${r5.deliveries.0.id}", "${r4.deliveries.0.id}", "${r3.deliveries.0.id}", "${r2.deliveries.0.id}", "${r1.deliveries.0.id}"]],
      },
      { op: "listQueue", args: ["a1"] },
      { op: "nextQueued", args: ["a1"] },
      { op: "reorderQueue", args: ["a1", ["${r4.deliveries.0.id}", "${r3.deliveries.0.id}"]] },
      { op: "listQueue", args: ["a1"] },
      { op: "reorderQueue", args: ["a1", ["${r2.deliveries.1.id}"]] },
      { op: "reorderQueue", args: ["a1", ["missing"]] },
      { op: "cancel", args: ["a1", "${r3.deliveries.0.id}"] },
      { op: "cancel", args: ["a1", "${r3.deliveries.0.id}"] },
      { op: "cancel", args: ["a2", "${r1.deliveries.0.id}"] },
      { op: "listQueue", args: ["a1"] },
      { op: "listActiveQueues", args: [["a1", "a2", "zz"], {}] },
      { op: "setReaction", args: ["a1", "${r1.messageId}", { kind: "user" }, "thumbs-up"] },
      { op: "setReaction", args: ["a1", "${r1.messageId}", { kind: "user" }, null] },
      { op: "getDelivery", args: ["${r2.deliveries.1.id}"] },
      { op: "getDelivery", args: ["missing"] },
    ],
  },
  {
    name: "lifecycle-and-stop",
    steps: [
      { op: "start" },
      { op: "enqueue", args: [send(["a1"], "first")], save: "r1" },
      { op: "enqueue", args: [send(["a1"], "second")], save: "r2" },
      { op: "enqueue", args: [send(["a1"], "third")], save: "r3" },
      { op: "markStarting", args: ["${r1.deliveries.0.id}"] },
      { op: "listQueue", args: ["a1"] },
      { op: "nextQueued", args: ["a1"] },
      { op: "hasUnfinishedDelivery", args: ["a1"] },
      { op: "cancel", args: ["a1", "${r1.deliveries.0.id}"] },
      { op: "markRunning", args: ["${r1.deliveries.0.id}", "turn-1"] },
      { op: "findDeliveriesByTurn", args: ["a1", "turn-1"] },
      { op: "unresolvedDeliveries" },
      { op: "markTerminal", args: ["${r1.deliveries.0.id}", "interrupted", "Stopped: token sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789"] },
      { op: "markTerminal", args: ["${r1.deliveries.0.id}", "completed", null] },
      { op: "markStarting", args: ["${r2.deliveries.0.id}"] },
      { op: "restoreQueued", args: ["${r2.deliveries.0.id}"] },
      { op: "listQueue", args: ["a1"] },
      { op: "markStarting", args: ["${r2.deliveries.0.id}"] },
      { op: "markRunning", args: ["${r2.deliveries.0.id}", "turn-2"] },
      { op: "markSteering", args: ["${r3.deliveries.0.id}", "turn-2"] },
      { op: "listQueue", args: ["a1"] },
      { op: "restoreUnsteered", args: ["${r3.deliveries.0.id}", "turn-2"] },
      { op: "markTerminal", args: ["${r2.deliveries.0.id}", "failed", "The provider failed."] },
      { op: "listActiveQueues", args: [["a1"], { a1: "turn-2" }] },
      { op: "listActiveQueues", args: [["a1"], { a1: "turn-x" }] },
      { op: "markTerminal", args: ["${r3.deliveries.0.id}", "completed", null] },
      { op: "markStarting", args: ["missing"] },
      { op: "getDelivery", args: ["${r2.deliveries.0.id}"] },
    ],
  },
  {
    name: "restart-recovery",
    steps: [
      { op: "start" },
      { op: "enqueue", args: [send(["a1"], "running")], save: "r1" },
      { op: "enqueue", args: [send(["a1"], "starting")], save: "r2" },
      { op: "enqueue", args: [send(["a1"], "edited")], save: "r3" },
      { op: "enqueue", args: [send(["a2"], "other")], save: "r4" },
      { op: "markStarting", args: ["${r1.deliveries.0.id}"] },
      { op: "markRunning", args: ["${r1.deliveries.0.id}", "turn-1"] },
      { op: "markStarting", args: ["${r2.deliveries.0.id}"] },
      { op: "beginQueueEdit", args: ["a1", "${r3.deliveries.0.id}", "edit-1"] },
      { op: "agentsWithEditHolds" },
      { op: "start" },
      { op: "unresolvedDeliveries" },
      { op: "agentsWithEditHolds" },
      { op: "listQueue", args: ["a1"] },
      { op: "requeueAfterRestart", args: ["${r2.deliveries.0.id}", false] },
      { op: "requeueAfterRestart", args: ["${r2.deliveries.0.id}", false] },
      { op: "recoverAsInterrupted", args: ["${r1.deliveries.0.id}", "The app restarted."] },
      { op: "listQueue", args: ["a1"] },
      { op: "nextQueued", args: ["a1"] },
      { op: "advance", args: [600_001] },
      { op: "agentsWithEditHolds" },
      { op: "nextQueued", args: ["a1"] },
      { op: "start" },
      { op: "listQueue", args: ["a1"] },
      { op: "listActiveQueues", args: [["a1", "a2"], {}] },
      { op: "deleteAgentData", args: ["a1", []] },
      { op: "listQueue", args: ["a1"] },
      { op: "start" },
      { op: "listActiveQueues", args: [["a1", "a2"], {}] },
    ],
  },
  {
    name: "attachments-and-edits",
    steps: [
      { op: "start" },
      { op: "writeFile", args: ["src/notes.txt", "alpha"] },
      { op: "writeBase64", args: ["src/pixel.png", PNG] },
      { op: "writeFile", args: ["src/more.md", "# more"] },
      { op: "prepareAttachments", args: [["${root}/src/notes.txt", "${root}/src/pixel.png"]], save: "d1" },
      { op: "enqueue", args: [send(["a1", "a2"], "see the files", { draftIds: ["${d1.0.id}", "${d1.1.id}"] })], save: "r1" },
      { op: "enqueue", args: [send(["a1"], "reuse", { draftIds: ["${d1.0.id}"] })] },
      { op: "listQueue", args: ["a1"], save: "q1" },
      { op: "beginQueueEdit", args: ["a1", "${r1.deliveries.0.id}", "edit-1"] },
      { op: "beginQueueEdit", args: ["a1", "${r1.deliveries.0.id}", "edit-2"] },
      { op: "prepareAttachments", args: [["${root}/src/more.md"]], save: "d2" },
      { op: "retainQueueEditAttachments", args: ["a1", "${r1.deliveries.0.id}", "edit-1", ["${d2.0.id}"]] },
      { op: "enqueue", args: [send(["a1"], "owned by the edit", { draftIds: ["${d2.0.id}"] })] },
      { op: "listQueue", args: ["a1"] },
      {
        op: "updateQueuedMessage",
        args: ["a1", "${r1.deliveries.0.id}", "edited", ["missing-attachment"], [], "edit-1"],
      },
      {
        op: "updateQueuedMessage",
        args: ["a1", "${r1.deliveries.0.id}", " edited text ", ["${q1.deliveries.0.attachments.1.id}"], ["${d2.0.id}"], "edit-1", { id: "member-1", name: "Ada" }],
      },
      {
        op: "updateQueuedMessage",
        args: ["a1", "${r1.deliveries.0.id}", "edited text", [], ["${d2.0.id}"], "edit-1", { id: "member-1", name: "Ada" }],
      },
      { op: "matchesFinishedQueueSave", args: ["a1", "${r1.deliveries.0.id}", "edit-1", " edited text ", ["${q1.deliveries.0.attachments.1.id}"], ["${d2.0.id}"]] },
      { op: "finishedQueueEditAction", args: ["a1", "${r1.deliveries.0.id}", "edit-1"] },
      { op: "finishQueueEdit", args: ["a1", "${r1.deliveries.0.id}", "edit-1"] },
      { op: "listQueue", args: ["a1"] },
      { op: "listQueue", args: ["a2"] },
      { op: "beginQueueEdit", args: ["a2", "${r1.deliveries.1.id}", "edit-3"] },
      { op: "cancel", args: ["a2", "${r1.deliveries.1.id}"] },
      { op: "finishQueueEdit", args: ["a2", "${r1.deliveries.1.id}", "edit-3"] },
      { op: "finishedQueueEditAction", args: ["a2", "${r1.deliveries.1.id}", "edit-3"] },
      { op: "cancel", args: ["a2", "${r1.deliveries.1.id}"] },
      { op: "prepareAttachments", args: [["${root}/src/notes.txt"]], save: "d3" },
      { op: "discardDraft", args: ["${d3.0.id}"] },
      { op: "discardDraft", args: ["${d3.0.id}"] },
      { op: "deleteAgentData", args: ["a1", []] },
      { op: "deleteAgentData", args: ["a2", []] },
    ],
  },
  {
    name: "races",
    steps: [
      { op: "start" },
      { op: "writeFile", args: ["src/slow.txt", "slow"] },
      { op: "prepareAttachments", args: [["${root}/src/slow.txt"]], save: "d1" },
      {
        op: "race",
        args: [[
          { op: "enqueue", args: [send(["a1"], "slow send", { draftIds: ["${d1.0.id}"] })] },
          { op: "enqueue", args: [send(["a1"], "fast send")] },
        ]],
      },
      { op: "listQueue", args: ["a1"] },
      {
        op: "race",
        args: [[
          { op: "enqueue", args: [send(["a1"], "same key", { idempotencyKey: "same" })] },
          { op: "enqueue", args: [send(["a1"], "same key twice", { idempotencyKey: "same" })] },
        ]],
      },
      { op: "writeFile", args: ["src/late.txt", "late"] },
      { op: "prepareAttachments", args: [["${root}/src/late.txt"]], save: "d2" },
      {
        op: "race",
        args: [[
          { op: "enqueue", args: [send(["a2"], "to a deleted agent", { draftIds: ["${d2.0.id}"] })] },
          { op: "block", args: ["a2"] },
        ]],
      },
      { op: "enqueue", args: [send(["a2"], "while blocked")] },
      { op: "release", args: ["a2"] },
      { op: "enqueue", args: [send(["a2"], "after release")], save: "r2" },
      { op: "listQueue", args: ["a2"] },
      { op: "writeFile", args: ["src/edit.txt", "edit"] },
      { op: "beginQueueEdit", args: ["a2", "${r2.deliveries.0.id}", "edit-1"] },
      { op: "prepareAttachments", args: [["${root}/src/edit.txt"]], save: "d3" },
      {
        op: "race",
        args: [[
          { op: "updateQueuedMessage", args: ["a2", "${r2.deliveries.0.id}", "edited", [], ["${d3.0.id}"], "edit-1"] },
          { op: "cancelNow", args: ["a2", "${r2.deliveries.0.id}"] },
          { op: "beginQueueEdit", args: ["a2", "${r2.deliveries.0.id}", "edit-2"] },
          { op: "updateQueuedMessage", args: ["a2", "${r2.deliveries.0.id}", "again", [], [], "edit-1"] },
        ]],
      },
      { op: "listQueue", args: ["a2"] },
      { op: "markStarting", args: ["${r2.deliveries.0.id}"] },
      {
        op: "race",
        args: [[
          { op: "markRunning", args: ["${r2.deliveries.0.id}", "turn-1"] },
          { op: "markTerminal", args: ["${r2.deliveries.0.id}", "interrupted", "Stopped."] },
          { op: "cancel", args: ["a2", "${r2.deliveries.0.id}"] },
        ]],
      },
      { op: "listActiveQueues", args: [["a1", "a2"], {}] },
    ],
  },
];

function normalizer(root: string) {
  const ids = new Map<string, number>();
  const text = (value: string) =>
    value
      .split(root)
      .join("<root>")
      .replace(UUID, (id) => {
        const key = id.toLowerCase();
        if (!ids.has(key)) ids.set(key, ids.size + 1);
        return `<uuid:${ids.get(key)}>`;
      });
  const norm = (value: unknown): unknown => {
    if (typeof value === "string") return text(value);
    if (Array.isArray(value)) return value.map(norm);
    if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).map(([key, item]) => [text(key), norm(item)]));
    return value;
  };
  return norm;
}

function listFiles(root: string): string[] {
  const found: string[] = [];
  const walk = (folder: string, prefix: string) => {
    for (const name of readdirSync(folder).sort()) {
      const path = join(folder, name);
      const relative = prefix ? `${prefix}/${name}` : name;
      if (relative.startsWith("userData/codebot.db")) continue;
      const stats = lstatSync(path);
      const mode = (stats.mode & 0o777).toString(8);
      if (stats.isSymbolicLink()) found.push(`${relative} -> ${readlinkSync(path)}`);
      else if (stats.isDirectory()) {
        found.push(`${relative}/ ${mode}`);
        walk(path, relative);
      } else {
        const bytes = readFileSync(path);
        const shown = bytes.length <= 400 && !bytes.includes(0) ? JSON.stringify(bytes.toString("utf8")) : `${bytes.length} bytes`;
        found.push(`${relative} ${mode} ${shown}`);
      }
    }
  };
  walk(root, "");
  return found;
}

/// The plain JSON of a result: a Map is an object, a Set a list, undefined null.
function plain(value: unknown): unknown {
  if (value === undefined) return null;
  if (value instanceof Map) return Object.fromEntries([...value.entries()].map(([key, item]) => [key, plain(item)]));
  if (value instanceof Set) return [...value].map(plain);
  if (Array.isArray(value)) return value.map(plain);
  if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, plain(item)]));
  return value;
}

/// The SQL of each recorded table: one JSON list per row (the same text on both sides).
export const TABLES: Record<string, string> = {
  messages:
    "SELECT json_array(message_id, sender_kind, sender_agent_id, text, reply_to_message_id, created_at, message_json) FROM projection_mailbox_messages ORDER BY created_at, text, message_id",
  deliveries:
    "SELECT json_array(d.delivery_id, d.message_id, d.recipient_agent_id, d.status, d.turn_id, d.error, d.created_at, d.delivery_json) FROM projection_deliveries d JOIN projection_mailbox_messages m ON m.message_id = d.message_id ORDER BY d.created_at, m.text, d.recipient_agent_id",
  attachments:
    "SELECT json_array(attachment_id, owner_kind, owner_id, name, path, metadata_json, created_at) FROM projection_attachments ORDER BY created_at, owner_kind, name, path",
  queueState: "SELECT json_array(agent_id, paused, metadata_json) FROM projection_queue_state ORDER BY agent_id",
  reactions:
    "SELECT json_array(agent_id, message_id, emoji, actor_kind, actor_agent_id, updated_at) FROM projection_reactions ORDER BY agent_id, updated_at, emoji",
  outbox: "SELECT json_array(path, reason, created_at, attempts, last_error) FROM file_deletion_outbox ORDER BY path",
};

async function runEffect(effect: any): Promise<unknown> {
  const result: any = await Effect.runPromise(Effect.result(effect));
  if (result._tag === "Failure") {
    const failure = result.failure;
    throw failure && typeof failure === "object" && "cause" in failure ? failure.cause : failure;
  }
  return result.success;
}

function errorOf(failed: unknown) {
  const message = failed instanceof Error ? failed.message : String(failed);
  return { message, reference: errorReference(failed) ?? null };
}

async function runScenario(scenario: { name: string; steps: Step[] }) {
  now = START;
  const root = realpathSync(mkdtempSync(join(tmpdir(), "mailbox-store-")));
  const userData = join(root, "userData");
  const shared = join(root, "shared");
  mkdirSync(userData, { recursive: true });
  const norm = normalizer(root);
  const saved = new Map<string, unknown>();
  const lookup = (path: string): unknown => {
    const [name, ...keys] = path.split(".");
    let value: any = saved.get(name as string);
    for (const key of keys) value = value?.[key];
    return value;
  };
  const fill = (value: unknown): any => {
    if (typeof value === "string") {
      if (value === "${root}") return root;
      const whole = /^\$\{([a-z0-9]+(?:\.[A-Za-z0-9]+)*)\}$/.exec(value);
      if (whole && whole[1] !== "root") return lookup(whole[1] as string);
      return value.replace(/\$\{root\}/g, root).replace(/\$\{([a-z0-9]+(?:\.[A-Za-z0-9]+)*)\}/g, (_, path) => String(lookup(path)));
    }
    if (Array.isArray(value)) return value.map(fill);
    if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, fill(item)]));
    return value;
  };
  let db: any = null;
  let store: any = null;
  const releases = new Map<string, () => void>();
  let lastSequence = 0;
  const seenReceipts = new Set<string>();
  let previous: Record<string, string> = {};
  const steps: any[] = [];

  /// Starts one step: a sync method runs now; an Effect runs until it waits.
  function begin(op: string, args: any[]): Promise<unknown> {
    try {
      const value = call(op, args);
      if (value instanceof Promise) return value;
      if (Effect.isEffect(value)) return runEffect(value);
      return Promise.resolve(value);
    } catch (error) {
      return Promise.reject(error);
    }
  }

  function call(op: string, args: any[]): unknown {
    const path = (relative: string) => join(root, relative);
    switch (op) {
      case "start":
        return (async () => {
          db?.close();
          releases.clear();
          db = new CodeBotDatabase(userData);
          store = new MailboxStore(userData, shared, db);
          await runEffect(store.initialize());
          return null;
        })();
      case "advance":
        now += args[0];
        return null;
      case "writeFile":
        mkdirSync(dirname(path(args[0])), { recursive: true });
        writeFileSync(path(args[0]), args[1]);
        return null;
      case "writeBase64":
        mkdirSync(dirname(path(args[0])), { recursive: true });
        writeFileSync(path(args[0]), Buffer.from(args[1], "base64"));
        return null;
      case "block":
        releases.set(args[0], store.blockAgentDeliveries(args[0]));
        return null;
      case "release":
        releases.get(args[0])?.();
        releases.delete(args[0]);
        return null;
      case "listActiveQueues":
        return store.listActiveQueues(args[0], new Map(Object.entries(args[1])));
      case "race":
        return (async () => {
          const started = (args[0] as Step[]).map((step) => begin(step.op, fill(step.args ?? [])));
          const settled = await Promise.allSettled(started);
          return settled.map((outcome) =>
            outcome.status === "fulfilled" ? { result: plain(outcome.value) } : { error: errorOf(outcome.reason) },
          );
        })();
      default:
        if (typeof store?.[op] !== "function") throw new Error(`unknown op ${op}`);
        return store[op](...args);
    }
  }

  for (const step of scenario.steps) {
    if (step.op !== "advance") now += 1_000;
    const args = step.op === "race" ? (step.args ?? []) : fill(step.args ?? []);
    const entry: any = { op: step.op };
    if (step.args) entry.args = step.args;
    if (step.save) entry.save = step.save;
    let result: unknown;
    let failed: unknown;
    let threw = false;
    try {
      result = plain(await begin(step.op, args));
    } catch (error) {
      threw = true;
      failed = error;
    }
    if (threw) entry.error = norm(errorOf(failed));
    else {
      entry.result = norm(result);
      if (step.save) saved.set(step.save, result);
    }
    if (db) {
      const connection = db.connection ?? db.core?.connection;
      const events = connection
        .prepare(
          "SELECT sequence, json_array(command_id, aggregate_type, aggregate_id, event_type, payload_json) AS row FROM orchestration_events WHERE sequence > ? ORDER BY sequence",
        )
        .all(lastSequence) as any[];
      if (events.length > 0) lastSequence = Number(events[events.length - 1].sequence);
      entry.events = norm(events.map((row) => JSON.parse(row.row)));
      const receipts = (
        connection.prepare("SELECT command_id, json_array(command_id, result_json) AS row FROM orchestration_command_receipts ORDER BY first_sequence, command_id").all() as any[]
      ).filter((row) => !seenReceipts.has(row.command_id));
      for (const row of receipts) seenReceipts.add(row.command_id);
      entry.receipts = norm(receipts.map((row) => JSON.parse(row.row)));
      const snapshot: Record<string, unknown> = {};
      for (const [key, sql] of Object.entries(TABLES))
        snapshot[key] = (connection.prepare(sql).all() as any[]).map((row) => JSON.parse(Object.values(row)[0] as string));
      snapshot.files = listFiles(root);
      for (const [key, value] of Object.entries(snapshot)) {
        const raw = JSON.stringify(value);
        if (previous[key] === raw) continue;
        previous[key] = raw;
        entry[key] = norm(value);
      }
    }
    steps.push(entry);
  }
  db?.close();
  rmSync(root, { recursive: true, force: true });
  return { name: scenario.name, steps };
}

// The payload decoders of the six queue channels (the `local` branch of each `scopedHandler`).
const DECODERS: Record<string, (value: unknown) => unknown> = {
  "agent:list-queue": inputs.parseAgentId,
  "agent:list-active-queues": inputs.parseAgentIdList,
  "agent:cancel-queued-message": inputs.parseCancelQueuedMessage,
  "agent:edit-queued-message": inputs.parseQueueEdit,
  "agent:update-queued-message": inputs.parseUpdateQueuedMessage,
  "agent:reorder-queue": inputs.parseReorderQueue,
};
const long = "x".repeat(129);
const ids = (count: number) => Array.from({ length: count }, (_, index) => `id-${index}`);
const save = (more: Record<string, unknown>) => ({ agentId: "a1", action: "save", deliveryId: "d1", editId: "e1", text: "t", keepAttachmentIds: [], attachmentDraftIds: [], ...more });
const update = (more: Record<string, unknown>) => ({ agentId: "a1", deliveryId: "d1", text: "t", keepAttachmentIds: [], attachmentDraftIds: [], ...more });
const DECODER_CASES: Array<[string, unknown]> = [
  ["agent:list-queue", "a1"],
  ["agent:list-queue", ""],
  ["agent:list-queue", " \t"],
  ["agent:list-queue", 5],
  ["agent:list-queue", long],
  ["agent:list-queue", null],
  ["agent:list-active-queues", ["a1", "a2"]],
  ["agent:list-active-queues", []],
  ["agent:list-active-queues", ["a1", "a1"]],
  ["agent:list-active-queues", "a1"],
  ["agent:list-active-queues", [1]],
  ["agent:list-active-queues", [""]],
  ["agent:list-active-queues", [long]],
  ["agent:list-active-queues", ids(1000)],
  ["agent:list-active-queues", ids(1001)],
  ["agent:cancel-queued-message", { agentId: "a1", deliveryId: "d1", extra: true }],
  ["agent:cancel-queued-message", []],
  ["agent:cancel-queued-message", null],
  ["agent:cancel-queued-message", { agentId: "a1" }],
  ["agent:cancel-queued-message", { deliveryId: "d1" }],
  ["agent:cancel-queued-message", { agentId: " ", deliveryId: "d1" }],
  ["agent:cancel-queued-message", { agentId: "a1", deliveryId: long }],
  ["agent:edit-queued-message", { agentId: "a1", action: "begin", deliveryId: "d1", editId: "e1", text: "dropped" }],
  ["agent:edit-queued-message", { agentId: "a1", action: "cancel", deliveryId: "d1", editId: "e1" }],
  ["agent:edit-queued-message", { agentId: "a1", action: "retain-attachments", deliveryId: "d1", editId: "e1", attachmentDraftIds: ids(10) }],
  ["agent:edit-queued-message", { agentId: "a1", action: "retain-attachments", deliveryId: "d1", editId: "e1", attachmentDraftIds: ids(11) }],
  ["agent:edit-queued-message", { agentId: "a1", action: "retain-attachments", deliveryId: "d1", editId: "e1", attachmentDraftIds: [""] }],
  ["agent:edit-queued-message", save({ keepAttachmentIds: ["k1"], attachmentDraftIds: ["d1"] })],
  ["agent:edit-queued-message", save({ keepAttachmentIds: ids(5), attachmentDraftIds: ids(6) })],
  ["agent:edit-queued-message", save({ text: "y".repeat(100_001) })],
  ["agent:edit-queued-message", save({ text: 5 })],
  ["agent:edit-queued-message", save({ keepAttachmentIds: undefined })],
  ["agent:edit-queued-message", save({ action: "other" })],
  ["agent:edit-queued-message", save({ editId: "" })],
  ["agent:edit-queued-message", save({ deliveryId: long })],
  ["agent:edit-queued-message", save({ agentId: undefined })],
  ["agent:edit-queued-message", save({ agentId: undefined, deliveryId: undefined })],
  ["agent:edit-queued-message", "save"],
  ["agent:update-queued-message", update({})],
  ["agent:update-queued-message", update({ text: 5 })],
  ["agent:update-queued-message", update({ text: "z".repeat(100_001) })],
  ["agent:update-queued-message", update({ keepAttachmentIds: ["k", "k"] })],
  ["agent:update-queued-message", update({ attachmentDraftIds: "d" })],
  ["agent:update-queued-message", update({ attachmentDraftIds: ids(33) })],
  ["agent:update-queued-message", update({ text: "  ", keepAttachmentIds: [] })],
  ["agent:update-queued-message", update({ text: "  ", keepAttachmentIds: ["k1"] })],
  ["agent:update-queued-message", update({ agentId: undefined })],
  ["agent:update-queued-message", update({ agentId: undefined, text: "  " })],
  ["agent:update-queued-message", update({ deliveryId: long })],
  ["agent:update-queued-message", null],
  ["agent:reorder-queue", { agentId: "a1", deliveryIds: ["d1", "d2"] }],
  ["agent:reorder-queue", { agentId: "a1", deliveryIds: ["d1"], taskId: "t1" }],
  ["agent:reorder-queue", { agentId: "a1", deliveryIds: ["d1"], taskId: "" }],
  ["agent:reorder-queue", { agentId: "a1", deliveryIds: ["d1"], taskId: null }],
  ["agent:reorder-queue", { agentId: "a1", deliveryIds: ["d1", "d1"] }],
  ["agent:reorder-queue", { agentId: "a1", deliveryIds: ids(101) }],
  ["agent:reorder-queue", { deliveryIds: "x" }],
  ["agent:reorder-queue", 7],
];
const decoders = DECODER_CASES.map(([method, payload]) => {
  try {
    return { method, payload, value: plain((DECODERS[method] as (value: unknown) => unknown)(payload)) };
  } catch (error) {
    return { method, payload, error: (error as Error).message };
  }
});

const recorded = [];
for (const scenario of scenarios) recorded.push(await runScenario(scenario));
writeFileSync(join(out, "mailbox-store.json"), `${JSON.stringify({ tables: TABLES, decoders, scenarios: recorded }, null, 1)}\n`);
console.log(`recorded ${recorded.length} scenarios, ${recorded.reduce((sum, scenario) => sum + scenario.steps.length, 0)} steps`);
