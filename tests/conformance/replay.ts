// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: recorder script: fixture JSON has no static type; replay compares it against the recording.
// biome-ignore-all lint/plugin: recorder script: fixture and wire payloads are generic JSON.
// Replays fixtures through any transport. Compares events in order and the outcome.
// For errors only the code is compared, so message wording can change.
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { type Fixture, type FixtureEvent, isFixture } from "./fixture";

export interface ReplayTransport {
  /** Send one request. Events that arrive before the reply are passed to `onEvent`. */
  call(method: string, params: unknown, onEvent: (event: FixtureEvent) => void): Promise<unknown>;
}

export function loadFixtures(dir: string): Fixture[] {
  return readdirSync(dir)
    .filter((file) => file.endsWith(".json"))
    .sort()
    .map((file) => {
      const value = JSON.parse(readFileSync(join(dir, file), "utf8"));
      if (!isFixture(value)) throw new Error(`${file} is not a valid fixture.`);
      return value;
    });
}

export class ReplayErrorReply extends Error {
  constructor(
    readonly code: number,
    message: string,
  ) {
    super(message);
  }
}

function sameJson(a: unknown, b: unknown): boolean {
  return JSON.stringify(canonical(a)) === JSON.stringify(canonical(b));
}
function canonical(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(canonical);
  if (typeof value === "object" && value !== null) {
    return Object.fromEntries(
      Object.entries(value as Record<string, unknown>)
        .sort(([a], [b]) => (a < b ? -1 : 1))
        .map(([k, v]) => [k, canonical(v)]),
    );
  }
  return value;
}

/** Returns one message per mismatch. Empty means every fixture passed. */
export async function replayFixtures(fixtures: readonly Fixture[], transport: ReplayTransport): Promise<string[]> {
  const problems: string[] = [];
  for (const fixture of fixtures) {
    const events: FixtureEvent[] = [];
    let outcome: Fixture["outcome"];
    try {
      outcome = { result: await transport.call(fixture.method, fixture.params, (event) => events.push(event)) };
    } catch (error) {
      if (!(error instanceof ReplayErrorReply)) throw error;
      outcome = { error: { code: error.code, message: error.message } };
    }
    if (!sameJson(events, fixture.events))
      problems.push(`${fixture.name}: events differ, got ${JSON.stringify(events)}`);
    const expected = fixture.outcome;
    const same =
      "result" in expected && "result" in outcome
        ? sameJson(expected.result, outcome.result)
        : "error" in expected && "error" in outcome && expected.error.code === outcome.error.code;
    if (!same) problems.push(`${fixture.name}: outcome differs, got ${JSON.stringify(outcome)}`);
  }
  return problems;
}

/**
 * A TypeScript stub transport that answers from the fixtures themselves. Equal requests (method and params) get the
 * answers of their fixtures in the fixtures' order, then the last one again, like the Rust stub (`stub_registry`): a
 * recorded answer can depend on a state that the params do not show.
 */
export function stubTransport(fixtures: readonly Fixture[]): ReplayTransport {
  const answered = new Map<number, number>();
  return {
    async call(method, params, onEvent) {
      const group = fixtures.flatMap((f, index) => (f.method === method && sameJson(f.params, params) ? [index] : []));
      const first = group[0];
      if (first === undefined) throw new ReplayErrorReply(-32601, `No fixture for ${method}.`);
      const turn = answered.get(first) ?? 0;
      answered.set(first, turn + 1);
      const found = fixtures[group[Math.min(turn, group.length - 1)] ?? first];
      if (!found) throw new ReplayErrorReply(-32601, `No fixture for ${method}.`);
      for (const event of found.events) onEvent(event);
      if ("error" in found.outcome) throw new ReplayErrorReply(found.outcome.error.code, found.outcome.error.message);
      return found.outcome.result;
    },
  };
}
