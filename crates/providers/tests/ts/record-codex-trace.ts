// Records wire traces and client events of the TypeScript CodexAppServerClient against the repo's
// fake Codex (scripts/dev-automation/bench-fake-codex.ts). Output goes to tests/fixtures as
// ts-<scenario>.jsonl (replay format of trace_replay.rs) and ts-<scenario>.events.json.
// Run: bun crates/providers/tests/ts/record-codex-trace.ts
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { Effect } from "effect";
import { writeFakeCodex } from "../../../../scripts/dev-automation/bench-fake-codex";
import { CodexAppServerClient } from "../../../../src/backend/app-server-client";
import { decodeRecordResponse } from "../../../../src/backend/protocol";

const here = import.meta.dirname;
const fixtures = resolve(here, "../fixtures");
const tee = join(here, "tee-cli.cjs");

type Json = Record<string, unknown>;

async function scenario(
  name: string,
  fake: { deltaMs: number; deltas: number },
  run: (c: Ctx) => Promise<void>,
): Promise<void> {
  const dir = mkdtempSync(join(tmpdir(), `rec-${name}-`));
  const fakeDir = join(dir, "fake");
  const codex = await writeFakeCodex(fakeDir, fake);
  copyFileSync(join(fakeDir, "codex"), join(fixtures, "fake-codex-ts.cjs"));
  const wire = join(dir, "wire.jsonl");
  writeFileSync(wire, "");
  const client = new CodexAppServerClient(tee, 10_000, {
    ...codex.environment,
    TEE_TARGET: join(fakeDir, "codex"),
    TEE_OUT: wire,
  });
  const events: Json[] = [];
  const waiters: Array<() => void> = [];
  const push = (event: Json) => {
    events.push(event);
    for (const w of waiters.splice(0)) w();
  };
  client.on("notification", (n) => push({ event: "notification", method: n.method, params: n.params }));
  client.on("request", (r) =>
    push({ event: "request", id: "<id>", method: r.method, params: r.params, aborted: r.signal?.aborted ?? false, _id: r.id }),
  );
  client.on("diagnostic", (message) => push({ event: "diagnostic", message }));
  client.once("exit", (error) =>
    push({
      event: "exit",
      message: error.message,
      detail: exitDetail(error),
    }),
  );
  const ctx: Ctx = {
    client,
    events,
    request: (method, params) => Effect.runPromise(client.request(method, params, decodeRecordResponse)),
    waitFor: async (test) => {
      const deadline = Date.now() + 15_000;
      for (;;) {
        const hit = events.find(test);
        if (hit) return hit;
        if (Date.now() > deadline) throw new Error(`${name}: timed out waiting for an event`);
        await new Promise<void>((done) => {
          waiters.push(done);
          setTimeout(done, 100);
        });
      }
    },
  };
  client.start();
  try {
    await run(ctx);
  } finally {
    await Effect.runPromise(client.stop()).catch(() => undefined);
    await new Promise((done) => setTimeout(done, 300));
  }
  const norm = (text: string) => text.replace(/p\d+-/g, "p0-");
  const trace = readFileSync(wire, "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => {
      const entry = JSON.parse(norm(line)) as { dir: string; msg: Json };
      const fromServerRequest = entry.dir === "out" && entry.msg.method === undefined && entry.msg.id !== undefined;
      if (fromServerRequest) {
        const reply = entry.msg;
        return { dir: "respond", result: reply.result ?? null, msg: reply };
      }
      return entry;
    });
  writeFileSync(join(fixtures, `ts-${name}.jsonl`), `${trace.map((t) => JSON.stringify(t)).join("\n")}\n`);
  const clean = events.map(({ _id: _ignored, ...rest }) => JSON.parse(norm(JSON.stringify(rest))));
  writeFileSync(join(fixtures, `ts-${name}.events.json`), `${JSON.stringify(clean, null, 1)}\n`);
  rmSync(dir, { recursive: true, force: true });
  console.log(`${name}: ${trace.length} wire lines, ${clean.length} events`);
}

// The detail is private; withDetail() appends it to the message.
function exitDetail(error: Error): string | null {
  const withDetail = (error as { withDetail?: (redact: (text: string) => string) => Error }).withDetail;
  const full = withDetail ? withDetail.call(error, (text) => text).message : error.message;
  return full.length > error.message.length ? full.slice(error.message.length + 1) : null;
}

interface Ctx {
  client: CodexAppServerClient;
  events: Json[];
  request: (method: string, params: unknown) => Promise<unknown>;
  waitFor: (test: (event: Json) => boolean) => Promise<Json>;
}

const completed = (event: Json) => event.event === "notification" && event.method === "turn/completed";

async function handshake(c: Ctx): Promise<void> {
  await c.request("initialize", {
    clientInfo: { name: "codebot", title: "CodeBot", version: "0.1.0" },
    capabilities: { experimentalApi: true },
  });
  c.client.notify("initialized");
}

mkdirSync(fixtures, { recursive: true });
void dirname;

await scenario("prompt", { deltaMs: 5, deltas: 3 }, async (c) => {
  await handshake(c);
  await c.request("account/read", { refreshToken: false });
  await c.request("model/list", { includeHidden: false });
  const started = (await c.request("thread/start", { cwd: "/w", model: "gpt-5.5" })) as { thread: { id: string } };
  const threadId = started.thread.id;
  await c.request("turn/start", { threadId, input: [{ type: "text", text: "run it [approval]" }] });
  const asked = await c.waitFor((e) => e.event === "request");
  c.client.respond(asked._id as string, { decision: "accept" });
  await c.waitFor(completed);
});

await scenario("interrupt", { deltaMs: 20, deltas: 200 }, async (c) => {
  await handshake(c);
  const started = (await c.request("thread/start", { cwd: "/w" })) as { thread: { id: string } };
  const threadId = started.thread.id;
  const turn = (await c.request("turn/start", { threadId, input: [{ type: "text", text: "go" }] })) as {
    turn: { id: string };
  };
  await c.waitFor((e) => e.event === "notification" && e.method === "item/agentMessage/delta");
  await c.request("turn/interrupt", { threadId, turnId: turn.turn.id });
  await c.waitFor(completed);
});

await scenario("resume", { deltaMs: 5, deltas: 2 }, async (c) => {
  await handshake(c);
  const started = (await c.request("thread/start", { cwd: "/w" })) as { thread: { id: string } };
  const threadId = started.thread.id;
  await Effect.runPromise(c.client.releaseThread(threadId, true));
  await c.request("thread/resume", { threadId, cwd: "/w", model: "gpt-5.5" });
  await c.request("thread/read", { threadId, includeTurns: false });
  await c.request("thread/turns/list", { threadId, limit: 10, sortDirection: "desc", itemsView: "notLoaded" });
  await c.request("turn/start", { threadId, input: [{ type: "text", text: "again" }] });
  await c.waitFor(completed);
});

await scenario("crash", { deltaMs: 5, deltas: 2 }, async (c) => {
  await handshake(c);
  const failed = c.request("debug/crash", {}).then(
    () => "ok",
    (error: Error) => String((error as { cause?: Error }).cause?.message ?? error.message),
  );
  await c.waitFor((e) => e.event === "exit");
  console.log("crash request rejected with:", await failed);
});
