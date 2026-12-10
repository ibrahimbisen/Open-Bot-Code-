# p2-workspace status: workspace services (crates/workspace) and contracts generation

Owner: WS (wave 2). Flags, all off by default: `CODEBOT_RUST_WORKSPACE`, and with `CODEBOT_RUST_CORE=1` the groups
`explorer` and `localServers` in `CODEBOT_RUST_GROUPS`. With every flag off the app runs the TypeScript code as before.

## Done
- `crates/workspace` (lib `codebot_workspace`): `handlers::register` adds every endpoint to the core registry (core
  registers it; `Background::shutdown` calls `workspace.close()`). All `workspace:*` methods are main-process only
  (`MAIN_ONLY_PREFIXES` in core); only the 15 `explorer:*` channels are on the Tauri renderer allow-list.
- Explorer, all 15 `explorer:*` endpoints: roots, list, stat, read, write, create, rename, trash, reveal, watch/unwatch
  + `explorer:changed` (port of explorer-files.ts / explorer-watch.ts).
- Git, full port of `explorer-git.ts` (this round): repository discovery one and two levels down (400 folders,
  1.5 s budget, batches of 16, `node_modules` skipped), the `repository` choice and `repositories` list, all-branches
  log, pages of 200, empty repositories, refs by hash with the 10 min pause after a slow refs read, the cloud-folder
  timeout text, the same `-c` settings, 32 MiB output cap that stops git at once, SIGTERM then SIGKILL after 2 s.
  Inputs are checked like the TS parsers (`StatusInput::validate` and so on; hashes 4-64 hex, limits, paths), because
  in Tauri the renderer calls `explorer:git-*` directly.
- Local server processes (this round): `children.rs`, methods `workspace:local-server-process.spawn|write|end-input|kill`,
  events `.line` and `.exit`. Same behaviour as a Node child for `LocalServers`: lines split like readline (`\n`,
  `\r\n`, lone `\r`), the environment replaced (not merged), exit code or signal, at most 16 processes, 8 MiB per
  line, ids `[A-Za-z0-9_-]{1,64}`, absolute program paths only, stderr read and dropped (`child.stderr.resume()`).
  `workspace.close()` ends the control input, sends SIGTERM (not on Windows, like `terminate` in TS), then SIGKILL
  after 6 s. TS side `src/main/rust-bridge/workspace-children.ts`: `RustLocalServerProcess` (a `ChildProcess`) and
  `rustLocalServerSpawn`. Wired in `src/main/application-services.ts`: `LocalServers` gets this `spawn` when
  `rustLocalServersEnabled` (CODEBOT_RUST_WORKSPACE, or group `localServers`), on every platform. When the core is not
  ready at spawn time, or for a `stdio` that `LocalServers` does not use (`controlDescriptor`), the process starts in
  Node. Ready line, member and marketplace relays, account publishing and restarts stay in `LocalServers` (TS).
- Windows local server processes (this round, the manager's direction): the core starts them too, with the control
  lines on descriptor 3 exactly as Node gives them, so the child (`local-server-child.ts`, `new Socket({ fd: 3 })`) is
  unchanged. `crates/os/src/node_spawn.rs` (CORE3's crate, which already does the platform FFI; `crates/workspace`
  keeps `unsafe_code = "deny"`) is libuv's `uv_spawn` for `stdio: ["ignore", "pipe", "pipe", "pipe"]` and
  `windowsHide`: the C runtime's handle table in `STARTUPINFO.lpReserved2` (count, CRT flags `FOPEN|FDEV` for the
  `NUL` of descriptor 0, `FOPEN|FPIPE` for pipes, then the handles), duplex byte-mode named pipes (parent end
  overlapped on tokio's IOCP, child end synchronous with `GENERIC_READ|GENERIC_WRITE|WRITE_DAC`), libuv's argument
  quoting, Node's environment rules (names sorted, one per name in any case) and libuv's sorted block with the 11
  variables Windows needs taken from the core when missing, the `.com`/`.exe` program lookup,
  `STARTF_USESTDHANDLES|STARTF_USESHOWWINDOW` with `SW_HIDE`, `CREATE_NO_WINDOW`, and libuv's job object
  (`KILL_ON_JOB_CLOSE`: the server ends with the core, as it ends with Electron today). A kill is
  `TerminateProcess(1)` and the exit event has the signal and no code, as Node reports it. Two differences the child
  cannot see: it inherits only its own handles (`PROC_THREAD_ATTRIBUTE_HANDLE_LIST`; libuv hands every inheritable
  handle to the child, which in the multi-threaded core could leak another process's pipe into a long-lived server),
  and those handles are inheritable only during `CreateProcessW`. The `unsafe` is in `node_spawn/windows.rs` only (a
  SAFETY note per block). A named pipe whose name goes through the environment was not chosen: it would change the
  child and differ from Node. `children.rs`: `controlFd` (0, or 3 on Windows only) and `windowsHide`. TS:
  `controlDescriptor(stdio)` gives 0 or 3; for 3 the control writable is `stdio[3]` and `stdin` is null, like a Node
  child; `rustLocalServerSpawn` has no Windows exclusion and no `platform` option any more.
- Channel folders (this round): `channel_folders::channel_member_folders(&Connection)`, port of
  `ChannelStore.memberFolders` (same SQL, folder list checks, archived rule, member ids). The stored JSON is read like
  `JSON.parse` (`codebot_bridge::line_json`), so a path with a lone UTF-16 surrogate keeps its channel. Recorder
  `crates/workspace/tools/record-channel-folders.ts` runs the real `ChannelStore` on the migration 18 schema and writes
  `crates/workspace/tests/fixtures/channel-folders.json` (7 cases); `tests/channel_folders.rs` replays them. Core
  calls it in `app_config::load_agent_folders` (CORE3, test `channel_folders_come_after_the_agents_own_folders`), so
  the sidecar and the Tauri shell give the explorer the same scope as `explorerScopeFolders`.
- Older lifecycle API `workspace:local-server.start|stop|send|status` and `workspace:port.free|open` (`local_server.rs`):
  tested, kept for the Tauri shell, which has no TS `LocalServers`; no Electron caller. Its ready and working lines are
  read like `JSON.parse` too (REV-RT's change, 19:25, with a test).
- Project file map (`file_map.rs`, `workspace:file-map.refresh|build`): ported from a newer app version. This branch
  has no TS file map (`src/backend/projects/project-file-map.ts` does not exist here), so there is no caller to switch.
- Contracts generation (this round): `scripts/gen-rust-contracts.ts` imports `@typescript/typescript6` (the TS 6
  compiler API as its own npm package, pinned 6.0.2 in package.json and bun.lock) because TS 7 has no JS API.
  `bun run gen:rust-contracts` and `bun run check:rust-contracts` ("Rust contracts are up to date.") run here. CI:
  `.github/workflows/rust-contracts.yml` (drift check + `cargo test -p codebot-contracts` on pull requests to main and
  pushes to rust-rewrite when contracts change). `crates/contracts/tests/generated.rs` checks every conformance
  fixture whose method is a generated endpoint against the generated types (at least 110 checks, 15 explorer channels).
  The generated `ExplorerGitFile.worktree` and `index` are now `Option` (old open problem fixed).
- Fixtures: `tests/conformance/record-workspace.ts` records from the real TS code; 62 `ws-*.json` (21 new git cases
  ws-042 to ws-062 on real repositories built the same way each time: `setup.git`, fixed dates and authors,
  `${REV:repo:rev}` placeholders). `crates/workspace/tests/conformance.rs` replays all of them.

## Not this stream (checked, not duplicated)
- Password CLIs: `op` and `pass-cli` are in `crates/catalog/src/password.rs`, `bw` in `crates/services/src/bitwarden.rs`.
- Connectors (GitHub, 1Password, Bitwarden config and stores): `crates/services/src/connectors.rs`.

## Group routing
- `explorer`: routed inside its service (`withRustExplorer`), real traffic.
- `localServers`: routed inside its service (the process layer above), real traffic when a server is created. It is
  in `SERVICE_ROUTED_GROUPS` (CORE3), so its IPC channels are never sent to core one by one.
- `agentFolders`, `channelFolders`: not routed. Their handlers read and change agent and channel records through the
  TS `AgentService` and `ChannelService` (and open dialogs); core has no write path for those records, and a Rust write
  would leave the TS caches stale. Their read side for the explorer scope is the channel folder module above.

## Tests (2026-12-09 22:10, all pass)
- `~/Developer/heavy-lock.sh cargo test --offline -p codebot-workspace -p codebot-contracts`: workspace 34 unit,
  13 behaviour (real git, watching, both local server APIs), 1 channel folder replay (7 cases), 1 conformance replay
  (62 fixtures); contracts 3 unit, 3 generated, 2 ui-blocks. `cargo clippy --all-targets` on both: no warnings.
- Windows: the crate cannot be cross-checked here as a whole (bundled SQLite needs a Windows C toolchain). A copy
  without the SQLite module (`channel_folders.rs` has no OS-specific code) passes
  `cargo clippy --target x86_64-pc-windows-msvc --all-targets` with no warnings.
- TS (Node 24): `node node_modules/vitest/vitest.mjs run src/main/rust-bridge/workspace-children.test.ts
  src/main/rust-bridge/workspace.test.ts src/main/rust-bridge/routing.test.ts src/main/local-servers` (5 files,
  34 tests). `workspace-children.test.ts` includes a run of `LocalServers` against the real `codebot-core` binary
  (skipped when it is not built, and on Windows).
- Fixture replays through the stubs: `src/main/rust-bridge/conformance.test.ts` 4/4 (also against the real core),
  `cargo test -p codebot-bridge` (15 + 12 + 3). `bun run check:rust-contracts`: up to date. Re-recording the 62
  workspace fixtures gives the same files.
- Real app (2026-12-09 21:15): `./e2e/run.sh --profiles workspace --only team --run-id ws-local-servers-1` (Electron
  dev build, profile `CODEBOT_RUST_CORE=1 CODEBOT_RUST_WORKSPACE=1`): verdict safe, `team` (create a local server,
  wait until online, team API requests, delete) matches the flags-off run, quit leaves no processes. A process
  logger during the run showed the server's main process as a child of Electron with the flags off and as a child of
  `codebot-core` in the `workspace` session, so the process really ran under the core. The e2e stream's full run
  `full-4` (19:06 build) was also safe for `workspace` and for `team` under `all` (`explorer,localServers`).
- Re-record: `bun tests/conformance/record-workspace.ts`, `bun crates/workspace/tools/record-channel-folders.ts`.
- Typecheck: `bun scripts/type-checker.ts --noEmit -p tsconfig.rust-bridge.json`: no errors (run after the last change
  to these TS files). Biome: the TS
  files of this stream are clean, except the old findings of `tests/conformance/record-workspace.ts` (`any` in `run`,
  one `as T`) and its `${ROOT}`/`${REV:...}` placeholder warnings.

## Next (ordered)
1. Run "Verify on a real Windows machine" below (needs Windows; nothing of it can run on this Mac).
2. Windows/Linux runs (symlink, rename retry, watcher paths, git kill) have never run on those systems.

## Verify on a real Windows machine (the Windows spawn is type-checked and clippy-clean here, never run)
Items 1 to 3 run by themselves in the `Test (Windows)` job of `.github/workflows/rust.yml` (windows-latest, marked
experimental, so a failure there does not block) the next time rust-rewrite is pushed: it runs
`cargo test -p codebot-os -p codebot-workspace` among others, and Node is installed on that image. Items 4 to 7 need
a Windows PC with the app.
1. `cargo test -p codebot-os --test node_spawn` (Windows only): the test program starts itself as the child and reads
   descriptor 3 through its C runtime (stdin is `NUL`, descriptor 4 is closed, arguments with spaces, quotes and
   trailing backslashes arrive unchanged, `SYSTEMROOT` comes from the parent); `terminate` gives exit code 1 and then
   `Ok(false)`; dropping a `Child` ends the process; a missing program is `NotFound`. With `node.exe` on PATH, Node
   itself reads descriptor 3 with `new Socket({ fd: 3 })` like the server child (skipped without Node).
2. `cargo test -p codebot-workspace --test behaviour windows_server`: the core's spawn method with `controlFd: 3`
   (write reaches descriptor 3, end of input ends the child with code 0, SIGTERM gives `{ code: null, signal }`,
   `workspace.close()` ends the child through its control input, `controlFd: 4` is refused).
3. Both link: `_get_osfhandle` and `_set_thread_local_invalid_parameter_handler` (UCRT, used by the child side
   `inherited_fd`), and `CreateProcessW` takes `STARTUPINFOEXW` with the handle list and `lpReserved2` together
   (items 1 and 2 show both).
4. The real app, like the 21:15 macOS run: `./e2e/run.sh --profiles workspace --only team` on Windows (flags
   `CODEBOT_RUST_CORE=1 CODEBOT_RUST_WORKSPACE=1`) matches the run with the flags off: the server becomes ready and
   online, the publish control line arrives (team API requests work), Stop and Delete end the server through its
   control input within 6 s (no SIGKILL), no console window flashes, and no process is left after quit. The server
   must run as a child of `codebot-core.exe` (Process Explorer).
5. Ending `codebot-core.exe` in Task Manager ends the server (the job object), as ending Electron does today.
6. A Windows user name or data folder with spaces and non-ASCII letters: `--user-data-dir=` and the environment
   arrive unchanged (the server starts and finds its data).
7. Under a parent job that forbids breakaway (some CI runners and terminals): the job assignment fails and is ignored
   like in libuv; the server then does not end with the core. Note whether that happens on the GitHub runner.

## Open problems
- Name sort approximates `Intl.Collator` (punctuation < digits < letters, Latin-1 accents folded); other scripts can
  order differently.
- Rust UTF-16 decode replaces lone surrogates with U+FFFD (JS keeps them). Same for a channel folder path with a lone
  surrogate (only possible on Windows): the channel and its other folders are kept as in TS, but that one path holds
  U+FFFD, so it names a folder that does not exist (a Rust `String` cannot hold the surrogate).
- `file_map` second rewrite includes `.claude/` itself (same as TS).
