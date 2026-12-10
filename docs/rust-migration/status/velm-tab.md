# velm-tab status: the Velm tab in the Open Bot Code renderer (stream VD)

The renderer side of Velm inside Open Bot Code: a rail entry, a page with Velm's web client in a same-origin
iframe, the embed handshake, and the actions that open a board from other parts of the app. Velm side:
`docs/embed/protocol.md` (protocol 1) and `docs/embed/coordination.md` in the Velm clone
(`/Users/omerbisen/Developer/velm`). Host side (velmd sidecar, `velm:*` methods): `velm-host.md` (stream VC).

## Commit state
- Not committed (the permission layer denies `git commit`). New files are staged with explicit paths:
  `src/renderer/src/features/velm/` (all files), `packages/i18n/src/messages/en/velm.ts`,
  `scripts/stage-velm-web.ts`, `scripts/stage-velm-web.test.ts`, this file.
- Edited shared files (small additions, Velm lines only): `packages/i18n/src/messages/en/index.ts` (the `velm`
  catalog), `packages/i18n/src/messages/en/app.ts` (`app.rail.velm`, `app.rail.hint.velm`),
  `packages/ui/src/features/window/PageRail.tsx` (the `velm` rail item: icon `Shapes`, pinnable),
  `src/renderer/src/layout.tsx` (`velm` pinned by default), `src/renderer/src/lazy-views.ts` (`VelmPage`),
  `src/renderer/src/features/window/window-page-context.tsx` (`velm` page, `openVelm`, `closeVelm`),
  `src/renderer/src/features/window/WindowPageView.tsx` (the `velm` page has no content there, see "Page"),
  `src/renderer/src/features/window/WorkspacePageRail.tsx` (`useVelmActions`, `onVelm`, `onPreloadVelm`),
  `src/renderer/src/WorkspaceShell.tsx` (`<VelmStage />` in the frame's `after` slot).
- Commit with: `git commit --no-verify -m "renderer: velm tab: Velm boards in a same-origin iframe" --
  src/renderer/src/features/velm packages/i18n/src/messages/en/velm.ts packages/i18n/src/messages/en/index.ts
  packages/i18n/src/messages/en/app.ts packages/ui/src/features/window/PageRail.tsx src/renderer/src/layout.tsx
  src/renderer/src/lazy-views.ts src/renderer/src/features/window/window-page-context.tsx
  src/renderer/src/features/window/WindowPageView.tsx src/renderer/src/features/window/WorkspacePageRail.tsx
  src/renderer/src/WorkspaceShell.tsx scripts/stage-velm-web.ts scripts/stage-velm-web.test.ts
  docs/rust-migration/status/velm-tab.md` (no attribution trailer). The shared files can also hold lines of other
  streams; check `git diff` of each before the commit.

## When the tab shows
- Flag `CODEBOT_VELM` (off by default) is read by the main process. Off: `velm:status` answers `disabled`, so the
  rail has no Velm item and nothing starts. There is no renderer flag of its own.
- The rail item shows only when all of these are true: the main window (not a chat window, not the landing
  preview), the platform is not Linux, `window.codebot.velm` exists, and the last `velm:status` is not `disabled`.
- Other features use `useVelmActions()` (`src/renderer/src/features/velm/velm-actions.ts`): `available()`,
  `open(source)`, `openBoard(id, source?)` (calls `velm:open-board`, then shows the tab with that board) and
  `newBoard(title?, source?)` (calls `velm:new-board`, then shows it). A failure shows a toast. They do nothing
  where the tab does not show.
- Requests from the core (for example an agent tool): `velm:open-requested` and, at start,
  `velm:take-pending-open` open the tab with the board. `velm:flush-requested` is answered with `velm:flush-done`
  (at once with `unsaved: false` when no Velm page runs). These listeners live in `VelmStage`, which every main
  window has, so they work before the user opens the tab.

## Page
- `VelmStage` sits in `WorkspaceShell`'s `after` slot. It makes the page the first time the user opens the tab and
  keeps it after that (protocol 1, section 5: a removed iframe loses every board's undo history). When the user
  leaves the tab, the stage stays in the DOM with `visibility: hidden`, `inert` and `aria-hidden`, and the page
  sends `velm:visibility {visible:false}`; Velm stops drawing. `WindowPageView` renders nothing for `velm`; the
  stage has the same `conversation-panel window-page` classes and is later in the DOM, so it covers that empty
  panel exactly.
- Start URL: `/velm/boards.html?embed=1[&board=<id>]`, made from `location` of the app page. No token, no `api`,
  no theme in the URL.
- Handshake (`velm-frame.ts`, `velm-embed-protocol.ts`): a message is read only when `event.source` is the
  iframe's window, `event.origin === location.origin`, the origin is not `"null"`, and `protocol === 1`. Every
  field is checked; unknown types are dropped. Posts use the exact own origin, never `"*"`.
  - `velm:hello` -> `velm:init {token, apiBase, theme, colors, font, clock, locale, files}` (every hello is answered;
    `clock`, `locale` and `files` only as below). `clock` is
    `"12"` or `"24"`: the app's own clock (`useText().format.hour12`: on macOS the system's 12/24-hour switch through
    the app's hour cycle, elsewhere the default of the app's locale). Left out when unknown, so Velm follows its
    language. Velm shows it in History (`<html data-velm-clock>`, VG).
  - `velm:ready` -> the page is live: the cover goes away and the iframe shows (fade).
  - velmd restarted (new `generation` in `velm:changed`) -> `velm:init` again with the new port and token.
  - OBC theme change (attributes `data-codebot-color-scheme`, `data-codebot-palette`, `style`, `class` on
    `<html>`) -> `velm:set-theme`. Colors are the OBC tokens as hex, read at the root (so a glass window sends
    the solid values): `canvas` `--codebot-bg-canvas`, `surface` `--codebot-bg-surface`, `raised`
    `--codebot-bg-surface-raised` (`#242424` dark, `#fcfcfc` light; VH's request for dialogs and chosen
    segments), `border` `--codebot-border-grouped`, `text` `--codebot-text-primary`, `muted`
    `--codebot-text-muted`, `accent` `--codebot-accent`, `accentText` `--codebot-accent-text`, `onAccent`
    `--codebot-text-on-accent`, `danger` `--codebot-danger`; `font` is `--codebot-font-sans`. Other color forms
    (a palette writes `raised` as `color-mix()`, a native token is `rgba()`) are resolved by the web view and sent
    as `#rrggbb` or `#rrggbbaa`. A token that is missing or not a color is left out (Velm keeps its own value),
    and a font value that is not a valid `font-family` list, or holds `url(`, `;`, braces or angle brackets, is
    not sent. Every `velm:set-theme` carries `clock` too, and a change of the app's clock alone sends one.
  - `velm:open-board {id}` for boards that other features ask for while the page runs.
  - `velm:flush {id}` -> `velm:flushed {id, unsaved}` (6 s limit) for velmd stops and before a reload.
  - `velm:open-link {url}` (http and https only) -> the system browser (`openUrl`).
  - Files (QA-2): `velm:init` says `files: "host"` when the app can save (`window.codebot.velm.saveFile` exists), so
    Velm hands each export to the app instead of `<a download>`. `velm:save-file {id, name, mime, bytes}` ->
    the name is cleaned again (no folder, no character a system refuses, no control character, no leading or
    trailing dot, not a Windows device name, at most 200 characters, never cut inside an emoji), the type is a bare
    MIME type, the bytes an `ArrayBuffer` of at most 512 MiB; then `velm:save-file` over IPC (`{name, mime, bytes}`
    -> `{saved}`), one save at a time, and `velm:file-saved {id, saved, error?}` back: `saved: false` without
    `error` when the person cancelled; with `error` (one line, at most 300 characters) when the write failed or the
    file was unusable. The reason is short, so the board's "Could not save X: <error>." reads well: EACCES/EPERM
    "permission denied: OpenBot Code may not write to that folder", ENOSPC "the disk is full", EROFS "that folder is
    read-only", ENOENT "that folder no longer exists", an unreadable file "OpenBot Code could not read the file";
    another plain reason from the host is passed on (`userErrorMessage`), and anything technical becomes "the file
    could not be written". Every request with a usable id is answered, so Velm never
    waits. Electron: `src/main/velm-save-file.ts` shows the save
    panel on the main window (Downloads, the file's name, one filter for its type: PNG image, PDF document, SVG image,
    CSV files, Velm board backup), writes a temporary file beside the target and renames it, so a failed write
    leaves no half file and keeps the old one. Main frame of the main window only. Tauri: CORE3 landed the shell
    side (`crates/tauri-shell/src/velm_save.rs`, the shim's raw-bytes `velm_save_file`): the same panel, filters and
    whole-file write, errors in Node's words, so the renderer gives the same sentences on both paths.
  - Presentation (Velm protocol section 9): `velm:presentation {active: true}` puts the Velm surface (the iframe's
    box) in the top layer as a manual popover, so the board fills the whole window over OBC's chrome (no reparenting,
    so the iframe does not reload; `-webkit-app-region: no-drag`, so a click at the top reaches the board), and
    focus goes to the board. `{active: false}` gives the window back. OBC sends `velm:end-presentation` (and drops
    the fill at once) on Escape in the app page and when the tab is hidden, before `velm:visibility {visible:false}`;
    a presentation that starts while the tab is hidden is ended at once. A reload or a cover ends the fill too.
    The window does not go full screen: Electron refuses the `fullscreen` permission (`renderer-permissions.ts`).
  - Locale: OBC has its own app language setting (`AppLanguage` in `packages/contracts/src/app-language.ts`:
    `system` by default, or one of `en ar de es fr he it ja ko nl pl pt ru tr zh`; stored by the main process
    `language-service.ts`, read and followed live through `app:get-language-preference` and
    `app:language-preference` in `src/renderer/src/i18n-context.tsx`). So this case applies: every `velm:init` and
    `velm:set-theme` carries `locale` when the setting is a language, and a change of it sends `velm:set-theme`
    (also a new `velm:init` after a velmd restart carries it). The tag is the system's own tag when it is of the same
    language (so `zh` on a `zh-Hant-TW` system sends `zh-Hant-TW`), else the bare language (`ja`)
    (`velmLocale` in `velm-embed-protocol.ts`; only a tag Velm accepts is sent). With `system`, the default, `locale`
    is left out, so Velm reads Han by `navigator.language`, the system's language. Note: the app's UI text has only
    the English catalog today, but the setting is the user's choice of language, so Velm follows it.
  - Not sent: `settings: "host"` (request 7a: Velm keeps its own Settings dialog until OBC's settings page has a
    Velm section).
- States (each designed with the OBC tokens, in light and dark):
  - Starting: spinner and "Starting Velm" (shows after a short delay, so a fast start does not flash).
  - Velm is not available: no Velm bundle under `/velm/`, a Velm page with another protocol version, no `velm`
    IPC group, or an opaque origin. No action.
  - Velm needs WebGPU: the app page has no `navigator.gpu` or no adapter (5 s probe), or Velm reports a fatal
    `no-webgpu` / `gpu-unavailable`. "Try again" probes again.
  - Velm stopped: `velm:connect-info` failed, or after a connection the status became `failed` or `stopped`. The
    host's message shows as detail. "Try again" calls `velm:restart`, then connects (the button shows busy).
  - Velm does not respond: no `velm:hello` in 20 s, or no `velm:ready` 45 s after `velm:init`. "Reload Velm".
  - Velm stopped working: `unauthorized` or `api-unreachable` twice (the first one gets a new `velm:init`, which
    makes Velm connect again, as `shell.js` does on a repeated init), `init-timeout`, `internal`, or the iframe left
    `/velm/`. "Reload Velm". A later `velm:ready` (Velm sends it again when it recovers) removes the cover.
  - While velmd restarts under a live board: the board stays usable and the header shows "Connecting again".
- "Reload Velm" (header, or the covers above): a page that was ready pushes its edits first (`velm:flush`, 3 s),
  also while it shows an error (before, a page with an error was reloaded without a flush), and the button shows
  busy meanwhile. Then a new iframe. A board that was asked for but had not opened yet is kept for the new iframe.
  Before velmd stops (restart, quit), the same: a page that was ready is asked to flush, also with an error showing.
- Deep link from chat: the agent tool `velm_open_board` (velm-tools.md) calls the core's `velm:open-board`, whose
  `velm:open-requested` event opens this tab with the board (`useVelmHostEvents`), also from another page of the
  app.

## How `/velm/` is served
- Stage the Velm web client: `bun scripts/stage-velm-web.ts` (options: `--source <dir>`, else
  `CODEBOT_VELM_WEB_DIST`, else `../velm/web/dist` next to this clone; `--require` exits 1 when there is no build;
  `--clean` removes the stage). Build the client first in the Velm repo (`scripts/build-web.sh`). Run it under
  `~/Developer/velm-lock.sh` on this computer so that it does not read a half-written build.
- Output: `src/renderer/public/velm/` (the renderer's Vite `publicDir`). Only served files are copied (html, js,
  css, wasm, fonts, images, json, txt, map); never `board.bin`, `blobs/`, `probe.html` or dotfiles; 64 MiB per
  file, 256 MiB in all. The copy is made in a work folder next to the target and moved into place when it is
  complete. It gets `codebot-velm.json` (kind, version, entry
  `boards.html`, Velm commit from `version.txt`, path, size and sha256 of each file), a `.gitignore` with `*` (git
  ignores the whole stage) and a `biome.json` that turns lint off for it. The script refuses to replace a folder it
  did not make.
- Electron, development: the Vite dev server serves the public dir, so the page is
  `http://localhost:<renderer port>/velm/boards.html`.
- Electron, packaged: Vite copies the public dir into `out/renderer/velm/`; the existing `codebot-app` protocol
  handler serves `codebot-app://app/velm/boards.html` (same origin as the app). No new route.
- Tauri: the shell's Vite root is `crates/tauri-shell/web`, so its public dir must point at
  `src/renderer/public` (request 1 below). Then: development `http://localhost:5199/velm/boards.html`, macOS
  `tauri://localhost/velm/boards.html`, Windows `http://tauri.localhost/velm/boards.html`.
- Before it makes the iframe, the page reads `/velm/codebot-velm.json` (or, without a manifest, checks that
  `/velm/embed.js` is served as JavaScript), so a missing bundle shows "Velm is not available" instead of an app
  fallback page in the iframe.
- Measured on this computer: 29 files, 9.1 MiB (Velm `06ee2815`, dirty build of 2026-12-09).

## Requests (also in `integration-health.md`)
1. CORE2, `crates/tauri-shell/web/vite.config.ts`: `publicDir: resolve(repo, "src/renderer/public")`, so the Tauri
   frontend serves `/velm/` too. The Tauri CSP is `null` today; if one is added, the `/velm/` pages need
   `frame-src 'self'`, `connect-src http://127.0.0.1:*`, `script-src 'self' 'wasm-unsafe-eval'`,
   `style-src 'self' 'unsafe-inline'`, `img-src 'self' blob: data:`, `font-src 'self'`. velmd's
   `--app-origin` list must hold `http://localhost:5199` in development (VC has the packaged ones).
2. Owner of `src/main/application-content-type.ts`: `.wasm` -> `application/wasm` and `.json` ->
   `application/json`. Today `.wasm` is `application/octet-stream` with `nosniff`, so wasm-bindgen's
   `instantiateStreaming` fails and it falls back to `instantiate` (slower start, a console warning).
3. No Electron CSP change is needed for Velm (VC request 5): the app's main frame never calls velmd, and the
   iframe is a subframe document, so only Velm's own CSP meta tag applies to it
   (`connect-src 'self' http://127.0.0.1:* ...`). `frame-src 'self'` is already in the policy.
4. Packaging and CI (manager, CORE2): in `release.yml`, build the Velm web client and run
   `bun scripts/stage-velm-web.ts --require` before the renderer build (macOS and Windows; Linux skips it). Then
   the renderer output holds `/velm/`, and the separate `<resources>/velm-web` copy in VC's packaging note is not
   needed. A `package.json` script would help: `"velm:stage": "bun scripts/stage-velm-web.ts"`.
5. Owners of chat and project UI: to open a board from there, call `useVelmActions().openBoard(id, button)` or
   `.newBoard(title, button)`. Agents can already show a board (`velm_open_board`); a clickable board link inside a
   chat message would need the chat's link handler to call `openBoard(id, anchor)` for a Velm board address.
6. Owner of `knip.config.ts`: add `ignore: ["src/renderer/public/velm/**"]` to the root workspace (or the line
   `src/renderer/public/velm/` to the root `.gitignore`). knip 6.42 does not read the stage's own `.gitignore`
   (it walks only into workspace folders and their parents), so a local `knip:check` after a stage reports
   `src/renderer/public/velm/tokens.css` as an unused file. CI is not affected: it does not stage before knip.
7. **VP-VIEW (Velm) → REV-VOBC, 2026-12-09: Velm's settings, presentation and commands** (Velm
   `docs/embed/protocol.md` §9; all optional, and Velm works without them). (a) **Settings section:** send
   `settings: "host"` in every `velm:init`. Velm then sends `velm:settings {schema, values, revision, error?}`
   after `velm:ready` and on every change. Draw `schema` as a "Velm" section of OBC's settings page: three
   boolean rows, *Align objects*, *Snap to grid* and *Fetch link previews*, with the label and description
   strings given. On a toggle send `velm:set-setting {key, value}`. On `velm:open-settings {section: "velm"}`
   (the person chose Settings… or ⌘, in Velm) open that page at the section. `velm:get-settings` asks again.
   The values live in velmd's `library.json`, not in OBC storage. Off, *Fetch link previews* means velmd makes
   no network request for any card. (b) **Presentation:** on `velm:presentation {active: true, board}`, make
   the Velm tab fill the window: hide OBC's chrome, or put the window in full screen. Put it back on
   `{active: false}`. When the person leaves full screen with the window's own control, or hides the Velm
   tab, send `velm:end-presentation`. Velm never calls `requestFullscreen` inside a host. (c) **Optional menu
   items:** `velm:run-command {id}` runs a command from Velm's table, for example `CommandPalette`,
   `KeyboardShortcuts`, `Documentation`, `About`, `OpenSettings` or `PresentationMode`. (d) The Documentation
   links already arrive as `velm:open-link`. (e) **Keys:** while the Velm frame has focus, ⌘K, ⌘, (comma),
   ⇧⌘P, ⌥⌘M and ⌥⌘P are Velm's (Commands…, Settings…, Presentation mode, Minimap, Properties panel). If an OBC
   menu accelerator claims one of these before the page sees it, please either pass it to the focused Velm
   frame or map it to `velm:run-command` while the Velm tab is in front. Checked here only against a test
   host (`web/tests/vp_view.e2e.mjs` in the Velm repo), not against OBC.
   REV-VOBC (20:40): (b) done (see "Page", Presentation). (d) was already done. (a) open, for the owner of
   `src/renderer/src/features/settings/` with REV-VOBC: a "Velm" tab in `settings-tabs.ts` fed by the running
   page's `velm:settings` (the values exist only while the Velm page runs, since velmd's token is the page's), and
   `app.openSettings` at that tab on `velm:open-settings`; until then OBC leaves `settings: "host"` out, so Velm's
   own Settings dialog keeps working. (c) OBC has no Velm menu, so there is nothing to map yet. (e) OBC's renderer
   shortcuts never see keys typed in the Velm frame (key events do not leave an iframe); the one menu accelerator
   that overlaps is `CommandOrControl+,` (Preferences) in `src/main/main-window.ts`, not checked in the real app.

## Not verified yet (needs the real app; no builds on this computer)
- Chromium Local Network Access (Electron 45): if a fetch from the `codebot-app://app` iframe to
  `http://127.0.0.1:<port>` asks for the `local-network-access` permission, `renderer-permissions.ts` refuses it
  (it refuses every permission request from a subframe). Then the `src/main` owner must allow that permission for
  the trusted renderer origin, also for the `/velm/` subframe.
- WKWebView: `location.origin` under `tauri://localhost` must not be `"null"` (Tauri's own IPC relies on that
  origin, so this is likely fine). The renderer shows "Velm is not available" for an opaque origin.
- The Tauri electron shim must forward the three `velm:*` events and allow the `velm:*` methods (VC's requests
  to CORE2).
- File exports in Tauri: QA-VELM found that wry cancels every download from the iframe (QA-2). The host save fixes
  it; CORE3's shell side is tested in Rust, but a save through the real WKWebView app is not run yet (QA-VELM's
  `qa_wkwebview.mjs` `tauri`/`vd`/`export`).
- Presentation: the top-layer fill is tested in jsdom with a stand-in `showPopover`; not seen in the real app.
  Also not checked: whether OBC's `CommandOrControl+,` menu item (`src/main/main-window.ts`) takes ⌘, before a
  focused Velm frame sees it (request 7e).

## Security notes
- The token travels only in `velm:init` by `postMessage` to the exact own origin. It is never in a URL, in storage
  or in a log, and the renderer checks it (`[\x21-\x7e]{16,512}`) and the API address (loopback `http` only, no
  user info) again before it uses them.
- The iframe is same-origin, so it could reach `window.parent` (and `window.codebot`). Velm promises (protocol
  section 3) to only call `postMessage` on it. The bundle is ours: staged from the Velm repo, with sha256 per file
  in the manifest.
- Velm keeps `velm.tabs` and `velm.theme` in `sessionStorage`, which it shares with the app (same origin).

## Tests
- AGENTS.md keeps tests to E2E by default; the manager asked for these (component tests and a handshake test with
  a fake child frame). They cover the renderer-to-Velm trust boundary (sender and origin checks, payload
  decoding).
- `velm-embed-protocol.test.ts` (message decoding, URL without token, message builders),
  `velm-frame.dom.test.ts` (handshake with a fake child window: init only to the own origin, spoofed source and
  origin ignored, theme, visibility, flush round trip and limits), `velm-port.test.ts` (the typed `velm` group:
  loopback address and token checks, status mapping, parameters, events), `velm-session.test.tsx` (the page with
  a fake host and child: start, key only by message, board requests, velmd restart, visibility, theme, refused
  key, start failure, reload keeps the board, protocol mismatch, velmd down and Try again, no WebGPU, no bundle,
  links, flush, the theme with `raised` in init and on a change, recovery after a fatal error),
  `velm-theme.dom.test.ts` (the tokens Velm gets: hex, `color-mix()`, `rgba()`, short hex, missing and invalid
  tokens, an unsafe font, live changes of mode and `raised`), `VelmPageView.test.tsx` (states and actions),
  `velm-actions.dom.test.ts` (open and new board, failure, hidden cases), `scripts/stage-velm-web.test.ts` (what
  is copied, manifest, refusals, clean).
- REV-VOBC added: the clock in `velm:init` and `velm:set-theme` (also when only the clock changes, and left out when
  unknown), the locale (`velmLocale` for each case, only valid tags sent, sent at start, on a change, after a velmd
  restart, left out for `system`), flush before a reload and before a velmd stop while the page shows an error, the busy reload button,
  and the host save (QA-2): decoding and name cleaning (`velm-embed-protocol.test.ts`), the bridge's answers and
  origin checks (`velm-frame.dom.test.ts`), all five formats through the session, the `error` of a failed save
  (Electron's and the Tauri shim's rejections, a shell refusal, a plain string, a full disk, a read-only disk, a
  missing folder, a technical errno, a bug, an unreadable file) and none on a cancel, a success with no `error`, one save at a time,
  no `files` without a save call (`velm-session.test.tsx`), the port (`velm-port.test.ts`); Electron:
  `src/main/velm-save-file.test.ts` (five formats written byte for byte to a real temp folder, cancel, replace, a
  folder without write permission rejects with EACCES and stays empty, a failed write keeps the old file and leaves no
  partial file, the Electron panel), `src/main/ipc/velm-handlers.test.ts`
  (five formats routed, bad names, types and sizes refused, main window only), `src/preload/velm-decoding.test.ts`;
  presentation: decoding (`velm-embed-protocol.test.ts`), relay and `velm:end-presentation` (`velm-frame.dom.test.ts`),
  the fill and its end on Escape, on hiding (before the visibility message) and for a start while hidden
  (`velm-session.test.tsx`), the top layer and the focus (`VelmPageView.test.tsx`).
- Run: `bun run test:desktop -- src/renderer/src/features/velm scripts/stage-velm-web.test.ts` (Node 24 first on
  PATH). Last run: see the end of this file.
