// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Mailbox recorder (AGENT-MAILBOX). Records tests/fixtures/mailbox-store.json (and mailbox-host.json, the scenarios of
// `layout: "host"`: the AgentService methods and the queue channels over the mailbox) from the REAL MailboxStore (with its
// MailboxDeliveryGate and AttachmentFiles) on a REAL CodeBotDatabase in a temporary folder (no Electron). Each scenario
// starts from an empty folder; its steps are data, and the Rust replay (tests/mailbox_store.rs) runs the same steps on
// the Rust mailbox. After each step the file keeps:
//   result | error {message, reference}   the value, or the error as the app sees it (the cause of StoredStateFailure)
//   events, receipts                      the new rows of orchestration_events / orchestration_command_receipts
//   messages, deliveries, attachments,    the rows of the mailbox tables, as stored (the JSON columns as text), when
//   queueState, reactions, outbox, files  they changed, and every path under the folder
//   emitted, drains, threadRequests       (host scenarios) the events of the mailbox sync, the drains asked for and
//                                          the agents whose thread requests changed, when there are any
// The clock is fake: it starts at 1765000000000 and each step moves it by one second ("advance" moves it more), so the
// times are compared as they are. Each UUID is `<uuid:n>` (n in the order of first appearance) and the folder is
// `<root>`, on both sides.
// Arguments may hold `${name}` or `${name.key.0.key}`: a value saved by `save` (the whole argument when it is only the
// placeholder, else its text), and `${root}`.
// The races ("race"): each step of the list starts at once, in order (a step runs until it waits for the disk), then
// they all end. The ones here end the same way in any order of the disk work.
// Run from the repo root:  ~/Developer/heavy-lock.sh ~/.bun/bin/bun crates/agent-host/tools/record-mailbox-store.ts

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  chmodSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  readlinkSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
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
const { MailboxSync } = await import("../../../src/backend/agent/mailbox-sync");
const { QueueControls } = await import("../../../src/backend/agent/queue-controls");
const { CodeBotDatabase } = await import("../../../src/backend/codebot-database");
const { errorReference } = await import("../../../packages/user-errors/src/reference");
const inputs = await import("../../../src/main/ipc/agent-inputs");

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/gi;
const SAVE_HASH = /("saveHash":")([0-9a-f]{64})"/g;
const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
const user = { kind: "user" };
const agent = (agentId: string) => ({ kind: "agent", agentId });
const send = (recipientAgentIds: string[], text: string, more: Record<string, unknown> = {}) => ({
  sender: user,
  recipientAgentIds,
  text,
  ...more,
});

// ---- data of an older app (migrations of existing data) ----
// `queueSaveHash` of mailbox-store.ts, for a stored edit outcome; `matchesFinishedQueueSave` proves it is the same.
const saveHash = (text: string, keep: string[], drafts: string[]) =>
  createHash("sha256")
    .update(JSON.stringify([text, keep, drafts]))
    .digest("hex");
const ODD_TEXT = 'Grüße "quoted" \\ back\u0001 tab\t 🧪   end';
const T = (second: number) => new RealDate(Date.UTC(2025, 0, 2, 3, 4, second)).toISOString();
const fileOf = (id: string, name: string, path: string, more: Record<string, unknown> = {}) => ({
  id,
  name,
  size: 4,
  kind: "file",
  mimeType: "text/plain",
  previewKind: "text",
  path,
  sha256: createHash("sha256").update("data").digest("hex"),
  ...more,
});
// Version 1: the `bot` names of an older app, no `queueOrder`, no `generatedAttachments`, reactions without an actor,
// `replyToMessageId: ""`, a routine name over the limit (cut before a split surrogate pair), a bad `senderMember`.
const LEGACY_V1 = {
  version: 1,
  messages: [
    {
      id: "m1",
      sender: { kind: "user" },
      senderMember: { id: "member-1", name: "Ada" },
      text: "legacy hello",
      attachments: [],
      replyToMessageId: "",
      createdAt: T(1),
    },
    {
      id: "m2",
      sender: { kind: "bot", botId: "a2" },
      text: "legacy request",
      attachments: [],
      replyToMessageId: null,
      createdAt: T(2),
    },
    {
      id: "m3",
      sender: {
        kind: "routine",
        routineId: "r1",
        runId: "run-1",
        routineName: `${"R".repeat(79)}🧪 tail`,
        scheduledFor: T(0),
      },
      text: "routine run",
      attachments: [],
      replyToMessageId: null,
      createdAt: T(3),
    },
    {
      id: "m4",
      sender: { kind: "user" },
      senderMember: { id: "", name: "nobody" },
      text: "with file",
      attachments: [fileOf("att-1", "notes.txt", "${root}/shared/Transfers/m4/notes.txt")],
      replyToMessageId: null,
      createdAt: T(4),
    },
    {
      id: "m5",
      sender: { kind: "bot", botId: "a1" },
      text: "legacy answer",
      attachments: [],
      replyToMessageId: "m2",
      expectsReply: false,
      createdAt: T(5),
    },
  ],
  deliveries: [
    { id: "d1", messageId: "m1", recipientBotId: "a1", status: "queued", turnId: null, error: null, createdAt: T(1) },
    {
      id: "d2",
      messageId: "m2",
      recipientBotId: "a1",
      status: "running",
      turnId: "turn-old",
      error: null,
      createdAt: T(2),
    },
    {
      id: "d3",
      messageId: "m3",
      recipientAgentId: "a1",
      queueOrder: 7,
      status: "completed",
      turnId: "turn-r",
      error: null,
      createdAt: T(3),
    },
    {
      id: "d4",
      messageId: "m4",
      recipientAgentId: "a1",
      status: "queued",
      turnId: null,
      error: null,
      createdAt: T(4),
      finishedEditOutcomes: {
        "edit-old": { action: "save", saveHash: saveHash(ODD_TEXT, ["att-1"], ["draft-x"]) },
        "edit-empty": { action: "save", saveHash: saveHash("", [], []) },
        "edit-cancel": { action: "cancel" },
      },
    },
    { id: "d5", messageId: "m1", recipientAgentId: "a2", status: "queued", turnId: null, error: null, createdAt: T(1) },
    { id: "d6", messageId: "m5", recipientBotId: "a2", status: "starting", turnId: null, error: null, createdAt: T(5) },
    {
      id: "d7",
      messageId: "m4",
      recipientAgentId: "a3",
      status: "queued",
      editId: "edit-live",
      turnId: null,
      error: null,
      createdAt: T(4),
    },
  ],
  drafts: [
    {
      ...fileOf("draft-keep", "keep.txt", "${root}/userData/attachment-drafts/draft-keep/keep.txt"),
      preserveOnRestart: true,
      createdAt: T(6),
    },
    { ...fileOf("draft-drop", "drop.txt", "${root}/userData/attachment-drafts/draft-drop/drop.txt"), createdAt: T(6) },
    {
      ...fileOf("draft-edit", "edit.txt", "${root}/userData/attachment-drafts/draft-edit/edit.txt"),
      ownerEditId: "edit-live",
      createdAt: T(6),
    },
  ],
  pausedBotIds: ["a3"],
  idempotency: { "legacy-key": "m1", "gone-key": "m-missing" },
  reactions: [
    { botId: "a1", messageId: "m1", emoji: "👍", updatedAt: T(7) },
    { agentId: "a1", messageId: "m2", emoji: "🎉", actor: { kind: "bot", botId: "a2" }, updatedAt: T(8) },
  ],
};
// Version 2: generated files of an older app (`ownerBotId`), an agent reaction, queue orders kept.
const LEGACY_V2 = {
  version: 2,
  messages: [
    {
      id: "g1",
      sender: { kind: "agent", agentId: "a1" },
      text: "made a file",
      attachments: [],
      replyToMessageId: null,
      createdAt: T(10),
    },
  ],
  deliveries: [
    {
      id: "gd1",
      messageId: "g1",
      recipientAgentId: "a2",
      queueOrder: 3,
      status: "completed",
      turnId: "turn-g",
      error: null,
      createdAt: T(10),
    },
  ],
  drafts: [],
  generatedAttachments: [
    fileOf("gen-1", "chart.txt", "${root}/userData/generated/gen-1/chart.txt", {
      ownerBotId: "a1",
      ownerThreadId: null,
    }),
    fileOf("gen-2", "old.txt", "${root}/userData/generated/gen-2/old.txt", {
      ownerAgentId: "a1",
      ownerThreadId: "thread-1",
      deletedAt: T(11),
    }),
  ],
  pausedAgentIds: [],
  idempotency: {},
  reactions: [
    { agentId: "a2", messageId: "g1", emoji: "❤️", actor: { kind: "agent", agentId: "a1" }, updatedAt: T(12) },
  ],
};
const LEGACY_EMPTY_V3 = {
  version: 3,
  messages: [],
  deliveries: [],
  drafts: [],
  generatedAttachments: [],
  pausedAgentIds: [],
  idempotency: {},
  reactions: [],
};

type Step = { op: string; args?: unknown[]; save?: string };
// `layout: "host"`: the folders of the agent host (the shared folder is `home/CodeBot/Shared`, as the store's
// `codebotRoot`); the Rust replay runs such a scenario on a whole `AgentHost` and calls the `service.*` steps through
// its `AgentService`.
type Scenario = { name: string; layout?: "host"; steps: Step[] };
const scenarios: Scenario[] = [
  {
    name: "order-and-dedup",
    steps: [
      { op: "start" },
      { op: "enqueue", args: [send(["a1"], "  hello  ", { idempotencyKey: "k1" })], save: "r1" },
      { op: "enqueue", args: [send(["a1"], "again", { idempotencyKey: "k1" })] },
      { op: "enqueue", args: [send(["a1", "a2", "a1"], "two")], save: "r2" },
      {
        op: "enqueue",
        args: [{ sender: agent("a2"), recipientAgentIds: ["a1"], text: "from a2", requesterIds: ["a9"] }],
        save: "r3",
      },
      {
        op: "enqueue",
        args: [send(["a1"], "no reply", { expectsReply: false, replyToMessageId: "${r1.messageId}" })],
        save: "r4",
      },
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
        args: [
          "a1",
          [
            "${r5.deliveries.0.id}",
            "${r4.deliveries.0.id}",
            "${r3.deliveries.0.id}",
            "${r2.deliveries.0.id}",
            "${r1.deliveries.0.id}",
          ],
        ],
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
      {
        op: "markTerminal",
        args: [
          "${r1.deliveries.0.id}",
          "interrupted",
          "Stopped: token sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789",
        ],
      },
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
      {
        op: "enqueue",
        args: [send(["a1", "a2"], "see the files", { draftIds: ["${d1.0.id}", "${d1.1.id}"] })],
        save: "r1",
      },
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
        args: [
          "a1",
          "${r1.deliveries.0.id}",
          " edited text ",
          ["${q1.deliveries.0.attachments.1.id}"],
          ["${d2.0.id}"],
          "edit-1",
          { id: "member-1", name: "Ada" },
        ],
      },
      {
        op: "updateQueuedMessage",
        args: [
          "a1",
          "${r1.deliveries.0.id}",
          "edited text",
          [],
          ["${d2.0.id}"],
          "edit-1",
          { id: "member-1", name: "Ada" },
        ],
      },
      {
        op: "matchesFinishedQueueSave",
        args: [
          "a1",
          "${r1.deliveries.0.id}",
          "edit-1",
          " edited text ",
          ["${q1.deliveries.0.attachments.1.id}"],
          ["${d2.0.id}"],
        ],
      },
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
        args: [
          [
            { op: "enqueue", args: [send(["a1"], "slow send", { draftIds: ["${d1.0.id}"] })] },
            { op: "enqueue", args: [send(["a1"], "fast send")] },
          ],
        ],
      },
      { op: "listQueue", args: ["a1"] },
      {
        op: "race",
        args: [
          [
            { op: "enqueue", args: [send(["a1"], "same key", { idempotencyKey: "same" })] },
            { op: "enqueue", args: [send(["a1"], "same key twice", { idempotencyKey: "same" })] },
          ],
        ],
      },
      { op: "writeFile", args: ["src/late.txt", "late"] },
      { op: "prepareAttachments", args: [["${root}/src/late.txt"]], save: "d2" },
      {
        op: "race",
        args: [
          [
            { op: "enqueue", args: [send(["a2"], "to a deleted agent", { draftIds: ["${d2.0.id}"] })] },
            { op: "block", args: ["a2"] },
          ],
        ],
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
        args: [
          [
            {
              op: "updateQueuedMessage",
              args: ["a2", "${r2.deliveries.0.id}", "edited", [], ["${d3.0.id}"], "edit-1"],
            },
            { op: "cancelNow", args: ["a2", "${r2.deliveries.0.id}"] },
            { op: "beginQueueEdit", args: ["a2", "${r2.deliveries.0.id}", "edit-2"] },
            { op: "updateQueuedMessage", args: ["a2", "${r2.deliveries.0.id}", "again", [], [], "edit-1"] },
          ],
        ],
      },
      { op: "listQueue", args: ["a2"] },
      { op: "markStarting", args: ["${r2.deliveries.0.id}"] },
      {
        op: "race",
        args: [
          [
            { op: "markRunning", args: ["${r2.deliveries.0.id}", "turn-1"] },
            { op: "markTerminal", args: ["${r2.deliveries.0.id}", "interrupted", "Stopped."] },
            { op: "cancel", args: ["a2", "${r2.deliveries.0.id}"] },
          ],
        ],
      },
      { op: "listActiveQueues", args: [["a1", "a2"], {}] },
    ],
  },
  {
    name: "legacy-import",
    steps: [
      { op: "writeFile", args: ["userData/attachment-drafts/draft-keep/keep.txt", "data"] },
      { op: "writeFile", args: ["userData/attachment-drafts/draft-drop/drop.txt", "data"] },
      { op: "writeFile", args: ["userData/attachment-drafts/draft-edit/edit.txt", "data"] },
      { op: "writeFile", args: ["userData/attachment-drafts/stray/stray.txt", "data"] },
      { op: "writeFile", args: ["shared/Transfers/m4/notes.txt", "data"] },
      { op: "writeFile", args: ["userData/mailbox.json", `﻿${JSON.stringify(LEGACY_V1)}\n`] },
      { op: "start" },
      { op: "listQueue", args: ["a1"] },
      { op: "listQueue", args: ["a2"] },
      { op: "listQueue", args: ["a3"] },
      { op: "listActiveQueues", args: [["a1", "a2", "a3"], {}] },
      { op: "agentsWithEditHolds" },
      { op: "receiptForKey", args: ["legacy-key"] },
      { op: "receiptForKey", args: ["gone-key"] },
      { op: "reactionsFor", args: ["a1"] },
      { op: "matchesFinishedQueueSave", args: ["a1", "d4", "edit-old", ODD_TEXT, ["att-1"], ["draft-x"]] },
      { op: "matchesFinishedQueueSave", args: ["a1", "d4", "edit-old", "other", ["att-1"], ["draft-x"]] },
      { op: "matchesFinishedQueueSave", args: ["a1", "d4", "edit-empty", "", [], []] },
      { op: "matchesFinishedQueueSave", args: ["a1", "d4", "edit-cancel", "", [], []] },
      { op: "finishedQueueEditAction", args: ["a1", "d4", "edit-cancel"] },
      { op: "unresolvedDeliveries" },
      { op: "requeueAfterRestart", args: ["d6", false] },
      { op: "recoverAsInterrupted", args: ["d2", "The app restarted."] },
      { op: "start" },
      { op: "listQueue", args: ["a2"] },
      { op: "enqueue", args: [send(["a1"], "after import")] },
      { op: "listQueue", args: ["a1"] },
      { op: "finishQueueEdit", args: ["a3", "d7", "edit-live"] },
      { op: "start" },
      { op: "listQueue", args: ["a3"] },
    ],
  },
  {
    name: "legacy-import-v2",
    steps: [
      { op: "writeFile", args: ["userData/legacy-backup-v1/mailbox.json", "an older backup"] },
      { op: "chmod", args: ["userData/legacy-backup-v1/mailbox.json", "644"] },
      { op: "writeFile", args: ["userData/generated/gen-1/chart.txt", "data"] },
      { op: "writeFile", args: ["userData/mailbox.json", JSON.stringify(LEGACY_V2)] },
      { op: "start" },
      { op: "listQueue", args: ["a2"] },
      { op: "listStoredFiles" },
      { op: "reactionsFor", args: ["a2"] },
      { op: "start" },
      { op: "listStoredFiles" },
    ],
  },
  {
    name: "legacy-unreadable",
    steps: [
      { op: "writeFile", args: ["userData/mailbox.json", "{not json"] },
      { op: "start" },
      { op: "writeFile", args: ["userData/mailbox.json", JSON.stringify({ ...LEGACY_EMPTY_V3, version: 4 })] },
      { op: "start" },
      {
        op: "writeFile",
        args: [
          "userData/mailbox.json",
          JSON.stringify({
            ...LEGACY_EMPTY_V3,
            messages: [
              {
                id: "x1",
                sender: { kind: "user" },
                text: "kept?",
                attachments: [],
                replyToMessageId: null,
                createdAt: T(1),
              },
            ],
            reactions: [
              { agentId: "a1", messageId: "x1", emoji: "thumbs-up", actor: { kind: "user" }, updatedAt: T(2) },
            ],
          }),
        ],
      },
      { op: "start" },
      { op: "writeFile", args: ["userData/mailbox.json", JSON.stringify({ ...LEGACY_EMPTY_V3, idempotency: [] })] },
      { op: "start" },
      { op: "writeFile", args: ["userData/mailbox.json", "\u0000\u0000 \n"] },
      { op: "start" },
      { op: "listQueue", args: ["a1"] },
      { op: "writeFile", args: ["userData/mailbox.json", JSON.stringify({ ...LEGACY_V1, drafts: [] })] },
      { op: "start" },
      { op: "listQueue", args: ["a1"] },
    ],
  },
  {
    name: "stored-rows",
    steps: [
      { op: "start" },
      { op: "enqueue", args: [send(["a1"], "one")], save: "r1" },
      { op: "enqueue", args: [send(["a1"], "two")], save: "r2" },
      { op: "enqueue", args: [{ sender: agent("a2"), recipientAgentIds: ["a1"], text: "three" }], save: "r3" },
      { op: "writeFile", args: ["src/keep.txt", "keep"] },
      { op: "writeFile", args: ["src/drop.txt", "drop"] },
      { op: "prepareAttachments", args: [["${root}/src/keep.txt", "${root}/src/drop.txt"]], save: "d1" },
      { op: "beginQueueEdit", args: ["a1", "${r2.deliveries.0.id}", "edit-1"] },
      { op: "prepareAttachments", args: [["${root}/src/keep.txt"]], save: "d2" },
      { op: "retainQueueEditAttachments", args: ["a1", "${r2.deliveries.0.id}", "edit-1", ["${d2.0.id}"]] },
      {
        op: "sql",
        args: [
          "UPDATE projection_deliveries SET delivery_json = json_remove(delivery_json, '$.queueOrder') WHERE delivery_id = '${r1.deliveries.0.id}'",
        ],
      },
      {
        op: "sql",
        args: [
          'UPDATE projection_mailbox_messages SET message_json = json_set(message_json, \'$.sender\', json(\'{"kind":"bot","botId":"a2"}\')) WHERE message_id = \'${r3.messageId}\'',
        ],
      },
      {
        op: "sql",
        args: [
          "UPDATE projection_attachments SET metadata_json = json_set(metadata_json, '$.preserveOnRestart', json('true')) WHERE attachment_id = '${d1.0.id}'",
        ],
      },
      { op: "start" },
      { op: "listQueue", args: ["a1"] },
      { op: "agentsWithEditHolds" },
      { op: "start" },
      { op: "writeFile", args: ["userData/attachment-drafts/bad-draft/bad.txt", "bad"] },
      {
        op: "sql",
        args: [
          "INSERT INTO projection_mailbox_messages VALUES ('broken', 'user', NULL, 'x', NULL, '2025-12-06T05:00:00.000Z', '{\"id\":\"broken\",\"text\":5}', 0)",
        ],
      },
      {
        op: "sql",
        args: [
          'INSERT INTO projection_deliveries VALUES (\'broken-d\', \'broken\', \'a1\', \'queued\', NULL, NULL, \'2025-12-06T05:00:00.000Z\', \'{"id":"broken-d","messageId":"broken","recipientAgentId":"a1","queueOrder":9,"status":"queued","turnId":null,"error":null,"createdAt":"2025-12-06T05:00:00.000Z"}\', 0)',
        ],
      },
      {
        op: "sql",
        args: [
          'INSERT INTO projection_deliveries VALUES (\'odd-d\', \'${r1.messageId}\', \'a3\', \'paused\', NULL, NULL, \'2025-12-06T05:00:00.000Z\', \'{"id":"odd-d","messageId":"${r1.messageId}","recipientAgentId":"a3","status":"paused","turnId":null,"error":null,"createdAt":"2025-12-06T05:00:00.000Z"}\', 0)',
        ],
      },
      {
        op: "sql",
        args: [
          "INSERT INTO projection_attachments VALUES ('bad-draft', 'draft', 'bad-draft', 'bad.txt', '${root}/userData/attachment-drafts/bad-draft/bad.txt', '{\"id\":\"bad-draft\"}', '2025-12-06T05:00:00.000Z', 0)",
        ],
      },
      {
        op: "sql",
        args: [
          "INSERT INTO projection_reactions VALUES ('a1', '${r2.messageId}', 'thumbs-up', 'user', '', '2025-12-06T05:00:00.000Z', 0)",
        ],
      },
      {
        op: "sql",
        args: [
          "UPDATE projection_queue_state SET metadata_json = json_set(metadata_json, '$.idempotency.brokenkey', 'broken', '$.idempotency.goodkey', '${r1.messageId}') WHERE agent_id = '__mailbox__'",
        ],
      },
      { op: "start" },
      { op: "listQueue", args: ["a1"] },
      { op: "listQueue", args: ["a3"] },
      { op: "receiptForKey", args: ["brokenkey"] },
      { op: "receiptForKey", args: ["goodkey"] },
      { op: "enqueue", args: [send(["a1"], "four")] },
      { op: "start" },
      { op: "listQueue", args: ["a1"] },
    ],
  },
  {
    name: "retries",
    steps: [
      { op: "start" },
      { op: "enqueue", args: [{ sender: agent("a2"), recipientAgentIds: ["a1"], text: "please check" }], save: "req" },
      { op: "markStarting", args: ["${req.deliveries.0.id}"] },
      { op: "markRunning", args: ["${req.deliveries.0.id}", "turn-a1"] },
      {
        op: "enqueue",
        args: [
          {
            sender: agent("a1"),
            recipientAgentIds: ["a2"],
            text: "checked",
            replyToMessageId: "${req.messageId}",
            expectsReply: false,
          },
        ],
        save: "ans",
      },
      { op: "markTerminal", args: ["${req.deliveries.0.id}", "interrupted", "stopped"] },
      { op: "getDelivery", args: ["${req.deliveries.0.id}"] },
      { op: "markStarting", args: ["${ans.deliveries.0.id}"] },
      { op: "markRunning", args: ["${ans.deliveries.0.id}", "turn-a2"] },
      { op: "markRunning", args: ["${ans.deliveries.0.id}", "turn-a2"] },
      { op: "start" },
      { op: "unresolvedDeliveries" },
      { op: "requeueAfterRestart", args: ["${ans.deliveries.0.id}", true] },
      { op: "requeueAfterRestart", args: ["${ans.deliveries.0.id}", false] },
      { op: "requeueAfterRestart", args: ["${ans.deliveries.0.id}", false] },
      { op: "markStarting", args: ["${ans.deliveries.0.id}"] },
      { op: "markRunning", args: ["${ans.deliveries.0.id}", "turn-a2b"] },
      { op: "requeueAfterRestart", args: ["${ans.deliveries.0.id}", false] },
      {
        op: "requeueRefused",
        args: ["${ans.deliveries.0.id}", { turnId: "turn-a2b", workSteps: "step 1", previousTurnIds: ["turn-a2"] }],
      },
      { op: "listQueue", args: ["a2"] },
      { op: "markStarting", args: ["${ans.deliveries.0.id}"] },
      { op: "markRunning", args: ["${ans.deliveries.0.id}", "turn-a2c"] },
      { op: "markTerminal", args: ["${ans.deliveries.0.id}", "completed", null] },
      { op: "requeueRefused", args: ["${ans.deliveries.0.id}", null, true] },
      { op: "requeueRefused", args: ["${ans.deliveries.0.id}", null, true] },
      { op: "requeueRefused", args: ["missing", null, false] },
      { op: "listQueue", args: ["a2"] },
      {
        op: "enqueue",
        args: [
          {
            sender: {
              kind: "routine",
              routineId: "r1",
              runId: "run-1",
              routineName: "Daily",
              scheduledFor: "2025-12-06T05:00:00.000Z",
            },
            recipientAgentIds: ["a3"],
            text: "routine",
          },
        ],
        save: "rt",
      },
      { op: "markStarting", args: ["${rt.deliveries.0.id}"] },
      { op: "markRunning", args: ["${rt.deliveries.0.id}", "turn-r"] },
      { op: "requeueAfterRestart", args: ["${rt.deliveries.0.id}", false] },
      { op: "requeueAfterRestart", args: ["${rt.deliveries.0.id}", true] },
      { op: "enqueue", args: [send(["a4"], "plan work")], save: "plan" },
      { op: "enqueue", args: [send(["a4"], "later")], save: "later" },
      { op: "markStarting", args: ["${plan.deliveries.0.id}"] },
      { op: "markRunning", args: ["${plan.deliveries.0.id}", "p-1"] },
      { op: "requeueForPlan", args: ["${plan.deliveries.0.id}", "p-1"] },
      { op: "listQueue", args: ["a4"] },
      { op: "reorderQueue", args: ["a4", ["${later.deliveries.0.id}", "${plan.deliveries.0.id}"]] },
      { op: "reorderQueue", args: ["a4", ["${plan.deliveries.0.id}"]] },
      { op: "planContinuationsToStartWith", args: ["${plan.deliveries.0.id}"] },
      { op: "nextQueued", args: ["a4"] },
      { op: "markStarting", args: ["${plan.deliveries.0.id}"] },
      { op: "markRunning", args: ["${plan.deliveries.0.id}", "p-2"] },
      { op: "requeueForPlan", args: ["${plan.deliveries.0.id}", "p-2"] },
      { op: "settlePlanContinuations", args: ["a4", "other-task"] },
      { op: "settlePlanContinuations", args: ["a4"] },
      { op: "getDelivery", args: ["${plan.deliveries.0.id}"] },
      { op: "enqueue", args: [send(["a5"], "run")], save: "s1" },
      { op: "enqueue", args: [send(["a5"], "steer")], save: "s2" },
      { op: "markStarting", args: ["${s1.deliveries.0.id}"] },
      { op: "markRunning", args: ["${s1.deliveries.0.id}", "t-1"] },
      { op: "markSteerFallback", args: ["${s2.deliveries.0.id}", "steer-failed"] },
      { op: "listQueue", args: ["a5"] },
      { op: "markSteering", args: ["${s2.deliveries.0.id}", "t-1"] },
      { op: "steeredIntoOtherWork", args: ["${s2.deliveries.0.id}"] },
      { op: "moveSteerToTurn", args: ["a5", "${s2.deliveries.0.id}"] },
      { op: "moveSteerToTurn", args: ["a5", "${s2.deliveries.0.id}"] },
      { op: "findDeliveriesByTurn", args: ["a5", "t-1"] },
      { op: "markTerminal", args: ["${s1.deliveries.0.id}", "completed", null] },
      { op: "restoreUnsteered", args: ["${s2.deliveries.0.id}", "t-1"] },
      {
        op: "enqueue",
        args: [{ sender: agent("a6"), recipientAgentIds: ["a7"], text: "do it", requesterIds: ["member-9"] }],
        save: "f1",
      },
      { op: "markStarting", args: ["${f1.deliveries.0.id}"] },
      { op: "markRunning", args: ["${f1.deliveries.0.id}", "t-f"] },
      {
        op: "markTerminal",
        args: [
          "${f1.deliveries.0.id}",
          "failed",
          "The provider failed: sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789",
        ],
      },
      { op: "answerFailedRequest", args: ["${f1.deliveries.0.id}", false, true] },
      { op: "answerFailedRequest", args: ["${f1.deliveries.0.id}", false, true] },
      { op: "listQueue", args: ["a6"] },
      { op: "enqueue", args: [{ sender: agent("a6"), recipientAgentIds: ["a8"], text: "second" }], save: "f2" },
      { op: "markStarting", args: ["${f2.deliveries.0.id}"] },
      { op: "markRunning", args: ["${f2.deliveries.0.id}", "t-g"] },
      { op: "recoverAsInterrupted", args: ["${f2.deliveries.0.id}", "The app restarted."] },
      { op: "answerFailedRequest", args: ["${f2.deliveries.0.id}", false, false] },
      { op: "answerFailedRequest", args: ["${f2.deliveries.0.id}", true, false, [], ["a6"]] },
      { op: "answerFailedRequest", args: ["${f2.deliveries.0.id}", true, false] },
      { op: "receiptForKey", args: ["failed-request:${f2.deliveries.0.id}"] },
      { op: "forgetIdempotencyKeys", args: ["failed-request:", "2025-12-06T05:46:00.000Z"] },
      { op: "receiptForKey", args: ["failed-request:${f1.deliveries.0.id}"] },
      { op: "forgetIdempotencyKeys", args: ["failed-request:", "2100-01-01T00:00:00.000Z"] },
      { op: "receiptForKey", args: ["failed-request:${f2.deliveries.0.id}"] },
      { op: "enqueue", args: [send(["a1"], "keyed", { idempotencyKey: "kr" })] },
      { op: "start" },
      { op: "enqueue", args: [send(["a1"], "keyed again", { idempotencyKey: "kr" })] },
      { op: "block", args: ["a9"] },
      { op: "block", args: ["a9"] },
      { op: "release", args: ["a9"] },
      { op: "enqueue", args: [send(["a9"], "after one release")] },
    ],
  },
  {
    name: "tasks",
    steps: [
      { op: "start" },
      { op: "enqueue", args: [send(["a1"], "plain")], save: "p" },
      { op: "enqueue", args: [send(["a1"], "task it")], save: "t" },
      { op: "moveToTask", args: ["a1", "${t.deliveries.0.id}", "task-1"] },
      { op: "moveToTask", args: ["a1", "${t.deliveries.0.id}", "task-2"] },
      { op: "moveToTask", args: ["a1", "missing", "task-1"] },
      { op: "enqueue", args: [send(["a1", "a2"], "two recipients")], save: "two" },
      { op: "moveToTask", args: ["a1", "${two.deliveries.0.id}", "task-1"] },
      { op: "enqueue", args: [send(["a1"], "direct task", { taskId: "task-1" })], save: "dt" },
      { op: "enqueue", args: [send(["a1", "a2"], "task to two", { taskId: "task-1" })] },
      {
        op: "enqueue",
        args: [{ sender: agent("a2"), recipientAgentIds: ["a1"], text: "teammate in task", taskId: "task-1" }],
        save: "tm",
      },
      {
        op: "enqueue",
        args: [{ sender: agent("a1"), recipientAgentIds: ["a1"], text: "own note", taskId: "task-1" }],
        save: "own",
      },
      { op: "queuedTaskIds", args: ["a1"] },
      { op: "taskWork", args: ["a1"] },
      { op: "nextQueued", args: ["a1"] },
      { op: "nextQueued", args: ["a1", "task-1"] },
      { op: "laneQueuedIds", args: ["a1", "task-1"] },
      { op: "laneQueuedIds", args: ["a1", null] },
      { op: "userMessagesToStartWith", args: ["${p.deliveries.0.id}"] },
      { op: "listQueue", args: ["a1"] },
      { op: "returnTaskAnswers", args: ["a1", "task-1"] },
      { op: "returnTaskAnswers", args: ["a1", "task-1"] },
      { op: "queuedTaskIds", args: ["a1"] },
      { op: "markStarting", args: ["${dt.deliveries.0.id}"] },
      { op: "deleteTaskMessages", args: ["a1", "task-1"] },
      { op: "restoreQueued", args: ["${dt.deliveries.0.id}"] },
      { op: "deleteTaskMessages", args: ["a1", "task-1"] },
      { op: "deleteTaskMessages", args: ["a1", "task-9"] },
      { op: "setReaction", args: ["a1", "${dt.messageId}", { kind: "user" }, "👍"] },
      { op: "cancel", args: ["a1", "${t.deliveries.0.id}"] },
      { op: "cancel", args: ["a1", "${dt.deliveries.0.id}"] },
      { op: "deleteTaskMessages", args: ["a1", "task-1"] },
      { op: "cancel", args: ["a1", "${own.deliveries.0.id}"] },
      { op: "deleteTaskMessages", args: ["a1", "task-1"] },
      { op: "listQueue", args: ["a1"] },
      { op: "taskWork", args: ["a1"] },
      { op: "queuedTaskIds", args: ["a1"] },
    ],
  },
  {
    // The AgentService methods that the agent host answers from the mailbox (see the `service.*` ops).
    name: "agent-service",
    layout: "host",
    steps: [
      { op: "start" },
      { op: "writeFile", args: ["src/notes.txt", "hello notes"] },
      { op: "writeBase64", args: ["src/pixel.png", PNG] },
      { op: "writeFile", args: ["src/folder/inner.txt", "inside"] },
      { op: "writeFile", args: ["src/empty.txt", ""] },
      {
        op: "service.prepareAttachments",
        args: [["${root}/src/notes.txt", "${root}/src/pixel.png"]],
        save: "d1",
      },
      { op: "service.prepareAttachments", args: [["${root}/src/missing.txt"]] },
      { op: "service.prepareAttachments", args: [["${root}/src/folder"]] },
      { op: "service.prepareAttachments", args: [["${root}/src/empty.txt"]], save: "d0" },
      { op: "service.prepareAttachments", args: [[]] },
      {
        op: "service.prepareImportedAttachments",
        args: [
          ["${root}/src/notes.txt"],
          [
            { name: "pic.png", mimeType: "image/png", bytes: { $bytes: PNG } },
            { name: "data.bin", mimeType: "application/octet-stream", bytes: { $bytes: "AAECAwQF" } },
          ],
        ],
        save: "d2",
      },
      { op: "service.prepareImportedAttachments", args: [[], []] },
      { op: "service.prepareVoiceRecording", args: ["GkXfo59ChoEBQveBAULygQRC84EIQoKEd2VibUKHgQRChYEC"], save: "v1" },
      { op: "service.prepareVoiceRecording", args: [""] },
      { op: "service.resolveAttachment", args: ["${d1.0.id}"] },
      { op: "service.resolveAttachment", args: ["${v1.0.id}"] },
      { op: "service.resolveAttachment", args: ["missing"] },
      { op: "service.workflowAttachmentPath", args: ["${d1.1.id}"] },
      { op: "service.workflowAttachmentPath", args: ["missing"] },
      { op: "service.keepWorkflowPicture", args: ["missing", ["image/png"]] },
      { op: "service.keepWorkflowPicture", args: ["${d1.0.id}", ["image/png", "image/jpeg"]] },
      { op: "service.keepWorkflowPicture", args: ["${d1.1.id}", ["image/png"]], save: "k1" },
      { op: "service.keepWorkflowPicture", args: ["${d1.1.id}", ["image/png"]] },
      { op: "service.resolveAttachment", args: ["${k1}"] },
      { op: "service.workflowAttachmentPath", args: ["${k1}"] },
      { op: "service.workflowAttachmentPath", args: ["${d1.1.id}"] },
      { op: "service.discardDraftAttachment", args: ["${d2.1.id}"] },
      { op: "service.discardDraftAttachment", args: ["${d2.1.id}"] },
      { op: "service.discardDraftAttachment", args: ["missing"] },
      { op: "service.resolveAttachment", args: ["${d2.1.id}"] },
      { op: "enqueue", args: [send(["a1"], "with files", { draftIds: ["${d1.0.id}", "${d2.0.id}"] })], save: "r1" },
      { op: "service.resolveAttachment", args: ["${d1.0.id}"] },
      { op: "service.workflowAttachmentPath", args: ["${d2.0.id}"] },
      { op: "service.keepWorkflowPicture", args: ["${d2.0.id}", ["image/png"]] },
      { op: "getDelivery", args: ["${r1.deliveries.0.id}"], save: "g1" },
      { op: "service.resolveAttachment", args: ["${g1.delivery.attachments.0.id}"] },
      { op: "service.workflowAttachmentPath", args: ["${g1.delivery.attachments.1.id}"] },
      { op: "deleteStoredFile", args: ["${g1.delivery.attachments.1.id}"] },
      { op: "service.resolveAttachment", args: ["${g1.delivery.attachments.1.id}"] },
      { op: "service.workflowAttachmentPath", args: ["${g1.delivery.attachments.1.id}"] },
      { op: "service.workflowDelivery", args: ["${r1.deliveries.0.id}"] },
      { op: "service.workflowDelivery", args: ["missing"] },
      { op: "service.routineRunTurns", args: ["${r1.deliveries.0.id}"] },
      { op: "markStarting", args: ["${r1.deliveries.0.id}"] },
      { op: "service.workflowDelivery", args: ["${r1.deliveries.0.id}"] },
      { op: "markRunning", args: ["${r1.deliveries.0.id}", "turn-1"] },
      { op: "service.workflowDelivery", args: ["${r1.deliveries.0.id}"] },
      { op: "markTerminal", args: ["${r1.deliveries.0.id}", "failed", "The provider failed."] },
      { op: "service.workflowDelivery", args: ["${r1.deliveries.0.id}"] },
      {
        op: "enqueue",
        args: [
          {
            sender: {
              kind: "routine",
              routineId: "r1",
              runId: "run-1",
              routineName: "Daily",
              scheduledFor: "2025-12-06T05:00:00.000Z",
            },
            recipientAgentIds: ["a3"],
            text: "routine",
          },
        ],
        save: "rt",
      },
      { op: "service.routineRunTurns", args: ["${rt.deliveries.0.id}"] },
      { op: "service.routineRunTurns", args: ["missing"] },
      { op: "markStarting", args: ["${rt.deliveries.0.id}"] },
      { op: "markRunning", args: ["${rt.deliveries.0.id}", "turn-r"] },
      { op: "service.routineRunTurns", args: ["${rt.deliveries.0.id}"] },
      {
        op: "enqueue",
        args: [
          {
            sender: agent("a3"),
            recipientAgentIds: ["a4"],
            text: "please check",
            idempotencyKey: "a3:turn-r:call-1",
          },
        ],
        save: "req",
      },
      { op: "service.routineRunTurns", args: ["${rt.deliveries.0.id}"] },
      { op: "markStarting", args: ["${req.deliveries.0.id}"] },
      { op: "markRunning", args: ["${req.deliveries.0.id}", "turn-q"] },
      {
        op: "enqueue",
        args: [
          {
            sender: agent("a4"),
            recipientAgentIds: ["a3"],
            text: "checked",
            replyToMessageId: "${req.messageId}",
            expectsReply: false,
          },
        ],
        save: "ans",
      },
      { op: "markTerminal", args: ["${req.deliveries.0.id}", "completed", null] },
      { op: "service.routineRunTurns", args: ["${rt.deliveries.0.id}"] },
      { op: "markStarting", args: ["${ans.deliveries.0.id}"] },
      { op: "markRunning", args: ["${ans.deliveries.0.id}", "turn-r2"] },
      { op: "service.routineRunTurns", args: ["${rt.deliveries.0.id}"] },
      { op: "markTerminal", args: ["${ans.deliveries.0.id}", "completed", null] },
      { op: "service.routineRunTurns", args: ["${rt.deliveries.0.id}"] },
      { op: "service.workflowDelivery", args: ["${ans.deliveries.0.id}"] },
      { op: "start" },
      { op: "service.resolveAttachment", args: ["${d1.0.id}"] },
      { op: "service.resolveAttachment", args: ["${g1.delivery.attachments.0.id}"] },
      { op: "service.resolveAttachment", args: ["${k1}"] },
      { op: "deleteStoredFile", args: ["${k1}"] },
      { op: "service.resolveAttachment", args: ["${k1}"] },
      { op: "service.keepWorkflowPicture", args: ["${v1.0.id}", ["audio/webm"]] },
      { op: "service.routineRunTurns", args: ["${rt.deliveries.0.id}"] },
      { op: "service.workflowDelivery", args: ["${rt.deliveries.0.id}"] },
    ],
  },
  {
    // The queue channels through the real QueueControls and MailboxSync (see the `queue.*` ops): results, errors, the
    // `queue-changed` events, the drains asked for and the thread requests that changed.
    name: "queue-channels",
    layout: "host",
    steps: [
      { op: "start" },
      { op: "enqueue", args: [send(["a1"], "first")], save: "q1" },
      { op: "enqueue", args: [send(["a1"], "second")], save: "q2" },
      { op: "enqueue", args: [send(["a1"], "third")], save: "q3" },
      {
        op: "enqueue",
        args: [{ sender: agent("a2"), recipientAgentIds: ["a1"], text: "from a2", idempotencyKey: "a2:turn-x:call-1" }],
        save: "q4",
      },
      { op: "queue.listQueue", args: ["a1"] },
      { op: "queue.listQueue", args: ["nobody"] },
      { op: "queue.listActiveQueues", args: [["a1", "a2", "nobody"]] },
      {
        op: "queue.reorder",
        args: [{ agentId: "a1", deliveryIds: ["${q3.deliveries.0.id}", "${q1.deliveries.0.id}"] }],
      },
      { op: "queue.listQueue", args: ["a1"] },
      { op: "queue.reorder", args: [{ agentId: "a1", deliveryIds: ["missing"] }] },
      { op: "queue.cancel", args: ["a1", "${q2.deliveries.0.id}"] },
      { op: "queue.cancel", args: ["a1", "${q2.deliveries.0.id}"] },
      { op: "queue.cancel", args: ["a1", "missing"] },
      { op: "queue.cancel", args: ["a1", "${q4.deliveries.0.id}"] },
      { op: "writeFile", args: ["src/edit.txt", "edit file"] },
      { op: "prepareAttachments", args: [["${root}/src/edit.txt"]], save: "d1" },
      {
        op: "queue.update",
        args: [
          {
            agentId: "a1",
            deliveryId: "${q1.deliveries.0.id}",
            text: "first, changed",
            keepAttachmentIds: [],
            attachmentDraftIds: ["${d1.0.id}"],
          },
          { kind: "user" },
        ],
      },
      {
        op: "queue.update",
        args: [{ agentId: "a1", deliveryId: "missing", text: "x", keepAttachmentIds: [], attachmentDraftIds: [] }],
      },
      {
        op: "queue.edit",
        args: ["a1", { action: "begin", deliveryId: "${q3.deliveries.0.id}", editId: "e1" }],
      },
      { op: "queue.listQueue", args: ["a1"] },
      {
        op: "queue.edit",
        args: ["a1", { action: "begin", deliveryId: "${q3.deliveries.0.id}", editId: "e2" }],
      },
      { op: "prepareAttachments", args: [["${root}/src/edit.txt"]], save: "d2" },
      {
        op: "queue.edit",
        args: [
          "a1",
          {
            action: "retain-attachments",
            deliveryId: "${q3.deliveries.0.id}",
            editId: "e1",
            attachmentDraftIds: ["${d2.0.id}"],
          },
        ],
      },
      {
        op: "queue.edit",
        args: [
          "a1",
          {
            action: "save",
            deliveryId: "${q3.deliveries.0.id}",
            editId: "e1",
            text: "third, edited",
            keepAttachmentIds: [],
            attachmentDraftIds: ["${d2.0.id}"],
          },
          { kind: "user" },
        ],
      },
      {
        op: "queue.edit",
        args: [
          "a1",
          {
            action: "save",
            deliveryId: "${q3.deliveries.0.id}",
            editId: "e1",
            text: "third, edited",
            keepAttachmentIds: [],
            attachmentDraftIds: ["${d2.0.id}"],
          },
        ],
      },
      {
        op: "queue.edit",
        args: [
          "a1",
          {
            action: "save",
            deliveryId: "${q3.deliveries.0.id}",
            editId: "e1",
            text: "other text",
            keepAttachmentIds: [],
            attachmentDraftIds: [],
          },
        ],
      },
      { op: "queue.edit", args: ["a1", { action: "begin", deliveryId: "${q3.deliveries.0.id}", editId: "e1" }] },
      { op: "queue.edit", args: ["a1", { action: "cancel", deliveryId: "${q3.deliveries.0.id}", editId: "e1" }] },
      { op: "queue.edit", args: ["a1", { action: "begin", deliveryId: "${q1.deliveries.0.id}", editId: "e3" }] },
      { op: "queue.edit", args: ["a1", { action: "cancel", deliveryId: "${q1.deliveries.0.id}", editId: "e3" }] },
      { op: "queue.edit", args: ["a1", { action: "cancel", deliveryId: "${q1.deliveries.0.id}", editId: "e3" }] },
      { op: "queue.edit", args: ["a1", { action: "begin", deliveryId: "${q1.deliveries.0.id}", editId: "e3" }] },
      { op: "queue.assign", args: ["${q1.deliveries.0.id}"] },
      { op: "queue.cancel", args: ["a1", "${q1.deliveries.0.id}"] },
      { op: "queue.edit", args: ["a1", { action: "begin", deliveryId: "${q1.deliveries.0.id}", editId: "e4" }] },
      {
        op: "queue.update",
        args: [
          {
            agentId: "a1",
            deliveryId: "${q1.deliveries.0.id}",
            text: "x",
            keepAttachmentIds: [],
            attachmentDraftIds: [],
          },
        ],
      },
      { op: "queue.reorder", args: [{ agentId: "a1", deliveryIds: ["${q1.deliveries.0.id}"] }] },
      { op: "enqueue", args: [send(["a1"], "task work", { taskId: "t1" })], save: "t1" },
      { op: "enqueue", args: [send(["a1"], "task more", { taskId: "t1" })], save: "t2" },
      { op: "queue.reorder", args: [{ agentId: "a1", deliveryIds: ["${t2.deliveries.0.id}"], taskId: "t1" }] },
      {
        op: "queue.reorder",
        args: [{ agentId: "a1", deliveryIds: ["${t2.deliveries.0.id}", "${t1.deliveries.0.id}"], taskId: "t1" }],
      },
      { op: "queue.listQueue", args: ["a1"] },
      { op: "markStarting", args: ["${t2.deliveries.0.id}"] },
      { op: "queue.cancel", args: ["a1", "${t2.deliveries.0.id}"] },
      { op: "queue.listActiveQueues", args: [["a1"]] },
      {
        op: "enqueue",
        args: [{ sender: agent("a2"), recipientAgentIds: ["a1"], text: "task request", senderTaskId: "task-a2" }],
        save: "tq",
      },
      { op: "queue.edit", args: ["a1", { action: "begin", deliveryId: "${tq.deliveries.0.id}", editId: "e9" }] },
      { op: "queue.edit", args: ["a1", { action: "cancel", deliveryId: "${tq.deliveries.0.id}", editId: "e9" }] },
      { op: "queue.cancel", args: ["a1", "${tq.deliveries.0.id}"] },
      { op: "queue.listQueue", args: ["a1"] },
    ],
  },
];

/// The normalization of both sides: the folder is `<root>`, each UUID `<uuid:n>` and each queue save hash (a hash of
/// raw UUIDs) `<hash:n>`, n in the order of first appearance. `peek` gives the same text without numbering new ones
/// (`<uuid:?>`): the sort key of the file list, whose raw order follows the random UUIDs.
function normalizer(root: string) {
  const ids = new Map<string, number>();
  const hashes = new Map<string, number>();
  const hash = (value: string) => {
    if (!hashes.has(value)) hashes.set(value, hashes.size + 1);
    return `<hash:${hashes.get(value)}>`;
  };
  const text = (value: string) =>
    value
      .split(root)
      .join("<root>")
      .replace(UUID, (id) => {
        const key = id.toLowerCase();
        if (!ids.has(key)) ids.set(key, ids.size + 1);
        return `<uuid:${ids.get(key)}>`;
      })
      .replace(SAVE_HASH, (_, head: string, value: string) => `${head}${hash(value)}"`);
  const norm = (value: unknown): unknown => {
    if (typeof value === "string") return text(value);
    if (Array.isArray(value)) return value.map(norm);
    if (value && typeof value === "object")
      return Object.fromEntries(
        Object.entries(value).map(([key, item]) => [
          text(key),
          key === "saveHash" && typeof item === "string" && /^[0-9a-f]{64}$/.test(item) ? hash(item) : norm(item),
        ]),
      );
    return value;
  };
  const peek = (value: string) =>
    value
      .split(root)
      .join("<root>")
      .replace(UUID, (id) => (ids.has(id.toLowerCase()) ? `<uuid:${ids.get(id.toLowerCase())}>` : "<uuid:?>"));
  return { norm, peek };
}

/// The files sorted by their normalized text (code unit order), so that the order does not follow the random UUIDs.
function sortedFiles(files: string[], peek: (value: string) => string): string[] {
  const keyed = files.map((file) => [peek(file), file] as const);
  keyed.sort(([left], [right]) => (left < right ? -1 : left > right ? 1 : 0));
  return keyed.map(([, file]) => file);
}

/// The bytes with each copy of the root folder's path as `<root>`, so a size does not depend on the temporary folder.
function withoutRoot(bytes: Buffer, root: string): Buffer {
  const needle = Buffer.from(root);
  const parts: Buffer[] = [];
  let start = 0;
  for (let at = bytes.indexOf(needle); at >= 0; at = bytes.indexOf(needle, start)) {
    parts.push(bytes.subarray(start, at), Buffer.from("<root>"));
    start = at + needle.length;
  }
  parts.push(bytes.subarray(start));
  return Buffer.concat(parts);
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
        const bytes = withoutRoot(readFileSync(path), root);
        const shown =
          bytes.length <= 400 && !bytes.includes(0) ? JSON.stringify(bytes.toString("utf8")) : `${bytes.length} bytes`;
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
  if (value && typeof value === "object")
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, plain(item)]));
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

// The bytes of an attachment as the bridge sends them (`{ $bytes: base64 }`, see `lifecycle::inputs::byte_array`).
const bridgeBytes = (value: any): Uint8Array => new Uint8Array(Buffer.from(value.$bytes, "base64"));

async function runScenario(scenario: Scenario) {
  now = START;
  const root = realpathSync(mkdtempSync(join(tmpdir(), "mailbox-store-")));
  const userData = join(root, "userData");
  const shared = scenario.layout === "host" ? join(root, "home", "CodeBot", "Shared") : join(root, "shared");
  mkdirSync(userData, { recursive: true });
  const { norm, peek } = normalizer(root);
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
      return value
        .replace(/\$\{root\}/g, root)
        .replace(/\$\{([a-z0-9]+(?:\.[A-Za-z0-9]+)*)\}/g, (_, path) => String(lookup(path)));
    }
    if (Array.isArray(value)) return value.map(fill);
    if (value && typeof value === "object")
      return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, fill(item)]));
    return value;
  };
  let db: any = null;
  let store: any = null;
  // A host scenario: the queue controls and the mailbox sync, with logging fakes for the other parts (no loaded
  // conversation, no routine, no hold).
  let sync: any = null;
  let queue: any = null;
  const assigned = new Set<string>();
  let emitted: unknown[] = [];
  let drains: string[] = [];
  let threadRequests: string[] = [];
  const conversation = {
    snapshotToUpdate: () => null,
    isExecutionThread: () => false,
    hasPublishedConversation: () => true,
  };
  const routines = { reconcileDelivery: () => false, stateChanged: () => undefined };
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
          if (scenario.layout === "host") {
            queue?.dispose();
            sync = new MailboxSync({
              database: db,
              mailbox: store,
              conversation,
              routines,
              scope: () => {
                throw new Error("no scope in the recorder");
              },
              hooks: {
                emit: (event: unknown) => emitted.push(event),
                emitError: (code: string) => emitted.push({ type: "error", code }),
                queueHold: () => null,
                threadRequestsChanged: (agentId: string) => threadRequests.push(agentId),
              },
            });
            queue = new QueueControls({
              store: null,
              mailbox: store,
              mailboxSync: sync,
              conversation,
              providers: null,
              endpoints: null,
              drain: { scheduleDrain: (agentId: string) => drains.push(agentId) },
              routines,
              hooks: {
                channelAssignment: (deliveryId: string) => (assigned.has(deliveryId) ? { channelId: "c1" } : null),
              },
            });
          }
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
      case "sql":
        // A change of the stored rows between two starts (rows of an older app version, unreadable rows).
        (db.connection ?? db.core?.connection).exec(args[0]);
        return null;
      case "chmod":
        chmodSync(path(args[0]), Number.parseInt(args[1], 8));
        return null;
      case "answerFailedRequest":
        // taskOpen: the task ids of args[3]; agentExists: every agent but those of args[4].
        return store.answerFailedRequest(
          args[0],
          (taskId: string) => (args[3] ?? []).includes(taskId),
          (agentId: string) => !(args[4] ?? []).includes(agentId),
          args[1] ?? false,
          args[2] ?? false,
        );
      case "forgetIdempotencyKeys":
        return store.forgetIdempotencyKeys(args[0], new Date(args[1]));
      case "settlePlanContinuations":
        // args[1] absent: every lane (taskId undefined).
        return args.length > 1
          ? store.settlePlanContinuations(args[0], args[1])
          : store.settlePlanContinuations(args[0]);
      // ---- the AgentService methods over the mailbox, as the app calls them ----
      // agent-service.ts 6423-6622: the error is the mailbox's (`AgentLifecycleFailed` keeps its cause, which
      // `runCauseEffect` throws); voice: the one file `voice.webm`.
      case "service.prepareAttachments":
        // Bun's `fs.promises.realpath` names `lstat` in its error; Node (the app's Electron) names `realpath`.
        return runEffect(store.prepareAttachments(args[0])).catch((error: unknown) => {
          if (error instanceof Error) error.message = error.message.replace(/, lstat '/, ", realpath '");
          throw error;
        });
      case "service.prepareImportedAttachments":
        return runEffect(
          store.prepareImportedAttachments(
            args[0],
            args[1].map((item: any) => ({ name: item.name, mimeType: item.mimeType, bytes: bridgeBytes(item.bytes) })),
          ),
        );
      case "service.prepareVoiceRecording":
        return runEffect(
          store.prepareImportedAttachments(
            [],
            [{ name: "voice.webm", mimeType: "audio/webm", bytes: new Uint8Array(Buffer.from(args[0], "base64")) }],
            { voiceRecording: true },
          ),
        );
      case "service.discardDraftAttachment":
        return runEffect(store.discardDraft(args[0]));
      case "service.resolveAttachment":
        return runEffect(store.resolveAttachment(args[0]));
      // The workflows' dependencies (application-services.ts 2730-2784): `delivery`, `filePath`, `keepPicture`
      // (without the storage usage cache), and the routine results' `runTurns` (2910). A key the delivery lacks stays
      // out (JSON), as the Rust host gives it.
      case "service.workflowDelivery": {
        const found = store.getDelivery(args[0])?.delivery;
        return JSON.parse(
          JSON.stringify(found ? { status: found.status, turnId: found.turnId, error: found.error } : null),
        );
      }
      case "service.workflowAttachmentPath":
        return runEffect(store.resolveAttachment(args[0]).pipe(Effect.map((file: any) => file?.path ?? null)));
      case "service.keepWorkflowPicture":
        return runEffect(
          store
            .keepDraft(args[0], new Set(args[1]))
            .pipe(Effect.map((kept: any) => (typeof kept === "string" ? kept : kept.id))),
        );
      case "service.routineRunTurns":
        return store.routineRunTurns(args[0]);
      // ---- the queue channels (agent-handlers.ts, the `local` branches; the decoders are checked apart) ----
      case "queue.listQueue":
        return sync.queueSnapshot(args[0]);
      case "queue.listActiveQueues":
        return store.listActiveQueues(args[0], new Map()).map((one: any) => sync.withHold(one));
      case "queue.cancel":
        return runEffect(queue.cancel(args[0], args[1]));
      case "queue.edit":
        return runEffect(args.length > 2 ? queue.edit(args[0], args[1], args[2]) : queue.edit(args[0], args[1]));
      case "queue.update":
        return runEffect(args.length > 1 ? queue.update(args[0], args[1]) : queue.update(args[0]));
      case "queue.reorder":
        return runEffect(queue.reorder(args[0]));
      // The channel assignment hook (`channelAssignment(deliveryId)`): the delivery belongs to a channel task.
      case "queue.assign":
        assigned.add(args[0]);
        return null;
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
    if (scenario.layout === "host") {
      if (emitted.length > 0) entry.emitted = norm(plain(emitted));
      if (drains.length > 0) entry.drains = drains;
      if (threadRequests.length > 0) entry.threadRequests = threadRequests;
      emitted = [];
      drains = [];
      threadRequests = [];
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
        connection
          .prepare(
            "SELECT command_id, json_array(command_id, result_json) AS row FROM orchestration_command_receipts ORDER BY first_sequence, command_id",
          )
          .all() as any[]
      ).filter((row) => !seenReceipts.has(row.command_id));
      for (const row of receipts) seenReceipts.add(row.command_id);
      entry.receipts = norm(receipts.map((row) => JSON.parse(row.row)));
      const snapshot: Record<string, unknown> = {};
      for (const [key, sql] of Object.entries(TABLES))
        snapshot[key] = (connection.prepare(sql).all() as any[]).map((row) =>
          JSON.parse(Object.values(row)[0] as string),
        );
      snapshot.files = null;
      for (const [key, listed] of Object.entries(snapshot)) {
        // The files are sorted when their turn comes: after the tables, whose new UUIDs are numbered first.
        const value = key === "files" ? sortedFiles(listFiles(root), peek) : listed;
        const raw = JSON.stringify(value);
        if (previous[key] === raw) continue;
        previous[key] = raw;
        entry[key] = norm(value);
      }
    }
    steps.push(entry);
  }
  queue?.dispose();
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
const save = (more: Record<string, unknown>) => ({
  agentId: "a1",
  action: "save",
  deliveryId: "d1",
  editId: "e1",
  text: "t",
  keepAttachmentIds: [],
  attachmentDraftIds: [],
  ...more,
});
const update = (more: Record<string, unknown>) => ({
  agentId: "a1",
  deliveryId: "d1",
  text: "t",
  keepAttachmentIds: [],
  attachmentDraftIds: [],
  ...more,
});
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
  [
    "agent:edit-queued-message",
    { agentId: "a1", action: "retain-attachments", deliveryId: "d1", editId: "e1", attachmentDraftIds: ids(10) },
  ],
  [
    "agent:edit-queued-message",
    { agentId: "a1", action: "retain-attachments", deliveryId: "d1", editId: "e1", attachmentDraftIds: ids(11) },
  ],
  [
    "agent:edit-queued-message",
    { agentId: "a1", action: "retain-attachments", deliveryId: "d1", editId: "e1", attachmentDraftIds: [""] },
  ],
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
// Two files, each under biome's 1 MiB limit: the store scenarios (with the queue channel decoders) and the host ones.
const host = new Set(scenarios.filter((scenario) => scenario.layout === "host").map((scenario) => scenario.name));
const files = {
  "mailbox-store.json": { tables: TABLES, decoders, scenarios: recorded.filter((one) => !host.has(one.name)) },
  "mailbox-host.json": {
    tables: TABLES,
    scenarios: recorded.filter((one) => host.has(one.name)).map((one) => ({ ...one, layout: "host" })),
  },
};
for (const [name, content] of Object.entries(files)) {
  const fixture = join(out, name);
  writeFileSync(fixture, `${JSON.stringify(content, null, 1)}\n`);
  // The pre-commit hook formats JSON with biome: format here too, so a new recording is byte-identical to the
  // committed one.
  if (spawnSync("biome", ["format", "--write", fixture], { stdio: "inherit" }).status !== 0)
    throw new Error("biome format failed (run `. $OBC/tools/env.sh` first)");
}
console.log(
  `recorded ${recorded.length} scenarios, ${recorded.reduce((sum, scenario) => sum + scenario.steps.length, 0)} steps`,
);
