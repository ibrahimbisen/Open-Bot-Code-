// @vitest-environment node
// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: replies are plain JSON.
// biome-ignore-all lint/plugin: results cross the bridge as generic JSON.
// CODEBOT_RUST_DB_ROUTINEEXTRAS: the routine flow store and the routine result store call the Rust helper only when
// the switch is on AND the TS connection is not inside a transaction. (a) on, outside: calls reach Rust and results
// and tables equal a TS-only copy; (b) on, inside a TS transaction: TS runs, no Rust call, no hang, rollback works;
// (c) off; (d) a writer that changes the links between the read and the write makes Rust answer a conflict and TS retry.
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { afterAll, afterEach, describe, expect, it } from "vitest";
import { CodeBotDatabase } from "../../backend/codebot-database";
import { setRoutineExtrasRust } from "../../backend/database/routine-extras-route";
import { withTransaction } from "../../backend/database/sqlite-transaction";
import { RoutineFlowStore } from "../../backend/routine-flows/routine-flow-store";
import { type RoutineResultPendingRun, RoutineResultStore } from "../../backend/routine-results/routine-result-store";
import { createSyncRustDb, resolveMainDbBinary, type SyncRustDb } from "./db-sync";

const binary = resolveMainDbBinary();
const T0 = "2026-10-01T08:00:00.000Z";

const SEED = `
  INSERT INTO projection_agent_routines (routine_id, agent_id, name, instruction, active, timezone, created_at, updated_at, last_event_sequence)
    VALUES ('r1', 'owner', 'Nightly', 'Do it', 1, 'UTC', '${T0}', '${T0}', 1);
  INSERT INTO projection_messaging_connections (connection_id, platform, workspace_id, workspace_name, enabled, created_at, updated_at)
    VALUES ('c1', 'slack', 'ws', 'Work', 1, '${T0}', '${T0}');
  INSERT INTO projection_routine_runs
    (run_id, routine_id, agent_id, trigger_id, run_kind, scheduled_for, routine_name, instruction, delivery_id, status, error, created_at, updated_at, last_event_sequence)
    VALUES ('run1', 'r1', 'owner', NULL, 'manual', '${T0}', 'Nightly', 'Do it', NULL, 'succeeded', NULL, '${T0}', '2026-10-01T09:00:00.000Z', 1),
           ('run2', 'r1', 'owner', NULL, 'manual', '${T0}', 'Nightly', 'Do it', NULL, 'running', NULL, '${T0}', '2026-10-01T09:30:00.000Z', 1),
           ('run3', 'r1', 'owner', NULL, 'manual', '${T0}', 'Nightly', 'Do it', NULL, 'succeeded', NULL, '${T0}', '2026-10-01T10:00:00.000Z', 1),
           ('run-quiet', 'r1', 'owner', NULL, 'manual', '${T0}', 'Nightly', 'Do it', NULL, 'failed', NULL, '${T0}', '2026-10-01T10:30:00.000Z', 1);
`;

describe.skipIf(!existsSync(binary))("routine extras routing rule (CODEBOT_RUST_DB_ROUTINEEXTRAS)", () => {
  const dirs: string[] = [];
  let helper: SyncRustDb;
  let calls: string[] = [];
  let beforeCall: ((method: string) => void) | null = null;
  const rust = {
    call: <T>(method: string, params?: unknown): T => {
      calls.push(method);
      beforeCall?.(method);
      return helper.call<T>(method, params);
    },
  };

  const newDir = () => {
    const dir = mkdtempSync(join(tmpdir(), "codebot-routineextras-route-"));
    dirs.push(dir);
    return dir;
  };

  afterEach(() => {
    setRoutineExtrasRust(null);
    calls = [];
    beforeCall = null;
  });

  afterAll(() => {
    helper?.close();
    for (const dir of dirs) rmSync(dir, { recursive: true, force: true });
  });

  async function open(dir: string, withHelper: boolean): Promise<CodeBotDatabase> {
    if (withHelper) {
      helper?.close();
      helper = createSyncRustDb({ binary, env: { CODEBOT_USER_DATA: dir, CODEBOT_RUST_DB_ROUTINEEXTRAS: "1" } });
      helper.call("db:init", { userData: dir, appVersion: "test" });
    }
    const database = new CodeBotDatabase(dir);
    await Effect.runPromise(database.initialize());
    database.connection.exec(SEED);
    return database;
  }

  function attempt<T>(run: () => T): T | string {
    try {
      return run();
    } catch (caught) {
      return (caught as Error).message;
    }
  }

  function linkId(links: readonly { id: string }[], index: number): string {
    const link = links[index];
    if (!link) throw new Error(`no link ${index}`);
    return link.id;
  }

  function ids(): () => string {
    let counter = 0;
    return () => `id-${String(++counter).padStart(3, "0")}`;
  }

  function work(database: CodeBotDatabase): unknown[] {
    const flow = new RoutineFlowStore({ database, createId: ids() });
    const results = new RoutineResultStore(database);
    const owner = (routineId: string) => flow.routineOwner(routineId);
    const links = [
      flow.createLink("owner", { routineId: "r1", fromAgentId: "owner", toAgentId: "a" }, T0),
      flow.createLink("owner", { routineId: "r1", fromAgentId: "a", toAgentId: "b", instruction: " pass it " }, T0),
      flow.createLink("owner", { routineId: "r1", fromAgentId: "owner", toAgentId: "c" }, T0),
    ];
    const problems = [
      attempt(() => flow.createLink("owner", { routineId: "r1", fromAgentId: "a", toAgentId: "owner" }, T0)),
      attempt(() => flow.createLink("owner", { routineId: "r1", fromAgentId: "a", toAgentId: "b" }, T0)),
      attempt(() => flow.createLink("owner", { routineId: "r1", fromAgentId: "x", toAgentId: "y" }, T0)),
    ];
    const updated = flow.updateLinkInstruction(linkId(links, 0), "  first  ");
    flow.savePosition("owner", "a", 1.5, 2, T0);
    flow.savePosition("owner", "b", 3, 4, T0);
    flow.savePosition("owner", "a", 10, 20, "2026-10-02T00:00:00.000Z");
    flow.removePosition("owner", "b");
    const step = flow.addStep({ runId: "run1", agentId: "owner", input: "start", status: "running" }, T0);
    const ignored = flow.addStep({ runId: "run1", agentId: "owner", input: "again", status: "succeeded" }, T0);
    if (step) flow.attachDelivery(step.id, "delivery-1", T0);
    const settled = step
      ? [flow.settleStep(step.id, "succeeded", "answer", null, T0), flow.settleStep(step.id, "failed", null, "x", T0)]
      : [];
    const reads = [
      flow.linksForRoutines(["r1", "none"]),
      flow.linksForRoutines([]),
      flow.link(linkId(links, 1)),
      flow.link("missing"),
      flow.routineIdsTouching("a"),
      flow.positions("owner"),
      flow.steps("run1"),
      step ? flow.stepForDelivery("delivery-1") : null,
      flow.runningSteps(),
      flow.runIdsWithPendingHandoff(T0),
      flow.endedRunsWithoutOwnerStep(T0),
      flow.run("run2"),
      flow.run("none"),
    ];
    // Removing the first link strands the second (a -> b) and leaves c alone.
    const removed = flow.deleteLink(linkId(links, 0), owner);
    const gone = attempt(() => flow.deleteLink(linkId(links, 0), owner));
    const remaining = flow.linksForRoutines(["r1"]);

    const destination = (place: string, name: string) => ({
      connectionId: "c1",
      platform: "slack" as const,
      connectionName: "Work",
      placeId: place,
      placeName: name,
    });
    const first = results.setDestination("r1", destination("p1", "General"), T0);
    const renamed = results.setDestination("r1", destination("p1", "General 2"), "2026-10-02T00:00:00.000Z");
    // The finished runs are newer than the destination now, so they have no delivery yet (run1 and run3).
    const pending = results.runsWithoutDelivery(T0);
    const moved = results.setDestination("r1", destination("p2", "Random"), "2026-10-03T00:00:00.000Z");
    for (const run of pending) results.createDelivery(run, "hello", "2026-10-04T00:00:00.000Z");
    const quiet: RoutineResultPendingRun = { ...(pending[0] as RoutineResultPendingRun), runId: "run-quiet" };
    results.createDelivery(quiet, null, "2026-10-04T00:00:00.000Z");
    results.createDelivery(quiet, "dup", "2026-10-04T00:00:00.000Z");
    const delivery = [
      results.due("2026-10-03T00:00:00.000Z"),
      results.due("2026-10-05T00:00:00.000Z"),
      results.nextAttemptAt(),
      results.claim("run1", "2026-10-05T00:00:00.000Z"),
      results.claim("run1", "2026-10-05T00:00:00.000Z"),
      results.deliveryOwner("run1"),
      results.deliveryOwner("none"),
      results.interruptSending("2026-10-05T01:00:00.000Z"),
      results.deliveries("r1"),
      results.resend("run1", "2026-10-06T00:00:00.000Z"),
      results.resend("run-quiet", "2026-10-06T00:00:00.000Z"),
      results.claim("run1", "2026-10-06T00:00:00.000Z"),
      results.retryAt("run1", "2026-10-07T00:00:00.000Z", "2026-10-06T00:00:00.000Z"),
      results.claim("run1", "2026-10-07T00:00:00.000Z"),
      results.markSent("run1", "2026-10-07T00:00:00.000Z"),
      results.end("run1", "failed", "connection-gone", "2026-10-08T00:00:00.000Z"),
      results.deliveries("r1"),
      results.routineOwner("r1"),
      results.destination("r1"),
      results.destination("none"),
    ];
    const stopped = results.setDestination("r1", null, "2026-10-10T00:00:00.000Z");
    return [
      links,
      problems,
      updated,
      step,
      ignored,
      settled,
      reads,
      removed,
      gone,
      remaining,
      first,
      renamed,
      moved,
      pending,
      delivery,
      stopped,
      results.deliveries("r1"),
      results.destination("r1"),
    ];
  }

  function tables(database: CodeBotDatabase): unknown {
    const read = (sql: string) => database.connection.prepare(sql).all();
    return [
      read("SELECT * FROM routine_flow_links ORDER BY link_id"),
      read("SELECT * FROM routine_flow_positions ORDER BY canvas_agent_id, node_key"),
      read("SELECT * FROM routine_flow_steps ORDER BY step_id"),
      read("SELECT * FROM routine_result_destinations ORDER BY routine_id"),
      read("SELECT * FROM routine_result_deliveries ORDER BY run_id"),
    ];
  }

  it("(a) switch on, outside a transaction: calls go to Rust and match a TS-only copy", async () => {
    const ts = await open(newDir(), false);
    const rs = await open(newDir(), true);
    try {
      setRoutineExtrasRust(null);
      const expected = work(ts);
      setRoutineExtrasRust(rust);
      const actual = work(rs);
      for (const method of ["q", "createLink", "deleteLinks", "clearDestination"])
        expect(calls).toContain(`db:routineextras.${method}`);
      expect(actual).toEqual(expected);
      expect(tables(rs)).toEqual(tables(ts));
    } finally {
      ts.close();
      rs.close();
    }
  });

  it("(b) switch on, inside a TS transaction: falls back to TS, no hang, rollback undoes the write", async () => {
    const database = await open(newDir(), true);
    try {
      const flow = new RoutineFlowStore({ database, createId: ids() });
      setRoutineExtrasRust(rust);
      const started = Date.now();
      const rollback = new Error("undo");
      expect(() =>
        withTransaction(database.connection, () => {
          flow.createLink("owner", { routineId: "r1", fromAgentId: "owner", toAgentId: "a" }, T0);
          expect(flow.linksForRoutines(["r1"])).toHaveLength(1);
          throw rollback;
        }),
      ).toThrow(rollback);
      expect(calls).toEqual([]);
      expect(Date.now() - started).toBeLessThan(2_000);
      expect(flow.linksForRoutines(["r1"])).toEqual([]);
      expect(calls).toEqual(["db:routineextras.q"]);
    } finally {
      database.close();
    }
  });

  it("(c) switch off: every call stays in TS", async () => {
    const database = await open(newDir(), true);
    try {
      setRoutineExtrasRust(null);
      work(database);
      expect(calls).toEqual([]);
    } finally {
      database.close();
    }
  });

  it("(d) a link written between the read and the write is a conflict: TS reads again and still ends consistent", async () => {
    const database = await open(newDir(), true);
    try {
      const flow = new RoutineFlowStore({ database, createId: ids() });
      setRoutineExtrasRust(rust);
      let intruded = false;
      beforeCall = (method) => {
        if (method !== "db:routineextras.createLink" || intruded) return;
        intruded = true;
        // Another writer adds a link right before this write reaches Rust.
        helper.call("db:routineextras.createLink", {
          routineId: "r1",
          expectedLinkIds: [],
          link: {
            id: "other",
            routineId: "r1",
            fromAgentId: "owner",
            toAgentId: "z",
            instruction: "",
            createdAt: "2026-09-01T00:00:00.000Z",
          },
        });
      };
      const link = flow.createLink("owner", { routineId: "r1", fromAgentId: "owner", toAgentId: "a" }, T0);
      expect(calls.filter((call) => call === "db:routineextras.createLink")).toHaveLength(2);
      expect(flow.linksForRoutines(["r1"]).map((existing) => existing.id)).toEqual(["other", link.id]);
    } finally {
      database.close();
    }
  });
});
