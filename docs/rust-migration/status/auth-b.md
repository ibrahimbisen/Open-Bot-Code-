# AUTH-B status: cloudSync, livePages, livePageShares, instanceTransfer

Owner: AUTH-B. The split with AUTH is in integration-health.md (entry "01:56 AUTH-B"): AUTH keeps `auth` and `crates/account`.

## Handoff (2026-12-10, paused by the manager)

The tree is green. The last check was `cargo check -p codebot-cloud-sync --offline --tests`, after service.rs and the host refactor. `cargo check -p codebot-core --tests` was also green.

### Done (compiles; in `crates/cloud-sync`)

- The Cloud Sync service, the login and store, http (reqwest with rustls), the WebDAV client (`dav.rs`), `multistatus.rs`, `dates.rs` (V8 `Date.parse`), `js.rs` (JS string and number semantics), `live_keys.rs` (local keys file), `shares.rs` and `inputs.rs`.
- `crates/core/src/channels/cloud_sync.rs`: 4 requests and the `cloud-sync:changed` event. This channel is wired.
- `crates/core/src/channels/live_page_shares.rs`: 5 requests. This channel is wired.
- `live/`: `file.rs`, `json.rs`, `text.rs`, and `charsets.rs`, which has single-byte tables made from Node's TextDecoder and 220 labels. Also `scope.rs`, `types.rs`, `app_session.rs`, `doc_session.rs`, `network.rs` (the request kind and public-network rule, with the TS test table) and `view.rs`. `view.rs` is the native boundary: the traits `NativeView`, `ViewEvents` and `NativeViews`, plus `ViewSlot` and `install()`.
- `live/host.rs`: a port of LivePageHost and LivePageView behind the `PageHost` trait. `Handle{page, close}`.
- `live/service.rs`: a port of LivePagesService (open, close, reload, flush, place and dispose, the turn counter, the sign-out hook and the window-loss hook).

### In progress

- `live/excerpt.rs` (a port of live-doc-excerpt.ts, based on UTF-16 code units) is written but NOT wired: it is not in `live/mod.rs` and has not been compiled. Add `pub mod excerpt;` and compile it.
- 2 tests fail in `dates.rs` (`dates_are_read_like_v8_date_parse` and `a_time_without_a_zone_is_local`). Run `cargo test -p codebot-cloud-sync --lib dates` to see the inputs that fail, then fix `parse_in`.

### Next steps, in order

1. Wire and test `excerpt.rs`, and fix the 2 date tests.
2. Write `live/previews.rs`, a port of live-page-previews.ts, live-page-preview-cache.ts, live-page-preview-page.ts and the thumbnail step of live-page-preview-renderer.ts. Add `image` (jpeg) to cloud-sync. Change `NativeViews::draw_preview` so that it takes a request (url, 1024x640, settle script, one-shot answer) and returns RGBA pixels.
3. Write `crates/core/src/channels/live_pages.rs`: 6 requests (list, preview, open, close, reload, place) and the `live-pages:changed` event through `emit_to_main_window`. Use the decoders from live-pages-handlers.ts and `on_shutdown(8, ...)`. `App` must own LivePagesService, LocalKeys, Dav and the previews.
4. Port instanceTransfer (8 channels, about 4.2k lines of TS). This has not started.
5. Write the shell adapter in `crates/tauri-shell/src/live_pages/` (my folder):
   - A child webview (`window.add_child`).
   - One app-wide `codebot-live` scheme handler that routes by host and checks the webview label.
   - An init script (main frame only) that replaces preload/live-page.ts. It gets the seed with a sync XHR and sends messages with a POST to the origin.
   - A snapshot for previews (see test_render.rs).
   - Send CORE3 the exact `mod` line and the start line.
6. Run fixtures and parity tests, then `ipc-coverage.ts --write`, then clippy.

### Known gaps

- WKWebView has no per-request filter, so the public-network rule needs a local filtering proxy. That needs the tauri `macos-proxy` feature (macOS 14+), which is a CORE3 request.
- The wry navigation handler has no main-frame flag.
- Gestures that the init script reports can be forged.
- There is no download size cap in wry.
- Legacy multibyte charsets (big5, gbk, euc-*, shift_jis, iso-2022-jp) do not decode.

### Open requests

- CORE3: when step 5 compiles, add the `live_pages` mod line and its start line, register the `codebot-live` scheme, and add the `macos-proxy` feature.
