// Records the conversation snapshot codec routes (agent-tasks/read, agent-threads/read-older, message-pins/read-thread,
// messages/search-threads) and routines-once/update with deep mutations into tests/fixtures/adapter-conversation.json.
// Run: bun crates/team/tests/ts/record-conversation.ts
import { join } from "node:path";
import { optionalRouteCodec } from "../../../../packages/contracts/src/team-protocol/optional-routes";
import { record, save, type FnTable } from "./adapter-lib";
import { SAMPLES, type Sample } from "./adapter-samples";

const base = (path: string, kind: string) => SAMPLES.find((s) => s.path.endsWith(path) && s.kind === kind && s.method === "GET")!.value as any;
const snapshot = base("/agents/agent-1/conversation", "res");
const search = base("/messages/search", "res");
const message = snapshot.messages[0];
const withMarks = {
  ...snapshot,
  messages: [
    { ...message, plan: { explanation: "why", steps: [{ id: "1", text: "a", status: "completed" }, { id: "2", text: "b", activeText: "doing b", status: "inProgress" }] }, senderMember: { id: "m1", name: "Ann" }, exchange: { ...message.exchange, expectsReply: true } },
    { ...message, id: "msg2", senderMember: { id: "m2", name: "Bob" } },
  ],
  references: { msg0: { ...message, id: "msg0", plan: { explanation: null, steps: [] }, exchange: { ...message.exchange, expectsReply: false } } },
};
const taskSearch = { ...search, results: [{ ...search.results[0], taskId: "task-1" }, { ...search.results[0], taskId: null }] };
const schedules = SAMPLES.filter((s) => s.kind === "req" && s.path.endsWith("/routines")).map((s: Sample) => (s.value as any).schedule);
const once = { kind: "once", date: "2026-09-01", time: "10:30" };
const routine = (schedule: unknown) => ({ id: "r1", name: "n", instruction: "i", active: true, timezone: "UTC", trigger: { id: "t", routineId: "r1", schedule, nextRunAt: "2026-09-01T10:30:00Z", createdAt: "2026-09-01T10:30:00Z", updatedAt: "2026-09-01T10:30:00Z" }, createdAt: "2026-09-01T10:30:00Z", updatedAt: "2026-09-01T10:30:00Z", limitPolicy: "wait", missedPolicy: "skip", runIn: "chat" });

const samples: Sample[] = [];
const add = (method: string, path: string, kind: "req" | "res", value: unknown, status = 200) =>
  samples.push({ id: `${kind} ${path} #${samples.length}`, method, path, kind, status, value });
for (const value of [snapshot, withMarks]) {
  add("POST", "/v1/agent-tasks/read", "res", value);
  add("POST", "/v1/agent-threads/read-older", "res", { conversation: value, hasOlder: true });
  add("POST", "/v1/message-pins/read-thread", "res", { conversation: value, hasOlder: false, hasNewer: true });
}
add("POST", "/v1/agent-tasks/read", "req", { agentId: "agent-1", taskId: "t1" });
add("POST", "/v1/agent-threads/read-older", "req", { agentId: "agent-1", taskId: "t1", beforeMessageId: "m1", limit: 50 });
add("POST", "/v1/message-pins/read-thread", "req", { agentId: "agent-1", taskId: "t1", messageId: "m1", limit: 20 });
add("POST", "/v1/messages/search-threads", "req", { query: "q", agentId: null, cursor: null, limit: 10 });
add("POST", "/v1/messages/search-threads", "res", taskSearch);
for (const schedule of [...schedules, once]) {
  add("POST", "/v1/routines-once/update", "req", { owner: { kind: "channel", id: "c1" }, id: "r1", name: "n", schedule, limitPolicy: "wait", missedPolicy: "run-once", runIn: "thread" });
  add("POST", "/v1/routines-once/update", "res", { routine: routine(schedule) });
}
add("POST", "/v1/routines-once/update", "req", { owner: { kind: "agent", id: "a1" }, id: "r1" });

const run = (s: Sample, v: unknown) => {
  const codec = optionalRouteCodec(s.path);
  if (!codec) throw new Error(`no codec ${s.path}`);
  return JSON.stringify(s.kind === "req" ? codec.request(v) : codec.response(s.status, v));
};
const table: FnTable = { toWire: (_s, v) => JSON.stringify(v), c: { req: { route: run }, res: { route: run } }, w: { req: {}, res: {} } };
const data = record(table, Number(process.env.MAX ?? 400), samples);
save(join(import.meta.dir, "..", "fixtures", "adapter-conversation.json"), { samples: data.samples, cases: data.cases });
console.log("samples", data.samples.length, "cases", data.cases.length);
for (const failed of data.failedBases) console.log("BASE FAILS", failed);
