// Records acpSessionSteers / steerAcpSession of the TypeScript code (with a stub ACP connection) into
// tests/fixtures/acp-steering.cases.json, for acp_steering.rs. Run: bun crates/providers/tests/ts/record-acp-steering.ts
import { writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { Effect } from "effect";
import { acpSessionSteers, steerAcpSession } from "../../../../src/backend/acp-session-steering";

const inits = [{}, { _meta: null }, { _meta: { steering: { supported: true } } }, { _meta: { steering: { supported: "yes" } } }, { _meta: { steering: true } }, { _meta: {} }, { _meta: { steering: { supported: false } } }];
const answers = [{}, { outcome: "promptRequired" }, { outcome: "steered" }, { outcome: 5 }, null, { outcome: "promptRequired", extra: 1 }];
const blocks = [{ type: "text", text: "go left" }];
const steps: unknown[] = [];
for (const answer of answers) {
  const calls: unknown[] = [];
  const connection = { extMethod: async (method: string, params: unknown) => { calls.push({ method, params }); return answer; } };
  const failure = await Effect.runPromise(
    steerAcpSession(connection as never, { sessionId: "s1", blocks: blocks as never }).pipe(
      Effect.as(null),
      Effect.catch((error: { cause?: { message?: string } }) => Effect.succeed(error.cause?.message ?? "unknown")),
    ),
  );
  steps.push({ answer, calls, ok: failure === null, error: failure });
}
const out = { steers: inits.map((init) => ({ init, steers: acpSessionSteers(init as never) })), blocks, steps };
writeFileSync(resolve(import.meta.dirname, "../fixtures/acp-steering.cases.json"), `${JSON.stringify(out, null, 1)}\n`);
console.log("steps", steps.length);
