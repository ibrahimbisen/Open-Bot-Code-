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
