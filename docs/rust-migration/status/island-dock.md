# Dynamic Island, agent dock and browser Picture in Picture in the Tauri shell (ISLAND-DOCK)

Plan item S11: "dynamic island/dock windows (re-do with Tauri windows)" and browser Picture in Picture.

## Summary

- Off by default. `CODEBOT_TAURI_OVERLAYS=1` turns it on (values `1`, `true`, `on`, `yes`). While it is off, the shell
  does not take the channels and the renderer keeps the preview mock, as before. The Electron app is not changed.
- The pages are the existing SolidJS surfaces, unchanged: `src/renderer/src/helper.tsx` mounts
  `dynamic-island-window.tsx` and `agent-dock-window.tsx`; Picture in Picture mounts `browser-pip.tsx` and
  `browser-pip-controls.tsx`. The main window's own `DynamicIslandProvider`, `AgentDockHost` and settings tabs publish
  to Rust through the real preload groups (`window.codebot.dynamicIsland`, `.agentDock`, and the five Picture in
  Picture calls of `.browser`), bundled with the Tauri shim.
- Rust: `crates/tauri-shell/src/overlays/`. The controllers (`island.rs`, `dock.rs`, `pip.rs`) are plain state
  machines over a `Host` trait, so the Electron logic is tested without windows (`host::fake::FakeHost`).
  `tauri_host.rs` is the Host over Tauri windows. Every call runs on the main thread through one job queue
  (`Overlays::run`): a window event that AppKit sends while a job moves a window waits for that job.
- Native glue in new files: `macos.rs` (objc2), `windows_os.rs` (windows 0.61), `linux.rs` (gtk 0.19, gdkx11, x11-dl).

## Files

| File | What |
| --- | --- |
| `src/overlays/mod.rs` | Flag, channel list, sender checks, job queue, setup, display watch, critical-action dedupe, test hooks |
| `src/overlays/contract.rs` | Input checks of every channel (the `packages/contracts` rules and limits), island preference file v1-v3 |
| `src/overlays/geometry.rs` | Placement maths: notch sizes, island bounds, dock bounds and drag, Picture in Picture bounds |
| `src/overlays/host.rs` | `Host` trait, `OpenSpec`, `Timer`; `FakeHost` for the tests |
| `src/overlays/island.rs` | `DynamicIslandWindowController` |
| `src/overlays/dock.rs` | `AgentDockWindowController` |
| `src/overlays/pip.rs` | `BrowserPictureInPicture` |
| `src/overlays/pointer.rs` | `PointerForwardingGate` (Windows) |
| `src/overlays/screens.rs` | Tauri monitors to Electron `Display` (logical work areas, ids, internal display) |
| `src/overlays/tauri_host.rs` | Window options, show, focus, shapes, zoom, events, haptics, timers |
| `src/overlays/macos.rs` | NSPanel class swap, levels, Spaces, key rules, mouse forwarding, haptics, displays, report |
| `src/overlays/windows_os.rs` | Tool window, no-activate, topmost keeper, window regions, internal displays |
| `src/overlays/linux.rs` | X11 type hints, input shape (XFixes), `_NET_ACTIVE_WINDOW`, sticky, XWayland markers |
| `capabilities/overlays.json` | Windows `island-*`, `dock-*`, `pip-*`: `core:default`, `core:window:allow-start-dragging` |
| `web/src/overlays/groups.ts` | The real preload groups for the three features (only when the shell has them on) |
| `web/src/overlays/surface.ts` | Page of an overlay window (`?surface=`), island context menu, Picture in Picture document |
| `web/src/overlays/pointer-forward.ts` | Synthetic pointer events for the Windows pointer gate |

Shared files, edits marked `ISLAND-DOCK`: `src/main.rs` (module, channel dispatch, setup, Linux start),
`Cargo.toml` (target dependencies), `web/src/main.tsx` (overlay groups in the mock, `?surface=` start).

## Parity table (Electron behaviour -> Tauri status)

Status: **done** = ported and tested (unit test with `FakeHost`, or the screenshot run on this Mac);
**compiled** = ported, cross-checked for the target, not run there; **gap** = not the same yet (see Gaps).

### Dynamic Island window (macOS first)

| Electron behaviour | Tauri | Status |
| --- | --- | --- |
| `type: "panel"`: NSPanel, non-activating (`NSWindowStyleMaskNonactivatingPanel`, `_setPreventsActivation:`) | Tao's `TaoWindow` is switched to `CodebotOverlayPanel` (NSPanel subclass, no ivars; class swap after an instance-size check, as tauri-nspanel does) | done (report: `class`, `isPanel`, `nonactivatingPanel`) |
| `setAlwaysOnTop(true, "status")` | `NSStatusWindowLevel` (25) | done (report `level`) |
| `setVisibleOnAllWorkspaces(true, {visibleOnFullScreen})`, `hiddenInMissionControl` | CanJoinAllSpaces + FullScreenAuxiliary + Transient | done (report `collectionBehavior`) |
| `hidePanelFromWindowSwitchers` (subrole AXFloatingWindow), `excludedFromShownWindowsMenu` | same calls | done |
| `transparent`, `backgroundColor #00000000`, `hasShadow: false`, `frame: false` | `transparent(true)`, clear background, `setHasShadow(NO)`, no decorations; page CSS `:root[data-surface]` transparent | done (screenshot) |
| `focusable: false`; key window only while the page wants the keyboard (`setFocusable(wantsKeyboard)`) | `canBecomeKeyWindow` answers from `set_key_allowed`; `canBecomeMainWindow` NO | done |
| Click-through with forwarding (`setIgnoreMouseEvents(true, {forward: true})`) | `ignoresMouseEvents` + NSEvent global/local monitors that send `mouseMoved` to the WKWebView while the pointer is over the window (and one move on leave) | done (unit), screenshot run hovers with JS |
| `showInactive` on ready, `moveTop` | `orderFrontRegardless` without activation | done |
| `skipTaskbar`, `minimizable/maximizable/fullscreenable: false`, `resizable/movable: false` | same builder options; no drag region in the island CSS | done |
| `setZoomMode("isolated")`, deny new windows, trusted navigation only | per-window zoom, `on_new_window` Deny, `on_navigation(trusted_url)` | done (unit) |
| Context menu "Hide Dynamic Island" (not on editable fields) | `contextmenu` in `surface.ts` -> `shell:overlays-context-menu` -> native popup; item turns the island off (and the Linux XWayland marker) | done; text from the catalog (test) |
| Blur collapses the island (`setInteractive(false)`) | `Focused(false)` -> `on_blur` | done (unit) |
| `move` event puts the window back | `Moved` -> `on_moved` | done (unit) |

### Dynamic Island placement

| Electron behaviour | Tauri | Status |
| --- | --- | --- |
| One window per display (main display, or every display with `additionalDisplaysEnabled`) | `target_displays`, labels `island-{displayId}-{n}` | done (unit) |
| Notch size: recognised notched MacBook sizes (built-in display), `notch-width`/`notch-height` query | `notch_size_for_display` (same table) | done (unit: every known size, scale factors, external displays) |
| Fallback without a notch: `display=island` pill below the menu bar | same query and bounds | done (unit) |
| `screen` bounds for panels, `work-area` for others; compact height from the height percent; hover room | `island_window_bounds`, `island_compact_height` | done (unit) |
| Width and height percent (20-130, 75-125, step 5) | `ISLAND_WIDTH_PERCENT`, `ISLAND_HEIGHT_PERCENT` | done (unit) |
| `setInteractive(interactive, keyboard, reveal)`: expand, keyboard return to the window that had focus, collapse after 700 ms | same state machine; timer `IslandCollapse` | done (unit), expanded screenshot |
| `dynamic-island:geometry` sent on load and when the notch size changes | `on_loaded`, `remember_notch_size` | done (unit) |
| Display added/removed/metrics changed, `powerMonitor` resume | 1 s display watch (signature of all displays) and a wake gap of more than 5 s | done (unit for the signature) |
| Multi-display ids | CGDirectDisplayID on macOS (same as Electron); FNV hash of the monitor name elsewhere | done (macOS), compiled (others) |

### Dynamic Island IPC and preference

| Electron behaviour | Tauri | Status |
| --- | --- | --- |
| `get-preference` (main or island), `set-preference` (main), `publish-presentation` (main), `get-built-in-display-geometry` (main), `get-presentation`/`perform-action`/`perform-haptic`/`set-interactive`/`set-input-region` (island), `open-browser-takeover` (chat windows), `set-xwayland` (main) | same channels, same sender rules and rejection texts | done (unit, run: island `get-presentation` from main is rejected) |
| Input checks (`packages/contracts`: limits, modes, ids, rects) | `contract.rs` | done (unit) |
| Preference file `codebot-dynamic-island-preference-v1.json` (v1, v2 migration, v3), atomic write, defaults (on in production, off in development) | same file name and format, `prefs::write_json_atomically` | done (unit) |
| Preference and presentation pushed to every island window; presentation dedupe | same | done (unit) |
| Haptic: `NSHapticFeedbackManager` alignment, two taps 40 ms apart, 300 ms throttle | same | done (macOS) |
| Critical actions (answer prompt, respond approval, ...): one run per key, main window first | same dedupe; the agent service is not in the Tauri shell yet, so they fail with `error.app.notReady` (as Electron does before its services start) | gap (backend) |
| Other actions: open agent/settings/takeover in the main window, presented | `route_action` + `present_main_window` | done (unit) |

### Agent dock

| Electron behaviour | Tauri | Status |
| --- | --- | --- |
| Window: panel, `floating` level, `keepPanelThroughAppHide` (`setCanHide(NO)`), transparent, no shadow, not focusable | same (`NSFloatingWindowLevel`, `setCanHide:NO`) | done (report) |
| Size 502x640 at zoom 1.4 = 703 wide; size percent 70-140 as zoom | `dock_window_bounds`, `set_zoom` | done (unit) |
| Displays: window (follows the main window: moved, resized, full screen), primary, all (max 16), one display | `target_displays`, `follow_main_window` | done (unit) |
| Edge left/right, offsets per display (renamed displays keep their offset), drag start/move/end and `agent-dock:moved` | `fitted_dock_bounds`, `dock_drag_offset`, `drag` | done (unit) |
| `set-extent` (panel: window fitted to the content), `set-input-region` (X11 shape), `set-interactive` (keyboard, pointer through) | same | done (unit) |
| Actions: send/start-thread (deduped per key), open agent/thread/channel/settings/browser takeover in the main window, chat owner and `close-chat` when the main page reloads | same; send/start-thread fail with `error.app.notReady` (no agent service) | done (unit), gap (backend) |
| Renderer crash: reopen at most 3 times a minute | `on_renderer_gone` | gap (Tauri has no renderer-gone event; logic tested) |
| Voice (`agent-dock-voice.ts`) | same renderer code; WKWebView `getUserMedia` (wry grants media capture; `NSMicrophoneUsageDescription` and the audio-input entitlement are in the shell's plist) | done (renderer); transcription is the preview mock's |
| `list-displays` | same (`AgentDockDisplayInfo`) | done (unit, run) |
| Settings tabs (`SettingsDynamicIslandTab`, `SettingsAgentDockTab`), `agent-dock-preference.ts` (localStorage), `AgentDockHost.tsx` | unchanged renderer code in the main window, through the real groups | done |

### Browser Picture in Picture

| Electron behaviour | Tauri | Status |
| --- | --- | --- |
| Window: not a panel, `floating` on macOS, all Spaces without full screen (macOS), resizable, min 300x220, `#111415`, title "OpenBot Code Browser", shadow | same builder options | done (report, screenshot) |
| Saved bounds clamped to a work area, else beside the main window | `pip_bounds` | done (unit) |
| Page and hover controls (two web views) | one web view: page plus a 30 pt controls layer (`surface.ts`) | done (screenshot) |
| Hover poll 150 ms toggles `browser-pip-window-hover` | same | done (unit) |
| `open`, `close`, `dock`, `hide`, `browser:picture-in-picture-event` (bounds, docked, hidden) | same | done (unit, run) |
| Live view (`view=live`, `clipboard=1`) | same query | done (unit) |

### Windows and Linux

| Electron behaviour | Tauri | Status |
| --- | --- | --- |
| Windows: `type: "toolbar"` (WS_EX_TOOLWINDOW), WS_EX_NOACTIVATE while not focusable, `showInactive` | `windows_os.rs` | compiled |
| Windows: `WindowsTopmostKeeper` (every 2 s, back above a shown normal window, cloaked windows skipped) | `keep_topmost` (DWMWA_CLOAKED) on the `Topmost` timer | compiled |
| Windows: `PointerForwardingGate` (50/250 ms poll, 16 ms while forwarding) | `pointer.rs` + `pointer-forward.ts` synthetic events | done (unit), compiled |
| Windows: internal display (`QueryDisplayConfig` output technology) | `internal_display_names` | compiled |
| Windows/Linux `setShape` | `SetWindowRgn` / XFixes `ShapeInput` | compiled |
| Linux X11: `type: "dock"` (`splash` for the dock on Hyprland), focusable then not, `setVisibleOnAllWorkspaces` on show, `forceActivateX11Window` | `linux.rs` (GDK type hint, stick, `_NET_ACTIVE_WINDOW` source 2) | compiled (see Gaps) |
| Linux Wayland: no island and dock (`dynamicIslandUnavailable`); XWayland markers restart under X11 | `window_kind() = None`; markers and `GDK_BACKEND=x11` before GTK starts | compiled (see Gaps) |


TESTS_AND_RUN

GAPS
