# p2-workspace status: leaf services part 1 (crates/workspace)

## Done
- `crates/workspace` (lib `codebot_workspace`, no binary): `register(&mut Registry, Arc<Workspace>)` adds every endpoint to a `codebot-bridge` registry. Not yet registered in `codebot-core` main (that file is the bridge owner's).
- Explorer, all 15 `explorer:*` request endpoints: roots, list (page 1000, dirs first, natural name order), stat, read (5 MiB editable / 1 MiB truncated, BOM/UTF-16/latin1 sniffing, preview kinds and `codebot-attachment` URLs), write (atomic temp+rename, conflict check, mode kept, latin1 to utf8 fallback), create, rename, trash/reveal (`Desktop` trait; `SystemDesktop` uses the `trash` crate and open/explorer/xdg-open), watch/unwatch + `explorer:changed` events.
- Git: shells out to `git` with the same args, env, 20 s timeout, 32 MiB cap as `explorer-git.ts`; status/log/commit-files/diff and states (`not-repository`, `git-missing`).
- Watching: `notify` crate; port of explorer-watch.ts (150 ms coalesce, `.git`/`node_modules` noise rules, overflow, recursive on macOS/Windows, per-folder on Linux).
- Project file map (`file_map.rs`, from the CURRENT app's `project-file-map.ts`): ported with the same hand-written ignore matcher (not the `ignore` crate, because the TS output must match), endpoints `workspace:file-map.refresh|build`.
- Local servers (`local_server.rs`): registry file, ready/working line parsing, child start/send/stop(grace)/status, restart rule (3 in 10 min, 5 s), free port and open-port checks. Endpoints `workspace:local-server.*`, `workspace:port.*`.
- TS adapter `src/main/rust-bridge/workspace.ts` (+ test): flag `CODEBOT_RUST_WORKSPACE` (off by default), `withRustExplorer(tsService, client, {folders, gitSearchPath})`, file map and local server helpers. Rust gets `folders` and `searchPath` added to each request because the agent list is in TS.
- Fixtures: `tests/conformance/record-workspace.ts` recorded 41 `ws-*.json` from the real TS explorer code (extra `setup` field builds the tree, `${ROOT}` placeholder). `crates/workspace/tests/conformance.rs` replays them against Rust; the bridge stub test and generated-type check also load them.

## Tests
`export CARGO_TARGET_DIR=/Users/ibrahimbisen/CodeBot/cargo-target/p2-workspace; heavy-lock.sh cargo test -p codebot-workspace -p codebot-bridge` (21 unit, 12 behaviour incl. real git, watching, local server child, 1 conformance). Re-record: `bun tests/conformance/record-workspace.ts`. TS: `npx vitest run src/main/rust-bridge/workspace.test.ts`.

## Next (ordered)
1. Register `codebot_workspace::register` in the core binary and wire `withRustExplorer` in the app entry (needs a decision on the owner of those files).
2. Per-call decision: Electron `trash`/`reveal` stay in TS if the `trash` crate behaves differently in packaged apps.
3. Local servers: account publishing, token pin, members/marketplace relays still TS (need central-auth). Windows control pipe (fd 3) is not ported: Rust uses stdin on all platforms.
4. Windows/Linux runs (symlink, rename retry, recursive=false watcher paths untested here).

## Open problems
- `crates/contracts` `ExplorerGitFile.worktree` is non-null in generated Rust types but TS can send null (index null/worktree null cases); Rust outputs here use their own structs, so `explorer:git-status` results with a null worktree would not parse into the generated type. Generator should emit Option.
- Name sort approximates `Intl.Collator` (punctuation < digits < letters, Latin-1 accents folded); exotic scripts can order differently.
- Rust UTF-16 decode replaces lone surrogates with U+FFFD (JS keeps them).
- `file_map` second rewrite includes `.claude/` itself (same as TS).
