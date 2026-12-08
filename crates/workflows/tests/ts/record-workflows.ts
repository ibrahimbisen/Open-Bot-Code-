// Records what the TypeScript code answers for the `workflows:*` methods into tests/fixtures/*.json.
// Run: bun crates/workflows/tests/ts/record-workflows.ts   (the Rust test replays the files)
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import {
  type RoutineSchedule,
  isRoutineSchedule,
} from "../../../../packages/contracts/src/ipc-routines";
import {
  WORKFLOW_RUNTIME_FIELDS,
  WORKFLOW_TEMPLATE_FIELDS,
  workflowFieldsWithoutIds,
  workflowIdFields,
  workflowNeedsAdmin,
  workflowNodeHasUnknownValue,
  workflowStepFields,
  workflowUnknownFields,
} from "../../../../packages/contracts/src/ipc-workflow-nodes";
import { WORKFLOW_NODE_KINDS } from "../../../../packages/contracts/src/ipc-workflows";
import { folderInside, } from "../../../../packages/contracts/src/ipc-agent-folders";
import { insideProjectFolders, projectAgentWorkspace } from "../../../../packages/contracts/src/ipc-projects";
import {
  collapseMissedOccurrences,
  nextRoutineOccurrence,
  normalizeRoutineSchedule,
  routineOnceInstant,
  validateRoutineSchedule,
  validateStoredRoutineSchedule,
} from "../../../../packages/team-client/src/routine-schedule";
import { projectInstructionLines, projectWorkingDirectoryText } from "../../../../src/backend/projects/project-prompt";
import { signWebhookBody, verifyStandardWebhookSignature, verifyWebhookSignature } from "../../../../src/main/webhook-security";
import { webhookReceiptCutoff } from "../../../../src/backend/webhook-route-store";
import { createHmac } from "node:crypto";

type Case = { name: string; method: string; params: unknown; outcome: { result: unknown } | { error: { message: string } } };
const out = join(import.meta.dirname, "..", "fixtures");
mkdirSync(out, { recursive: true });

function record(cases: Case[], name: string, method: string, params: unknown, run: () => unknown, errorText?: (e: unknown) => string): void {
  try {
    cases.push({ name, method, params, outcome: { result: run() ?? null } });
  } catch (e) {
    cases.push({ name, method, params, outcome: { error: { message: errorText ? errorText(e) : (e as Error).message } } });
  }
}
const iso = (d: Date) => ({ ms: d.getTime(), iso: d.toISOString() });
const at = (s: string) => Date.parse(s);

// ------------------------------------------------------------------ schedules
const schedules: RoutineSchedule[] = [
  { kind: "hourly", minute: 0 },
  { kind: "hourly", minute: 45 },
  { kind: "daily", time: "09:00" },
  { kind: "daily", time: "02:30" },
  { kind: "daily", time: "01:30" },
  { kind: "daily", time: "00:00" },
  { kind: "daily", time: "23:59" },
  { kind: "weekdays", time: "08:15" },
  { kind: "weekly", weekday: 0, time: "10:00" },
  { kind: "weekly", weekday: 6, time: "02:30" },
  { kind: "monthly", day: 31, time: "03:00" },
  { kind: "monthly", day: 29, time: "12:00" },
  { kind: "interval", amount: 15, unit: "minutes", anchorAt: "2026-01-01T00:07:00.000Z" },
  { kind: "interval", amount: 5, unit: "hours", anchorAt: "2026-03-01T10:00:00.000Z" },
  { kind: "interval", amount: 2, unit: "days", anchorAt: "2026-03-01T10:00:00.000Z" },
  { kind: "advanced", months: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12], days: { kind: "every-day" }, time: { kind: "at-time", time: "06:00" } },
  { kind: "advanced", months: [3, 11], days: { kind: "days-of-week", days: [0, 6] }, time: { kind: "at-time", time: "02:30" } },
  { kind: "advanced", months: [2, 3], days: { kind: "days-of-month", days: [1, 8, 15, 29, 31] }, time: { kind: "at-time", time: "01:30" } },
  { kind: "advanced", months: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12], days: { kind: "every-day" }, time: { kind: "every", amount: 20, unit: "minutes" } },
  { kind: "advanced", months: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12], days: { kind: "days-of-week", days: [1, 3, 5] }, time: { kind: "every", amount: 7, unit: "hours" } },
  { kind: "custom", expression: "*/5 * * * *" },
  { kind: "custom", expression: "0 9 * * 1-5" },
  { kind: "custom", expression: "30 2 * * *" },
  { kind: "custom", expression: "30 1 8,15 3 *" },
  { kind: "custom", expression: "0 0 29 2 *" },
  { kind: "custom", expression: "15,45 */6 1-7 * 7" },
  { kind: "custom", expression: "0 12 13 * 5" },
  { kind: "custom", expression: "  0   12 * * 0  " },
  { kind: "custom", expression: "0x5 0 * * *" },
  { kind: "custom", expression: "0 0 31 2 *" },
];
const zones = ["UTC", "America/New_York", "Europe/London", "Australia/Lord_Howe", "Asia/Kolkata", "America/Sao_Paulo", "Pacific/Apia", "Asia/Kathmandu", "America/St_Johns", "Europe/Dublin"];
const afters = [
  "2026-01-01T00:00:00.000Z",
  "2026-02-28T23:59:30.000Z",
  "2026-03-08T06:59:00.000Z",
  "2026-03-08T07:00:00.000Z",
  "2026-03-29T00:30:00.000Z",
  "2026-04-05T14:45:00.000Z",
  "2026-10-25T00:30:00.000Z",
  "2026-10-31T23:30:00.000Z",
  "2026-11-01T05:45:00.000Z",
  "2026-11-01T06:15:00.000Z",
  "2027-02-28T12:00:00.000Z",
];
const schedule: Case[] = [];
for (const s of schedules) {
  zones.forEach((zone, zi) => {
    afters.forEach((after, ai) => {
      // keep the file small: every schedule runs in all zones on a rotating subset of instants
      if ((zi + ai) % 3 !== 0 && zone !== "America/New_York" && zone !== "Europe/London") return;
      record(schedule, `next ${JSON.stringify(s)} ${zone} after ${after}`, "workflows:schedule.next", { schedule: s, timezone: zone, afterMs: at(after) }, () => iso(nextRoutineOccurrence(s, zone, new Date(at(after)))));
    });
  });
}
// repeated chains: follow the next-run chain through a DST change
for (const [s, zone, start] of [
  [{ kind: "daily", time: "01:30" }, "America/New_York", "2026-10-30T00:00:00.000Z"],
  [{ kind: "daily", time: "02:30" }, "America/New_York", "2026-03-06T00:00:00.000Z"],
  [{ kind: "daily", time: "02:30" }, "Europe/London", "2026-03-27T00:00:00.000Z"],
  [{ kind: "daily", time: "01:45" }, "Australia/Lord_Howe", "2026-04-03T00:00:00.000Z"],
  [{ kind: "custom", expression: "*/30 1-2 * * *" }, "America/New_York", "2026-11-01T03:00:00.000Z"],
] as const) {
  let cursor = at(start);
  for (let i = 0; i < 5; i += 1) {
    const here = cursor;
    record(schedule, `chain ${i} ${JSON.stringify(s)} ${zone}`, "workflows:schedule.next", { schedule: s, timezone: zone, afterMs: here }, () => iso(nextRoutineOccurrence(s as RoutineSchedule, zone, new Date(here))));
    cursor = nextRoutineOccurrence(s as RoutineSchedule, zone, new Date(here)).getTime();
  }
}
const invalid: unknown[] = [
  { kind: "hourly", minute: 60 },
  { kind: "hourly", minute: 1.5 },
  { kind: "daily", time: "24:00" },
  { kind: "daily", time: "9:00" },
  { kind: "weekly", weekday: 7, time: "09:00" },
  { kind: "monthly", day: 0, time: "09:00" },
  { kind: "interval", amount: 2, unit: "minutes", anchorAt: "2026-01-01T00:00:00.000Z" },
  { kind: "interval", amount: 3, unit: "minutes", anchorAt: "2026-01-01T00:00:00.000Z" },
  { kind: "interval", amount: 1, unit: "weeks", anchorAt: "2026-01-01T00:00:00.000Z" },
  { kind: "interval", amount: 5, unit: "hours", anchorAt: "nonsense" },
  { kind: "advanced", months: [], days: { kind: "every-day" }, time: { kind: "at-time", time: "06:00" } },
  { kind: "advanced", months: [1], days: { kind: "days-of-week", days: [] }, time: { kind: "at-time", time: "06:00" } },
  { kind: "advanced", months: [1], days: { kind: "every-day" }, time: { kind: "every", amount: 2, unit: "minutes" } },
  { kind: "advanced", months: [1], days: { kind: "every-day" }, time: { kind: "every", amount: 3, unit: "minutes" } },
  { kind: "advanced", months: [1], days: { kind: "every-day" }, time: { kind: "every", amount: 1, unit: "days" } },
  { kind: "custom", expression: "" },
  { kind: "custom", expression: "* * * *" },
  { kind: "custom", expression: "* * * * * *" },
  { kind: "custom", expression: "* * * * *" },
  { kind: "custom", expression: "*/2 * * * *" },
  { kind: "custom", expression: "*/3 * * * *" },
  { kind: "custom", expression: "61 * * * *" },
  { kind: "custom", expression: "0 25 * * *" },
  { kind: "custom", expression: "0 0 0 * *" },
  { kind: "custom", expression: "0 0 * 13 *" },
  { kind: "custom", expression: "0 0 * * 8" },
  { kind: "custom", expression: "0 0 * * 7" },
  { kind: "custom", expression: "5-1 0 * * *" },
  { kind: "custom", expression: "0 0 */0 * *" },
  { kind: "custom", expression: "0 0 1-2-3 * *" },
  { kind: "custom", expression: "0 0 1/2/3 * *" },
  { kind: "custom", expression: "0x5 0 * * *" },
  { kind: "custom", expression: "1e1 0 * * *" },
  { kind: "custom", expression: "+5 0 * * *" },
  { kind: "custom", expression: "0 0 , * *" },
  { kind: "custom", expression: "0 0 5- * *" },
  { kind: "custom", expression: "0 0 -5 * *" },
  { kind: "custom", expression: "0 0 1,,2 * *" },
  { kind: "custom", expression: "0 0 31 2 *" },
  { kind: "custom", expression: "0 0 * * mon" },
  { kind: "custom", expression: "0\t9 * * 1" },
  { kind: "once", date: "2026-02-30", time: "09:00" },
  { kind: "once", date: "2026-06-01", time: "09:00" },
  { kind: "once", date: "0050-06-01", time: "09:00" },
  { kind: "nope" },
  null,
  "daily",
  { kind: "custom", expression: "a".repeat(256) },
];
for (const s of [...schedules, ...invalid]) {
  for (const zone of ["UTC", "America/New_York", "Mars/Olympus"]) {
    for (const stored of [false, true]) {
      record(schedule, `validate${stored ? " stored" : ""} ${JSON.stringify(s)} ${zone}`, "workflows:schedule.validate", { schedule: s, timezone: zone, stored }, () => {
        if (stored) validateStoredRoutineSchedule(s as RoutineSchedule, zone);
        else validateRoutineSchedule(s as RoutineSchedule, zone);
        return null;
      });
    }
  }
}
// next on invalid schedules (error text)
for (const s of invalid) record(schedule, `next invalid ${JSON.stringify(s)}`, "workflows:schedule.next", { schedule: s, timezone: "UTC", afterMs: at("2026-01-01T00:00:00Z") }, () => iso(nextRoutineOccurrence(s as RoutineSchedule, "UTC", new Date(at("2026-01-01T00:00:00Z")))));
// one-time routines, including a time inside a spring-forward gap
for (const [date, time, zone] of [
  ["2026-06-01", "09:00", "America/New_York"],
  ["2026-03-08", "02:30", "America/New_York"],
  ["2026-03-29", "01:30", "Europe/London"],
  ["2026-11-01", "01:30", "America/New_York"],
  ["2026-04-05", "02:15", "Australia/Lord_Howe"],
  ["2011-12-30", "12:00", "Pacific/Apia"],
  ["2026-12-31", "23:59", "Asia/Kolkata"],
] as const) {
  record(schedule, `once ${date} ${time} ${zone}`, "workflows:schedule.once", { date, time, timezone: zone }, () => iso(routineOnceInstant({ kind: "once", date, time }, zone)));
  const s = { kind: "once", date, time };
  record(schedule, `once next before ${date} ${time} ${zone}`, "workflows:schedule.next", { schedule: s, timezone: zone, afterMs: at("2000-01-01T00:00:00Z") }, () => iso(nextRoutineOccurrence(s as RoutineSchedule, zone, new Date(at("2000-01-01T00:00:00Z")))));
  record(schedule, `once next after ${date} ${time} ${zone}`, "workflows:schedule.next", { schedule: s, timezone: zone, afterMs: at("2040-01-01T00:00:00Z") }, () => iso(nextRoutineOccurrence(s as RoutineSchedule, zone, new Date(at("2040-01-01T00:00:00Z")))));
}
// normalize and collapse
for (const s of [
  { kind: "interval", amount: 5, unit: "hours", anchorAt: "bad" },
  { kind: "interval", amount: 5, unit: "hours", anchorAt: "2026-01-01T00:00:00.000Z" },
  { kind: "daily", time: "09:00" },
]) {
  record(schedule, `normalize ${JSON.stringify(s)}`, "workflows:schedule.normalize", { schedule: s, nowMs: at("2026-05-05T05:05:05.005Z") }, () => normalizeRoutineSchedule(s as RoutineSchedule, new Date(at("2026-05-05T05:05:05.005Z"))));
}
for (const [s, zone, from, now] of [
  [{ kind: "daily", time: "09:00" }, "America/New_York", "2026-03-01T00:00:00Z", "2026-03-10T12:00:00Z"],
  [{ kind: "interval", amount: 15, unit: "minutes", anchorAt: "2026-01-01T00:00:00.000Z" }, "UTC", "2026-01-01T00:00:00Z", "2026-01-02T00:00:01Z"],
  [{ kind: "custom", expression: "0 * * * *" }, "Europe/London", "2026-03-29T00:00:00Z", "2026-03-29T05:30:00Z"],
  [{ kind: "once", date: "2026-06-01", time: "09:00" }, "UTC", "2026-01-01T00:00:00Z", "2026-07-01T00:00:00Z"],
  [{ kind: "weekly", weekday: 1, time: "07:00" }, "Asia/Kolkata", "2026-01-01T00:00:00Z", "2026-01-01T00:00:00Z"],
] as const) {
  record(schedule, `collapse ${JSON.stringify(s)} ${zone}`, "workflows:schedule.collapse", { schedule: s, timezone: zone, fromMs: at(from), nowMs: at(now) }, () => {
    const r = collapseMissedOccurrences(s as RoutineSchedule, zone, new Date(at(from)), new Date(at(now)));
    return { scheduledForMs: r.scheduledFor.getTime(), nextRunAtMs: r.nextRunAt.getTime() };
  });
}
void isRoutineSchedule;
writeFileSync(join(out, "schedule.json"), `${JSON.stringify(schedule)}\n`);

// ------------------------------------------------------------------ nodes
const nodes: Case[] = [];
for (const kind of WORKFLOW_NODE_KINDS) {
  record(nodes, `info ${kind}`, "workflows:nodes.info", { kind }, () => ({
    runtime: WORKFLOW_RUNTIME_FIELDS[kind],
    template: WORKFLOW_TEMPLATE_FIELDS[kind] ?? [],
    step: workflowStepFields(kind),
    ids: workflowIdFields(kind),
  }));
}
const fieldSets: Record<string, unknown>[] = [
  {},
  { trigger: "github", event: "pr.opened", filters: "notBot\n title \n\nbranch" },
  { trigger: "discord", event: "mention", connectionId: "trigger", placeId: "p-1" },
  { trigger: "zapier", event: "zzz", filters: "notBot\nunknown" },
  { trigger: "", event: "", filters: "" },
  { trigger: 5, event: true },
  { target: "github", action: "label.add", emoji: "👍", reason: "completed", item: "event", labelsFrom: "list", connectionId: "c1", channelId: "trigger" },
  { target: "chat-channel", action: "react", emoji: "💥", item: "nope", labelsFrom: "x", reason: "later" },
  { target: "notify", action: "reply" },
  { target: "bogus" },
  { effort: "ultra", agentId: "a1", text: "hi" },
  { effort: "turbo", agentId: "trigger", fileId: "f1", account: "acct", media: "video", aspect: "custom", background: "glass", voice: "zed" },
  { media: "image", aspect: "21:9", background: "solid", voice: "ara", firstFrame: "s1", lastFrame: "" },
];
for (const kind of WORKFLOW_NODE_KINDS) {
  fieldSets.forEach((fields, i) => {
    record(nodes, `unknownFields ${kind} #${i}`, "workflows:nodes.unknownFields", { kind, fields }, () => workflowUnknownFields(kind, fields as never));
    record(nodes, `needsAdmin ${kind} #${i}`, "workflows:nodes.needsAdmin", { kind, fields }, () => workflowNeedsAdmin({ kind, fields } as never));
    record(nodes, `withoutIds ${kind} #${i}`, "workflows:nodes.withoutIds", { kind, fields }, () => workflowFieldsWithoutIds(kind, fields as never));
    record(nodes, `hasUnknownValue ${kind} #${i}`, "workflows:nodes.hasUnknownValue", { node: { kind, fields } }, () => workflowNodeHasUnknownValue({ kind, fields }));
  });
}
for (const node of [null, 5, {}, { kind: "nope", fields: {} }, { kind: "trigger" }, { kind: "trigger", fields: 3 }, { kind: "trigger", fields: { event: "bad" } }]) {
  record(nodes, `hasUnknownValue odd ${JSON.stringify(node)}`, "workflows:nodes.hasUnknownValue", { node }, () => workflowNodeHasUnknownValue(node));
}
writeFileSync(join(out, "nodes.json"), `${JSON.stringify(nodes)}\n`);

// ------------------------------------------------------------------ webhooks
const webhook: Case[] = [];
const now = 1_700_000_000_000;
const bodies = [new TextEncoder().encode("{}"), new TextEncoder().encode('{"a":"é😀"}'), new Uint8Array(0), new Uint8Array(64 * 1024), new Uint8Array(64 * 1024 + 1)];
const b64 = (b: Uint8Array) => Buffer.from(b).toString("base64");
for (const [bi, body] of bodies.entries()) {
  for (const [timestamp, deliveryId] of [["1700000000", "d-1"], ["1699999800", "evt_1:2.3"], ["1700000301", "d-1"], ["1699999699", "d-1"], ["17000000001", "x"], ["abc", "d-1"], ["", "d-1"], ["1700000000", "-bad"], ["1700000000", "a".repeat(257)], ["1700000000", "a".repeat(256)], ["1700000000", "a b"], ["1700000000", ""]] as const) {
    if (bi >= 3 && (timestamp !== "1700000000" || deliveryId !== "d-1")) continue;
    const secret = "s3cret";
    const good = signWebhookBody(secret, timestamp, deliveryId, body);
    const variants = [good, good.toUpperCase().replace("SHA256=", "sha256="), `${good.slice(0, -1)}${good.endsWith("0") ? "1" : "0"}`, "sha256=zz", "", good.slice(7)];
    for (const [vi, signature] of variants.entries()) {
      if (bi >= 3 && vi > 1) continue;
      const params = { format: "native", secret, timestamp, deliveryId, bodyBase64: b64(body), nowMs: now, signature };
      record(webhook, `native b${bi} ${timestamp}/${deliveryId.slice(0, 12)} v${vi}`, "workflows:webhook.verify", params, () => {
        verifyWebhookSignature(secret, { timestamp, deliveryId, body, nowMs: now }, signature);
        return true;
      }, (e) => (e as { code: string }).code);
    }
    record(webhook, `sign b${bi} ${timestamp}/${deliveryId.slice(0, 12)}`, "workflows:webhook.sign", { secret, timestamp, deliveryId, bodyBase64: b64(body) }, () => good);
  }
}
const keyBytes = Buffer.from("0123456789abcdef0123456789abcdef");
const secrets = [
  "plain-secret",
  `whsec_${keyBytes.toString("base64")}`,
  `whsec_${keyBytes.toString("base64url")}`,
  `whsec_${Buffer.from("0123456789abcdef0123").toString("base64")}`,
  `whsec_${Buffer.from("0123456789abcdef0123").toString("base64url")}`,
  `whsec_${Buffer.from("short").toString("base64")}`,
  "whsec_!!!notbase64",
  "whsec_",
];
const stdBody = new TextEncoder().encode('{"event":"x"}');
for (const [si, secret] of secrets.entries()) {
  const keys = [Buffer.from(secret, "utf8")];
  if (secret.startsWith("whsec_")) for (const enc of ["base64", "base64url"] as const) keys.push(Buffer.from(secret.slice(6), enc));
  for (const [ki, key] of keys.entries()) {
    const sig = createHmac("sha256", key).update("evt_1.1700000000.").update(stdBody).digest("base64");
    const sigs = [`v1,${sig}`, `v1a,${sig} v1,${sig}`, `v2,${sig}`, `v1,${sig.slice(0, -4)}AAAA`, `v1,${sig.replace(/=+$/, "")}`, `v1,${Buffer.from(sig, "base64").toString("base64url")}`, "v1,", "garbage", `v1,${sig} `.trim() + " v1,AAAA"];
    for (const [gi, signature] of sigs.entries()) {
      const params = { format: "standard", secret, timestamp: "1700000000", deliveryId: "evt_1", bodyBase64: b64(stdBody), nowMs: now, signature };
      record(webhook, `standard s${si} k${ki} g${gi}`, "workflows:webhook.verify", params, () => {
        verifyStandardWebhookSignature(secret, { timestamp: "1700000000", deliveryId: "evt_1", body: stdBody, nowMs: now }, signature);
        return true;
      }, (e) => (e as { code: string }).code);
    }
  }
}
for (const receivedAt of ["2026-01-01T00:00:00.000Z", "2026-03-08T07:00:00Z", "2024-02-29T12:30:15.123Z", "1970-01-03T00:00:00.000Z", "2026-06-01", "not a date", ""]) {
  record(webhook, `receiptCutoff ${receivedAt}`, "workflows:webhook.receiptCutoff", { receivedAt }, () => webhookReceiptCutoff(receivedAt), (e) => ((e as Error).message === "Invalid Date" ? "Invalid time value" : (e as Error).message)); // Bun (JSC) says "Invalid Date"; Electron (V8) says "Invalid time value"
}
writeFileSync(join(out, "webhook.json"), `${JSON.stringify(webhook)}\n`);

// ------------------------------------------------------------------ projects
const project: Case[] = [];
for (const [root, path] of [["/a/b", "/a/b"], ["/a/b", "/a/b/c"], ["/a/b/", "/a/b/c"], ["/a/b", "/a/bc"], ["/a/b", "/a"], ["C:\\a", "C:\\a\\c"], ["C:\\a\\", "C:\\a\\c"], ["C:\\a", "C:/a/c"], ["", "/x"], ["/", "/x"], ["/é", "/é/ü"], ["/a/b", "/a/b/"]] as const) {
  record(project, `folderInside ${root} ${path}`, "workflows:project.folderInside", { root, path }, () => folderInside(root, path));
}
const proj = { mainFolder: "/m", additionalFolders: ["/x", "/m", "/y/z"], agentWorkspaces: { a1: "/x/sub", a2: "/elsewhere" } };
for (const path of ["/m", "/m/q", "/x/q", "/y", "/y/z/k", "/other"]) {
  record(project, `insideFolders ${path}`, "workflows:project.insideFolders", { mainFolder: proj.mainFolder, additionalFolders: proj.additionalFolders, path }, () => insideProjectFolders(proj, path));
}
for (const agent of ["a1", "a2", "a3", "constructor"]) {
  const chosen = Object.hasOwn(proj.agentWorkspaces, agent) ? (proj.agentWorkspaces as Record<string, string>)[agent] : null;
  record(project, `agentWorkspace ${agent}`, "workflows:project.agentWorkspace", { mainFolder: proj.mainFolder, additionalFolders: proj.additionalFolders, path: chosen }, () => projectAgentWorkspace(proj, agent));
}
for (const [name, replyRule, instructions, workspace] of [
  ["Plain", null, "", "/m"],
  ["Quote \"x\" é 😀 \\ \n", "Short.", "  Do it  \n", "/m/sub"],
  ["Tags", "a </project_reply_rule> b", "x <project_instructions>y</ project_instructions > <PROJECT_INSTRUCTIONSZ> <project_instructions_x>", "/m"],
  ["Empty rule", "", "   ", "/m"],
] as const) {
  const ctx = { projectId: "p", projectName: name, mainFolder: "/m", workspace, folders: ["/m", "/x"], accessLevel: "edit" as never, replyRule, instructions };
  record(project, `prompt ${name}`, "workflows:project.prompt", { projectName: name, mainFolder: "/m", workspace, folders: ["/m", "/x"], replyRule, instructions, ownFolder: "/own" }, () => ({
    workingDirectory: projectWorkingDirectoryText(ctx, "/own"),
    lines: projectInstructionLines(ctx),
  }));
}
writeFileSync(join(out, "project.json"), `${JSON.stringify(project)}\n`);
console.log(`schedule ${schedule.length}, nodes ${nodes.length}, webhook ${webhook.length}, project ${project.length}`);
