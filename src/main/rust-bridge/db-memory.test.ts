// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: test replies are plain JSON.
// Runs the memory callers with CODEBOT_RUST_DB_MEMORY on: the real `codebot-main-db` helper (built by
// `cargo build -p codebot-db`) on a temp folder, called synchronously through the worker bridge, while the TypeScript
// store keeps its own connection to the same file (the sharing the plan describes). Skipped when the helper is not built.
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import {
  commitRemember,
  createAgentMemoryBackend,
  setAgentMemoryBackendFactory,
} from "../../backend/agent-memory-backend";
import { AgentMemorySelectionError, AgentMemoryStore } from "../../backend/agent-memory-store";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { RustAgentMemoryStore } from "./db-memory";
import { startRustMainDb } from "./db-startup";
import { createSyncRustDb, resolveMainDbBinary, type SyncRustDb } from "./db-sync";

const binary = resolveMainDbBinary();
const available = existsSync(binary);

describe.skipIf(!available)("memory callers on the Rust database (CODEBOT_RUST_DB_MEMORY)", () => {
  let dir: string;
  let ts: CodeBotDatabase;
  let db: SyncRustDb;
  let rust: RustAgentMemoryStore;
  let tsStore: AgentMemoryStore;

  beforeAll(async () => {
    dir = mkdtempSync(join(tmpdir(), "codebot-rustmemory-"));
    // A TS-made database (the "copy of a user profile") with one memory, closed cleanly.
    const seed = new CodeBotDatabase(dir);
    await Effect.runPromise(seed.initialize());
    new AgentMemoryStore(seed).createManual("agent-1", "seeded by TypeScript");
    seed.connection.exec("PRAGMA wal_checkpoint(TRUNCATE)");
    seed.close();
    db = createSyncRustDb({
      binary,
      env: { CODEBOT_USER_DATA: dir, CODEBOT_RUST_DB_MEMORY: "1" },
    });
    db.call("db:init", { userData: dir, appVersion: "test" });
    rust = new RustAgentMemoryStore(db);
    // TS opens the same file after Rust, like the app does, and keeps its connection.
    ts = new CodeBotDatabase(dir);
    await Effect.runPromise(ts.initialize());
    tsStore = new AgentMemoryStore(ts);
  });

  afterAll(() => {
    ts?.close();
    db?.close();
    rmSync(dir, { recursive: true, force: true });
  });

  it("reads what TypeScript wrote and TypeScript reads what Rust writes", () => {
    expect(rust.list("agent-1").map((m) => m.text)).toEqual(["seeded by TypeScript"]);
    const made = rust.createManual("agent-1", "likes dark mode");
    expect(tsStore.get("agent-1", made.id)?.text).toBe("likes dark mode");
    const viaTs = tsStore.createManual("agent-1", "uses staging first");
    expect(rust.get("agent-1", viaTs.id)?.text).toBe("uses staging first");
    expect(rust.list("agent-1")).toHaveLength(3);
  });

  it("search, paging, selections and the remember commit give the same answers as the TS store", () => {
    const fromRust = rust.search("agent-1", "dark mode");
    const fromTs = tsStore.search("agent-1", "dark mode");
    expect(fromRust).toEqual(JSON.parse(JSON.stringify(fromTs)));
    expect(rust.listPage("agent-1")).toEqual(JSON.parse(JSON.stringify(tsStore.listPage("agent-1"))));
    expect(rust.listSelections("agent-1")).toEqual(tsStore.listSelections("agent-1"));
    expect(rust.selectionState("agent-1")).toEqual(tsStore.selectionState("agent-1"));
    const target = rust.list("agent-1").find((m) => m.text === "likes dark mode");
    expect(target).toBeDefined();
    const selection = rust.getSelection("agent-1", target?.id ?? "");
    commitRemember(rust, {
      agentId: "agent-1",
      memoryId: target?.id ?? "",
      text: "likes dark mode everywhere",
      sourceTurnId: "turn-1",
      inclusion: "essential",
      expectedSelectionRevision: selection?.revision ?? -1,
      createdMemories: [],
    });
    expect(tsStore.get("agent-1", target?.id ?? "")?.text).toBe("likes dark mode everywhere");
    expect(tsStore.getSelection("agent-1", target?.id ?? "")?.inclusion).toBe("essential");
    rust.initializeSelection("agent-1");
    expect(rust.listSelections("agent-1")).toEqual(tsStore.listSelections("agent-1"));
  });

  it("maps selection errors to AgentMemorySelectionError and keeps the other errors", () => {
    expect(() => rust.search("agent-1", "   ")).toThrow(AgentMemorySelectionError);
    const first = rust.list("agent-1")[0];
    expect(() =>
      rust.setInclusions(
        "agent-1",
        [{ memoryId: first?.id ?? "", inclusion: "essential", expectedRevision: 999 }],
        "user",
      ),
    ).toThrow(AgentMemorySelectionError);
    expect(() => rust.createManual("agent-1", "   ")).toThrow(/required/);
  });

  it("the factory hands out the Rust store only after it is registered", () => {
    setAgentMemoryBackendFactory(null);
    expect(createAgentMemoryBackend(ts)).toBeInstanceOf(AgentMemoryStore);
    let made = 0;
    setAgentMemoryBackendFactory((limit) => {
      made += 1;
      return new RustAgentMemoryStore(db, limit);
    });
    // The backend asks the factory for the Rust store; each call then picks Rust or TS (see db-areas-routing.test.ts).
    createAgentMemoryBackend(ts);
    expect(made).toBe(1);
    setAgentMemoryBackendFactory(null);
  });

  it("an area that is off is refused by the helper", () => {
    expect(() => db.call("db:roster.list")).toThrow(/switch is not set/);
  });
});

describe("startRustMainDb", () => {
  it("does nothing while every switch is off", async () => {
    expect(await startRustMainDb({ userData: "/nonexistent", appVersion: "1", env: {} })).toBeNull();
  });

  it("falls back (returns null) when the helper cannot start", async () => {
    const warnings: string[] = [];
    const handle = await startRustMainDb({
      userData: "/nonexistent",
      appVersion: "1",
      env: { CODEBOT_RUST_DB_MEMORY: "1", CODEBOT_MAIN_DB_BIN: "/nonexistent/codebot-main-db" },
      logger: { info: () => {}, warn: (message) => warnings.push(message) },
    });
    expect(handle).toBeNull();
    expect(warnings[0]).toMatch(/stays on TypeScript/);
  });
});
