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
  events `.line` and `.exit`. Same behaviour as a Node child for `LocalServers`: output cut at `\n` only and passed
  on as it is (`LocalServers` now reads a child's stdout with QA-WT's `onJsonLines`, which keeps a lone `\r`, U+2028
  and U+2029 in the line and drops the `\r` before `\n`; it reads the core's lines the same way, test "gives
  LocalServers the lines a Node child gives"; the old readline-like cut at `\r` was changed 23:35), the environment
  replaced (not merged), exit code or signal, at most 16 processes, 8 MiB per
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

## Tauri app channels without Node (manager's task, 2026-12-10)
Groups: `agentFolders`, `channelFolders`, `macAutomation` (done); `hiddenReload` (done, shell part waits for
SHELL-FEAT); `localServers` (next); `computerUse` moved to WS-B.
Crate `crates/workspace-app` (lib `codebot_workspace_app`, mine); core group modules
`crates/core/src/channels/{agent_folders,channel_folders,mac_automation}.rs` (owner WS) with the dependency line in
`crates/core/Cargo.toml` (CORE3's answer of 02:20). In the Tauri app only (the groups register when the app has a
data folder); Electron is unchanged.
- `agentFolders` (8 requests; the 6 scoped ones in `GROUP.remote`): `createAgentFolders` and its handlers. List, add
  (coverage, protected folders, limit 32, replace), remove, exclusions (root, outside, coverage, limit), the two folder
  dialogs, `browse` (local: `error.team.folderUnavailable`; the service's `browse` for the team API), other servers
  through `RemoteServers::request_decoded` with the contract's answer checks. One change per agent at a time
  (`oneAtATimePerKey`); every call runs to its end even when the bridge drops it, as an Electron handler's promise.
- `channelFolders` (5 requests; 4 scoped): `createChannelFolders` and its handlers (limit 8, member workspaces
  protected). The channel comes from the new `AgentService::get_channel` / `set_channel_folders`.
- `macAutomation` (1 request): `osascript -e <script>` per app in order, 120 s limit (SIGTERM), `-1743` on stderr is
  `denied`; other systems: every app `failed`, nothing runs.
- Shared through `Context::shared`: `FolderPicker` (`pickFolder`: one folder dialog of the app at a time; the
  projects' `projects:choose-folder` must use the same one), `ProjectContexts` (the projects set their source,
  `setAgentProjectContextSource`; until then no agent is in a project). Member folders of an agent: `codebot.db`
  (`channel_member_folders`). The dialog: `context.services.shell().show_open_dialog` (CORE3's shell effects).
- Parity tests, recorded from the real Electron handlers through `ipcMain` (vitest, `electron` mocked; run:
  `PATH=<node 24>/bin:$PATH node_modules/.bin/vitest run --config crates/workspace-app/tools/vitest.config.ts`):
  - `tools/record-folder-groups.test.ts` on a real folder tree (links, missing folders, a file, 502 subfolders) with
    fakes for the agent service, the channel service, the remote servers and the dialog: 172 agent steps, 52 channel
    steps (with two overlapping dialogs), 8 `browse` cases, 116 remote answer checks. `tests/folder_groups.rs`
    replays all of them: answers, error texts and references, and every effect in order (agent updates, channel
    saves, capability checks, remote requests, dialogs).
  - `tools/record-mac-automation.test.ts` with a fake `osascript` first on `PATH` (never the real one): 15 cases on
    macOS, Linux and Windows. `tests/mac_automation.rs` replays them with the same fake, with its arguments.
- Known differences: the folder browser's order (`browse`, the team API only) uses the root collation, Electron the
  locale of `app.getLocale()` (tailored orders such as Swedish "å" differ); the dialog's parent is the main window
  (CORE3's effects), Electron's `getDialogParent` takes the focused chat window when there is one.
- Waiting for others (until then the channels answer as a not-ready Electron app): RT-WIRE3/REV-THREADS implement
  `get_channel` and `set_channel_folders` on their agent service. (WF-PORT now sets the `ProjectContexts` source.)
- Verified 2026-12-10 03:00: `cargo test -p codebot-workspace-app` (29 lib, 3 folder groups, 1 macOS Automation),
  `cargo clippy -p codebot-workspace-app --all-targets -- -D warnings` clean, `cargo test -p codebot-core --lib --
  channels` 17 passed; my Rust files formatted with `max_width=120,use_small_heuristics=Max` (the repo's style).

### Handoff (2026-12-10 05:00)
Done this round (commits 9cfc354cc, 8206de05c, 03d7aff71; every crate green):
- `hiddenReload`, the window-free part: `crates/workspace-app/src/hidden_reload.rs` (policy with the JS `Number()`
  and `Math.round` rules, answer check, `Watch` = `followHiddenReload` over a `Host` trait, same log texts and fields).
  Core re-exports it as `codebot_core::channels::hidden_reload::watch`. `tests/hidden_reload.rs` replays
  `crates/tauri-shell/src/ws_groups/fixtures/hidden-reload.json` (recorder `tools/record-hidden-reload.test.ts`): 127
  policies, 26 answers, 8 timer scenarios, every effect in order.
- `hiddenReload` shell glue `crates/tauri-shell/src/ws_groups/` (`mod.rs` with `CHANNELS`, `hidden_reload.rs` driver
  on tokio timers, `process_memory.rs` = `shell:process-memory`: macOS `_webProcessIdentifier` + `proc_pid_rusage`
  footprint, other systems an error; `content_process_id` for SHELL-FEAT). In the build once CORE3 commits its `main.rs`
  (integration-health.md, WS 04:35). Clippy on the shell with CORE3's `main.rs` (the three lines are in its working copy): no warning in `ws_groups`. SHELL-FEAT's four functions are stand-ins that say
  "no" (no request is sent, nothing reloads); `browser::visible` is real now. Tauri has no `show`/`restore` events
  and no `isCurrentlyAudible` (no `audio` blocker).
- RP-013 `explorer` remote rows: `crates/workspace-app/src/explorer_remote.rs` (input checks in TS order and texts,
  answer guards and decoders of `explorer-v1`, `reveal` refused, `watch`/`unwatch` null).
  `codebot_workspace::handlers` sends the 15 scoped channels with a `serverId` other than `"local"` there (installed
  by `channels/agent_folders.rs`). `tests/explorer_remote.rs` replays 638 steps and 549 decoder samples recorded from
  the real `explorerIpcHandlers` (`tools/record-explorer-remote.test.ts`). Served only when CORE3 makes
  `routes_remote` true for them (request WS 04:35).
- W-12: fixed by WF-PORT (`channels/projects.rs` sets the `ProjectContexts` source); nothing left for WS.
- `node_path.rs` clippy break: not reproducible; workspace-app clippy clean.
- `computerUse` moved to WS-B (manager, 04:45); WS notes for them in integration-health.md (WS 04:50).

Next, in order:
1. After CORE3's `main.rs` lines: run the shell, check `shell:process-memory` from the main page, then the shim
   (`define` in `web/vite.config.ts`, `electron-shim.ts`, test in `electron-shim.dom.test.ts`).
2. `localServers` (3 requests): handlers are `requireString` (`name` max 32, `serverId` max 128) then
   `LocalServers.create/restart/delete`. The Tauri app has no `LocalServers` yet (886 TS lines, starts HEADLESS's
   child; `crates/local-server` still in staging). Needs a service slot in app-services (CORE3) or a WS port of
   `LocalServers` on `workspace/children.rs`; decide with HEADLESS/WS-B and CORE3.
3. Coverage (`ipc-coverage.ts --write`, 05:05: 932 of 995 TAURI): the rows of `hiddenReload` stay PORT until CORE3's `ipc-coverage.ts` reads `ws_groups::CHANNELS`.
4. Windows `node_spawn` check for `x86_64-pc-windows-msvc`: target not installed here, not run.

Tests (2026-12-10 05:00):
- `$OBC/tools/heavy.sh cargo test -p codebot-workspace-app --offline`: 31 lib, explorer_remote 3, folder_groups 3,
  hidden_reload 3, mac_automation 1, all pass.
- `cargo clippy -p codebot-workspace -p codebot-workspace-app --all-targets --offline -- -D warnings`: clean.
- `codebot-core` with my changes: compiles, no warning in `agent_folders.rs` or `hidden_reload.rs` (checked in a
  private copy with the committed `computer_use.rs`, because WS-B's working copy of it did not compile at 04:55).
- Shell: `cd $OBC/tmp/ws-shellcheck && $OBC/tools/heavy.sh cargo clippy -p
  codebot-tauri-shell --offline`.
- Re-record: `node_modules/.bin/vitest run --config crates/workspace-app/tools/vitest.config.ts` (Node 24).

## WS-B: `computerUse` (owner WS-B since 2026-12-10, was WS)

Electron: `src/main/ipc/computer-use-handlers.ts` (6 requests) and the event `computer-use:highlight-placement`.
My paths: `crates/core/src/channels/computer_use.rs`, `crates/tauri-shell/src/ws_groups/computer_use.rs` (WS keeps
the rest of `ws_groups/`), this section. Coordination: integration-health.md, 04:41 WS-B.

State (2026-12-10 05:45): `computer-use:get-state` is TAURI (f63042446; 5 unit tests pass, clippy clean, coverage
939 of 995). Left: the 5 shell requests (waiting for CORE3's `objc2-app-kit` features for the drag and the icon;
open, close and reveal need nothing more and come first), and the event (no owner; manager asked).

Reading of the manager's rule "cua supervision through the Rust remote crate, `CODEBOT_RUST_REMOTE` stays off": the
Tauri app uses `codebot_remote::supervisor::Supervisor` in process (it has no TS runtime to choose); Electron's flag
and routing are not touched; the answers are those of Electron's default path (the message is the English source text,
as `renderRustState` gives it). Manager: correct me here if you meant something else.

Split:
- Core (`channels/computer_use.rs`): `computer-use:get-state`. `ComputerUse::shared(context)` is the one driver of the
  process, made at the first call (nothing starts the driver at app start; Electron warms it up at start, not ported),
  with the options of `application-services.ts`, the diagnostics log `logs/remote/cua-driver.log` (1 MiB, then `.1`;
  token redaction) and the stop at `TEARDOWN_ORDER.cuaDriver` (110.5). Other groups that need the driver (the agent
  host's MCP config, `mcpServerForProviders`) use `ComputerUse::shared(context).supervisor()`.
- Shell (`ws_groups/computer_use.rs`, not written yet): `open-permission-pane` (parse: "Unknown macOS permission.";
  `MAC_PERMISSION_URLS` through the opener; then the help window, a failure only logged "The Computer Use permission
  steps could not be shown."; then the core's state), `close-permission-help`, `get-permission-app`,
  `start-permission-app-drag`, `reveal-permission-app`. The sender is the web view label; the help window is label
  `computer-use-permission-help`, 340 x 322 at the top right of the work area of the display under the cursor
  (x = right - 340 - 16, y = top + 52), not resizable, on top, no taskbar, page `index.html?mode=..&surface=
  computer-use-permission-help&permission=<id>` (`&application=sunshine` for Sunshine), shown after it loads unless a
  newer show or a close came first (the generation rule of `ComputerUsePermissionHelpWindowController`).
  Needs from CORE3 (the shell's `Cargo.toml`): `objc2-app-kit` features for the file drag (`NSDraggingItem`,
  `NSDraggingSession`, `NSDraggingSource`, `NSPasteboardItem`) and for the 32 x 32 PNG icon (`NSBitmapImageRep`,
  `NSImageRep`).
- Event `computer-use:highlight-placement`: Electron's `ComputerUseHighlightController` (highlight window over the
  agent's target app, the driver daemon's sessions and windows). No Rust owner: asked the manager to assign it.

Known differences (core): the driver is resolved once (Electron again at each check while it has none); Linux
`foregroundInput` and the agent display environment are not set; the development bundle id is Electron's
(`com.github.Electron`), as in `application-services.ts`.

Tests: `cargo test -p codebot-core --lib computer_use` (texts against the TS message file, `renderRustState`, token
redaction, the log rotation, the state without a driver to start with fakes that panic if a process starts). The real
driver, the System Settings links and a real drag are never run in tests.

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

## Tests (2026-12-09 23:55, all pass)
- `~/Developer/heavy-lock.sh cargo test -p codebot-workspace --offline` (23:40, with the line change): 34 unit
  (`cuts_lines_at_newlines_only` replaces the readline-like test), 13 behaviour (real git,
  watching, both local server APIs; the process test also checks that `controlFd` 3 and 4 are refused off Windows and
  that 300 kB of stderr does not stop a process), 1 channel folder replay (7 cases), 1 conformance replay (62
  fixtures). Contracts (unchanged since 22:10): 3 unit, 3 generated, 2 ui-blocks.
- `cargo test -p codebot-os --offline` (23:25): 77 unit tests, 6 of them `node_spawn` (the CRT table bytes, libuv's
  quoting examples and a round trip through the C runtime's argument rules, the environment block, the program lookup,
  the refusals of `prepare`); `tests/node_spawn.rs` (5 tests) and the Windows behaviour test of the workspace crate
  are Windows only.
- `cargo clippy --all-targets` (macOS) on both crates: no warnings (23:06; `codebot-workspace` again 23:38). For
  `x86_64-pc-windows-msvc` (`--all-targets`, so with the Windows-only tests): `codebot-os` directly (22:53) and
  `codebot-workspace` as a copy without its SQLite module (23:39, with the line change; bundled SQLite needs a Windows
  C compiler, and `channel_folders.rs` has no platform code): no warnings.
- TS (Node 24, 23:32): `node node_modules/vitest/vitest.mjs run src/main/rust-bridge/workspace-children.test.ts
  src/main/rust-bridge/workspace.test.ts src/main/rust-bridge/routing.test.ts src/main/local-servers` (5 files,
  38 tests, none skipped). New: `controlDescriptor` against Node's `stdio` defaults, the control writable on
  `stdio[3]`, a `stdio` that falls back to Node, and `LocalServers` with `platform: "win32"` over a fake core (no
  SIGTERM, stopped by the end of its control input). `workspace-children.test.ts` also runs `LocalServers` against
  the real `codebot-core` binary (built 23:08, after the last Rust change) with a Node stand-in server that reads its
  control lines like the app does (stdin, or descriptor 3 on Windows); it is skipped only when the binary is missing.
  23:51, against `codebot-core` built 23:43 (with the line change): the five files above plus
  `qa-line-framing.test.ts` (QA-WT), 6 files, 66 tests pass (the parity test "gives LocalServers the lines a Node
  child gives" and the real-core run among them).
- Fixture replays through the stubs: `src/main/rust-bridge/conformance.test.ts` 4/4 (also against the real core),
  `cargo test -p codebot-bridge` (15 + 12 + 3). `bun run check:rust-contracts`: up to date. Re-recording the 62
  workspace fixtures gives the same files.
- Real app (2026-12-09 23:55, after all of this round's changes): `e2e/run.sh --profiles off,workspace --run-id
  ws-off-workspace-1` (sidecars built 23:43 with the line change, every scenario): `workspace` verdict safe, all 25
  columns ok and equal to flags off (among them `team`: a local server created through the core, online, team API,
  deleted), quits leave no processes, Rust processes seen: `codebot-core`; Tauri shell check pass.
- Real app (2026-12-09 21:15): `./e2e/run.sh --profiles workspace --only team --run-id ws-local-servers-1` (Electron
  dev build, profile `CODEBOT_RUST_CORE=1 CODEBOT_RUST_WORKSPACE=1`): verdict safe, `team` (create a local server,
  wait until online, team API requests, delete) matches the flags-off run, quit leaves no processes. A process
  logger during the run showed the server's main process as a child of Electron with the flags off and as a child of
  `codebot-core` in the `workspace` session, so the process really ran under the core. The e2e stream's full run
  `full-4` (19:06 build) was also safe for `workspace` and for `team` under `all` (`explorer,localServers`).
- Re-record: `bun tests/conformance/record-workspace.ts`, `bun crates/workspace/tools/record-channel-folders.ts`.
- Typecheck: `node node_modules/typescript/bin/tsc --noEmit -p tsconfig.rust-bridge.json` (TypeScript 7.0.2, 23:3x,
  after the last change to these TS files): no errors (earlier rounds: `bun scripts/type-checker.ts`, same config).
  Biome: the TS files of this stream are clean, except the old findings of `tests/conformance/record-workspace.ts` (`any` in `run`,
  one `as T`) and its `${ROOT}`/`${REV:...}` placeholder warnings.

## Next (ordered)
1. Run "Verify on a real Windows machine" below (needs Windows; nothing of it can run on this Mac).
2. Windows/Linux runs (symlink, rename retry, watcher paths, git kill) have never run on those systems.

## Verify on a real Windows machine (the Windows spawn is type-checked and clippy-clean here, never run)
Items 1 to 3 run by themselves in the `Test (Windows)` job of `.github/workflows/rust.yml` (windows-latest, marked
experimental, so a failure there does not block) the next time rust-rewrite is pushed: it runs
`cargo test -p codebot-os -p codebot-workspace` among others, and Node is installed on that image. Items 4 to 8 need
a Windows PC.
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
4. `node node_modules/vitest/vitest.mjs run src/main/rust-bridge/workspace-children.test.ts` with `CARGO_TARGET_DIR`
   set to a target folder that has a built `debug/codebot-core.exe`: `LocalServers` over the real core, with a Node
   stand-in server that reads its control lines from descriptor 3 (the test skips itself without the binary).
5. The real app, like the 21:15 macOS run: `./e2e/run.sh --profiles workspace --only team` on Windows (flags
   `CODEBOT_RUST_CORE=1 CODEBOT_RUST_WORKSPACE=1`) matches the run with the flags off: the server becomes ready and
   online, the publish control line arrives (team API requests work), Stop and Delete end the server through its
   control input within 6 s (no SIGKILL), no console window flashes, and no process is left after quit. The server
   must run as a child of `codebot-core.exe` (Process Explorer).
6. Ending `codebot-core.exe` in Task Manager ends the server (the job object), as ending Electron does today.
7. A Windows user name or data folder with spaces and non-ASCII letters: `--user-data-dir=` and the environment
   arrive unchanged (the server starts and finds its data).
8. Item 6 again with the app started from a terminal (PowerShell, Windows Terminal) as well as from the Start menu.
   When Windows refuses the job assignment (possible when the core itself runs in a job that does not take a nested
   job), the error is ignored like in libuv, and the server would then outlive the core.

## Open problems
- Name sort approximates `Intl.Collator` (punctuation < digits < letters, Latin-1 accents folded); other scripts can
  order differently.
- Rust UTF-16 decode replaces lone surrogates with U+FFFD (JS keeps them). Same for a channel folder path with a lone
  surrogate (only possible on Windows): the channel and its other folders are kept as in TS, but that one path holds
  U+FFFD, so it names a folder that does not exist (a Rust `String` cannot hold the surrogate).
- `file_map` second rewrite includes `.claude/` itself (same as TS).
- Windows (CORE3's review, 23:30): a process that another thread of the core starts with `std::process::Command` during
  the `CreateProcessW` call of a server also inherits the server's pipe ends (std passes `bInheritHandles = TRUE`
  without a handle list; the window is the call itself). The server's output pipe then ends only when that process
  ends too: the exit event still comes (it waits at most 2 s for the last lines), only the reader task stays until
  then. Node has the same limit; the core's own server starts cannot cause it (handle list, one start at a time).
