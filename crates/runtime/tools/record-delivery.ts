// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/delivery.json: deliveryPromptInput (whole) and liveVoicePrompt. Run from the repo root:
//   bun crates/runtime/tools/record-delivery.ts
// Each case holds the Rust input `{ context, sources, resolved }` and the real TS output. `resolved` is what the caller
// computes with the environment-bound TS helpers (see the note at the top of src/delivery.rs).
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { chatTagReferences } from "@codebot/contracts/chat-tag-references";
import { redactSecrets, redactText } from "@codebot/logging";
import { SKILL_SUGGESTION_ITEM_TYPE_PREFIX } from "../../../packages/contracts/src/skill-suggestion-events";
import {
  deliveryPromptInput,
  displayMessageReferences,
  renderHandoffMessage,
  routineLocalTime,
} from "../../../src/backend/agent/delivery-content";
import { pendingSkillSuggestionNote } from "../../../src/backend/agent/skill-suggestion";
import { wokenWaitsPromptText } from "../../../src/backend/agent-waits/agent-waits";

const here = dirname(fileURLToPath(import.meta.url));
const out = join(here, "..", "tests", "fixtures");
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
const pick = <T>(rand: () => number, list: readonly T[]): T => list[Math.floor(rand() * list.length)] as T;

const names = new Map([
  ["a1", "Ann"],
  ["a2", "Bo <b>"],
  ["a3", "Cy"],
]);
const nameObject = Object.fromEntries(names);
const TEXTS = [
  "hello",
  "",
  "  padded  \n",
  "Line one\nline two",
  "emoji 😀 text",
  "Ask @[Bo](agent:a2) and @[Cy](agent:a3) and @[Ann](agent:a1) and again @[Bo](agent:a2)",
  "Unknown @[Zed](agent:zz) and a file [file](attachment:att1)",
  "x".repeat(300),
];
const ROUTINE_RUNS = [
  null,
  { kind: "scheduled", source: undefined, agentId: "a1" },
  { kind: "manual", source: undefined, agentId: "a1" },
  { kind: "manual", source: "script", agentId: "a1" },
  { kind: "manual", source: "webhook", agentId: "a1" },
  { kind: "manual", source: "github", agentId: "a2" },
  { kind: "scheduled", source: "script", agentId: "a1" },
  { kind: "event", source: undefined, agentId: "a1" },
] as const;

const cases: unknown[] = [];
function record(context: any, sources: any) {
  const delivery = context.delivery;
  const fromTeammate = delivery.sender.kind === "agent" && delivery.sender.agentId !== delivery.recipientAgentId;
  const snapshot = sources.snapshot;
  const display = displayMessageReferences(delivery.text, delivery.attachments, names, { fileHeadings: true });
  const referenced =
    delivery.sender.kind === "user" && delivery.replyToMessageId
      ? snapshot.messages.find((m: any) => m.id === delivery.replyToMessageId)
      : undefined;
  const resolved: Record<string, unknown> = {
    displayText: display,
    referencedText: referenced
      ? displayMessageReferences(referenced.text, referenced.attachments ?? [], names, { fileHeadings: true })
      : null,
    routineTaskText: sources.answeredRoutine ? displayMessageReferences(sources.answeredRoutine.task, [], names) : null,
    wokenWaitsText: wokenWaitsPromptText(sources.wokenWaits ?? []),
    routineLocalTime:
      delivery.sender.kind === "routine" ? routineLocalTime(delivery.sender.scheduledFor, sources.routineTimezone) : [],
    skillSuggestion: pendingSkillSuggestionNote(
      delivery,
      snapshot.messages,
      names.get(delivery.recipientAgentId) ?? "Agent",
    ),
    taggedAgentIds: chatTagReferences(delivery.text)
      .filter((r) => r.kind === "agent")
      .map((r) => r.id),
  };
  if (context.resumeAfterUsageLimit) {
    resolved.progress = redactSecrets(
      snapshot.messages
        .filter(
          (m: any) =>
            m.turnId !== undefined &&
            context.resumeAfterUsageLimit.previousTurnIds.includes(m.turnId) &&
            m.author === "assistant" &&
            m.itemType !== "commentary",
        )
        .map((m: any) => renderHandoffMessage(m, names))
        .join("\n\n"),
    );
    resolved.workSteps = redactText(context.resumeAfterUsageLimit.workSteps);
  }
  const result = deliveryPromptInput(context, { agentNames: names, ...sources });
  const { snapshot: _snapshot, agentNames: _names, ...rustSources } = { agentNames: nameObject, ...sources };
  cases.push({ args: { context, sources: { ...rustSources, agentNames: nameObject }, resolved }, result });
  void fromTeammate;
}

const baseSnapshot = { messages: [] as any[] };
for (let seed = 1; seed <= 260; seed++) {
  const rand = rng(seed);
  const kind = pick(rand, ["user", "user", "agent", "agent", "self", "routine"] as const);
  const sender =
    kind === "user"
      ? { kind: "user" }
      : kind === "agent"
        ? { kind: "agent", agentId: pick(rand, ["a2", "a3", "zz"]) }
        : kind === "self"
          ? { kind: "agent", agentId: "a1" }
          : {
              kind: "routine",
              routineName: pick(rand, ["Daily", 'Q "x"']),
              routineId: "r1",
              scheduledFor: pick(rand, ["2026-12-01T08:00:00.000Z", "not a date"]),
            };
  const replyTo = rand() < 0.4 ? "m0" : null;
  const delivery: any = {
    id: "d1",
    sender,
    recipientAgentId: "a1",
    messageId: "m1",
    text: pick(rand, TEXTS),
    attachments: rand() < 0.2 ? [{ id: "att1", name: "doc.pdf", mimeType: "application/pdf", size: 5 }] : [],
    replyToMessageId: replyTo,
    ...(rand() < 0.4 ? { expectsReply: pick(rand, [true, false]) } : {}),
  };
  const attachments = Array.from({ length: pick(rand, [0, 0, 1, 2]) }, (_, i) => ({
    id: `m${i}`,
    kind: pick(rand, ["image", "file"]),
    name: `f${i}.png`,
    path: `/tmp/f${i}.png`,
  }));
  const context: any = {
    delivery,
    managedAttachments: attachments,
    ...(kind === "self" && rand() < 0.5 ? { senderTaskId: "t1" } : {}),
    ...(rand() < 0.15
      ? {
          resumeAfterUsageLimit: {
            previousTurnIds: ["u1"],
            workSteps: pick(rand, ["", "step one\nstep two", "k=sk-abcdefghijklmnop0123456789"]),
          },
        }
      : {}),
  };
  const messages: any[] = [];
  if (replyTo && rand() < 0.6)
    messages.push({
      id: "m0",
      author: "assistant",
      text: pick(rand, TEXTS),
      attachments: [],
      createdAt: "2026-01-01T00:00:00Z",
    });
  if (context.resumeAfterUsageLimit)
    for (let i = 0; i < pick(rand, [0, 2, 3]); i++)
      messages.push({
        id: `p${i}`,
        turnId: pick(rand, ["u1", "u2"]),
        author: pick(rand, ["assistant", "user"]),
        itemType: pick(rand, [undefined, "commentary", "final"]),
        senderAgentId: rand() < 0.3 ? "a2" : undefined,
        text: pick(rand, rand() < 0.1 ? ["y".repeat(9000)] : TEXTS),
        attachments: rand() < 0.2 ? [{ id: "x", name: "p.txt", mimeType: "text/plain", size: 9 }] : [],
        createdAt: "2026-01-01T00:00:00Z",
      });
  if (kind === "user" && rand() < 0.15)
    messages.push({
      id: "s1",
      author: "system",
      source: "system",
      itemType: `${SKILL_SUGGESTION_ITEM_TYPE_PREFIX}create`,
      text: "Save this as a skill?",
      skillSuggestion: { name: "Skill" },
      status: "completed",
      createdAt: "2026-01-01T00:00:00Z",
    });
  const sources: any = {
    snapshot: { ...baseSnapshot, messages },
    routineRun: pick(rand, ROUTINE_RUNS),
    ...(rand() < 0.3
      ? {
          skippedRoutineRuns: {
            count: pick(rand, [1, 3, 1000]),
            complete: pick(rand, [true, false]),
            reasons: ["Offline.", "Sleep"],
          },
        }
      : {}),
    ...(rand() < 0.3
      ? { workflowRunSource: pick(rand, ["manual", "schedule", "webhook", "github", "discord", "telegram", "slack"]) }
      : {}),
    ...(rand() < 0.3 ? { routineTimezone: pick(rand, ["Europe/Berlin", "Asia/Kolkata", "Nope/Zone", "UTC"]) } : {}),
    ...(rand() < 0.2 ? { wokenWaits: [{ id: "w1", createdAt: "2026-01-01", note: "n", requestText: "do it" }] } : {}),
    ...(rand() < 0.2 ? { continuesWait: true } : {}),
    ...(rand() < 0.15 ? { executionText: pick(rand, ["exec text", ""]) } : {}),
    ...(rand() < 0.3 ? { answeredRoutine: { routineName: "Morning", task: pick(rand, ["Check mail", ""]) } } : {}),
    ...(rand() < 0.1
      ? {
          liveVoice: {
            shown: delivery.text,
            request: "Open the file",
            heard: [
              { role: "user", text: "open it" },
              { role: "assistant", text: "ok" },
            ],
          },
        }
      : {}),
    ...(rand() < 0.2 ? { fromChrome: true } : {}),
    ...(rand() < 0.3 ? { steerFramedAsUser: true } : {}),
    ...(rand() < 0.3 ? { steersQuietTurn: true } : {}),
    ...(rand() < 0.3 ? { followsUpOwnAnswer: pick(rand, [true, false]) } : {}),
    ...(rand() < 0.3 ? { externalChat: true } : {}),
    ...(kind === "self" && context.senderTaskId
      ? {
          taskReport: pick(rand, [
            null,
            { taskId: "t1", title: "Job", outcome: "failed", closed: false, stillRunning: [] },
            { taskId: "t1", title: "Job", outcome: null, closed: true, stillRunning: [{ taskId: "t2", title: "Two" }] },
          ]),
          taskReportWaiting: pick(rand, [[], ["a2"], ["a2", "zz"]]),
        }
      : {}),
  };
  record(context, sources);
}

// Live voice: more shapes, incl. long lines, many lines and no history.
const voiceCases: unknown[] = [];
for (const heard of [
  [],
  [{ role: "user", text: "hi" }],
  Array.from({ length: 10 }, (_, i) => ({ role: i % 2 ? "user" : "assistant", text: `line ${i} ${"w".repeat(600)}` })),
  [
    { role: "user", text: "z".repeat(1500) },
    { role: "assistant", text: "😀".repeat(600) },
  ],
]) {
  const voice = { shown: "shown", request: "Do the thing", heard };
  const result = deliveryPromptInput(
    {
      delivery: {
        id: "d",
        sender: { kind: "user" },
        recipientAgentId: "a1",
        messageId: "m1",
        text: "shown",
        attachments: [],
        replyToMessageId: null,
      },
      managedAttachments: [],
    } as any,
    { agentNames: names, snapshot: { messages: [] } as any, routineRun: null, liveVoice: voice } as any,
  );
  voiceCases.push({ args: voice, result: (result[0] as any).text });
}

writeFileSync(join(out, "delivery.json"), `${JSON.stringify({ delivery: cases, liveVoice: voiceCases })}\n`);
console.log("delivery cases", cases.length, "voice", voiceCases.length);
