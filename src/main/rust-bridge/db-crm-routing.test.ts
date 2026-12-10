// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are plain JSON.
// CODEBOT_RUST_DB_CRM: the CRM store, its source store and its agent view call the Rust helper only when the switch is
// on AND the TS connection is not inside a transaction. (a) on, outside: the reads reach Rust and give what the
// TypeScript statements give on the same file, `setState` writes the same row; (b) on, inside a TS transaction (every
// CRM write): TS runs, no Rust call, no hang, rollback works; (c) off: nothing reaches Rust.
// "recorded CRM reads" writes the same script as a fixture (crates/db/tests/slices_a/crm.json) that
// `crates/db/tests/slices_a.rs` replays without Node: the seeded rows, then every `db:crm.q` / `db:crm.find` call with
// the rows the TypeScript statement gave. Run with CODEBOT_DB_WRITE_SLICE_FIXTURES=1 to write it; without it the test
// checks the file is current (this part needs no helper binary).
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { CrmChange } from "@codebot/contracts/ipc";
import { Effect } from "effect";
import { afterAll, afterEach, describe, expect, it, vi } from "vitest";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { CrmAgentView, type FindParts, findStatement } from "../../backend/crm/crm-agent-view";
import { CrmSourceStore } from "../../backend/crm/crm-source-store";
import { CrmStore, encodeCrmCursor } from "../../backend/crm/crm-store";
import type { AreaStatements } from "../../backend/database/area-statements";
import { setCrmRust } from "../../backend/database/crm-route";
import { databaseRow, databaseRows } from "../../backend/database/database-rows";
import { withTransaction } from "../../backend/database/sqlite-transaction";
import { createSyncRustDb, resolveMainDbBinary, type SyncRustDb } from "./db-sync";

// CRM ids come from `randomBytes(16)`: a counter here, so the recorded script is the same on every run.
const crmIds = vi.hoisted(() => ({ next: 0 }));
vi.mock("node:crypto", async (importOriginal) => {
  const original = await importOriginal<typeof import("node:crypto")>();
  return {
    ...original,
    randomBytes: (size: number) => Buffer.from(String(++crmIds.next).padStart(size * 2, "0"), "hex"),
  };
});

const binary = resolveMainDbBinary();
const FIXTURES = join(import.meta.dirname, "..", "..", "..", "crates", "db", "tests", "slices_a", "crm.json");
const PERSON = { kind: "person", id: "owner", name: "Owner" } as const;
const NOW = new Date("2026-06-15T12:00:00.000Z");

/** `setState` rounds: each starts from `SOURCE_START`, so a column the patch leaves alone shows too. One patch per
 * statement (`sourceState:<s|->:<k|->`). */
const SOURCE_START = {
  state: "error",
  errorCode: "permission",
  syncedAt: "2026-01-01T00:00:00.000Z",
  skipped: { currency: 9, interval: 9, limit: 9 },
} as const;
const SOURCE_PATCHES = [
  { state: "syncing", syncedAt: "2026-06-15T12:00:00.000Z", skipped: { currency: 1, interval: 2, limit: 3 } },
  { state: "ok", syncedAt: "2026-06-16T08:00:00.000Z" },
  { state: "syncing", skipped: { currency: 0, interval: 0, limit: 5 } },
  { state: "ok" },
] as const;

function id(result: unknown): string {
  const value = (result as { id?: unknown }).id;
  if (typeof value !== "string") throw new Error(`no id in ${JSON.stringify(result)}`);
  return value;
}

/** CRM data through the TS writes (each runs in `CrmStore.transaction`). */
function seed(store: CrmStore): { acme: string; beta: string; vip: string; source: string } {
  const apply = (change: CrmChange) => store.apply(change, PERSON);
  const vip = id(apply({ kind: "tag-create", label: "VIP" }));
  apply({ kind: "tag-create", label: "Late payer" });
  const trial = id(apply({ kind: "status-create", label: "Trial" }));
  const acme = id(
    apply({
      kind: "customer-create",
      customer: { name: "Acme GmbH", currency: "EUR", contactEmail: "Ada@Acme.example", tagIds: [vip] },
    }),
  );
  const beta = id(apply({ kind: "customer-create", customer: { name: "Beta Ltd", currency: "USD", statusId: trial } }));
  for (let index = 0; index < 4; index++)
    apply({ kind: "customer-create", customer: { name: `Customer ${index}`, currency: "USD", notes: `n${index}` } });
  const monthly = id(
    apply({
      kind: "plan-create",
      plan: { customerId: acme, name: "Support", amountMinor: 12_500, every: "month", startsOn: "2026-01-31" },
    }),
  );
  apply({ kind: "plan-end", planId: monthly, endsOn: "2026-09-30" });
  apply({
    kind: "payment-create",
    payment: { customerId: beta, label: "Consulting", amountMinor: 30_000, dueOn: "2026-06-01", method: "cash" },
  });
  apply({
    kind: "payment-create",
    payment: {
      customerId: beta,
      label: "Deposit",
      amountMinor: 5_000,
      dueOn: "2026-05-01",
      paidAt: "2026-05-02T09:30:00Z",
    },
  });
  apply({
    kind: "customer-update",
    customerId: acme,
    baseRevision: store.customerRecord(acme).revision,
    patch: { phone: "+90 555 000 00 00", notes: "met in Berlin" },
  });
  apply({ kind: "agent-access", agentIds: ["agent-1", "agent-2"] });
  apply({ kind: "private-fields", fields: ["notes", "phone"] });
  const view = new CrmAgentView(store);
  view.propose("agent-1", {
    threadId: "thread-1",
    reason: "Paid by wire",
    change: { kind: "customer-update", customerId: beta, patch: { contactName: "Bea" } },
  });
  const source = new CrmSourceStore(store).insert({
    kind: "stripe",
    testMode: true,
    accountLabel: "Test account",
    keyHint: "…1234",
  }).id;
  return { acme, beta, vip, source };
}

/** Every read of the three CRM modules that runs outside a TS transaction, each statement variant at least once
 * (the agent view's `plain` variants run when the test makes the dates private). */
function reads(store: CrmStore, ids: { acme: string; beta: string; vip: string; source: string }): unknown[] {
  const view = new CrmAgentView(store);
  const sources = new CrmSourceStore(store);
  const firstPayments = store.payments({ state: "open" });
  const openFrom = encodeCrmCursor(["2026-03-01", 1]);
  const paidBefore = encodeCrmCursor(["2027-01-01T00:00:00Z", 999]);
  const results: unknown[] = [
    store.overview(),
    store.customers({}),
    store.customers({ after: 2 }),
    store.customer(ids.acme),
    store.customerRecord(ids.beta),
    store.payments({ state: "open" }),
    store.payments({ state: "paid" }),
    store.payments({ state: "open", customerId: ids.acme }),
    store.activity({ customerId: ids.acme }),
    store.tags(),
    store.statuses(),
    store.privateFields(),
    store.sources(),
    store.source(ids.source),
    store.hasAgentAccess("agent-1"),
    store.hasAgentAccess("nobody"),
    store.tagIdsOf(ids.acme),
    store.tag(ids.vip),
    store.status("lead"),
    sources.openRefs(ids.source),
    store.payments({ state: "paid", customerId: ids.beta }),
    store.payments({ state: "open", after: openFrom }),
    store.payments({ state: "open", customerId: ids.acme, after: openFrom }),
    store.payments({ state: "paid", after: paidBefore }),
    store.payments({ state: "paid", customerId: ids.beta, after: paidBefore }),
    attempt(() => view.find("agent-1", {})),
    attempt(() => view.find("agent-1", { query: "acme" })),
    attempt(() => view.find("agent-1", { query: "#2" })),
    attempt(() => view.find("agent-1", { query: "berlin" })),
    attempt(() => view.find("agent-1", { payment: "late" })),
    attempt(() => view.find("agent-1", { payment: "open", limit: 1 })),
    attempt(() => view.find("agent-1", { status: "Trial" })),
    attempt(() => view.find("agent-1", { tag: "vip", cursor: "0" })),
    attempt(() => view.customer("agent-1", ids.acme)),
    attempt(() => view.customer("agent-1", ids.beta)),
    attempt(() => view.payments("agent-1", { state: "open" })),
    attempt(() => view.payments("agent-1", { state: "open", customerId: ids.acme })),
    attempt(() => view.payments("agent-1", { state: "late" })),
    attempt(() => view.payments("agent-1", { state: "late", customerId: ids.beta })),
    attempt(() => view.payments("agent-1", { state: "open", limit: 1 })),
    attempt(() => view.payments("agent-1", { state: "open", cursor: openFrom })),
    attempt(() => view.payments("agent-1", { state: "open", customerId: ids.acme, cursor: openFrom })),
    attempt(() => view.payments("agent-1", { state: "late", cursor: encodeCrmCursor(["2026-01-01", 0]) })),
    attempt(() =>
      view.payments("agent-1", { state: "late", customerId: ids.beta, cursor: encodeCrmCursor(["2026-01-01", 0]) }),
    ),
  ];
  const next = (firstPayments as { next: string | null }).next;
  if (next !== null) results.push(store.payments({ state: "open", after: next }));
  const firstActivity = store.activity({ customerId: ids.acme }) as { activity: { createdAt: string; id: string }[] };
  expect(firstActivity.activity.length).toBeGreaterThan(1);
  const newest = firstActivity.activity[0];
  if (newest !== undefined)
    results.push(store.activity({ customerId: ids.acme, after: encodeCrmCursor([newest.createdAt, newest.id]) }));
  for (const missing of [
    () => store.customer("nobody"),
    () => store.plan("nobody"),
    () => store.payment("nobody"),
    () => store.tag("nobody"),
    () => store.status("nobody"),
  ])
    results.push(errorOf(missing));
  return results;
}

function attempt<T>(run: () => T): T | { error: string } {
  try {
    return run();
  } catch (error) {
    return { error: error instanceof Error ? error.message : String(error) };
  }
}

function errorOf(run: () => unknown): string {
  try {
    run();
    return "no error";
  } catch (error) {
    return error instanceof Error ? error.message : String(error);
  }
}

describe.skipIf(!existsSync(binary))("CRM routing rule (CODEBOT_RUST_DB_CRM)", () => {
  const dirs: string[] = [];
  let helper: SyncRustDb | undefined;
  let calls: string[] = [];
  const ops = new Set<string>();
  const rust = {
    call: <T>(method: string, params?: unknown): T => {
      calls.push(method);
      const op = (params as { op?: unknown } | undefined)?.op;
      ops.add(typeof op === "string" ? op : method);
      if (!helper) throw new Error("no helper");
      return helper.call<T>(method, params);
    },
  };

  afterEach(() => {
    setCrmRust(null);
    calls = [];
  });

  afterAll(() => {
    helper?.close();
    for (const dir of dirs) rmSync(dir, { recursive: true, force: true });
  });

  async function open(withHelper: boolean): Promise<CodeBotDatabase> {
    const dir = mkdtempSync(join(tmpdir(), "codebot-crm-route-"));
    dirs.push(dir);
    if (withHelper) {
      helper?.close();
      helper = createSyncRustDb({ binary, env: { CODEBOT_USER_DATA: dir, CODEBOT_RUST_DB_CRM: "1" } });
      helper.call("db:init", { userData: dir, appVersion: "test" });
    }
    const database = new CodeBotDatabase(dir);
    await Effect.runPromise(database.initialize());
    return database;
  }

  it("(a) on, outside a transaction: the reads run on Rust and equal the TypeScript statements", async () => {
    const database = await open(true);
    const store = new CrmStore({ database, now: () => NOW });
    const ids = seed(store);
    const ts = reads(store, ids);
    expect(calls).toEqual([]);

    setCrmRust(rust);
    const onRust = reads(store, ids);
    expect(onRust).toEqual(ts);
    expect(new Set(calls)).toEqual(new Set(["db:crm.q", "db:crm.find"]));

    // setState: each of its four statements writes the same row whether Rust or TypeScript runs it.
    const sources = new CrmSourceStore(store);
    for (const patch of SOURCE_PATCHES) {
      setCrmRust(null);
      sources.setState(ids.source, SOURCE_START);
      setCrmRust(rust);
      calls = [];
      expect(sources.setState(ids.source, patch)).toBe(true);
      expect(calls).toEqual(["db:crm.q"]);
      const written = store.source(ids.source);
      setCrmRust(null);
      sources.setState(ids.source, SOURCE_START);
      sources.setState(ids.source, patch);
      expect(store.source(ids.source)).toEqual(written);
    }
    setCrmRust(rust);
    calls = [];
    expect(sources.setState("nobody", { state: "ok" })).toBe(false);
    expect(calls).toEqual(["db:crm.q"]);

    // Dates private: the agent view switches to its `plain` statements and to the number cursor.
    setCrmRust(null);
    store.apply({ kind: "private-fields", fields: ["notes", "phone", "dates"] }, PERSON);
    const tsPlain = reads(store, ids);
    setCrmRust(rust);
    calls = [];
    expect(reads(store, ids)).toEqual(tsPlain);
    expect(new Set(calls)).toEqual(new Set(["db:crm.q", "db:crm.find"]));
    // Every statement of `crates/db/src/crm.rs` ran on Rust at least once (`agentPayments:l:*:*:plain` cannot run:
    // the view refuses a late list when the dates are private).
    const variants = (prefix: string, ...parts: string[][]): string[] =>
      parts.reduce((names, part) => names.flatMap((name) => part.map((p) => `${name}:${p}`)), [prefix]);
    expect([...ops].sort()).toEqual(
      [
        ...["customerRecord", "customer", "plan", "payment", "status", "tag", "statuses", "tags", "privateFields"],
        "sources",
        ...["source", "hasAgentAccess", "tagIdsOf", "pendingProposals", "agentIds", "customersPage", "openRefs"],
        ...["customerActivity", "db:crm.find"],
        ...variants("paymentsPage", ["open", "paid"], ["c", "-"], ["a", "-"]),
        ...variants("activityPage", ["a", "-"]),
        ...variants("sourceState", ["s", "-"], ["k", "-"]),
        ...variants("customerPayments", ["open", "paid"], ["dates", "plain"]),
        ...variants("agentPayments", ["l", "-"], ["c", "-"], ["d", "-"], ["dates"]),
        ...variants("agentPayments", ["-"], ["c", "-"], ["n", "-"], ["plain"]),
      ].sort(),
    );
    database.close();
  });

  it("(b) on, inside a TS transaction: TypeScript runs the statements, rollback works", async () => {
    const database = await open(true);
    const store = new CrmStore({ database, now: () => NOW });
    const ids = seed(store);
    const baseRevision = store.customerRecord(ids.beta).revision;
    setCrmRust(rust);
    calls = [];
    // Every CRM write is a TS transaction that reads too: no Rust call, no wait on the lock.
    store.apply(
      { kind: "customer-update", customerId: ids.beta, baseRevision, patch: { domain: "beta.example" } },
      PERSON,
    );
    expect(calls).toEqual([]);
    const before = store.customerRecord(ids.beta);
    calls = [];
    expect(() =>
      withTransaction(database.connection, () => {
        expect(store.customerRecord(ids.beta).domain).toBe("beta.example");
        new CrmSourceStore(store).setState(ids.source, { state: "syncing" });
        database.connection.prepare("UPDATE crm_customers SET domain = 'x' WHERE customer_id = ?").run(ids.beta);
        throw new Error("roll back");
      }),
    ).toThrow("roll back");
    expect(calls).toEqual([]);
    expect(store.customerRecord(ids.beta)).toEqual(before);
    expect(calls).toEqual(["db:crm.q"]);
    database.close();
  });

  it("(c) off: nothing reaches Rust", async () => {
    const database = await open(false);
    const store = new CrmStore({ database, now: () => NOW });
    const ids = seed(store);
    reads(store, ids);
    new CrmSourceStore(store).setState(ids.source, { state: "ok" });
    expect(calls).toEqual([]);
    database.close();
  });
});

type Step =
  | { kind: "sql"; sql: string; params: (string | number | null)[] }
  | { kind: "call"; method: string; params: unknown; result: unknown }
  | { kind: "dump"; tables: Record<string, unknown[]> };

/** In the order of their foreign keys; the replay writes the TS rows again (`OR REPLACE`: the migration adds statuses). */
const CRM_TABLES = [
  "crm_counters",
  "crm_statuses",
  "crm_sources",
  "crm_source_ignored",
  "crm_customers",
  "crm_tags",
  "crm_customer_tags",
  "crm_plans",
  "crm_payments",
  "crm_activity",
  "crm_proposals",
  "crm_private_fields",
  "crm_agent_access",
];

const plain = <T>(value: T): T => JSON.parse(JSON.stringify(value ?? null));

/** The CRM reads of the routing test as a script: what TypeScript sent and what its statement returned. */
async function recordCrmReads(): Promise<{ name: string; steps: Step[] }> {
  crmIds.next = 0;
  const dir = mkdtempSync(join(tmpdir(), "codebot-crm-record-"));
  const database = new CodeBotDatabase(dir);
  await Effect.runPromise(database.initialize());
  try {
    const store = new CrmStore({ database, now: () => NOW });
    const ids = seed(store);
    const connection = database.connection;
    const steps: Step[] = [];
    for (const table of CRM_TABLES)
      for (const row of connection.prepare(`SELECT * FROM ${table}`).all()) {
        const columns = Object.keys(row);
        steps.push({
          kind: "sql",
          sql: `INSERT OR REPLACE INTO ${table} (${columns.join(", ")}) VALUES (${columns.map(() => "?").join(", ")})`,
          params: plain(Object.values(row)) as (string | number | null)[],
        });
      }
    const call = (method: string, params: unknown, result: unknown): void => {
      steps.push({ kind: "call", method, params: plain(params), result: plain(result) });
    };
    // The TS statements, each call written down with the arguments the Rust catalogue gets.
    const recording: AreaStatements = {
      all: (op, sql, args, rustArgs = args) => {
        const rows = connection.prepare(sql).all(...args);
        call("db:crm.q", { op, args: rustArgs }, rows);
        return databaseRows(rows);
      },
      get: (op, sql, args, rustArgs = args) => {
        const row = connection.prepare(sql).get(...args);
        call("db:crm.q", { op, args: rustArgs }, row);
        return databaseRow(row);
      },
      exec: (op, sql, args, rustArgs = args) => {
        const changes = Number(connection.prepare(sql).run(...args).changes);
        call("db:crm.q", { op, args: rustArgs }, changes);
        return changes;
      },
    };
    (store as { sql: AreaStatements }).sql = recording;
    setCrmRust({
      call: <T>(method: string, params?: unknown): T => {
        if (method !== "db:crm.find") throw new Error(`unexpected ${method}`);
        const statement = findStatement(params as FindParts);
        const rows = connection.prepare(statement.sql).all(...statement.values);
        call(method, params, rows);
        return rows as T;
      },
    });
    reads(store, ids);
    const sources = new CrmSourceStore(store);
    const sourceRow = (): void => {
      steps.push({
        kind: "dump",
        tables: { crm_sources: plain(connection.prepare("SELECT * FROM crm_sources").all()) },
      });
    };
    for (const patch of SOURCE_PATCHES) {
      sources.setState(ids.source, SOURCE_START);
      sources.setState(ids.source, patch);
      sourceRow();
    }
    sources.setState("nobody", { state: "ok" });
    // Dates private: the agent view's `plain` statements and number cursor.
    const hide = "INSERT INTO crm_private_fields (field) VALUES ('dates')";
    connection.prepare(hide).run();
    steps.push({ kind: "sql", sql: hide, params: [] });
    reads(store, ids);
    return { name: "crm-reads", steps };
  } finally {
    setCrmRust(null);
    database.close();
    rmSync(dir, { recursive: true, force: true });
  }
}

describe("recorded CRM reads for the Rust replay (crates/db/tests/slices_a/crm.json)", () => {
  it("are current (or are written with CODEBOT_DB_WRITE_SLICE_FIXTURES=1)", async () => {
    const scenarios = [await recordCrmReads()];
    const text = `${JSON.stringify(scenarios, null, 1)}\n`;
    if (process.env.CODEBOT_DB_WRITE_SLICE_FIXTURES === "1") {
      writeFileSync(FIXTURES, text);
      return;
    }
    expect(JSON.parse(readFileSync(FIXTURES, "utf8"))).toEqual(JSON.parse(text));
  });
});
