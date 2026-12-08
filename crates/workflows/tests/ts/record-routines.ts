// Records the routine scheduling decisions into tests/fixtures/routines.json.
// Run: bun crates/workflows/tests/ts/record-routines.ts
// `RoutineStore.skipMissed`, `missedOccurrences` and `RoutineTimer.arm` are private/SQLite-bound, so the functions below are
// line-for-line mirrors of src/backend/routine-store.ts (skipMissed, #settleMissedOnce, missedOccurrences) and
// src/backend/routine-timer.ts (arm delay); they call the REAL schedule functions from team-client.
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import type { RoutineSchedule } from "../../../../packages/contracts/src/ipc-routines";
import {
  nextRoutineOccurrence,
  nextValidRoutineOccurrence,
  validateStoredRoutineSchedule,
} from "../../../../packages/team-client/src/routine-schedule";

type Case = { name: string; method: string; params: unknown; outcome: { result: unknown } | { error: { message: string } } };
const out = join(import.meta.dirname, "..", "fixtures");
mkdirSync(out, { recursive: true });
const cases: Case[] = [];
function record(name: string, method: string, params: unknown, run: () => unknown): void {
  try {
    cases.push({ name, method, params, outcome: { result: run() ?? null } });
  } catch (e) {
    cases.push({ name, method, params, outcome: { error: { message: (e as Error).message } } });
  }
}

const MISSED_WALK_LIMIT = 999 + 1;
const HOUR_MS = 3_600_000;
const MISSED_WINDOWS_MS = [HOUR_MS, 24 * HOUR_MS, 32 * 24 * HOUR_MS, 400 * 24 * HOUR_MS, Number.POSITIVE_INFINITY];

function missedOccurrences(schedule: RoutineSchedule, timezone: string, first: Date, now: Date) {
  validateStoredRoutineSchedule(schedule, timezone);
  const step = (after: Date) => nextValidRoutineOccurrence(schedule, timezone, after);
  let previous: Date | null = null;
  let last = first;
  let count = 1;
  let next = step(last);
  while (next.getTime() <= now.getTime() && count < MISSED_WALK_LIMIT) {
    previous = last;
    last = next;
    count += 1;
    next = step(last);
  }
  if (next.getTime() > now.getTime()) return { count, truncated: false, last, previous, next };
  for (const window of MISSED_WINDOWS_MS) {
    const start = Math.max(last.getTime(), now.getTime() - window);
    let newest: Date | null = start === last.getTime() ? last : null;
    let before: Date | null = start === last.getTime() ? previous : null;
    let cursor = step(new Date(start));
    while (cursor.getTime() <= now.getTime()) {
      before = newest;
      newest = cursor;
      cursor = step(cursor);
    }
    if (newest && before) return { count, truncated: true, last: newest, previous: before, next: cursor };
  }
  throw new Error("The missed routine occurrences could not be found.");
}

interface R { id: string; triggerId: string; schedule: RoutineSchedule; timezone: string; nextRunAt: string; missedPolicy?: string; runs: string[] }
function skipMissedMirror(routines: R[], nowMs: number, held: { sinceMs: number; untilMs: number } | null) {
  const now = new Date(nowMs);
  const actions: unknown[] = [];
  const latest = (r: R, from: string) => r.runs.filter((x) => x >= from).sort().at(-1) ?? null;
  for (const routine of routines) {
    const due = Date.parse(routine.nextRunAt);
    if (held && due >= held.sinceMs && due <= held.untilMs) continue;
    const advance = (to: string) => {
      if (to !== routine.nextRunAt) actions.push({ type: "advance", routineId: routine.id, triggerId: routine.triggerId, nextRunAt: to });
    };
    const recordMissed = (first: Date, until: Date, count: number, next: Date | null) =>
      actions.push({ type: "missed", routineId: routine.id, triggerId: routine.triggerId, first: first.toISOString(), until: count > 1 ? until.toISOString() : null, count, next: next?.toISOString() ?? null });
    if (routine.schedule.kind === "once") {
      if (due <= now.getTime()) {
        if (latest(routine, routine.nextRunAt)) actions.push({ type: "complete", routineId: routine.id, triggerId: routine.triggerId });
        else if (routine.missedPolicy !== "run-once") recordMissed(new Date(routine.nextRunAt), new Date(routine.nextRunAt), 1, null);
      }
      continue;
    }
    if (due > now.getTime()) {
      advance(nextRoutineOccurrence(routine.schedule, routine.timezone, now).toISOString());
      continue;
    }
    const ran = latest(routine, routine.nextRunAt);
    const first = ran ? nextRoutineOccurrence(routine.schedule, routine.timezone, new Date(ran)) : new Date(due);
    if (first.getTime() > now.getTime()) {
      advance(first.toISOString());
      continue;
    }
    const missed = missedOccurrences(routine.schedule, routine.timezone, first, now);
    if (routine.missedPolicy === "run-once") {
      if (!missed.previous) continue;
      const count = missed.truncated ? missed.count : missed.count - 1;
      recordMissed(first, missed.previous, count, missed.last);
    } else {
      recordMissed(first, missed.last, missed.count, missed.next);
    }
  }
  return actions;
}

const schedules: RoutineSchedule[] = [
  { kind: "hourly", minute: 10 },
  { kind: "daily", time: "09:00" },
  { kind: "weekly", weekday: 1, time: "02:30" },
  { kind: "interval", amount: 15, unit: "minutes", anchorAt: "2026-01-01T00:07:00.000Z" },
  { kind: "custom", expression: "*/5 * * * *" },
  { kind: "once", date: "2026-03-08", time: "09:00" },
];
const zones = ["UTC", "America/New_York"];
const now = Date.parse("2026-03-08T12:00:00.000Z");
const offsets = [3_600_000, -30_000, -2 * 3_600_000, -3 * 86_400_000, -40 * 86_400_000, -500 * 86_400_000];
for (const [si, schedule] of schedules.entries()) {
  for (const zone of zones) {
    for (const [oi, offset] of offsets.entries()) {
      const nextRunAt = new Date(now + offset).toISOString();
      for (const runs of ["none", "at-due", "later"]) {
        for (const missedPolicy of ["skip", "run-once", undefined]) {
          for (const held of [null, { sinceMs: now + offset - 1000, untilMs: now + offset + 1000 }]) {
            if (held && (runs !== "none" || missedPolicy !== "skip")) continue;
            const run = runs === "none" ? [] : runs === "at-due" ? [nextRunAt] : [new Date(now + offset / 2).toISOString()];
            const routine: R = { id: "r1", triggerId: "t1", schedule, timezone: zone, nextRunAt, runs: run, ...(missedPolicy ? { missedPolicy } : {}) };
            const params = { routines: [routine], nowMs: now, held };
            record(`skipMissed s${si} ${zone} o${oi} runs=${runs} ${missedPolicy ?? "default"} held=${held ? 1 : 0}`, "workflows:routine.skipMissed", params, () => skipMissedMirror([routine], now, held));
          }
        }
      }
    }
  }
}
// several routines in one pass, in order
{
  const rs: R[] = schedules.slice(0, 5).map((schedule, i) => ({ id: `r${i}`, triggerId: `t${i}`, schedule, timezone: "UTC", nextRunAt: new Date(now - (i + 1) * 3_600_000).toISOString(), missedPolicy: i % 2 ? "run-once" : "skip", runs: [] }));
  record("skipMissed many", "workflows:routine.skipMissed", { routines: rs, nowMs: now, held: null }, () => skipMissedMirror(rs, now, null));
}
for (const [si, schedule] of schedules.slice(0, 5).entries()) {
  for (const offset of [-1000, -3_600_000, -86_400_000, -10 * 86_400_000, -600 * 86_400_000]) {
    const first = now + offset;
    record(`missedOccurrences s${si} ${offset}`, "workflows:routine.missedOccurrences", { schedule, timezone: "UTC", firstMs: first, nowMs: now }, () => {
      const m = missedOccurrences(schedule, "UTC", new Date(first), new Date(now));
      return { count: m.count, truncated: m.truncated, last: m.last.getTime(), previous: m.previous?.getTime() ?? null, next: m.next.getTime() };
    });
  }
}
// RoutineTimer.arm delay: Math.max(0, Math.min(dueAt - Date.now(), MAX_DELAY), refireGap)
for (const dueAtMs of [10_000, 1_000_000, 0, -5000]) {
  for (const nowMs of [0, 5000]) {
    for (const refireGapMs of [-100, 0, 1500, 2000]) {
      record(`timerDelay ${dueAtMs} ${nowMs} ${refireGapMs}`, "workflows:routine.timerDelay", { dueAtMs, nowMs, refireGapMs }, () => Math.max(0, Math.min(dueAtMs - nowMs, 60_000), refireGapMs));
    }
  }
}
// limitPolicyFor / defaultMissedPolicy (copied one-liners)
for (const kind of ["once", "daily"]) for (const requested of [undefined, "skip", "wait"]) {
  record(`policies ${kind} ${requested}`, "workflows:routine.policies", { kind, ...(requested ? { requested } : {}) }, () => ({ limit: kind === "once" ? "wait" : (requested ?? "wait"), missed: kind === "once" ? "run-once" : "skip" }));
}
writeFileSync(join(out, "routines.json"), `${JSON.stringify(cases)}\n`);
console.log(`routines ${cases.length}`);
