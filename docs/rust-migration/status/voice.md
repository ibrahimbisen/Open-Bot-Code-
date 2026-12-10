# Voice (`voice` IPC group, `crates/voice`)

## Split

Agreed by VOICE and VOICE-B on 2026-12-10. The group has 34 channels (29 requests, 5 events).

| Owner | Channels | TypeScript | Rust |
| --- | --- | --- | --- |
| VOICE | `voice:get-model-status`, `voice:get-model-statuses`, `voice:prepare-model`, `voice:download-model`, `voice:cancel-model-download`, `voice:remove-model`, `voice:get-settings`, `voice:set-settings`, `voice:transcribe`, `voice:set-api-key`, `voice:get-speech-settings`, `voice:set-speech-settings`, `voice:get-speech-model-status`, `voice:set-speech-api-key`, `voice:download-speech-model`, `voice:cancel-speech-model-download`, `voice:remove-speech-model`, `voice:speak`, `voice:warm-speech`; events `voice:model-status`, `voice:speech-model-status` | `voice-transcription-service.ts` (not the stream part), `voice-model-service.ts`, `voice-speech-service.ts`, the speech and transcription hosts, `voice-preference-store.ts`, `voice-api-key-store.ts`, `ipc/voice-inputs.ts` | `lib.rs`, `Cargo.toml`, `rpc.rs` (registration of all 34 rows), `bytes.rs`, `contract.rs`, `error.rs`, `events.rs`, `host/`, `http.rs`, `inputs.rs`, `js.rs`, `models.rs`, `prefs.rs` (not the voice server store), `text.rs`, `data/`, `tools/` |
| VOICE-B | `voice:start-stream`, `voice:append-stream`, `voice:finish-stream`, `voice:cancel-stream`, `voice:get-server`, `voice:probe-server`, `voice:set-server`, `voice:start-live`, `voice:stop-live`, `voice:keep-recording`; events `voice:stream-transcript`, `voice:server-settings`, `voice:live-event` | `voice-cloud-stream.ts` and the stream part of `voice-transcription-service.ts`, `voice-server-service.ts`, `voice-cloud-speech.ts`, the live voice part of `ipc/voice-handlers.ts` | `stream.rs` (+ `stream/`), `server.rs` (+ `server/`), `cloud_speech.rs`, `live.rs` (+ `live/`), the voice server store in `prefs.rs`; tests `tests/stream_*`, `tests/server_*`, `tests/live_*`, `tests/cloud_speech_*` |

Rules of the split:
- VOICE registers all 34 rows in `crates/core/src/channels/voice.rs` (its file) and calls the VOICE-B library code
  from its handlers. VOICE-B sends the list of functions to register.
- `voice:transcribe`, `voice:speak` and `voice:warm-speech` stay VOICE's rows; they route to the voice server
  (`server.rs`, VOICE-B) and to cloud speech (`cloud_speech.rs`, VOICE-B) as `voice-handlers.ts` does.
- The live voice channels call the agent service and the remote servers only through the shared services
  (`context.services.agents()`, `.servers()`, `codebot_app_services`): no private copy. Until the owner installs
  them, they answer like a not-ready Electron app.

## State (VOICE, 2026-12-10)

| Part | State |
| --- | --- |
| 26 requests: models, settings, keys, transcription, stream, speech, voice server | Answered in Rust (`crates/voice/src/rpc.rs`, registered by `crates/core/src/channels/voice.rs`) |
| `voice:start-live`, `voice:stop-live`, `voice:keep-recording`, `voice:live-event` | VOICE-B (`live.rs`), through `codebot_app_services::AgentService` |
| Events `voice:model-status`, `voice:speech-model-status`, `voice:stream-transcript`, `voice:server-settings` | Sent through `Context::emit` (Electron: `sendToRenderer` to `appWindows()`) |
| Resource folder and `app.isPackaged` | `context.resources.join("voice")` and `context.packaged` (CORE3); `.codebot-build/voice` of the repository when the host did not say |
| `run_if_requested()` at the top of `main()` (shell and `codebot-core`) | Done (CORE3) |
| Live voice owners (`sender`, `voice:live.release`, `voice:live.destroyed`) | Done in the shell (CORE3, `windows.rs`) |
| Packaging of `voice/runtime`, the `$bytes` shim | CORE3 |

## How it works

- **Engine.** Electron uses the sherpa-onnx 2.0.3 Node addon (`sherpa-onnx.node`), which wraps the sherpa-onnx C
  API. Rust loads the same C API library (`libsherpa-onnx-c-api` and `libonnxruntime` from `<resources>/voice/runtime`)
  at run time with `libloading`, so the recognizer, the speech detector and the speech model behave as they do in
  Electron. `src/host/sherpa.rs` has the `#[repr(C)]` structs of `c-api.h` v2.0.3. A test checks their sizes and
  offsets against the C compiler (`tools/c-layout.c`, `tests/fixtures/c-layout.json`). Each config starts zeroed, and
  only the fields that the addon sets are written, so the library's defaults stay the same.
- **Host process.** Electron runs the engine in a `utilityProcess` (`voice-transcription-host.ts`,
  `voice-speech-host.ts`). Rust starts the app's own executable with `--codebot-voice-host transcription|speech` and
  sends JSON lines over stdin and stdout, with the same questions, answers and failure names (`runtime-unavailable`,
  `model-load-failed`, `inference-failed`). The client (`src/hostproc.rs`) keeps Electron's rules: one question at a
  time, a new host when the model changes, a stop after 60 s idle, a stop on a time limit, and `host-exited` for a
  question that is lost with its host. A process whose `main` does not call `host::run_if_requested()` uses the
  `codebot-voice-host` program next to it instead (`src/bin/codebot-voice-host.rs`).
- **Signal work.** Speech detection, the parts of long recordings, the end silence, the join of the texts and the
  16-bit conversion are ported line by line (`src/host/signal.rs`). The test fixture comes from the TypeScript
  functions.
- **Models.** These are the same files, hashes, addresses and folders: packaged `<userData>/runtimes/<dir>`;
  development `.codebot-build/voice/model` (Parakeet TDT) and `.codebot-build/voice/<dir>`. Models that are already
  downloaded keep working, and the retired files and the old Whisper cache are removed as Electron removes them.
  Downloads follow Electron's rules: a `.part` file (`wx`, 0600), a size and SHA-256 check, a 60 s stall limit, and
  progress events only when the percent changes.
- **Stores.** The same files are used in the same format: `voice-preference.json`, `speech-preference.json`,
  `voice-server.json`, and the sealed `voice-api-key.json`, `groq-api-key.json`, `xai-api-key.json` and
  `voice-server-key.json` (the app cipher, `context.cipher`).
- **Errors.** The texts are the catalog texts (`src/data/text.json`, made by `tools/gen-data.ts`). Errors with a
  reference reach the renderer as `Error[ref:<reference>]: <text>`, as `errorReference` makes them.

## Crate choices

| Need | Crate | Why |
| --- | --- | --- |
| Speech engine | `libloading` 0.9 + the sherpa-onnx C API | Same library and version as Electron's addon, so the outputs are the same. Loaded at run time, so the app starts and answers `runtimeUnavailable` without it, as Electron does. No Rust binding crate pins 2.0.3. |
| HTTP (model downloads, Groq, voice server, cloud speech) | `reqwest` 0.13 (rustls without a provider, stream, system proxy) | Streams bodies for the size limits and the stall timer, follows redirects for downloads only, and uses the system proxy like Electron's `net.fetch`. |
| TLS | `rustls` 0.23 (ring) + `rustls-platform-verifier`, falling back to `webpki-roots` | Uses the system's trust store like Chromium, with no OpenSSL. |
| Scribe stream | `tokio-tungstenite` + `tokio-rustls` | The WebSocket of `voice-cloud-stream.ts` (VOICE-B). |
| Hashes, ids, base64 | `sha2`, `uuid`, `base64` | The model checks, stream ids, and the `{"$bytes"}` form of binary payloads. |
| Process signals | `nix` (unix) | Stops a host the way `utilityProcess.kill()` does. |

## Tests

- `tests/parity_inputs.rs`, `parity_host.rs`, `parity_contract.rs` and `parity_stores.rs` replay cases recorded from
  the TypeScript code (`tests/ts/record-voice.ts` with `voice-cases.json`). They cover the input parsers, the host's
  signal work and request checks, the contract helpers, and the stores.
- `tests/models.rs` runs downloads against a local HTTP server: progress, ready, a 404, a wrong hash, a short body,
  too large, cancel, shutdown, remove, and the retired files.
- `tests/engine.rs` runs the Rust host with the C API against the TypeScript host with the addon, on generated
  recordings (macOS `say`, never a microphone). Whisper tiny.en, under the file names of the app, gives the same text
  for speech, silence and a 35 s recording. Supertonic gives the same sample rate, and the same audio length or audio
  when the addon is deterministic. It runs when `CODEBOT_VOICE_ENGINE_DIR` names the folder that
  `tests/ts/record-engine.ts` used.

## Limits

- The C API structs are written by hand. A new sherpa-onnx version needs a new `c-layout.json` and a check of
  `sherpa.rs`.

## VOICE-B parts (2026-12-10)

| Part | Rust | State |
| --- | --- | --- |
| Dictation stream (`voice:start-stream`, `append-stream`, `finish-stream`, `cancel-stream`, `voice:stream-transcript`) | `stream.rs`: ElevenLabs Scribe realtime over `tokio-tungstenite`, direct, with no proxy (like Node's `ws`) | Done; timers count from when they are set (`setTimeout`) |
| Voice server (`voice:get-server`, `probe-server`, `set-server`, `voice:server-settings`; the server routes of `voice:transcribe` and `voice:speak`) | `server.rs` | Done |
| Cloud speech (xAI, ElevenLabs) | `cloud_speech.rs` | Done |
| Live voice (`voice:start-live`, `stop-live`, `keep-recording`, `voice:live-event`) | `live.rs`, through `AgentService` and `RemoteServers` of `codebot_app_services` | Done; the windows are tracked through `sender`, `voice:live.release` and `voice:live.destroyed` (CORE3 `windows.rs`) |
| `#liveVoiceRelayed` and the drain port `hooks.liveVoiceRelayed` | `crates/agent-host/src/live_voice.rs` | Done; it answers `null` until the agent service's live voice engine runs |

Tests: each one replays fixtures recorded from the real TypeScript code, using test audio that the recorder generates
and local mocks only.
- `tests/stream_parity.rs` (`ts/record-stream.ts`, `ts-stream.json`) has 33 session cases and 8 service cases, on fake
  sockets and a paused clock.
- `tests/server_parity.rs` (`ts/record-server.ts`, `ts-server.json`, `server_mock/`) has 36 cases against a local
  HTTP mock. It checks the answers, the requests (headers, JSON, multipart), the `settings` events and the files.
- `tests/cloud_speech_parity.rs` (the same recorder) has 25 cases, with the xAI and ElevenLabs addresses moved to the
  mock.
- `tests/live_parity.rs` (`ts/record-live.ts` with the preload `ts/voice-b-electron-stub.ts`, `ts-live.json`) has 26
  cases. It calls the real handlers through `ipcMain.handle`, with a fake agent service, fake remote servers and fake
  windows.

Open: local live voice needs RT-WIRE3 to forward `AgentService::{start_live_voice, stop_live_voice,
prepare_voice_recording}`, to port the live voice engine (`src/backend/agent/live-voice.ts`), and to publish
`liveVoice` on `agent_events` (the ask is in `integration-health.md`). For remote live voice, SRV1 already publishes
`liveVoice` on `server_events` (`crates/servers/src/events.rs`).

### Handoff (VOICE-B, 2026-12-10, work paused)

- Done, with tests passing: `stream_parity` (2/2), `server_parity` (2/2), `cloud_speech_parity` (2/2) and
  `live_parity` (2/2), plus the lib unit tests of stream, server, cloud_speech and live. All fixtures are recorded.
- Not finished:
  - `cargo clippy -p codebot-voice -p codebot-agent-host --lib --tests -- -D warnings` was stopped before it ended,
    so it still needs a run.
  - The unit tests of `crates/agent-host/src/live_voice.rs` (`LiveVoiceRelayed::{record, get}`, `register_ports`,
    `install`, `live_voice_relayed`) have not run. The last try failed on others' code: `reads.rs:122` uses
    `crate::mailbox`, which is behind `mailbox-wip`. The module itself compiled (`cargo check -p
    codebot-agent-host --lib --tests` was clean before that break).
- Next steps, in order:
  1. Run clippy as above.
  2. Run `cargo test -p codebot-agent-host --lib -- live_voice`.
  3. Confirm that AGENT-ENGINES uses `live_voice::live_voice_relayed` for the queue-controls steer.
  4. If RT-WIRE3 wants it, port the agent service's live voice engine (`src/backend/agent/live-voice.ts`). Its
     `send` hook must record into the `Arc<LiveVoiceRelayed>` that `live_voice::install` returns.
- Open requests:
  - RT-WIRE3: forward the three `AgentService` live voice methods, port the engine, and publish `liveVoice` on
    `agent_events`.
  - CORE3: done (`windows.rs`).
  - SRV1: done.
- Edits outside `crates/voice`: `crates/agent-host/src/lib.rs` (`pub mod live_voice;` and `live_voice::install(host);`
  in `install_parts`), and in `crates/voice/src/live.rs`, set and map handling for a session id that comes twice.
- VOICE's state: as of its last messages, VOICE owns the other rows, `Cargo.toml` (it added `tokio` test-util and
  `async-trait` as dev-dependencies) and `rpc.rs`. It changed `http.rs` CALLS to `.no_proxy()` and the voice-server
  regexes to `(?i-u)`. Its own handoff is VOICE's to write.

## Handoff (VOICE, 2026-12-10 03:10, work paused by the manager)

Done:
- All 34 `voice` rows are TAURI (`ipc-coverage.ts --write`). `crates/core/src/channels/voice.rs` lists 29 requests
  (remote `voice:start-live`) and 5 events. It builds `codebot_voice::Voice` from `context.resources.join("voice")`,
  `context.packaged`, `context.cipher` and `context.emit`, and stops live voice at 0, transcription at 70 and speech
  at 71. HOSTADMIN added `host_admin::voice_model_statuses(...).saw` in `emit` and `install_voice`: keep both.
- `crates/voice/src/rpc.rs` registers 29 requests plus the internal methods `voice:live.release` and
  `voice:live.destroyed` (`{owner}`; the shell calls them, CORE3 `windows.rs`).
- Groq (`Dictation::transcribe`, `transcribe_at_groq`), cloud speech (`Speech::speak`), voice server routing,
  stream and live voice (VOICE-B) are wired.
- `bytes::decode` accepts only `{"$bytes": base64}`, as `instanceof Uint8Array` does. `http::CALLS` uses no proxy
  (Node `fetch`); `DOWNLOADS` uses the system proxy (`net.fetch`).
- Green at 03:05: `cargo test -p codebot-voice` (all 12 test targets; engine with `CODEBOT_VOICE_ENGINE_DIR`),
  `cargo clippy -p codebot-voice --all-targets -D warnings`, core `channels::tests`, biome on `crates/voice`, and
  `cargo build -p codebot-tauri-shell`.

Not finished:
1. QA-E2E: `e2e/run.sh --shell-only` was stopped before its result. Run it, plus the Tauri scenarios, which another
   run already lists as `port-voice`.
2. An RPC test over the bridge (`tests/rpc_wire.rs`, not written): serve `register` on a duplex, as
   `crates/velm-host/tests/rpc_wire.rs` does. Check settings, statuses and events, a Groq transcription against
   `tests/common` (with `VoiceConfig::groq_address`), errors with references, and `voice:get-server`.
3. The engine fixture needs local models. Its folder was the scratch `engine/` (`runtime/`, `whisper/` tiny.en under
   the app's file names, `supertonic/`, `audio/` from macOS `say`). Rebuild it with `tests/ts/record-engine.ts`.

Open requests:
- CORE3: the packaging of `voice/runtime` (C API library, `libonnxruntime`, `silero_vad_v5.onnx`, `no-arena.cfg`;
  no `sherpa-onnx.node`) and the shim rule (`Uint8Array` to `{"$bytes"}` and back). Without the shim,
  `voice:transcribe`, `voice:append-stream` and `voice:keep-recording` refuse every audio.
- None open with VOICE-B: `tests/live_parity.rs` and `ts-live.json` are in place and pass.
