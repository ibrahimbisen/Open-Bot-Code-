// biome-ignore-all lint: fixture recorder script, run by hand; it feeds loose JSON to the code under test.
// Records tests/fixtures/skill_suggestion.json (GAPS2): the REAL `MemoryReview.saveSuggestion` of the Electron app
// (`src/backend/agent/memory-review.ts`) behind `AgentService.saveSkillSuggestion`, on fakes of its options, and the
// REAL decoder `parseSaveSkillSuggestion`. The fakes list no model, so the recorded results are the ones before the
// model call: unknown message, not a suggestion, already saved, no model (false). The Rust test replays them.
// Run from the repo root:  $OBC/tools/heavy.sh node_modules/.bin/tsx crates/agent-host/tools/record-skill-suggestion.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..", "..");
const out = join(here, "..", "tests", "fixtures");
mkdirSync(out, { recursive: true });

const { Effect } = await import("effect");
const { MemoryReview } = await import(join(root, "src/backend/agent/memory-review.ts"));
const { parseSaveSkillSuggestion } = await import(join(root, "packages/contracts/src/ipc-skills.ts"));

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
const suggestion = (id: string, name: string, itemType = "skill-suggestion:create") =>
  sys(id, itemType, "Save this as a skill?", { skillSuggestion: { name } });
const created = (id: string, name: string, skillId = "local-skill-aaaaaaaa-1234-1234-1234-123456789abc") =>
  sys(id, `skill-event:created:${skillId}:1`, name);
const revised = (id: string, name: string, skillId: string) => sys(id, `skill-event:revised:${skillId}:2`, name);

const scenarios = [
  {
    name: "an unknown message and plain messages",
    agents: ["a1"],
    messages: [user("u1", "hi"), sys("s1", "other", "note")],
    calls: ["nope", "u1", "s1"],
  },
  {
    name: "a suggestion without a model",
    agents: ["a1"],
    messages: [
      user("u1", "hi"),
      suggestion("q1", "Deploy"),
      suggestion("q2", "Update", `skill-suggestion:update:${SKILL}`),
    ],
    calls: ["q1", "q2"],
  },
  {
    name: "suggestions with a bad target or name",
    agents: ["a1"],
    messages: [
      suggestion("b1", "X", "skill-suggestion:update:not-a-skill"),
      suggestion("b2", "X", "skill-suggestion:other"),
      sys("b3", "skill-suggestion:create", "q"),
      sys("b4", "skill-suggestion:create", "q", { skillSuggestion: { name: "" } }),
      { ...suggestion("b5", "X"), author: "assistant" },
      { ...suggestion("b6", "X"), source: "agent" },
    ],
    calls: ["b1", "b2", "b3", "b4", "b5", "b6"],
  },
  {
    name: "a created skill after a create suggestion",
    agents: ["a1"],
    messages: [
      suggestion("q1", "Deploy"),
      user("u1", "yes"),
      created("e1", "Something else"),
      suggestion("q2", "Lint"),
      created("e2", "lint "),
      suggestion("q3", "Test"),
      user("u2", "no"),
      user("u3", "later"),
      created("e3", "Other name"),
      suggestion("q4", "Name"),
      created("e4", "  NAME"),
      suggestion("q5", "Nope"),
      user("u4", "a"),
      user("u5", "b"),
      created("e5", "Different"),
    ],
    calls: ["q1", "q2", "q3", "q4", "q5"],
  },
  {
    name: "a revised skill after an update suggestion",
    agents: ["a1"],
    messages: [
      suggestion("q1", "Deploy", `skill-suggestion:update:${SKILL}`),
      revised("e1", "Deploy", "local-skill-bbbbbbbb-1234-1234-1234-123456789abc"),
      suggestion("q2", "Deploy", `skill-suggestion:update:${SKILL}`),
      revised("e2", "Deploy", SKILL),
      suggestion("q3", "Deploy", `skill-suggestion:update:${SKILL}`),
      sys("e3", `skill-event:installed:${SKILL}:1`, "Deploy"),
    ],
    calls: ["q1", "q2", "q3"],
  },
  {
    name: "an agent that is not listed or a stopping service",
    agents: [],
    messages: [suggestion("q1", "Deploy"), created("e1", "Deploy")],
    calls: ["q1"],
  },
  {
    name: "a stopping service",
    agents: ["a1"],
    stopping: true,
    messages: [suggestion("q1", "Deploy"), created("e1", "Deploy"), suggestion("q2", "Other")],
    calls: ["q1", "q2"],
  },
];

const agent = {
  id: "a1",
  provider: "codex",
  model: "gpt-5",
  name: "Ada",
};

async function run(scenario: any) {
  const calls: any[] = [];
  const review = new MemoryReview({
    memories: {},
    profileClients: {},
    listAgents: () => scenario.agents.map((id: string) => ({ ...agent, id })),
    models: () => Effect.succeed([]),
    createProfileClient: () => {
      throw new Error("no client");
    },
    usageObserver: () => ({}),
    chat: () => scenario.messages,
    turnActive: () => false,
    appendSystemMessage: () => {},
    redact: (text: string) => text,
    stopping: () => scenario.stopping === true,
  });
  for (const messageId of scenario.calls) {
    // `AgentService.saveSkillSuggestion` checks the agent and `#stopping` first.
    const listed = scenario.agents.includes("a1");
    const result =
      !listed || scenario.stopping
        ? { saved: false }
        : { saved: await Effect.runPromise(review.saveSuggestion("a1", null, messageId)) };
    calls.push({ messageId, result });
  }
  return {
    name: scenario.name,
    agents: scenario.agents,
    stopping: scenario.stopping === true,
    messages: scenario.messages,
    calls,
  };
}

const decoders: any[] = [];
for (const input of [
  { agentId: "a", messageId: "m" },
  { agentId: "a", messageId: "m", extra: 1 },
  { agentId: "", messageId: "m" },
  { agentId: "a", messageId: "" },
  { agentId: "a".repeat(129), messageId: "m" },
  { agentId: "a", messageId: "m".repeat(129) },
  { agentId: "a" },
  { agentId: 5, messageId: "m" },
  ["a", "m"],
  "a",
  null,
]) {
  try {
    decoders.push({ input, result: parseSaveSkillSuggestion(input) });
  } catch (error) {
    decoders.push({ input, error: (error as Error).message });
  }
}

const fixture = { scenarios: [] as any[], decoders };
for (const scenario of scenarios) fixture.scenarios.push(await run(scenario));
writeFileSync(join(out, "skill_suggestion.json"), `${JSON.stringify(fixture, null, 2)}\n`);
console.log(
  `skill_suggestion.json: ${fixture.scenarios.length} scenarios, ${fixture.scenarios.reduce((n, s) => n + s.calls.length, 0)} calls, ${decoders.length} decoders`,
);
