# TAURI-COMPAT: the renderer on WebKit (Tauri shell, macOS)

Owner: TAURI-COMPAT. Scope: renderer fixes in `src/renderer` and `packages/ui`, which keep Electron's behaviour the
same, plus the shim gaps on the renderer side (`crates/tauri-shell/web/src`). Shell-side needs go to CORE3 through
`integration-health.md`. The island, the dock and Picture in Picture belong to ISLAND-DOCK.

## Result

Every screen that the preview mock can reach renders and works in WKWebView (macOS 27, WebKit.framework
22625.1.29). Each screen is compared with an Electron 45 (Chromium) twin of the same bundle and the same steps. Screens
differ by 0.05 to 1.16 % of their pixels: text anti-aliasing, the WebKit date format, KaTeX box metrics, and agent
avatar faces, which change at random moments. No control is missing in WebKit, and no step throws in WebKit only.

Eleven problems were found and fixed, all on the renderer and shim side:

- a WebKit custom-property bug that pushed the side panel off screen
- the chat jumping up when part of a message is drawn again (a WebKit layout pass for container queries)
- clipped glows and focus rings
- Enter-to-send firing during IME composition
- a crash on animated avatars
- avatars saved with the wrong type
- start-up hooks missing from the shim's mock mode
- no drop overlay while files hover
- drops landing at half the position on Retina screens
- dropped folders read as files (with CORE3's folder answer)
- no eyedropper in the colour picker (with CORE3's colour sampler)

The four shell requests are served by CORE3 (see the last section). The shim now uses the folder answer and the
colour sampler; in-page drag and drop still needs one drag by hand in a dev build.

## Run it

```sh
e2e/webkit/run.sh                         # all checks on .codebot-build/e2e/webkit/web-dist (built once if missing)
e2e/webkit/run.sh --build                 # rebuild the Tauri web bundle first (one heavy-lock call)
e2e/webkit/run.sh --dist <dir>            # use a bundle that is already built
e2e/webkit/run.sh --checks walk --walk chat,check-   # some checks; walk steps whose names start with these
e2e/webkit/run.sh --run-id R              # output to .codebot-build/e2e/webkit/R/
```

This is macOS only; on other systems it says so and exits 0. It needs Node 24 and the Electron cache of
`e2e/harness` (`~/Developer/.codebot-e2e-cache`). The run writes `summary.md` and `result.json`, and exits 1 on any
failure. It opens no visible window and never takes the focus:

- The WebKit host (`wk-runner.swift`, compiled on demand) is a borderless window with alpha 0 that ignores the mouse.
  It sits behind all other windows, with WebKit's occlusion detection off so that `requestAnimationFrame` keeps running.
- The Chromium twin (`electron-host.cjs`) renders offscreen.

Both hosts load the bundle from `tauri://localhost`, as in the shell, with a non-persistent profile.

| Check | What it does | Fails when |
| --- | --- | --- |
| `source` | Scans `src/renderer/src`, `packages/{ui,i18n,contracts}/src` and `crates/tauri-shell/web/src` for 22 Chromium-only APIs (requestIdleCallback, File System Access, EyeDropper, keyboard map, SpeechRecognition, desktopCapturer, CloseWatcher, moveBefore, ImageDecoder, Temporal, scheduler, setSinkId, captureStream, popover=hint, …). | A hit is not listed in `expected.json` with a reason. |
| `css` | Lists every declaration, selector, `@media` and `@supports` in the source CSS and the built CSS. Asks both engines with `CSS.supports`. | WebKit drops something that Chromium keeps and `expected.json` does not explain it. |
| `api` | Builds a table of about 120 web APIs and their behaviours (Intl, media types, MediaRecorder, observers, clipboard, …) in both engines. | A difference is not listed in `expected.json`. |
| `media` | Records an oscillator with MediaRecorder (the default type and webm/opus, in 250 ms slices) and decodes the partial and the final blobs. | WebKit cannot decode the result (voice input would break). |
| `walk` | Runs the real app on the preview mock and walks every screen and dialog (`walk-screens.js`). It takes a screenshot plus layout and control lists, then compares WebKit with Chromium. It also runs functional `check-*` steps (below). | A step fails in WebKit only; a `check-*` step fails in either engine; WebKit logs a page error that Chromium does not; more than 1.5 % of the pixels differ; a control shows only in Chromium. |

The functional checks are:

- `check-engine-flag`
- `check-ime-enter`
- `check-side-panel-reveal`
- `check-chat-scroll-floor`: replaces a message row and a paragraph with copies, then opens agent settings, with the
  chat at its end; the chat must not move.
- `check-eye-dropper`: `EyeDropper` exists in both engines; in WebKit it asks the shell for the colour.
- `check-eye-dropper-button` (last, as it changes the chat colour): the chat colour picker in Settings > Appearance shows its
  eyedropper button in both engines; in WebKit a click puts the shell's colour into the hex field.
- `check-file-drag`: drives the shim's drag replay with a stand-in `window.__TAURI__` (`fake-tauri.js`, which is
  injected at document start in both hosts).
- `explorer-monaco-typing`: real key events through AppKit and Electron's `sendInputEvent`.

Known, explained differences are listed in `e2e/webkit/expected.json`, each with its reason.

## Audit: Chromium-only APIs and behaviours

| Area | Where | WebKit | Status |
| --- | --- | --- | --- |
| `requestIdleCallback` | `src/renderer/src/completion-sound.ts:84`, `src/renderer/src/perf-probes.ts:142-169` (bench only) | missing | guarded before this work |
| `navigator.keyboard.getLayoutMap` | `src/renderer/src/features/conversation/voice-talk-key.ts:56-60` | missing | guarded; the talk key falls back to key codes |
| `ImageDecoder` (animated avatars) | `packages/ui/src/avatar-image.ts:23,64` | missing; the old code threw on GIF and animated WebP | **fixed**: guarded; WebKit keeps the first frame |
| `canvas.toBlob("image/webp")` | `packages/ui/src/avatar-image.ts:33` | WebKit cannot encode WebP and returns PNG; the avatar was saved as PNG bytes labelled `image/webp` | **fixed**: the type comes from the blob (`isAvatarMimeType`); Chromium still gives WebP |
| `EyeDropper` | `packages/ui/src/color-picker.tsx:184,390-398` | missing | guarded (the button hides); **now provided** in the shell on macOS by the shim (`eye-dropper.ts`, through CORE3's `shell_pick_color`). `check-eye-dropper` guards it. |
| File System Access, Web Speech, `desktopCapturer`, CloseWatcher, `moveBefore`, `userAgentData`, Temporal, `scheduler`, `setSinkId`, `captureStream`, MediaStreamTrackProcessor | none in the renderer | n/a | the `source` check keeps it that way (the only hits are the probe table in `crates/tauri-shell/web/src/compat.tsx`) |
| `structuredClone`, `Promise.withResolvers`, `Array.fromAsync`, `Set` methods, iterator helpers, `ResizeObserver`, `IntersectionObserver`, `ReadableStream` iteration, `AbortSignal.any`/`timeout`, `navigator.mediaDevices`, `MediaRecorder` | everywhere | present | `api` check: same as Chromium |
| `-webkit-app-region` | 40+ rules (for example `app-shell.css:893`, `header-layout.css:32`) | ignored by WebKit | handled by the shell: the Vite build mirrors it into `--codebot-app-region` and `window-drag.ts` starts the window drag |
| `user-select` | many | needs `-webkit-` | the Tauri build (lightningcss, target safari16) adds the prefix; verified in the built CSS |
| `overflow-clip-margin` | `agent-steps.css:4`, `messages.css:670`, `routine-schedule.css:81`, `app-shell.css:2080` | missing: glows and focus rings were cut at the box edge | **fixed**: `@supports not (overflow-clip-margin: 1px)` fallbacks (`agent-steps.css:11`, `messages.css:698`, `routine-schedule.css:84`, `app-shell.css:2083`) |
| `interpolate-size: allow-keywords` | `header-controls.css:205`, `workflows.css:104` | missing | accepted: the model picker and the workflow world snap to their new width instead of animating |
| `calc-size()` | `side-panel.css:236-238` | missing | already inside `@supports`; WebKit keeps the plain `min-width` |
| Registered custom property with `inherits: false`, changed by a transition | `side-panel.css` (`--side-panel-reveal`) | **WebKit bug**: children that set `--side-panel-reveal: inherit` keep a stale value. The side panel header stayed 360 px off to the side, and a `scrollIntoView` then scrolled `.app-frame-panes` by 252 px. | **fixed**: on WebKit only (`:root[data-codebot-engine="webkit"]`), the value passes through an unregistered, inherited helper property (end of `side-panel.css`). `check-side-panel-reveal` guards it. |
| Scroll position while a container-query container lays out | every scroller inside `.app-frame` (`container-type: inline-size`, `app-shell.css:7`) | **WebKit behaviour**: when new elements are inserted under a query container, WebKit first lays out without them, then styles them and lays out again. A scroller in between clamps its position to the shorter first layout and keeps it. In the chat, opening agent settings after a file preview moved the chat up by 52 px, and replacing a message row moved it to the top. Chromium keeps the position. Removing `container-type` from `.app-frame` makes it go away; `overflow-anchor`, `contain` and other containers do not. | **fixed** for the chat lists in the shim (`webkit-scroll-floor.ts`, below). `check-chat-scroll-floor` guards it. Other scrollers keep the WebKit behaviour; it shows only when content above the view is drawn again. |
| `:has()`, container queries, `backdrop-filter`, `color-mix()`, nesting, `@layer`, `@property`, view transitions, `text-wrap` | many | supported | `css` check: same as Chromium |
| IME: the Enter key that commits a composition | composer and every Enter-to-send field | WebKit sends `keyCode 229`, `key: "Enter"` and `isComposing: false`, so Enter-to-send fired mid-composition (Japanese, Chinese, Korean) | **fixed** in the shim: `webkit-keys.ts` reports such keys as `key: "Process"`, `isComposing: true`, before any page handler. `check-ime-enter` guards it. |
| `Intl.DateTimeFormat` with `dateStyle` and `timeStyle` | chat action markers, file previews | `Aug 19, 2026 at 4:44 AM`, where Chromium writes `Aug 19, 2026, 4:44 AM` (ICU locale data) | accepted (it moves the action marker text by about 6 px) |
| `Intl.supportedValuesOf("timeZone")` | time zone pickers | canonical names only (`Asia/Kolkata`, no `Asia/Calcutta`) | ok: `crates/core` `zone.rs` accepts both |
| MediaRecorder | voice input | default `audio/mp4; codecs=mp4a.40.2`, also webm/opus | ok: partial and final blobs decode (`media` check) |
| `navigator.clipboard.write` without user activation | Monaco (`BrowserClipboardService.installWebKitWriteTextWorkaround`) | refused; Monaco logs `ERR write` and an unhandled `Canceled` | accepted: only scripted clicks lack activation; real clicks have it. The app's own `writeClipboardText` falls back to `execCommand("copy")`. Not run against the real clipboard (it would overwrite the user's). |
| Monaco text input | explorer editor | WebKit has no EditContext, so Monaco uses its classic `textarea.inputarea` | ok: typing with real key events works (`explorer-monaco-typing`) |
| Kobalte listbox options | `@`-mention and `/` command pickers | Kobalte leaves out `aria-label` on macOS WebKit on purpose (a VoiceOver workaround for WebKit bug 209279); VoiceOver reads the text | accepted; the walk reports these as "named differently" |
| Scrollbars, fonts, `-webkit-font-smoothing`, focus rings | all screens | same look | screenshots compared |
| HTML5 drag and drop in the page | sidebar reorder (`createSidebarDragEngine.ts`), `QueuePanel.tsx`, `ServerRail.tsx`, explorer, library | Tauri's native drag handler took every drag | **served** by CORE3 (patched tauri-runtime-wry: drags without file paths go to WebKit). Works in the WebKit host; not yet dragged by hand in the shell. |
| Dropping files and folders | conversation drop overlay, composer, agent folders (`AgentFolders.tsx:66-76`), side thread (`ConversationSideThread.tsx:356-364`) | Tauri sends native drag events; the shim used to replay only the drop, at half the position on Retina screens. Its items had no folder entry: WebKit called every item a file (the side thread took a folder as an attachment, and agent folders refused it), Chromium gave none. | **fixed** in the shim (below), with CORE3's `shell_drop_path_kinds` for folders. `check-file-drag` guards it. |
| `ResizeObserver loop` warnings, `scrollIntoView`, `content-visibility` | lists and chat | same in both, apart from the side panel bug above | the walk sees no WebKit-only page errors |

## Screens

Tested on 2026-12-09 on the bundle built from this tree: run `compat-6` (all checks, 81 screens), and run
`compat-6c` for the `check-*` steps after the last change to the walk. Each screen was checked in both hosts with the
same steps. The pixel column shows the share of pixels that differ (pixelmatch, threshold 0.15). "Boxes moved" counts
elements whose box differs by more than 8 px, apart from the chat action marker (the date format).

The new checks were also run on the bundle from before the shim changes (`compat-6neg`, `compat-6neg2`):
`check-file-drag`, `check-eye-dropper` and `check-eye-dropper-button` fail there in WebKit, as they should.

Side-by-side screenshots (Electron on the left, WebKit on the right, half size) are in
`docs/rust-migration/status/shots/tauri-compat/<screen>.jpg`.

| Screen | WebKit | Pixels differing | Notes |
| --- | --- | --- | --- |
| `check-engine-flag` | ok | check |  |
| `check-ime-enter` | ok | check |  |
| `check-side-panel-reveal` | ok | check |  |
| `check-file-drag` | ok | check |  |
| `check-eye-dropper` | ok | check |  |
| `check-chat-scroll-floor` | ok | check |  |
| `chat-home` | ok | 0.53 % | 2 boxes moved > 8 px |
| `chat-message-actions` | ok | 0.57 % | 4 boxes moved > 8 px |
| `chat-more-actions-menu` | ok | 0.49 % | 4 boxes moved > 8 px |
| `chat-model-picker` | ok | 0.63 % | 1 options named by text (Kobalte), 9 boxes moved > 8 px |
| `chat-pinned-messages` | ok | 0.53 % | 2 boxes moved > 8 px |
| `chat-add-to-prompt-menu` | ok | 0.48 % | 2 boxes moved > 8 px |
| `chat-composer-mention` | ok | 0.79 % | 3 options named by text (Kobalte), 2 boxes moved > 8 px |
| `chat-composer-slash` | ok | 0.84 % | 26 options named by text (Kobalte), 2 boxes moved > 8 px |
| `chat-tasks-expanded` | ok | 0.42 % | 2 boxes moved > 8 px |
| `chat-file-preview-markdown` | ok | 0.48 % | 4 boxes moved > 8 px |
| `chat-file-preview-code` | ok | 0.47 % | 4 boxes moved > 8 px |
| `chat-side-panel` | ok | 0.46 % | 2 boxes moved > 8 px |
| `chat-agent-settings` | ok | 0.49 % | 11 boxes moved > 8 px |
| `chat-new-thread` | ok | 0.23 % | 1 boxes moved > 8 px |
| `sidebar-search` | ok | 0.45 % | 3 boxes moved > 8 px |
| `sidebar-filter-menu` | ok | 0.44 % | 3 boxes moved > 8 px |
| `sidebar-new-menu` | ok | 0.44 % | 3 boxes moved > 8 px |
| `sidebar-edit-tabs` | ok | 0.43 % | 3 boxes moved > 8 px |
| `sidebar-agent-context-menu` | ok | 0.47 % | 3 boxes moved > 8 px |
| `page-workflows` | ok | 0.37 % | 5 boxes moved > 8 px |
| `page-threads` | ok | 0.28 % |  |
| `page-usage` | ok | 0.24 % |  |
| `page-library` | ok | 0.62 % |  |
| `page-live-pages` | ok | 0.05 % |  |
| `page-browsers-u` | ok | 0.15 % |  |
| `page-my-computers` | ok | 0.19 % |  |
| `page-crm` | ok | 0.07 % |  |
| `rail-more-menu` | ok | 0.46 % |  |
| `page-providers` | ok | 0.46 % |  |
| `rail-help-menu` | ok | 0.45 % |  |
| `help-report-problem` | ok | 0.43 % |  |
| `help-send-feedback` | ok | 0.42 % |  |
| `rail-server-menu` | ok | 0.45 % |  |
| `server-add` | ok | 0.53 % |  |
| `settings-general` | ok | 0.70 % |  |
| `settings-appearance` | ok | 0.54 % |  |
| `settings-notifications` | ok | 0.42 % |  |
| `settings-voice` | ok | 0.39 % |  |
| `settings-keyboard` | ok | 0.36 % |  |
| `settings-profile` | ok | 0.54 % |  |
| `settings-cloud-sync` | ok | 0.34 % |  |
| `settings-mobile-connect` | ok | 0.33 % |  |
| `settings-app-behavior` | ok | 0.39 % |  |
| `settings-dynamic-island` | ok | 0.41 % |  |
| `settings-agent-dock` | ok | 0.40 % |  |
| `settings-updates` | ok | 0.46 % |  |
| `settings-advanced-features` | ok | 0.39 % |  |
| `server-settings-general` | ok | 0.41 % |  |
| `server-settings-providers` | ok | 0.37 % |  |
| `server-settings-personality` | ok | 0.32 % |  |
| `server-settings-agent-defaults` | ok | 0.39 % |  |
| `server-settings-memory` | ok | 0.35 % |  |
| `server-settings-vault` | ok | 0.32 % |  |
| `server-settings-browser-profiles` | ok | 0.33 % |  |
| `server-settings-members` | ok | 0.42 % |  |
| `server-settings-sharing` | ok | 0.41 % |  |
| `server-settings-permissions` | ok | 0.31 % |  |
| `server-settings-audit-log` | ok | 0.56 % | 52 boxes moved > 8 px |
| `server-settings-storage` | ok | 0.91 % |  |
| `server-settings-remote-desktop` | ok | 0.42 % |  |
| `server-settings-import` | ok | 0.34 % |  |
| `server-settings-transfer` | ok | 0.52 % |  |
| `server-settings-local-servers` | ok | 0.60 % |  |
| `server-settings-experimental` | ok | 0.33 % |  |
| `explorer-tree` | ok | 0.61 % |  |
| `explorer-markdown-preview` | ok | 1.16 % | 59 boxes moved > 8 px |
| `explorer-markdown-source-monaco` | ok | 1.06 % | 34 boxes moved > 8 px, only in Chromium: textarea: |
| `explorer-monaco-tsx` | ok | 0.92 % | 20 boxes moved > 8 px, only in Chromium: textarea: |
| `explorer-monaco-typing` | ok | 0.58 % | 7 boxes moved > 8 px, only in Chromium: textarea: |
| `explorer-changes-diff` | ok | 0.66 % | only in Chromium: textarea: |
| `chat-markdown-math-table-code` | ok | 0.60 % | 16 boxes moved > 8 px |
| `agent-settings-skills` | ok | 0.31 % | 29 boxes moved > 8 px |
| `advanced-settings-all-on` | ok | 0.41 % |  |
| `advanced-page-schedule` | ok | 0.18 % |  |
| `advanced-page-marketplace` | ok | 0.57 % |  |
| `advanced-new-channel` | ok | 0.19 % | 40 boxes moved > 8 px |
| `advanced-chat-app-connections` | ok | 0.14 % |  |
| `advanced-agent-routines` | ok | 0.61 % | 31 boxes moved > 8 px |
| `dark-chat-home` | ok | 0.58 % | 23 boxes moved > 8 px |
| `dark-model-picker` | ok | 0.69 % | 1 options named by text (Kobalte), 31 boxes moved > 8 px |
| `dark-page-usage` | ok | 0.24 % |  |
| `check-eye-dropper-button` | ok | check | run `compat-6c` |

Not walked:

- dockview layouts: the project shell is off in the app itself, in Electron too (`WorkspaceShell.tsx:66`,
  `const projectShell = false`)
- the Velm tab: it needs `CODEBOT_VELM` and the velmd host, and the preview mock has no Velm group. Its WKWebView
  run belongs to VD and QA-VELM (`velm-tab.md`).
- pricing (no path in the UI)
- People and direct messages: the Electron entry never turns on `peopleEnabled` either (`src/renderer/src/index.tsx:37`).
  The scroll floor still covers `.direct-message-list` for when it is turned on.

The island, the dock and Picture in Picture belong to ISLAND-DOCK. The `advanced-*` screens first turn on every switch in
Settings > Advanced features, so that the schedule, marketplace, new channel, chat app connections and routines screens
can be walked.

## Fixes

Renderer (Electron unchanged):

- `packages/ui/src/features/conversation/styles/side-panel.css`: the WebKit-only pass-through for
  `--side-panel-reveal`. It is active only under `data-codebot-engine="webkit"`, which only the shim sets.
- `packages/ui/src/features/conversation/styles/agent-steps.css`, `messages.css`, `routine-schedule.css`,
  `src/renderer/src/styles/app-shell.css`: `@supports not (overflow-clip-margin: 1px)` fallbacks. Chromium supports
  the property, so these rules never apply there.
- `packages/ui/src/avatar-image.ts`: `ImageDecoder` is used only when it exists, and the stored type comes from the
  encoded blob.

Shim (`crates/tauri-shell/web/src`):

- `webkit-engine.ts`: sets `data-codebot-engine="webkit"` on `<html>` in WebKit (WKWebView, WebKitGTK).
- `webkit-keys.ts`: the IME Enter fix.
- `main.tsx`: the mock start runs the same start-up hooks as the Electron renderer:
  - `installPointerFocusGuard`
  - `syncAppearance({ windowGlass })`
  - `syncLogoColor`
  - `syncWindowZoom`
  - `startActionSounds`
  - `startRendererTiming`
  - KaTeX `copy-tex`
  - `selection-copy`
- `webkit-scroll-floor.ts` (WebKit only): keeps each chat list (`.virtual-chat-list` in `.conversation-scroll` and
  `.direct-message-list`) at least as tall as its rows were at the last finished layout, through an inline
  `min-height`. The first, shorter layout pass can then no longer clamp the scroll position. A `ResizeObserver` on the
  list and its rows, and a `MutationObserver` on its children, update the height after every real change, so that
  real shrinking still clamps at once, as in Chromium. Lists with a fixed height (virtualized chats) are left alone.
- `drop-paths.ts`:
  - Replays Tauri's `tauri://drag-enter/-over/-leave/-drop` as HTML5 `dragenter`, `dragover`, `dragleave` and `drop`,
    with `relatedTarget` set as browsers set it. Drop overlays now show while files hover, and the drop lands where
    they show.
  - Fixes the drop position on Retina screens: WKWebView and WebKitGTK give CSS pixels, and only WebView2 gives device
    pixels (wry 0.58.2 `wkwebview/drag_drop.rs` and `webview2/drag_drop.rs`).
  - Asks the shell which dropped paths are folders (`shell_drop_path_kinds`) before the drop, and makes
    `webkitGetAsEntry()` of those items answer `isDirectory` as Electron does. Folders can be dropped on the agent
    folders list again, and the side thread no longer takes a folder as a file attachment.
  - `drop-paths.dom.test.ts` covers the payload parsing, the units and the folder answer.
- `eye-dropper.ts` (macOS shell only): `window.EyeDropper` on top of `shell_pick_color`; a cancel is an `AbortError`,
  as in Chromium (`eye-dropper.dom.test.ts`).

Harness (`e2e/webkit/`):

- `run.ts` and `run.sh`: the checks above.
- `wk-runner.swift`: the WebKit host. It adds `--appearance`, `--init`, and the trusted `click` and `type` commands
  through AppKit. After a trusted click, the pointer is parked in the bottom-left corner (`leave`), so that hover
  styles do not carry over to later screens.
- `electron-host.cjs` and `electron-preload.cjs`: the twin, with the same commands.
- Drivers: `walk-lib.js`, `walk-screens.js`, `css-audit.ts`, `api-surface.js` and `media-probe.js`.
- `walk-lib.js` records the scroll positions of the chat, the panes and the trees with each layout, so that a moved
  scroll position can be traced to the step that moved it.
- `compare.ts`: aligns layouts, ignoring generated ids and clock times, and matches controls whose names differ by
  their position.
- `fake-tauri.js`: the stand-in Tauri global. It answers `shell_drop_path_kinds` (a path without an extension is a
  folder) and `shell_pick_color`.
- `expected.json`: the accepted differences.

## Shell requests (CORE3, in `integration-health.md`)

All four are served:

1. **A test mode that renders, plus `shell_test_snapshot`** (`test_render.rs`). Not used by this harness yet (see
   Follow-ups).
2. **In-page drag and drop**: tauri-runtime-wry is patched so that a drag without file paths goes to WebKit. Still
   to do: one drag of a sidebar agent row by hand in a dev build (neither CORE3 nor this harness can drag with the
   real pointer).
3. **Folder drops**: `shell_drop_path_kinds`, used by `drop-paths.ts`. The shell answers only for the paths of the
   last native drop; when it refuses, the shim leaves `webkitGetAsEntry()` to WebKit, as before.
4. **Eyedropper**: `shell_pick_color`, used by `eye-dropper.ts`. The shell refuses it in its test mode (the sampler
   takes the pointer), so the harness checks the shim against the stand-in only. Still to do: one pick by hand in a
   dev build (Settings > Appearance > Chat color, the eyedropper button).

Nothing new is open for the shell.

## Follow-ups

- Run the walk inside the real shell too: test mode, a driver through `SPIKE_EVAL_FILE`, and `shell_test_snapshot`
  in place of the host's snapshot. Do it once the shell embeds the current bundle: the debug shell of 22:39 embeds
  `web/dist` of 21:44, from before the scroll floor, the folder entries and the eyedropper. The shell is
  single-instance, so such a run must not overlap other workers' shell runs. It was not run here: the shell was held
  by another run the whole time.
- By hand, in a dev build: drag a sidebar agent row (in-page drag and drop), drop a folder on an agent's folders, and
  pick a colour with the eyedropper (Settings > Appearance > Chat color).
