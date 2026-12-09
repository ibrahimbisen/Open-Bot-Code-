// Records event rules from the real TS code into tests/fixtures/events.json.
// Run: bun crates/workflows/tests/ts/record-events.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { routineLocalTime } from "../../../../src/backend/agent/delivery-content";
import {
  parseEventFilters,
  validateWebhookTrigger,
  webhookMismatch,
  webhookRunInstruction,
} from "../../../../src/backend/webhook-trigger";
import {
  workflowScheduleOutput,
  workflowScheduleRecord,
  workflowWebhookPayload,
} from "../../../../src/backend/workflows/workflow-triggers";
import {
  parseEventRoutineRef,
  parseListEventActivity,
  parseListEventRoutineRuns,
  parseListEventRoutines,
  parseSaveEventRoutine,
  parseSetWebhookSecret,
} from "../../../../src/main/host-events-inputs";

type Any = any; // biome-ignore lint: recorder
type Case = { name: string; method: string; params: unknown; outcome: { result: unknown } | { error: { message: string } } };
const out = join(import.meta.dirname, "..", "fixtures");
mkdirSync(out, { recursive: true });
const cases: Case[] = [];
function record(name: string, method: string, params: unknown, run: () => unknown): void {
  try {
    cases.push({ name, method, params, outcome: { result: run() ?? null } });
  } catch (e) {
    cases.push({ name, method, params, outcome: { error: { message: (e as Error).message } } });
  }
}

for (const eventType of [null, "", "  ", "push", "x".repeat(256), "x".repeat(257), "é".repeat(200)]) for (const filterCount of [0, 128, 129]) {
  record(`validate ${String(eventType).slice(0, 8)} ${filterCount}`, "workflows:events.validateTrigger", { eventType, filterCount }, () => validateWebhookTrigger(eventType, Array.from({ length: filterCount }, () => ({ pointer: "", value: 1 }))));
}

const data: Any = { a: { b: [10, { c: "x" }], "a/b": 1, "m~n": 2, "": 3 }, n: null, t: true, s: "str", z: 0, f: 1.5, arr: [1, 2], "0": "zero" };
const pointers = ["", "/a/b/0", "/a/b/1/c", "/a/b/01", "/a/b/-1", "/a/b/2", "/a~1b", "/a/a~1b", "/a/m~0n", "/a/", "//", "/n", "/t", "/s", "/z", "/f", "/arr", "/missing", "/s/0", "/0", "/a/b/1e0", "abc", "/arr/1", "/a/b/ 0"];
const values: Any[] = [null, true, false, "str", "x", 0, 1, 1.5, 10, 2, 3, "zero"];
for (const pointer of pointers) for (const value of values) {
  const trigger = { eventType: null, filters: [{ pointer, value }] };
  record(`mismatch ${pointer} ${JSON.stringify(value)}`, "workflows:events.mismatch", { eventType: null, filters: trigger.filters, type: "push", data }, () => webhookMismatch(trigger, { type: "push", data }));
}
for (const [eventType, type] of [[null, "push"], ["push", "push"], ["push", "ping"], ["", "x"]] as const) {
  record(`mismatch type ${eventType}/${type}`, "workflows:events.mismatch", { eventType, filters: [], type, data: {} }, () => webhookMismatch({ eventType, filters: [] }, { type, data: {} }));
}
{
  const filters = [{ pointer: "/a/b/0", value: 10 }, { pointer: "/s", value: "other" }];
  record("mismatch two", "workflows:events.mismatch", { eventType: null, filters, type: "t", data }, () => webhookMismatch({ eventType: null, filters }, { type: "t", data }));
}

const envelope = { version: 1, id: "d1", type: "push", occurredAt: "2026-01-01T00:00:00.000Z", receivedAt: "2026-01-01T00:00:01.000Z", data: { z: 1, a: [1, { b: "é😀" }] } };
for (const instruction of ["", "Do it", "multi\nline"]) {
  const envelopeJson = JSON.stringify(envelope);
  record(`runInstruction ${instruction.length}`, "workflows:events.runInstruction", { instruction, envelopeJson }, () => webhookRunInstruction(instruction, envelope as Any));
}
{
  const event = { deliveryId: "d1", eventType: "push", occurredAt: "2026-01-01T00:00:00.000Z", receivedAt: "2026-01-01T00:00:01.000Z", data: { z: 1, a: [1] } };
  const envelopeJson = JSON.stringify({ version: 1, id: event.deliveryId, triggerId: "node-1", type: event.eventType, occurredAt: event.occurredAt, receivedAt: event.receivedAt, data: event.data });
  record("workflowPayload", "workflows:events.workflowPayload", { envelopeJson }, () => workflowWebhookPayload("node-1", event as Any));
}

for (const value of [[], [{ pointer: "", value: 1 }], [{ pointer: "/a~", value: 1 }], [{ pointer: "/a~2", value: 1 }], [{ pointer: "/a~0/b~1", value: "x" }], [{ pointer: "a", value: 1 }], [{ pointer: "/a", value: { x: 1 } }], [{ pointer: "/a", value: [1] }], [{ pointer: "/a" }], [{ pointer: "/a", value: null }], [{ pointer: "x".repeat(2049) }], [{ pointer: `/${"y".repeat(2047)}`, value: true }], {}, "x", null]) {
  record(`parseFilters ${JSON.stringify(value).slice(0, 50)}`, "workflows:events.parseFilters", { value }, () => parseEventFilters(JSON.stringify(value)));
}

const owner = { kind: "agent", id: "a1" };
const goodSchedule = { kind: "daily", time: "09:00" };
const save = (patch: Any) => ({ owner, name: "n", instruction: "i", active: true, timezone: "UTC", trigger: { kind: "schedule", schedule: goodSchedule }, ...patch });
const parserCases: Array<[string, Any, (v: unknown) => unknown]> = [];
const add = (parser: string, fn: (v: unknown) => unknown, values: Any[]) => values.forEach((value) => parserCases.push([parser, value, fn]));
add("listRoutines", parseListEventRoutines, [{ owner }, { owner: { kind: "channel", id: "c" } }, { owner: { kind: "x", id: "c" } }, { owner: { kind: "agent", id: "" } }, { owner: { kind: "agent", id: "  " } }, { owner: { kind: "agent", id: "i".repeat(129) } }, { owner: { kind: "agent", id: "i".repeat(128) } }, { owner: { kind: "agent", id: 5 } }, { owner: null }, {}, null, [], "x", { owner, extra: 1 }]);
add("routineRef", parseEventRoutineRef, [{ id: "r", owner }, { id: "", owner }, { id: "r" }, { owner }, { id: 3, owner }, { id: "é".repeat(128), owner }, { id: "é".repeat(129), owner }]);
add("setSecret", parseSetWebhookSecret, [{ id: "r", owner, secret: "s" }, { id: "r", owner, secret: "" }, { id: "r", owner, secret: "s".repeat(1024) }, { id: "r", owner, secret: "s".repeat(1025) }, { id: "r", owner }]);
add("save", parseSaveEventRoutine, [
  save({}), save({ id: "r1" }), save({ id: "" }), save({ name: "" }), save({ name: "n".repeat(257) }), save({ instruction: "  " }), save({ timezone: "" }), save({ active: "yes" }), save({ active: undefined }),
  save({ limitPolicy: "skip", missedPolicy: "run-once", runIn: "thread" }), save({ limitPolicy: "other" }), save({ missedPolicy: "x" }), save({ runIn: "x" }), save({ limitPolicy: null }),
  save({ trigger: { kind: "webhook", eventType: null, filters: [] } }), save({ trigger: { kind: "webhook", eventType: "push", filters: [{ pointer: "/a", value: 1, extra: 1 }] } }),
  save({ trigger: { kind: "webhook", filters: [] } }), save({ trigger: { kind: "webhook", eventType: 3, filters: [] } }), save({ trigger: { kind: "webhook", eventType: null, filters: [{ pointer: "bad", value: 1 }] } }),
  save({ trigger: { kind: "schedule", schedule: { kind: "daily", time: "25:00" } } }), save({ trigger: { kind: "schedule" } }), save({ trigger: { kind: "x" } }), save({ trigger: null }), save({ trigger: undefined }),
  save({ trigger: { kind: "schedule", schedule: { kind: "once", date: "2026-05-01", time: "10:00" }, extra: 1 } }), save({ owner: { kind: "agent" } }),
]);
add("activity", parseListEventActivity, [{ owner, routineId: "r" }, { owner, routineId: "r", limit: 1 }, { owner, routineId: "r", limit: 500 }, { owner, routineId: "r", limit: 501 }, { owner, routineId: "r", limit: 0 }, { owner, routineId: "r", limit: 1.5 }, { owner, routineId: "r", limit: "5" }, { owner, routineId: "r", limit: null }, { owner, routineId: "r", limit: 2.0 }, { owner, routineId: "" }, { routineId: "r" }]);
add("runs", parseListEventRoutineRuns, [{ owner, routineId: "r", limit: 100 }, { owner, routineId: "r", limit: 101 }, { owner, routineId: "r", limit: 99 }, { owner, routineId: "r" }, { owner, routineId: "r", limit: -1 }]);
parserCases.forEach(([parser, value, fn], i) => record(`parseInput ${parser} ${i}`, "workflows:events.parseInput", { parser, value: JSON.parse(JSON.stringify(value ?? null)) }, () => fn(JSON.parse(JSON.stringify(value ?? null)))));

for (const scheduledFor of ["2026-03-08T06:59:00.000Z", "2026-03-08T07:00:00.000Z", "2026-11-01T05:30:00.000Z", "2026-01-01T00:00:00.000Z", "2026-07-15T23:59:00.000Z", "nope", ""]) {
  for (const timeZone of ["UTC", "America/New_York", "Asia/Kolkata", "Asia/Kathmandu", "Australia/Lord_Howe", "Europe/London", "America/St_Johns", "Pacific/Apia", "Bad/Zone", ""]) {
    record(`localTime ${scheduledFor} ${timeZone}`, "workflows:events.localTime", { scheduledFor, timeZone }, () => routineLocalTime(scheduledFor, timeZone));
    if (scheduledFor && timeZone) record(`scheduleOutput ${scheduledFor} ${timeZone}`, "workflows:events.scheduleOutput", { runAt: scheduledFor, timeZone }, () => workflowScheduleOutput(scheduledFor, timeZone));
  }
}
for (const output of ["Run time: 2026-03-08T07:00:00.000Z", "Run time: x\nLocal time of this run: Sunday, 2026-03-08 03:00 in America/New_York (GMT-04:00). Read dates", "Run time: x y", "nothing", "a\r\nRun time: T\r\nLocal time of this run: Monday, 2026-01-05 09:00 in UTC (GMT). z", "Run time:  x", "xRun time: x", "Run time: x ", "Local time of this run: Monday, 2026-01-05 09:00 in UTC\nRun time: q", "Run time: a\nRun time: b"]) {
  record(`scheduleRecord ${output.slice(0, 20)}`, "workflows:events.scheduleRecord", { output }, () => workflowScheduleRecord(output));
}
writeFileSync(join(out, "events.json"), `${JSON.stringify(cases)}\n`);
console.log(`events ${cases.length}`);
