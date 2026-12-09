// Reference run of the REAL TS describeChallenge / httpSignInChallenge over a case matrix.
// Usage (repo root): bun run --tsconfig-override crates/browser/tools/tsconfig.json crates/browser/tools/ts-challenge.ts crates/browser/tests/golden/challenge-describe.ts.json
import { writeFileSync } from "node:fs";
import { type DetectedChallenge, describeChallenge, httpSignInChallenge } from "../../../src/backend/browser-challenge";

const outFile = process.argv[2] as string;
const kinds = ["non-interactive", "interactive", "block"] as const;
const boxes = [null, { x: 40, y: 120 }];
const detections: (DetectedChallenge | null)[] = [null];
for (const kind of kinds)
  for (const checkbox of boxes)
    for (const puzzle of [false, true])
      detections.push({ vendor: kind === "block" ? "generic" : "turnstile", kind, signal: "s", checkbox, puzzle });
const cases: unknown[] = [];
for (const detected of detections)
  for (const cleared of [null, "cloudflare"])
    for (const checking of [false, true])
      for (const click of [null, { x: 12, y: 34 }])
        for (const afterTakeover of [false, true]) {
          const out = describeChallenge(detected, cleared, 4200, checking, click, afterTakeover) ?? null;
          cases.push({ detected, cleared, checking, click, afterTakeover, waitedMs: 4200, out });
        }
writeFileSync(outFile, JSON.stringify({ cases, httpSignIn: httpSignInChallenge() }, null, 1));
console.log(cases.length);
