// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: JSON from the Rust host and SDK option objects have no static type; shapes are checked by the tests.
// The Rust-backed query (createRustClaudeQueryFactory) against the real claude-host, with a fake CLI that replays
// recorded traces of the real CLI (crates/claude/golden/traces). Skips when the binaries are not built:
//   cargo build -p codebot-claude --bins
import { existsSync } from "node:fs";
import { userInfo } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { createSdkMcpServer, tool } from "@anthropic-ai/claude-agent-sdk";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { z } from "zod";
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

  it("reports a CLI that cannot start as an error from the iterator", async () => {
    const factory = createRustClaudeQueryFactory(bridge);
    const query = factory({
      prompt: oneTurn("x"),
      options: { cwd: process.cwd(), pathToClaudeCodeExecutable: "/nonexistent/claude", env: {} },
    });
    await expect(query.next()).rejects.toThrow();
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
