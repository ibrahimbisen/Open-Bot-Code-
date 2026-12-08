import { existsSync, mkdtempSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { TurnContext } from "../../backend/agent/turn-context";
import {
  resolveProviderHostBinary,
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
});
