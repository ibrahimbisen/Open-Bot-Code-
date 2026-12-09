// Runs the REAL RoutineStore.skipMissed on a real SQLite database for the scenarios of fixtures/routines.json and
// records the resulting state into tests/fixtures/routines-db.json (method workflows:routine.skipMissedState).
// Run after record-routines.ts: bun crates/workflows/tests/ts/record-routines-db.ts
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect } from "effect";
import { CodeBotDatabase } from "../../../../src/backend/codebot-database";
import { RoutineStore } from "../../../../src/backend/routine-store";
import { ROUTINE_TABLES } from "../../../../src/backend/routine-tables";

type Any = any; // biome-ignore lint: recorder
const dir = join(import.meta.dirname, "..", "fixtures");
mkdirSync(dir, { recursive: true });
const source: Any[] = JSON.parse(readFileSync(join(dir, "routines.json"), "utf8")).filter((c: Any) => c.method === "workflows:routine.skipMissed");
const root = mkdtempSync(join(tmpdir(), "routinesdb-"));
const db = new CodeBotDatabase(join(root, "codebot.db"));
await Effect.runPromise(db.initialize() as never);
const c = db.connection;
c.exec("PRAGMA foreign_keys = OFF");
const store = new RoutineStore(db, ROUTINE_TABLES.agent);
const cases: Any[] = [];
let n = 0;
for (const scenario of source) {
  n += 1;
  const tag = `~${n}`;
  const at = "2026-01-01T00:00:00.000Z";
  const failed = scenario.outcome.error;
  for (const r of scenario.params.routines) {
    c.prepare("INSERT INTO projection_agent_routines (routine_id, agent_id, name, instruction, active, timezone, created_at, updated_at, last_event_sequence, missed_policy) VALUES (?, 'agent', 'n', 'i', 1, ?, ?, ?, 0, ?)").run(r.id + tag, r.timezone, at, at, r.missedPolicy ?? "skip");
    c.prepare("INSERT INTO projection_routine_triggers (trigger_id, routine_id, schedule_json, next_run_at, created_at, updated_at, last_event_sequence) VALUES (?, ?, ?, ?, ?, ?, 0)").run(r.triggerId + tag, r.id + tag, JSON.stringify(r.schedule), r.nextRunAt, at, at);
    r.runs.forEach((scheduledFor: string, i: number) => {
      c.prepare("INSERT INTO projection_routine_runs (run_id, routine_id, agent_id, trigger_id, run_kind, scheduled_for, routine_name, instruction, status, created_at, updated_at, last_event_sequence) VALUES (?, ?, 'agent', ?, 'scheduled', ?, 'n', 'i', 'succeeded', ?, ?, 0)").run(`run-${n}-${i}`, r.id + tag, r.triggerId + tag, scheduledFor, at, at);
    });
  }
  const held = scenario.params.held ? { since: new Date(scenario.params.held.sinceMs), until: new Date(scenario.params.held.untilMs) } : undefined;
  let result: Any;
  try {
    store.skipMissed(new Date(scenario.params.nowMs), held);
    const routines = (c.prepare("SELECT r.routine_id AS id, r.active AS active, t.next_run_at AS nextRunAt FROM projection_agent_routines r JOIN projection_routine_triggers t ON t.routine_id = r.routine_id WHERE r.routine_id LIKE ? ORDER BY r.routine_id").all(`%${tag}`) as Any[]).map((x) => ({ id: x.id.slice(0, -tag.length), active: x.active === 1, nextRunAt: x.nextRunAt }));
    const runs = (c.prepare("SELECT routine_id AS id, scheduled_for AS scheduledFor, missed_count AS missedCount, missed_until AS missedUntil FROM projection_routine_runs WHERE routine_id LIKE ? AND status = 'cancelled' ORDER BY routine_id, scheduled_for").all(`%${tag}`) as Any[]).map((x) => ({ id: x.id.slice(0, -tag.length), scheduledFor: x.scheduledFor, missedCount: x.missedCount, missedUntil: x.missedUntil }));
    result = { routines, runs };
  } catch (e) {
    result = null;
    cases.push({ name: scenario.name, method: "workflows:routine.skipMissedState", params: scenario.params, outcome: { error: { message: (e as Error).message } } });
    continue;
  }
  void failed;
  cases.push({ name: scenario.name, method: "workflows:routine.skipMissedState", params: scenario.params, outcome: { result } });
}
db.close();
rmSync(root, { recursive: true, force: true });
writeFileSync(join(dir, "routines-db.json"), `${JSON.stringify(cases)}\n`);
console.log(`routines-db ${cases.length}, errors ${cases.filter((x) => x.outcome.error).length}`);
