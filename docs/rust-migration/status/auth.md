# Account (`auth` IPC group, `crates/account`)

Owner: AUTH. Split agreed with AUTH-B on 2026-12-10: AUTH keeps `auth` (31 rows: 29 requests, 2 events) and
`crates/account`. AUTH-B has `cloudSync`, `livePages`, `livePageShares` and `instanceTransfer`, and uses the account
only through `context.services.account()`.

## Status

All 31 rows are answered in Tauri by `crates/core/src/channels/auth.rs`, with no Node.

| TypeScript | Rust |
| --- | --- |
| `src/main/central-auth-manager.ts` (`CentralAuthManager`: start, retry, browser sign-in with loopback and PKCE, stored session, profile, mobile connect, company sign-in, owner transfers, account sessions) | `central_auth.rs`, `sign_in.rs`, `mobile_connect.rs`, `records.rs`, `errors.rs`, `js.rs`, `json_errors.rs`, `texts.rs`, `http.rs` |
| The host calls of the manager: remote hosts, key handover, host tickets, routes (webhook, GitHub, Slack, Discord, Telegram), pushes, remote sessions, invites, members, host logo and appearance, team auth tickets, transferred owner sessions | `central_auth/remote.rs`, `remote_records.rs` |
| `verifyRemoteSessionTicket` (jose `jwtVerify`, ES256, local JWKS, `/.well-known/jwks.json`) | `remote_ticket.rs` (ring P-256) |
| `src/main/account-service-settings.ts` (`codebot-account-service-v1.json`, `CODEBOT_AUTH_API_URL`) | `settings.rs` |
| `src/main/ipc/account-handlers.ts`, `src/main/mobile-connect-host.ts` | `rpc.rs`, `inputs.rs`, `ports.rs` |
| `secretStorage()` (the account uses `error.app.macSecureStorageUnavailable`) | `cipher.rs` (`AppSessionCipher::from_cipher(context.cipher(MAC_SECURE_STORAGE_UNAVAILABLE))`) |
| The shared service (`codebot_app_services::CentralAuth`) | `service.rs` |

Files and formats are the same as in Electron. The session file is `codebot-central-auth-v1.bin` with mode 0600:
base64 of the sealed `{version: 2, sessionToken, user, teamHostTokens, mobileConnectLink}`. A legacy bare token is
read too. The settings file is `codebot-account-service-v1.json` (`{"url": ...}`). Secrets are never logged:
tokens, tickets and keys are left out of every log line.

## Wiring (`crates/core/src/channels/auth.rs`)

- `Account::new(AccountConfig::from_env(user_data, packaged))`. The sign-in page file
  (`CODEBOT_E2E_SIGN_IN_PAGE_FILE`) is read only when the app is not packaged.
- Cipher: `context.cipher(MAC_SECURE_STORAGE_UNAVAILABLE)`. The shell's test mode uses the test keys.
- Events (Electron `forwardCentralAuth`): each state change is published first as `changed` `[state]` on
  `services.account_events()`, where SRV2 and SRV1 hang the host and remote server effects. It is then sent as
  `auth:event` to the app windows. `auth:owner-transfers-changed` goes to the main window only, on
  `server_events()` `directoryInvalidated`.
- Opener: `services.shell().open_external(url)`. Host: `ServicesHost(services)`, which reads `services.host()` at
  each call. `refreshServers`: `services.servers().request_directory_refresh()`.
- `services.install_account(...)` installs the trait. All methods are overridden: state, session, site credential,
  authorized requests and downloads, host registration, key handover, tickets, signal homes, members, invites,
  invite email, logo, appearance, end session, team auth ticket and owner transfers. Other inherent methods of
  `codebot_account::CentralAuth` can be added to the trait on request: routes, Telegram links, pushes,
  `relay_fetch`, `download_as_host`, `verify_remote_session_ticket`, remote sessions and hosts, invite preview and
  accept, and the transferred owner session.
- The start is `centralAuth.initialize()` in the background. The stop has Electron's steps:
  `on_shutdown(10, "account profile refresh")` (`TEARDOWN_ORDER.updater`) and `on_shutdown(115, "the account
  runtime")` (`TEARDOWN_ORDER.centralAuth`).

## Tests

`cargo test -p codebot-account`:
- Unit tests: inputs, records, remote records, ticket verification with signed P-256 tokens, settings, JSON errors.
- `tests/central_auth.rs` (19 tests) uses a mock account service:
  - unconfigured
  - health check
  - unavailable cases, each with its reference: 503 with `Retry-After`, refused, network, timeout, a filter page,
    an intercepted certificate, Cloudflare
  - 4xx issues
  - stored session, file format and mode
  - revoked session
  - legacy token
  - keyring changed
  - browser sign-in over loopback, failed and cancelled
  - profile edits
  - logout
  - mobile connect
  - `SyntaxError`
  - changing the service URL
  - account sessions, revoking devices and sessions, owner transfers (list, accept, decline with `decodeVoid`), and
    `remove_owned_remote_host` through the shared trait
- `crates/core/src/channels/auth.rs` (`cargo test -p codebot-core --lib -- channels::auth`): the group lists equal the
  crate's, and in the full core (`Services::register_with` with an app data folder) the first `auth:get-state` over
  the line protocol answers `{"status":"signed_out"}` (no service address), the same as `services.account()`, with
  `changed` on `account_events()` before `auth:event` reaches the windows.
- `tests/rpc.rs` drives the channels through the bridge server:
  - the lists equal `IPC_ENDPOINTS.auth`
  - start events
  - signed-out errors with references
  - payload checks
  - service URL storage

## Open (other owners)

- CORE3 shim:
  - `data.errorName` is served: `TypeError: fetch failed` shows as in Electron (also `ReferenceError`,
    `RangeError`).
  - The `Uint8Array` rule is served (`crates/tauri-shell/web/src/ipc-bytes.ts`: `{"$bytes": base64}`).
    `auth:update-avatar` takes only that form, as Electron's `instanceof Uint8Array` does.
- CORE3, low (review W-6 (b)): Electron deletes `CODEBOT_E2E_SIGN_IN_PAGE_FILE` from the environment after reading
  it. The core reads it in a multi-threaded runtime, where `std::env::remove_var` is not sound. Only the shell's
  `main()` can do it, before any thread starts (development builds only).
- SVC2: `AppCipher::key_file_made()` is one-shot per key file, while Electron's `madeKeyFile()` is sticky for the
  process. `AppSessionCipher` keeps its own sticky flag, so the account's `keyring_changed` matches.
- SRV1: `RemoteServers::request_directory_refresh` (added with a no-op default) for `refreshServers` after an
  accepted owner transfer.
- Served by CORE3 (02:34): the profile refresh while the main window has the focus (`profile_refresh.rs`: every
  15 minutes, a tick during a read asks for one more, teardown step 10 "account profile refresh"). It listens to
  `services.shell_events()` `MAIN_WINDOW_FOCUS` `[focused]`, which the shell publishes from `windows.rs`.

## Handoff (2026-12-10 04:10, second session)

Done in this session (commits `0d9939403` and the next `rust: auth:` commit):
- The shared `CentralAuth` (`crates/account/src/service.rs`) now overrides the trait methods that other streams added
  after 02:22: the webhook route register and revoke (SRV2), and the relay routes, Slack, Discord and Telegram links
  (MSG3). Before, these answered `error.auth.hostCredentialUnavailable` even when signed in.
- New trait methods, each with a not-ready default and the override: `remove_owned_remote_host` (WS's
  `LocalServerAccount.remove`) and `redeem_team_auth_ticket` (SRV2's Team API account routes).
- `auth:update-avatar` takes only the shim's `{"$bytes": base64}` form (Electron parity).
- New tests: `account_sessions_devices_and_owner_transfers`, `team_auth_tickets_are_redeemed_without_the_session`
  (account crate) and the core test of the first
  `auth:get-state` (`channels/auth.rs`).
- Checked: every public `CentralAuthManager` method has a Rust counterpart, and every handler of
  `account-handlers.ts` has its channel with the same payload checks. The retry timers and their constants match.
  `port-auth` passed 6/6 in e2e (`e2e.md`).

Test commands (through `$OBC/tools/heavy.sh`):
- `cargo test -p codebot-account --offline`: 35 unit, 21 `central_auth`, 4 `rpc`, all pass (04:55).
- `cargo clippy -p codebot-account --all-targets --offline -- -D warnings`: clean.
- `cargo test -p codebot-app-services --offline`: the account tests pass; 1 failure that is not AUTH's
  (`agents::tests::the_methods_are_methods_of_the_typescript_agent_service`: `initializeAgent`).
- `cargo test -p codebot-core --offline --lib -- channels::auth channels::tests`: NOT run yet. At 04:44 and 04:50
  the core test build was red in other streams' files (`local_model_servers/inputs.rs`, then WS's
  `computer_use.rs`). The new core test in `channels/auth.rs` has not compiled yet.

Next steps, in order:
1. When a stream asks, add the remaining inherent methods to the shared trait: pushes, `relay_fetch`,
   `download_as_host`, `verify_remote_session_ticket`, remote sessions and hosts, invite preview and accept, the
   transferred owner session.
2. Rerun `port-auth` in Tauri mode after the core builds again (data folder `$OBC/data/auth/`).

## Handoff (2026-12-10, wrap-up, first session)

Done:
- All 31 `auth` rows are TAURI. The coverage generator ran: `bun crates/tauri-shell/tools/ipc-coverage.ts --write`.
  The core module is `crates/core/src/channels/auth.rs`.
- `cargo test -p codebot-account` passes: 35 unit tests, 19 in `tests/central_auth.rs` and 4 in `tests/rpc.rs`.
  `cargo clippy -p codebot-account --all-targets -- -D warnings` is clean.
- `cargo test -p codebot-core --lib -- channels`: every `channels::tests` passes. The one failure was PREFS's
  `prefs::tests::the_channels_do_what_the_typescript_handlers_do` (host settings fixture), which is not auth.
- Additions since the first post:
  - `verify_remote_session_ticket` (`remote_ticket.rs`, `central_auth/remote.rs`)
  - the profile refresh on main window focus (`profile_refresh.rs`)
  - `use_host_credential` on the shared trait (HEADLESS)
  - `RemoteServers::request_directory_refresh` (SRV1)

In progress: nothing is half-written. The e2e run of `port-auth` was stopped before it ended, and the debug shell
with these changes is already built.

Next steps, in order:
1. `~/Developer/heavy-lock.sh ./e2e/run.sh --tauri-only --tauri-mode app --tauri-scenarios port-auth
   --tauri-baseline off`. The outcome should be `same` as Electron.
2. When AUTH-B, SRV1, SRV2 or MSG ask, add the inherent `codebot_account::CentralAuth` methods they need to the
   shared trait (`crates/app-services/src/account.rs`) and override them in `crates/account/src/service.rs`.

Open requests to others:
- SRV1: implement `request_directory_refresh`, and do not also call `Account::owner_transfers_changed` (I
  subscribe to `directoryInvalidated`).
- SRV1 and SRV2: the `forwardCentralAuth` effects go on `account_events()` `changed`.
- CORE3: the `Uint8Array` (`$bytes`) shim, which is not blocking.
