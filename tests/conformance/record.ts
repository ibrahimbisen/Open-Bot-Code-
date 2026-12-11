// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: recorder script: fixture JSON has no static type; replay compares it against the recording.
// biome-ignore-all lint/plugin: recorder script: fixture and wire payloads are generic JSON.
// Records a fixture from a live call. Use it to turn real handler behaviour into a fixture:
//   const fixture = await recordFixture("explorer-stat-file", "explorer:stat", params, call);
//   writeFixture(dir, 23, fixture);
// Secrets: values under keys that look secret are replaced before the fixture is written.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import type { Fixture, FixtureEvent } from "./fixture";

const SECRET_KEY = /token|secret|password|passwd|api[-_]?key|authorization|cookie|credential/i;

export function redact(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(redact);
  if (typeof value === "object" && value !== null) {
    return Object.fromEntries(
      Object.entries(value as Record<string, unknown>).map(([key, v]) => [
        key,
        SECRET_KEY.test(key) ? "[redacted]" : redact(v),
      ]),
    );
  }
  return value;
}

export type RecordedCall = (
  method: string,
  params: unknown,
  onEvent: (event: FixtureEvent) => void,
) => Promise<unknown>;

export async function recordFixture(
  name: string,
  method: string,
  params: unknown,
  call: RecordedCall,
): Promise<Fixture> {
  const events: FixtureEvent[] = [];
  const base = { format: 1 as const, name, source: "recorded", method, params: redact(params ?? null) };
  try {
    const result = await call(method, params, (event) =>
      events.push({ event: event.event, payload: redact(event.payload) }),
    );
    return { ...base, events, outcome: { result: redact(result ?? null) } };
  } catch (error) {
    const code = typeof (error as { code?: unknown }).code === "number" ? (error as { code: number }).code : -32603;
    return {
      ...base,
      events,
      outcome: { error: { code, message: error instanceof Error ? error.message : String(error) } },
    };
  }
}

export function writeFixture(dir: string, index: number, fixture: Fixture): string {
  const path = join(dir, `${String(index).padStart(3, "0")}-${fixture.name}.json`);
  writeFileSync(path, `${JSON.stringify(fixture, null, 2)}\n`);
  return path;
}
