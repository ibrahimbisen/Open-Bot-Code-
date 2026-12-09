# RT-D status: tool router, tools and agent memories (crates/runtime)

All code is in `crates/runtime` (`src/tools/`, `src/memory/`). Library only: nothing is wired to a TS call site or an rpc endpoint (no `runtime:tools.*` or `runtime:memories.*` method exists), so nothing changes while every `CODEBOT_RUST_*` flag is off. The one new cargo feature, `memory-db` (off by default), adds `codebot-db` as an optional dependency for `DbMemoryBackend`.

Conformance method: the TS recorders (`tools/record-agent-memories.ts`, `tools/record-tools.ts`, run with bun) drive the REAL TypeScript code with a logging store or fakes and write `tests/fixtures/agent-memories.json` and `tests/fixtures/tools.json`. The Rust replay answers every logged call from the recording and fails on the first call, argument, event, return value or error that differs.

## Done

| Area | Rust | Recorder / fixture | Test |
|---|---|---|---|
| Agent memories (`AgentMemories`: staging per turn, commit in `finish_turn`, epochs after `clear`, the five memory tools, review base and apply) | `src/memory/agent_memories.rs`, store seam `src/memory/backend.rs` (trait `MemoryBackend`, stepwise `commit_remember`, `DbMemoryBackend` on `codebot_db::memory`) | `record-agent-memories.ts` on a real SQLite db and the real `AgentMemoryStore`; 32 scenarios, 1,549 steps, 9,575 logged calls | `tests/agent_memories.rs` (call order and arguments equal), `tests/memory_db.rs` (same code on the real Rust store, feature `memory-db`) |
| Site names (`normalizeMemorySite`), memory changes message, review cursors file (versioned JSON, damaged/kept/unreadable states) | `src/memory/{site,changes,cursors}.rs` | covered by the agent-memories recording (site) and unit tests | unit tests, `tests/memory_db.rs` (cursor file written by the review flow) |
| Host RAM hold (`MemoryHold`: told once, release quiet/idle threads and tabs, retry every 5 s without a monitor) | `src/memory/hold.rs` | none (small, effect-free); written from `memory-hold.ts` | 4 unit tests |
| Memory review flow (`MemoryReview`: turn counters, interval 20, idle timer 15 min after 3 turns, one review at a time, waiting queue, held lines, cancel/forget/close) | `src/memory/review.rs` | none (TS version is effect/fiber based) | 9 unit tests, 2 end-to-end tests over the real store in `tests/memory_db.rs` |
| zod-lite (`tools/zod.rs`): issue paths, JSON detail, English messages, `prettify`, code-point lengths | `src/tools/zod.rs` | covered through the tools recording (all issues compared as JSON) | `tests/tools.rs` |
| SQL rules (`checkAgentSql`, `checkAgentParameters`, `schemaChange`) and data tools (`list_tables`, `query_data`, `execute_data`, `delete_table`) | `src/tools/data.rs` | `record-tools.ts`: 1,805 SQL cases, 901 tool steps | `tests/tools.rs` |
| Sidebar section tools | `src/tools/sidebar.rs` | same recording, 701 steps | `tests/tools.rs` |
| Local skill tools (`create_skill` ... `uninstall_skill`) | `src/tools/skills.rs` | same recording, 700 steps (redacted failure report included) | `tests/tools.rs` |
| Router (`Router`, `Handler`, `RouterHost`): handler chain, feature gate, unknown sender, correctable (worded) failures vs escaping errors, isolated-channel `remember`, memory-off refusal | `src/tools/{router,memory,mod}.rs` | none (the router class is too tangled to record) | `tests/tool_router.rs` (7 tests) |

Facts found while recording (zod 4.6.7 in this repo): string `.min/.max` count Unicode code points, not UTF-16 units; the length checks also run on an array given to a string schema (an extra "expected array to have >=1 items" issue); `issue.input` is not in zod's issues here, so the `profileToolErrorMessage` wording "must have at most N characters; received M" never applies.

## Not done / next steps
- **Network tools** (web search, feedback, messaging, MCP, browser, routines, channels, profile tools): not ported. `Router::call` returns `NotHandled` for any tool it does not own, so the TypeScript keeps them. The router is ready for more `Handler`s (put each where the TS chain has the group).
- **Wiring**: nothing calls the router or `AgentMemories` yet. Needs `runtime:tools.call` and `runtime:memories.*` endpoints in `service.rs` / `rpc.rs` (RT-A's files), host implementations of `RouterHost`, `MemoryHost`, `ReviewHost` (conversation runtime, redaction, events) and one flag.
- **Skill learning and browsing log in the review** (`skills`, `skillLearner`, `saveSuggestion`, `earlierSkillLines`, `user_browsing`): not ported; a host that turns skill learning on must keep the TS `MemoryReview`. `memory_review.rs` (prompt) already has the skill parts.
- `DbMemoryBackend` differs from TS in one text: for a missing previous memory the db crate's `base_save` raises a selection-coded "missing" where the TS raises a plain `Error` (the tool answer for that case differs only in which generic text is shown).
- zod-lite covers only the schema pieces the ported tools use. Odd number combinations beyond `int/positive/max`, objects with a `length` key given to a string schema, and `z.record` are not modeled.
- `Cargo.lock` needs the new `codebot-runtime -> codebot-db` edge (CORE-SHELL owns the lock file; `--offline` builds regenerate it locally).

## How to test
```
~/Developer/heavy-lock.sh cargo test -p codebot-runtime --offline                      # replays, router, unit tests
~/Developer/heavy-lock.sh cargo test -p codebot-runtime --features memory-db --offline # also tests/memory_db.rs (real db store)
~/Developer/heavy-lock.sh cargo test -p codebot-runtime --features rpc --offline
~/Developer/heavy-lock.sh cargo test -p codebot-db --offline memory
# re-record from the TypeScript (needs bun and node_modules):
bun crates/runtime/tools/record-agent-memories.ts
bun crates/runtime/tools/record-tools.ts
```
