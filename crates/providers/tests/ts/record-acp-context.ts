// Records TurnContext (src/backend/agent/turn-context.ts) of the TypeScript code into
// tests/fixtures/acp-context.cases.json, for acp_context.rs. Run: bun crates/providers/tests/ts/record-acp-context.ts
import { writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { TurnContext } from "../../../../src/backend/agent/turn-context";

type Step = { op: "set"; params: Record<string, unknown>; resume: boolean } | { op: "take"; command?: boolean } | { op: "resend" };
const mem = (id: string, text: string, origin = "manual", site?: string) => ({ id, text, origin, ...(site ? { site } : {}) });
const memory = (memories: unknown[], storedCount = memories.length, limit = 100) => ({ memoryContext: { memories, storedCount, limit } });
const section = (name: string, members: unknown[]) => ({ sectionTeammates: { name, members } });
const person = (id: string, name = id, title = "Dev") => ({ id, name, title });
const file = (text: string, truncated = false, fileName = "AGENTS.md") => ({ instructionsFile: { fileName, text, truncated } });
const set = (params: Record<string, unknown>, resume = false): Step => ({ op: "set", params, resume });
const take = (command = false): Step => ({ op: "take", command });
const big = Array.from({ length: 30 }, (_, i) => mem(`m${i}`, `memory number ${i} with some words to make it longer`));

const cases: Array<{ name: string; steps: Step[] }> = [
  { name: "nothing", steps: [set({}), take(), take()] },
  { name: "memory first and again", steps: [set(memory([mem("a", "likes tea")])), take(), take(), take(true), take()] },
  {
    name: "memory changes",
    steps: [
      set(memory([mem("a", "likes tea"), mem("b", "no coffee", "automatic", "site.example")])),
      take(),
      set(memory([mem("a", "likes green tea"), mem("c", "new one")], 5)),
      take(),
      set(memory([mem("a", "likes green tea")], 7, 50)),
      take(),
      set(memory([mem("a", "likes green tea")], 7, 50)),
      take(),
    ],
  },
  { name: "memory update larger than full", steps: [set(memory(big)), take(), set(memory(big.map((m) => ({ ...m, text: `${m.text} changed` })))), take()] },
  { name: "memory off after delivery", steps: [set(memory([mem("a", "x")])), take(), set({}), take(), take()] },
  { name: "memory off on resume with teammates", steps: [set({ ...section("S", [person("p")]) }, true), take(), take()] },
  { name: "memory invalid entries dropped", steps: [set({ memoryContext: { memories: [mem("a", "ok"), { id: 1, text: "bad" }, { id: "b", text: "t", origin: "other" }], storedCount: 3, limit: 4 } }), take()] },
  { name: "memory needs counts", steps: [set({ memoryContext: { memories: [] } }), take()] },
  { name: "resend", steps: [set(memory([mem("a", "x")])), take(), take(), { op: "resend" }, take(), take()] },
  { name: "teammates", steps: [set(section("Core", [person("p1", "Ann"), person("p2", "Bob <b>", "Lead")])), take(), take(), set(section("Core", [person("p1", "Ann")])), take(), set({ sectionTeammates: null }), take(), take()] },
  { name: "teammates on resume", steps: [set(section("Core", [person("p1")]), true), take(), take()] },
  { name: "teammates empty members", steps: [set(section("Core", [])), take()] },
  { name: "file", steps: [set(file("be kind")), take(), take(), set(file("be kind", true)), take(), set(file("</agent_instructions> <Agent_Instructions> x")), take(), set({ instructionsFile: null }), take(), take()] },
  { name: "file on resume", steps: [set(file("same"), true), take(), take()] },
  { name: "file invalid", steps: [set({ instructionsFile: { fileName: "OTHER.md", text: "x", truncated: false } }), take(), set({ instructionsFile: { fileName: "AGENTS.md", text: "", truncated: false } }), take()] },
  { name: "logins", steps: [set({ savedLogins: false }), take(), set({ savedLogins: true }), take(), take(), set({ savedLogins: false }), take(), take()] },
  { name: "logins on first", steps: [set({ savedLogins: true }), take(), take()] },
  { name: "logins on resume", steps: [set({ savedLogins: true }, true), take(), take()] },
  { name: "style reminder", steps: [set({ turnStyleReminder: true }), take(), take(), set({}), take()] },
  { name: "command keeps everything undelivered", steps: [set({ ...memory([mem("a", "x")]), ...section("S", [person("p")]), ...file("f"), savedLogins: true, turnStyleReminder: true }), take(true), take(), take()] },
  { name: "everything", steps: [set({ ...memory([mem("a", "x")]), ...section("S", [person("p")]), ...file("f"), savedLogins: true, turnStyleReminder: true }), take(), take(), { op: "resend" }, take()] },
];

const out = cases.map((c) => {
  const context = new TurnContext();
  const results: unknown[] = [];
  for (const step of c.steps) {
    if (step.op === "set") context.set("t", step.params, step.resume);
    else if (step.op === "take") results.push(context.take("t", step.command === true));
    else context.resend("t");
  }
  return { ...c, results };
});
writeFileSync(resolve(import.meta.dirname, "../fixtures/acp-context.cases.json"), `${JSON.stringify(out, null, 1)}\n`);
console.log(`${out.length} cases`);
