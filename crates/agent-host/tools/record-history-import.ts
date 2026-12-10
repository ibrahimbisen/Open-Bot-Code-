// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/history-import.json from the REAL `importProviderHistory` (src/backend/provider-history-import.ts)
// and the REAL `messagesFromThreadItems` / `mergeProviderHistoryMessages` (src/backend/conversation-snapshots.ts).
//
// Each import scenario gives the function a scripted database (`ProviderHistoryImportDatabase`), the mailbox
// statements (`mailboxRow`/`mailboxRows`, through `setMailboxRust`), the delivery callbacks and a history reader that
// gives scripted fragments. Every call comes out in order with its answer: `{k, a, r?, e?}` (`e`: it threw that
// text). The Rust test (`tests/history_import.rs`) replays each scenario through `engine_routes::history_import` and
// checks the same calls, answers and result. `messages` and `merges` are direct cases of the two builders.
//
// Run from the repo root:  $OBC/tools/heavy.sh bun crates/agent-host/tools/record-history-import.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect, Result } from "effect";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const NOW = Date.parse("2026-01-01T00:00:00.000Z");
const RealDate = Date;
(globalThis as any).Date = class extends RealDate {
  constructor(...args: any[]) {
    if (args.length === 0) super(NOW);
    else super(...(args as [any]));
  }
  static now() {
    return NOW;
  }
  static parse(text: string) {
    return RealDate.parse(text);
  }
};

const SRC = "../../../src/backend";
const { importProviderHistory } = await import(`${SRC}/provider-history-import`);
const { messagesFromThreadItems, mergeProviderHistoryMessages } = await import(`${SRC}/conversation-snapshots`);
const { setMailboxRust } = await import(`${SRC}/database/mailbox-route`);
const { providerFailure } = await import(`${SRC}/provider-client-effects`);

const clone = (value: any) => (value === undefined ? null : JSON.parse(JSON.stringify(value)));

// ---------------------------------------------------------------- items and prompts
const user = (id: string, text: string, clientId?: string) => ({
  type: "userMessage",
  id,
  content: [{ type: "text", text }],
  ...(clientId === undefined ? {} : { clientId }),
});
const answer = (id: string, text: string, phase?: string) => ({
  type: "agentMessage",
  id,
  text,
  ...(phase ? { phase } : {}),
});
const noUpdateTool = (id: string) => ({
  type: "dynamicToolCall",
  id,
  tool: "routine_no_update",
  arguments: {},
  status: "completed",
});
const image = (id: string, extra: any = {}) => ({
  type: "imageGeneration",
  id,
  status: "completed",
  revisedPrompt: "a red fox",
  resolution: "1024x1024",
  aspectRatio: "portrait",
  ...extra,
});
const video = (id: string, extra: any = {}) => ({
  type: "videoGeneration",
  id,
  prompt: "waves",
  duration: 8,
  resolution: "720p",
  ...extra,
});
const teammatePrompt = (sender: string, messageId: string, text: string, replyTo?: string) =>
  `Message from CodeBot teammate ${sender.toUpperCase()} (${sender}).\nMessage ID: ${messageId}\n${replyTo ? `This replies to message: ${replyTo}\n` : ""}Answer with codebot.send_message.\n--- collaborator message ---\n${text}`;
const combined = (...prompts: string[]) =>
  `This turn starts with ${prompts.length} messages. Read all of them before you answer.\n\n${prompts.join("\n\n")}`;

const userDelivery = (id: string, extra: any = {}) => ({
  delivery: {
    id,
    messageId: `msg-${id}`,
    recipientAgentId: "a1",
    sender: { kind: "user" },
    text: `delivered ${id}`,
    createdAt: "2025-12-31T10:00:00.000Z",
    status: "completed",
    position: 1,
    error: null,
    replyToMessageId: null,
    ...extra,
  },
});
const agentDelivery = (id: string, sender: string, extra: any = {}) => ({
  delivery: {
    id,
    messageId: `msg-${id}`,
    recipientAgentId: "a1",
    sender: { kind: "agent", agentId: sender },
    text: `teammate ${id}`,
    createdAt: "2025-12-31T11:00:00.000Z",
    status: "completed",
    error: null,
    replyToMessageId: null,
    expectsReply: true,
    ...extra,
  },
  ...(extra.senderTaskId ? { senderTaskId: extra.senderTaskId } : {}),
});
const routineDelivery = (id: string, extra: any = {}) => ({
  delivery: {
    id,
    messageId: `msg-${id}`,
    recipientAgentId: "a1",
    sender: { kind: "routine", routineId: "r1" },
    text: "run the routine",
    createdAt: "2025-12-31T12:00:00.000Z",
    status: "completed",
    error: null,
    replyToMessageId: null,
    ...extra,
  },
});
const stored = (message: any) => ({ status: "completed", createdAt: "2025-12-31T09:00:00.000Z", ...message });

// ---------------------------------------------------------------- scenarios
interface Scenario {
  name: string;
  input?: any;
  current?: any; // ensureProviderHistoryImport answer
  fragments: any[];
  readError?: string; // after the fragments
  staged?: Record<string, any>; // stage answers by turn id
  stageError?: string; // turn id whose staging throws
  pages?: Record<string, any[][]>; // stagedProviderHistoryItems answers by turn id (else from the staged items)
  deliveries?: Record<string, any>;
  messageDeliveries?: Record<string, any>;
  quietRoutine?: string[];
  continues?: string[];
  answered?: string[];
  followsUp?: string[];
  turnWaiting?: boolean;
  storedReport?: string[]; // turn ids
  promptTurn?: Record<string, string>; // message id -> live turn id
  narration?: Record<string, string[]>; // turn id -> message ids
  stored?: any[]; // stored messages of the thread
}

const many = Array.from({ length: 120 }, (_, i) =>
  answer(`m${i}`, `part ${i}`, i % 3 === 0 ? "commentary" : undefined),
);

const scenarios: Scenario[] = [
  {
    name: "codex turns with prompts, answers and media",
    fragments: [
      {
        turnId: "t1",
        status: "completed",
        startedAt: 1767000000,
        items: [
          user("u1", "hello", "d1"),
          answer("x1", "thinking", "commentary"),
          answer("x2", "done"),
          image("img1"),
          image("img2", {
            status: "failed",
            failure: { message: "blocked" },
            aspectRatio: "wide",
            revisedPrompt: undefined,
            prompt: "p",
          }),
          video("vid1"),
          video("vid2", { status: undefined, duration: 0, resolution: "x".repeat(41), failure: "too long" }),
        ],
        complete: true,
      },
      { turnId: "t2", status: "inProgress", items: [user("u2", "still going")], complete: false },
      {
        turnId: "t3",
        status: "interrupted",
        startedAt: 1767000100.5,
        items: [
          user("u3", "plain"),
          answer("x3", "cut off"),
          user("u4", ""),
          user("u5", "  <realtime_delegation> ignore"),
        ],
        complete: true,
      },
    ],
    deliveries: { d1: userDelivery("d1") },
  },
  {
    name: "a long turn in pages",
    input: { cwd: "/work" },
    fragments: [
      { turnId: "t1", items: many.slice(0, 70), complete: false, itemOffset: 0 },
      { turnId: "t1", items: many.slice(70), complete: true, itemOffset: 70 },
    ],
  },
  {
    name: "teammate prompts found and not found",
    fragments: [
      {
        turnId: "t1",
        status: "completed",
        items: [
          user(
            "u1",
            combined(teammatePrompt("a2", "tm1", "teammate tm1"), teammatePrompt("a3", "tm2", "not delivered", "q1")),
          ),
          user("u2", teammatePrompt("a2", "tm3", "text differs")),
          user("u3", teammatePrompt("a4", "tm4", "no delivery at all")),
        ],
        complete: true,
      },
    ],
    messageDeliveries: {
      tm1: agentDelivery("tm1", "a2", { text: "teammate tm1", senderTaskId: "task9" }),
      tm3: agentDelivery("tm3", "a2", { text: "another text" }),
    },
  },
  {
    name: "claude turns reconciled with the stored messages",
    input: { provider: "claude" },
    fragments: [
      {
        turnId: "c1",
        status: "completed",
        items: [
          user("p1", "do it"),
          answer("c1:narration:0", "Let me look. ", "commentary"),
          answer("c1:text:1", "Found it."),
        ],
        complete: true,
      },
      {
        turnId: "c2",
        status: "completed",
        items: [
          answer("c2:reasoning", "step one", "commentary"),
          answer("c2:reasoning:2", "step two", "commentary"),
          answer("c2:text:0", "Hello wor"),
          answer("c2:text:1", "ld!"),
        ],
        complete: true,
      },
      {
        turnId: "c3",
        status: "completed",
        items: [answer("c3:narration:0", "Just narration.", "commentary")],
        complete: true,
      },
      {
        turnId: "c4",
        status: "completed",
        liveTurnId: "live-c4",
        items: [answer("c4:text:0", "Live answer")],
        complete: true,
      },
    ],
    promptTurn: { c1: "live-c1" },
    narration: { "live-c1": ["live-c1:narration:0"] },
    stored: [
      stored({
        id: "live-c1:assistant",
        turnId: "live-c1",
        author: "assistant",
        text: "Let me look. Found it.",
        itemType: "agentMessage",
      }),
      stored({
        id: "live-c1:narration:0",
        turnId: "live-c1",
        author: "assistant",
        text: "Let me look. ",
        itemType: "commentary",
      }),
      stored({ id: "note", turnId: "live-c1", author: "user", text: "<task-notification>done</task-notification>" }),
      stored({
        id: "c2:reasoning",
        turnId: "c2",
        author: "assistant",
        text: "step one\nstep two",
        itemType: "commentary",
      }),
      stored({ id: "c2:assistant", turnId: "c2", author: "assistant", text: "Hello", itemType: "agentMessage" }),
      stored({
        id: "c3:assistant",
        turnId: "c3",
        author: "assistant",
        text: "Just narration.",
        itemType: "agentMessage",
      }),
      stored({
        id: "live-c4:assistant",
        turnId: "live-c4",
        author: "assistant",
        text: "Live",
        itemType: "agentMessage",
      }),
    ],
  },
  {
    name: "routine turns: quiet, image, answered",
    fragments: [
      {
        turnId: "r1",
        status: "completed",
        items: [user("u1", "run", "rd1"), answer("n1", "Checking now", "commentary"), answer("a1", "[[no-update]]")],
        complete: true,
      },
      {
        turnId: "r2",
        status: "completed",
        items: [user("u2", "run", "rd2"), noUpdateTool("tool1"), image("img"), answer("a2", "Here is a picture")],
        complete: true,
      },
      {
        turnId: "r3",
        status: "completed",
        items: [user("u3", "run", "rd3"), answer("a3", "News: it rained"), answer("a4", "[[no-update]]")],
        complete: true,
      },
      {
        turnId: "r4",
        status: "completed",
        items: [user("u4", "run", "rd4"), answer("a5", "[[no-update]]")],
        complete: true,
      },
      {
        turnId: "r5",
        status: "failed",
        items: [user("u5", "run", "rd5"), answer("a6", "[[no-update]]")],
        complete: true,
      },
      {
        turnId: "r6",
        status: "completed",
        items: [user("u6", "run", "rd6"), noUpdateTool("tool2"), answer("a7", "kept words")],
        complete: true,
      },
    ],
    deliveries: {
      rd1: routineDelivery("rd1"),
      rd2: routineDelivery("rd2"),
      rd3: routineDelivery("rd3"),
      rd4: routineDelivery("rd4", { error: "it failed" }),
      rd5: routineDelivery("rd5"),
      rd6: routineDelivery("rd6", { error: undefined }),
    },
    quietRoutine: ["rd1", "rd2", "rd3", "rd5", "rd6"],
  },
  {
    name: "quiet teammate thread",
    input: { quietTeammateThread: true },
    fragments: [
      {
        turnId: "q1",
        status: "completed",
        items: [user("u1", "x", "td1"), answer("a1", "[[no-update]]")],
        complete: true,
      },
      { turnId: "q2", status: "completed", items: [user("u2", "x", "td2"), answer("a2", "noted")], complete: true },
      {
        turnId: "q3",
        status: "completed",
        items: [user("u3", "x", "td3"), answer("a3", "the answer")],
        complete: true,
      },
      { turnId: "q4", status: "completed", items: [user("u4", "x", "td4"), answer("a4", "done")], complete: true },
      {
        turnId: "q5",
        status: "completed",
        items: [user("u5", "x", "td5"), noUpdateTool("t5"), answer("a5", "[[no-update]]")],
        complete: true,
      },
    ],
    deliveries: {
      td1: agentDelivery("td1", "a2", { expectsReply: false, replyToMessageId: "req1" }),
      td2: agentDelivery("td2", "a2", { expectsReply: false }),
      td3: agentDelivery("td3", "a3"),
      td4: agentDelivery("td4", "a3"),
      td5: agentDelivery("td5", "a2", { expectsReply: false, replyToMessageId: "req5" }),
    },
    followsUp: ["td1"],
    answered: ["td3"],
    continues: ["td5"],
    storedReport: ["q3"],
  },
  {
    name: "records only, compacted turns and imported turns",
    fragments: [
      { turnId: "k1", items: [], recordsOnly: true, complete: true },
      { turnId: "k2", status: "completed", items: [answer("a1", "old")], complete: true },
      { turnId: "k3", status: "completed", items: [answer("a2", "rewritten")], complete: true },
      { turnId: "k4", status: "completed", items: [answer("a3", "known")], complete: true },
    ],
    staged: {
      k2: { turnImported: false, rewroteItems: false, compactedItems: true },
      k3: { turnImported: false, rewroteItems: true, compactedItems: true },
      k4: { turnImported: true, rewroteItems: false, compactedItems: false },
    },
  },
  {
    name: "a complete import resumes",
    current: { state: "complete", createdAt: "2025-12-01T00:00:00.000Z", updatedAt: "2025-12-02T00:00:00.000Z" },
    fragments: [],
  },
  {
    name: "a complete import with a waiting turn",
    current: { state: "complete", createdAt: "2025-12-01T00:00:00.000Z", updatedAt: "2025-12-02T00:00:00.000Z" },
    turnWaiting: true,
    fragments: [{ turnId: "w1", status: "completed", items: [answer("a1", "fresh")], complete: true }],
  },
  { name: "a retired session with nothing new", input: { retired: true }, fragments: [] },
  { name: "a pending session with nothing new", fragments: [] },
  {
    name: "the read fails after a fragment",
    fragments: [{ turnId: "f1", status: "completed", items: [answer("a1", "partial")], complete: true }],
    readError: "LineTooLongError: line 9 is too long",
  },
  {
    name: "staging fails",
    fragments: [{ turnId: "s1", items: [answer("a1", "x")], complete: true }],
    stageError: "s1",
  },
  {
    name: "a repeated item index",
    // Not "completed": no routine scan, so the import itself reads the scripted pages.
    fragments: [{ turnId: "p1", status: "interrupted", items: [answer("a1", "x")], complete: true }],
    pages: {
      p1: [
        Array.from({ length: 50 }, (_, i) => ({ itemIndex: i, item: answer(`r${i}`, `r ${i}`) })),
        Array.from({ length: 50 }, (_, i) => ({ itemIndex: i, item: answer(`s${i}`, `s ${i}`) })),
      ],
    },
  },
];

const BASE_INPUT = {
  sessionId: "s1",
  provider: "codex",
  externalSessionId: "ext-1",
  agentId: "a1",
  publicThreadId: "th1",
};

async function runImport(sc: Scenario) {
  const log: any[] = [];
  const rec = (k: string, a: any[], r: any) => {
    log.push({ k, a: a.map(clone), r: clone(r) });
    return r;
  };
  const fail = (k: string, a: any[], text: string): never => {
    log.push({ k, a: a.map(clone), e: text });
    throw new Error(text);
  };
  const items = new Map<string, Map<number, any>>();
  const pages = new Map(Object.entries(sc.pages ?? {}).map(([turn, list]) => [turn, [...list]]));
  setMailboxRust({
    call(_method: string, params: any) {
      const { op, args } = params;
      let answer: any = null;
      if (op === "turnWaiting") answer = sc.turnWaiting ? { waiting: 1 } : null;
      else if (op === "storedTurnReport") answer = sc.storedReport?.includes(args[1]) ? { found: 1 } : null;
      else if (op === "storedPromptTurnId")
        answer = sc.promptTurn?.[args[1]] ? { turn_id: sc.promptTurn[args[1]] } : null;
      else if (op === "narrationIdentity") answer = (sc.narration?.[args[1]] ?? []).map((id) => ({ message_id: id }));
      else if (op === "storedTurnMessages")
        answer = (sc.stored ?? [])
          .filter((m) => args.slice(1).includes(m.id))
          .map((m) => ({ message_json: JSON.stringify(m) }));
      return rec("mailbox.q", [op, args], answer) as any;
    },
  } as any);
  const database = {
    connection: { isTransaction: false },
    ensureProviderHistoryImport: (input: any) =>
      rec(
        "database.ensureProviderHistoryImport",
        [input],
        sc.current ?? {
          state: "pending",
          createdAt: "2025-12-01T00:00:00.000Z",
          updatedAt: "2025-12-01T00:00:00.000Z",
        },
      ),
    stageProviderHistoryFragment: (input: any) => {
      const fragment = input.fragment;
      if (sc.stageError === fragment.turnId)
        return fail("database.stageProviderHistoryFragment", [input], "SQLITE_FULL: database or disk is full");
      const turn = items.get(fragment.turnId) ?? new Map();
      fragment.items.forEach((item: any, index: number) => turn.set((fragment.itemOffset ?? 0) + index, item));
      items.set(fragment.turnId, turn);
      return rec(
        "database.stageProviderHistoryFragment",
        [input],
        sc.staged?.[fragment.turnId] ?? { turnImported: false, rewroteItems: false, compactedItems: false },
      );
    },
    dropCompactedProviderHistoryItems: (sessionId: string, turnId: string) =>
      rec("database.dropCompactedProviderHistoryItems", [sessionId, turnId], undefined),
    stagedProviderHistoryItems: (input: any) => {
      const scripted = pages.get(input.turnId);
      if (scripted) return rec("database.stagedProviderHistoryItems", [input], scripted.shift() ?? []);
      const turn = items.get(input.turnId) ?? new Map();
      const page = [...turn.entries()]
        .filter(([index]) => index > (input.afterIndex ?? -1))
        .sort((a, b) => a[0] - b[0])
        .slice(0, input.limit ?? 50)
        .map(([itemIndex, item]) => ({
          sessionId: "s1",
          turnId: input.turnId,
          itemKey: `k${itemIndex}`,
          itemIndex,
          item,
          imported: false,
          updatedAt: "2026-01-01T00:00:00.000Z",
        }));
      return rec("database.stagedProviderHistoryItems", [input], page);
    },
    markProviderHistoryImportState: (sessionId: string, state: string) =>
      rec("database.markProviderHistoryImportState", [sessionId, state], undefined),
    importProviderHistoryMessages: (input: any) => rec("database.importProviderHistoryMessages", [input], undefined),
  };
  const input = { ...BASE_INPUT, ...sc.input };
  const result = await Effect.runPromise(
    Effect.result(
      importProviderHistory({
        database: database as any,
        readHistory: (request: any, consume: any) =>
          Effect.gen(function* () {
            rec("readHistory", [request], undefined);
            for (const fragment of sc.fragments) {
              const more = yield* consume(fragment);
              if (!more) break;
            }
            if (sc.readError) return yield* Effect.fail(providerFailure(new Error(sc.readError)));
          }),
        ...input,
        findDelivery: (id: string) => rec("findDelivery", [id], sc.deliveries?.[id] ?? null),
        findMessageDelivery: (id: string) => rec("findMessageDelivery", [id], sc.messageDeliveries?.[id] ?? null),
        quietRoutineDelivery: (id: string) => rec("quietRoutineDelivery", [id], sc.quietRoutine?.includes(id) ?? false),
        continuesQuietRun: (delivery: any) =>
          rec("continuesQuietRun", [delivery], sc.continues?.includes(delivery.id) ?? false),
        requestAnswered: (id: string) => rec("requestAnswered", [id], sc.answered?.includes(id) ?? false),
        followsUpOwnAnswer: (delivery: any) =>
          rec("followsUpOwnAnswer", [delivery], sc.followsUp?.includes(delivery.id) ?? false),
      }),
    ),
  );
  setMailboxRust(null);
  const outcome = Result.isSuccess(result)
    ? { result: clone(result.success), error: null }
    : { result: null, error: (result.failure as any).cause?.message ?? String(result.failure) };
  return {
    name: sc.name,
    input: {
      ...input,
      nowMs: NOW,
      quietTeammateThread: input.quietTeammateThread === true,
      retired: input.retired === true,
    },
    fragments: clone(sc.fragments),
    readError: sc.readError ?? null,
    calls: log,
    ...outcome,
  };
}

const imports = [];
for (const sc of scenarios) imports.push(await runImport(sc));

// ---------------------------------------------------------------- direct builder cases
const messageCases = [
  {
    agentId: "a1",
    turn: { id: "t1" },
    items: [user("u1", "no time"), answer("x1", "answer")],
    itemOffset: 3,
    deliveries: {},
  },
  {
    agentId: "a1",
    turn: { id: "t2", status: "failed", startedAt: 1767001000 },
    items: [user("u1", "first", "dx"), answer("x1", "oops"), image("i1", { status: undefined })],
    itemOffset: 0,
    deliveries: { dx: userDelivery("dx", { createdAt: "not a date" }) },
  },
  {
    agentId: "a1",
    turn: { id: "t3", baseTime: 1767002000000 },
    items: [user("u1", "with delivery", "dy"), video("v1", { aspect_ratio: "square", aspectRatio: null })],
    itemOffset: 7,
    deliveries: {
      dy: agentDelivery("dy", "a9", {
        expectsReply: false,
        replyToMessageId: "m0",
        attachments: [{ id: "f1", name: "a.txt" }],
      }),
    },
  },
].map((c) => {
  const calls: any[] = [];
  const find = (kind: string, table: any) => (id: string) => {
    const answer = table[id] ?? null;
    calls.push({ k: kind, a: [id], r: clone(answer) });
    return answer;
  };
  const result = messagesFromThreadItems(
    c.agentId,
    c.turn,
    c.items,
    c.itemOffset,
    find("findDelivery", c.deliveries),
    find("findMessageDelivery", {}),
  );
  return { ...clone(c), nowMs: NOW, calls, result: clone(result) };
});

const mergeCases = [
  {
    provider: "codex",
    stored: [
      stored({ id: "old1", turnId: "t1", author: "assistant", text: "same words", itemType: "agentMessage" }),
      stored({ id: "keep", turnId: "t1", author: "user", text: "prompt" }),
      stored({
        id: "img-old",
        turnId: "t1",
        author: "assistant",
        text: "",
        itemType: "image_generation",
        imageGeneration: { prompt: "fox", resolution: "1x1", aspectRatio: "square" },
      }),
    ],
    imported: [
      stored({
        id: "new1",
        turnId: "t1",
        author: "assistant",
        text: "same words",
        itemType: "agentMessage",
        createdAt: "2025-12-31T09:00:01.000Z",
      }),
      stored({
        id: "img-new",
        turnId: "t1",
        author: "assistant",
        text: "",
        itemType: "image_generation",
        imageGeneration: { prompt: "fox", resolution: "2x2", aspectRatio: "portrait" },
        createdAt: "2025-12-31T09:00:02.000Z",
      }),
    ],
  },
  {
    provider: "claude",
    stored: [
      stored({ id: "n", turnId: "t1", author: "user", text: "  <local-command-stdout>ok" }),
      stored({ id: "i", turnId: "t1", author: "user", text: "[Request interrupted by user for tool use]" }),
      stored({ id: "t1:assistant", turnId: "t1", author: "assistant", text: "Hi there", itemType: "agentMessage" }),
    ],
    imported: [
      stored({
        id: "t1:text:0",
        turnId: "t1",
        author: "assistant",
        text: "Hi",
        itemType: "agentMessage",
        status: "streaming",
      }),
      stored({ id: "t1:text:1", turnId: "t1", author: "assistant", text: " there!", itemType: "agentMessage" }),
    ],
  },
].map((c) => ({ ...clone(c), result: clone(mergeProviderHistoryMessages(c.stored, c.imported, c.provider)) }));

writeFileSync(
  join(out, "history-import.json"),
  `${JSON.stringify({ imports, messages: messageCases, merges: mergeCases }, null, 1)}\n`,
);
console.log(
  `history-import.json: ${imports.length} imports, ${messageCases.length} message cases, ${mergeCases.length} merges`,
);
