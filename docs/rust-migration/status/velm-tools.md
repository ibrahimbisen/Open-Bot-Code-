# velm-tools status: agents read and draw Velm boards (crate `velm-tools`, stream VE)

Crate `crates/velm-tools` (package `codebot-velm-tools`, lib `codebot_velm_tools`), TypeScript
`src/backend/agent/velm-tools.ts` (definitions and router handler) and `src/main/rust-bridge/velm-tools.ts` (the
core port). Behind `CODEBOT_VELM` (off by default). Velm side: `docs/embed/coordination.md` in the Velm clone.

## State
- Done and tested: ten tools, live through velmd's `/snapshot` + `/sync`, the core methods with their registration
  helper, the TypeScript definitions, handler and port. Wiring into core, runtime, router, catalog and main is done
  by their owners (see "Registration requests"); the runtime catalog's `velm` section is generated from
  `velm-tool-definitions.json`.
- Export works end to end through velmd's `GET /api/v1/boards/{id}/export` (VB2, Velm `crates/velmd/src/export.rs`):
  PNG, SVG and PDF, whole board or one frame, tested against the real velmd. A velmd without the route still gets a
  plain answer ("This Velm build cannot export boards yet").
- REV-VOBC review (2026-12-09): see "Review 2026-12-09" below.
- Not committed (the permission layer denies `git commit`). New files staged with explicit paths:
  `crates/velm-tools` (also the new `src/paths.rs`), `src/backend/agent/velm-tools.ts`,
  `src/backend/agent/velm-tools.test.ts`, `src/backend/agent/velm-tool-definitions.json`,
  `src/main/rust-bridge/velm-tools.ts`, `src/main/rust-bridge/velm-tools.test.ts`, this file. Commit with:
  `git commit --no-verify -m "velm-tools: agents read and draw Velm boards live" -- crates/velm-tools src/backend/agent/velm-tools.ts src/backend/agent/velm-tools.test.ts src/backend/agent/velm-tool-definitions.json src/main/rust-bridge/velm-tools.ts src/main/rust-bridge/velm-tools.test.ts docs/rust-migration/status/velm-tools.md`
  (no attribution trailer). Cargo.lock: cargo added this crate's entries; the lock is CORE2's, please keep them.

## The tools
| Tool | What it does |
| --- | --- |
| `velm_list_boards` | Boards newest first (id, title, items, last change, folder, starred); `query`; deleted ones only on request. Uses `/api/v1/library`, falls back to `/boards`. |
| `velm_read_board` | Items with id, type, centre, size, rotation, frame, words as Markdown, colours; connectors with their ends; tables, charts, kanbans, mind maps, images, links. Filters (ids, frame, types, query) and pages. |
| `velm_open_board` | Shows a board to the user: the app switches to its Velm tab with the board open (core `velm:open-board`, which sends `velm:open-requested` to the window and keeps it 60 s for a tab that starts later). Outside the app (no core host) it says plainly that it cannot. |
| `velm_create_board` | A new board (velmd names the id from the title). |
| `velm_add_items` | Stickies, text, shapes, frames (also around named items), connectors (by id or by a `ref` given in the same call), tables, charts, kanbans, mind maps, images (url, path, base64, or a picture Velm holds), link cards. Free spots are found beside the content; a `layout` places them in a grid, row, column or flow. |
| `velm_update_items` | Words, colours, size, place (x/y or dx/dy), frame, lock, z order, connector ends and style, and each widget's own edits (cells, rows, cards, nodes, series). |
| `velm_delete_items` | Items (a frame takes what is on it), optionally the connectors that end on them; locked ones are refused. |
| `velm_arrange_items` | Grid, row, column or flow, optionally onto a frame (filed there, the frame grows). |
| `velm_export_board` | PNG (also shown to the model, at most 2000 px on its long edge; the saved file keeps full size), SVG (in the answer up to 200 KB) or PDF (one page per frame; needs `save_to`), board or frame, `scale` 0.25 to 4 for PNG, through velmd's route. `save_to` makes a new file only: absolute, not existing, not in velmd's data folder or the native Velm app's folder; a failed write leaves no file. |
| `velm_import_miro` | A new board from a copied Miro board (the clipboard HTML, or a file holding it), through velmd's importer. At most 8 MiB counted in bytes (velmd's limit), refused before anything is sent. |

Every failure is an answer (`success: false`, `{"error": ...}`) that names the field (`items[3].to`) and what to do;
a refused call changes nothing. Schemas: `src/schema.rs`, copied to `velm-tool-definitions.json` (a Rust test keeps
the copy current; `VELM_TOOLS_WRITE_DEFINITIONS=1` rewrites it; a test checks schema fields = fields read).

## How it works
- Live: each board is held as a `vellum_doc::Board` copy per velmd run (address and key: a restarted velmd on the
  same port never gets the old run's copy). A call pulls (`/sync` with an empty
  delta), applies all its edits as one batch, then pushes its new operations and applies what came back, so an open
  Velm tab shows the change at its next sync (it syncs every second: `vellum-web/src/live.rs`) and concurrent edits
  merge by Loro's rules. A failed call drops the copy
  (the next call loads from `/snapshot`), so a half-made change is never sent; a call that panics half way drops it
  too (the poisoned lock is cleared and the copy thrown away).
- The push is checked: the reply's version must cover this copy's operations. If not, the whole history is sent once
  for that push only (a later push sends just its own change again).
  That covers a velmd bug where a schema-1 board loses its load stamp (reported to VB, coordination.md 15:52).
- Pictures: named by BLAKE3 like Velm's own; sized as a paste is (long edge 1200); downloaded or read before the
  board is touched; at most 20 per call, 256 MB together, 2 minutes of download in all; uploaded after the edit is
  checked and before it is sent, so a tab never sees an image whose picture is missing.
- Text: a small Markdown dialect (bold, italic, strike, underline, links). Velm draws no heading or list styles, so
  `# Title` is stored as a bold line and `- item` / `- [ ] item` as `• item` / `☐ item` (what the board shows).
- The app's own rules are followed: default sizes, frame filing by centre, frames grow to hold what is put on them,
  connectors bind to the facing side, locked items are refused unless the same change unlocks them, deleting a frame
  takes its contents.
- Finding velmd: the core installs a locator (`rpc::register`) that reads `VelmHost::connection()` for every call and
  starts velmd through the host when it is not running (`VelmHost::connect()`, waits up to 40 s). The locator also
  gives velmd's data folder (`VelmHost::snapshot().data_dir`), where no tool writes a file, and shows a board
  (`velm_open_board`). Without the core: `<CODEBOT_USER_DATA>/velm/runtime.json`, then `CODEBOT_VELM_URL` +
  `CODEBOT_VELM_TOKEN` (development; the URL must be loopback `http`, so the key never leaves the computer).
- Switch: `CODEBOT_VELM` = `1`, `true`, `on` or `yes`, on macOS or Windows (a test pins this to velm-host's
  reading). The TypeScript side also needs the Rust core (`CODEBOT_RUST_CORE`), because velmd is the core's child.

## Dependencies
- Velm crates by git rev (github.com/ibrahimbisen/Velm @06ee281, a public repository: CI fetches it without a token):
  vellum-doc, -shapes, -table, -chart, -flow, -mindmap, and -link without `net`. None links SQLite, wgpu or egui.
- Loro pinned exactly like Velm's lock (`loro =1.13.7` and its family): a fresh resolution picked a newer
  loro-internal, which is a different encoder. Bump only together with Velm.
- ureq 3.6 (as messaging, services, browser), image 0.25 (header sizes, PNG shrink), blake3, base64.
- Feature `host` (core only): codebot-velm-host, codebot-bridge, tokio.

## Tests
- Unit (65 with `host`): Markdown round trips, geometry, layouts, filing, widgets (table, chart, kanban, mind map),
  colours, shapes, argument checks and error texts, schemas = fields read (and in `TOOL_NAMES` order), the TS copy is
  current, the switch matches velm-host's, the live client's load vectors, picture budget and sizing, PNG shrink,
  `paths` (new files only, never in velmd's or the native app's folder, also through a link), loopback-only
  development URL.
- `tests/live_velmd.rs` (9), against the real velmd on a temp folder: create, add all eleven kinds, a second client
  (the tab) sees them and merges its own edit made at the same time, update (words, frame move with contents,
  kanban, table, connector, a new picture, a link address), locks, delete with connectors, arrange onto a frame,
  restart on the same folder keeps everything; plain errors (unknown board, bad refs, wrong key, velmd gone); a Miro
  paste becomes a board, and its mistakes (both or neither source, relative or unreadable path, over 8 MiB in bytes,
  long title) are refused before velmd is asked; a failed or panicking call never sends its half change; unicode
  (emoji sequences, RTL, combining marks, CJK) in titles, words and search, also as the tab reads them; a board of
  1000 long stickies written in batches of 200, read in pages, merged with a tab's edit; export end to end (empty
  board, PNG shown and saved, scale, a large PNG shown at 2000 px, one frame, unknown frame, SVG in the answer and
  saved, never over a file, PDF with frames and without); `save_to` in velmd's folder refused; `velm_open_board`
  without the app.
- `tests/core_wire.rs` (feature `host`, no harness): `velm:tools.*` over the core's real line protocol beside the real
  velm-host: the first tool call starts velmd through the host, velm-host's board list sees the agent's board,
  `velm_open_board` sends `velm:open-requested {id, title}` and `velm:take-pending-open` answers it, an export into
  the host's data folder is refused, method errors, and a `velm:restart` (new token) is followed.
- TypeScript: `src/backend/agent/velm-tools.test.ts` and `src/main/rust-bridge/velm-tools.test.ts`: definitions =
  the Rust file (ten names in order), advertised schemas = Rust schemas, gating, handler, port, answer checks, every
  bridge error worded, the size refusal, the `prepare` hook.
- Last run 2026-12-09: `cargo test -p codebot-velm-tools --features host` all pass (65 unit plus the velmd-backed
  live tests, velmd built 20:23, about 20:28); `cargo clippy -p codebot-velm-tools --no-deps --all-targets -- -D
  warnings` clean with and without `--features host` (about 23:00; `--no-deps` because `codebot-bridge` has its own
  `result_large_err` findings, not this crate's).
- Commands (one per lock call):
  - `~/Developer/velm-lock.sh cargo build -p velmd` (in `/Users/omerbisen/Developer/velm`)
  - `~/Developer/heavy-lock.sh cargo test -p codebot-velm-tools --features host --offline`
  - `~/Developer/heavy-lock.sh cargo clippy -p codebot-velm-tools --no-deps --all-targets --features host --offline -- -D warnings`
  - `~/Developer/heavy-lock.sh npx vitest run src/backend/agent/velm-tools.test.ts src/main/rust-bridge/velm-tools.test.ts`
  - velmd comes from `VELMD_BIN`, else `~/Developer/.cargo-target-velm/debug/velmd`; without one the velmd tests skip.
  - After a schema change: `VELM_TOOLS_WRITE_DEFINITIONS=1 ... cargo test -p codebot-velm-tools definitions_file`,
    then `bun crates/runtime/tools/gen-tool-catalog.ts` (the `velm` section of the runtime catalog).

## Registration requests (also in integration-health.md)
1. CORE2, `crates/core` (and the same in `crates/tauri-shell`'s in-process core):
   - `Cargo.toml`: `codebot-velm-tools = { path = "../velm-tools", features = ["host"] }`
   - `Services::register_with`, right after VC's `let velm = codebot_velm_host::rpc::register(&mut registry);`:
     `codebot_velm_tools::rpc::register(&mut registry, &velm);`
   - The two methods are for the main process and the agent tool routers only: keep them off every renderer
     allow-list (`codebot_velm_host::RENDERER_METHODS` does not hold them).
   - CI (`.github/workflows/rust.yml`, the test step): add `-p codebot-velm-tools` (its velmd tests skip where there
     is no velmd; `--features codebot-velm-tools/host` also runs `core_wire`).
2. RT-NET / RT-WIRE, `crates/runtime` (the Rust tool router):
   - `Cargo.toml`: `codebot-velm-tools = { path = "../velm-tools" }` (no `host`: the core installs the locator).
   - A handler beside `WebTools` in `src/tools/net/`, added to the `NetRouter` handlers:
     ```rust
     pub struct VelmTools;
     impl NetHandler for VelmTools {
         fn tools(&self) -> Vec<&'static str> {
             if codebot_velm_tools::enabled() { codebot_velm_tools::TOOL_NAMES.to_vec() } else { Vec::new() }
         }
         fn handle<'a>(&'a self, ctx: NetCtx<'a>) -> BoxFuture<'a, HandlerResult> {
             Box::pin(async move {
                 let tool = ctx.call.tool.clone();
                 let args = ctx.call.arguments.clone().unwrap_or(serde_json::Value::Null);
                 // Blocking HTTP to velmd and picture downloads: never on the runtime's threads.
                 let answer = tokio::task::spawn_blocking(move || codebot_velm_tools::run(&tool, &args))
                     .await
                     .map_err(|e| ToolError::Failed(format!("A Velm tool stopped unexpectedly ({e}).")))?;
                 Ok(Some(answer))
             })
         }
     }
     ```
     Before `run`, the same three refusals as the TS router (item 3): a team member's message, an agent that team
     members can see, an external chat or a channel.
   - Catalog (`src/tool_catalog.rs`, `data()`): when `codebot_velm_tools::enabled()`, add one entry per
     `codebot_velm_tools::definitions()` item: namespace `codebot`, tool = `name`, name `codebot.<name>`,
     `description`, `inputSchema` (deferred, found by `tool_search`).
   - Generator (`tools/gen-tool-catalog.ts`): leave the Velm tools out of the generated file, so it never depends on
     the generating shell's `CODEBOT_VELM`: `import { VELM_TOOL_NAMES } from "../../../src/backend/agent/velm-tools";`
     and use `BUILTIN_TOOL_CATALOG.filter((entry) => !VELM_TOOL_NAMES.has(entry.tool))` for `catalog` and `names`.
3. TypeScript (owners of the router, the catalog and main):
   - `src/backend/codebot-tools.ts`: `import { velmToolDefinitions } from "./agent/velm-tools";` and
     `...velmToolDefinitions(),` after `...CRM_TOOL_DEFINITIONS,` (empty unless the tools can run).
   - `src/backend/agent/codebot-tool-router.ts`: `import { handleVelmTool, VELM_TOOL_NAMES } from "./velm-tools";`
     and after the CRM block:
     ```ts
     if (VELM_TOOL_NAMES.has(params.tool)) {
       if (this.#fromRemoteMember(senderAgentId, params.turnId))
         return codeBotToolFailure("A team member's message cannot use Velm boards. Ask the member to open the board in Velm.");
       if (this.#crmAgentVisibleToMembers(senderAgentId))
         return codeBotToolFailure("Team members can see this agent, so it cannot read or change Velm boards. Ask an owner or admin to set this agent to No access for Everyone and for each role, in the server's Roles settings.");
       if (this.#messaging.store.linkForThread(executionThreadId) || this.#channels.store.channelForThread(executionThreadId))
         return codeBotToolFailure("Velm boards do not work in an external chat or a channel. Use them in your own CodeBot chat.");
       const velmResult = yield* handleVelmTool(params.tool, params.arguments);
       if (velmResult) return velmResult;
     }
     ```
     (The boards are this computer's; the same reasons as the CRM's. `#crmAgentVisibleToMembers` may want a general
     name.)
   - Main process (owner of `src/main/index.ts`), after VC's `const velm = attachVelm(lazyBridge(getRustBridge), ...)`:
     `useRustVelmTools(getRustBridge, { prepare: () => velm.api.connectInfo() });`
     (`import { useRustVelmTools } from "./rust-bridge/velm-tools";`). `prepare` makes each call wait until the core
     has the app's folders, so a tool call never starts velmd in a guessed folder.

## Review 2026-12-09 (REV-VOBC)
Fixed, each with a test:
- `save_to` could write into velmd's own data folder (boards, pictures) or the native Velm app's folder
  (`Application Support/Vellum` and its Windows and Linux forms): refused now, also through a symbolic link, and a
  write that fails half way removes its file (`src/paths.rs`, `tools.rs` `save_new`).
- `CODEBOT_VELM_URL` (development) could send velmd's key to another computer: only loopback `http` is taken.
- A call that panicked while it held a board could leave its half-made change in the cached copy, which the next call
  would push: the poisoned copy is dropped.
- Board copies were keyed by address only: a velmd restarted on the same port could get the old run's copy. Keyed by
  address and key now.
- After one whole-history resend a board resent its whole history on every later push (large boards paid for it
  each call): now per push.
- The Miro paste cap counted characters, not bytes, so a non-ASCII paste over 8 MiB went to velmd and got a bare 413.
- Export: velmd's 409s (empty board or frame, PDF without frames) and "holds no snapshot" are worded for the agent.
- New tool `velm_open_board` (deep link from chat: the agent shows the user a board).
Checked and fine: the token reaches velmd only in the `Authorization` header (never a URL or log); board ids are
percent-encoded in every path; pictures are bounded (count, bytes, download time, decoded size); unicode titles and
words round-trip; concurrent tab edits merge.

## Open problems / next steps
- velmd's schema-1 stamp bug: VB2 fixed it in velmd; the whole-history resend stays as a safety net.
- Without the `prepare` hook (Rust router in Electron), a tool call at the very start could start velmd before
  `velm:configure`; asking VC for `connect()` to wait for the first configure would close that for every caller.
- Clickable "open board" links in chat messages need the chat UI's owner (velm-tab.md, request 5); until then the
  agent uses `velm_open_board`.
