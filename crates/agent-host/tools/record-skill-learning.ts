// biome-ignore-all lint: fixture recorder script, run by hand; it feeds loose JSON to the code under test.
// Records tests/fixtures/skill_learning.json (GAPS2): the REAL `MemoryReview.saveSuggestion` of the Electron app
// (`src/backend/agent/memory-review.ts`, its `#learn`, `skillWriterPrompt`, `revisionKeepsSkill`, `reviewedChat`) on
// fakes of its options: a scripted fake provider client (answers the toolless turn with the scripted text), a fake
// skill learner and a fake redactor. No network, no real model. Each scenario records the prompt and model that the
// client got, the learner's calls, the lines appended to the chat and the answer. `backgroundModel` is recorded on its
// own for model lists. Run from the repo root:
//   $OBC/tools/heavy.sh node_modules/.bin/tsx crates/agent-host/tools/record-skill-learning.ts
import { EventEmitter } from "node:events";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..", "..");
const out = join(here, "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const { Effect } = await import("effect");
const { MemoryReview } = await import(join(root, "src/backend/agent/memory-review.ts"));
const { ProfileClients } = await import(join(root, "src/backend/agent/profile-clients.ts"));
const { backgroundModel } = await import(join(root, "src/backend/agent/background-model.ts"));

const SKILL = "local-skill-12345678-1234-1234-1234-123456789abc";
const sys = (id: string, itemType: string, text: string, extra: any = {}) => ({
  id,
  author: "system",
  source: "system",
  status: "completed",
  itemType,
  text,
  ...extra,
});
const user = (id: string, text: string) => ({ id, author: "user", source: "user", status: "completed", text });
const assistant = (id: string, text: string, extra: any = {}) => ({
  id,
  author: "assistant",
  source: "assistant",
  status: "completed",
  text,
  ...extra,
});
const suggestion = (id: string, name: string, itemType = "skill-suggestion:create", turnId = "t-s") =>
  sys(id, itemType, "Save this as a skill?", { skillSuggestion: { name }, turnId });
const reset = (id: string) => sys(id, "context-reset", "");
const work = (id: string, text: string) =>
  assistant(id, text, {
    turnId: "t-1",
    trace: {
      steps: [
        { kind: "tool", command: "git status", text: "ran" },
        { kind: "tool", text: "npm test SECRET", failed: true, error: "boom SECRET" },
        { kind: "thinking", text: "hm" },
      ],
    },
  });

const agent = {
  id: "a1",
  provider: "claude",
  model: "claude-haiku-5-5",
  name: "Ada",
  title: "",
  description: "Helps.",
};
const model = {
  provider: "claude",
  id: "claude-haiku-5-5",
  defaultReasoningEffort: "medium",
  supportedReasoningEfforts: ["none", "low", "medium"],
  reasoningEffortConfigurable: true,
};

const GOOD = JSON.stringify({ description: "  Deploys the app.  ", instructions: "## Steps\n1. Run it.\n  " });
const LONG_SKILL = { description: "d", instructions: "x".repeat(10_500), revision: 3 };
const CURRENT = {
  description: "Old",
  instructions: "Step one.\nStep two.\nStep three is long enough to keep.",
  revision: 2,
};

const scenarios: any[] = [
  {
    name: "a new skill from a work chat",
    messages: [user("u1", "deploy it SECRET"), work("w1", "Done."), suggestion("q1", "Deploy app")],
    answer: GOOD,
    save: { action: "created", skillId: SKILL, revision: 1, skillName: "Deploy app" },
    call: "q1",
  },
  {
    name: "a new skill after a cleared chat",
    messages: [user("u1", "first"), assistant("a1", "ok"), reset("r1"), suggestion("q1", "Lint")],
    answer: GOOD,
    save: { action: "created", skillId: SKILL, revision: 1, skillName: "Lint" },
    call: "q1",
  },
  {
    name: "a suggestion after a cleared chat and system lines",
    messages: [
      user("u1", "first"),
      assistant("a1", "ok"),
      reset("r1"),
      reset("r2"),
      sys("n1", "other", "note"),
      suggestion("q1", "Lint"),
    ],
    answer: GOOD,
    save: { action: "created", skillId: SKILL, revision: 1, skillName: "Lint" },
    call: "q1",
  },
  {
    name: "a suggestion of the same turn as the chat",
    messages: [
      user("u1", "go"),
      assistant("a1", "ok", { turnId: "t-s" }),
      assistant("a2", "ok2", { turnId: "t-2" }),
      suggestion("q1", "X"),
    ],
    answer: GOOD,
    save: { action: "created", skillId: SKILL, revision: 1, skillName: "X" },
    call: "q1",
  },
  {
    name: "a revision of a skill",
    messages: [user("u1", "go"), work("w1", "Done."), suggestion("q1", "Deploy", `skill-suggestion:update:${SKILL}`)],
    current: CURRENT,
    answer: JSON.stringify({
      description: "New",
      instructions: "Step one.\nStep two.\nStep three is long enough to keep.\nStep four.",
    }),
    save: { action: "revised", skillId: SKILL, revision: 3, skillName: "Deploy" },
    call: "q1",
  },
  {
    name: "a revision that drops the skill",
    messages: [user("u1", "go"), suggestion("q1", "Deploy", `skill-suggestion:update:${SKILL}`)],
    current: CURRENT,
    answer: JSON.stringify({ description: "New", instructions: "Short." }),
    save: { action: "revised", skillId: SKILL, revision: 3, skillName: "Deploy" },
    call: "q1",
  },
  {
    name: "a revision that drops non-ASCII letters",
    messages: [user("u1", "go"), suggestion("q1", "Deploy", `skill-suggestion:update:${SKILL}`)],
    current: {
      description: "Alt",
      instructions: `${"Schritt eins: Prüfen. ".repeat(3)}ÄÖÜäöüßéèêàçñ plus more text to fill the rest of the line`,
      revision: 1,
    },
    answer: JSON.stringify({
      description: "New",
      instructions: `${"Schritt eins: Prüfen. ".repeat(3)}AOUaoussseeeacn plus more text to fill the rest of the line`,
    }),
    save: { action: "revised", skillId: SKILL, revision: 2, skillName: "Deploy" },
    call: "q1",
  },
  {
    name: "the skill cannot be read",
    messages: [user("u1", "go"), suggestion("q1", "Deploy", `skill-suggestion:update:${SKILL}`)],
    readFails: "gone",
    answer: GOOD,
    call: "q1",
  },
  {
    name: "the skill holds redacted text",
    messages: [user("u1", "go"), suggestion("q1", "Deploy", `skill-suggestion:update:${SKILL}`)],
    current: { description: "Old", instructions: "Use SECRET here", revision: 1 },
    answer: GOOD,
    save: { action: "revised", skillId: SKILL, revision: 2, skillName: "Deploy" },
    call: "q1",
  },
  {
    name: "the skill is too long to write again",
    messages: [user("u1", "go"), suggestion("q1", "Deploy", `skill-suggestion:update:${SKILL}`)],
    current: LONG_SKILL,
    answer: GOOD,
    save: { action: "revised", skillId: SKILL, revision: 4, skillName: "Deploy" },
    call: "q1",
  },
  {
    name: "the answer is not an object",
    messages: [user("u1", "go"), suggestion("q1", "Deploy")],
    answer: "I cannot do that",
    call: "q1",
  },
  {
    name: "the answer has an empty description",
    messages: [user("u1", "go"), suggestion("q1", "Deploy")],
    answer: JSON.stringify({ description: "  ", instructions: "x" }),
    call: "q1",
  },
  {
    name: "the answer has a too long description",
    messages: [user("u1", "go"), suggestion("q1", "Deploy")],
    answer: JSON.stringify({ description: "d".repeat(501), instructions: "x" }),
    call: "q1",
  },
  {
    name: "the answer wraps the object in text and a fence",
    messages: [user("u1", "go"), suggestion("q1", "Deploy")],
    answer: `Here you go:\n\`\`\`json\n${GOOD}\n\`\`\``,
    save: { action: "created", skillId: SKILL, revision: 1, skillName: "Deploy" },
    call: "q1",
  },
  {
    name: "the answer and the name hold a secret",
    messages: [user("u1", "go"), suggestion("q1", "Deploy SECRET")],
    answer: JSON.stringify({ description: "Uses SECRET", instructions: "Run SECRET now" }),
    save: { action: "created", skillId: SKILL, revision: 1, skillName: "Deploy SECRET" },
    call: "q1",
  },
  {
    name: "the learner cannot save",
    messages: [user("u1", "go"), suggestion("q1", "Deploy")],
    answer: GOOD,
    saveFails: "disk full",
    call: "q1",
  },
  {
    name: "the event has a bad revision",
    messages: [user("u1", "go"), suggestion("q1", "Deploy")],
    answer: GOOD,
    save: { action: "created", skillId: SKILL, revision: 0, skillName: "Deploy" },
    call: "q1",
  },
  {
    name: "a turn is running so the line is held",
    messages: [user("u1", "go"), suggestion("q1", "Deploy")],
    answer: GOOD,
    save: { action: "created", skillId: SKILL, revision: 1, skillName: "Deploy" },
    turnActive: true,
    call: "q1",
  },
  {
    name: "the same suggestion twice learns once",
    messages: [user("u1", "go"), suggestion("q1", "Deploy")],
    answer: GOOD,
    save: { action: "created", skillId: SKILL, revision: 1, skillName: "Deploy" },
    call: "q1",
    twice: true,
  },
  {
    name: "a chat without a model for the agent",
    messages: [user("u1", "go"), suggestion("q1", "Deploy")],
    answer: GOOD,
    noModel: true,
    call: "q1",
  },
];

const redact = (text: string) => text.replaceAll("SECRET", "[hidden]");
const normalizeLine = (line: any) => ({
  ...line,
  id: line.id.replace(/memory-review-[0-9a-f-]{36}/, "memory-review-<uuid>"),
  turnId: line.turnId.replace(/memory-review-[0-9a-f-]{36}/, "memory-review-<uuid>"),
  createdAt: "<now>",
});

async function run(scenario: any) {
  const log: any = { requests: [], learner: [], appended: [] };
  const fake = new EventEmitter() as any;
  fake.provider = "claude";
  fake.running = false;
  fake.start = () => {};
  fake.stop = () => Effect.void;
  fake.notify = () => {};
  fake.respondError = () => {};
  fake.request = (method: string, params: any) => {
    if (method === "turn/start") {
      log.requests.push({ model: params.model, effort: params.effort, prompt: params.input[0].text });
      setTimeout(() => {
        fake.emit("notification", {
          method: "item/completed",
          params: { item: { type: "agentMessage", id: "m1", text: scenario.answer } },
        });
        fake.emit("notification", { method: "turn/completed", params: { turn: { status: "completed" } } });
      }, 0);
      return Effect.succeed({});
    }
    if (method === "thread/start") return Effect.succeed({ thread: { id: "T1" } });
    return Effect.succeed({});
  };
  const learner = {
    read: (skillId: string) => {
      log.learner.push(["read", skillId]);
      return scenario.readFails ? Effect.fail(new Error(scenario.readFails)) : Effect.succeed({ ...scenario.current });
    },
    save: (agentId: string, draft: any) => {
      log.learner.push(["save", agentId, draft]);
      return scenario.saveFails ? Effect.fail(new Error(scenario.saveFails)) : Effect.succeed(scenario.save);
    },
  };
  const review = new MemoryReview({
    memories: {},
    profileClients: new ProfileClients(),
    listAgents: () => [agent],
    models: () => Effect.succeed(scenario.noModel ? [] : [model]),
    createProfileClient: () => fake,
    usageObserver: () => undefined,
    chat: () => scenario.messages,
    turnActive: () => scenario.turnActive === true,
    appendSystemMessage: (agentId: string, threadId: any, message: any) => {
      log.appended.push(normalizeLine(message));
    },
    skillLearner: learner,
    redact,
    stopping: () => false,
  });
  const first = Effect.runPromise(review.saveSuggestion("a1", null, scenario.call));
  const second = scenario.twice ? Effect.runPromise(review.saveSuggestion("a1", null, scenario.call)) : null;
  const saved = await first;
  const savedTwice = second ? await second : undefined;
  // The held line is shown once the turn is over (`MemoryReview.turnEnded` flushes it).
  return { name: scenario.name, scenario, saved, savedTwice, ...log };
}

const models = [
  { provider: "claude", id: "claude-haiku-5-5" },
  { provider: "claude", id: "claude-opus-5-5" },
  { provider: "claude", id: "claude-sonnet-5-5" },
  { provider: "codex", id: "gpt-5.5" },
  { provider: "codex", id: "gpt-5.4-mini" },
];
const backgroundCases: any[] = [];
for (const [provider, id] of [
  ["claude", "claude-opus-5-5"],
  ["claude", "claude-haiku-5-5"],
  ["claude", "claude-sonnet-5-5"],
  ["claude", "claude-unknown"],
  ["codex", "gpt-5.5"],
  ["codex", "gpt-5.4-mini"],
  ["gemini", "x"],
]) {
  const input = { ...agent, provider, model: id };
  const listed = id === "claude-sonnet-5-5" ? models.filter((m) => m.id !== "claude-haiku-5-5") : models;
  backgroundCases.push({ agent: input, models: listed, result: backgroundModel(input, listed) });
}

const fixture = { model, scenarios: [] as any[], background: backgroundCases };
for (const scenario of scenarios) fixture.scenarios.push(await run(scenario));
writeFileSync(join(out, "skill_learning.json"), `${JSON.stringify(fixture, null, 2)}\n`);
console.log(
  `skill_learning.json: ${fixture.scenarios.length} scenarios; saved ${fixture.scenarios.map((s) => (s.saved ? 1 : 0)).join("")}; ${backgroundCases.length} background cases`,
);
