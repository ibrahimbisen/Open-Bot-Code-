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
  - A `Uint8Array` rule is still open. `auth:update-avatar` already accepts what JSON gives today (`{"0":137,...}`),
    a number array and `{"$bytes": base64}`.
- SVC2: `AppCipher::key_file_made()` is one-shot per key file, while Electron's `madeKeyFile()` is sticky for the
  process. `AppSessionCipher` keeps its own sticky flag, so the account's `keyring_changed` matches.
- SRV1: `RemoteServers::request_directory_refresh` (added with a no-op default) for `refreshServers` after an
  accepted owner transfer.
- Served by CORE3 (02:34): the profile refresh while the main window has the focus (`profile_refresh.rs`: every
  15 minutes, a tick during a read asks for one more, teardown step 10 "account profile refresh"). It listens to
  `services.shell_events()` `MAIN_WINDOW_FOCUS` `[focused]`, which the shell publishes from `windows.rs`.

## Handoff (2026-12-10, wrap-up)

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
