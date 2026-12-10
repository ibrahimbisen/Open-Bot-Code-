// biome-ignore-all lint: recorder script, run by hand with bun; it feeds loose values to the code under test.
// Records the TS behavior of `acpRegistry` search, install, cancel and remove for the Rust parity tests of
// `crates/core/src/channels/acp_registry/` (CLIENT-B): the parsers of `acp-registry-boundary.ts`, the catalog decoder
// of `acp-registry-catalog.ts` (over a made-up `fetch`; the real registry is never read), and the real `AcpRegistry`
// over a temp folder with a made-up catalog, `prepare`, custom agent changes and runtime removal (no npm, uv or
// download runs).
// Run from the repo root:
//   $OBC/tools/heavy.sh bun crates/core/tests/ts/record-acp-registry.ts
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { parseRegistryId, parseRegistryInstall, parseRegistryQuery } from "@codebot/contracts/ipc";
import { Deferred, Effect } from "effect";
import { runCauseEffect } from "../../../../src/backend/effect-boundary";
import { AcpRegistry } from "../../../../src/main/acp-registry";
import { readAcpRegistry } from "../../../../src/main/acp-registry-catalog";
import { ProviderRuntimeFailure } from "../../../../src/main/provider-runtime-effects";

function outcome(run: () => unknown): unknown {
  try {
    return { ok: run() ?? null };
  } catch (error) {
    return { error: (error as Error).message };
  }
}

async function settle(run: () => Promise<unknown>): Promise<unknown> {
  try {
    return { ok: (await run()) ?? null };
  } catch (error) {
    return { error: (error as Error).message };
  }
}

// ---- parsers ---------------------------------------------------------------------------------------------------

const parsers = {
  id: [null, 3, "", "a", "A.b_c-1", "-a", "a".repeat(128), "a".repeat(129), "a b", "é"].map((input) => ({
    input,
    ...(outcome(() => parseRegistryId(input)) as object),
  })),
  query: [null, "", " Alpha ", "x".repeat(256), "x".repeat(257), 5].map((input) => ({
    input,
    ...(outcome(() => parseRegistryQuery(input)) as object),
  })),
  install: [
    null,
    {},
    { registryId: "alpha", customAgentId: "alpha" },
    { registryId: "alpha", customAgentId: "alpha", name: "Mine", distribution: "uvx" },
    { registryId: "alpha", customAgentId: "Alpha" },
    { registryId: "alpha", customAgentId: "alpha", name: " " },
    { registryId: "alpha", customAgentId: "alpha", name: "x".repeat(81) },
    { registryId: "alpha", customAgentId: "alpha", distribution: "pip" },
    { registryId: "-bad", customAgentId: "alpha" },
    { registryId: 3, customAgentId: 3 },
    { customAgentId: "alpha" },
  ].map((input) => ({ input, ...(outcome(() => parseRegistryInstall(input)) as object) })),
};

// ---- the catalog decoder (a made-up fetch) ---------------------------------------------------------------------

const TARGETS = [
  "darwin-aarch64",
  "darwin-x86_64",
  "linux-aarch64",
  "linux-x86_64",
  "windows-aarch64",
  "windows-x86_64",
];
const binaries = (cmd: string, env: Record<string, string> = {}) =>
  Object.fromEntries(TARGETS.map((target) => [target, { archive: `https://dl.example/${target}.tar.gz`, cmd, env }]));

const sha = "ab".repeat(32);
const catalogBodies: { name: string; body: string; url?: string; status?: number }[] = [
  {
    name: "valid entries, bad ones skipped, duplicates dropped",
    body: JSON.stringify({
      version: "1",
      agents: [
        {
          id: "alpha",
          name: "Alpha",
          version: "1.0.0",
          description: "d",
          distribution: { npx: { package: "alpha@1.0.0" } },
        },
        { id: "alpha", name: "Second alpha", version: "2", description: "d", distribution: {} },
        { id: "Bad", name: "x", version: "1", description: "d", distribution: {} },
        { id: "web", name: "W", version: "1", description: "d", website: "http://insecure", distribution: {} },
        { id: "web2", name: "W", version: "1", description: "d", website: "https://u:p@x", distribution: {} },
        {
          id: "lic",
          name: "L",
          version: "1",
          description: "d",
          license: "MIT",
          website: "https://ok.example/x",
          distribution: {},
        },
        { id: "npm-bad", name: "N", version: "1", description: "d", distribution: { npx: { package: "alpha" } } },
        {
          id: "npm-scoped",
          name: "N",
          version: "1",
          description: "d",
          distribution: { npx: { package: "@s/x@v1.2.3-rc.1+b", args: ["--acp"], env: { A_1: "v" } } },
        },
        { id: "uv-eq", name: "U", version: "1", description: "d", distribution: { uvx: { package: "tool==1.2.3" } } },
        { id: "uv-bad", name: "U", version: "1", description: "d", distribution: { uvx: { package: "tool>=1.2.3" } } },
        {
          id: "env-bad",
          name: "E",
          version: "1",
          description: "d",
          distribution: { npx: { package: "a@1.0.0", env: { "1X": "v" } } },
        },
        {
          id: "arg-bad",
          name: "A",
          version: "1",
          description: "d",
          distribution: { npx: { package: "a@1.0.0", args: ["a\nb"] } },
        },
        {
          id: "bin",
          name: "B",
          version: "1",
          description: "d",
          distribution: { binary: { "darwin-aarch64": { archive: "https://x/a.zip", cmd: "./a", sha256: sha } } },
        },
        {
          id: "bin-sha",
          name: "B",
          version: "1",
          description: "d",
          distribution: { binary: { "darwin-aarch64": { archive: "https://x/a.zip", cmd: "./a", sha256: "xyz" } } },
        },
        {
          id: "bin-http",
          name: "B",
          version: "1",
          description: "d",
          distribution: { binary: { "darwin-aarch64": { archive: "http://x/a.zip", cmd: "./a" } } },
        },
        {
          id: "extra",
          name: "X",
          version: "1",
          description: "d",
          extra: true,
          distribution: { npx: { package: "a@1.0.0", extra: 1 } },
        },
        "not an object",
        { id: "long", name: "x".repeat(161), version: "1", description: "d", distribution: {} },
      ],
    }),
  },
  { name: "not json", body: "{" },
  { name: "no agents", body: JSON.stringify({ version: "1" }) },
  { name: "too many agents", body: JSON.stringify({ agents: Array.from({ length: 1001 }, () => ({})) }) },
  { name: "not https in the end", body: JSON.stringify({ agents: [] }), url: "http://cdn.example/registry.json" },
  { name: "http error", body: "nope", status: 503 },
];
const realFetch = globalThis.fetch;
const catalogs = [];
for (const item of catalogBodies) {
  globalThis.fetch = (async () => {
    const response = new Response(item.body, { status: item.status ?? 200 });
    Object.defineProperty(response, "url", { value: item.url ?? "https://cdn.example/registry.json" });
    return response;
  }) as typeof fetch;
  catalogs.push({ ...item, ...((await settle(() => runCauseEffect(readAcpRegistry()))) as object) });
}
globalThis.fetch = (async () => {
  throw new Error("no network in the recorder");
}) as typeof fetch;

// ---- AcpRegistry -----------------------------------------------------------------------------------------------

const entries: any[] = [
  {
    id: "alpha",
    name: "Alpha Agent",
    version: "1.0.0",
    description: "Talks ACP",
    website: "https://alpha.example",
    license: "MIT",
    distribution: { npx: { package: "alpha@1.0.0", args: ["--acp"], env: { ALPHA_TOKEN: "tok-secret-1" } } },
  },
  {
    id: "beta",
    name: "  ",
    version: "2.1.0",
    description: "Beta tool",
    distribution: { binary: binaries("./beta", { BETA_KEY: "beta-key-value" }), uvx: { package: "beta@2.1.0" } },
  },
  {
    id: "gamma",
    name: "Gamma",
    version: "0.1.0",
    description: "Fails to install",
    distribution: { uvx: { package: "gamma==0.1.0", env: { GAMMA_SECRET: "gamma-secret-value", SHORT: "abc" } } },
  },
  {
    id: "delta",
    name: "Delta",
    version: "3.0.0",
    description: "Slow",
    distribution: { npx: { package: "delta@3.0.0" } },
  },
  {
    id: "omega",
    name: "Omega",
    version: "1.0.0",
    description: "Only for another computer",
    distribution: { binary: { "plan9-mips": { archive: "https://x/o.zip", cmd: "o" } } },
  },
];

const root = mkdtempSync(join(tmpdir(), "client-b-acp-"));
let calls: string[] = [];
let catalogFails = false;
let saveFailure: "before" | "after" | null = null;
let agents: any[] = [];
const slow = Deferred.makeUnsafe<void>();

const generations: string[] = [];
function normalize(value: unknown): any {
  if (typeof value === "string") {
    let text = value.replaceAll(root, "{root}");
    for (const match of text.match(/[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}/gu) ?? []) {
      if (!generations.includes(match)) generations.push(match);
      text = text.replaceAll(match, `{g${generations.indexOf(match) + 1}}`);
    }
    return text;
  }
  if (Array.isArray(value)) return value.map(normalize);
  if (value && typeof value === "object")
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, normalize(v)]));
  return value;
}

const fail = (message: string) => new ProviderRuntimeFailure({ cause: new Error(message) });
const result = () => ({ agents: agents.map((agent) => ({ ...agent })), restart: "not-running" });
const registry = new AcpRegistry({
  directory: root,
  catalog: () =>
    catalogFails ? Effect.fail(fail("The ACP registry is not available. Try again.")) : Effect.succeed(entries),
  prepare: ((entry: any, distribution: string, folder: string) =>
    Effect.gen(function* () {
      calls.push(normalize(`prepare ${entry.id} ${distribution} ${folder}`));
      if (entry.id === "gamma") return yield* fail("uv failed: token gamma-secret-value, short abc, uv-err");
      if (entry.id === "delta") yield* Deferred.await(slow);
      const target =
        distribution === "binary" ? entry.distribution.binary["darwin-aarch64"] : entry.distribution[distribution];
      mkdirSync(join(folder, "runtime"), { recursive: true });
      const command = join(folder, "runtime", entry.id);
      writeFileSync(command, "#!/bin/sh\n");
      return { command, args: [...(target.args ?? [])], env: { ...(target.env ?? {}) } };
    })) as any,
  customAgentChanges: {
    list: () => Effect.sync(() => agents.map((agent) => ({ ...agent }))),
    saveIfUnchanged: (input: any, expected: any) =>
      Effect.gen(function* () {
        calls.push(normalize(`save ${JSON.stringify(input)} expected=${expected ? expected.command : null}`));
        if (saveFailure === "before") {
          saveFailure = null;
          return yield* fail("The custom agent could not be saved.");
        }
        const current = agents.find((agent) => agent.id === input.id) ?? null;
        if (
          (current === null) !== (expected === null) ||
          (current &&
            (current.command !== expected.command || JSON.stringify(current.args) !== JSON.stringify(expected.args)))
        )
          return yield* fail("The custom agent changed during installation. Try again.");
        const next = {
          id: input.id,
          name: input.name,
          command: input.command,
          args: input.args,
          envNames: input.env.map((entry: any) => entry.name),
          usagePrompt: input.usagePrompt,
        };
        agents = current ? agents.map((agent) => (agent.id === input.id ? next : agent)) : [...agents, next];
        if (saveFailure === "after") {
          saveFailure = null;
          return yield* fail("The agent runtime did not restart.");
        }
        return result();
      }),
    remove: (id: string) =>
      Effect.sync(() => {
        calls.push(`remove ${id}`);
        agents = agents.filter((agent) => agent.id !== id);
        return result();
      }),
  } as any,
  withRuntimeRemoval: (ids, operation) =>
    Effect.gen(function* () {
      calls.push(`runtime removal ${JSON.stringify(ids)}`);
      yield* operation;
    }),
});

function records(): unknown {
  const file = join(root, "acp-registry", "installed.json");
  return existsSync(file) ? normalize(JSON.parse(readFileSync(file, "utf8"))) : null;
}
function versions(): unknown {
  const folder = join(root, "acp-registry", "versions");
  return existsSync(folder) ? normalize(readdirSync(folder).sort()) : [];
}

type Step = Record<string, any>;
const steps: Step[] = [
  { do: "search", query: "" },
  { do: "installed" },
  { do: "install", input: { registryId: "alpha", customAgentId: "alpha" } },
  { do: "search", query: " ALPHA " },
  { do: "search", query: "beta tool" },
  { do: "installed" },
  { do: "install", input: { registryId: "alpha", customAgentId: "alpha", name: "Ignored" } },
  { do: "install", input: { registryId: "beta", customAgentId: "beta-x", distribution: "uvx" } },
  { do: "install", input: { registryId: "beta", customAgentId: "beta-y", name: "Mine" } },
  { do: "install", input: { registryId: "omega", customAgentId: "omega" } },
  { do: "install", input: { registryId: "nope", customAgentId: "nope" } },
  { do: "install", input: { registryId: "alpha", customAgentId: "alpha", distribution: "binary" } },
  { do: "install", input: { registryId: "alpha", customAgentId: "codex" } },
  {
    do: "agent",
    agent: { id: "manual", name: "Manual", command: "/bin/manual", args: [], envNames: [], usagePrompt: null },
  },
  { do: "install", input: { registryId: "alpha", customAgentId: "manual" } },
  { do: "install", input: { registryId: "gamma", customAgentId: "gamma" } },
  { do: "status" },
  { do: "saveFailure", when: "before" },
  { do: "install", input: { registryId: "alpha", customAgentId: "alpha-2" } },
  { do: "saveFailure", when: "after" },
  { do: "install", input: { registryId: "alpha", customAgentId: "alpha-3" } },
  { do: "saveFailure", when: "after" },
  { do: "install", input: { registryId: "alpha", customAgentId: "alpha" } },
  { do: "status" },
  { do: "slowInstall", input: { registryId: "delta", customAgentId: "delta" } },
  { do: "status" },
  { do: "install", input: { registryId: "delta", customAgentId: "delta-2" } },
  { do: "remove", registryId: "delta" },
  { do: "cancel", registryId: "delta" },
  { do: "awaitSlow" },
  { do: "status" },
  { do: "cancel", registryId: "nothing" },
  { do: "remove", registryId: "alpha" },
  { do: "installed" },
  { do: "search", query: "alpha" },
  { do: "remove", registryId: "nothing" },
  { do: "catalogFails" },
  { do: "search", query: "" },
  { do: "install", input: { registryId: "alpha", customAgentId: "alpha-4" } },
  { do: "status" },
  { do: "badRecords" },
  { do: "installed" },
  { do: "search", query: "" },
];

let pending: Promise<unknown> | null = null;
const recorded: unknown[] = [];
for (const step of steps) {
  calls = [];
  let outcomeValue: unknown;
  switch (step.do) {
    case "search":
      outcomeValue = await settle(() => runCauseEffect(registry.search(step.query)));
      break;
    case "installed":
      outcomeValue = await settle(() => runCauseEffect(registry.listInstalled()));
      break;
    case "status":
      outcomeValue = await settle(() => runCauseEffect(registry.status()));
      break;
    case "install":
      outcomeValue = await settle(() => runCauseEffect(registry.install(step.input)));
      break;
    case "slowInstall":
      pending = settle(() => runCauseEffect(registry.install(step.input)));
      await new Promise((done) => setTimeout(done, 50));
      break;
    case "awaitSlow":
      outcomeValue = await pending;
      break;
    case "cancel":
      outcomeValue = await settle(() => runCauseEffect(registry.cancel(step.registryId)));
      break;
    case "remove":
      outcomeValue = await settle(() => runCauseEffect(registry.uninstall(step.registryId)));
      break;
    case "agent":
      agents.push(step.agent);
      break;
    case "saveFailure":
      saveFailure = step.when;
      break;
    case "catalogFails":
      catalogFails = true;
      break;
    case "badRecords":
      writeFileSync(join(root, "acp-registry", "installed.json"), JSON.stringify([{ registryId: "x" }]));
      break;
  }
  recorded.push({
    ...step,
    ...(outcomeValue === undefined ? {} : { result: normalize(outcomeValue) }),
    calls,
    records: records(),
    versions: versions(),
    agents: normalize(agents),
  });
}
await runCauseEffect(registry.close());
rmSync(root, { recursive: true, force: true });
globalThis.fetch = realFetch;

const file = resolve(import.meta.dir, "../fixtures/client-b-acp-registry.json");
writeFileSync(file, `${JSON.stringify({ parsers, catalogs, entries, steps: recorded }, null, 1)}\n`);
console.log(`recorded ${catalogs.length} catalogs, ${recorded.length} registry steps`);
process.exit(0);
