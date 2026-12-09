// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are plain JSON.
// biome-ignore-all lint/plugin: results cross the bridge as generic JSON.
// CODEBOT_RUST_DB_MCP: the MCP server store calls the Rust helper only when the switch is on AND the TS connection is
// not inside a transaction. (a) on, outside: calls reach Rust and results and rows equal a TS-only copy; (b) on, inside
// a TS transaction: TS runs, no Rust call, no hang, rollback works; (c) off: nothing reaches Rust.
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { afterAll, afterEach, describe, expect, it, vi } from "vitest";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { setMcpRust } from "../../backend/database/mcp-route";
import { withTransaction } from "../../backend/database/sqlite-transaction";
import { McpServerStore } from "../../backend/mcp-server-store";
import { createSyncRustDb, resolveMainDbBinary, type SyncRustDb } from "./db-sync";

vi.mock("node:crypto", async (importOriginal) => {
  const original = await importOriginal<typeof import("node:crypto")>();
  let counter = 0;
  return { ...original, randomUUID: () => `uuid-${String(++counter).padStart(6, "0")}` };
});

const binary = resolveMainDbBinary();
const quiet = { warn: () => {} };

function config(name: string, extra: Record<string, unknown> = {}) {
  return {
    id: "",
    name,
    transport: "stdio" as const,
    enabled: true,
    command: "npx",
    args: ["-y", "pkg"],
    env: [{ key: "TOKEN", value: "secret" }],
    envPassthrough: ["PATH"],
    workingDirectory: "/tmp",
    url: "",
    headers: [],
    ...extra,
  };
}

function normalize(value: unknown): unknown {
  const ids = new Map<string, string>();
  const text = JSON.stringify(value ?? null).replace(/mcp-[0-9a-f-]{36}|uuid-\d{6}/g, (id) => {
    if (!ids.has(id)) ids.set(id, `id${ids.size + 1}`);
    return ids.get(id) ?? id;
  });
  return JSON.parse(text);
}

describe.skipIf(!existsSync(binary))("MCP store routing rule (CODEBOT_RUST_DB_MCP)", () => {
  const dirs: string[] = [];
  let helper: SyncRustDb;
  let calls: string[] = [];
  const rust = {
    call: <T>(method: string, params?: unknown): T => {
      calls.push(method);
      return helper.call<T>(method, params);
    },
  };

  const newDir = () => {
    const dir = mkdtempSync(join(tmpdir(), "codebot-mcp-route-"));
    dirs.push(dir);
    return dir;
  };

  afterEach(() => {
    setMcpRust(null);
    calls = [];
  });

  afterAll(() => {
    helper?.close();
    for (const dir of dirs) rmSync(dir, { recursive: true, force: true });
  });

  async function open(dir: string, withHelper: boolean): Promise<CodeBotDatabase> {
    if (withHelper) {
      helper?.close();
      helper = createSyncRustDb({ binary, env: { CODEBOT_USER_DATA: dir, CODEBOT_RUST_DB_MCP: "1" } });
      helper.call("db:init", { userData: dir, appVersion: "test" });
    }
    const database = new CodeBotDatabase(dir);
    await Effect.runPromise(database.initialize());
    return database;
  }

  function work(database: CodeBotDatabase): unknown[] {
    const store = new McpServerStore(database, quiet);
    const a = store.save(config("alpha") as never, "2026-10-01T08:00:00.000Z");
    const b = store.save(config("bravo") as never, "2026-10-01T08:01:00.000Z");
    const renamed = store.save({ ...config("alpha-2"), id: a.id } as never, "2026-10-01T08:02:00.000Z");
    const errors = [
      () => store.save({ ...config("bravo"), id: a.id } as never),
      () => store.save({ ...config("zulu"), id: "unknown" } as never),
    ].map((run) => {
      try {
        run();
        return "no error";
      } catch (caught) {
        return (caught as Error).message;
      }
    });
    const disabled = store.setEnabled(b.id, false, "2026-10-01T08:03:00.000Z");
    store.remove(a.id);
    return [a, b, renamed, errors, disabled, store.list(), store.listEnabled(), store.get(b.id), store.get(a.id)];
  }

  function rows(database: CodeBotDatabase): unknown {
    return normalize(database.connection.prepare("SELECT * FROM projection_mcp_servers ORDER BY position").all());
  }

  it("(a) switch on, outside a transaction: calls go to Rust and match a TS-only copy", async () => {
    const ts = await open(newDir(), false);
    const rsDir = newDir();
    const rs = await open(rsDir, true);
    try {
      setMcpRust(null);
      const expected = work(ts);
      setMcpRust(rust);
      const actual = work(rs);
      for (const method of ["rows", "row", "save", "setEnabled", "remove"]) expect(calls).toContain(`db:mcp.${method}`);
      expect(normalize(actual)).toEqual(normalize(expected));
      expect(rows(rs)).toEqual(rows(ts));
    } finally {
      ts.close();
      rs.close();
    }
  });

  it("(b) switch on, inside a TS transaction: falls back to TS, no hang, rollback undoes the write", async () => {
    const dir = newDir();
    const database = await open(dir, true);
    try {
      const store = new McpServerStore(database, quiet);
      setMcpRust(rust);
      const started = Date.now();
      const rollback = new Error("undo");
      expect(() =>
        withTransaction(database.connection, () => {
          store.save(config("inside") as never);
          expect(store.list()).toHaveLength(1);
          throw rollback;
        }),
      ).toThrow(rollback);
      expect(calls).toEqual([]);
      expect(Date.now() - started).toBeLessThan(2_000);
      expect(store.list()).toEqual([]);
      expect(calls).toEqual(["db:mcp.rows"]);
    } finally {
      database.close();
    }
  });

  it("(c) switch off: every call stays in TS", async () => {
    const database = await open(newDir(), true);
    try {
      setMcpRust(null);
      work(database);
      expect(calls).toEqual([]);
    } finally {
      database.close();
    }
  });
});
