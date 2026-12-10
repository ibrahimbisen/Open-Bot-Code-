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

Files and formats are the same as in Electron. The session file is `codebot-central-auth-v2.json` with mode 0600,
holding the sealed `{version: 2, sessionToken, user, teamHostTokens, mobileConnectLink}`. A legacy bare token is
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
- `services.install_account(...)`. The start is `centralAuth.initialize()` in the background. The stop is
  `on_shutdown(115, "central auth")`, Electron's `TEARDOWN_ORDER.centralAuth`.

## Tests

`cargo test -p codebot-account`:
- Unit tests: inputs, records, remote records, ticket verification with signed P-256 tokens, settings, JSON errors.
- `tests/central_auth.rs` uses a mock account service:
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

- CORE3 shim: `data.errorName` (`TypeError` / `SyntaxError`) for the renderer's error name, and binary payloads.
  Neither is needed by the `auth` rows today.
- SVC2: `AppCipher::key_file_made()` is one-shot per key file, while Electron's `madeKeyFile()` is sticky for the
  process. `AppSessionCipher` keeps its own sticky flag, so the account's `keyring_changed` matches.
- SRV1: `RemoteServers::request_directory_refresh` (added with a no-op default) for `refreshServers` after an
  accepted owner transfer.
- SHELL / CORE3: the 15-minute profile refresh while the main window has focus (Electron
  `refreshProfileWhenFocused`) needs a focus signal from the shell. Today the profile is read at the start and after
  each edit.
