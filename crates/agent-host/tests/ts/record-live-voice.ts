// biome-ignore-all lint: recorder script, run by hand with bun; it feeds loose values to the code under test.
// Records tests/fixtures/ts-live-voice.json from the REAL TypeScript live voice engine (VOICE-B):
// `LiveVoice` of src/backend/agent/live-voice.ts, with fake hooks (the AgentService side) and fake Codex app-server
// clients (one per relay, as `createProfileClient` gives one per session), on a fake clock for the 2 s and 20 s
// timers. Each case is a setup and a list of steps; after each step it records what the clients got (requests,
// answers to server requests, start, notify, stop), the hook calls (send, summarize) and the emitted live events,
// and how start, stop and dispose ended. tests/live_voice_parity.rs replays the steps against the Rust engine. No
// network, no real model. Run from the repo root:
//   $OBC/tools/heavy.sh bun crates/agent-host/tests/ts/record-live-voice.ts
import { writeFileSync } from "node:fs";
import { resolve } from "node:path";

const fixtures = resolve(import.meta.dir, "../fixtures");

// A fake clock for the engine's timers (2 s and 20 s). Short delays (the Effect scheduler) run on the real clock.
// Installed before the engine is imported.
const realSetTimeout = globalThis.setTimeout;
const realClearTimeout = globalThis.clearTimeout;
let now = 0;
let nextTimer = 1;
const timers = new Map<number, { at: number; run: () => void }>();
globalThis.setTimeout = ((run: () => void, ms?: number, ...args: unknown[]) => {
  if ((ms ?? 0) < 1000) return realSetTimeout(run, ms, ...args);
  const id = nextTimer++;
  timers.set(id, { at: now + (ms ?? 0), run });
  return { fake: id, unref() {}, ref() {}, hasRef: () => true };
}) as typeof setTimeout;
globalThis.clearTimeout = ((handle: unknown) => {
  if (handle && typeof handle === "object" && "fake" in handle) timers.delete((handle as { fake: number }).fake);
  else realClearTimeout(handle as Parameters<typeof clearTimeout>[0]);
}) as typeof clearTimeout;

// Waits until the engine is quiet: the Effect scheduler and real file work (the temporary folder) are done. The trace
// must stay the same for a few rounds with a short real wait in each.
let traceLength = () => 0;
const settle = async () => {
  let quiet = 0;
  let last = -1;
  while (quiet < 4) {
    for (let round = 0; round < 8; round += 1) await new Promise((done) => setImmediate(done));
    await new Promise((done) => realSetTimeout(done, 3));
    const length = traceLength();
    quiet = length === last ? quiet + 1 : 0;
    last = length;
  }
};

async function advance(ms: number): Promise<void> {
  const target = now + ms;
  for (;;) {
    let next: [number, { at: number; run: () => void }] | null = null;
    for (const entry of timers) if (entry[1].at <= target && (!next || entry[1].at < next[1].at)) next = entry;
    if (!next) break;
    timers.delete(next[0]);
    now = next[1].at;
    next[1].run();
    await settle();
  }
  now = target;
}

const { EventEmitter } = await import("node:events");
const { Effect } = await import("effect");
const { LiveVoice } = await import("../../../../src/backend/agent/live-voice");
const { speechTextFromMarkdown } = await import("../../../../packages/contracts/src/speech-text");

// `speechTextFromMarkdown` (what live voice says of a short answer), on its own.
const SPEECH_INPUTS = [
  "",
  "Plain text",
  "Done.",
  "# Heading\n\nBody text!",
  "- one\n* two\n+ three\n• four\n1. five\n2) six\n- [ ] todo\n- [x] done",
  "> quoted\n> > twice",
  "Use `npm test` and **bold** and __under__ and ~~gone~~ and *it* and _it_ and snake_case_name and 2*3*4",
  "See [the docs](https://example.com/a) and ![image](x.png) and https://example.com/page?x=1 now",
  "```ts\nconst a = 1;\n```\nAfter code",
  "~~~\nfenced\n~~~\nAfter tilde",
  "```\nunclosed code",
  "| a | b |\n|---|---|\n| 1 | 2 |\nAfter table",
  "Hi @ada, (@bob) and email a@b.c",
  "<b>html</b> tags <br/> here",
  "Ends with colon:\nEnds with comma,\nEnds with semi;\nQuestion?\nWow!\nEllipsis…\n日本語。\n中文！\n问？",
  "   \n---\n***\n123\n   spaced    out   words   ",
  "Ünïcödé **wörds** _ñ_ and *ö*",
  "**unclosed bold and *half",
  "###### Six\n####### Seven",
  "line\u00a0with\u2003spaces\ufeffand\u0085next",
];
const speech = SPEECH_INPUTS.map((input) => [input, speechTextFromMarkdown(input)]);

type Json = any;
type Trace = Json[];

// ---------- the cases ----------

interface Setup {
  /** The agents that the `agent` hook knows (id -> name). Others throw `error.agent.selectedGone`. */
  agents?: Record<string, string>;
  /** `relay` fails with this message. */
  relayFails?: string;
  /** Answers of the clients by method: a result, a failure text, or `hang` (answered by a `release` step). */
  answers?: Record<string, { result?: Json; fail?: string; hang?: true }>;
  /** The delivery ids (or failures) that `send` gives, in order. */
  sends?: Array<{ id?: string; fail?: string }>;
  replies?: Record<string, Json>;
  busy?: boolean;
  turnAnswers?: Record<string, string>;
  summary?: { text?: string; fail?: string; hang?: true };
  otherAccounts?: boolean;
}

type Step =
  | { do: "start"; input: Json; voice?: string | null; owner?: Json }
  | { do: "stop"; session: number | string; memberId?: string | null }
  | { do: "notify"; client?: number; method: string; params: Json }
  | { do: "request"; client?: number; id: Json; method: string; params: Json }
  | { do: "abort"; id: Json }
  | { do: "exit"; client?: number }
  | { do: "observe"; event: Json }
  | { do: "advance"; ms: number }
  | { do: "reply"; deliveryId: string; reply: Json }
  | { do: "busy"; value: boolean }
  | { do: "release"; client?: number; method: string }
  | { do: "releaseSummary" }
  | { do: "dispose" };

interface Case {
  name: string;
  setup: Setup;
  steps: Step[];
}

const AGENT = { agents: { a1: 'Ada "the" Agent' } };
const OFFER = "v=0 offer";
const SDP = "v=0 answer";
const start = (extra: Partial<Extract<Step, { do: "start" }>> = {}): Step => ({
  do: "start",
  input: { agentId: "a1", sdp: OFFER },
  voice: null,
  owner: null,
  ...extra,
});
const sdp = (client = 1): Step => ({
  do: "notify",
  client,
  method: "thread/realtime/sdp",
  params: { threadId: `T${client}`, sdp: SDP },
});
const transcript = (role: string, text: string, final: boolean, client = 1): Step => ({
  do: "notify",
  client,
  method: final ? "thread/realtime/transcript/done" : "thread/realtime/transcript/delta",
  params: { threadId: `T${client}`, role, ...(final ? { text } : { delta: text }) },
});
const ask = (id: number, request: string, client = 1): Step => ({
  do: "request",
  client,
  id,
  method: "item/tool/call",
  params: { threadId: `T${client}`, namespace: "codebot", tool: "ask_agent", arguments: { request } },
});
const completed = (turnId: string, extra: Json = {}): Step => ({
  do: "observe",
  event: { type: "turn-completed", agentId: "a1", threadId: "main-a1", turnId, status: "completed", ...extra },
});
const queueChanged: Step = { do: "observe", event: { type: "queue-changed", agentId: "a1" } };
const LONG = `${"The agent found many things in the repository. ".repeat(14)}Done.`;

const cases: Case[] = [
  { name: "start-and-sdp", setup: AGENT, steps: [start({ voice: "marin" }), sdp()] },
  {
    name: "start-owner-and-voice-null",
    setup: AGENT,
    steps: [start({ owner: { memberId: "m1", sender: { kind: "member", id: "m1" } } }), sdp()],
  },
  { name: "start-unknown-agent", setup: AGENT, steps: [start({ input: { agentId: "gone", sdp: OFFER } })] },
  { name: "start-times-out", setup: AGENT, steps: [start(), { do: "advance", ms: 19_999 }, { do: "advance", ms: 1 }] },
  {
    name: "relay-fails-with-app-text",
    setup: { ...AGENT, relayFails: "Sign in to Codex with your ChatGPT account to use live voice." },
    steps: [start()],
  },
  { name: "relay-fails-raw", setup: { ...AGENT, relayFails: "spawn codex ENOENT" }, steps: [start()] },
  {
    name: "relay-fails-401",
    setup: { ...AGENT, relayFails: "request failed with status 401 Unauthorized" },
    steps: [start()],
  },
  {
    name: "relay-fails-401-other-accounts",
    setup: { ...AGENT, relayFails: "HTTP status 401", otherAccounts: true },
    steps: [start()],
  },
  {
    name: "realtime-start-404",
    setup: {
      ...AGENT,
      answers: { "thread/realtime/start": { fail: "unexpected status 404 Not Found: POST /v1/realtime/calls" } },
    },
    steps: [start()],
  },
  {
    name: "realtime-start-403",
    setup: { ...AGENT, answers: { "thread/realtime/start": { fail: "realtime call: status 403 Forbidden" } } },
    steps: [start()],
  },
  {
    name: "realtime-start-long-reason",
    setup: {
      ...AGENT,
      answers: { "thread/realtime/start": { fail: `bad thing ${"é😀x".repeat(80)} SECRET-123 end` } },
    },
    steps: [start()],
  },
  {
    name: "realtime-start-fixed-text",
    setup: { ...AGENT, answers: { "thread/realtime/start": { fail: "Live voice disconnected." } } },
    steps: [start()],
  },
  {
    name: "realtime-start-failed-text",
    setup: { ...AGENT, answers: { "thread/realtime/start": { fail: "Live voice stopped: the call dropped" } } },
    steps: [start()],
  },
  {
    name: "thread-start-no-id",
    setup: { ...AGENT, answers: { "thread/start": { result: { thread: {} } } } },
    steps: [start()],
  },
  {
    name: "thread-start-not-a-record",
    setup: { ...AGENT, answers: { "thread/start": { result: [1, 2] } } },
    steps: [start()],
  },
  {
    name: "config-read-mcp-servers",
    setup: {
      ...AGENT,
      answers: {
        "config/read": { result: { config: { mcp_servers: { github: {}, files: { command: "x" } }, features: {} } } },
      },
    },
    steps: [start(), sdp()],
  },
  {
    name: "realtime-error-after-start",
    setup: AGENT,
    steps: [
      start(),
      sdp(),
      { do: "notify", method: "thread/realtime/error", params: { threadId: "T1", message: "boom SECRET-123" } },
      { do: "notify", method: "thread/realtime/error", params: { threadId: "T1", message: "again" } },
    ],
  },
  {
    name: "realtime-error-before-sdp",
    setup: AGENT,
    steps: [
      start(),
      { do: "notify", method: "thread/realtime/error", params: { threadId: "T1", message: "status 401" } },
    ],
  },
  {
    name: "realtime-closed",
    setup: AGENT,
    steps: [start(), sdp(), { do: "notify", method: "thread/realtime/closed", params: { threadId: "T1" } }],
  },
  {
    name: "realtime-closed-with-reason",
    setup: AGENT,
    steps: [
      start(),
      sdp(),
      { do: "notify", method: "thread/realtime/closed", params: { threadId: "T1", reason: "idle" } },
    ],
  },
  {
    name: "other-thread-ignored",
    setup: AGENT,
    steps: [
      start(),
      sdp(),
      { do: "notify", method: "thread/realtime/closed", params: { threadId: "T9" } },
      { do: "notify", method: "thread/other", params: { threadId: "T1" } },
    ],
  },
  { name: "client-exits", setup: AGENT, steps: [start(), sdp(), { do: "exit" }] },
  { name: "client-exits-while-starting", setup: AGENT, steps: [start(), { do: "exit" }] },
  {
    name: "transcripts",
    setup: AGENT,
    steps: [
      start(),
      sdp(),
      transcript("user", "Hel", false),
      transcript("user", "lo", false),
      transcript("user", "Hello there", true),
      transcript("assistant", "Hi", false),
      transcript("assistant", "Hi!", true),
      transcript("system", "x", true),
      transcript("user", "", true),
    ],
  },
  {
    name: "ask-and-answer",
    setup: { ...AGENT, sends: [{ id: "d1" }], turnAnswers: { t1: "**Yes**, it is [done](https://x.y)." } },
    steps: [
      start(),
      sdp(),
      transcript("user", "Is it done?", true),
      transcript("assistant", "One moment", true),
      ask(7, "Is it done?"),
      { do: "reply", deliveryId: "d1", reply: { success: true, text: "Yes, it is done. SECRET-123", turnId: "t1" } },
      queueChanged,
      completed("t1"),
    ],
  },
  {
    name: "ask-already-answered",
    setup: { ...AGENT, sends: [{ id: "d1" }], replies: { d1: { success: true, text: "Fast answer." } } },
    steps: [start(), sdp(), ask("r1", "Quick question")],
  },
  {
    name: "ask-while-busy",
    setup: { ...AGENT, sends: [{ id: "d1" }], busy: true },
    steps: [start(), sdp(), ask(1, "Do the next thing")],
  },
  {
    name: "ask-wrong-tool",
    setup: AGENT,
    steps: [
      start(),
      sdp(),
      { do: "request", id: 3, method: "item/tool/call", params: { threadId: "T1", namespace: "codebot", tool: "x" } },
      { do: "request", id: 4, method: "item/commandExecution/requestApproval", params: { threadId: "T1" } },
      {
        do: "request",
        id: 5,
        method: "item/tool/call",
        params: { threadId: "T9", namespace: "codebot", tool: "ask_agent" },
      },
    ],
  },
  { name: "ask-empty", setup: AGENT, steps: [start(), sdp(), ask(1, "   ")] },
  {
    name: "ask-delegation-markup",
    setup: { ...AGENT, sends: [{ id: "d1" }] },
    steps: [
      start(),
      sdp(),
      ask(
        1,
        "<realtime_delegation><source>voice</source><input>first</input></realtime_delegation> <realtime_delegation><input>a &lt;b&gt; &amp; c</input></realtime_delegation>",
      ),
    ],
  },
  {
    name: "ask-repeated",
    setup: { ...AGENT, sends: [{ id: "d1" }, { id: "d2" }] },
    steps: [
      start(),
      sdp(),
      transcript("user", "Run the tests", true),
      ask(1, "Run the tests!"),
      ask(2, "run the TESTS"),
      { do: "reply", deliveryId: "d1", reply: { success: true, text: "All green.", turnId: "t1" } },
      queueChanged,
      ask(3, "Run the tests"),
      transcript("user", "Run the tests", true),
      ask(4, "Run the tests"),
    ],
  },
  {
    name: "ask-repeated-after-failure",
    setup: { ...AGENT, sends: [{ id: "d1" }, { id: "d2" }], replies: { d1: { success: false, text: "Cancelled." } } },
    steps: [start(), sdp(), ask(1, "Do it"), ask(2, "Do it")],
  },
  {
    name: "ask-long-answer",
    setup: { ...AGENT, sends: [{ id: "d1" }], replies: { d1: { success: true, text: LONG, turnId: "t1" } } },
    steps: [start(), sdp(), ask(1, "Tell me everything")],
  },
  {
    name: "ask-send-fails",
    setup: { ...AGENT, sends: [{ fail: "The agent is busy." }, { id: "d2" }] },
    steps: [
      start(),
      sdp(),
      transcript("user", "First line", true),
      ask(1, "First line"),
      transcript("user", "Second line", true),
      ask(2, "Second line"),
    ],
  },
  {
    name: "ask-aborted-then-spoken",
    setup: { ...AGENT, sends: [{ id: "d1" }] },
    steps: [
      start(),
      sdp(),
      ask(1, "Slow question"),
      { do: "abort", id: 1 },
      { do: "reply", deliveryId: "d1", reply: { success: true, text: "Slow **answer**.", turnId: "t1" } },
      queueChanged,
    ],
  },
  {
    name: "ask-same-turn",
    setup: { ...AGENT, sends: [{ id: "d1" }, { id: "d2" }] },
    steps: [
      start(),
      sdp(),
      transcript("user", "One", true),
      ask(1, "One"),
      transcript("user", "Two", true),
      ask(2, "Two"),
      { do: "reply", deliveryId: "d1", reply: { success: true, text: "Both done.", turnId: "t1" } },
      { do: "reply", deliveryId: "d2", reply: { success: true, text: "Both done.", turnId: "t1" } },
      queueChanged,
      completed("t1"),
    ],
  },
  {
    name: "ask-waits-for-open-user-line",
    setup: { ...AGENT, sends: [{ id: "d1" }, { id: "d2" }] },
    steps: [
      start(),
      sdp(),
      transcript("user", "Open the ", false),
      ask(1, "Open the file"),
      { do: "advance", ms: 1_999 },
      { do: "advance", ms: 1 },
      transcript("user", "Open the file please", true),
      transcript("user", "Next", false),
      ask(2, "Next one"),
      transcript("user", "Next one", true),
    ],
  },
  {
    name: "observe-speaks-answers",
    setup: { ...AGENT, turnAnswers: { t1: "# Title\n\n- one\n- `two`\n\n```js\ncode\n```\nSee @ada and _this_" } },
    steps: [
      start(),
      sdp(),
      completed("t1"),
      completed("t2"),
      completed("t1", { quiet: true }),
      completed("t1", { status: "failed" }),
      completed("t1", { agentId: "a2" }),
    ],
  },
  {
    name: "observe-long-answer-summary",
    setup: { ...AGENT, turnAnswers: { t1: LONG }, summary: { text: "  Short summary. SECRET-123 " } },
    steps: [start(), sdp(), completed("t1")],
  },
  {
    name: "observe-long-answer-summary-fails",
    setup: { ...AGENT, turnAnswers: { t1: LONG }, summary: { fail: "No generation slot." } },
    steps: [start(), sdp(), completed("t1")],
  },
  {
    name: "observe-long-answer-summary-empty",
    setup: { ...AGENT, turnAnswers: { t1: LONG }, summary: { text: "   " } },
    steps: [start(), sdp(), completed("t1")],
  },
  {
    name: "speech-in-order",
    setup: { ...AGENT, turnAnswers: { t1: LONG, t2: "Second." }, summary: { hang: true } },
    steps: [start(), sdp(), completed("t1"), completed("t2"), { do: "releaseSummary" }],
  },
  {
    name: "append-speech-fails",
    setup: { ...AGENT, turnAnswers: { t1: "Hi." }, answers: { "thread/realtime/appendSpeech": { fail: "closed" } } },
    steps: [start(), sdp(), completed("t1")],
  },
  {
    name: "stop",
    setup: AGENT,
    steps: [
      start(),
      sdp(),
      { do: "stop", session: "other" },
      { do: "stop", session: 1, memberId: "m1" },
      { do: "stop", session: 1 },
    ],
  },
  {
    name: "stop-owned",
    setup: AGENT,
    steps: [
      start({ owner: { memberId: "m1" } }),
      sdp(),
      { do: "stop", session: 1 },
      { do: "stop", session: 1, memberId: "m1" },
    ],
  },
  {
    name: "stop-times-out",
    setup: { ...AGENT, answers: { "thread/realtime/stop": { hang: true } } },
    steps: [start(), sdp(), { do: "stop", session: 1 }, { do: "advance", ms: 20_000 }],
  },
  {
    name: "dispose-before-thread",
    setup: { ...AGENT, answers: { "thread/start": { hang: true } } },
    steps: [start(), { do: "dispose" }, { do: "release", method: "thread/start" }],
  },
  {
    name: "second-start-replaces-first",
    setup: AGENT,
    steps: [start(), sdp(1), start(), sdp(2), start({ owner: { memberId: "m1" } }), sdp(3)],
  },
  {
    name: "second-start-while-first-starts",
    setup: { ...AGENT, answers: { "thread/start": { hang: true } } },
    steps: [
      start(),
      start(),
      { do: "release", client: 1, method: "thread/start" },
      { do: "release", client: 2, method: "thread/start" },
      sdp(2),
    ],
  },
  {
    name: "dispose",
    setup: { ...AGENT, sends: [{ id: "d1" }] },
    steps: [start(), sdp(), start({ owner: { memberId: "m1" } }), sdp(2), ask(1, "Hello"), { do: "dispose" }],
  },
];

// ---------- the fakes ----------

const NORMAL_ANSWERS: Record<string, Json> = {
  initialize: { userAgent: "codex" },
  "config/read": { config: { model: "gpt-5" } },
  "thread/realtime/start": {},
  "thread/realtime/appendText": {},
  "thread/realtime/appendSpeech": {},
  "thread/realtime/stop": {},
};

const failure = (message: string) => ({ _tag: "ProviderClientOperationError", cause: new Error(message) });

async function record(entry: Case) {
  const trace: Trace = [];
  traceLength = () => trace.length;
  const setup = entry.setup;
  const clients: FakeClient[] = [];
  const replies = new Map<string, Json>(Object.entries(setup.replies ?? {}));
  let busy = setup.busy ?? false;
  let sends = 0;
  const sessions: string[] = [];
  const ids = new Map<string, string>();
  const sessionName = (id: string) => {
    if (!ids.has(id)) ids.set(id, `S${ids.size + 1}`);
    return ids.get(id);
  };
  let summaryRelease: (() => void) | null = null;
  const controllers = new Map<string, AbortController>();

  class FakeClient extends EventEmitter {
    readonly provider = "codex";
    readonly number: number;
    readonly hanging = new Map<string, () => void>();
    constructor(number: number) {
      super();
      this.number = number;
    }
    start() {
      trace.push(["start", this.number]);
    }
    notify(method: string) {
      trace.push(["notify", this.number, method]);
    }
    respond(id: Json, result: Json) {
      trace.push(["respond", this.number, id, result]);
    }
    respondError(id: Json, error: Json) {
      trace.push(["respondError", this.number, id, error]);
    }
    stop() {
      return Effect.sync(() => {
        trace.push(["stop", this.number]);
      });
    }
    request(method: string, params: Json, decode: (value: unknown) => unknown) {
      return Effect.suspend(() => {
        trace.push(["request", this.number, method, normalize(params)]);
        const scripted = setup.answers?.[method];
        if (scripted?.hang)
          return Effect.callback<unknown, unknown>((resume) => {
            this.hanging.set(method, () => resume(Effect.succeed(this.normal(method))));
          }).pipe(Effect.flatMap((value) => Effect.try({ try: () => decode(value), catch: (cause) => ({ cause }) })));
        if (scripted?.fail) return Effect.fail(failure(scripted.fail));
        const value = scripted && "result" in scripted ? scripted.result : this.normal(method);
        return Effect.try({ try: () => decode(value), catch: (cause) => ({ cause }) });
      });
    }
    normal(method: string) {
      if (method === "thread/start") return { thread: { id: `T${this.number}` } };
      return NORMAL_ANSWERS[method] ?? {};
    }
  }

  const hooks = {
    agent(agentId: string) {
      const name = setup.agents?.[agentId];
      if (name === undefined) throw new Error("The selected agent no longer exists.");
      return { id: agentId, name } as Json;
    },
    relay(agent: Json) {
      trace.push(["relay", agent.id]);
      if (setup.relayFails) return Effect.fail({ cause: new Error(setup.relayFails) });
      const client = new FakeClient(clients.length + 1);
      clients.push(client);
      return Effect.succeed({ client: client as Json, model: "gpt-5.4-mini", effort: "low" as Json });
    },
    send(agentId: string, relayed: Json, sender: Json) {
      return Effect.suspend(() => {
        trace.push(["send", agentId, relayed, sender ?? null]);
        const next = setup.sends?.[sends++];
        if (!next || next.fail) return Effect.fail({ cause: new Error(next?.fail ?? "no delivery") });
        return Effect.succeed(next.id as string);
      });
    },
    reply(_agentId: string, deliveryId: string) {
      return replies.get(deliveryId) ?? null;
    },
    busy: () => busy,
    answer(agentId: string, threadId: string, turnId: string) {
      return agentId === "a1" && threadId === "main-a1" ? (setup.turnAnswers?.[turnId] ?? null) : null;
    },
    summarize(agentId: string, prompt: string) {
      return Effect.suspend(() => {
        trace.push(["summarize", agentId, prompt]);
        const summary = setup.summary ?? {};
        if (summary.hang)
          return Effect.callback<string, never>((resume) => {
            summaryRelease = () => resume(Effect.succeed("Waited summary."));
          });
        if (summary.fail) return Effect.fail({ cause: new Error(summary.fail) });
        return Effect.succeed(summary.text ?? "");
      });
    },
    emit(event: Json, memberId: string | null) {
      trace.push(["emit", { ...event, sessionId: sessionName(event.sessionId) }, memberId]);
    },
    redact: (text: string) => text.replaceAll("SECRET-123", "[redacted]"),
    otherAccounts: () => setup.otherAccounts ?? false,
  };

  const engine = new LiveVoice(hooks as Json);
  const client = (number?: number) => clients[(number ?? clients.length) - 1];
  const steps: Json[] = [];
  for (const step of entry.steps) {
    switch (step.do) {
      case "start": {
        Effect.runPromise(engine.start(step.input, (step.voice ?? null) as Json, step.owner ?? null)).then(
          (session: Json) => {
            sessions.push(session.sessionId);
            trace.push(["started", { sessionId: sessionName(session.sessionId), sdp: session.sdp }]);
          },
          (error: Json) => trace.push(["startFailed", startError(error)]),
        );
        break;
      }
      case "stop": {
        const id =
          typeof step.session === "number"
            ? [...ids.entries()].find(([, name]) => name === `S${step.session}`)?.[0]
            : step.session;
        Effect.runPromise(engine.stop(id ?? "unknown", step.memberId ?? null)).then(() => trace.push(["stopped"]));
        break;
      }
      case "notify":
        client(step.client).emit("notification", { method: step.method, params: step.params });
        break;
      case "request": {
        const controller = new AbortController();
        controllers.set(JSON.stringify(step.id), controller);
        client(step.client).emit("request", {
          id: step.id,
          method: step.method,
          params: step.params,
          signal: controller.signal,
        });
        break;
      }
      case "abort":
        controllers.get(JSON.stringify(step.id))?.abort();
        break;
      case "exit":
        client(step.client).emit("exit", new Error("codex exited"));
        break;
      case "observe":
        engine.observe(step.event);
        break;
      case "advance":
        await advance(step.ms);
        break;
      case "reply":
        replies.set(step.deliveryId, step.reply);
        break;
      case "busy":
        busy = step.value;
        break;
      case "release": {
        const target = client(step.client);
        const release = target.hanging.get(step.method);
        target.hanging.delete(step.method);
        release?.();
        break;
      }
      case "releaseSummary":
        summaryRelease?.();
        break;
      case "dispose":
        Effect.runPromise(engine.dispose()).then(() => trace.push(["disposed"]));
        break;
    }
    await settle();
    steps.push({ step, trace: trace.splice(0) });
  }
  return { name: entry.name, setup, steps };
}

function startError(error: Json): string {
  // `Effect.runPromise` rejects with the failure (LiveVoiceFailed { cause: Error }).
  const cause = error?.cause ?? error;
  return cause instanceof Error ? cause.message : String(cause);
}

function normalize(params: Json): Json {
  return JSON.parse(
    JSON.stringify(params, (_key, value) =>
      typeof value === "string" && value.includes("codebot-profile-") ? "$cwd" : value,
    ),
  );
}

const out = [];
for (const entry of cases) out.push(await record(entry));
writeFileSync(resolve(fixtures, "ts-live-voice.json"), `${JSON.stringify({ speech, cases: out }, null, 1)}\n`);
console.log(`recorded ${out.length} cases`);
process.exit(0);
