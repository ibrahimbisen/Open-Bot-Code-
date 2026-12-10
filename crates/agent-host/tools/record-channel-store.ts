// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Channel store recorder (AGENT-TASKS). Records tests/fixtures/channel-store.json from the REAL ChannelStore
// (src/backend/channel-store.ts) on a REAL CodeBotDatabase in a temporary folder (no Electron, the TS SQL path). Each
// scenario starts from an empty database; its steps are data (the Rust replay in tests/channel_store.rs runs the same
// steps on codebot_agent_host::channels::store). After each step the file keeps:
//   result | error {message, reference}   the value or the error the app would see
//   events, receipts                      the new rows of orchestration_events / orchestration_command_receipts
//   tables                                the channel side tables (contexts, reads, summaries, threads, channels), when changed
// Values are normalized the same way on both sides: each UUID is `<uuid:n>` (n in the order of first appearance), each
// ISO time is `<time>`. A null optional argument is passed as undefined.
// Run from the repo root:  $OBC/tools/heavy.sh bun crates/agent-host/tools/record-channel-store.ts
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect } from "effect";

const { CodeBotDatabase } = await import("../../../src/backend/codebot-database");
const { ChannelStore } = await import("../../../src/backend/channel-store");
const { ChannelService } = await import("../../../src/backend/channel-service");
const { errorReference } = await import("../../../packages/user-errors/src/reference");

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const AT = "2026-01-01T00:00:00.000Z";
const quote = (value: unknown) => `'${JSON.stringify(value).replace(/'/g, "''")}'`;
const text = (value: string | null) => (value === null ? "NULL" : `'${value}'`);

const channel = (id: string, extra: Record<string, unknown> = {}) => ({
  id,
  name: `channel-${id}`,
  title: "",
  instructions: "",
  members: [{ agentId: "a1" }, { agentId: "a2" }],
  leadAgentId: "a1",
  archived: false,
  revision: 3,
  createdAt: AT,
  ...extra,
});
const insertChannel = (value: { id: string }) =>
  `INSERT INTO projection_channels (channel_id, channel_json) VALUES ('${value.id}', ${quote(value)});`;

type MessageExtra = {
  author?: unknown;
  itemType?: string;
  deleted?: boolean;
  source?: string;
  text?: string;
  taskId?: string;
  status?: string;
};
const messageValue = (channelId: string, id: string, sequence: number, extra: MessageExtra = {}) => {
  const createdAt = `2026-01-01T00:${String(sequence).padStart(2, "0")}:00.000Z`;
  return {
    id,
    channelId,
    sequence,
    author: extra.author ?? { kind: "member", id: "local", name: "Me" },
    taskId: extra.taskId ?? null,
    superseded: false,
    message: {
      id,
      author: extra.itemType === "context-reset" ? "system" : "user",
      text: extra.text ?? `text of ${id}`,
      createdAt,
      status: extra.status ?? "completed",
      ...(extra.itemType ? { itemType: extra.itemType } : {}),
      ...(extra.source ? { source: extra.source } : {}),
    },
    ...(extra.deleted ? { deleted: true } : {}),
  } as Record<string, unknown>;
};
const message = (channelId: string, id: string, sequence: number, extra: MessageExtra = {}) =>
  `INSERT INTO projection_channel_messages (channel_id, message_id, sequence, message_json) VALUES ('${channelId}', '${id}', ${sequence}, ${quote(messageValue(channelId, id, sequence, extra))});`;

const taskValue = (channelId: string, id: string, state: string, extra: Record<string, unknown> = {}) => ({
  id,
  channelId,
  rootTaskId: id,
  parentTaskId: null,
  ownerAgentId: null,
  requestMessageId: "m1",
  attachmentDraftIds: [],
  instruction: `do ${id}`,
  expectedResult: "",
  sourceMessageIds: [],
  dependencies: [],
  resources: ["host"],
  state,
  revision: 1,
  assignmentCount: 0,
  error: null,
  ...extra,
});
const task = (channelId: string, id: string, state: string, extra: Record<string, unknown> = {}) =>
  `INSERT INTO projection_channel_tasks (task_id, channel_id, task_json) VALUES ('${id}', '${channelId}', ${quote(taskValue(channelId, id, state, extra))});`;

const assignmentValue = (
  channelId: string,
  id: string,
  taskId: string,
  agentId: string,
  state: string,
  deliveryId: string | null,
  extra: Record<string, unknown> = {},
) => ({
  id,
  channelId,
  taskId,
  agentId,
  taskRevision: 1,
  requestMessageId: "m1",
  resources: ["host"],
  pendingRevision: null,
  pendingOutcome: null,
  awaitedTaskIds: [],
  throughSequence: 0,
  summaryVersion: 0,
  deliveryId,
  turnId: null,
  state,
  ...extra,
});
const assignment = (
  channelId: string,
  id: string,
  taskId: string,
  agentId: string,
  state: string,
  deliveryId: string | null,
  extra: Record<string, unknown> = {},
) =>
  `INSERT INTO projection_channel_assignments (assignment_id, channel_id, task_id, delivery_id, assignment_json) VALUES ('${id}', '${channelId}', '${taskId}', ${text(deliveryId)}, ${quote(assignmentValue(channelId, id, taskId, agentId, state, deliveryId, extra))});`;

// c1: lead a1, messages 1..6 (m4 deleted, m6 a context-reset marker), tasks t1 queued (owner a2), t2 waiting on t1
// (no owner), t3 running (owner a1); assignments as1 (t3, a1, running, d1), as2 (t2, a1, completed, read t1 and t3: t3 is seen, t1 started again after),
// as3 (t1, a2, queued, no resources and no request message: the defaults).
// c2: archived, an assignment of a1 that would hold a turn. c3: a bad icon and a browser that is not a member.
const seed = [
  insertChannel(channel("c1", { title: "  General  " })),
  insertChannel(channel("c2", { archived: true, members: [{ agentId: "a1" }], leadAgentId: null })),
  insertChannel(
    channel("c3", { icon: { name: "Bad Icon", hue: 10 }, browser: { kind: "agent", agentId: "a9" }, title: "Third" }),
  ),
  message("c1", "m1", 1),
  message("c1", "m2", 2, { author: { kind: "agent", id: "a1", name: "Ada" } }),
  message("c1", "m3", 3, { itemType: "commentary" }),
  message("c1", "m4", 4, { deleted: true }),
  message("c1", "m5", 5),
  message("c1", "context-reset-1", 6, { itemType: "context-reset", source: "system" }),
  message("c2", "n1", 1),
  task("c1", "t1", "queued", { ownerAgentId: "a2" }),
  task("c1", "t2", "waiting", { dependencies: ["t1", "t3"] }),
  task("c1", "t3", "running", { ownerAgentId: "a1" }),
  task("c2", "u1", "queued", { ownerAgentId: "a1" }),
  assignment("c1", "as1", "t3", "a1", "running", "d1"),
  assignment("c1", "as2", "t2", "a1", "completed", null, { awaitedTaskIds: ["t1", "t3"] }),
  assignment("c1", "as3", "t1", "a2", "queued", "d3", { resources: undefined, requestMessageId: undefined }),
  assignment("c2", "bs1", "u1", "a1", "starting", "e1"),
].join("\n");

// The task waits of ChannelService.page: c5 holds a3 (running v1); c4 has two active assignments (x1, x2: full) and
// queued tasks that wait (w1: a3 busy in c5; w2, w4, w13: channel full) or not (settled dependencies, a paused root, no
// owner, a dependency that is not stored, a limited owner once `limited` names it).
const crew = { members: [{ agentId: "a3" }], leadAgentId: "a3" };
const seed2 = [
  insertChannel(channel("c4", crew)),
  insertChannel(channel("c5", { ...crew, name: "busy-room" })),
  task("c5", "v1", "running", { ownerAgentId: "a3" }),
  assignment("c5", "vs1", "v1", "a3", "running", "f1"),
  task("c4", "w1", "queued", { ownerAgentId: "a3" }),
  task("c4", "w3", "completed"),
  task("c4", "w2", "queued", { ownerAgentId: "a4", dependencies: ["w3"] }),
  task("c4", "w8", "failed", {
    parentTaskId: "w3",
    requestMessageId: "channel-reply-1",
    sourceMessageIds: ["channel-reply-1"],
  }),
  task("c4", "w4", "queued", { ownerAgentId: "a7", dependencies: ["w8"] }),
  task("c4", "w10", "waiting", { dependencies: ["w3"] }),
  task("c4", "w9", "queued", { ownerAgentId: "a8", dependencies: ["w10"] }),
  task("c4", "w12", "paused"),
  task("c4", "w11", "queued", { ownerAgentId: "a9", rootTaskId: "w12" }),
  task("c4", "w13", "queued", { ownerAgentId: "lim" }),
  task("c4", "w14", "queued"),
  task("c4", "w15", "queued", { ownerAgentId: "a10", dependencies: ["ghost"] }),
  task("c4", "w5", "running", { ownerAgentId: "a5" }),
  task("c4", "w6", "running", { ownerAgentId: "a6" }),
  assignment("c4", "x1", "w5", "a5", "running", "g1"),
  assignment("c4", "x2", "w6", "a6", "starting", "g2"),
  message("c4", "k1", 1),
  message("c4", "k2", 2),
  message("c4", "k3", 3),
].join("\n");

type Step = { op: string; args?: unknown[] };
const scenarios: Array<{ name: string; steps: Step[] }> = [
  {
    name: "reads",
    steps: [
      { op: "sql", args: [seed] },
      { op: "ids" },
      { op: "archivedIds" },
      { op: "get", args: ["c1"] },
      { op: "get", args: ["c3"] },
      { op: "get", args: ["missing"] },
      { op: "exists", args: ["c1"] },
      { op: "exists", args: ["missing"] },
      { op: "messages", args: ["c1", null, null] },
      { op: "messages", args: ["c1", 5, 2] },
      { op: "message", args: ["c1", "m2"] },
      { op: "message", args: ["c1", "m4"] },
      { op: "message", args: ["c1", "nope"] },
      { op: "task", args: ["c1", "t2"] },
      { op: "task", args: ["c1", "nope"] },
      { op: "tasks", args: ["c1"] },
      { op: "tasks", args: ["missing"] },
      { op: "assignments", args: ["c1"] },
      { op: "agentAssignments", args: ["c1", "a1"] },
      { op: "assignment", args: ["c1", "as3"] },
      { op: "assignment", args: ["c1", "nope"] },
      { op: "assignmentsInStates", args: ["c1", ["running", "queued"]] },
      { op: "assignmentsInStates", args: ["c1", []] },
      { op: "hasAssignmentInState", args: [["starting", "running", "queued"]] },
      { op: "hasAssignmentInState", args: [["interrupted"]] },
      { op: "hasAssignmentInState", args: [[]] },
      { op: "hasAgentAssignmentInState", args: ["a2", ["queued"]] },
      { op: "hasAgentAssignmentInState", args: ["a2", ["running"]] },
      { op: "agentWork", args: ["a1", ["starting", "running", "queued"]] },
      { op: "agentWork", args: ["a2", ["queued", "running"]] },
      { op: "agentWork", args: ["a1", []] },
      { op: "assignmentForDelivery", args: ["d3"] },
      { op: "assignmentForDelivery", args: ["nope"] },
      { op: "withSeenDependencies", args: ["c1"] },
      { op: "withSeenDependencies", args: ["c2"] },
      { op: "summary", args: ["c1"] },
      { op: "contextResetSequence", args: ["c1"] },
      { op: "contextResetSequence", args: ["c2"] },
    ],
  },
  {
    name: "pages",
    steps: [
      { op: "sql", args: [seed] },
      { op: "page", args: ["c1", null, null] },
      { op: "page", args: ["c1", null, 2] },
      { op: "page", args: ["c1", 5, 2] },
      { op: "page", args: ["c1", 2, 1] },
      { op: "pageWithoutExtent", args: ["c1", null, 2] },
      { op: "page", args: ["c2", null, 0] },
      { op: "page", args: ["missing", null, null] },
      { op: "olderExtent", args: ["c1", 5] },
      { op: "olderExtent", args: ["c1", 1] },
      { op: "olderExtent", args: ["missing", 3] },
    ],
  },
  {
    name: "contexts",
    steps: [
      { op: "sql", args: [seed] },
      { op: "executionThreads" },
      { op: "context", args: ["c1", "a1"] },
      { op: "context", args: ["c1", "a1"] },
      { op: "context", args: ["c1", "a2"] },
      { op: "context", args: ["c3", "a1"] },
      { op: "executionThreads" },
      { op: "contextThreads", args: ["c1"] },
      { op: "contexts", args: ["c1"] },
      { op: "contextThreadsForAgent", args: ["a1"] },
      { op: "allContextThreads" },
      { op: "channelForThread", args: ["nope"] },
      { op: "channelForContext", args: ["c3", "a1"] },
      { op: "acceptContext", args: ["c1", "a1", "s1", 4, 1] },
      { op: "acceptContext", args: ["c1", "a1", "s1", 4, 1] },
      { op: "acceptContext", args: ["c3", "a1", "s1", 2, 0] },
      { op: "acceptContext", args: ["c1", "a2", "s2", 0, 0] },
      { op: "context", args: ["c1", "a1"] },
      { op: "resetContextsForSession", args: ["s1"] },
      { op: "resetContextsForSession", args: ["s1"] },
      { op: "context", args: ["c1", "a1"] },
      { op: "clearAgentContexts", args: ["a1"] },
      { op: "clearAgentContexts", args: ["a9"] },
      { op: "contextThreadsForAgent", args: ["a1"] },
    ],
  },
  {
    name: "summaries-and-reads",
    steps: [
      { op: "sql", args: [seed] },
      { op: "summary", args: ["c1"] },
      { op: "saveSummary", args: ["c1", { version: 1, throughSequence: 3, text: "first" }] },
      { op: "summary", args: ["c1"] },
      { op: "saveSummary", args: ["c1", { version: 2, throughSequence: 5, text: "second" }] },
      { op: "summary", args: ["c1"] },
      { op: "markRead", args: ["c1", "local", 3, "op-1"] },
      { op: "markRead", args: ["c1", "local", 2, "op-2"] },
      { op: "markRead", args: ["c1", "local", 99, "op-3"] },
      { op: "markRead", args: ["c2", "local", 1, "op-4"] },
      { op: "markRead", args: ["c3", "alice", 4, "op-5"] },
      { op: "markRead", args: ["missing", "local", 1, "op-6"] },
      { op: "adoptReads", args: ["local", "local"] },
      { op: "adoptReads", args: ["local", "alice"] },
      { op: "adoptReads", args: ["local", "alice"] },
      { op: "adoptReads", args: ["nobody", "bob"] },
    ],
  },
  {
    name: "service-page",
    steps: [
      { op: "sql", args: [seed2] },
      { op: "servicePage", args: ["c4", null] },
      { op: "limited", args: [["lim"]] },
      { op: "servicePage", args: ["c4", null] },
      { op: "turnLimit", args: ["a3", 2] },
      { op: "servicePage", args: ["c4", null] },
      { op: "servicePage", args: ["c4", 3] },
      { op: "servicePage", args: ["c5", null] },
      { op: "servicePage", args: ["missing", null] },
    ],
  },
  {
    name: "service-seams",
    steps: [
      { op: "sql", args: [seed] },
      { op: "sql", args: [seed2] },
      { op: "ownsWaitingWork", args: ["a1"] },
      { op: "ownsWaitingWork", args: ["a2"] },
      { op: "ownsWaitingWork", args: ["a3"] },
      { op: "ownsWaitingWork", args: ["a4"] },
      { op: "ownsWaitingWork", args: ["a5"] },
      { op: "ownsWaitingWork", args: ["nobody"] },
      { op: "queueHold", args: ["a1"] },
      { op: "queueHold", args: ["a2"] },
      { op: "queueHold", args: ["a3"] },
      { op: "queueHold", args: ["a5"] },
      { op: "queueHold", args: ["a4"] },
      { op: "hasActiveWork" },
      { op: "mayDrain", args: ["a3"] },
      { op: "mayDrain", args: ["a4"] },
    ],
  },
  {
    name: "seams-without-work",
    steps: [
      { op: "hasActiveWork" },
      { op: "ownsWaitingWork", args: ["a1"] },
      { op: "queueHold", args: ["a1"] },
      { op: "mayDrain", args: ["a1"] },
    ],
  },
  {
    name: "delete",
    steps: [
      { op: "sql", args: [seed] },
      { op: "context", args: ["c1", "a1"] },
      { op: "markRead", args: ["c1", "local", 3, "op-1"] },
      { op: "saveSummary", args: ["c1", { version: 1, throughSequence: 3, text: "first" }] },
      { op: "delete", args: ["missing", "del-0"] },
      { op: "delete", args: ["c1", "del-1"] },
      { op: "exists", args: ["c1"] },
      { op: "ids" },
      { op: "executionThreads" },
      { op: "delete", args: ["c1", "del-2"] },
    ],
  },
  {
    name: "commits",
    steps: [
      { op: "sql", args: [seed] },
      { op: "sql", args: [message("c1", "s1", 7, { status: "streaming" })] },
      { op: "context", args: ["c1", "a1"] },
      { op: "acceptContext", args: ["c1", "a1", "s1", 6, 1] },
      { op: "saveSummary", args: ["c1", { version: 1, throughSequence: 5, text: "first" }] },
      {
        op: "commit",
        args: [
          "op-1",
          "c1",
          {
            messages: [
              messageValue("c1", "m2", 2, { author: { kind: "agent", id: "a1", name: "Ada" } }),
              messageValue("c1", "m9", 0, { text: "new message" }),
              messageValue("c1", "m4", 4, { text: "back from the dead" }),
            ],
          },
        ],
      },
      { op: "completedMessageChanges", args: ["c1"] },
      { op: "commit", args: ["op-2", "c1", { messages: [messageValue("c1", "m1", 1, { text: "edited" })] }] },
      { op: "completedMessageChanges", args: ["c1"] },
      { op: "summary", args: ["c1"] },
      { op: "context", args: ["c1", "a1"] },
      { op: "commit", args: ["op-3", "c1", { messages: [messageValue("c1", "s1", 7, { text: "streamed" })] }] },
      { op: "completedMessageChanges", args: ["c1"] },
      {
        op: "commit",
        args: [
          "op-4",
          "c1",
          {
            messages: [
              messageValue("c1", "m5", 5, { text: "twice" }),
              messageValue("c1", "m5", 5, { text: "twice" }),
              messageValue("c1", "m5", 5, { text: "three" }),
            ],
          },
        ],
      },
      { op: "completedMessageChanges", args: ["c1"] },
      { op: "commit", args: ["op-1", "c1", { messages: [messageValue("c1", "m1", 1, { text: "ignored" })] }] },
      {
        op: "commit",
        args: [
          "op-5",
          "c1",
          {
            tasks: [taskValue("c1", "t9", "queued", { ownerAgentId: "a1" })],
            assignments: [assignmentValue("c1", "as9", "t9", "a1", "queued", "d9")],
          },
        ],
      },
      { op: "tasks", args: ["c1"] },
      { op: "commit", args: ["op-6", "c1", { tasks: [{ id: "bad" }] }] },
      { op: "commitChannel", args: ["op-7", "c1", { browser: { kind: "member", agentId: "a9" } }] },
      { op: "commitChannel", args: ["op-8", "c1", { browser: { kind: "member", agentId: "a2" } }] },
      { op: "get", args: ["c1"] },
      {
        op: "update",
        args: ["c1", { messages: [messageValue("c1", "m3", 3, { itemType: "commentary", text: "x" })] }, "up-1"],
      },
      { op: "update", args: ["c1", {}, null] },
      { op: "commit", args: ["op-9", "missing", {}] },
      { op: "folderCalls" },
    ],
  },
  {
    name: "folders",
    steps: [
      { op: "sql", args: [seed] },
      { op: "commitChannel", args: ["f-1", "c1", { folders: ["/work/a", "/work/b"] }] },
      { op: "folderCalls" },
      { op: "commitChannel", args: ["f-2", "c1", { folders: ["/work/a", "/work/b"] }] },
      { op: "folderCalls" },
      { op: "commitChannel", args: ["f-3", "c1", { members: [{ agentId: "a1" }, { agentId: "a3" }] }] },
      { op: "folderCalls" },
      { op: "commitChannel", args: ["f-4", "c1", { archived: true }] },
      { op: "folderCalls" },
      { op: "commitChannel", args: ["f-5", "c1", { archived: false, folders: [] }] },
      { op: "folderCalls" },
      { op: "commitChannel", args: ["f-6", "c1", { folders: ["/x"] }] },
      { op: "commitChannel", args: ["f-7", "c2", { folders: ["/y"] }] },
      { op: "folderCalls" },
    ],
  },
  {
    name: "captures-and-deletes",
    steps: [
      { op: "sql", args: [seed] },
      { op: "context", args: ["c1", "a1"] },
      { op: "acceptContext", args: ["c1", "a1", "s1", 6, 1] },
      { op: "saveSummary", args: ["c1", { version: 1, throughSequence: 6, text: "first" }] },
      { op: "captureMessage", args: ["c1", messageValue("c1", "live", 0, { text: "one", status: "streaming" })] },
      { op: "captureMessage", args: ["c1", messageValue("c1", "live", 0, { text: "one two", status: "streaming" })] },
      {
        op: "captureMessage",
        args: ["c1", messageValue("c1", "live", 0, { text: "one two three", status: "streaming" })],
      },
      { op: "captureMessage", args: ["c1", messageValue("c1", "live", 0, { text: "done" })] },
      { op: "completedMessageChanges", args: ["c1"] },
      { op: "captureMessage", args: ["c1", messageValue("c1", "other", 0, { text: "x" })] },
      { op: "deleteMessage", args: ["c1", "m2"] },
      { op: "message", args: ["c1", "m2"] },
      { op: "summary", args: ["c1"] },
      { op: "context", args: ["c1", "a1"] },
      { op: "commit", args: ["d-1", "c1", { messages: [messageValue("c1", "m2", 2, { text: "revived" })] }] },
      { op: "message", args: ["c1", "m2"] },
      { op: "deleteMessage", args: ["c1", "live"] },
      { op: "completedMessageChanges", args: ["c1"] },
      { op: "deleteHistory", args: ["c3"] },
      { op: "deleteHistory", args: ["c1"] },
      { op: "summary", args: ["c1"] },
      { op: "messages", args: ["c1", null, -1] },
      { op: "deleteHistory", args: ["c2"] },
      { op: "folderCalls" },
    ],
  },
];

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
    if (value && typeof value === "object")
      return Object.fromEntries(Object.entries(value).map(([key, item]) => [text(key), norm(item)]));
    return value;
  };
  return norm;
}

const TABLES: Array<[string, string]> = [
  ["channels", "SELECT channel_id FROM projection_channels ORDER BY channel_id"],
  [
    "contexts",
    "SELECT channel_id, agent_id, thread_id, session_id, through_sequence, summary_version FROM projection_channel_contexts ORDER BY channel_id, agent_id",
  ],
  [
    "reads",
    "SELECT channel_id, member_id, through_sequence FROM projection_channel_reads ORDER BY channel_id, member_id",
  ],
  [
    "summaries",
    "SELECT channel_id, version, through_sequence, text FROM projection_channel_summaries ORDER BY channel_id",
  ],
  [
    "threads",
    "SELECT thread_id, agent_id, title, active_turn_id, created_at, updated_at FROM projection_threads ORDER BY agent_id, title, created_at",
  ],
  [
    "messages",
    "SELECT channel_id, COUNT(*) AS count FROM projection_channel_messages GROUP BY channel_id ORDER BY channel_id",
  ],
  [
    "messageRows",
    "SELECT channel_id, message_id, sequence, message_json FROM projection_channel_messages ORDER BY channel_id, sequence",
  ],
  ["taskRows", "SELECT task_id, channel_id, task_json FROM projection_channel_tasks ORDER BY channel_id, task_id"],
  [
    "assignmentRows",
    "SELECT assignment_id, channel_id, task_id, delivery_id, assignment_json FROM projection_channel_assignments ORDER BY channel_id, assignment_id",
  ],
];

async function runScenario(scenario: { name: string; steps: Step[] }) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "channel-store-")));
  const userData = join(root, "userData");
  mkdirSync(userData, { recursive: true });
  const norm = normalizer();
  const db = new CodeBotDatabase(userData);
  const initialized = db.initialize() as unknown;
  if (Effect.isEffect(initialized)) await Effect.runPromise(initialized as Effect.Effect<unknown, unknown>);
  const folderCalls: string[][] = [];
  const store = new ChannelStore(db, (agentIds) => folderCalls.push([...agentIds]));
  const limited = new Set<string>();
  const turnLimits = new Map<string, number>();
  const service = new ChannelService(
    db,
    {} as any,
    {} as any,
    {
      usageLimited: (agentId: string) => limited.has(agentId),
      channelTurnLimit: (agentId: string) => turnLimits.get(agentId),
    } as any,
  );
  const connection = db.connection;
  let lastSequence = 0;
  const seenReceipts = new Set<string>();
  let previousTables = "";
  const steps: any[] = [];
  for (const step of scenario.steps) {
    const args = (step.args ?? []).map((arg) => (arg === null ? undefined : arg));
    const entry: any = { op: step.op };
    if (step.args) entry.args = step.args;
    try {
      const result = runOp(step.op, args);
      entry.result = norm(result === undefined ? null : result);
      // The order of `allContextThreads` follows the (random) thread ids: compare it sorted after normalizing.
      if (step.op === "allContextThreads") entry.result.sort();
    } catch (error) {
      const text = error instanceof Error ? error.message : String(error);
      entry.error = norm({ message: text, reference: errorReference(error) });
    }
    const events = connection
      .prepare(
        "SELECT sequence, command_id, aggregate_type, aggregate_id, event_type, payload_json FROM orchestration_events WHERE sequence > ? ORDER BY sequence",
      )
      .all(lastSequence) as any[];
    if (events.length > 0) lastSequence = Number(events[events.length - 1].sequence);
    entry.events = norm(
      events.map((row) => [
        row.command_id,
        row.aggregate_type,
        row.aggregate_id,
        row.event_type,
        JSON.parse(row.payload_json),
      ]),
    );
    const receipts = (
      connection
        .prepare(
          "SELECT command_id, result_json FROM orchestration_command_receipts ORDER BY first_sequence, command_id",
        )
        .all() as any[]
    ).filter((row) => !seenReceipts.has(row.command_id));
    for (const row of receipts) seenReceipts.add(row.command_id);
    entry.receipts = norm(receipts.map((row) => [row.command_id, JSON.parse(row.result_json)]));
    const tables = Object.fromEntries(
      TABLES.map(([name, sql]) => [name, (connection.prepare(sql).all() as any[]).map((row) => Object.values(row))]),
    );
    const raw = JSON.stringify(tables);
    if (raw !== previousTables) {
      previousTables = raw;
      entry.tables = norm(tables);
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
      case "ids":
        return store.ids();
      case "archivedIds":
        return [...store.archivedIds()].sort();
      case "get":
        return store.get(args[0]);
      case "exists":
        return store.exists(args[0]);
      case "messages":
        return store.messages(args[0], args[1], args[2]);
      case "message":
        return store.message(args[0], args[1]);
      case "task":
        return store.task(args[0], args[1]);
      case "tasks":
        return store.tasks(args[0]);
      case "assignments":
        return store.assignments(args[0]);
      case "agentAssignments":
        return store.agentAssignments(args[0], args[1]);
      case "assignment":
        return store.assignment(args[0], args[1]);
      case "assignmentsInStates":
        return store.assignmentsInStates(args[0], args[1]);
      case "hasAssignmentInState":
        return store.hasAssignmentInState(args[0]);
      case "hasAgentAssignmentInState":
        return store.hasAgentAssignmentInState(args[0], args[1]);
      case "agentWork":
        return store.agentWork(args[0], args[1]);
      case "assignmentForDelivery":
        return store.assignmentForDelivery(args[0]);
      case "withSeenDependencies":
        return store.withSeenDependencies(args[0], store.tasks(args[0]));
      case "page":
        return store.page(args[0], args[1], args[2]);
      case "pageWithoutExtent":
        return store.pageWithoutExtent(args[0], args[1], args[2]);
      case "olderExtent":
        return store.olderExtent(args[0], args[1]);
      case "context":
        return store.context(args[0], args[1]);
      case "executionThreads":
        return store.executionThreads();
      case "contextThreads":
        return store.contextThreads(args[0]);
      case "contexts":
        return store.contexts(args[0]);
      case "contextResetSequence":
        return store.contextResetSequence(args[0]);
      case "contextThreadsForAgent":
        return store.contextThreadsForAgent(args[0]);
      case "clearAgentContexts":
        return store.clearAgentContexts(args[0]);
      case "allContextThreads":
        return store.allContextThreads();
      case "channelForThread":
        return store.channelForThread(args[0]);
      case "channelForContext":
        return store.channelForThread(store.context(args[0], args[1]).threadId);
      case "acceptContext":
        return store.acceptContext(args[0], args[1], args[2], args[3], args[4]);
      case "resetContextsForSession":
        return store.resetContextsForSession(args[0]);
      case "summary":
        return store.summary(args[0]);
      case "saveSummary":
        return store.saveSummary(args[0], args[1]);
      case "adoptReads":
        return store.adoptReads(args[0], args[1]);
      case "markRead":
        return store.markRead(args[0], args[1], args[2], args[3]);
      case "delete":
        return store.delete(args[0], args[1]);
      case "commit":
        return store.commit(args[0], {
          channel: store.get(args[1]),
          messages: [],
          tasks: [],
          assignments: [],
          ...args[2],
        });
      case "commitChannel":
        return store.commit(args[0], {
          channel: { ...store.get(args[1]), ...args[2] },
          messages: [],
          tasks: [],
          assignments: [],
        });
      case "update":
        return store.update(store.get(args[0]), args[1], args[2]);
      case "captureMessage":
        return store.captureMessage(store.get(args[0]), args[1]);
      case "deleteMessage": {
        const entry = store.message(args[0], args[1]);
        if (!entry) throw new Error("no such message");
        return store.deleteMessage(store.get(args[0]), entry);
      }
      case "deleteHistory":
        return store.deleteHistory(store.get(args[0]));
      case "completedMessageChanges":
        return store.completedMessageChanges(args[0]);
      case "folderCalls":
        return folderCalls.splice(0);
      case "limited":
        limited.clear();
        for (const agentId of args[0]) limited.add(agentId);
        return null;
      case "turnLimit":
        turnLimits.set(args[0], args[1]);
        return null;
      case "servicePage":
        return service.page(args[0], args[1]);
      case "ownsWaitingWork":
        return service.ownsWaitingWork(args[0]);
      case "queueHold":
        return service.queueHold(args[0]);
      case "hasActiveWork":
        return service.hasActiveWork();
      case "mayDrain":
        return service.mayDrain(args[0]);
      default:
        throw new Error(`unknown op ${op}`);
    }
  }
}

const recorded = [];
for (const scenario of scenarios) recorded.push(await runScenario(scenario));
const file = join(out, "channel-store.json");
writeFileSync(
  file,
  `${JSON.stringify({ generator: "crates/agent-host/tools/record-channel-store.ts", scenarios: recorded }, null, 1)}\n`,
);
console.log(
  `wrote ${file}: ${recorded.length} scenarios, ${recorded.reduce((sum, scenario) => sum + scenario.steps.length, 0)} steps`,
);
