// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: test data and bridge replies are plain JSON.
// biome-ignore-all lint/plugin: JSON payloads cross the bridge as generic records.
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { AgentMemorySelectionError } from "../../backend/agent-memory-store";
import { DatabaseCore, rustOwnsMainDatabase } from "../../backend/database/database-core";
import { RustBridgeRpcError } from "./client";
import { anyRustDbArea, RUST_DB_AREAS, rustDbAreaEnabled, rustDbAreaEnv } from "./db";
import { createRustMainDb } from "./db-main";

function recorder(reply: (method: string, params: unknown) => unknown = () => null) {
  const calls: { method: string; params: unknown }[] = [];
  const db = createRustMainDb(async (method, params) => {
    calls.push({ method, params });
    return reply(method, params);
  });
  return { db, calls };
}

describe("RustMainDb facade", () => {
  it("names endpoints like the stores and drops undefined fields", async () => {
    const { db, calls } = recorder();
    await db.memory.list("a");
    await db.memory.saveAutomatic({
      agentId: "a",
      text: "t",
      sourceTurnId: "x",
      expectedUpdatedAt: null,
      site: undefined,
    });
    await db.memory.delete("a", "m1");
    await db.memory.search("a", "dark");
    await db.memory.listPage("a");
    await db.init({ userData: "/tmp/x", appVersion: undefined });
    expect(calls).toEqual([
      { method: "db:memory.list", params: { agentId: "a" } },
      {
        method: "db:memory.saveAutomatic",
        params: { agentId: "a", text: "t", sourceTurnId: "x", expectedUpdatedAt: null },
      },
      { method: "db:memory.delete", params: { agentId: "a", memoryId: "m1" } },
      { method: "db:memory.search", params: { agentId: "a", query: "dark", limit: 5 } },
      { method: "db:memory.listPage", params: { agentId: "a", after: null } },
      { method: "db:init", params: { userData: "/tmp/x" } },
    ]);
  });

  it("sends agents as JSON text and parses stored text back", async () => {
    const stored = ['{"id":"a","z":1,"b":2}'];
    const { db, calls } = recorder((method) => (method === "db:roster.list" ? { agentsJson: stored } : null));
    await db.roster.replaceAgents("cmd", [{ id: "a", z: 1, b: 2 } as { id: string }], "agents.synced");
    expect(calls[0]?.params).toEqual({
      commandId: "cmd",
      agentsJson: stored,
      eventType: "agents.synced",
      payloadJson: '{"agents":[{"id":"a","z":1,"b":2}]}',
    });
    expect(await db.roster.list()).toEqual([{ id: "a", z: 1, b: 2 }]);
  });

  it("turns a memory reason into AgentMemorySelectionError and leaves other errors alone", async () => {
    const failing = createRustMainDb(async () => {
      throw new RustBridgeRpcError(-32603, "The memory changed.", { reason: "conflict" });
    });
    const error = await failing.memory.setInclusions("a", [], "user").catch((caught: unknown) => caught);
    expect(error).toBeInstanceOf(AgentMemorySelectionError);
    expect((error as AgentMemorySelectionError).code).toBe("conflict");
    const other = createRustMainDb(async () => {
      throw new RustBridgeRpcError(-32603, "boom");
    });
    await expect(other.memory.list("a")).rejects.toBeInstanceOf(RustBridgeRpcError);
  });
});

describe("CODEBOT_RUST_DB_<AREA> switches", () => {
  it("are all off by default, independent, and read the same everywhere", () => {
    for (const area of RUST_DB_AREAS) expect(rustDbAreaEnabled(area, {})).toBe(false);
    expect(anyRustDbArea({})).toBe(false);
    expect(rustDbAreaEnabled("memory", { CODEBOT_RUST_DB_MEMORY: " ON " })).toBe(true);
    expect(rustDbAreaEnabled("roster", { CODEBOT_RUST_DB_MEMORY: "1" })).toBe(false);
    expect(rustDbAreaEnabled("usage", { CODEBOT_RUST_DB_USAGE: "0" })).toBe(false);
    expect(rustDbAreaEnv({ CODEBOT_RUST_DB_ROSTER: "true", CODEBOT_RUST_DB_USAGE: "no" })).toEqual({
      CODEBOT_RUST_DB_ROSTER: "1",
    });
  });

  it("TS keeps the file unless every area is on and ported (threads are not ported yet)", () => {
    expect(rustOwnsMainDatabase({})).toBe(false);
    expect(rustOwnsMainDatabase({ CODEBOT_RUST_DB_MEMORY: "1" })).toBe(false);
    const all = {
      CODEBOT_RUST_DB_MEMORY: "1",
      CODEBOT_RUST_DB_ROSTER: "1",
      CODEBOT_RUST_DB_USAGE: "1",
      CODEBOT_RUST_DB_THREADS: "1",
    };
    expect(rustOwnsMainDatabase(all)).toBe(false);
  });

  it("DatabaseCore does not create or open codebot.db when Rust owns it", async () => {
    const dir = mkdtempSync(join(tmpdir(), "codebot-rustowned-"));
    try {
      const core = new DatabaseCore({ userDataPath: join(dir, "data"), rustOwned: true });
      await Effect.runPromise(core.initialize());
      expect(core.rustOwned).toBe(true);
      expect(() => core.connection).toThrow(/Rust core/);
      const { existsSync } = await import("node:fs");
      expect(existsSync(join(dir, "data"))).toBe(false);
      const normal = new DatabaseCore({ userDataPath: join(dir, "ts"), rustOwned: false });
      await Effect.runPromise(normal.initialize());
      expect(normal.connection.prepare("PRAGMA quick_check").all()).toEqual([{ quick_check: "ok" }]);
      normal.close();
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
