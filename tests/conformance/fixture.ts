// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: recorder script: fixture JSON has no static type; replay compares it against the recording.
// biome-ignore-all lint/plugin: recorder script: fixture and wire payloads are generic JSON.
// Fixture format shared by the TS and Rust replay runners. Rust side: crates/bridge/src/conformance.rs.
export interface FixtureEvent {
  event: string;
  payload: unknown;
}
export type FixtureOutcome = { result: unknown } | { error: { code: number; message: string } };
export interface Fixture {
  format: 1;
  name: string;
  /** "sample" for hand-written, "recorded" for output of recordFixture. */
  source: string;
  method: string;
  params: unknown;
  events: FixtureEvent[];
  outcome: FixtureOutcome;
}

export function isFixture(value: unknown): value is Fixture {
  if (typeof value !== "object" || value === null) return false;
  const v = value as Record<string, unknown>;
  return (
    v.format === 1 &&
    typeof v.name === "string" &&
    typeof v.method === "string" &&
    Array.isArray(v.events) &&
    typeof v.outcome === "object" &&
    v.outcome !== null
  );
}
