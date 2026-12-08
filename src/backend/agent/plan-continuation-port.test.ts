// biome-ignore-all lint/nursery/noUnsafeTypeAssertion: the test doubles stand in for the sidecar client.
import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { RustRuntime } from "../../main/rust-bridge/runtime";
import { PlanContinuation } from "./plan-continuation";
import { rustPlanContinuation, typeScriptPlanContinuation } from "./plan-continuation-port";

const plan = { steps: [{ id: "s1", text: "Do it", status: "inProgress" as const }] };
const consider = {
  agentId: "a1",
  taskId: null,
  deliveryIds: ["d1"],
  plan: plan as never,
  earlierPlan: null,
  answer: "Next I will do the step.",
  finishCheck: "no" as const,
  nextStep: true,
};

describe("typeScriptPlanContinuation", () => {
  it("answers like the class it wraps", () => {
    const direct = new PlanContinuation({ limit: 5 });
    const port = typeScriptPlanContinuation(new PlanContinuation({ limit: 5 }));
    expect(port.limit).toBe(5);
    expect(Effect.runSync(port.consider(consider))).toEqual(direct.consider(consider));
    expect(Effect.runSync(port.waitsForCheck("a1", null))).toBe(direct.waitsForCheck("a1", null));
    expect(Effect.runSync(port.claim("a1", null, "d1", false))).toEqual(direct.claim("a1", null, "d1", false));
    expect(Effect.runSync(port.cancel("a1"))).toBeUndefined();
    expect(Effect.runSync(port.claim("a1", null, "d1", false))).toBeNull();
  });
});

describe("rustPlanContinuation", () => {
  it("sends each call to the sidecar and keeps no state of its own", async () => {
    const calls: { method: string; params: unknown }[] = [];
    const rpc = {
      async request(method: string, params?: unknown) {
        calls.push({ method, params });
        return method.endsWith(".waitsForCheck") ? true : null;
      },
    } as never;
    const port = rustPlanContinuation(new RustRuntime(rpc), 5);
    expect(port.limit).toBe(5);
    expect(await Effect.runPromise(port.waitsForCheck("a1", "t1"))).toBe(true);
    expect(await Effect.runPromise(port.consider(consider))).toBeNull();
    await Effect.runPromise(port.cancel("a1"));
    await Effect.runPromise(port.cancel("a1", null));
    await Effect.runPromise(port.dispose());
    expect(calls.map((call) => call.method)).toEqual([
      "runtime:planContinuation.waitsForCheck",
      "runtime:planContinuation.consider",
      "runtime:planContinuation.cancel",
      "runtime:planContinuation.cancel",
      "runtime:planContinuation.dispose",
    ]);
    expect(calls[2]?.params).toEqual({ agentId: "a1" });
    expect(calls[3]?.params).toEqual({ agentId: "a1", taskId: null });
  });
});
