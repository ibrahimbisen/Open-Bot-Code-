import { existsSync } from "node:fs";
import { join } from "node:path";
import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import {
  resolveProviderHostBinary,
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
});
