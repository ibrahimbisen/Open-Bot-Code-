// Records isAgentEvent / isTeamRealtimeEvent (and the reaction check) into crates/team/tests/fixtures/validators.json.
// Run: MAX=60 bun crates/team/tests/ts/record-validators.ts
import { join } from "node:path";
import { isAgentEvent } from "../../../../packages/contracts/src/ipc-agent-events";
import { isTeamRealtimeEvent } from "../../../../packages/contracts/src/ipc-team-host";
import { isMessageReaction } from "../../../../packages/contracts/src/ipc-conversation-messages";
import { record, save, type FnTable } from "./adapter-lib";
import { V } from "./validator-samples";

const show = (value: boolean) => JSON.stringify(value);
const table: FnTable = {
  toWire: (_s, v) => JSON.stringify(v),
  c: { req: {}, res: { isAgentEvent: (_s, v) => show(isAgentEvent(v)), isTeamRealtimeEvent: (_s, v) => show(isTeamRealtimeEvent(v)) } },
  w: { req: {}, res: {} },
};
const out = record(table, Number(process.env.MAX ?? 60), V);

// reactions: every code point (alone, with FE0F, with a skin tone), hand picked strings and random sequences
const accepted = (text: string) => isMessageReaction(text);
const ranges = (make: (cp: number) => string) => {
  const found: [number, number][] = [];
  for (let cp = 0; cp <= 0x2ffff; cp += 1) {
    if (cp >= 0xd800 && cp <= 0xdfff) continue;
    if (!accepted(make(cp))) continue;
    const last = found[found.length - 1];
    if (last && last[1] === cp - 1) last[1] = cp;
    else found.push([cp, cp]);
  }
  return found;
};
const single = ranges((cp) => String.fromCodePoint(cp));
const withSelector = ranges((cp) => `${String.fromCodePoint(cp)}️`);
const withTone = ranges((cp) => `${String.fromCodePoint(cp)}\u{1F3FD}`);
const withZwj = ranges((cp) => `${String.fromCodePoint(cp)}‍♀️`);
const picked = [
  "", " ", "a", "1", "#", "*", "0", "\u{1F44D}", "\u{1F44D} ", " \u{1F44D}", "\u{1F44D}\u{1F44D}", "\u{1F44D}\u{1F3FD}", "\u{1F44D}\u{1F3FF}", "\u{1F44D}\u{1F3FB}\u{1F3FB}", "❤", "❤️", "❤️‍\u{1F525}", "❤️‍\u{1FA79}",
  "☺", "☺️", "©", "©️", "™️", "1️⃣", "#️⃣", "*️⃣", "1⃣", "0️⃣️", "\u{1F1FA}\u{1F1F8}", "\u{1F1FA}", "\u{1F1FA}\u{1F1F8}\u{1F1EC}", "\u{1F1E6}\u{1F1E8}", "\u{1F1FD}\u{1F1FD}",
  "\u{1F3F3}️‍\u{1F308}", "\u{1F3F4}‍☠️", "\u{1F3F4}\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}", "\u{1F3F4}\u{E0067}\u{E0062}\u{E007F}", "\u{1F468}‍\u{1F469}‍\u{1F467}‍\u{1F466}", "\u{1F468}‍\u{1F469}", "\u{1F469}\u{1F3FD}‍\u{1F4BB}", "\u{1F9D1}‍\u{1F91D}‍\u{1F9D1}",
  "\u{1F9D1}\u{1F3FB}‍\u{1F91D}‍\u{1F9D1}\u{1F3FF}", "\u{1F441}️‍\u{1F5E8}️", "\u{1F468}‍⚕️", "\u{1F6B4}\u{1F3FD}‍♂️", "\u{1F3CB}️‍♀️", "✌\u{1F3FD}", "✌️", "☝\u{1F3FF}", "\u{1F600}️", "\u{1F600}‍", "‍\u{1F600}", "\u{1F600}‍\u{1F600}",
  "✅", "❌", "⭐", "⌚", "⏳", "☕", "♿", "\u{1F4AF}", "\u{1F680}", "\u{1FAE0}", "\u{1FAF6}\u{1F3FD}", "\u{1FAE8}", "\u{1F6DC}", "\u{1FAE9}", "\u{1FA8F}", "\u{1F426}‍⬛", "\u{1F426}‍\u{1F525}", "\u{1F34B}‍\u{1F7E9}", "\u{1F344}‍\u{1F7EB}",
  "\u{1F44D}\n", "\n\u{1F44D}", "\u{1F44D}\u0000", "️", "‍", "⃣", "\u{1F3FD}", "\u{E007F}", "\u{1F44D}︎", "❤︎", "\u{FF21}", "\u{1F1E6}\u{1F1E6}", "x\u{1F44D}", "\u{1F44D}x", "\uD83D", "\uDC4D", "\uD83D👍", "👍\uDC4D",
];
let seed = 12345;
const random = () => ((seed = (seed * 1103515245 + 12345) & 0x7fffffff) / 0x7fffffff);
const pool = [...picked.filter((text) => text && accepted(text)), "a", " ", "‍", "️", "\u{1F3FD}", "1", "#", "⃣", "\u{1F1FA}", "\u{1F1F8}", "♀", "♂", "\u{E0067}", "\u{E007F}"];
const random_cases: string[] = [];
for (let i = 0; i < Number(process.env.RANDOM ?? 4000); i += 1) {
  const count = 1 + Math.floor(random() * 4);
  random_cases.push(Array.from({ length: count }, () => pool[Math.floor(random() * pool.length)]).join(""));
}
// lone surrogates cannot be JSON text in Rust (serde_json rejects them): left out
const texts = [...picked, ...random_cases].filter((text) => text.isWellFormed());
const reactions = { single, withSelector, withTone, withZwj, texts, results: texts.map((text) => (accepted(text) ? 1 : 0)).join("") };
save(join(import.meta.dir, "..", "fixtures", "validators.json"), { samples: out.samples, cases: out.cases, reactions });
console.log("samples", out.samples.length, "cases", out.cases.length, "single ranges", single.length, "accepted random", reactions.results.split("1").length - 1);
for (const failed of out.failedBases.slice(0, 40)) console.log("BASE FAILS", failed);
