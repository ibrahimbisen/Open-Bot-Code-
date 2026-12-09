// biome-ignore-all lint: fixture recorder script, run by hand with bun; it feeds loose JSON to the code under test.
// Records tests/fixtures/conversation-order.json from the real sortConversationMessages (packages/contracts).
// Run from the repo root:  bun crates/runtime/tools/record-conversation-order.ts
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { sortConversationMessages } from "../../../packages/contracts/src/conversation-order";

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

const cases: any[] = [];
for (let seed = 1; seed <= 260; seed++) {
  const r = rng(seed * 29);
  const size = pick(r, [0, 1, 2, 3, 5, 8, 12, 20, 40, 63, 64, 65, 90]);
  const turns = ["t1", "t2", "t3", "t4"];
  const messages = Array.from({ length: size }, (_, i) => {
    const m: any = { id: `m${i}`, author: pick(r, ["user", "assistant", "system", "assistant"]) };
    if (r() < 0.7) m.turnId = pick(r, turns);
    const k = r();
    // times cluster on a few instants so ties and steering happen
    m.createdAt = k < 0.03 ? "not a date" : new Date(Date.UTC(2026, 0, 1, 0, 0, Math.floor(r() * pick(r, [4, 12, 60])))).toISOString();
    if (r() < 0.25) m.itemType = pick(r, ["commentary", "plan", "other"]);
    if (r() < 0.12) m.exchange = { direction: pick(r, ["incoming", "outgoing"]) };
    if (r() < 0.08) m.questionPrompt = { q: 1 };
    if (r() < 0.1) m.steered = true;
    return m;
  });
  const input = JSON.parse(JSON.stringify(messages));
  const sorted = sortConversationMessages(messages).map((m) => m.id);
  cases.push({ messages: input, sorted });
}
writeFileSync(join(out, "conversation-order.json"), `${JSON.stringify(cases)}\n`);
const moved = cases.filter((c) => c.sorted.some((id: string, i: number) => id !== c.messages[i]?.id)).length;
console.log(JSON.stringify({ cases: cases.length, reordered: moved }));
