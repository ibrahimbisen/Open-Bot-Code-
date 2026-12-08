// @vitest-environment node
// Round trip between the TS store and the Rust database layer on ONE temp file (never the real codebot.db).
// Needs CODEBOT_DB_TEST_OUT=<dir>: first run the Rust test `memory` with the same variable (it leaves codebot.db there),
//   CODEBOT_DB_TEST_OUT=/tmp/x cargo test -p codebot-db --test memory leaves_a_file
// then this test opens the Rust-written file with the TS CodeBotDatabase + AgentMemoryStore, reads, writes one more row,
// and checks the file with quick_check. Skipped when the variable is not set.
import { cpSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { AgentMemoryStore } from "../../backend/agent-memory-store";
import { CodeBotDatabase } from "../../backend/codebot-database";

const out = process.env.CODEBOT_DB_TEST_OUT ?? "";

describe.skipIf(out === "")("TS reads and writes a file the Rust layer made", () => {
  it("lists the memories, saves another and keeps the file healthy", async () => {
    const copy = mkdtempSync(join(tmpdir(), "codebot-rust-roundtrip-"));
    cpSync(out, copy, { recursive: true });
    const database = new CodeBotDatabase(copy);
    await Effect.runPromise(database.initialize());
    const store = new AgentMemoryStore(database);
    const before = store.list("agent-a");
    expect(before.map((memory) => memory.text).sort()).toEqual(["likes coffee", "uses github"]);
    expect(before.find((memory) => memory.text === "uses github")?.site).toBe("github.com");
    const added = store.createManual("agent-a", "added by TypeScript");
    expect(store.list("agent-a").map((memory) => memory.id)).toContain(added.id);
    expect(store.getSelection("agent-a", added.id)?.inclusion).toBe("searchable");
    expect(database.connection.prepare("PRAGMA quick_check").all()).toEqual([{ quick_check: "ok" }]);
    database.close();
  });
});

// Other direction: TS writes a file, then the Rust test `reads_a_typescript_file` (same variable) opens it.
const tsOut = process.env.CODEBOT_DB_TS_OUT ?? "";
describe.skipIf(tsOut === "")("TS writes a file for the Rust layer", () => {
  it("leaves memories and a clean close", async () => {
    const database = new CodeBotDatabase(tsOut);
    await Effect.runPromise(database.initialize());
    const store = new AgentMemoryStore(database);
    store.createManual("agent-a", "from TypeScript");
    store.saveAutomatic({ agentId: "agent-a", text: "site note", sourceTurnId: "turn-9", site: "example.com" });
    database.connection.exec("PRAGMA wal_checkpoint(TRUNCATE)");
    database.close();
  });
});
