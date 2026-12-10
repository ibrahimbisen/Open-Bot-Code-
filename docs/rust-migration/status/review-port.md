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
| RP-005 | low | CORE3 (`app_prefs.rs`) | `app:set-remote-session-reuse` | `crates/core/src/app_prefs.rs:610` | `crates/core/tests/qa_review_app_prefs.rs` `rp005_turning_session_reuse_off_removes_the_saved_sessions` |
| RP-006 | low | PREFS | `agent:instructions:reveal` (Windows) | `crates/core/src/prefs/instructions.rs:69`, `:79` | `crates/core/tests/qa_review_prefs.rs` `rp006_reveal_gives_explorer_a_path_without_the_verbatim_prefix` (Windows only; not run here) |
| RP-009 | medium | RT-WIRE3 (`AgentHost`), CATALOG (rows) | all 10 `crm:*` (flipped TAURI) | `crates/core/src/channels/crm.rs:56`, `crates/app-services/src/agents.rs:911` | `crates/core/tests/qa_review_crm.rs` `rp009_a_crm_change_reaches_the_app_windows` |
| RP-010 | medium | HOSTADMIN, PROV-ADMIN | `host-admin:set-provider-environment`, `host-admin:set-provider-instance` (registered, live) | `crates/host-admin/src/ports.rs:88`, `crates/core/src/channels/host_admin.rs:151` | `crates/host-admin/tests/qa_review_host_admin.rs` `rp010_removing_a_sensitive_variable_without_a_credential_store_is_refused` |
| RP-011 | medium | HOSTADMIN | `host-admin:set-browsing-memory` (registered, live) | `crates/host-admin/src/ports.rs:34`, `crates/host-admin/src/handlers.rs:230` | `crates/host-admin/tests/qa_review_host_admin.rs` `rp011_turning_browsing_memory_off_deletes_the_saved_browsing_steps` |
| RP-012 | medium | HOSTADMIN, VOICE-B | `host-admin:get-voice-model`, `host-admin:change-voice-model` (registered, live) | `crates/core/src/channels/host_admin.rs:151`, `crates/host-admin/src/voice.rs:170` | `crates/core/tests/qa_review_host_admin_wiring.rs` `rp012_the_local_voice_model_answers` |
| RP-013 | high | CORE3 (shell limit), PREFS (`agentAdmin`, `agentInstructions`, `replies`) | 26 TAURI rows (see below) | `crates/core/src/channels/agent_admin.rs`, `agent_instructions.rs`, `replies.rs` (`remote: &[]`); `crates/tauri-shell/src/contract.rs` `require_local_server` | `crates/core/tests/qa_review_remote_routing.rs` `rp013_flipped_channels_with_a_remote_branch_route_other_servers` |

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

Update 2026-12-10 02:15: the working tree has the fix (`links.rs`, untracked): `app:open-url` calls `Links::open`,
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

So a URL of 4,097 emoji (8,194 UTF-16 units) opens in Tauri and is refused in Electron (checked with Node:
`new URL("not a url")` throws `TypeError: Invalid URL`; `"😀".repeat(4097).length` is 8194). The marketplace shows the
cause of a refused link (`marketplace-controller.ts:1683`). Fix: `require_string("URL", 8192)` with `js_length`, as
`app_prefs.rs` does, and `Invalid URL` for a parse failure; change the texts that `native::tests` pins. Test: the
shell is a binary crate, so the check goes in `native::tests` (owner file).

### RP-009: no `crm-changed` reaches the app windows

Electron: every CRM change calls `changed`, which is `agentService.notifyCrmChanged()`. The changes are
`setSettings` (on or off), `apply` (ok), the source actions, the end of every Stripe sync, and the 5-minute poll.
The call sends `agent:event` `{ serverId: "local", event: { type: "crm-changed" } }` to every app window
(`forwardAgentEvent`). The CRM page reloads on it (`crm-port.ts` `onChanged`, `crm-controller.ts` `reload`).

Tauri: `channels/crm.rs:56` passes `services.agents().notify_crm_changed()`. No `AgentService` overrides
`notify_crm_changed` (the trait default at `app-services/src/agents.rs:911` does nothing), and the core installs no
agent host. So the CRM page does not see the end of a background Stripe sync: the source stays "syncing" until the
user acts. A change in one window does not reload the other windows.

CATALOG asked RT-WIRE3 for the override (integration-health, CATALOG item 5), but the 10 rows are TAURI now. Fix: when
`AgentHost` is installed, override `notify_crm_changed` with `emit({ type: "crm-changed" })`. Until then, use the path that
`workflows/service.rs:161` (`agent_event`) already uses: call `services.agents().emit_event(event, None)`, and when
it returns false, send `agent:event` `{serverId: "local", event}` through `Context::emit`.
The same loss is in `leftover` (CATALOG-B, registered, rows PORT). `LeftoverHost::notify`
(`app-catalog/src/leftover/host.rs:278`) calls `emit_event` and ignores the `false`, so `leftover-changed` and the
reminders reach no window. Repro (test): start the core with a data folder
and an app-event sink. `crm:set-settings {enabled: true}` returns `{enabled: true}`, but no
`agent:event` with `crm-changed` arrives.

### RP-010: a sensitive provider variable can be removed while its secret value stays stored

The `hostAdmin` group is registered in the core, so the renderer reaches it now. The core installs no
`ProviderSecrets` (`channels/host_admin.rs` never calls `set_secrets`), so `HostAdmin` uses `NoSecrets`. Its
`set_secrets` refuses a write with "not ready", but a delete returns `Ok` and does nothing (`ports.rs:88`). The result:

- `get-provider-environment` shows every sensitive variable as `stored: false`.
- Every save that keeps a sensitive variable (`value: null`) is refused (`customAgentEnvValueMissing`).
- A save with a new value is refused ("not ready").
- The only save that works removes the sensitive variables. Electron then deletes their values from the provider
  credential store (`setSecrets([[name, null]])`). Tauri writes the file without the names and deletes nothing.
  So the API keys stay in the credential file, and no name points to them.

`set-provider-instance` has the same path (`codebot:provider-env:<provider>@<account>:<name>`).

Fix: install the real store in the core. `codebot_provider_admin::credentials` already has `secret` and
`set_secrets`; call `host_admin(context).set_secrets(...)`. Until then, `NoSecrets::set_secrets` must refuse a
delete too, so that the file and the store stay in step.

Repro (test): the file lists `API_TOKEN` as sensitive, with no secrets installed.
`set-provider-environment {provider: claude, variables: []}` succeeds, and the file loses `API_TOKEN`.

### RP-011: turning browsing memory off keeps the user's browsing history

Electron: `browsingMemory.onChange(({ enabled }) => { if (!enabled) userBrowsing.clear() })`. `clear` removes
`codebot-browsing-steps-v1.json`, which holds the hosts and paths of the pages that the user opened. The handler
in `handlers.rs:230` calls `self.user_browsing().clear()`, but the core installs no `UserBrowsing`, and
`NoUserBrowsing::clear` does nothing. So the user turns "learn from browsing" off, the answer is `{enabled: false}`,
and the history stays on disk. This is a privacy promise that is not kept. Fix: install a `UserBrowsing` that removes
the file (and its write path), as `UserBrowsingLog.clear` does. At minimum, the default must delete the file in the
data folder. Repro (test): with memory on and a steps file present, `set-browsing-memory false` returns
`enabled: false`, but the file stays.

### RP-012: the voice model of this computer answers "not ready"

Electron `getVoiceModel` (local) is `voiceModel.snapshot()` of `HostVoiceModelService`, over the voice service
that also answers `voice:*`. The core registers the `voice` group (`codebot_voice`, `dictation.get_model_statuses`),
but `channels/host_admin.rs` never calls `host_admin(context).set_voice(...)`. So `HostAdmin` keeps the default
`VoiceModels`, and every method answers `error.app.notReady`. Settings > Server > Voice model shows an error, and
"download" or "remove" fails. Fix: install a `VoiceModels` adapter over the shared voice service of the `voice` group.
Repro (test): start the core with a data folder; `host-admin:get-voice-model {serverId: "local"}` answers an error.

### RP-013: flipped channels refuse every other server, now that servers are live

The core now registers `servers` (`channels/servers.rs`: the manager reads `codebot-remote-servers-*.json`, installs
itself with `services.install_servers`, and starts the event sockets). So the user's joined servers are listed and
can be selected in Tauri.

For another server, Electron sends these 26 TAURI channels to the host (`remoteServers.request(serverId, ...)`).
They are 19 `agent:admin:*` (host settings, backup models, new chat, plan card, builtin memory, fast mode, agent
defaults, default choice, browser computer sharing, settings), `agent:instructions:read` and `:save`, and 5
`replies:*`. Their groups have `remote: &[]`, so the shell refuses them with "Remote server not found."
(`require_local_server`). The settings, the instructions and the reply rules of every agent on a joined server do not
open.

"Limits of the TAURI rows" in `tauri-ipc.md` says that the shell has no server client yet. That is no longer true.

Fix: each group routes another server itself, through `services.servers()`, with the capability checks and texts of
the TypeScript `remote*` helpers (`error.agent.settingsLocalOnly`, ...). Then list the channels in `remote`. Until
then, mark these rows as local-only in `tauri-ipc.md`. The same gap is in the PORT groups that are registered now
(`workflows` 30, `projects` 23, `vault` 5, `password-managers` 4, `bitwarden` 3, `routines` 14,
`routine-results` 3): they must route, or stay off, before their rows flip. Repro (test): `routes_remote` is false
for all 26 channels.

## Watch (not a bug yet; check when the named part lands)

- W-11 (for CORE3 and every agent that writes a core test, 02:28, TEST SAFETY): `Services::register_with` with a
  `user_data` folder registers every channel group, and the `vault` group starts the connectors at once
  (`channels/vault.rs` `tokio::spawn(started.start())` -> `VaultService::load` -> `cipher.can_persist()` ->
  `SecretStorage::key_for_write` / `is_encryption_available`). In an integration test (`crates/*/tests/*.rs`)
  `cfg!(test)` is false for the core, so `Context::new` does not choose the test keys, and the key source is
  `KeySource::System`: the macOS Keychain item "OpenBot Code Safe Storage" of the user's real app (`create: true`).
  So any core integration test that starts the core with a data folder reads the user's real key store. REVIEW-PORT's
  own RP-005 test was one; it now calls `codebot_core::channels::use_test_keys(None)` first (02:28). Ask (CORE3): make
  the safe choice the default. For example, the core uses the system key store only when the shell says so (a
  `ServicesConfig` field that only `tauri-shell` sets outside test mode); every other start uses test keys.
- W-12 (for WF-PORT, WS, CORE3, 02:43): `agentFolders` and `projects` are both registered now, but nothing sets the
  source of the shared `codebot_workspace_app::ports::ProjectContexts` (`channels/agent_folders.rs:51`). Electron sets
  it at the start of the projects (`setAgentProjectContextSource`). So for an agent in a project, Tauri sees no project:
  - `agent-folders:add`: a project folder is "added" as an own folder, where Electron says "covered".
  - The coverage uses the agent's workspace, not the project workspace, and the shared folder even when the
    lock is enforced.
  - `agent-folders:exclude` of a subfolder of a project folder is refused "outside".
  - The effective folders lack the project folders.
  This was already asked in integration-health (item at line ~159). It becomes a bug when the `agent-folders:*` rows
  flip. Fix: `set` it to `projects(context).0.project_contexts().agent_project_context(id)` in the `projects` register,
  and `clear` it at the stop.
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
  agents) from an async handler panics ("Cannot start a runtime from within a runtime"). Call it in `spawn_blocking`. Resolved
  02:20: `wait` uses `block_in_place` on a multi-thread runtime (the core's); a current-thread runtime still needs a
  blocking thread, as its comment says.
- W-5 (for PREFS, RT-WIRE3 and the coverage tool, 02:10): the PREFS channels now read the agents from
  `AppServices::agents()`; nothing installs the agent host yet (`codebot_agent_host` is not a dependency of the core or
  the shell), so `NotReadyAgents` gives no agents and every `agent:admin:*` read, `agent:instructions:*` and
  `agent:admin:update-*` answer "Agent not found." / the "gone" text. At the checkpoint (`RosterAgents`) the reads came
  from `codebot.db`. The rows are TAURI in `tauri-ipc.md`; they work only when the host is installed. Not a code bug
  of PREFS; check the rows again when `install_agents` runs in the app.
- W-6 (for AUTH, 02:20, `auth` group now registered in `channels/auth.rs`; rows still PORT): two parts of the
  Electron account start are not wired yet. (a) The profile refresh: `application-services.ts:1332-1370` runs
  `centralAuth.refreshProfile()` every `REMOTE_ACCOUNT_CHECK_INTERVAL_MS` (15 min) while the main window has focus
  (start on `focus`, stop on `blur`, `stopProfileRefresh()` at teardown `TEARDOWN_ORDER.updater`), one run at a time
  with one queued. `CentralAuth::refresh_profile` exists; nothing calls it, so a name, avatar or chat color changed on
  another device never shows until restart. (b) `signInPageOpener` deletes `CODEBOT_E2E_SIGN_IN_PAGE_FILE` from the
  environment after it reads it (child processes do not get it); `AccountConfig::from_env` keeps it. (c) Electron
  sends `auth:owner-transfers-changed` (no payload) to the main window only (`renderer-forwarders.ts:721`); Rust sends
  every account event through `Context::emit` to all app windows (`channels/auth.rs` `set_emitter`); use
  `emit_to_main_window` for it. `auth:event` goes to the chat windows and the main window, as Rust does. Check when the
  `auth:*` rows go TAURI.
  Update 02:44: (a) and (c) are done. `channels/auth.rs` starts `profile_refresh` on the shell's `mainWindowFocus`
  (`tauri-shell/src/windows.rs:135`) and stops it at the teardown; other account events go to `emit_to_main_window`.
  (b) stays open: `AccountConfig::from_env` reads `CODEBOT_E2E_SIGN_IN_PAGE_FILE` but does not remove it (test builds
  only, low).
- W-7 (for CORE3 `features/logs.rs` and every owner of a `registerSecretValue` call site, 02:20): Electron registers
  the secrets that a page sends (21 call sites in `src/main/ipc/`: `crm-inputs.ts` Stripe key, `vault-handlers.ts`,
  `password-managers-handlers.ts`, `bitwarden-`, `onepassword-connector-handlers.ts`, `provider-handlers.ts` API keys)
  in the process-wide list of `@codebot/logging`, and every `redactText` of the main process (main.log, agent traces,
  step labels, provider status) then hides them. Rust has no process-wide list: `codebot_runtime::redaction::redact_text`
  makes an empty `Redactor` at each call, and `logs.rs:86` uses it for main.log. So a secret that a group gets from a
  page and that then shows in a log line or an error text goes to `main.log` as is. No live channel logs one yet
  (`crm:source-connect` is registered but logs nothing). Ask: one process-wide registry (for example
  `codebot_runtime::redaction::register_secret_values` on a global `Redactor`, read by `redact_text`) before the vault,
  password manager and provider key groups go TAURI.
- W-8 (for SRV2 `channels/host.rs:56` and SRV1 `servers`, 02:20): Electron's `forwardHostStatus`
  (`renderer-forwarders.ts:632`) sends two events to every app window for each new host status: `host:event` with the
  status, then `servers:event` with `withLocalHostSummary(remoteServers.list(), status)` (the local server's name,
  logo, appearance, API URL, remote desktop, state and role). The Rust `on_status` sends only `host:event`. So after a
  rename (`host:update-identity`), a new logo, a start or a host error, the server list of the sidebar keeps the old
  local server until the next `servers:event`. `codebot_host_admin::identity::with_local_host_summary` exists. Check
  when the `servers` group is registered. The `host:*` parsers and the service calls (`start(false)`, `stop(true)`,
  `configure(.., false)`, `requestedBy: None`) match `team-handlers.ts` and `server-inputs.ts` (read 02:20).
- W-9 (for VOICE-B `crates/voice/src/live.rs` and CORE3 shell, 02:20, `voice` group registered, rows not TAURI):
  the live voice sessions belong to a window. Electron keeps them per `event.sender` (`voice-handlers.ts:98-115`) and
  stops them on `destroyed`, `render-process-gone` and a main-frame `did-start-navigation`. Rust reads the window from
  the call's params (`live.rs:39` `SENDER_FIELD = "sender"`, `sender_of(input)` at `:91`, "set by the shell"), but
  the shell does not set it: `dispatch` passes the page's params unchanged, and no shell code calls
  `voice:live.release` or `voice:live.destroyed`. Results in the Tauri app: (1) every session has the owner `""` (or
  the label that the page writes, against the rule of RP-001: a handler never reads a main-process field from the
  page); (2) a window that closes, reloads or loses its web view keeps its live sessions on the agent service (local)
  or on the joined server (remote) until they end by themselves. Ask: the shell writes `sender` (the web view label)
  over the page's value for `voice:start-live` and `voice:stop-live`, and calls `voice:live.destroyed {owner}` on a
  window's close and `voice:live.release {owner}` on its reload and renderer loss. Not in `voice.md`'s CORE3 asks.
  File it as a bug with a test when the rows go TAURI without it.
- W-10 (for PREFS `prefs/browser_profiles.rs` and REV-BD, 02:25): the 12 `agentAdmin` browser profile and proxy
  channels are registered (`channels/agent_admin.rs`) with `NoSessions` (the Tauri browser keeps every tab in one Chrome
  profile; `p4-browser.md` lists per-agent profiles and proxies as not in the Tauri app yet). In Electron a profile
  gives its tabs their own cookies and its proxy. In Tauri a person can make a profile with a proxy, give it to an
  agent, and the agent's tabs then use the shared cookies and no proxy, and nothing says so. Ask: until the browser
  has tab sessions, refuse the proxy and profile assignment, or show that they have no effect, before the rows go
  TAURI.
  Also (02:45): `agent:admin:clear-browser-data` answers success with `NoSessions`. `close_and_clear` closes no tab
  (`tab_ids_in_session` is empty), and `clear_tab_session` returns `Ok(())` with nothing cleared. Electron clears the
  partition's storage and cache, and drops its proxy. When a Tauri browser keeps per-profile cookies, this must clear
  them, or the channel must refuse; a silent success is a privacy bug.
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

## Read, no bug found (with what was compared)

- `host:*` (21, SRV2, `crates/host/src/rpc.rs`, registered 02:15): every decoder against `server-inputs.ts` and
  `avatar-inputs.ts` (texts, check order, UTF-16 lengths, `email` trim, `permanent: true` only, appearance color
  `^#[0-9a-f]{6}$`), every service call and its defaults against `team-handlers.ts` and `host-service.ts`. Gap: W-8.
- `crm:*` (10, CATALOG, registered, rows PORT, parity fixtures not yet in `crates/app-catalog/tests`): scope parsing
  (`parseAgentRequest`), decode before the remote branch, `serverTooOld` text, `sourceConnect` (trim, check, lock,
  key then insert, key removed on a failed insert, `slice(-4)` hint), `sourceDisconnect`, `sourceSync`, `setSettings`
  and `apply` `crm-changed` rules, the sync and the 5-minute poll (`ensuring(changed)`), the settings and Stripe key
  files (`version: 1`, atomic write). Gap: W-7 (the Stripe key is not registered as a secret).
- `app:open-url`, `app:list-external-link-browsers`, `app:choose-external-link-app` (CORE3, `links.rs`):
  `ExternalLinkOpener.open` and `listBrowsers`, `decodeMacBrowsers`, `commandWords`, `externalLinkAppName`,
  `startProgram` (detached, `MM_NOTTTY`, 3 s exit watch on Linux), the dialog options. Gap: RP-008 (input texts).
- `app:set-external-link-preference` (`app_prefs.rs`): `isExternalLinkAppPath` (trim, 1..1024 UTF-16, no NUL/CR/LF).
- `browser:drop-live-view-files`, `browser:window-model-publish`, `browser:window-action`, `browser:window-model-get`
  (REV-BD, `tauri-shell/src/browser.rs`): `decodeLiveViewDrop` limits and texts; the sender checks of
  `authorizedHandler(fromMainRenderer | fromBrowserWindow)` come before the payload decoder, as in Electron.

## Fixed

| Id | Severity | Owner | Fixed | Checked by REVIEW-PORT |
| --- | --- | --- | --- | --- |
| RP-001 | critical | WS | 2026-12-10 01:50: a workspace with its own folder source (every core of the shell: `services_config` always sets one) never reads `folders` from params | 02:10: `rp001_renderer_cannot_choose_the_explorer_roots` passes; `#[ignore]` removed. The shell part (keep only `serverId` and `payload`) stays a hardening item under RP-003 |
| RP-002 | critical | WS | 2026-12-10 01:50: `git` runs with the core's own `PATH`; `searchPath` from a page is never read | 02:10: `rp002_renderer_cannot_choose_the_git_program` passes; `#[ignore]` removed |
| RP-007 | medium | PREFS | 2026-12-10 ~02:00: `Prefs::answer` takes an `emit` that sends each event at once; `set_approval` calls the agent service's `notify_agents_changed` (it sends its own event) | 02:10: `rp007_last_agents_changed_event_shows_the_new_access` passes (test rewritten for the `AppServices` API, no `#[ignore]`) |
| RP-004 | medium | CORE3 | 2026-12-10 ~02:15: `links.rs` `open_with` reads the saved external link setting (`Launcher`, `decode_mac_browsers`) before `app:open-url` opens a link | 02:40: shell `links::` 14 passed, `native::` 5 passed (`cargo test -p codebot-tauri-shell --bin codebot-tauri-shell`). The shell is a binary crate, so there is no REVIEW-PORT test; the owner tests pin it |
| RP-008 | low | CORE3 | 2026-12-10 02:21: `native.rs` `url_payload` (`requireString("URL", 8192)`, JavaScript blank and UTF-16 length, the Electron texts) and `http_link` (`TypeError: Invalid URL`) | 02:40: `native::` 5 passed, among them `the_url_argument_has_the_checks_and_texts_of_electron` (emoji limit, U+0085, U+FEFF) |

## Passes

Spot runs of owners' tests, with the command and the result.

- 2026-12-10 02:10 WS: `cargo test -p codebot-workspace --test qa_review_explorer_watch --test renderer_params`: 6
  passed (RP-003 window watches; page folders ignored, main-process folders kept, page `git` never runs, per-window
  watches and release, bad `subscriber` refused). Matches the WS note.
- 2026-12-10 02:10 REVIEW-PORT files: `cargo test --no-fail-fast -p codebot-core --test qa_review_prefs --test
  qa_review_renderer_params --test qa_review_app_prefs -- --include-ignored`: RP-001, RP-002, RP-007 pass; RP-005 fails
  (open, as expected).
