import { Effect } from "effect";
import type { RustRuntime } from "../../main/rust-bridge/runtime";
import type { PlanContinuation } from "./plan-continuation";

// The plan continuation as Effects, so that one call site works for both owners of the state:
// the TypeScript `PlanContinuation` (default) and the Rust runtime (flag CODEBOT_RUST_RUNTIME, off by default).
// The Rust runtime owns the chains while the flag is on; the two never run together.
export type PlanContinuationInput = Parameters<PlanContinuation["consider"]>[0];
type FailureInput = Parameters<PlanContinuation["afterProviderExit"]>[0];

export interface PlanContinuationPort {
  readonly limit: number;
  consider(input: PlanContinuationInput): Effect.Effect<ReturnType<PlanContinuation["consider"]>>;
  afterFinishCheck(
    agentId: string,
    taskId: string | null,
    gap: string,
  ): Effect.Effect<ReturnType<PlanContinuation["afterFinishCheck"]>>;
  waitsForCheck(agentId: string, taskId: string | null): Effect.Effect<boolean>;
  afterFailedCompaction(input: FailureInput): Effect.Effect<ReturnType<PlanContinuation["afterFailedCompaction"]>>;
  afterProviderExit(input: FailureInput): Effect.Effect<ReturnType<PlanContinuation["afterProviderExit"]>>;
  claim(
    agentId: string,
    taskId: string | null,
    deliveryId: string,
    othersQueued: boolean,
  ): Effect.Effect<string | null>;
  cancel(agentId: string, taskId?: string | null): Effect.Effect<void>;
  dispose(): Effect.Effect<void>;
}

export function typeScriptPlanContinuation(chains: PlanContinuation): PlanContinuationPort {
  return {
    limit: chains.limit,
    consider: (input) => Effect.sync(() => chains.consider(input)),
    afterFinishCheck: (agentId, taskId, gap) => Effect.sync(() => chains.afterFinishCheck(agentId, taskId, gap)),
    waitsForCheck: (agentId, taskId) => Effect.sync(() => chains.waitsForCheck(agentId, taskId)),
    afterFailedCompaction: (input) => Effect.sync(() => chains.afterFailedCompaction(input)),
    afterProviderExit: (input) => Effect.sync(() => chains.afterProviderExit(input)),
    claim: (agentId, taskId, deliveryId, othersQueued) =>
      Effect.sync(() => chains.claim(agentId, taskId, deliveryId, othersQueued)),
    cancel: (agentId, taskId) =>
      Effect.sync(() => (taskId === undefined ? chains.cancel(agentId) : chains.cancel(agentId, taskId))),
    dispose: () => Effect.sync(() => chains.dispose()),
  };
}

export function rustPlanContinuation(rust: RustRuntime, limit: number): PlanContinuationPort {
  return {
    limit,
    consider: (input) => Effect.promise(() => rust.plan.consider(input)),
    afterFinishCheck: (agentId, taskId, gap) => Effect.promise(() => rust.plan.afterFinishCheck(agentId, taskId, gap)),
    waitsForCheck: (agentId, taskId) => Effect.promise(() => rust.plan.waitsForCheck(agentId, taskId)),
    afterFailedCompaction: (input) => Effect.promise(() => rust.plan.afterFailedCompaction(input)),
    afterProviderExit: (input) => Effect.promise(() => rust.plan.afterProviderExit(input)),
    claim: (agentId, taskId, deliveryId, othersQueued) =>
      Effect.promise(() => rust.plan.claim(agentId, taskId, deliveryId, othersQueued)),
    cancel: (agentId, taskId) =>
      Effect.promise(() => (taskId === undefined ? rust.plan.cancel(agentId) : rust.plan.cancel(agentId, taskId))).pipe(
        Effect.asVoid,
      ),
    dispose: () => Effect.promise(() => rust.plan.dispose()).pipe(Effect.asVoid),
  };
}
