// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: JSON from the Rust host and SDK option objects have no static type; shapes are checked by the tests.
// Diffs what the Node SDK would run (command, arguments, environment, initialize request) with what the Rust
// host plans, for five agent configurations built the way ClaudeAgentClient builds them. Needs the host binary:
//   CARGO_TARGET_DIR=... cargo build -p codebot-claude --bin claude-host     (the test skips when it is missing)
import { EventEmitter } from "node:events";
import { existsSync, mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { PassThrough } from "node:stream";
import { createSdkMcpServer, query, tool } from "@anthropic-ai/claude-agent-sdk";
import { Effect } from "effect";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { z } from "zod";
import { ClaudeAgentClient } from "../../backend/claude-client";
import { claudeWorkspaceSandbox } from "../../backend/claude-workspace-sandbox";
import { cliSpawnTarget } from "../../backend/cli";
import { claudeLockSandbox } from "../../backend/lock/claude-lock";
import { type ContainerPlan, containerExecTarget, containerPlan } from "../../backend/lock/container";
import { resolveClaudeHostBinary, serializeClaudeOptions } from "./claude";
import { RustBridgeClient } from "./client";

// biome-ignore lint/plugin: JSON from the Rust host / SDK options has no static type; shapes are checked by the tests.
type Dict = Record<string, unknown>;
const hostBinary = resolveClaudeHostBinary();
const SDK_ONLY_ENV = new Set(["OTEL_TRACEPARENT", "TRACEPARENT"]);

interface Captured {
  command: string;
  args: string[];
  cwd: string | undefined;
  env: Record<string, string | undefined>;
  initialize: Dict;
}

/** Runs the real SDK with a fake process and returns what it tried to start. */
async function sdkPlan(options: Dict): Promise<Captured> {
  const stdin = new PassThrough();
  const stdout = new PassThrough();
  let spawned: Omit<Captured, "initialize"> | undefined;
  let resolveInit: (value: Dict) => void = () => undefined;
  const initialized = new Promise<Dict>((resolve) => {
    resolveInit = resolve;
  });
  let buffer = "";
  stdin.on("data", (chunk: Buffer) => {
    buffer += chunk.toString("utf8");
    for (const line of buffer.split("\n").slice(0, -1)) {
      const message = JSON.parse(line) as { type?: string; request?: Dict };
      if (message.type === "control_request" && message.request?.subtype === "initialize") resolveInit(message.request);
    }
    buffer = buffer.slice(buffer.lastIndexOf("\n") + 1);
  });
  const proc = Object.assign(new EventEmitter(), {
    stdin,
    stdout,
    killed: false,
    exitCode: null as number | null,
    kill() {
      this.killed = true;
      return true;
    },
  });
  const never = (async function* () {
    await new Promise(() => undefined);
    yield undefined as never;
  })();
  const q = query({
    prompt: never,
    options: {
      ...options,
      spawnClaudeCodeProcess: (o: {
        command: string;
        args: string[];
        cwd?: string;
        env: Record<string, string | undefined>;
      }) => {
        spawned = { command: o.command, args: [...o.args], cwd: o.cwd, env: { ...o.env } };
        return proc as never;
      },
    } as never,
  });
  void q.next().catch(() => undefined);
  const initialize = await Promise.race([
    initialized,
    new Promise<never>((_, reject) => setTimeout(() => reject(new Error("The SDK sent no initialize request.")), 8000)),
  ]);
  q.close();
  if (!spawned) throw new Error("The SDK did not spawn.");
  return { ...spawned, initialize };
}

// biome-ignore lint/plugin: JSON from the Rust host / SDK options has no static type; shapes are checked by the tests.
const normalize = (value: unknown): unknown => JSON.parse(JSON.stringify(value ?? null));

function cleanEnv(env: Record<string, string | undefined>): Record<string, string> {
  return Object.fromEntries(
    Object.entries(env).filter(
      (entry): entry is [string, string] => entry[1] !== undefined && !SDK_ONLY_ENV.has(entry[0]),
    ),
  );
}

describe.skipIf(!existsSync(hostBinary))("Rust spawn plan equals the Node SDK", () => {
  let bridge: RustBridgeClient;
  let root: string;
  let home: string;

  beforeAll(async () => {
    bridge = new RustBridgeClient({ command: hostBinary, stopGraceMs: 500 });
    await bridge.start();
    root = mkdtempSync(join(tmpdir(), "claude-spawn-"));
    home = join(root, "home");
    mkdirSync(join(home, "Dropbox"), { recursive: true });
    mkdirSync(join(root, "work"), { recursive: true });
  });

  afterAll(async () => {
    await bridge.stop();
    rmSync(root, { recursive: true, force: true });
  });

  const baseEnv = (): Dict => ({
    PATH: "/usr/bin:/bin",
    HOME: "/home/u",
    CLAUDE_CODE_ENABLE_TODO_TOOLS: "1",
    CLAUDE_CODE_DISABLE_AUTO_MEMORY: "1",
  });

  async function rustPlan(options: Dict): Promise<Captured> {
    const serialized = await serializeClaudeOptions(options);
    const plan = await bridge.request<Captured>("claude:plan", {
      optionsJson: JSON.stringify(serialized.options),
      processEnv: process.env,
    });
    return plan;
  }

  async function expectSame(options: Dict): Promise<void> {
    const sdk = await sdkPlan(options);
    const rust = await rustPlan(options);
    expect(rust.command).toBe(sdk.command);
    expect(rust.args).toEqual(sdk.args);
    expect(rust.cwd).toBe(sdk.cwd);
    expect(cleanEnv(rust.env)).toEqual(cleanEnv(sdk.env));
    expect(normalize(rust.initialize)).toEqual(normalize(sdk.initialize));
  }

  // biome-ignore lint/plugin: JSON from the Rust host / SDK options has no static type; shapes are checked by the tests.
  const allow = async (_name: string, input: unknown): Promise<unknown> => ({ behavior: "allow", updatedInput: input });
  const disallowed = ["CronCreate", "ReportFindings", "Agent(claude)"];

  it("1: plain chat, new session, preset system prompt, partial messages", async () => {
    await expectSame({
      cwd: join(root, "work"),
      pathToClaudeCodeExecutable: "/opt/claude/bin/claude",
      model: "claude-sonnet-4-5",
      effort: "high",
      sessionId: "11111111-2222-4333-8444-555555555555",
      title: "CodeBot",
      systemPrompt: { type: "preset", preset: "claude_code", append: "Be brief." },
      extraArgs: { "no-chrome": null },
      disallowedTools: disallowed,
      settingSources: ["project", "local"],
      strictMcpConfig: true,
      permissionMode: "default",
      includePartialMessages: true,
      persistSession: true,
      additionalDirectories: [],
      canUseTool: allow,
      mcpServers: {},
      env: {
        ...baseEnv(),
        ENABLE_PROMPT_CACHING_1H: "1",
        CLAUDE_CODE_SUBAGENT_MODEL: "opus",
        CLAUDE_CODE_SUBAGENT_EFFORT: "medium",
      },
    });
  });

  it("2: resume with workspace-only sandbox, hooks, managed settings and plugins", async () => {
    const hook = async (): Promise<Dict> => ({});
    await expectSame({
      cwd: join(root, "work"),
      pathToClaudeCodeExecutable: "/opt/claude/bin/claude",
      model: "claude-opus-4-1",
      resume: "99999999-2222-4333-8444-555555555555",
      systemPrompt: { type: "preset", preset: "claude_code", append: "Rules" },
      extraArgs: { "system-prompt-snapshot": "off", chrome: null },
      disallowedTools: disallowed,
      settingSources: [],
      strictMcpConfig: true,
      permissionMode: "default",
      includePartialMessages: true,
      persistSession: true,
      additionalDirectories: [join(root, "shared"), join(root, "other")],
      canUseTool: allow,
      settings: { env: { A: "1" }, permissions: { allow: ["Read"] } },
      sandbox: claudeWorkspaceSandbox([join(root, "work"), join(root, "shared")], [join(root, "work", "secret")]),
      hooks: { PreToolUse: [{ matcher: "Write|Edit", hooks: [hook] }] },
      managedSettings: { allowManagedHooksOnly: true },
      plugins: [{ type: "local", path: join(root, "plugins", "project") }],
      mcpServers: {},
      env: { ...baseEnv(), MCP_CONNECTION_NONBLOCKING: "0" },
    });
  });

  it("3: folder lock (normal level) with the lock sandbox", async () => {
    const lock = {
      level: "normal" as const,
      projectId: "p",
      allowedFolders: [join(root, "work")],
      excludedFolders: [join(root, "work", "private")],
      readOnlyFolders: [join(root, "Transfers")],
    };
    const input = { configDirectory: join(home, ".claude"), engineFolder: null, skillFolders: [join(root, "skills")] };
    const sandbox = claudeLockSandbox(lock, input, process.platform, home);
    const rustSandbox = await bridge.request("claude:lockSandbox", {
      lock,
      ...input,
      platform: process.platform,
      home,
      env: process.env,
    });
    expect(rustSandbox).toEqual(JSON.parse(JSON.stringify(sandbox)));
    await expectSame({
      cwd: join(root, "work"),
      pathToClaudeCodeExecutable: "/opt/claude/bin/claude",
      model: "claude-sonnet-4-5",
      resume: "99999999-2222-4333-8444-555555555555",
      systemPrompt: { type: "preset", preset: "claude_code", append: "Locked" },
      extraArgs: { "no-chrome": null },
      disallowedTools: disallowed,
      settingSources: [],
      strictMcpConfig: true,
      permissionMode: "default",
      includePartialMessages: true,
      persistSession: true,
      additionalDirectories: [],
      canUseTool: allow,
      sandbox,
      hooks: { PreToolUse: [{ hooks: [async () => ({})] }] },
      managedSettings: { allowManagedHooksOnly: true },
      mcpServers: {},
      env: baseEnv(),
    });
  });

  it("4: profile generation (no tools, no setting sources, structured output)", async () => {
    await expectSame({
      cwd: join(root, "work"),
      pathToClaudeCodeExecutable: "/opt/claude/bin/claude",
      model: "claude-haiku-4-5",
      sessionId: "11111111-2222-4333-8444-555555555555",
      title: "CodeBot",
      systemPrompt: "Write a profile.",
      extraArgs: { "no-chrome": null },
      outputFormat: {
        type: "json_schema",
        schema: { type: "object", properties: { name: { type: "string" } }, required: ["name"] },
      },
      tools: [],
      settingSources: [],
      strictMcpConfig: true,
      permissionMode: "default",
      includePartialMessages: true,
      persistSession: false,
      additionalDirectories: [],
      canUseTool: allow,
      mcpServers: {},
      env: baseEnv(),
    });
  });

  it("5: in-process MCP server, MCP config file, thinking and settings object", async () => {
    const server = createSdkMcpServer({
      name: "codebot",
      version: "1.0.0",
      tools: [
        tool("echo", "Echoes text.", { text: z.string() }, async (args) => ({
          content: [{ type: "text", text: args.text }],
        })),
      ],
    });
    await expectSame({
      cwd: join(root, "work"),
      pathToClaudeCodeExecutable: "/opt/claude/bin/claude",
      model: "claude-sonnet-4-5",
      effort: "xhigh",
      sessionId: "11111111-2222-4333-8444-555555555555",
      title: "CodeBot",
      systemPrompt: { type: "preset", preset: "claude_code", append: "With tools" },
      extraArgs: { "mcp-config": join(root, "mcp.json"), "no-chrome": null },
      disallowedTools: disallowed,
      settingSources: ["user", "project", "local"],
      strictMcpConfig: true,
      permissionMode: "default",
      includePartialMessages: true,
      persistSession: true,
      additionalDirectories: [join(root, "a")],
      canUseTool: allow,
      settings: { env: { NODE_OPTIONS: "--max-old-space-size=512" }, ultracode: true },
      mcpServers: { codebot: server },
      env: {
        ...baseEnv(),
        MCP_TIMEOUT: "60000",
        CLAUDE_CODE_TERMINAL_MCP_TOOLS: "mcp__codebot__routine_no_update",
        ANTHROPIC_API_KEY: "k",
        CLAUDE_CODE_ENTRYPOINT: "sdk-ts",
      },
    });
  });
  // The options come from the real ClaudeAgentClient (its constructor takes the query factory, so no source change is
  // needed): `thread/start` builds them and hands them to the factory, which here only records them.
  async function clientOptions(
    params: Dict,
    stateDirectory: string,
    agentEnvironment?: () => Readonly<Record<string, string>>,
  ): Promise<Dict> {
    let captured: Dict | undefined;
    const emptyQuery = {
      [Symbol.asyncIterator]() {
        return { next: async () => ({ done: true as const, value: undefined }) };
      },
      close() {},
      interrupt: async () => undefined,
    };
    const client = new ClaudeAgentClient(
      { executable: "/opt/claude/bin/claude", version: "2.1.336", source: "system" } as never,
      ((q: { options: Dict }) => {
        captured = q.options;
        return emptyQuery;
      }) as never,
      undefined,
      30_000,
      undefined,
      undefined,
      undefined,
      undefined,
      stateDirectory,
      agentEnvironment,
    );
    client.start();
    try {
      await Effect.runPromise(client.request("thread/start", params, (value: unknown) => value as never));
    } finally {
      await Effect.runPromise(client.stop());
    }
    if (!captured) throw new Error("The client did not create a query.");
    return captured;
  }

  it("6: options built by the real ClaudeAgentClient (plain, workspace-only, profile generation)", async () => {
    const state = join(root, "state");
    mkdirSync(state, { recursive: true });
    mkdirSync(join(root, "claude-config"), { recursive: true });
    const previous = process.env.CLAUDE_CONFIG_DIR;
    process.env.CLAUDE_CONFIG_DIR = join(root, "claude-config");
    try {
      const cwd = join(root, "work");
      for (const params of [
        { cwd, model: "claude-sonnet-4-5", developerInstructions: "Be brief." },
        { cwd, workspaceOnly: true, excludedFolders: [join(cwd, "secret")], developerInstructions: "Scoped." },
        {
          cwd,
          profileGeneration: true,
          outputSchema: { type: "object", properties: { name: { type: "string" } } },
          developerInstructions: "Profile.",
        },
      ]) {
        const options = await clientOptions(params, state);
        await expectSame(options);
      }
      const account = {
        CLAUDE_CONFIG_DIR: join(root, "claude-config"),
        ANTHROPIC_BASE_URL: "https://gateway.example.test",
        ANTHROPIC_AUTH_TOKEN: "account-token",
        NODE_OPTIONS: "--max-old-space-size=640",
        CLAUDE_CODE_SUBAGENT_MODEL: "claude-haiku-4-5",
      };
      for (const params of [
        { cwd, developerInstructions: "Account." },
        { cwd, workspaceOnly: true, developerInstructions: "Account, scoped." },
      ]) {
        const options = await clientOptions(params, state, () => account);
        expect(options.env).toMatchObject({ ANTHROPIC_BASE_URL: "https://gateway.example.test" });
        await expectSame(options);
      }
    } finally {
      if (previous === undefined) delete process.env.CLAUDE_CONFIG_DIR;
      else process.env.CLAUDE_CONFIG_DIR = previous;
    }
  });

  interface HostProcess {
    command: string;
    args: string[];
    cwd: string | null;
    env: Record<string, string>;
    windowsVerbatimArguments: boolean;
    processGroup: boolean;
    treeKill: boolean;
  }

  async function hostProcess(
    options: Dict,
    platform: NodeJS.Platform,
    comspec: string | null,
    container?: ContainerPlan,
  ): Promise<HostProcess> {
    const serialized = await serializeClaudeOptions(options);
    return await bridge.request<HostProcess>("claude:launch", {
      optionsJson: JSON.stringify(serialized.options),
      processEnv: process.env,
      platform,
      comspec,
      launch: container ? { container } : {},
    });
  }

  async function withComSpec<T>(value: string | undefined, run: () => Promise<T>): Promise<T> {
    const previous = process.env.ComSpec;
    if (value === undefined) delete process.env.ComSpec;
    else process.env.ComSpec = value;
    try {
      return await run();
    } finally {
      if (previous === undefined) delete process.env.ComSpec;
      else process.env.ComSpec = previous;
    }
  }

  const launchOptions = (executable: string, extra: Dict = {}): Dict => ({
    cwd: join(root, "work"),
    pathToClaudeCodeExecutable: executable,
    sessionId: "11111111-2222-4333-8444-555555555555",
    systemPrompt: {
      type: "preset",
      preset: "claude_code",
      append: 'Say "hi" at 50% & | < > ^ !x! \\server\\share\\ é',
    },
    extraArgs: { "no-chrome": null, "mcp-config": "C:\\Users\\Me Too\\%APPDATA%\\mcp.json", empty: "" },
    permissionMode: "default",
    env: { ...baseEnv(), CODEBOT_WEIRD: 'a "quoted" value', "BAD-NAME": "x", _UNDER: "1" },
    ...extra,
  });

  it("7: the host process equals cliSpawnTarget for every platform and ComSpec", async () => {
    const cases: Array<{ executable: string; platform: NodeJS.Platform; comspec: string | undefined }> = [
      { executable: "/opt/claude/bin/claude", platform: "darwin", comspec: undefined },
      { executable: "/opt/claude/bin/claude.cmd", platform: "linux", comspec: undefined },
      { executable: "C:\\Program Files\\Claude\\claude.exe", platform: "win32", comspec: undefined },
      { executable: "C:\\Users\\Me Too\\AppData\\Roaming\\npm\\claude.cmd", platform: "win32", comspec: undefined },
      {
        executable: "C:\\Users\\me\\100%\\claude.CMD",
        platform: "win32",
        comspec: "  C:\\Windows\\System32\\cmd.exe  ",
      },
      { executable: "D:\\tools\\claude.bat", platform: "win32", comspec: "   " },
      { executable: "C:\\npm\\claude.js", platform: "win32", comspec: undefined },
    ];
    for (const { executable, platform, comspec } of cases) {
      const options = launchOptions(executable);
      const sdk = await sdkPlan(options);
      const expected = await withComSpec(comspec, async () => cliSpawnTarget(sdk.command, sdk.args, platform));
      const rust = await hostProcess(options, platform, comspec ?? null);
      expect({ command: rust.command, args: rust.args, verbatim: rust.windowsVerbatimArguments }).toEqual({
        command: expected.command,
        args: expected.args,
        verbatim: expected.windowsVerbatimArguments,
      });
      expect(rust.cwd).toBe(sdk.cwd);
      expect(cleanEnv(rust.env)).toEqual(cleanEnv(sdk.env));
      expect({ group: rust.processGroup, tree: rust.treeKill }).toEqual({
        group: platform !== "win32",
        tree: platform === "win32",
      });
    }
  });

  it("8: the host process equals containerExecTarget for lock containers", async () => {
    const cwd = join(root, "work");
    const plans: ContainerPlan[] = [
      containerPlan({
        tool: "/usr/local/bin/docker",
        projectId: "project-1",
        writableFolders: [cwd],
        readOnlyFolders: [],
        workdir: cwd,
        platform: "linux",
        env: {},
        user: "501:20",
      }),
      containerPlan({
        tool: "podman",
        toolArgs: ["--remote", "--connection", "dev"],
        projectId: "Project Two",
        writableFolders: ["C:\\Users\\me\\work"],
        readOnlyFolders: ["D:\\shared"],
        workdir: "C:\\Users\\me\\work",
        platform: "win32",
        env: {},
        user: null,
      }),
    ];
    const cwds = [cwd, "C:\\Users\\me\\work\\..\\other\\", "\\\\server\\share\\repo", ""];
    for (const plan of plans) {
      for (const folder of cwds) {
        const options = launchOptions("/usr/local/bin/claude", { cwd: folder === "" ? undefined : folder });
        const sdk = await sdkPlan(options);
        const names = Object.keys(sdk.env).filter((name) => !SDK_ONLY_ENV.has(name) && sdk.env[name] !== undefined);
        const expected = containerExecTarget(
          plan,
          { command: sdk.command, args: sdk.args, windowsVerbatimArguments: false },
          sdk.cwd,
          names,
        );
        const rust = await hostProcess(options, plan.platform, null, plan);
        expect({ command: rust.command, args: rust.args, verbatim: rust.windowsVerbatimArguments }).toEqual({
          command: expected.command,
          args: expected.args,
          verbatim: expected.windowsVerbatimArguments,
        });
        expect(rust.cwd).toBeNull();
        expect(cleanEnv(rust.env)).toEqual(cleanEnv(sdk.env));
        expect({ group: rust.processGroup, tree: rust.treeKill }).toEqual({ group: false, tree: false });
      }
    }
  });
});
