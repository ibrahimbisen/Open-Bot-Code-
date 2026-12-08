# Browser port plan (S3, decision D1 = GO)

Crate: `crates/browser` (lib `codebot_browser`, bin `codebot-browser-host`). Reference: `crates/browser-spike` (kept).
Adapter: `src/main/rust-bridge/browser.ts` (flag `CODEBOT_RUST_BROWSER`, off). Chrome for Testing 158.0.8127.107 and profiles live outside the repo in `/Users/ibrahimbisen/CodeBot/browser-spike/`.

The TS browser runs inside Electron (`WebContentsView` + `webContents.debugger`). The Rust browser is a separate Chromium process driven over CDP, shown in the app as a screencast pane. So the CDP logic ports almost 1:1, and the Electron-only parts (view bounds, dock overlay, PiP) change shape: they become pane code in the UI, not Rust.

## Module map (TS file -> Rust module / owner)

| TS | Lines | What it does | Rust |
| --- | --- | --- | --- |
| `backend/browser-cdp.ts` | 4245 | `BrowserTab` over Electron debugger: leases, send, waits, click/type/drag, screenshots, screencast, dialogs, downloads, file chooser | `cdp.rs` (client), `tab.rs` (Tab ops, waits, dialogs, downloads), `input.rs`, `screencast.rs`. Drag, file chooser, user-view input mapping, paste/cut: NOT yet (step 6) |
| `backend/browser-cdp-snapshot.ts` | 1060 | bounded AX snapshot, frames, drawn-only pass, focus, text wait, css/semantic lookup, card scrub | `snapshot.rs` (all except `describeTargetCandidates`, `visibleTextObjectMatches`, `CardValueScrub`: step 5) |
| `backend/browser-cdp-values.ts` | 115 | helpers (axValue, context ids, frame gone) | `snapshot.rs` helpers |
| `backend/browser-cdp-input.ts` | 425 | pointer path, key tables, shortcuts, typing | `input.rs` (complete except `dispatchTextKey` checks callbacks `keyArrived/saveText/beforeNext`) |
| `backend/browser-screencast-pacing.ts` | 42 | frame pacer 33 ms | `pacing.rs` |
| `backend/browser-press-guard.ts` | 91 | guard that a press hits the target element | step 5 (`input.rs`) |
| `backend/browser-settle.ts`, `browser-navigation.ts`, `browser-location.ts` | 96/211/159 | wait for page quiet, nav helpers, geolocation | step 5 (`settle.rs`) |
| `backend/browser-host.ts` + `browser-host-tab.ts` | 5472+155 | tab registry, popups, per-agent tabs, user control, sites, secrets | `tab.rs` registry now; agent/user policy stays TS or moves with p4-core (step 7) |
| `backend/browser-tab-operations.ts`, `browser-tool-actions.ts`, `browser-tool-input.ts`, `browser-tools.ts`, `browser-script.ts` | 757/155/164/574/549 | tool schemas, per-tab queue, script runner | stays TS in v1 (tool layer calls the host methods); script runner step 7 |
| `backend/browser-state.ts`, `browser-control*.ts`, `browser-consent.ts`, `browser-challenge.ts`, `browser-policy.ts`, `browser-identity.ts`, `browser-diagnostics.ts` | ~1100 | stored tabs, control sessions, cookie banner, challenge detection, URL rules, UA | TS in v1; policy and challenge detection ported later (step 7) |
| `backend/browser-card-*.ts`, `browser-fill-fields.ts` | 163/91 | card fill and scrub | step 7, needs secrets path from p4-core |
| `backend/browser-recorder*.ts` | 513 | screen recording of the view | step 8 (use screencast frames) |
| `backend/browser-profiles/*`, `main/browser-profile-service.ts`, `browser-egress-*.ts` | ~1500 | profile store, proxy store, SOCKS relay, egress host/mux | `launch.rs` gives profile dir + `--proxy-server`; relay and stores: step 7 (auth proxy: `Fetch.authRequired`, proven in spike) |
| `main/browser-view-gateway.ts`, `browser-view-client.ts`, `browser-dock-overlay.ts`, `browser-picture-in-picture*.ts` | ~1300 | Electron view embedding | replaced by the screencast pane (UI work, not Rust) |

## Port order

1. DONE: CDP client, launch with profile/proxy, process-tree kill, pinned download.
2. DONE: tab lifecycle (create, attach, popups via target events, close, crash), navigation with lifecycle waits (commit, DOMContentLoaded, load, networkIdle; same-document returns at once), history, reload.
3. DONE: snapshot (strict + drawn-only passes, frame worlds, refs `revision:main:backendNodeId`, 128 KiB bound), focus, text wait, css and semantic lookup.
4. DONE: click (pointer path, hold, multi click, button), type (keys for short plain text, insertText otherwise), press/shortcut, scroll, select, screenshot (png/jpeg/full page), screencast with 33 ms pacer, dialogs (manual/accept/dismiss, action returns early when a dialog opens), downloads (events, wait).
5. NEXT: press guard, settle, `describeTargetCandidates`/`visibleTextObjectMatches` (ambiguity text for the model), card scrub, drag and file chooser, geolocation, user-agent/identity.
6. NEXT: UI pane input mapping (mouse/key/wheel/paste/cut from the pane to `Input.*`), resize via `Emulation.setDeviceMetricsOverride`, IME.
7. NEXT: profile store, proxy store and relay in Rust; policy (allowed URLs, permissions), challenge detection, consent, per-agent tab limits, idle close.
8. NEXT: recorder from screencast frames. Windows/Linux: record hashes (`fetch --record`), Job Object kill tree.

## Snapshot parity (the iframe duplicate)

TS reads a same-origin iframe twice when its `securityOrigin` string differs from its parent (file:// pages, srcdoc, opaque): once via `contentDocument` and once via a separate frame world (`frameDocumentContexts`). That is TS behaviour, not a spike bug. Decision: the Rust port reproduces it exactly (same frame rule, same walk), because conformance against TS output is the goal and the model prompts were tuned on TS output. On http(s) pages same-origin frames have equal origin strings, so there is no duplicate there; cross-origin frames throw on `contentDocument` and are read once through their own world. Test `06-iframe` is therefore compared against TS including the duplicate (golden JSON). If the duplicate is later judged a bug it must be fixed in TS first (one line: skip frame worlds whose frame is reachable through `contentDocument`), then re-record goldens.
Other deliberate parity points: UTF-16 string lengths and slices (`text.rs`), JS `\s` set, element cap 200 and candidate cap 400, 10,000 scanned nodes, text cap 20,000.

## Tests

- Unit tests (no browser): key tables, pointer path, URL redaction, pacer (paused clock), hidden-rule flags, frame ids, bounds.
- Browser tests (`tests/browser.rs`, need Chrome from the spike folder, skip when it is missing; run under the heavy lock): lifecycle, navigation waits, click/type/press/scroll/select on fixtures, dialogs, downloads, screenshot, screencast pacing, kill leak check.
- Conformance (`tests/conformance.rs`): Rust snapshot of each fixture vs golden JSON produced by the real TS `collectBoundedSnapshot` (`tests/golden/record.sh`, uses `tools/ts-snapshot.ts`). Fields compared: text, truncated, role, name, description, tag, value, states, disabled.

## Call sites for p4-core

The TS tool layer reaches the browser through `BrowserHost` (`src/backend/browser-host.ts`) and `BrowserTab` (`browser-cdp.ts`). p4-core should route at these seams, one host method each (names in `host.rs`):

| TS call site | Host method |
| --- | --- |
| `BrowserTab.navigate`, `reload`, `goBack`, `goForward` (browser-cdp.ts ~2986) | `navigate`, `reload`, `back`, `forward` |
| `collectBoundedSnapshot` callers in `BrowserTab.snapshot` (browser-cdp.ts, browser-cdp-snapshot.ts) | `snapshot` |
| `BrowserTab.click`, `hover`, pointer code (~1509-1700) | `click` |
| `BrowserTab.type`, `fill` (~685, 910, 1411) | `type`, `press` |
| `dispatchShortcut` users (browser-cdp-input.ts) | `press` |
| scroll/wheel (~1510, 2752) | `scroll` |
| select handling | `select` |
| `BrowserTab.screenshot`, recorder | `screenshot`, `screencastStart/Stop` |
| `#dialogOpened/#dialogClosed` (~1004, 2249) | event `dialog.opened/closed`, `handleDialog` |
| `waitFor` text/url (~3048 `pageContainsText`) | `pageContains` |
| `BrowserHost` tab registry, popups | `tabs`, `openTab`, `closeTab`, `activateTab`, events `tab.*` |
| `BrowserViewGateway` frames to renderer (`browser-view-gateway.ts`) | event `screencast.frame` (base64 jpeg) |
| profile service launch + proxy (`browser-profile-service.ts`) | `launch` params `profile`, `proxy` |
