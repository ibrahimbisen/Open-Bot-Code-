// biome-ignore-all lint: recorder script, run by hand with bun; it feeds loose values to the code under test.
// Records tests/fixtures/ts-profile-generation.json (AGENT-MODEL) from the REAL TypeScript `generateProfile` and
// `generateTextWithoutTools` (src/backend/agent/profile-generation.ts) and `sideQuestionPrompt`
// (src/backend/agent/side-question.ts), on a scripted fake app-server client (no model, no network): per case the
// events the fake sends after `turn/start`, the calls the client got and the result or the failure text.
// tests/profile_generation.rs replays the same script against the Rust code. Run from the repo root:
//   $OBC/tools/heavy.sh bun crates/agent-host/tests/ts/record-profile-generation.ts
import { EventEmitter } from "node:events";
import { writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { Effect } from "effect";

const fixtures = resolve(import.meta.dir, "../fixtures");
const { generateProfile, generateTextWithoutTools } = await import("../../../../src/backend/agent/profile-generation");
const { sideQuestionPrompt } = await import("../../../../src/backend/agent/side-question");

type Json = any;
const norm = (value: Json): Json => JSON.parse(JSON.stringify(value, (k, v) => (k === "cwd" ? "<cwd>" : v)));

const MODEL = { id: "m1", provider: "codex", defaultReasoningEffort: "low", supportedReasoningEfforts: ["low"] };
const msg = (id: string, text: string) => ({
  method: "item/completed",
  params: { item: { id, type: "agentMessage", text } },
});
const done = (status = "completed", extra: Json = {}) => ({
  method: "turn/completed",
  params: { turn: { status, ...extra } },
});
const PROFILE = {
  name: "Ada",
  title: "Analyst",
  description: "Reads data.",
  avatarSeed: "ada-1",
  avatarHue: 30,
  sectionId: null,
};

class Fake extends EventEmitter {
  provider = "codex";
  trace: Json[] = [];
  constructor(private events: Json[]) {
    super();
  }
  start() {
    this.trace.push(["start"]);
  }
  notify(method: string) {
    this.trace.push(["notify", method]);
  }
  respondError(id: Json, error: Json) {
    this.trace.push(["respondError", id, error]);
  }
  stop() {
    return Effect.sync(() => {
      this.trace.push(["stop"]);
    });
  }
  request(method: string, params: Json, decode: (v: unknown) => unknown) {
    return Effect.suspend(() => {
      this.trace.push(["request", method, norm(params)]);
      const value =
        method === "thread/start"
          ? { thread: { id: "T1" } }
          : method === "config/read"
            ? { config: { mcp_servers: { docs: {} } } }
            : {};
      if (method === "turn/start")
        setImmediate(() => {
          for (const event of this.events) {
            if (event.request) this.emit("request", event.request);
            else if (event.exit) this.emit("exit", new Error("gone"));
            else this.emit("notification", event);
          }
        });
      return Effect.try({ try: () => decode(value), catch: (cause) => ({ cause }) });
    });
  }
}

const cases: {
  name: string;
  kind: "text" | "profile";
  events: Json[];
  sections?: Json[];
  cancelled?: boolean;
  input?: Json;
}[] = [
  {
    name: "text-answer",
    kind: "text",
    events: [
      { method: "item/agentMessage/delta", params: { itemId: "a", delta: "Hel" } },
      { method: "item/agentMessage/delta", params: { itemId: "a", delta: "lo" } },
      done(),
    ],
  },
  {
    name: "text-commentary-skipped",
    kind: "text",
    events: [
      { method: "item/started", params: { item: { id: "c", phase: "commentary" } } },
      { method: "item/agentMessage/delta", params: { itemId: "c", delta: "thinking" } },
      msg("a", "Final"),
      done(),
    ],
  },
  {
    name: "text-completed-replaces-deltas",
    kind: "text",
    events: [{ method: "item/agentMessage/delta", params: { itemId: "a", delta: "draft" } }, msg("b", "Whole"), done()],
  },
  { name: "text-tool-request", kind: "text", events: [{ request: { id: 7, method: "item/tool/call", params: {} } }] },
  { name: "text-failed-turn", kind: "text", events: [done("failed", { error: { message: "boom" } })] },
  {
    name: "text-usage-limit",
    kind: "text",
    events: [{ method: "codebot/usageLimit", params: { resetsAt: 123 } }, done("failed")],
  },
  {
    name: "text-plan-limit-error",
    kind: "text",
    events: [{ method: "error", params: { error: { message: "You hit your weekly limit" } } }, done("failed")],
  },
  {
    name: "text-retrying-error-is-no-limit",
    kind: "text",
    events: [
      { method: "error", params: { willRetry: true, error: { message: "You hit your weekly limit" } } },
      done("failed"),
    ],
  },
  { name: "text-exit", kind: "text", events: [{ exit: true }] },
  {
    name: "text-too-large",
    kind: "text",
    events: [{ method: "item/agentMessage/delta", params: { itemId: "a", delta: "x".repeat(32001) } }],
  },
  { name: "text-cancelled", kind: "text", events: [], cancelled: true },
  {
    name: "profile-fenced-json",
    kind: "profile",
    events: [msg("a", "```json\n" + JSON.stringify({ ...PROFILE, name: "  Ada  " }) + "\n```"), done()],
    input: { prompt: "an analyst", draft: PROFILE },
  },
  { name: "profile-not-json", kind: "profile", events: [msg("a", "no"), done()], input: { prompt: "x" } },
  {
    name: "profile-invalid-draft",
    kind: "profile",
    events: [msg("a", JSON.stringify({ ...PROFILE, name: "  " })), done()],
    input: { prompt: "x" },
  },
  {
    name: "profile-section-known",
    kind: "profile",
    events: [msg("a", JSON.stringify({ ...PROFILE, sectionId: "s1" })), done()],
    sections: [{ id: "s1", name: "Team", collapsed: false }],
    input: { prompt: "x" },
  },
  {
    name: "profile-section-unavailable",
    kind: "profile",
    events: [msg("a", JSON.stringify({ ...PROFILE, sectionId: "s9" })), done()],
    sections: [{ id: "s1" }],
    input: { prompt: "<b>x</b>" },
  },
];

const out: Json = { cases: [], sidePrompts: [] };
for (const item of cases) {
  const fake = new Fake(item.events);
  const sections = item.sections ?? [];
  const run =
    item.kind === "text"
      ? generateTextWithoutTools(fake as Json, MODEL as Json, "the prompt", () => item.cancelled === true)
      : generateProfile(fake as Json, MODEL as Json, item.input as Json, sections as Json);
  const result = await Effect.runPromise(Effect.result(run as Json));
  const failed = (result as Json)._tag === "Failure";
  const failure = failed ? (result as Json).failure : null;
  out.cases.push({
    name: item.name,
    kind: item.kind,
    events: item.events,
    sections,
    input: item.input ?? null,
    cancelled: item.cancelled === true,
    trace: fake.trace,
    ok: failed ? null : (result as Json).success,
    error: failed ? String(failure.cause?.message ?? failure.cause) : null,
    usageLimit: failed && failure._tag === "GenerationUsageLimitError" ? { resetsAt: failure.resetsAt } : null,
  });
}

const agent = { name: "Ada", title: "  ", description: "" } as Json;
const messages = [
  { id: "1", author: "user", text: "hi <b>", senderMember: { name: "Bo" } },
  { id: "2", author: "assistant", text: "hello" },
  { id: "3", author: "assistant", text: "thinking", itemType: "commentary" },
  { id: "4", author: "agent", text: "from other", senderAgentId: "a2" },
  { id: "5", author: "user", text: "   " },
  { id: "6", author: "user", text: "z".repeat(4100) },
  { id: "7", author: "system", text: "sys" },
  { id: "8", author: "assistant", text: "plan", itemType: "plan" },
];
for (const input of [
  { agentId: "a", question: "why?", earlier: [] },
  {
    agentId: "a",
    question: "why <i>?",
    earlier: [
      { question: "q1", answer: "a1" },
      { question: "q".repeat(4100), answer: "a2" },
    ],
  },
]) {
  out.sidePrompts.push({ agent, messages, input, prompt: sideQuestionPrompt(agent, messages, input as Json) });
}
writeFileSync(resolve(fixtures, "ts-profile-generation.json"), `${JSON.stringify(out, null, 1)}\n`);
console.log(`recorded ${out.cases.length} cases`);
