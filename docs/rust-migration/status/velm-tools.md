# velm-tools status: agents read and draw Velm boards (crate `velm-tools`, stream VE)

Crate `crates/velm-tools` (package `codebot-velm-tools`, lib `codebot_velm_tools`), TypeScript
`src/backend/agent/velm-tools.ts` (definitions and router handler) and `src/main/rust-bridge/velm-tools.ts` (the
core port). Behind `CODEBOT_VELM` (off by default). Velm side: `docs/embed/coordination.md` in the Velm clone.

## State
- Done and tested: nine tools, live through velmd's `/snapshot` + `/sync`, the core methods with their registration
  helper, the TypeScript definitions, handler and port. Not wired yet: the lines below go into files other streams
  own (core, runtime, router, catalog, main). Until then the tools exist but no agent sees them.
- Export waits for a velmd route (VB, coordination.md 15:52 and 16:46). Until it exists `velm_export_board` answers:
  "This Velm build cannot export boards yet (velmd has no export route)...". It is not rendered here on purpose:
  Velm's renderer (`vellum-project`) needs wgpu, and a second Board-to-picture mapping would drift from Velm's
  (its own `export.rs` header says so).
- Not committed (the permission layer denies `git commit`). New files staged with explicit paths:
  `crates/velm-tools`, `src/backend/agent/velm-tools.ts`, `src/backend/agent/velm-tools.test.ts`,
  `src/backend/agent/velm-tool-definitions.json`, `src/main/rust-bridge/velm-tools.ts`,
  `src/main/rust-bridge/velm-tools.test.ts`, this file. Commit with:
  `git commit --no-verify -m "velm-tools: agents read and draw Velm boards live" -- crates/velm-tools src/backend/agent/velm-tools.ts src/backend/agent/velm-tools.test.ts src/backend/agent/velm-tool-definitions.json src/main/rust-bridge/velm-tools.ts src/main/rust-bridge/velm-tools.test.ts docs/rust-migration/status/velm-tools.md`
  (no attribution trailer). Cargo.lock: cargo added this crate's entries; the lock is CORE2's, please keep them.

## The tools
| Tool | What it does |
| --- | --- |
| `velm_list_boards` | Boards newest first (id, title, items, last change, folder, starred); `query`; deleted ones only on request. Uses `/api/v1/library`, falls back to `/boards`. |
| `velm_read_board` | Items with id, type, centre, size, rotation, frame, words as Markdown, colours; connectors with their ends; tables, charts, kanbans, mind maps, images, links. Filters (ids, frame, types, query) and pages. |
| `velm_create_board` | A new board (velmd names the id from the title). |
| `velm_add_items` | Stickies, text, shapes, frames (also around named items), connectors (by id or by a `ref` given in the same call), tables, charts, kanbans, mind maps, images (url, path, base64, or a picture Velm holds), link cards. Free spots are found beside the content; a `layout` places them in a grid, row, column or flow. |
| `velm_update_items` | Words, colours, size, place (x/y or dx/dy), frame, lock, z order, connector ends and style, and each widget's own edits (cells, rows, cards, nodes, series). |
| `velm_delete_items` | Items (a frame takes what is on it), optionally the connectors that end on them; locked ones are refused. |
| `velm_arrange_items` | Grid, row, column or flow, optionally onto a frame (filed there, the frame grows). |
| `velm_export_board` | PNG (also shown to the model), SVG or PDF, board or frame, through velmd (pending, above). |
| `velm_import_miro` | A new board from a copied Miro board (the clipboard HTML, or a file holding it), through velmd's importer. |

Every failure is an answer (`success: false`, `{"error": ...}`) that names the field (`items[3].to`) and what to do;
a refused call changes nothing. Schemas: `src/schema.rs`, copied to `velm-tool-definitions.json` (a Rust test keeps
the copy current; `VELM_TOOLS_WRITE_DEFINITIONS=1` rewrites it; a test checks schema fields = fields read).

## How it works
- Live: each board is held as a `vellum_doc::Board` copy per velmd address. A call pulls (`/sync` with an empty
  delta), applies all its edits as one batch, then pushes its new operations and applies what came back, so an open
  Velm tab shows the change at its next sync (it syncs every second: `vellum-web/src/live.rs`) and concurrent edits
  merge by Loro's rules. A failed call drops the copy
  (the next call loads from `/snapshot`), so a half-made change is never sent.
- The push is checked: the reply's version must cover this copy's operations. If not, the whole history is sent once.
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
  starts velmd through the host when it is not running (`VelmHost::connect()`, waits up to 40 s). Without the core:
  `<CODEBOT_USER_DATA>/velm/runtime.json`, then `CODEBOT_VELM_URL` + `CODEBOT_VELM_TOKEN` (development).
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
- Unit (59 with `host`, 58 without): Markdown round trips, geometry, layouts, filing, widgets (table, chart, kanban,
  mind map), colours, shapes, argument checks and error texts, schemas = fields read, the TS copy is current, the
  switch matches velm-host's, the live client's load vectors, picture budget and sizing, PNG shrink.
- `tests/live_velmd.rs` (3), against the real velmd on a temp folder: create, add all eleven kinds, a second client
  (the tab) sees them and merges its own edit made at the same time, update (words, frame move with contents,
  kanban, table, connector, a new picture, a link address), locks, delete with connectors, arrange onto a frame,
  export answer, restart on the same folder keeps everything; plain errors (unknown board, bad refs, wrong key, velmd
  gone); a Miro paste becomes a board.
- `tests/core_wire.rs` (feature `host`, no harness): `velm:tools.*` over the core's real line protocol beside the real
  velm-host: the first tool call starts velmd through the host, velm-host's board list sees the agent's board,
  method errors, and a `velm:restart` (new token) is followed.
- TypeScript: `src/backend/agent/velm-tools.test.ts` and `src/main/rust-bridge/velm-tools.test.ts`: definitions =
  the Rust file, advertised schemas = Rust schemas, gating, handler, port, answer checks, every bridge error worded,
  the size refusal, the `prepare` hook.
- Last run (2026-12-09, macOS, velmd 1.1.0 from the Velm clone): all of the above pass;
  `cargo clippy -p codebot-velm-tools --all-targets` with and without `--features host`: no warnings; biome clean;
  tsc (tsrs) clean on the four TS files and what they import. Windows cross-check from macOS stops in `aws-lc-sys`
  (C headers), the same for every crate that uses ureq; not a code problem.
- Commands (one per lock call):
  - `~/Developer/velm-lock.sh cargo build -p velmd` (in `/Users/omerbisen/Developer/velm`)
  - `~/Developer/heavy-lock.sh cargo test -p codebot-velm-tools --features host --offline`
  - `~/Developer/heavy-lock.sh cargo clippy -p codebot-velm-tools --all-targets --features host --offline`
  - `~/Developer/heavy-lock.sh npx vitest run src/backend/agent/velm-tools.test.ts src/main/rust-bridge/velm-tools.test.ts`
  - velmd comes from `VELMD_BIN`, else `~/Developer/.cargo-target-velm/debug/velmd`; without one the velmd tests skip.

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

## Open problems / next steps
- Export: needs VB's route (coordination.md 16:46: velmd linking `vellum-project`, or its three wgpu uses moved
  behind a feature). The tool already calls `GET /api/v1/boards/{id}/export` and maps its errors.
- velmd's schema-1 stamp bug (coordination.md 15:52, unanswered): worked around here; the web tab still loses edits.
- Without the `prepare` hook (Rust router in Electron), a tool call at the very start could start velmd before
  `velm:configure`; asking VC for `connect()` to wait for the first configure would close that for every caller.
- knip may report the new exports as unused until the lines above are in.
