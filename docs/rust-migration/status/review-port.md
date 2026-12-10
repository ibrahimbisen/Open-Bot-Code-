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
| RP-001 | critical | CORE3 (shell), WS | `explorer:*` | `crates/tauri-shell/src/main.rs:125`, `crates/workspace/src/handlers.rs:143` | `crates/core/tests/qa_review_renderer_params.rs` `rp001_renderer_cannot_choose_the_explorer_roots` |
| RP-002 | critical | CORE3 (shell), WS | `explorer:git-*` | `crates/tauri-shell/src/main.rs:125`, `crates/workspace/src/handlers.rs:155` | `crates/core/tests/qa_review_renderer_params.rs` `rp002_renderer_cannot_choose_the_git_program` |
| RP-003 | medium | WS, CORE3 (shell) | `explorer:watch`, `explorer:unwatch`, `explorer:changed` | `crates/workspace/src/handlers.rs:26`, `:187`, `:197` | `crates/workspace/tests/qa_review_explorer_watch.rs` `rp003_one_window_unwatch_keeps_the_other_windows_watch` |
| RP-004 | medium | CORE3 (`native.rs`) | `app:open-url` | `crates/tauri-shell/src/native.rs:113` | none yet: the shell has no seam without an `AppHandle` (see below) |
| RP-005 | low | CORE3 (`app_prefs.rs`) | `app:set-remote-session-reuse` | `crates/core/src/app_prefs.rs:655` | `crates/core/tests/qa_review_app_prefs.rs` `rp005_turning_session_reuse_off_removes_the_saved_sessions` |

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

### RP-005: turning the remote session reuse off keeps the saved sessions

Electron's handler saves the preference and then runs `remoteSessionCache.setEnabled(saved.keepBetweenRuns)`. With
`false` the cache removes `codebot-remote-sessions-v1.bin` (the encrypted session ids of the joined servers, see
`remote-session-cache.ts` `#write`/`#remove`), and the next start does not read it. The Rust handler writes only the
preference file. Repro (test): a data folder with `codebot-remote-sessions-v1.bin`; `app:set-remote-session-reuse`
`{keepBetweenRuns: false}`: the file stays. Low today (the Tauri app has no remote client yet), but a user who turns
the reuse off expects the sessions to go, and the file stays from the Electron app.

## Watch (not a bug yet; check when the named part lands)

- W-1 (for CORE3 `agent_groups` and RT-WIRE3, high when turns run in Tauri): the core's `agent:*-memor*` channels
  write `codebot_db::memory::AgentMemoryStore` directly. Electron goes through `AgentMemories`
  (`src/backend/agent/agent-memories.ts`): `clear` raises the agent's epoch, so a `remember` of a running turn that is
  still pending is dropped at the turn's end (`finishTurn` skips a mutation of an older epoch); every change runs
  `stateChanged`, which unloads the agent's threads (`unloadAgentThreads`) so the next turn reads the new essential
  memories. The Rust runtime has the same logic (`codebot_runtime::memory::agent_memories::AgentMemories`, `clear`
  epoch, `state_changed`), but the core channels do not call it. When the agent host keeps an `AgentMemories` for its
  turns, the memory channels must go through that instance, or a cleared memory comes back after a running turn ends.
- W-2 (for CORE3, RT-WIRE3, every port that sends `data.name`): `contract::rejection` reads only `data.reference`.
  Electron sends `error.toString()`, so an error without a reference shows its name (`AgentLifecycleFailed: ...`,
  `TypeError: ...`); the shim shows `Error: ...` for every such error. Today `agent_groups` sends a name only with a
  reference (same text as Electron). Check each new port that sends a name without a reference.

## Fixed

None yet.

## Passes

Spot runs of owners' tests, with the command and the result.
