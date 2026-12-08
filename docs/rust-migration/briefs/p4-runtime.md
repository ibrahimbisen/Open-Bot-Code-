# Brief p4-runtime
Read docs/rust-migration/agent-runtime-plan.md and status/p3-runtime.md. You own crates/runtime and a new adapter src/main/rust-bridge/runtime.ts.
User decision: YES, Rust owns the stateful PlanContinuation and ContextBudget after wiring.
1. Port the next steps of the plan's port order: prompts/catalog (delivery content, developer-instructions text builders, tool catalog text) with byte-identical conformance fixtures, then usage records, then the PlanContinuation and ContextBudget state machines (stateful, Rust-owned).
2. Add the first `runtime:*` adapter behind CODEBOT_RUST_RUNTIME (off) so the TS agent runtime can call Rust for these; list the exact TS call-site changes as a patch in your status file (p4-core applies wiring to shared files; you may edit the TS call sites inside src/backend/agent/ only behind the flag).
3. Keep fixtures small (the disk is nearly full): compress or trim; the earlier set is ~10 MB.
