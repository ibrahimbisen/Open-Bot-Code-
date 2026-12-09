// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/memory-review.json from the real memoryReviewPrompt / acceptedSuggestion / chatTranscript /
// workSteps. The first 6 prompts keep their full text, all keep length + sha256. Run from the repo root:
//   bun crates/runtime/tools/record-memory-review.ts
import { createHash } from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { acceptedSuggestion, memoryReviewPrompt } from "../../../src/backend/agent/memory-review-prompt";
import { chatTranscript } from "../../../src/backend/agent/side-question";
import { workSteps } from "../../../src/backend/agent/skill-suggestion";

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
const sha = (s: string) => createHash("sha256").update(s).digest("hex");

const wordsPool = ["prefers", "short", "answers", "deploy", "cloudflare", "worker", "Kubernetes", "日本語", "über", "project", "x", "id", "ok", "the", "naïve", "ΣΊΣΥΦΟΣ", "release", "notes", "2026", "café", "emoji\u{1F600}", "<tag>", "a<b"];
const sentence = (r: () => number, n: number) => Array.from({ length: n }, () => pick(r, wordsPool)).join(" ");
const UUID = "0123abcd-4567-89ab-cdef-0123456789ab".padEnd(36, "0").slice(0, 36);

function memory(r: () => number, i: number) {
  const m: any = { id: `mem-${i}`, text: sentence(r, 1 + Math.floor(r() * 12)), origin: pick(r, ["agent", "manual", "review"]), updatedAt: `2026-0${1 + Math.floor(r() * 9)}-1${Math.floor(r() * 9)}T10:00:00.000Z` };
  if (r() < 0.25) m.site = pick(r, ["x.com", "example.org"]);
  return { memory: m, inclusion: pick(r, ["essential", "searchable", "searchable"]), userControlled: r() < 0.2 };
}
function message(r: () => number, i: number) {
  const m: any = { id: `m${i}`, author: pick(r, ["user", "assistant", "agent", "system", "user"]), text: r() < 0.08 ? "" : sentence(r, 1 + Math.floor(r() * 30)) };
  if (r() < 0.2) m.itemType = pick(r, ["commentary", "question_prompt", "agent_attachment", "agent_welcome", "channel_resume", "visual-reply:200", "plan", "subagents", "routine_quiet_answer", "text"]);
  if (m.author === "user" && r() < 0.3) m.senderMember = { name: pick(r, ["Ann", "Bo"]) };
  if (m.author !== "user" && r() < 0.3) m.senderAgentId = "other";
  if (r() < 0.4) {
    m.trace = { steps: Array.from({ length: Math.floor(r() * 8) }, (_, k) => {
      const s: any = { id: `s${k}`, kind: pick(r, ["tool", "tool", "thinking"]) };
      if (r() < 0.5) s.command = pick(r, ["ls -la", "  git status  ", "", "x".repeat(400)]);
      if (r() < 0.7) s.text = pick(r, ["Ran tool", "  ", "y".repeat(350), "日本語"]);
      if (r() < 0.3) s.failed = true;
      if (r() < 0.2) s.error = pick(r, ["boom", "e".repeat(500), ""]);
      return s;
    }) };
  }
  return m;
}
function browsing(r: () => number) {
  return Array.from({ length: Math.floor(r() * 4) }, () => {
    const at = Date.UTC(2026, Math.floor(r() * 12), 1 + Math.floor(r() * 28), Math.floor(r() * 24), Math.floor(r() * 60), 30, 123);
    const base: any = { at, host: pick(r, ["x.com", "a.example.org"]), path: pick(r, ["/", "/home?q=1", "/a/b"]) };
    return r() < 0.5 ? { ...base, kind: "page", ...(r() < 0.7 ? { title: pick(r, ["Home", "日本"]) } : {}) } : { ...base, kind: "click", ...(r() < 0.6 ? { name: pick(r, ["Save", "Open menu"]) } : {}), ...(r() < 0.6 ? { role: pick(r, ["button", "link"]) } : {}) };
  });
}

const prompts: any[] = [];
for (let seed = 1; seed <= 55; seed++) {
  const r = rng(seed * 19);
  const agent = { name: pick(r, ["Ada", "Bo <b>", "日本"]), title: pick(r, ["", "  ", "Researcher"]), description: pick(r, ["", "Does things", "  "]) };
  const memories = Array.from({ length: Math.floor(r() * 25) }, (_, i) => memory(r, i));
  const base = { epoch: 1, limit: pick(r, [50, 100]), essentialBytes: Math.floor(r() * 9000), memories };
  const messages = Array.from({ length: Math.floor(r() * 30) }, (_, i) => message(r, i));
  if (r() < 0.05) for (let i = 0; i < 20; i++) messages.push({ id: `big${i}`, author: "user", text: "z".repeat(3000) });
  let skillInput: any = undefined;
  if (r() < 0.5) {
    skillInput = {
      skills: Array.from({ length: Math.floor(r() * 5) }, (_, i) => ({ skillId: r() < 0.6 ? `local-skill-${UUID}` : `other-${i}`, name: pick(r, ["Deploys", " Padded ", "Cloudflare Worker deploys"]), ...(r() < 0.7 ? { description: pick(r, ["d", "x".repeat(1500), ""]) } : {}) })),
      earlierSuggestions: Array.from({ length: Math.floor(r() * 8) }, (_, i) => `q${i}`),
      automatic: r() < 0.5,
      canCreate: r() < 0.5,
    };
  }
  const steps = browsing(r);
  const prompt = memoryReviewPrompt(agent as never, base as never, messages as never, skillInput, steps as never);
  prompts.push({ agent, base, messages, skillInput: skillInput ?? null, browsing: steps, len: prompt.length, sha: sha(prompt), ...(prompts.length < 6 ? { prompt } : {}) });
}

const accepted: any[] = [];
for (let seed = 1; seed <= 200; seed++) {
  const r = rng(seed * 23);
  const skills = Array.from({ length: Math.floor(r() * 4) }, (_, i) => ({ skillId: r() < 0.6 ? `local-skill-${UUID.slice(0, 35)}${i}` : `x-${i}`, name: pick(r, ["Deploys", "  deploys ", "Other", "ÄÖ", "ß"]) }));
  const suggestion = pick(r, [null, undefined, { action: "update", skillId: skills[0]?.skillId ?? "none", signal: "technique", name: "n", message: "m" }, { action: "update", signal: "technique", name: "n", message: "m" }, { action: "create", signal: "correction", name: pick(r, ["deploys", "DEPLOYS", "new one", "äö", "SS"]), message: "m" }]);
  accepted.push({ suggestion: suggestion ?? null, skills, canCreate: r() < 0.5, result: acceptedSuggestion(suggestion as never, skills as never, r() < 2 && accepted.length >= 0 ? true : false) });
}
// recompute with the recorded canCreate
for (const c of accepted) c.result = acceptedSuggestion(c.suggestion ?? undefined, c.skills, c.canCreate);

const transcripts: any[] = [];

for (let seed = 1; seed <= 45; seed++) {
  const r = rng(seed * 29);
  const messages = Array.from({ length: Math.floor(r() * 40) }, (_, i) => message(r, i));
  if (r() < 0.15) for (let i = 0; i < 90; i++) messages.push({ id: `t${i}`, author: "assistant", text: "w", trace: { steps: [{ id: "s", kind: "tool", text: `step ${i}`, ...(i % 7 === 0 ? { failed: true, error: "bad" } : {}) }] } } as never);
  transcripts.push({ agentName: "Ada", messages, budget: pick(r, [undefined, 200, 1000]), result: chatTranscript({ name: "Ada" } as never, messages as never, pick(r, [undefined]) ) });
}
// transcripts with an explicit budget need the same budget in the call
for (const t of transcripts) { t.result = t.budget === undefined ? chatTranscript({ name: "Ada" } as never, t.messages) : chatTranscript({ name: "Ada" } as never, t.messages, t.budget); t.steps = workSteps(t.messages); }

writeFileSync(join(out, "memory-review.json"), `${JSON.stringify({ prompts, accepted, transcripts })}\n`);
console.log(JSON.stringify({ prompts: prompts.length, accepted: accepted.length, nonNull: accepted.filter((a) => a.result).length, transcripts: transcripts.length }));
