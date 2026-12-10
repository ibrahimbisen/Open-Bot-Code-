# REVIEW-PORT: parity review of the Tauri IPC port

Kept by REVIEW-PORT (independent reviewer). Each bug has a failing test, marked `#[ignore = "<id>"]`, in a
`qa_review_*` test file next to the owner's tests. Run one with
`~/Developer/heavy-lock.sh cargo test -p <crate> --test <file> -- --ignored`. A fixed bug: the owner removes the
`#[ignore]`, the test passes, and the owner writes "fixed" and the date in the row.

Severity: critical (trust boundary, data loss, secret leak), high (wrong data written or a boot channel broken), medium
(wrong result or event that the user sees), low (edge case, text, order).

## Open

| Id | Severity | Owner | Channels | Where | Test |
| --- | --- | --- | --- | --- | --- |
| RP-003 | medium | WS, CORE3 (shell) | `explorer:watch`, `explorer:unwatch`, `explorer:changed` | `crates/workspace/src/handlers.rs:26`, `:187`, `:197` | `crates/workspace/tests/qa_review_explorer_watch.rs` `rp003_one_window_unwatch_keeps_the_other_windows_watch`. WS side fixed 2026-12-10 01:50 (`#[ignore]` removed, passes); the shell part is open (see the WS note below) |
| RP-004 | medium | CORE3 (`native.rs`) | `app:open-url` | `crates/tauri-shell/src/native.rs:120` | none yet: the shell has no seam without an `AppHandle` (see below) |
| RP-005 | low | CORE3 (`app_prefs.rs`) | `app:set-remote-session-reuse` | `crates/core/src/app_prefs.rs:610` | `crates/core/tests/qa_review_app_prefs.rs` `rp005_turning_session_reuse_off_removes_the_saved_sessions` |
| RP-006 | low | PREFS | `agent:instructions:reveal` (Windows) | `crates/core/src/prefs/instructions.rs:69`, `:79` | `crates/core/tests/qa_review_prefs.rs` `rp006_reveal_gives_explorer_a_path_without_the_verbatim_prefix` (Windows only; not run here) |
| RP-008 | low | CORE3 (`native.rs`) | `app:open-url` | `crates/tauri-shell/src/native.rs:126`, `:61` | none yet: binary crate; `native::tests::http_link_*` pins the Rust texts (see below) |

### RP-001: a page chooses the explorer's root folders (read, write, rename, trash of any file)

`ipc_invoke` sends the renderer's first argument to the core unchanged (`core.request(&channel, first)`). The
workspace service takes the roots from `params.folders` when the params have them (`folders_for`); only without them it
asks the agent's folders (`config_folders`). The Electron adapter adds `folders` in the trusted main process. In Tauri a
page adds them. Electron: the roots are always `explorerScopeFolders` of the agent; `parseAgentRequest` keeps only
`serverId` and `payload`, so a renderer field `folders` has no effect.

Repro (test): roots = one project folder; `explorer:read` and `explorer:write` with
`{serverId: "local", payload: {scope, path: "<other folder>/secret.txt", ...}, folders: ["<other folder>"]}`. Today
the read answers the file's text and the write changes it. Expected: the refusal "This path is not in the folders of the
project." With the same call a page can write `~/.zshrc` or `~/Library/LaunchAgents/*.plist`.

Fix idea: for a renderer call the shell keeps only the contract's fields (`serverId`, `payload`) of a scoped channel, and
the core never reads trusted fields from a renderer call. Every new renderer method of the port has the same risk: a
port must not read a field that only the main process may set (folders, paths, `searchPath`, ids of the caller) from
the params of a renderer channel.

### RP-002: a page chooses the `git` program that the core starts

Same path as RP-001: `explorer:git-status|log|commit-files|diff` take `params.searchPath` as the `PATH` of the `git`
child (`Git::new(..., params.get("searchPath"), ...)`, then `command.env("PATH", path)`; Rust looks the program up in
the child's `PATH`). A page names a folder with its own `git` file, and the core runs it as the user.

Repro (test): a folder with an executable `git` script that writes a marker file; `explorer:git-status` with
`searchPath: "<that folder>"`. Today the script runs (the marker file is written; the answer is "Git reported an
error: "). Expected: the core uses its own `PATH` (Electron: the main process's login-shell `PATH`).

### RP-003: one window's `explorer:unwatch` stops the watch of every window

Electron keeps one watch per window: `subscriber(event.sender)` is the web contents id, `explorer.unwatch(String(
event.sender.id), ...)` removes only that window's watch, the watch ends when that window reloads or closes, and
`explorer:changed` goes only to the window that watches. The Rust handler uses one subscriber for every call
(`WATCH_SUBSCRIBER = "main"`). In Tauri every window (main and `chat-*`) calls the same core, so: (1) when the main
window and a chat window show the same agent's files, the window that closes its file panel (`dispose` sends
`unwatch`) stops the watch of the other one, and its file tree and Git panel stop updating; (2) each `watch` replaces
the other window's expanded folders; (3) a watch is never released when its window closes or reloads.

Repro (test): `watch` agent-1 as "main" (expanded `sub`), `watch` agent-1 as "chat-agent-1", `unwatch` as
"chat-agent-1", then write `sub/new.txt`: no `explorer:changed` comes. The test names the window `subscriber` in the
params (a proposal: the shell sets it from the web view label after it drops the page's own fields, see RP-001). A
control run without the `unwatch` gets the event.

### RP-004: `app:open-url` ignores the saved external link setting

Electron opens the link with `ExternalLinkOpener.open` (`openLink` in `application-services.ts`): when the setting
`codebot-external-link-preference-v1.json` names an app (`{target: {kind: "app", path}}`), the page opens in that
browser, with the fallback to the default browser and the `onFallback` notice; on Linux the default is `xdg-open`.
`native.rs` calls `app.opener().open_url(link, None)` and never reads the setting, while Tauri already saves it
(`app:set-external-link-preference` is TAURI). Repro: in Settings choose another browser for links, then click a link
in a chat: the default browser opens. Test: the shell is a binary crate and `native::call` needs an `AppHandle`, so a
test needs a seam (a function that maps the link and the setting to the opener call); the owner adds it with the fix.

Update 2026-12-10 02:25: the working tree has the fix (`links.rs`, untracked): `app:open-url` calls `Links::open`,
which reads `external_link.get()` of the core's `AppPreferences`, launches the chosen app (`open -a`, or the command
words on Windows and Linux), falls back to the default handler and sends `app:external-link-fallback` `{name}` to the
focused (else main) window. `open_with` has the seam (`Launcher`). Code read matches `ExternalLinkOpener.open`; moved
to Fixed when `links::tests` pass.

### RP-005: turning the remote session reuse off keeps the saved sessions

Electron's handler saves the preference and then runs `remoteSessionCache.setEnabled(saved.keepBetweenRuns)`. With
`false` the cache removes `codebot-remote-sessions-v1.bin` (the encrypted session ids of the joined servers, see
`remote-session-cache.ts` `#write`/`#remove`), and the next start does not read it. The Rust handler writes only the
preference file. Repro (test): a data folder with `codebot-remote-sessions-v1.bin`; `app:set-remote-session-reuse`
`{keepBetweenRuns: false}`: the file stays. Low today (the Tauri app has no remote client yet), but a user who turns
the reuse off expects the sessions to go, and the file stays from the Electron app.

### RP-006: on Windows the instructions file is revealed with a `\\?\` path

`find_file` uses `std::fs::canonicalize`, which gives a verbatim path on Windows (`\\?\C:\Users\...\AGENTS.md`).
`reveal_instructions` gives that path to `SystemDesktop::reveal`, which runs `explorer /select,\\?\C:\...`. Explorer does
not read verbatim paths: it opens its default folder and selects nothing. Electron: `realpath` gives `C:\...`, and
`shell.showItemInFolder` selects the file. The read and save work (file calls take verbatim paths). Fix idea:
`dunce::canonicalize` (as `crates/workspace/src/paths.rs`) or `strip_verbatim` (as `crates/workflows`). Repro (test,
Windows only): a workspace with `AGENTS.md`, `agent:instructions:reveal`: the revealed path starts with `\\?\`.

### RP-007: after "full access" the agent list in the renderer keeps the old access

`agentPermissionUpdate(agentId, "full")` sends `{access: "full", autoApprove: true}` (the usual permission change).
Electron, access is not `workspace`: the grant is written first; its listener `notifyAgentsChanged()` sends
`agents-changed` at once (with the old access), then `updateAgent` sends the agent's own events (new access). The last
list the renderer gets has `access: "full"`. Rust: `set_approval` builds the same `agents-changed` before the access
update, but `Prefs::call` sends it only after the whole call, while the agent host sends its own events at once
(`AgentDirectory::update_agent`: "The host sends its own events"). So the stale list (old access) comes last and the
renderer shows the old access. Latent until the agent host attaches (`RosterAgents` refuses `update_agent`). Fix idea:
send the answer's events when they happen (a sink in `Answer`), or build the `agents-changed` list at the end of the
call. Repro (test): a directory that sends its events at once; `update-settings {access: full, autoApprove: true}` on
an agent with `workspace` access: the last `agents-changed` has `access: "workspace"`.

### RP-008: `app:open-url` input errors have other texts

Electron: `payloadHandler(stringPayload("URL", INPUT_LIMITS.browserUrl), (url) => openHttpLink(url, openLink))`.

| Input | Electron (`requireString`, `new URL`) | Tauri (`native.rs:126`, `http_link` `:61`) |
| --- | --- | --- |
| not a string | `URL is required.` | `The URL must be text.` |
| `""` or only spaces | `URL is required.` | `Invalid URL.` |
| over 8,192 | `URL is too long.`, UTF-16 units | `The URL is too long.`, Unicode scalars (`chars().count()`) |
| not a URL | `TypeError: Invalid URL` (Node's text, no period) | `Invalid URL.` |

So a URL of 4,097 emoji (8,194 UTF-16 units) opens in Tauri and is refused in Electron. The marketplace shows the
cause of a refused link (`marketplace-controller.ts:1683`). Fix: `require_string("URL", 8192)` with `js_length`, as
`app_prefs.rs` does, and `Invalid URL` for a parse failure; change the texts that `native::tests` pins. Test: the
shell is a binary crate, so the check goes in `native::tests` (owner file).

## Watch (not a bug yet; check when the named part lands)

- W-1 (for CORE3 `agent_groups` and RT-WIRE3, high when turns run in Tauri): the core's `agent:*-memor*` channels
  write `codebot_db::memory::AgentMemoryStore` directly. Electron goes through `AgentMemories`
  (`src/backend/agent/agent-memories.ts`): `clear` raises the agent's epoch, so a `remember` of a running turn that is
  still pending is dropped at the turn's end (`finishTurn` skips a mutation of an older epoch); every change runs
  `stateChanged`, which unloads the agent's threads (`unloadAgentThreads`) so the next turn reads the new essential
  memories. The Rust runtime has the same logic (`codebot_runtime::memory::agent_memories::AgentMemories`, `clear`
  epoch, `state_changed`), but the core channels do not call it. When the agent host keeps an `AgentMemories` for its
  turns, the memory channels must go through that instance, or a cleared memory comes back after a running turn ends.
  Update 02:05: `codebot_app_services::AgentService` now has `list_memories`, `create_memory`, `update_memory`,
  `delete_memory`, `clear_memories`, `set_memory_inclusion` (REV-BD); `agent_groups/memories.rs` still writes the
  store. When the agent service is installed, the channels must call it.
- W-3 (for PREFS and CORE3, 02:05, work in progress): the working tree moved the `agentAdmin`, `agentInstructions` and
  `replies` channels into `channels::GROUPS` and out of `domain_endpoints::RENDERER_METHODS`, and removed
  `app:approval-automation` from `RENDERER_EVENTS`. The shell still allows only `domain_endpoints::renderer_may_call`
  (`crates/tauri-shell/src/core.rs:82`, `Core::has_method`) and `renderer_may_receive` (`core.rs:36`), which read only
  the old lists. If it lands like this, every PREFS channel answers "not implemented" and the approval event never
  reaches a window. `channels::tests::the_app_answers_every_request_of_the_lists` fails then. Check at the next pass. Resolved 02:08: `renderer_may_call` and `renderer_may_receive` now also read `channels::GROUPS`.
- W-4 (for PREFS and the owner of `app:get-approval-automation`): `prefs::agents::wait` runs `Handle::block_on`; it is
  safe on the blocking thread of `Prefs::call`, but a call of `Prefs::approval_automation()` (or any helper that lists
  agents) from an async handler panics ("Cannot start a runtime from within a runtime"). Call it in `spawn_blocking`.
- W-5 (for PREFS, RT-WIRE3 and the coverage tool, 02:10): the PREFS channels now read the agents from
  `AppServices::agents()`; nothing installs the agent host yet (`codebot_agent_host` is not a dependency of the core or
  the shell), so `NotReadyAgents` gives no agents and every `agent:admin:*` read, `agent:instructions:*` and
  `agent:admin:update-*` answer "Agent not found." / the "gone" text. At the checkpoint (`RosterAgents`) the reads came
  from `codebot.db`. The rows are TAURI in `tauri-ipc.md`; they work only when the host is installed. Not a code bug
  of PREFS; check the rows again when `install_agents` runs in the app.
- W-6 (for AUTH, 02:25, `auth` group now registered in `channels/auth.rs`; rows still PORT): two parts of the
  Electron account start are not wired yet. (a) The profile refresh: `application-services.ts:1332-1370` runs
  `centralAuth.refreshProfile()` every `REMOTE_ACCOUNT_CHECK_INTERVAL_MS` (15 min) while the main window has focus
  (start on `focus`, stop on `blur`, `stopProfileRefresh()` at teardown `TEARDOWN_ORDER.updater`), one run at a time
  with one queued. `CentralAuth::refresh_profile` exists; nothing calls it, so a name, avatar or chat color changed on
  another device never shows until restart. (b) `signInPageOpener` deletes `CODEBOT_E2E_SIGN_IN_PAGE_FILE` from the
  environment after it reads it (child processes do not get it); `AccountConfig::from_env` keeps it. Check when the
  `auth:*` rows go TAURI.
- W-7 (for CORE3 `features/logs.rs` and every owner of a `registerSecretValue` call site, 02:25): Electron registers
  the secrets that a page sends (21 call sites in `src/main/ipc/`: `crm-inputs.ts` Stripe key, `vault-handlers.ts`,
  `password-managers-handlers.ts`, `bitwarden-`, `onepassword-connector-handlers.ts`, `provider-handlers.ts` API keys)
  in the process-wide list of `@codebot/logging`, and every `redactText` of the main process (main.log, agent traces,
  step labels, provider status) then hides them. Rust has no process-wide list: `codebot_runtime::redaction::redact_text`
  makes an empty `Redactor` at each call, and `logs.rs:86` uses it for main.log. So a secret that a group gets from a
  page and that then shows in a log line or an error text goes to `main.log` as is. No live channel logs one yet
  (`crm:source-connect` is registered but logs nothing). Ask: one process-wide registry (for example
  `codebot_runtime::redaction::register_secret_values` on a global `Redactor`, read by `redact_text`) before the vault,
  password manager and provider key groups go TAURI.
- W-8 (for SRV2 `channels/host.rs:56` and SRV1 `servers`, 02:35): Electron's `forwardHostStatus`
  (`renderer-forwarders.ts:632`) sends two events to every app window for each new host status: `host:event` with the
  status, then `servers:event` with `withLocalHostSummary(remoteServers.list(), status)` (the local server's name,
  logo, appearance, API URL, remote desktop, state and role). The Rust `on_status` sends only `host:event`. So after a
  rename (`host:update-identity`), a new logo, a start or a host error, the server list of the sidebar keeps the old
  local server until the next `servers:event`. `codebot_host_admin::identity::with_local_host_summary` exists. Check
  when the `servers` group is registered. The `host:*` parsers and the service calls (`start(false)`, `stop(true)`,
  `configure(.., false)`, `requestedBy: None`) match `team-handlers.ts` and `server-inputs.ts` (read 02:35).
- W-2 (for CORE3, RT-WIRE3, every port that sends `data.name`): `contract::rejection` reads only `data.reference`.
  Electron sends `error.toString()`, so an error without a reference shows its name (`AgentLifecycleFailed: ...`,
  `TypeError: ...`); the shim shows `Error: ...` for every such error. Today `agent_groups` sends a name only with a
  reference (same text as Electron). Check each new port that sends a name without a reference.

### WS fix of RP-001, RP-002, RP-003 (2026-12-10 01:50)

- `crates/workspace/src/handlers.rs`: a workspace with its own folder source (`WorkspaceConfig::folders`, every core of
  the Tauri shell) never reads `folders` or `searchPath` from params: the roots are its own folders of the agent, `git`
  runs with the core's own `PATH`. Without a folder source (the Electron sidecar) the trusted TypeScript main process
  still sends both. `subscriber` (identifier, at most 128) names the window of `explorer:watch` / `explorer:unwatch`
  (default `main`); each `explorer:changed` carries `subscriber`; new main-only `workspace:explorer.release
  {subscriber}` ends every watch of a window (Electron `unwatchAll(sender.id)`). The TS adapter drops `subscriber`
  before a change reaches a page.
- Tests: `crates/workspace/tests/renderer_params.rs` (5: page folders ignored with the exact refusal, the main
  process's folders kept, a page's `git` never runs while the main process's PATH is used, per-window watches and the
  release, bad `subscriber` refused), `qa_review_explorer_watch.rs` (un-ignored), `qa_review_renderer_params.rs` (both
  pass with `--ignored`), `src/main/rust-bridge/workspace.test.ts`.
- Open for CORE3 (shell): keep only `serverId` and `payload` of a scoped renderer call and set `subscriber` to the web
  view label for `explorer:watch` / `explorer:unwatch`; send `explorer:changed` only to the window named by
  `subscriber` (and drop the field); call `workspace:explorer.release {subscriber: label}` when a window closes or
  loads another page.

## Fixed

| Id | Severity | Owner | Fixed | Checked by REVIEW-PORT |
| --- | --- | --- | --- | --- |
| RP-001 | critical | WS | 2026-12-10 01:50: a workspace with its own folder source (every core of the shell: `services_config` always sets one) never reads `folders` from params | 02:10: `rp001_renderer_cannot_choose_the_explorer_roots` passes; `#[ignore]` removed. The shell part (keep only `serverId` and `payload`) stays a hardening item under RP-003 |
| RP-002 | critical | WS | 2026-12-10 01:50: `git` runs with the core's own `PATH`; `searchPath` from a page is never read | 02:10: `rp002_renderer_cannot_choose_the_git_program` passes; `#[ignore]` removed |
| RP-007 | medium | PREFS | 2026-12-10 ~02:00: `Prefs::answer` takes an `emit` that sends each event at once; `set_approval` calls the agent service's `notify_agents_changed` (it sends its own event) | 02:10: `rp007_last_agents_changed_event_shows_the_new_access` passes (test rewritten for the `AppServices` API, no `#[ignore]`) |

## Passes

Spot runs of owners' tests, with the command and the result.

- 2026-12-10 02:10 WS: `cargo test -p codebot-workspace --test qa_review_explorer_watch --test renderer_params`: 6
  passed (RP-003 window watches; page folders ignored, main-process folders kept, page `git` never runs, per-window
  watches and release, bad `subscriber` refused). Matches the WS note.
- 2026-12-10 02:10 REVIEW-PORT files: `cargo test --no-fail-fast -p codebot-core --test qa_review_prefs --test
  qa_review_renderer_params --test qa_review_app_prefs -- --include-ignored`: RP-001, RP-002, RP-007 pass; RP-005 fails
  (open, as expected).
