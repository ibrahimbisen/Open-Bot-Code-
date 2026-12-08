// Records wire traces and facade events of the TypeScript ACP client (driver "acp", custom agent)
// against the repo's fake ACP agent scripts/provider-fakes/agents/devin-steer.ts.
// Output: tests/fixtures/ts-acp-<scenario>.jsonl (+ .events.json). Run: bun crates/providers/tests/ts/record-acp-trace.ts
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { runCauseEffect } from "../../../../src/backend/effect-boundary";
import { requireProviderDriver } from "../../../../src/backend/provider-drivers";
import { CustomAgentStore } from "../../../../src/main/custom-agent-store";
import { installFakeAgent, xorCipher } from "../../../../scripts/provider-fakes/host";

const here = import.meta.dirname;
const fixtures = resolve(here, "../fixtures");
const tee = join(here, "tee-cli.cjs");
type Json = Record<string, unknown>;

async function scenario(name: string, crashMethod: string | null, run: (c: Ctx) => Promise<void>): Promise<void> {
  const dir = mkdtempSync(join(tmpdir(), `rec-acp-${name}-`));
  const launcher = join(dir, "bin", "fake-acp-agent");
  await installFakeAgent(launcher, "devin-steer");
  const wire = join(dir, "wire.jsonl");
  writeFileSync(wire, "");
  const workspace = join(dir, "ws");
  mkdirSync(workspace);
  const store = new CustomAgentStore({ path: join(dir, "custom-agents.json"), cipher: xorCipher });
  await runCauseEffect(store.load());
  await runCauseEffect(
    store.save({
      id: "fake",
      name: "fake",
      command: tee,
      args: [],
      env: [
        { name: "TEE_COMMAND", value: JSON.stringify([launcher]) },
        { name: "TEE_OUT", value: wire },
        ...(crashMethod ? [{ name: "TEE_CRASH_METHOD", value: crashMethod }] : []),
        { name: "FAKE_LOG", value: join(dir, "fake.jsonl") },
      ],
      usagePrompt: null,
    }),
  );
  const driver = requireProviderDriver("acp");
  const context = { apiKey: () => null, customProviders: () => [], mcpServers: () => [], customAgents: () => store.configs() };
  const cli = await runCauseEffect(driver.resolveCli());
  const client = driver.createClient(cli, 20_000, context, undefined);
  const events: Json[] = [];
  const waiters: Array<() => void> = [];
  const push = (event: Json) => {
    events.push(event);
    for (const w of waiters.splice(0)) w();
  };
  client.on("notification", (n) => push({ event: "notification", method: n.method, params: n.params }));
  client.on("request", (r) => push({ event: "request", id: "<id>", method: r.method, params: r.params, _id: r.id }));
  client.on("diagnostic", (message) => push({ event: "diagnostic", message }));
  client.once("exit", (error) => push({ event: "exit", message: error.message }));
  const ctx: Ctx = {
    client,
    workspace,
    events,
    request: (method, params) => runCauseEffect(client.request(method, params, (v) => v)),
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
    await runCauseEffect(client.stop()).catch(() => undefined);
    await new Promise((done) => setTimeout(done, 300));
  }
  const norm = (text: string) => text.replaceAll(workspace, "/w").replace(/devin-\d+-/g, "devin-0-").replace(/fake:[0-9a-f]{12}:/g, "fake:F:");
  const trace = readFileSync(wire, "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(norm(line)) as { dir: string; msg: Json })
    .map((entry) =>
      entry.dir === "out" && entry.msg.method === undefined && entry.msg.id !== undefined
        ? { dir: "respond", result: entry.msg.result ?? null, msg: entry.msg }
        : entry,
    );
  writeFileSync(join(fixtures, `ts-acp-${name}.jsonl`), `${trace.map((t) => JSON.stringify(t)).join("\n")}\n`);
  const clean = events.map(({ _id: _x, ...rest }) => JSON.parse(norm(JSON.stringify(rest))));
  writeFileSync(join(fixtures, `ts-acp-${name}.events.json`), `${JSON.stringify(clean, null, 1)}\n`);
  rmSync(dir, { recursive: true, force: true });
  console.log(`${name}: ${trace.length} wire lines, ${clean.length} events`);
}

interface Ctx {
  client: ReturnType<ReturnType<typeof requireProviderDriver>["createClient"]>;
  workspace: string;
  events: Json[];
  request: (method: string, params: unknown) => Promise<unknown>;
  waitFor: (test: (event: Json) => boolean) => Promise<Json>;
}

const completed = (event: Json) => event.event === "notification" && event.method === "turn/completed";
const MODEL = "fake/default";

async function begin(c: Ctx): Promise<string> {
  await c.request("initialize", { clientInfo: { name: "codebot", title: "CodeBot", version: "0.1.0" } });
  await c.request("account/read", { refreshToken: false });
  await c.request("model/list", { includeHidden: false });
  const started = (await c.request("thread/start", { model: MODEL, cwd: c.workspace, runtimeWorkspaceRoots: [c.workspace] })) as {
    thread: { id: string };
  };
  return started.thread.id;
}
const prompt = (c: Ctx, threadId: string, text: string) =>
  c.request("turn/start", { threadId, model: MODEL, input: [{ type: "text", text, text_elements: [] }] });

mkdirSync(fixtures, { recursive: true });

await scenario("prompt", null, async (c) => {
  const threadId = await begin(c);
  await prompt(c, threadId, "hi");
  await c.waitFor(completed);
  await prompt(c, threadId, "ask");
  const asked = await c.waitFor((e) => e.event === "request");
  c.client.respond(asked._id as string, { decision: "accept" });
  await c.waitFor((e) => completed(e) && events(c).filter(completed).length >= 0 && c.events.filter(completed).length === 2);
});
function events(c: Ctx): Json[] {
  return c.events;
}

await scenario("interrupt", null, async (c) => {
  const threadId = await begin(c);
  const turn = (await prompt(c, threadId, "work")) as { turn?: { id?: string } };
  await c.waitFor((e) => e.event === "notification" && e.method === "item/started");
  await c.request("turn/interrupt", { threadId, turnId: turn.turn?.id });
  await c.waitFor(completed);
});

await scenario("resume", null, async (c) => {
  const threadId = await begin(c);
  await c.request("thread/resume", { threadId, model: MODEL, cwd: c.workspace, runtimeWorkspaceRoots: [c.workspace] });
  await prompt(c, threadId, "hi");
  await c.waitFor(completed);
});

await scenario("crash", "session/prompt", async (c) => {
  const threadId = await begin(c);
  const failed = prompt(c, threadId, "hi").then(
    () => "ok",
    (error: Error) => error.message,
  );
  await c.waitFor((e) => e.event === "exit");
  console.log("crash prompt rejected with:", await failed);
});
