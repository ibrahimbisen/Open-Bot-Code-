// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are plain JSON.
// CODEBOT_RUST_DB_CRM: the CRM store, its source store and its agent view call the Rust helper only when the switch is
// on AND the TS connection is not inside a transaction. (a) on, outside: the reads reach Rust and give what the
// TypeScript statements give on the same file, `setState` writes the same row; (b) on, inside a TS transaction (every
// CRM write): TS runs, no Rust call, no hang, rollback works; (c) off: nothing reaches Rust.
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { CrmChange } from "@codebot/contracts/ipc";
import { Effect } from "effect";
import { afterAll, afterEach, describe, expect, it } from "vitest";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { CrmAgentView } from "../../backend/crm/crm-agent-view";
import { CrmSourceStore } from "../../backend/crm/crm-source-store";
import { CrmStore } from "../../backend/crm/crm-store";
import { setCrmRust } from "../../backend/database/crm-route";
import { withTransaction } from "../../backend/database/sqlite-transaction";
import { createSyncRustDb, resolveMainDbBinary, type SyncRustDb } from "./db-sync";

const binary = resolveMainDbBinary();
const PERSON = { kind: "person", id: "owner", name: "Owner" } as const;
const NOW = new Date("2026-06-15T12:00:00.000Z");

describe.skipIf(!existsSync(binary))("CRM routing rule (CODEBOT_RUST_DB_CRM)", () => {
  const dirs: string[] = [];
  let helper: SyncRustDb | undefined;
  let calls: string[] = [];
  const rust = {
    call: <T>(method: string, params?: unknown): T => {
      calls.push(method);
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
    const beta = id(
      apply({ kind: "customer-create", customer: { name: "Beta Ltd", currency: "USD", statusId: trial } }),
    );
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

  /** Every read of the three CRM modules that runs outside a TS transaction. */
  function reads(store: CrmStore, ids: { acme: string; beta: string; vip: string; source: string }): unknown[] {
    const view = new CrmAgentView(store);
    const sources = new CrmSourceStore(store);
    const firstPayments = store.payments({ state: "open" });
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
      sources.openRefs(ids.source),
      view.find("agent-1", {}),
      view.find("agent-1", { query: "acme" }),
      view.find("agent-1", { query: "#2" }),
      view.find("agent-1", { query: "berlin" }),
      view.find("agent-1", { payment: "late" }),
      view.find("agent-1", { payment: "open", limit: 1 }),
      view.find("agent-1", { status: "Trial" }),
      view.find("agent-1", { tag: "vip", cursor: "0" }),
      view.customer("agent-1", ids.acme),
      view.customer("agent-1", ids.beta),
      view.payments("agent-1", { state: "open" }),
      view.payments("agent-1", { state: "late", customerId: ids.beta }),
      view.payments("agent-1", { state: "open", limit: 1 }),
    ];
    const next = (firstPayments as { next: string | null }).next;
    if (next !== null) results.push(store.payments({ state: "open", after: next }));
    const firstView = view.payments("agent-1", { state: "open", limit: 1 }) as { next?: string };
    if (firstView.next !== undefined)
      results.push(view.payments("agent-1", { state: "open", limit: 1, cursor: firstView.next }));
    const firstActivity = store.activity({ customerId: ids.acme }) as { activity: { createdAt: string; id: string }[] };
    expect(firstActivity.activity.length).toBeGreaterThan(1);
    for (const missing of [() => store.customer("nobody"), () => store.plan("nobody"), () => store.payment("nobody")])
      results.push(errorOf(missing));
    return results;
  }

  function errorOf(run: () => unknown): string {
    try {
      run();
      return "no error";
    } catch (error) {
      return error instanceof Error ? error.message : String(error);
    }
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

    // setState: the same row whether Rust or TypeScript writes it.
    const sources = new CrmSourceStore(store);
    const patch = {
      state: "error",
      errorCode: "permission",
      syncedAt: "2026-06-15T12:00:00.000Z",
      skipped: { currency: 1, interval: 2, limit: 3 },
    } as const;
    calls = [];
    expect(sources.setState(ids.source, patch)).toBe(true);
    expect(sources.setState("nobody", { state: "ok" })).toBe(false);
    expect(calls).toEqual(["db:crm.q", "db:crm.q"]);
    const written = store.source(ids.source);
    setCrmRust(null);
    sources.setState(ids.source, { state: "ok" });
    sources.setState(ids.source, patch);
    expect(store.source(ids.source)).toEqual(written);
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
