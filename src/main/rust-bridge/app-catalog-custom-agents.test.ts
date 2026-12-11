// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: test doubles and parsed fixtures: the stubs hold only the members the test reads.
// biome-ignore-all lint/plugin: test doubles carry generic JSON payloads.
// @vitest-environment node
// Recorded fixtures of the custom agent app channels for the Rust port (crates/app-catalog, `custom_agents`).
//
// The scenario runs the real `customAgentIpcHandlers` (through the trusted IPC layer, as Electron registers them) on
// the real `createCustomAgentChanges` and `CustomAgentStore` (with the cipher of `codebot_services::FakeCipher`) in a
// temporary folder, a fake agent service and fake remote servers. The checks start real fake agents: the shell
// scripts of `AGENTS`, written to the folder. A command name is looked up in the folder only, and the agents start
// with `PATH=/usr/bin:/bin`. The Rust replay (`cargo test -p codebot-app-catalog --test custom_agents_parity`) must
// give the same results, errors with their references, agent service calls and store file. Paths in the folder are
// written as `<dir>`.
//
// This test re-runs the scenario and checks it against the fixture file.
// Regenerate the fixture: CUSTOM_AGENTS_WRITE_FIXTURES=1 bunx vitest run src/main/rust-bridge/app-catalog-custom-agents.test.ts
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { IPC_ENDPOINTS } from "@codebot/contracts/ipc";
import { sourceText } from "@codebot/i18n/source";
import { Effect } from "effect";
import { describe, expect, it, vi } from "vitest";
import { checkAcpAgent } from "../../backend/acp-agent-check";
import { resolveAgentCommand } from "../../backend/acp-agent-command";
import type { AgentLifecycleFailed } from "../../backend/agent-service";
import { runCauseEffect } from "../../backend/effect-boundary";
import { createCustomAgentChanges } from "../custom-agent-changes";
import { CustomAgentStore } from "../custom-agent-store";
import { customAgentIpcHandlers } from "../ipc/custom-agent-handlers";
import { RemoteProtocolError } from "../remote-server-errors";
import { RemoteWorkflowError } from "../remote-service-effects";

const { registrations } = vi.hoisted(() => ({
  registrations: new Map<string, (event: unknown, payload?: unknown) => unknown>(),
}));

vi.mock("electron", () => ({
  ipcMain: {
    handle(channel: string, listener: (event: unknown, payload?: unknown) => unknown) {
      registrations.set(channel, listener);
    },
  },
}));

// The agents start with this `PATH`, not with the login shell's.
vi.mock("../../backend/cli", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../backend/cli")>();
  return { ...actual, agentLaunchPath: () => Effect.succeed("/usr/bin:/bin") };
});

const LAUNCH_PATH = "/usr/bin:/bin";
const fixtureDir = resolve(dirname(fileURLToPath(import.meta.url)), "../../../crates/app-catalog/tests/fixtures");
const fixtureFile = join(fixtureDir, "custom-agents.json");
const MAIN_FRAME = { url: "codebot-app://app/index.html" };
const STORE_FILE = "custom-agents.json";

type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
type Outcome = { result: Json } | { error: { message: string; reference: string | null } };

interface Step {
  /** A channel, or `check` for a direct `checkAcpAgent(target)` call. */
  method: string;
  params: Json;
  outcome: Outcome;
}

interface Fixture {
  format: 1;
  /** The fake agents: file name to shell script. */
  agents: Record<string, string>;
  launchPath: string;
  steps: Step[];
  /** The agent service calls, in order. */
  service: string[];
  /** The remote server requests: `<server> <path> <body>`, in order. */
  remote: string[];
  /** The store file at the end (`null`: no file). */
  file: string | null;
}

/** Reads one JSON-RPC line and answers by its method. `$id` is the request id. */
const ANSWER_LOOP = (cases: string) => `#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s\\n' "$line" | sed -n 's/.*"id":\\([0-9][0-9]*\\).*/\\1/p')
  case "$line" in
${cases}
  esac
done
`;

const INITIALIZE_OK = `    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"agentInfo":{"name":"fake-agent","title":"Fake Agent","version":"%s"},"agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":true,"audio":false,"_meta":{"x":1}},"mcpCapabilities":{"http":true,"sse":null},"sessionCapabilities":{"list":{}}},"authMethods":[]}}\\n' "$id" "\${AGENT_VERSION:-1.0.0}"
      ;;`;

const AGENTS: Record<string, string> = {
  "agent-ok": ANSWER_LOOP(`${INITIALIZE_OK}
    *'"method":"session/new"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"s-1","models":{"currentModelId":"m-1","availableModels":[{"modelId":"m-1","name":"Model One"},{"modelId":"m-2","name":"  "},{"modelId":"m-3","name":"Model One"},{"modelId":"m-4","name":" Model Four "}]}}}\\n' "$id"
      ;;`),
  "agent-version-2": ANSWER_LOOP(`    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":2,"agentCapabilities":{}}}\\n' "$id"
      ;;`),
  "agent-exits": `#!/bin/sh
echo "starting" >&2
echo "fatal: token $AGENT_TOKEN was refused" >&2
exit 3
`,
  "agent-error": ANSWER_LOOP(`    *'"method":"initialize"'*)
      echo "error: not signed in, key $AGENT_TOKEN" >&2
      sleep 0.3
      printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32603,"message":"Internal error"}}\\n' "$id"
      ;;`),
  "agent-noisy": `#!/bin/sh
echo "hello from the agent"
${ANSWER_LOOP(`    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1.0,"agentCapabilities":null}}\\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32601,"message":"Method not found"}}\\n' "$id"
      ;;`).replace("#!/bin/sh\n", "")}`,
  "agent-silent": `#!/bin/sh
while IFS= read -r line; do :; done
`,
};

const sealed = (value: string) => Buffer.concat([Buffer.from("enc:"), Buffer.from(value).reverse()]);
const fakeCipher = {
  canPersist: () => true,
  encrypt: sealed,
  decrypt: (value: Buffer) => {
    if (!value.subarray(0, 4).equals(Buffer.from("enc:"))) throw new Error("Cannot decrypt.");
    return Buffer.from(value.subarray(4)).reverse().toString();
  },
};

function referenceOf(error: unknown): string | null {
  const name = error instanceof Error ? error.name : "";
  return /^Error\[ref:(.+)\]$/u.exec(name)?.[1] ?? null;
}

/** The value as JSON, with the folder written as `<dir>`. */
function plain(value: unknown, folder: string): Json {
  if (value === undefined) return null;
  return JSON.parse(JSON.stringify(value).split(folder).join("<dir>")) as Json;
}

/** The value with `<dir>` written as the folder. */
function inFolder(value: Json, folder: string): Json {
  return JSON.parse(JSON.stringify(value).split("<dir>").join(folder)) as Json;
}

/** The answers of the remote server with the custom agents (`agents-server`), by route. */
const remoteAnswers: Record<string, unknown> = {
  "/v1/admin/custom-agents/list": [
    {
      id: "remote-agent",
      name: "Remote",
      command: "/opt/agent",
      args: [],
      envNames: ["TOKEN"],
      usagePrompt: null,
      resolvedCommand: "/opt/agent",
    },
  ],
  "/v1/admin/custom-agents/save": { agents: [], restart: "restarted" },
  "/v1/admin/custom-agents/delete": { agents: [], restart: "later" },
};

type Run = (method: string, params: Json) => Promise<Outcome>;

async function record(script: (run: Run) => Promise<void>): Promise<Fixture> {
  const folder = realpathSync(mkdtempSync(join(tmpdir(), "custom-agents-fixture-")));
  registrations.clear();
  for (const [name, text] of Object.entries(AGENTS)) {
    writeFileSync(join(folder, name), text);
    chmodSync(join(folder, name), 0o755);
  }
  const service: string[] = [];
  const remote: string[] = [];
  const resolveIn = (command: string) => resolveAgentCommand(command, { searchPath: [folder] });
  const customAgents = new CustomAgentStore({
    path: join(folder, STORE_FILE),
    cipher: fakeCipher,
    resolve: (command) => resolveIn(command).pipe(Effect.orElseSucceed(() => null)),
    rust: async () => undefined,
  });
  await Effect.runPromise(customAgents.load());
  const changes = createCustomAgentChanges({
    customAgents,
    resolve: resolveIn,
    service: {
      saveCustomAgent: <T>(persist: () => Effect.Effect<T, AgentLifecycleFailed>) => {
        service.push("saveCustomAgent");
        return persist();
      },
      removeCustomAgent: <T>(id: string, persist: () => Effect.Effect<T, AgentLifecycleFailed>) => {
        service.push(`removeCustomAgent ${id}`);
        return persist();
      },
      reloadCustomAgents: () => {
        service.push("reloadCustomAgents");
        return Effect.succeed("restarted" as const);
      },
      customAgentUsage: () => {
        service.push("customAgentUsage");
        return Effect.succeed([{ id: "my-agent", text: "Used 3 of 10 today." }]);
      },
    },
  });
  // A remote server with the custom agents: the answer of each route, decoded as `RemoteServerClient.request`
  // decodes it (a refused answer is `RemoteProtocolError("protocol_error", error.remote.unsafeData)`).
  const remoteServers = {
    supportsCapability: (serverId: string) => serverId === "agents-server",
    request: <T>(serverId: string, path: string, decoder: (value: unknown) => T, init?: { body?: unknown }) => {
      remote.push(`${serverId} ${path} ${JSON.stringify(init?.body ?? null)}`);
      return Effect.try({
        try: () => decoder(remoteAnswers[path]),
        catch: () =>
          new RemoteWorkflowError({
            cause: new RemoteProtocolError("protocol_error", sourceText("error.remote.unsafeData")),
          }),
      });
    },
  };
  const { customAgents: group } = customAgentIpcHandlers({ changes, remoteServers });
  const channels = new Map(
    Object.entries(IPC_ENDPOINTS.customAgents).map(([key, endpoint]) => [key, endpoint.channel]),
  );
  for (const [key, bind] of Object.entries(group)) bind(channels.get(key) ?? key);
  const steps: Step[] = [];
  const run: Run = async (method, params) => {
    let outcome: Outcome;
    try {
      let result: unknown;
      if (method === "check") {
        const target = inFolder(params, folder) as unknown as Parameters<typeof checkAcpAgent>[0];
        result = await runCauseEffect(checkAcpAgent(target));
      } else {
        const listener = registrations.get(method);
        if (!listener) throw new Error(`No listener on ${method}.`);
        result = await listener({ senderFrame: MAIN_FRAME, sender: { id: 1 } }, inFolder(params, folder));
      }
      outcome = { result: plain(result, folder) };
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      outcome = { error: { message: message.split(folder).join("<dir>"), reference: referenceOf(error) } };
    }
    steps.push({ method, params, outcome });
    return outcome;
  };
  await script(run);
  let file: string | null = null;
  try {
    file = readFileSync(join(folder, STORE_FILE), "utf8").split(folder).join("<dir>");
  } catch {}
  rmSync(folder, { recursive: true, force: true });
  return { format: 1, agents: AGENTS, launchPath: LAUNCH_PATH, steps, service, remote, file };
}

const local = (payload?: Json): Json =>
  payload === undefined ? { serverId: "local" } : { serverId: "local", payload };

async function scenario(run: Run): Promise<void> {
  // Scope and input errors.
  await run("custom-agents:list", null);
  await run("custom-agents:list", { serverId: " " });
  await run("custom-agents:list", local());
  await run("custom-agents:save", local());
  await run("custom-agents:save", local({ id: "Bad Id", name: "x", command: "x" }));
  await run("custom-agents:save", local({ id: "codex", name: "x", command: "x" }));
  await run("custom-agents:save", local({ id: "my-agent", name: "  ", command: "x" }));
  await run("custom-agents:save", local({ id: "my-agent", name: "n".repeat(81), command: "x" }));
  await run("custom-agents:save", local({ id: "my-agent", name: "Mine", command: "two words" }));
  await run("custom-agents:save", local({ id: "my-agent", name: "Mine", command: " x" }));
  await run("custom-agents:save", local({ id: "my-agent", name: "Mine", command: "x", args: ["a\nb"] }));
  await run("custom-agents:save", local({ id: "my-agent", name: "Mine", command: "x", args: "a" }));
  await run(
    "custom-agents:save",
    local({
      id: "my-agent",
      name: "Mine",
      command: "x",
      env: [
        { name: "A", value: "1" },
        { name: "A", value: "2" },
      ],
    }),
  );
  await run(
    "custom-agents:save",
    local({ id: "my-agent", name: "Mine", command: "x", env: [{ name: "1A", value: "1" }] }),
  );
  await run(
    "custom-agents:save",
    local({ id: "my-agent", name: "Mine", command: "x", env: [{ name: "A", value: 1 }] }),
  );
  await run("custom-agents:save", local({ id: "my-agent", name: "Mine", command: "x", usagePrompt: "a\nb" }));
  await run("custom-agents:save", local({ id: "my-agent", name: "Mine", command: "x", usagePrompt: 3 }));
  // `kimi` is a built-in provider: not a new id, and not saved.
  await run("custom-agents:save", local({ id: "kimi", name: "Kimi", command: "kimi" }));
  await run("custom-agents:delete", local());
  await run("custom-agents:delete", local({ id: "Nope" }));
  await run("custom-agents:delete", local({ id: "not-saved" }));

  // Saves.
  await run(
    "custom-agents:save",
    local({
      id: "my-agent",
      name: "  My Agent ",
      command: "<dir>/agent-ok",
      args: ["--acp"],
      env: [{ name: "AGENT_TOKEN", value: "tok-secret-1" }],
      usagePrompt: " /usage ",
    }),
  );
  await run("custom-agents:save", local({ id: "name-agent", name: "By name", command: "agent-ok", usagePrompt: "" }));
  await run("custom-agents:save", local({ id: "missing-agent", name: "Missing", command: "/no/such/agent" }));
  await run("custom-agents:save", local({ id: "home-agent", name: "Home", command: "~/no-such-agent-here" }));
  // The saved value is kept when the same names come without values.
  await run(
    "custom-agents:save",
    local({
      id: "my-agent",
      name: "My Agent 2",
      command: "<dir>/agent-ok",
      args: ["--acp", "--quiet"],
      env: [{ name: "AGENT_TOKEN", value: null }],
    }),
  );
  await run(
    "custom-agents:save",
    local({ id: "env-agent", name: "Env", command: "agent-ok", env: [{ name: "NEW", value: null }] }),
  );
  await run("custom-agents:list", local());

  // Checks.
  await run("custom-agents:check", null);
  await run("custom-agents:check", { command: "two words" });
  await run("custom-agents:check", { command: "agent-ok", savedAgentId: "Bad" });
  await run("custom-agents:check", { command: "agent-ok", env: [{ name: "MISSING", value: null }] });
  await run("custom-agents:check", { command: "nothing-here" });
  await run("custom-agents:check", { command: "/no/such/agent" });
  await run("custom-agents:check", { command: "<dir>/agent-ok", env: [{ name: "AGENT_VERSION", value: "9.9.9" }] });
  await run("custom-agents:check", { command: "agent-ok", args: ["--acp"] });
  await run("custom-agents:check", {
    command: "agent-ok",
    env: [{ name: "AGENT_TOKEN", value: null }],
    savedAgentId: "my-agent",
  });
  await run("custom-agents:check", { command: "agent-version-2" });
  await run("custom-agents:check", { command: "agent-exits", env: [{ name: "AGENT_TOKEN", value: "tok-secret-1" }] });
  await run("custom-agents:check", { command: "agent-error", env: [{ name: "AGENT_TOKEN", value: "abc" }] });
  await run("custom-agents:check", { command: "agent-noisy" });
  await run("check", {
    executable: "<dir>/agent-silent",
    args: [],
    env: {},
    path: LAUNCH_PATH,
    timeoutMs: 500,
    listModels: true,
  });
  await run("check", { executable: "<dir>/agent-ok", args: [], env: {}, path: LAUNCH_PATH, listModels: false });
  await run("check", { executable: "<dir>/not-there", args: [], env: {}, path: LAUNCH_PATH, listModels: false });

  // Usage and removal.
  await run("custom-agents:usage", null);
  await run("custom-agents:delete", local({ id: "name-agent" }));
  await run("custom-agents:delete", local({ id: "name-agent" }));
  await run("custom-agents:list", local());

  // Other servers.
  await run("custom-agents:list", { serverId: "old-server" });
  await run("custom-agents:save", { serverId: "old-server", payload: { id: "x-agent", name: "X", command: "x" } });
  await run("custom-agents:save", { serverId: "old-server", payload: { id: "Bad" } });
  await run("custom-agents:delete", { serverId: "old-server", payload: { id: "x-agent" } });
  await run("custom-agents:list", { serverId: "agents-server" });
  await run("custom-agents:save", {
    serverId: "agents-server",
    payload: { id: "x-agent", name: " X ", command: "x", env: [{ name: "T", value: "v" }], usagePrompt: " u " },
  });
  await run("custom-agents:delete", { serverId: "agents-server", payload: { id: "x-agent" } });
}

describe("custom agent channel fixtures", () => {
  if (process.env.CUSTOM_AGENTS_WRITE_FIXTURES === "1") {
    it("writes the fixture", { timeout: 300_000 }, async () => {
      mkdirSync(fixtureDir, { recursive: true });
      writeFileSync(fixtureFile, `${JSON.stringify(await record(scenario), null, 1)}\n`);
    });
    return;
  }

  it("the fixture matches what the TypeScript code does now", { timeout: 300_000 }, async () => {
    const stored = JSON.parse(readFileSync(fixtureFile, "utf8")) as Fixture;
    expect(await record(scenario)).toEqual(stored);
  });
});
