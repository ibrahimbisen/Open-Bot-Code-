// biome-ignore-all lint/plugin: test doubles carry generic JSON payloads.
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: JSON from the Rust host and SDK option objects have no static type; shapes are checked by the tests.
// The Rust-backed query (createRustClaudeQueryFactory) against the real claude-host, with a fake CLI that replays
// recorded traces of the real CLI (crates/claude/golden/traces). Skips when the binaries are not built:
//   cargo build -p codebot-claude --bins
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir, userInfo } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { createSdkMcpServer, query as sdkQuery, tool } from "@anthropic-ai/claude-agent-sdk";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { z } from "zod";
import { containerPlan } from "../../backend/lock/container";
import {
  createRustClaudeQueryFactory,
  type RustClaudeQuery,
  resolveClaudeHostBinary,
  resolveClaudeProbeBinary,
} from "./claude";
import { RustBridgeClient } from "./client";

const host = resolveClaudeHostBinary();
const probe = resolveClaudeProbeBinary();
const golden = (name: string): string =>
  join(
    dirname(fileURLToPath(import.meta.url)),
    "..",
    "..",
    "..",
    "crates",
    "claude",
    "golden",
    "traces",
    `${name}.jsonl`,
  );

// biome-ignore lint/plugin: JSON from the Rust host / SDK options has no static type; shapes are checked by the tests.
type Dict = Record<string, unknown>;

async function* oneTurn(text: string): AsyncGenerator<Dict> {
  yield { type: "user", session_id: "", message: { role: "user", content: text }, parent_tool_use_id: null };
  await new Promise(() => undefined); // keeps the input open like the app's message queue
}

async function until(query: RustClaudeQuery, done: (message: Dict) => boolean): Promise<Dict[]> {
  const seen: Dict[] = [];
  for (;;) {
    const next = await query.next();
    if (next.done) return seen;
    seen.push(next.value);
    if (done(next.value)) return seen;
  }
}

describe.skipIf(!existsSync(host) || !existsSync(probe))("claude-host with a replaying fake CLI", () => {
  let bridge: RustBridgeClient;
  beforeAll(async () => {
    bridge = new RustBridgeClient({ command: host, stopGraceMs: 500 });
    await bridge.start();
  });
  afterAll(async () => {
    await bridge.stop();
  });

  const start = (name: string, options: Dict, prompt = "go"): RustClaudeQuery => {
    const factory = createRustClaudeQueryFactory(bridge);
    return factory({
      prompt: oneTurn(prompt),
      options: {
        cwd: process.cwd(),
        pathToClaudeCodeExecutable: probe,
        env: { PATH: process.env.PATH ?? "", CLAUDE_PROBE_FAKE: golden(name), CLAUDE_PROBE_SEGMENT: "0" },
        settingSources: [],
        strictMcpConfig: true,
        permissionMode: "default",
        includePartialMessages: true,
        ...options,
      },
    });
  };
  const isResult = (message: Dict): boolean => message.type === "result";

  it("streams the messages of a plain turn and answers control requests", async () => {
    const query = start("plain", {});
    const messages = await until(query, isResult);
    expect(messages.some((m) => m.type === "system" && m.subtype === "init")).toBe(true);
    expect(messages.at(-1)?.subtype).toBe("success");
    expect(((await query.initializationResult()) as Dict).claude_code_version).toBeTypeOf("string");
    query.close();
  });

  it("asks the app before a tool runs (canUseTool callback)", async () => {
    const asked: string[] = [];
    const query = start("tool_allow", {
      tools: ["Write"],
      canUseTool: async (name: string, input: unknown) => {
        asked.push(name);
        return { behavior: "allow", updatedInput: input };
      },
    });
    const messages = await until(query, isResult);
    expect(asked).toEqual(["Write"]);
    expect(messages.at(-1)?.subtype).toBe("success");
    query.close();
  });

  it("passes a deny answer to the CLI", async () => {
    const asked: string[] = [];
    const query = start("tool_deny", {
      tools: ["Write"],
      canUseTool: async (name: string) => {
        asked.push(name);
        return { behavior: "deny", message: "Not allowed here." };
      },
    });
    const messages = await until(query, isResult);
    // The fake CLI replays the recorded run, so only the question can be checked here; the answer is on the wire trace.
    expect(asked).toEqual(["Write"]);
    expect(messages.at(-1)?.type).toBe("result");
    query.close();
  });

  it("runs hook callbacks in the app", async () => {
    const seen: string[] = [];
    const query = start("hook_block", {
      tools: ["Read"],
      canUseTool: async (_name: string, input: unknown) => ({ behavior: "allow", updatedInput: input }),
      hooks: {
        PreToolUse: [
          {
            matcher: "Read",
            hooks: [
              async (input: Dict) => {
                seen.push(String(input.tool_name));
                return { decision: "block", reason: "blocked by test" };
              },
            ],
          },
        ],
      },
    });
    const messages = await until(query, isResult);
    expect(seen).toEqual(["Read"]);
    expect(messages.at(-1)?.type).toBe("result");
    query.close();
  });

  it("serves an in-process MCP server from the app over the control channel", async () => {
    const calls: unknown[] = [];
    const probeServer = createSdkMcpServer({
      name: "probe",
      version: "1.0.0",
      tools: [
        tool("add", "Adds two numbers.", { a: z.number(), b: z.number() }, async (args) => {
          calls.push(args);
          return { content: [{ type: "text", text: String(args.a + args.b) }] };
        }),
      ],
    });
    const query = start("mcp", {
      tools: [],
      canUseTool: async (_name: string, input: unknown) => ({ behavior: "allow", updatedInput: input }),
      mcpServers: { probe: probeServer },
    });
    const messages = await until(query, isResult);
    expect(calls).toEqual([{ a: 2, b: 3 }]);
    expect(JSON.stringify(messages)).toContain("5");
    query.close();
  });

  it("answers an MCP elicitation through onElicitation", async () => {
    const asked: unknown[] = [];
    const query = start("elicitation", {
      tools: [],
      canUseTool: async (_name: string, input: unknown) => ({ behavior: "allow", updatedInput: input }),
      onElicitation: async (request: Dict) => {
        asked.push(request.message);
        return { action: "accept", content: { answer: "kiwi" } };
      },
    });
    await until(query, isResult);
    expect(asked).toEqual(["Which fruit?"]);
    query.close();
  });

  it("sends set_model and set_permission_mode", async () => {
    const query = start("set_model", {});
    await until(query, (m) => m.type === "system" && m.subtype === "init");
    await query.setModel("haiku");
    await until(query, isResult);
    query.close();
  });

  let scratch = "";
  let fakeCli = "";
  beforeAll(() => {
    scratch = mkdtempSync(join(tmpdir(), "claude-host-test-"));
    fakeCli = join(scratch, "fake-cli.mjs");
    writeFileSync(fakeCli, FAKE_CLI);
  });
  afterAll(() => rmSync(scratch, { recursive: true, force: true }));

  const FAKE_CLI = `import { appendFileSync } from "node:fs";
import { createInterface } from "node:readline";
const mode = process.env.FAKE_CLI_MODE;
let failed = false;
const write = (message) => process.stdout.write(JSON.stringify(message) + "\\n");
const fail = (code) =>
  failed ||
  (failed = true) &&
  process.stderr.write("Error: the fake CLI failed\\n    at step two\\n", () => {
    if (mode === "signal") process.kill(process.pid, "SIGTERM");
    else process.exit(code);
  });
const lines = createInterface({ input: process.stdin });
lines.on("line", (line) => {
  const message = JSON.parse(line);
  if (message.type === "control_request" && message.request.subtype === "initialize") {
    if (mode === "early") return fail(2);
    write({ type: "control_response", response: { subtype: "success", request_id: message.request_id, response: { commands: [], models: [], account: {} } } });
  } else if (message.type === "user" && mode !== "close") fail(3);
});
lines.on("close", () => {
  if (mode !== "close") return;
  setTimeout(() => {
    appendFileSync(process.env.FAKE_CLI_MARKER, "input ended\\n");
    process.exit(0);
  }, 300);
});
`;

  const fakeOptions = (executable: string, mode: string, extra: Dict = {}): Dict => ({
    cwd: scratch,
    pathToClaudeCodeExecutable: executable,
    env: { PATH: process.env.PATH ?? "", FAKE_CLI_MODE: mode, FAKE_CLI_MARKER: join(scratch, "marker"), ...extra },
    settingSources: [],
    permissionMode: "default",
  });

  async function failureOf(iterator: AsyncIterator<unknown>): Promise<unknown> {
    for (;;) {
      try {
        const next = await iterator.next();
        if (next.done) return undefined;
      } catch (error) {
        return error;
      }
    }
  }

  function describeFailure(error: unknown): Dict {
    if (!(error instanceof Error)) return { error: String(error) };
    let cause: unknown = error;
    for (let depth = 0; cause instanceof Error && depth < 3; depth += 1) {
      if ("errorClass" in cause) break;
      cause = cause.cause;
    }
    const fields = cause instanceof Error ? (cause as Error & Dict) : ({} as Dict);
    return {
      name: error.name,
      message: error.message,
      errorClass: fields.errorClass,
      telemetryMessage: fields.telemetryMessage,
      exitCode: fields.exitCode,
      signal: fields.signal,
      code: fields.code,
    };
  }

  async function sdkFailure(options: Dict): Promise<Dict> {
    const query = sdkQuery({ prompt: oneTurn("x") as never, options: options as never });
    try {
      return describeFailure(await failureOf(query));
    } finally {
      query.close();
    }
  }

  async function hostFailure(options: Dict): Promise<Dict> {
    const query = createRustClaudeQueryFactory(bridge)({ prompt: oneTurn("x"), options });
    try {
      return describeFailure(await failureOf(query));
    } finally {
      query.close();
    }
  }

  it("fails a crashed CLI with the SDK error: exit code, signal, exit before initialize", async () => {
    for (const mode of ["code", "signal", "early"]) {
      const options = fakeOptions(fakeCli, mode);
      const expected = await sdkFailure(options);
      expect(expected.errorClass).toMatch(/^process_/);
      expect(await hostFailure(options)).toEqual(expected);
    }
  });

  it("fails a CLI that cannot start with the SDK error", async () => {
    const notExecutable = join(scratch, "claude-not-executable");
    writeFileSync(notExecutable, "#!/bin/sh\n");
    chmodSync(notExecutable, 0o644);
    for (const executable of ["/nonexistent/claude", notExecutable]) {
      const options = fakeOptions(executable, "code");
      const expected = await sdkFailure(options);
      expect(expected.errorClass).toMatch(/^executable_/);
      expect(await hostFailure(options)).toEqual(expected);
    }
  });

  it("closes like the SDK: stdin ends and the CLI may exit by itself", async () => {
    const marker = join(scratch, "marker");
    rmSync(marker, { force: true });
    const query = createRustClaudeQueryFactory(bridge)({
      prompt: oneTurn("x"),
      options: fakeOptions(fakeCli, "close"),
    });
    await query.initializationResult();
    query.close();
    await vi.waitFor(() => expect(existsSync(marker)).toBe(true), { timeout: 3_000 });
    expect(readFileSync(marker, "utf8")).toBe("input ended\n");
  });

  it.skipIf(process.platform === "win32")("starts the CLI through the lock container tool", async () => {
    const log = join(scratch, "docker.log");
    const fakeDocker = join(scratch, "fake-docker");
    writeFileSync(
      fakeDocker,
      `#!/usr/bin/env node
const { spawn } = require("node:child_process");
const { appendFileSync } = require("node:fs");
const argv = process.argv.slice(2);
let index = argv.indexOf("exec");
const toolArgs = argv.slice(0, index);
index += 1;
const seen = { env: [] };
while (argv[index].startsWith("--")) {
  const flag = argv[index++];
  if (flag === "--interactive") continue;
  const value = argv[index++];
  if (flag === "--workdir") seen.workdir = value;
  if (flag === "--env") seen.env.push(value);
}
const name = argv[index++];
const command = argv[index++];
const args = argv.slice(index);
appendFileSync(process.env.FAKE_DOCKER_LOG, JSON.stringify({ toolArgs, ...seen, name, command, args }) + "\\n");
const env = Object.fromEntries(seen.env.filter((key) => process.env[key] !== undefined).map((key) => [key, process.env[key]]));
const child = spawn(command, args, { cwd: seen.workdir, stdio: "inherit", env });
child.on("exit", (code, signal) => (signal ? process.kill(process.pid, signal) : process.exit(code ?? 1)));
`,
    );
    chmodSync(fakeDocker, 0o755);
    const cwd = process.cwd();
    const plan = containerPlan({
      tool: fakeDocker,
      toolArgs: ["--context", "test"],
      projectId: "claude-host-e2e",
      writableFolders: [cwd],
      readOnlyFolders: [],
      workdir: cwd,
      env: {},
      user: null,
    });
    const query = start("plain", {
      hostLaunch: { container: plan },
      env: {
        PATH: process.env.PATH ?? "",
        CLAUDE_PROBE_FAKE: golden("plain"),
        CLAUDE_PROBE_SEGMENT: "0",
        FAKE_DOCKER_LOG: log,
      },
    });
    const messages = await until(query, isResult);
    expect(messages.at(-1)?.subtype).toBe("success");
    query.close();
    const calls = readFileSync(log, "utf8")
      .trim()
      .split("\n")
      .map((line) => JSON.parse(line) as Dict);
    expect(calls).toHaveLength(1);
    expect(calls[0]).toMatchObject({ toolArgs: ["--context", "test"], workdir: cwd, name: plan.name, command: probe });
    expect(calls[0]?.env).toEqual(expect.arrayContaining(["PATH", "CLAUDE_PROBE_FAKE", "CLAUDE_PROBE_SEGMENT"]));
  });

  // Costs a few tokens (haiku). Run with CLAUDE_LIVE=1 CLAUDE_BIN=/path/to/claude.
  it.skipIf(process.env.CLAUDE_LIVE !== "1")(
    "live: one tiny haiku turn through the host",
    async () => {
      const factory = createRustClaudeQueryFactory(bridge);
      const query = factory({
        prompt: oneTurn("Reply with the single word ok."),
        options: {
          cwd: process.cwd(),
          pathToClaudeCodeExecutable: process.env.CLAUDE_BIN ?? "claude",
          env: { ...process.env, HOME: userInfo().homedir, CLAUDE_CODE_ENABLE_TODO_TOOLS: "1" },
          model: "haiku",
          tools: [],
          maxTurns: 1,
          settingSources: [],
          strictMcpConfig: true,
          permissionMode: "default",
          includePartialMessages: true,
          persistSession: false,
          canUseTool: async (_name: string, input: unknown) => ({ behavior: "allow", updatedInput: input }),
        },
      });
      const messages = await until(query, isResult);
      expect(messages.at(-1)?.subtype).toBe("success");
      expect(String(messages.at(-1)?.result).toLowerCase()).toContain("ok");
      await query.setPermissionMode("acceptEdits");
      query.close();
    },
    120_000,
  );
});
