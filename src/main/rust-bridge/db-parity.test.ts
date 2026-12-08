// @vitest-environment node
// Makes the schema-parity fixtures for the Rust database layer (crates/db/tests/parity/fixtures.json).
// Run with CODEBOT_DB_WRITE_FIXTURES=1 (Node 22+). Without it the test only checks the file is current.
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import type { DatabaseSync, SQLOutputValue } from "node:sqlite";
import { describe, expect, it } from "vitest";
import { migrateCodeBotDatabase } from "../../backend/codebot-database-schema";
import {
  buildDatabaseAtVersion,
  buildReleasedDatabase,
  HARNESS_APPLIED_AT,
  openHarnessDatabase,
  releasedDatabaseCases,
  seedEveryTable,
} from "../../backend/migration-harness";
import { migrateProjectTables } from "../../backend/projects/project-schema";

const FIXTURES = join(import.meta.dirname, "..", "..", "..", "crates", "db", "tests", "parity", "fixtures.json");

interface Dump {
  objects: { type: string; name: string; sql: string }[];
  rows: Record<string, { columns: string[]; rows: string[][] }>;
}

function rowsOf(db: DatabaseSync, sql: string): Record<string, SQLOutputValue>[] {
  return db.prepare(sql).all();
}

/** Every user object with its exact stored SQL, and every row as SQL literals (`quote()`), sorted. */
function dump(db: DatabaseSync): Dump {
  const hidden = new Set(
    rowsOf(db, "SELECT name FROM pragma_table_list WHERE type IN ('shadow', 'virtual')").map((row) => String(row.name)),
  );
  const virtual = new Set(
    rowsOf(db, "SELECT name FROM pragma_table_list WHERE type = 'virtual'").map((r) => String(r.name)),
  );
  const objects = rowsOf(
    db,
    "SELECT type, name, sql FROM sqlite_master WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY rowid",
  )
    .filter((row) => !(row.type === "table" && hidden.has(String(row.name)) && !virtual.has(String(row.name))))
    .map((row) => ({ type: String(row.type), name: String(row.name), sql: String(row.sql) }));
  const rows: Dump["rows"] = {};
  for (const object of objects) {
    if (object.type !== "table" || hidden.has(object.name)) continue;
    const columns = rowsOf(db, `PRAGMA table_xinfo("${object.name}")`)
      .filter((column) => Number(column.hidden) === 0)
      .map((column) => String(column.name));
    const select = columns.map((column, index) => `quote("${column}") AS c${index}`).join(", ");
    const data = rowsOf(db, `SELECT ${select} FROM "${object.name}"`)
      .map((row) => columns.map((_, index) => String(row[`c${index}`])))
      .sort((a, b) => JSON.stringify(a).localeCompare(JSON.stringify(b)));
    rows[object.name] = { columns, rows: data };
  }
  return { objects, rows };
}

const RELEASE_TAGS = ["v0.1.12", "v0.3.0", "v0.17.0", "v0.45.0", "v0.77.0"];
const VERSIONS = [8, 13, 32, 46, 63];

interface Case {
  name: string;
  before: Dump | null;
  after: Dump;
  appliedAt: string;
}

function upgrade(db: DatabaseSync): void {
  migrateCodeBotDatabase(db, { appliedAt: HARNESS_APPLIED_AT });
  migrateProjectTables(db, { appliedAt: HARNESS_APPLIED_AT });
}

function buildCases(): Case[] {
  const cases: Case[] = [];
  const fresh = openHarnessDatabase();
  upgrade(fresh);
  cases.push({ name: "fresh install", before: null, after: dump(fresh), appliedAt: HARNESS_APPLIED_AT });

  const released = releasedDatabaseCases().filter((entry) =>
    RELEASE_TAGS.some((tag) => entry.name.startsWith(`${tag} `)),
  );
  type Build = (db: DatabaseSync) => void;
  const builders: [string, Build][] = [];
  for (const entry of released) {
    builders.push([`released ${entry.name}`, (db) => buildReleasedDatabase(db, entry)]);
  }
  for (const version of VERSIONS) {
    builders.push([`built at version ${version}`, (db) => buildDatabaseAtVersion(db, version)]);
  }

  for (const [name, build] of builders) {
    for (const seeded of [false, true]) {
      const db = openHarnessDatabase();
      build(db);
      if (seeded) seedEveryTable(db);
      const before = dump(db);
      upgrade(db);
      cases.push({
        name: `${name}${seeded ? " with rows" : ""}`,
        before,
        after: dump(db),
        appliedAt: HARNESS_APPLIED_AT,
      });
      db.close();
    }
  }
  cases.push(...customCases());
  return cases;
}

const U1 = "11111111-1111-4111-8111-111111111111";
const U2 = "22222222-2222-4222-9222-222222222222";
const U3 = "33333333-3333-4333-a333-333333333333";
const U4 = "44444444-4444-4444-b444-444444444444";

function agentJson(id: string, workspacePath: string, seed: string): string {
  return JSON.stringify({
    id,
    name: `Agent ${id}`,
    workspacePath,
    avatarSeed: seed,
    note: `works in ${workspacePath}`,
  });
}

/** Targeted data for the migrations that do more than DDL: 13 (id rewrite), 32 (memory selection), 8 (history compaction). */
function customCases(): Case[] {
  const out: Case[] = [];
  const run = (name: string, build: (db: DatabaseSync) => void): void => {
    const db = openHarnessDatabase();
    build(db);
    const before = dump(db);
    upgrade(db);
    out.push({ name, before, after: dump(db), appliedAt: HARNESS_APPLIED_AT });
    db.close();
  };

  run("custom: agent id rewrite (migration 13)", (db) => {
    buildDatabaseAtVersion(db, 12);
    db.exec("PRAGMA foreign_keys = OFF");
    const agent = db.prepare(
      "INSERT INTO projection_agents (agent_id, thread_id, model, updated_at, sort_order, agent_json, last_event_sequence) VALUES (?, ?, 'm', '2026-01-01T00:00:00.000Z', ?, ?, 1)",
    );
    agent.run(`bot-${U1}`, `bot-${U1}`, 1, agentJson(`bot-${U1}`, `/Users/me/CodeBot/Bots/bot-${U1}`, `bot-${U1}`));
    agent.run(`bot-${U2}`, null, 2, agentJson(`bot-${U2}`, `/Users/me/CodeBot/Bots/bot-${U2}`, `agent-${U2}`));
    agent.run("bot-research", null, 3, agentJson("bot-research", "/x/y", "bot-research"));
    agent.run(`bot-${U3}`, null, 4, agentJson(`bot-${U3}`, "/z", `bot-${U3}`));
    agent.run(`agent-${U3}`, null, 5, agentJson(`agent-${U3}`, "/z2", `agent-${U3}`));
    const windowsPath = `C:\\Users\\me\\CodeBot\\Bots\\bot-${U4}`;
    agent.run(`bot-${U4}`, null, 6, agentJson(`bot-${U4}`, windowsPath, `bot-${U4}`));
    db.prepare(
      "INSERT INTO projection_threads (thread_id, agent_id, title, active_turn_id, created_at, updated_at, last_event_sequence) VALUES (?, ?, 'T', NULL, '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z', 1)",
    ).run(`bot-${U1}`, `bot-${U1}`);
    const memory = db.prepare(
      "INSERT INTO projection_agent_memories (memory_id, agent_id, text, normalized_text, origin, source_turn_id, created_at, updated_at, last_event_sequence) VALUES (?, ?, ?, ?, 'manual', NULL, '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z', 1)",
    );
    memory.run("m1", `bot-${U1}`, `see bot-${U1}`, `see bot-${U1}`);
    memory.run("m2", `bot-${U1}`, `see agent-${U1}`, `see agent-${U1}`);
    db.prepare(
      "INSERT INTO orchestration_events (event_id, command_id, aggregate_type, aggregate_id, event_type, occurred_at, payload_json) VALUES ('e1', 'c1', 'agent', ?, 'agent.updated', '2026-01-01T00:00:00.000Z', ?)",
    ).run(
      `bot-${U1}`,
      JSON.stringify({ agent: JSON.parse(agentJson(`bot-${U1}`, `/Users/me/CodeBot/Bots/bot-${U1}`, `bot-${U1}`)) }),
    );
    db.exec("PRAGMA foreign_keys = ON");
  });

  run("custom: memory selection (migration 32)", (db) => {
    buildDatabaseAtVersion(db, 31);
    const memory = db.prepare(
      "INSERT INTO projection_agent_memories (memory_id, agent_id, text, normalized_text, origin, source_turn_id, created_at, updated_at, last_event_sequence) VALUES (?, 'a1', ?, ?, ?, NULL, '2026-01-01T00:00:00.000Z', ?, 1)",
    );
    for (let index = 0; index < 40; index += 1) {
      const text = `memory ${index} ${"界x".repeat(60)}`;
      memory.run(
        `mem-${String(index).padStart(2, "0")}`,
        text,
        text,
        index % 3 === 0 ? "manual" : "automatic",
        `2026-01-01T00:00:${String(index).padStart(2, "0")}.000Z`,
      );
    }
    const other = "short note";
    memory.run("other-1", other, other, "manual", "2026-02-01T00:00:00.000Z");
  });

  run("custom: pre-v8 history compaction (migration 8)", (db) => {
    const released = releasedDatabaseCases().find((entry) => entry.name.startsWith("v0.2.1 new install"));
    if (!released) throw new Error("v0.2.1 case missing");
    buildReleasedDatabase(db, released);
    db.exec("PRAGMA foreign_keys = OFF");
    const event = db.prepare(
      "INSERT INTO orchestration_events (event_id, command_id, aggregate_type, aggregate_id, event_type, occurred_at, payload_json) VALUES (?, ?, ?, ?, ?, '2026-01-01T00:00:00.000Z', ?)",
    );
    const receipt = db.prepare(
      "INSERT INTO orchestration_command_receipts (command_id, accepted_at, first_sequence, last_sequence, result_json) VALUES (?, '2026-01-01T00:00:00.000Z', 1, 1, '{}')",
    );
    for (let index = 0; index < 3; index += 1) {
      event.run(
        `ev-${index}`,
        `cmd-${index}`,
        "thread",
        "thread-1",
        "conversation.snapshot-updated",
        JSON.stringify({
          snapshot: { messages: [index] },
          detail: { n: index, text: "界" },
          recovery: { keep: true, turnProviderSessionIds: { old: "x" } },
        }),
      );
      receipt.run(`cmd-${index}`);
    }
    event.run("ev-m1", "cmd-m1", "mailbox", "mailbox", "mailbox.updated", JSON.stringify({ a: 1 }));
    event.run("ev-m2", "cmd-m2", "mailbox", "mailbox", "mailbox.updated", JSON.stringify({ a: 2 }));
    receipt.run("cmd-m1");
    receipt.run("cmd-m2");
    db.exec("PRAGMA foreign_keys = ON");
  });
  return out;
}

type PackedObject = [string, string, number];
interface PackedDump {
  objects: PackedObject[];
  rows: Dump["rows"];
}
interface Packed {
  sql: string[];
  cases: { name: string; before: PackedDump | null; after: PackedDump; appliedAt: string }[];
}

/** Objects share their SQL text through `sql[]` (fixtures stay small): `objects` become [type, name, index]. */
function compact(cases: Case[]): Packed {
  const sql: string[] = [];
  const intern = (text: string): number => {
    const found = sql.indexOf(text);
    if (found >= 0) return found;
    sql.push(text);
    return sql.length - 1;
  };
  const pack = (dumped: Dump): PackedDump => ({
    objects: dumped.objects.map((object): PackedObject => [object.type, object.name, intern(object.sql)]),
    rows: Object.fromEntries(Object.entries(dumped.rows).filter(([, table]) => table.rows.length > 0)),
  });
  return {
    sql,
    cases: cases.map((entry) => ({
      name: entry.name,
      before: entry.before && pack(entry.before),
      after: pack(entry.after),
      appliedAt: entry.appliedAt,
    })),
  };
}

function freshObjects(packed: Packed): (string | undefined)[][] {
  return (packed.cases[0]?.after.objects ?? []).map(([type, name, index]) => [type, name, packed.sql[index]]);
}

describe("Rust database parity fixtures", () => {
  it("are current", () => {
    if (process.env.CODEBOT_DB_WRITE_FIXTURES === "1") {
      writeFileSync(FIXTURES, `${JSON.stringify(compact(buildCases()))}\n`);
      return;
    }
    const stored: Packed = JSON.parse(readFileSync(FIXTURES, "utf8"));
    expect(stored.cases.length).toBeGreaterThan(10);
    const fresh = openHarnessDatabase();
    upgrade(fresh);
    const now = compact([{ name: "fresh install", before: null, after: dump(fresh), appliedAt: HARNESS_APPLIED_AT }]);
    expect(freshObjects(stored)).toEqual(freshObjects(now));
  });
});
