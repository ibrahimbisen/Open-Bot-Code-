// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/quiet-runs.json from the real functions of routine-quiet-runs.ts. Callbacks of the TS API are
// recorded with fixed boolean answers. Run from the repo root:
//   bun crates/runtime/tools/record-quiet-runs.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import {
  answeredRequestId,
  isNoUpdateAnswer,
  isNoUpdateToolCall,
  isTextAnswer,
  keptQuietAnswer,
  quietRoutineRun,
  quietRunStepsMessage,
  quietTeammateDelivery,
  quietTeammateTurnDelivery,
  settleQuietChannelTurn,
  settleQuietRoutineTurn,
  teammateRequest,
  writesNoAnswer,
} from "../../../src/backend/agent/routine-quiet-runs";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });
function rng(seed: number) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
const pick = <T>(r: () => number, l: readonly T[]): T => l[Math.floor(r() * l.length)] as T;
const clone = <T>(v: T): T => JSON.parse(JSON.stringify(v));

const texts = ["", "  ", "answer", "[[no-update]]", " [[no-update]] ", "[SILENT]", "[silent]", "  [Silent]\n", "Done.", "ok", "a", "!!", "日本", "Checking…", "Checking…", "same text", "[[No-Update]]"];
const itemTypes = [undefined, undefined, "commentary", "plan", "subagents", "question_prompt", "routine_quiet_answer", "text"];
const ids = ["u1:narration:1", "u1:assistant", "u1:assistant:2", "u1:text:3", "msg_abc123", "msg_XYZ", "m1", "x:narration:x", "u1:quiet-steps", "plain"];
const att = [{ id: "a", name: "n", mimeType: "image/png", size: 1 }];

function message(r: () => number, turnIds: readonly string[]): any {
  const m: any = { id: pick(r, ids), author: pick(r, ["assistant", "assistant", "assistant", "user", "system"]), text: pick(r, texts) };
  const turn = pick(r, [...turnIds, undefined]);
  if (turn !== undefined) m.turnId = turn;
  const it = pick(r, itemTypes);
  if (it !== undefined) m.itemType = it;
  if (r() < 0.12) m.attachments = r() < 0.5 ? att : [];
  if (r() < 0.06) m.imageGeneration = { id: "g" };
  if (r() < 0.06) m.videoGeneration = r() < 0.5 ? { id: "v" } : null;
  return m;
}

const cases: Record<string, any[]> = { isNoUpdateToolCall: [], quietRoutineRun: [], delivery: [], isNoUpdateAnswer: [], message: [], routineTurn: [], steps: [] };

// tool call items
const toolNames = ["routine_no_update", "codebot.routine_no_update", "mcp__codebot__routine_no_update", "other", "tool_call", "mcp__codebot__tool_call"];
for (let seed = 1; seed <= 200; seed++) {
  const r = rng(seed);
  const item: any = { type: pick(r, ["toolCall", "dynamicToolCall", "mcpToolCall", "message", "commandExecution"]) };
  if (r() < 0.5) item.name = pick(r, toolNames);
  if (r() < 0.5) item.tool = pick(r, toolNames);
  if (r() < 0.4) item.arguments = { ...(r() < 0.6 ? { name: pick(r, ["codebot.routine_no_update", "mcp__codebot__routine_no_update", "routine_no_update", "x"]) } : {}), ...(r() < 0.3 ? { tool: "codebot__routine_no_update" } : {}) };
  cases.isNoUpdateToolCall.push({ item, result: isNoUpdateToolCall(item as never) });
}
for (const kind of [undefined, "scheduled", "manual", "webhook"]) for (const source of [undefined, "script", "webhook", "user", "schedule"]) cases.quietRoutineRun.push({ kind, source, result: quietRoutineRun({ kind, source } as never) });
for (let seed = 1; seed <= 300; seed++) {
  const r = rng(seed * 3);
  const delivery: any = { sender: pick(r, [{ kind: "user" }, { kind: "agent", agentId: "a" }, { kind: "agent", agentId: "b" }, { kind: "routine" }]), recipientAgentId: pick(r, ["a", "b"]) };
  const er = pick(r, [undefined, true, false]);
  if (er !== undefined) delivery.expectsReply = er;
  const rt = pick(r, [undefined, "", "msg1", null]);
  if (rt !== undefined) delivery.replyToMessageId = rt;
  const follows = r() < 0.5;
  const answered = r() < 0.5;
  cases.delivery.push({
    delivery, followsUpOwnAnswer: follows, answered,
    quietTeammateDelivery: quietTeammateDelivery(delivery, () => follows),
    answeredRequestId: answeredRequestId(delivery),
    teammateRequest: teammateRequest(delivery),
    quietTeammateTurnDelivery: quietTeammateTurnDelivery(delivery, () => answered, () => follows),
  });
}
for (const text of texts) cases.isNoUpdateAnswer.push({ text, result: isNoUpdateAnswer(text) });
for (let seed = 1; seed <= 300; seed++) {
  const m = message(rng(seed * 5), ["u1"]);
  cases.message.push({ message: m, isTextAnswer: isTextAnswer(m), keptQuietAnswer: keptQuietAnswer(m) });
}
for (let seed = 1; seed <= 600; seed++) {
  const r = rng(seed * 7);
  const messages = Array.from({ length: Math.floor(r() * 7) }, () => message(r, ["u1", "u2"]));
  const noUpdateCalled = r() < 0.3;
  const provider = pick(r, [undefined, "codex", "claude"]);
  const snapshot = { threadId: "t", messages };
  const copy = clone(snapshot);
  const result = settleQuietRoutineTurn(copy as never, "u1", noUpdateCalled, provider as never);
  const copy2 = clone(snapshot);
  const result2 = settleQuietChannelTurn(copy2 as never, "u1");
  cases.routineTurn.push({ snapshot, turnId: "u1", noUpdateCalled, provider, result, after: copy, channelResult: result2, channelAfter: copy2, writesNoAnswer: writesNoAnswer(snapshot as never, "u1") });
}
for (let seed = 1; seed <= 150; seed++) {
  const r = rng(seed * 11);
  const trace = { startedAt: "2026-01-01T00:00:00.000Z", steps: Array.from({ length: Math.floor(r() * 4) }, (_, i) => ({ id: `s${i}`, kind: pick(r, ["tool", "tool", "thinking", "message"]), ...(r() < 0.8 ? { text: pick(r, ["", " ", "ran ls", "x"]) } : {}) })) };
  const skip = trace.steps.filter(() => r() < 0.3).map((s) => s.id);
  cases.steps.push({ turnId: "u1", trace, noUpdateSteps: skip, result: quietRunStepsMessage("u1", trace as never, new Set(skip)) });
}
writeFileSync(join(out, "quiet-runs.json"), `${JSON.stringify(cases)}\n`);
console.log(JSON.stringify(Object.fromEntries(Object.entries(cases).map(([k, v]) => [k, v.length]))), "settled", cases.routineTurn.filter((c) => c.result).length, "channel", cases.routineTurn.filter((c) => c.channelResult).length);
