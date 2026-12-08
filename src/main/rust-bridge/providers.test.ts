import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { StreamableHTTPClientTransport } from "@modelcontextprotocol/sdk/client/streamableHttp.js";
import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { TurnContext } from "../../backend/agent/turn-context";
import {
  resolveProviderHostBinary,
  RustAcpFacadeClient,
  rustAcpFacadeEnabled,
  rustAcpAgent,
  RustCodexClient,
  RustProviderHost,
  rustProvidersEnabled,
} from "./providers";

describe("rust providers adapter", () => {
  it("is off unless the flag is set", () => {
    expect(rustProvidersEnabled({})).toBe(false);
    expect(rustProvidersEnabled({ CODEBOT_RUST_PROVIDERS: "1" })).toBe(true);
  });

  const binary = resolveProviderHostBinary();
  const targetDir = process.env.CARGO_TARGET_DIR ?? "";
  const fake = join(targetDir, "debug", process.platform === "win32" ? "fake-codex.exe" : "fake-codex");
  it.skipIf(!existsSync(binary) || !existsSync(fake))("runs a turn with approval through provider-host", async () => {
    const host = new RustProviderHost(process.env, binary);
    const client = new RustCodexClient(host, { executable: fake, requestTimeoutMs: 5_000 });
    const events: string[] = [];
    client.on("notification", (n) => events.push(n.method));
    client.on("request", (r) => {
      events.push(`request:${r.method}`);
      client.respond(r.id, { decision: "accept" });
    });
    try {
      client.start();
      const decode = (value: unknown) => value as Record<string, any>;
      await Effect.runPromise(client.request("initialize", { clientInfo: { name: "t", version: "0" } }, decode));
      client.notify("initialized");
      const listed = await Effect.runPromise(client.models("codex"));
      expect(listed.listed).toBeGreaterThan(0);
      const thread = await Effect.runPromise(client.request("thread/start", {}, decode));
      const threadId = thread.thread.id as string;
      await Effect.runPromise(
        client.request("turn/start", { threadId, input: [{ type: "text", text: "approve" }] }, decode),
      );
      for (let i = 0; i < 50 && !events.includes("turn/completed"); i++) await new Promise((r) => setTimeout(r, 50));
      expect(events.some((e) => e.startsWith("request:"))).toBe(true);
      expect(events).toContain("turn/completed");
      await Effect.runPromise(client.stop());
    } finally {
      await host.shutdown();
    }
  });

  it("puts turn-context blocks in front of the first turn and again after a failed one", async () => {
    const calls: Array<{ op: string; params: Record<string, any> }> = [];
    const host = {
      subscribe: () => undefined,
      unsubscribe: () => undefined,
      call: async (op: string, params: Record<string, any>) => {
        calls.push({ op, params });
        if (op === "request" && params.method === "thread/start") return { thread: { id: "th1" } };
        if (op === "request" && params.method === "turn/start") return { turn: { id: "tu1" } };
        return null;
      },
    } as unknown as RustProviderHost;
    const client = new RustCodexClient(host, { executable: "x", turnContext: new TurnContext() });
    client.start();
    const any = (value: unknown) => value as Record<string, any>;
    await Effect.runPromise(client.request("thread/start", { savedLogins: true }, any));
    const turn = () =>
      Effect.runPromise(client.request("turn/start", { threadId: "th1", input: [{ type: "text", text: "hi" }] }, any));
    await turn();
    await turn();
    const sent = calls.filter((c) => c.params.method === "turn/start").map((c) => c.params.params.input);
    expect(sent[0]).toHaveLength(2);
    expect(sent[0][0].text.startsWith("<codebot_saved_logins>")).toBe(true);
    expect(sent[1]).toHaveLength(1);
  });

  const fakeAcp = join(targetDir, "debug", process.platform === "win32" ? "fake-acp.exe" : "fake-acp");
  it.skipIf(!existsSync(binary) || !existsSync(fakeAcp))("runs an ACP agent through the host pipe", async () => {
    const host = new RustProviderHost(process.env, binary);
    const toAgent = new TransformStream();
    const toClient = new TransformStream();
    const exits: string[] = [];
    const agent = rustAcpAgent(
      host,
      { executable: fakeAcp, version: "", source: "system" },
      { provider: "acp", argv: [], env: {} },
    )(
      { writable: toClient.writable, readable: toAgent.readable },
      { diagnostic: () => undefined, exit: (ending) => exits.push(ending) },
    );
    try {
      const out = toAgent.writable.getWriter();
      await out.write({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: 1 } });
      const reply = await toClient.readable.getReader().read();
      expect((reply.value as { id: number }).id).toBe(1);
      agent.close();
    } finally {
      await host.shutdown();
    }
  });

  it.skipIf(!existsSync(binary) || !existsSync(fakeAcp) || process.platform === "win32")(
    "applies confinement and the private temp folder to a host-run ACP agent",
    async () => {
      const host = new RustProviderHost(process.env, binary);
      const root = mkdtempSync(join(tmpdir(), "rust-acp-temp-"));
      const toAgent = new TransformStream();
      const toClient = new TransformStream();
      let confined = 0;
      const agent = rustAcpAgent(
        host,
        { executable: fakeAcp, version: "", source: "system" },
        {
          provider: "acp",
          argv: [],
          env: {},
          // Stand-in for the sandbox wrapper: the agent runs behind another program.
          confine: (target) => {
            confined += 1;
            return { command: "/usr/bin/env", args: [target.command, ...target.args], windowsVerbatimArguments: false };
          },
          privateTemp: { root, availableDiskBytes: () => 2 ** 40 },
        },
      )(
        { writable: toClient.writable, readable: toAgent.readable },
        { diagnostic: () => undefined, exit: () => undefined },
      );
      try {
        await toAgent.writable.getWriter().write({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: 1 } });
        const reply = await toClient.readable.getReader().read();
        expect((reply.value as { id: number }).id).toBe(1);
        expect(confined).toBe(1);
        expect(readdirSync(root).filter((name) => name.startsWith("run-"))).toHaveLength(1);
        agent.close();
        for (let i = 0; i < 50 && readdirSync(root).length > 0; i += 1) await new Promise((r) => setTimeout(r, 100));
        expect(readdirSync(root)).toHaveLength(0);
      } finally {
        await host.shutdown();
        rmSync(root, { recursive: true, force: true });
      }
    },
  );

  it.skipIf(!existsSync(binary) || !existsSync(fake))("reads history through the host and can stop early", async () => {
    const host = new RustProviderHost(process.env, binary);
    const client = new RustCodexClient(host, { executable: fake, requestTimeoutMs: 5_000 });
    try {
      client.start();
      const decode = (value: unknown) => value as Record<string, any>;
      await Effect.runPromise(client.request("initialize", { clientInfo: { name: "t", version: "0" } }, decode));
      const turns: string[] = [];
      await Effect.runPromise(
        client.readHistory({ threadId: "th", items: "full" }, (fragment) =>
          Effect.sync(() => {
            turns.push(`${fragment.turnId}:${fragment.items.length}`);
            return true;
          }),
        ),
      );
      expect(turns).toEqual(["t2:1", "t1:1"]);
      const first: string[] = [];
      await Effect.runPromise(
        client.readHistory({ threadId: "th", items: "none" }, (fragment) =>
          Effect.sync(() => {
            first.push(fragment.turnId);
            return false;
          }),
        ),
      );
      expect(first).toEqual(["t2"]);
      expect(await Effect.runPromise(client.newestTurnId("th"))).toBe("t2");
      await Effect.runPromise(client.stop());
    } finally {
      await host.shutdown();
    }
  });

  it("keeps the Rust ACP facade off unless both flags are set", () => {
    expect(rustAcpFacadeEnabled({})).toBe(false);
    expect(rustAcpFacadeEnabled({ CODEBOT_RUST_PROVIDERS: "1" })).toBe(false);
    expect(rustAcpFacadeEnabled({ CODEBOT_RUST_ACP_FACADE: "1" })).toBe(false);
    expect(rustAcpFacadeEnabled({ CODEBOT_RUST_PROVIDERS: "1", CODEBOT_RUST_ACP_FACADE: "1" })).toBe(true);
  });

  const agentScript = join(process.cwd(), "crates", "providers", "tests", "ts", "session-acp-agent.cjs");
  it.skipIf(!existsSync(binary) || !existsSync(agentScript))("serves a model list and a turn through the Rust ACP facade", async () => {
    const dir = mkdtempSync(join(tmpdir(), "rust-acp-facade-"));
    const config = join(dir, "agent.json");
    writeFileSync(
      config,
      JSON.stringify({
        newResult: { models: { availableModels: [{ modelId: "m1", name: "M1" }], currentModelId: "m1" } },
        prompts: { hello: { updates: [{ sessionUpdate: "agent_message_chunk", content: { type: "text", text: "hi there" } }] } },
      }),
    );
    const host = new RustProviderHost(process.env, binary);
    const client = new RustAcpFacadeClient(host, {
      executable: process.execPath,
      args: [agentScript],
      env: { AGENT_CONFIG: config },
      label: "Fake",
      provider: "acp",
      flavor: "custom",
      discoveryCwd: dir,
      requestTimeoutMs: 10_000,
    });
    const events: string[] = [];
    client.on("notification", (n) => events.push(n.method));
    try {
      client.start();
      const decode = (value: unknown) => value as Record<string, any>;
      await Effect.runPromise(client.request("initialize", { clientInfo: { name: "t", version: "0" } }, decode));
      const listed = await Effect.runPromise(client.request("model/list", {}, decode));
      expect(listed.data.map((m: { model: string }) => m.model)).toEqual(["m1"]);
      const thread = await Effect.runPromise(client.request("thread/start", { cwd: dir }, decode));
      await Effect.runPromise(
        client.request("turn/start", { threadId: thread.thread.id, input: [{ type: "text", text: "hello" }] }, decode),
      );
      for (let i = 0; i < 100 && !events.includes("turn/completed"); i++) await new Promise((r) => setTimeout(r, 50));
      expect(events).toContain("turn/completed");
      expect(events).toContain("item/completed");
      await Effect.runPromise(client.stop());
    } finally {
      await host.shutdown();
      rmSync(dir, { recursive: true, force: true });
    }
  });

  const settingsAgent = join(process.cwd(), "crates", "providers", "tests", "ts", "settings-acp-agent.cjs");
  it.skipIf(!existsSync(binary) || !existsSync(settingsAgent))(
    "serves account, session settings and the app's own tool bridge through the Rust ACP facade",
    async () => {
      const dir = mkdtempSync(join(tmpdir(), "rust-acp-bridge-"));
      const config = join(dir, "agent.json");
      const log = join(dir, "new.jsonl");
      const option = { id: "verbose", name: "verbose", type: "boolean", currentValue: false };
      writeFileSync(
        config,
        JSON.stringify({
          generic: true,
          logNew: log,
          newResult: { models: { availableModels: [{ modelId: "m1", name: "M1" }], currentModelId: "m1" }, configOptions: [option] },
          prompts: { "*": { silent: true } },
        }),
      );
      const host = new RustProviderHost(process.env, binary);
      const client = new RustAcpFacadeClient(host, {
        executable: process.execPath,
        args: [settingsAgent],
        env: { AGENT_CONFIG: config },
        label: "Fake",
        provider: "acp",
        flavor: "custom",
        discoveryCwd: dir,
        requestTimeoutMs: 10_000,
        signInMessage: "sign in",
      });
      const decode = (value: unknown) => value as Record<string, any>;
      const call = (method: string, params: unknown) => Effect.runPromise(client.request(method, params, decode));
      const toolCalls: Array<{ method: string; params: any }> = [];
      client.on("request", (request) => {
        toolCalls.push({ method: request.method, params: request.params });
        client.respond(request.id, { success: true, contentItems: [{ type: "inputText", text: "pong" }] });
      });
      try {
        client.start();
        expect((await call("account/read", {})).account).toBeNull();
        await call("initialize", {});
        expect((await call("account/read", {})).account.type).toBe("acp");
        expect(client.imageInput()).toBe(false);
        const tools = [{ type: "namespace", name: "codebot", tools: [{ type: "function", name: "echo", inputSchema: { type: "object" } }] }];
        const started = await call("thread/start", { cwd: dir, dynamicTools: tools, model: "m1" });
        const id = started.thread.id as string;
        const settings = await call("codebot/sessionSettings/set", { threadId: id, configId: "verbose", value: true });
        expect(settings.options[0].currentValue).toBe(true);
        const opened = readFileSync(log, "utf8").trim().split("\n").map((line) => JSON.parse(line));
        const servers = opened.at(-1).mcpServers as Array<{ name: string; url: string; headers: Array<{ name: string; value: string }> }>;
        expect(servers.map((server) => server.name)).toEqual(["codebot"]);
        const mcp = new Client({ name: "test", version: "0" });
        await mcp.connect(
          new StreamableHTTPClientTransport(new URL(servers[0]!.url), {
            requestInit: { headers: Object.fromEntries(servers[0]!.headers.map((header) => [header.name, header.value])) },
          }),
        );
        const listed = await mcp.listTools();
        expect(listed.tools.map((tool) => tool.name)).toEqual(["echo"]);
        const turnStarted = await call("turn/start", { threadId: id, input: [{ type: "text", text: "go" }] });
        const answer = (await mcp.callTool({ name: "echo", arguments: { text: "ping" } })) as { content: Array<{ text: string }> };
        expect(answer.content[0]?.text).toBe("pong");
        expect(toolCalls).toHaveLength(1);
        expect(toolCalls[0]?.method).toBe("item/tool/call");
        expect(toolCalls[0]?.params).toMatchObject({ threadId: id, turnId: turnStarted.turn.id, namespace: "codebot", tool: "echo" });
        await call("turn/interrupt", { threadId: id });
        await mcp.close();
      } finally {
        await Effect.runPromise(client.stop());
        await host.shutdown();
        rmSync(dir, { recursive: true, force: true });
      }
    },
  );
});
