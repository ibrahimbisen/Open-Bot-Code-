# Computer Use and remote desktop

## Computer Use

Computer Use is `cua-driver`, a third-party MIT binary, and CodeBot owns how it runs.
`cua-driver-runtime.ts` in the main process starts one long-lived `serve` daemon and holds it; each
provider CLI spawns its own short-lived `cua-driver mcp --socket` proxy against that daemon. All
screen capture, accessibility reads, and input posting happen inside the daemon, so the proxy's own
identity does not matter.

The daemon is spawned directly, and never through `open(1)` or `NSWorkspace`. macOS finds the
responsible process by walking up the launch chain, so a direct spawn puts CodeBot at the top of it
and the user grants Screen Recording and Accessibility to CodeBot rather than to somebody else's
helper. `CUA_DRIVER_EMBEDDED=1` tells the driver to stay on that path instead of relaunching itself
as its own application. Anything that launches the daemon another way breaks the attribution, which
is the reason the earlier Codex helper was replaced.

Startup calls `warmUp()`, which reads the state once and keeps the daemon only when both grants are
there. A user who granted them keeps the tools after a restart, and a remote request or a scheduled
task — neither of which opens a window — reaches them too. A user who granted nothing keeps no
process, and no prompt is raised either way: only using the driver asks for a grant. Every other
start is lazy, on a state read from the panel.

The control socket lives in the private per-user runtime directory, mode `0o700`, not in `/tmp`:
whoever reaches it can drive the whole desktop. It cannot live under `userData`, because
`sockaddr_un.sun_path` holds 104 bytes on macOS and an isolated development profile spends most of
them on the worktree hash. Windows uses a named pipe, which has no such limit; its name is random,
because Windows lets a second process add an instance to a name it can guess, and it is kept in the
profile so that it is random once rather than once per launch. The endpoint has to hold still: it
reaches each proxy as an argument, and the arguments are folded into the stored Codex tool
fingerprint, so a name that moves at each launch replaces every session after a restart. The command
has to hold still for the same reason: the packaged Linux build is an AppImage, whose resources are
mounted somewhere else at each launch, so there the proxies are given a link below the profile that
the runtime points at this run's driver.

One MCP entry reaches every provider. `CuaDriverRuntime.mcpServerConfig()` returns a config only
while the daemon runs, and `AgentService.enabledMcpServers()` appends it, which is the one function
Codex, Claude, and ACP all read. Two properties keep it there: the name is not in
`RESERVED_MCP_SERVER_NAMES`, which is a drop filter rather than a marker, and `workingDirectory`
stays empty, because ACP has no field for one, so an entry with one would vanish for ACP providers
with no error. Codex staleness needs no separate signal, because
`toolFingerprint` already folds the MCP entries and a changed fingerprint forces a replacement
session. `onMcpServerChanged` is what refreshes the agent runtimes, which deactivates every
stored provider session: the next turn starts a new one, which keeps the public thread and loses
what the provider held privately. So it reports two moments only — the entry appearing on a start a
user asked for, and the daemon dying under CodeBot. It is quiet for a grant given while the daemon
serves, which changes the state and not the tool set; for the startup warm-up, which settles the
entry the stored sessions already had; and for the stop at teardown, which happens at order 55,
before the agent service at 110, and would otherwise deactivate on every quit the sessions the next
run is meant to resume.

`capabilities.computerUse` is pushed by main from the daemon's own permission answer. It is no
longer probed from Codex `plugin/list`, which is why the capability now reports the same state for
every provider.

The driver is packaged, not downloaded on demand, so it is pinned in `native-runtime.lock.json` like
the other native runtimes rather than managed like a provider CLI. The pinned file list is an
allowlist: `scripts/install-cua-driver.ts` copies only the named paths and checks each digest, so an
upstream layout change fails the build instead of shipping a surprise file. Each installer carries
only its own target. On macOS `mac.signIgnore` keeps the vendor's Developer ID signature, because
re-signing under CodeBot's inherited entitlements would drop the Automation entitlement the driver
needs. A packaged build reads the copy under `resources/cua-driver` and nothing else, because the release
is pinned and signed against that build and an environment variable must not decide which program
drives the user's desktop; a release without the binary reports no driver. In a checkout
`resolveCuaDriver` also reads an override, an install directory and `PATH`, so a developer can point
`CODEBOT_CUA_DRIVER_PATH` at another build.

CodeBot draws the agent cursor in its own per-display overlays for every display layout. The
runtime starts `serve` with `--no-overlay`. The driver's overlay covers only the main display and
cannot follow a display connected after startup. Keeping cursor ownership in CodeBot lets the
highlight controller add, resize, and remove display overlays without restarting the daemon or
changing provider sessions. The tap removes the driver's own cursor tools (`set_agent_cursor_*`
and `get_agent_cursor_state`) from the tool list: with `--no-overlay` they change nothing on the
screen, and on macOS they refuse. `move_cursor` stays, because CodeBot draws its cursor at the
point of that call. A `click` or a `scroll` aimed at a window names a pixel of that window's last
`get_window_state` screenshot, not a desktop point. The tap keeps the `screenshot_width` of each
window from that answer and saves it with the point when the click passes. The cursor goes to the
window's top-left corner plus the point times the window width divided by that screenshot width,
as the driver computes it. A click that CodeBot cannot place (no `window_id`, a point in a `zoom`
image, or no screenshot width yet) removes the cursor. A window that is not in `list_windows` gets
no cursor.
The driver tells agents to act through `run_steps`, which runs its steps inside the daemon, so the
tap reads the steps of that call in order, each as its own call. A step without a window gets the
window of the batch or of the last step that named one, as in the driver. A step that names its
window only by `app` or `window` title removes the cursor, because only the driver resolves it.
The driver skips the reads between the steps of a batch and does one read at the end. The tap keeps
the `screenshot_width` of that end read (`observation.state` in the answer) as of a direct read.

On macOS, driver 0.52.9 keeps no screenshot frame after a read that ends in
`ax_window_unresolved`: the window exists, but no accessibility window claims it, as with Premiere
Pro. Every pixel action on that window is then refused as `window_never_read`, also in the
foreground, and a new full read does the same again (#14480, upstream trycua/cua#6755). A
screenshot-only read (`include_accessibility_tree: false`, `include_screenshot: true`) has no
accessibility result to fail, so the driver keeps its frame. The agent instructions name that read
on macOS. When a driver release with trycua/cua#8117 is pinned, the rule can go.

On a Linux desktop where the driver uses its X11 routes (an X11 session, or XWayland without
`CUA_DRIVER_RS_ENABLE_WAYLAND`) and no separate agent display is set, the tap sends every input
call in the foreground. Background input on X11 adds an XInput2 master pointer and keyboard that
driver 0.52.9 keeps until the X server exits, and while it exists Chromium and Electron windows,
CodeBot included, get no keys from the user's keyboard (#15359, upstream trycua/cua#7930). The tap
reads which tools take `delivery_mode` from the tool list, sets `delivery_mode: "foreground"` on
calls to those tools and on each `run_steps` step that names a mode, and leaves a request line that
it cannot parse, or that is too long, unchanged. It also removes `parallel_mouse_drag` from the
tool list, because that tool has no foreground route on X11. The agent instructions on that desktop
say that the app comes to the front for each action. `scripts/cua-driver-foreground-input-e2e.ts`
runs the real driver behind the tap on Xvfb and checks that typed text reaches an Electron window
and that no extra master device appears. When a driver release fixes trycua/cua#7930, the rewrite
can go.

iPhone Mirroring (`com.apple.ScreenContinuity`) drops the window routes of driver 0.52.9 on macOS 26,
and the driver answers `unverifiable` (#14837). A background click stamps the screen point, which
the mirror does not map to the phone (upstream trycua/cua#4920; #5492 changes this only on macOS 27).
A foreground window click is posted to the pid, and the mirror takes no pid-posted tap. Only the
desktop scope reaches it: a click and a scroll at a `get_desktop_state` point go through the global
HID queue, and a scroll first posts real `MouseMoved` events at the point. So the macOS agent
instructions name the desktop scope for iPhone Mirroring, with `bring_to_front` before each click
or scroll, because desktop input goes to the window in front. `get_desktop_state` captures only the
main display, so the agent first moves a mirror on another display there. The mirror samples
HID report state and misses a press shorter than one report, so the daemon gets
`CUA_DRIVER_CLICK_GAP_MS=60` on macOS, in place of the driver's 28 ms. oh-my-pi holds 60 ms and
mirroir-mcp 50 ms for the same reason. A longer hold also suits an `NSButton` tracking loop, which
the driver's own note says can miss a shorter one. When a driver release fixes the window routes,
the rule can go.

### Agent display on a server

A self-hosted server and the container start two Xvfb displays, and name the agent display in
`CODEBOT_AGENT_DISPLAY`. The agent display has a white root (Xvfb `-wr`), because remote desktop
shows a black root as if no video came. `xsetroot` gives it an arrow pointer, because the default
"×" of an empty display looks like an error, and `-noreset` keeps the arrow.

`scripts/hosting/codebot-desktop` starts Openbox on the agent display, with the configuration and
the flat light theme in `scripts/hosting/desktop/`. Before Openbox starts, `hsetroot` draws the
background: the dark color of the app (`#1a1a1a`) with the CodeBot logo (`desktop/codebot-logo.png`,
the lilac logo with a light name from `@codebot/brand`) in the center, at each display size. Without
`hsetroot`, the white root stays, because a dark screen with no logo looks like no video.

Windows get title bars, and a click focuses and raises a window. A right-click on the empty screen or
on a title bar opens a menu: Terminal (`lxterminal`), Files (`pcmanfm`) and the open windows. A
maximized window thus does not hide the menu. Openbox takes only Alt+Tab, Alt+Shift+Tab and Alt+F4;
all other keys and mouse actions go to the window, so Computer Use input arrives as before. The
configuration has one desktop and no iconify action, so nothing moves the windows of an agent out of
view. The script starts Openbox again when it stops, and exits when the display stops or when
Openbox fails 5 times in a row. When the `openbox` package is missing, it does nothing, so a server
with the old package list keeps the bare display.

Programs from the menu run as the service user, as the agents do, so the Terminal item gives a shell
as that user. Remote control of a computer gives this control on a desktop host too, and only the
roles that the owner permits in Server settings › Remote desktop can use input on the display.
Openbox and the menu programs get the OOM value (500) and the nice value (10) of agent processes, so
a build in that terminal does not take memory or CPU from main. The menu labels are in the Openbox
configuration and are not translated.

A boat hosted server names its desktop `:0`, and CodeBot
runs on an Xvfb display. Electron keeps its own `DISPLAY`: the built-in browser draws its tabs in
the CodeBot window, and under Xvfb a hidden view gives no capture and no clicks, so CodeBot cannot
only hide its window. On Linux, `agent-display.ts` sets `DISPLAY` to the agent display for the
driver daemon, for Sunshine, and in `agentEnvironment` for every agent process. The driver and
Sunshine open the display that `DISPLAY` names, so a screenshot, an input event and the remote
desktop stream all use the agent display, and a program that an agent starts opens there. The
per-display overlays are CodeBot windows, so with an agent display they are not started: nothing
draws the agent cursor or the rim there. `capture_screen` and `list_capture_sources` use Electron's
`desktopCapturer`, which sees only the CodeBot display, so with an agent display they are not
available, and agents take screenshots with the driver.

`codebot.service` holds the Xvfb displays too, and a stop signals each process of the unit at the
same time. An Xvfb that stops first ends CodeBot before it closes its database. So the unit's
`ExecStop` runs `codebot-hosted-server --stop`: it sends `SIGTERM` to CodeBot only, whose PID the
script writes to `$XDG_RUNTIME_DIR/codebot.pid`, and waits for it. Then it waits at most 10 s for
the main process of the unit, so that `xvfb-run` completes its `xauth remove`. An `xauth` that the
stop signal ended left the `~/.Xauthority-c` lock, and each later start failed after 20 to 40 s.
The start also removes these lock files when no `xauth` of the user runs. The container does not
need this: tini signals only CodeBot.

Because the driver draws no cursor, its motion styles do not apply. The renderer plays the driver's
`adaptive` style itself (`agent-cursor-motion.ts`, a port of the driver's `trajectory.rs`): a Fitts
min-jerk glide, or a wide swoop for a move over 900 points. The tap does not delay a request, so the
cursor shows where an action went, from 180 ms to about 1.1 s after the driver acts.

On macOS the daemon gets `CUA_DRIVER_KEEP_DISPLAY_AWAKE=0`, and CodeBot keeps the display awake
itself. The tap starts before the daemon, and the daemon gets the variable only when the tap listens:
without the tap, provider calls go to the daemon directly and CodeBot cannot see them, so the
driver's guard stays on. The driver's own guard holds `PreventUserIdleDisplaySleep` until 600 s after the last tool
call, and `end_session` counts as a call, so the display stayed on for up to 10 minutes after the
agent stopped, against the user's display sleep setting. The tap reports each provider tool call.
`ComputerUseDisplayAwake` (`computer-use-display-awake.ts`) then holds Electron's
`prevent-display-sleep` blocker, the same assertion, from each call. A `turn-completed` event
without `continues` releases it when no turn runs, so the hold stays between the turns of one task, and it is always released 600 s after the last call, as the driver's
guard was. A call outside a turn, such as background provider work, thus keeps the driver's hold
time, and the display never stays on longer than before. The guard exists because display sleep locks the
session, and a locked session gives Computer Use no windows and no input. CodeBot's own
`list_windows` reads for the highlight go to the daemon socket, not to the tap, so they take no hold.

Every copy CodeBot starts gets `CUA_DRIVER_RS_TELEMETRY_ENABLED=0` and
`CUA_DRIVER_RS_UPDATE_CHECK=0`. CodeBot ships the driver, so its vendor analytics are not something
a user chose, and CodeBot pins the version, so a release check could only offer an update CodeBot
would refuse.

## Remote desktop permission checks and live tests

`RemoteScreenGateway` owns setup checks and live-test session ownership. The optional
`remote-desktop-setup` Team API capability uses separate v4 adapter routes; released codecs remain unchanged.
Diagnostics contain host/account names and permission results and travel only to an authenticated member.
They do not include Sunshine credentials or screen content. The renderer opens macOS settings only through
fixed local IPC actions.

Sunshine checks its own macOS permissions and hosts the temporary native test panel. During a test, native
input is restricted to that panel and tagged for the test. The panel requires both the test tag and the
Sunshine process ID before recording a click or keyboard result. The gateway rejects additional sessions
and display switches during a test and closes the panel when its owning stream disconnects. It does not
interrupt another member's session to start a test.

Local tests use a temporary HTTP listener bound to `127.0.0.1`, without publishing the host or requiring an account. The same single-use viewer grant and cookie checks protect it. The gateway owns the listener and closes it with the test session; its lease expires after three minutes. Local test IPC can address only sessions created for this purpose.

A local video-only test can run without native diagnostics. Its viewer iframe is inert and excluded from keyboard focus; it does not start a native input test or report input success. Local loopback test cookies use HttpOnly, Secure and SameSite=None so the embedded viewer works across the app origin.

### Viewer permissions, power actions and recording

The remote control policy (`codebot-remote-control-policy-v1.json`) holds `viewerPermissions`: `control`, `clipboard`,
`fileTransfer` and `powerActions`. The defaults keep today's behavior (`powerActions` is off). The host reads the
setting at each request, so a change takes effect in running sessions. A session can also carry its own mask
(`RemoteScreenSessionRequest.permissions`); the effective permission is the host setting AND the session mask, and
every permission other than `control` also needs `control`.

`RemoteScreenGateway` enforces the permissions on the host for the routes it serves: `codebot-clipboard`
(both directions), `codebot-files/*` and `codebot-power` answer 403, and the paste, copy and file scripts are
not sent. Other code in the gateway asks `viewerPermits(sessionId, name)` (public) or `#viewerAllows(session, name)`.
Raw mouse and keyboard events do not pass the gateway: they travel over the WebRTC data channels between the viewer
and the Moonlight Web streamer. With `control` off, the host's injected script (`remote-desktop-viewer-actions.ts`)
blocks trusted input events in the viewer page, so this is not a boundary against a modified client. A hard
boundary needs a patch in the Moonlight Web streamer.

`POST codebot-power` with `{ "action": "lock" | "restart" }` runs a fixed OS command from
`remote-desktop-power.ts`: macOS `CGSession -suspend` or `pmset displaysleepnow`, and `osascript` restart; Windows
`LockWorkStation` and `shutdown /r /t 5`; Linux `loginctl lock-session` or `xdg-screensaver lock`, and
`systemctl reboot` or `loginctl reboot`. No command runs as root. When none works the route answers 501 and the
viewer shows "not available". The gateway writes a `power` audit event with the action name only. Ctrl+Alt+Del is
sent as key events from the viewer, only to a Windows host and only with `control`.

Recording runs in the viewer page: a `MediaRecorder` records the stream video element to WebM (512 MB limit), and
the page posts the file to the app, which saves it with a download.

A paste in the viewer puts the member's text on the host's clipboard, and then presses the host's
paste keys. Moonlight sends Cmd+V or Ctrl+V as keys and cancels them, so the browser fires no paste
event and the host pastes its own clipboard. The gateway adds `codebot-paste.js` to Moonlight's
`stream.html`. The script keeps the member's paste key from Moonlight, reads the paste event, and
posts the text to `moonlight/codebot-clipboard`. Both routes are under `moonlight/` because the
released Team API adapters forward only that family of viewer routes. The same viewer cookie or
WebRTC session check protects them, and the clipboard route refuses a request from another site.
At the paste event, the script presses the host's paste modifier, Cmd for a macOS host or Ctrl for
other hosts, and releases the member's other held modifiers except Shift. A Win or Super key
released with no key between would open the host's Start menu or Activities. After the upload, the
script presses V. Text that the host
already has from an earlier paste is not sent again, so a copy made on the host stays on its
clipboard. A host with no clipboard writer serves neither route.

A copy on the host goes the other way. `GET moonlight/codebot-clipboard` behind the same checks
starts `RemoteDesktopClipboardWatch` (`src/main/remote-desktop-copy.ts`), which reads the host's
clipboard text every 500 ms until the last session closes. A request with no `after` returns only
the current version, so the text that the host had before the session never leaves the host. A
request with `after=<version>` waits up to 15 s for a newer version and returns its text, or 204.
Text of more than 1 MiB is not sent, and text that a viewer pasted does not come back. The script
part in `codebot-paste.js` polls only after the parent window posts `clipboard-sync` with
`enabled: true`. It then posts each new text to that window's origin, and only while the viewer
page has focus. The desktop app enables it when Settings → App behavior → "Copy from remote
computers" is on (the default), and writes the text with `navigator.clipboard.writeText`. The
phone app and the local setup test do not enable it. Nothing logs the text.

Images use the same two routes. A paste of a PNG (`event.clipboardData.files`, no text) posts it to
`POST moonlight/codebot-clipboard` with `Content-Type: image/png`. The host accepts at most 20 MiB and
8192 by 8192 pixels, checks the PNG header before any decode, and writes it with Electron's
`clipboard.writeImage`; the SHA-256 of the last pasted image stops a second upload of the same image.
On the host side, `RemoteDesktopClipboardWatch` reads the clipboard image every 2 s (4 ticks), only
while the clipboard has no text, hashes the PNG and offers it as `{version, image: {bytes}}`. The script
fetches `GET moonlight/codebot-clipboard/image?version=N` and posts the Blob to the app page, which
writes it with `navigator.clipboard.write` on focus, as for text. An image that the viewer pasted does
not come back, and an image from before the session never leaves. A read or write of the clipboard that
fails (another program holds it) is tried 3 times, 33 ms apart (`retryClipboard`).

## File transfer from a viewer to the host

A member can send files to the computer that they control. Routes, all under
`moonlight/codebot-files/` (so the released Team API adapters forward them), need the viewer cookie or
WebRTC session header, refuse `Sec-Fetch-Site` other than `same-origin`, and exist only while the session
lives: `GET config`; `POST uploads` (JSON: `name`, `size`, `mtimeMs`, `sha256?`, `conflict`
`rename|skip`, `folderId?`, `relPath?`); `PUT uploads/<id>?offset=N` (`application/octet-stream`, at most
1 MiB, one chunk at a time); `GET uploads/<id>` (`receivedBytes`); `POST uploads/<id>/finish`;
`DELETE uploads/<id>`. The host decides the offset: a chunk at another offset gets 409
`offset_mismatch` with the true `receivedBytes`. A chunk counts only when all of its bytes arrived, so a
cut connection leaves the offset at the last whole chunk. Error bodies are `{code}` only.

The host switch is Settings > App behavior > "Receive files from remote viewers" (off by default); with it
off, `config` says `enabled: false` and every other route answers 403 `disabled`. Files land in
`~/Downloads/CodeBot Received`, a fixed root that the viewer cannot change. Data goes to
`<name>.codebot-part` (mode 0600, created with `O_EXCL`) next to `<name>.codebot-part.json`; at the end
the host syncs it, sets the modification time and links it to the final name (never replaces a file:
`name (1).ext`), then removes the part. A part of the same member, size and time resumes at its size.
Names pass `safeRelativeSegments`: no `..`, absolute, drive letter, UNC, control or Windows-reserved
names, no trailing dot or space, at most 200 bytes per segment, 1,024 per path, 20 levels. Each directory
on the way is checked with `lstat` (a symlink is refused), a dropped folder always gets a new top folder,
and part files open with `O_NOFOLLOW`. Caps: 4 GiB per file, 20 GiB and 5,000 files per drop, 50 GiB per
session, 3 open uploads per session, 1 GiB free space kept. Open uploads end after 15 minutes without a
chunk and when the session closes; at start the host deletes part files older than 24 hours. The audit log
gets `file-upload-start`, `-done` and `-failed` with the base name and size, never contents.

The app page cannot call these routes (the cookie belongs to the viewer origin). `codebot-paste.js`
holds a bridge (`remote-desktop-files-script.ts`): the app posts `file-fetch` messages with a path under
`codebot-files/`, the viewer page runs the `fetch` and answers `file-fetch-result`. The UI side is
`packages/ui/src/features/remote-desktop/`: `remote-file-transfer-client.ts` (queue, chunks, retries with
backoff, resume by asking `receivedBytes`, cancel), `remote-file-bridge.ts`, and `RemoteTransferPanel.tsx`.
A drop overlay covers the stream while files are dragged over it (the viewer page reports `file-drag`,
because the frame hides the drag from the app page), and a "Send file" button opens a picker. Folders
are read with `webkitGetAsEntry`. Not built yet: host to viewer download, a choice of receive folder,
the macOS quarantine flag, a toast for a too-large clipboard, files in the clipboard, compression.
`scripts/remote-desktop-files-e2e.ts` checks the routes through the real gateway.

The same script watches the stream. Moonlight's viewer says "connected" when the video track
arrives, before a frame, and neither Moonlight Web nor Sunshine can lower the rate during a stream.
On a connection slower than the stream, each lost frame makes the streamer wait for a full frame,
which the connection loses again, so the picture stays black or frozen (#11271). The script counts
the frames that the browser decodes (`framesDecoded` of Moonlight's peer connection). Sunshine
sends at least half the frame rate, also for a still screen, so no frame for 20 s is a stall, or
60 s before the first frame, as the viewer's own stream check waits. The script judges only while
the page shows, a peer connection is up, and the browser reports video. It then reports `error`
with a text that says the connection is too slow, and `connected` again when frames come back.
When Moonlight already reported its own error, such as for a host that stopped, the script stays
quiet, so that text stays and the quality does not change. In the desktop app and the browser, a
stall error in Auto quality also makes the streams of that server start at the 3 Mbit/s, 30 fps
step for the next 24 hours, so Retry shows a picture. The key holds
the server ID, because one viewer origin shows all joined servers. The phone app keeps the quality
from its menu. A Windows host lets Sunshine pick a hardware encoder, and some hardware encoders
(AMD AMF on some drivers) pass Sunshine's start probe but never send a frame that the viewer can
decode (#14210). When no frame came before the stall, the viewer is the only session of a Windows
host, and that host does not use the software encoder yet, the text says that the next connection
uses a different video setting, and the script sends `noPicture` with the `error` report. The host
then writes the `sunshine-software-encoder` marker, with an expiry 7 days later, in the runtime
state folder. Retry closes the only session, so the runtime stops, and the next Sunshine start
writes `encoder = software`. The expiry lets a host go back to the hardware encoder after a false
alarm, such as a slow link, or after a driver update. With more than one session, the host does not
change the encoder: another member may see a picture, and Sunshine does not restart for them.
`scripts/remote-desktop-no-picture-e2e.ts` checks this through the real gateway in a browser. The
host serves this script also when it has no clipboard writer, but then without
the paste part.

Stream quality. The desktop viewer has a quality menu: Auto (default), High, Balanced and Low. The
renderer keeps the choice for each server in `localStorage` (`codebot:remote-desktop-quality:v1`)
and adds it as `codebotQuality` to the viewer URL; the host's viewer page passes it on to
`stream.html`. The host gives the script the pixel size of the shared display (Electron size times
scale factor). Before Moonlight reads its settings, the script writes `bitrate`, `fps` and a custom
`videoSize` to `mlSettings`. High uses the display's own size, limited to 4K and to the viewer's
size in device pixels (not less than 1920 px on the long edge), at 60 fps and about 0.12 bit per
pixel (6 to 50 Mbit/s). Balanced is 1920 px, 60 fps, 10 Mbit/s. Low is 1280 px, 30 fps, 3 Mbit/s.
The script tells the parent the mode, size and frame rate (`stream-quality` message); the menu
shows only after this message, so a host without the script shows no menu. When the user picks
another mode, the parent sends `{ source: "codebot", type: "stream-quality", mode }` and the
script opens `stream.html` again with the new mode. Moonlight Web and Sunshine cannot change the
rate during a stream, so each change is a quick reconnect of the same session, as for a display
change.

In Auto, the script reads WebRTC statistics each second: decoded frames, packets lost and received,
freeze time, PLI requests and the round-trip time of the selected candidate pair. A second is bad
when no frame was decoded, loss is more than 5 %, the picture froze for 0.5 s, the decoder asked
for 2 or more key frames, or the round-trip time is more than 3 times its lowest value and more
than 250 ms. After 3 bad seconds in a row (and 2 s after the first frame), the script goes one step
down a ladder, or 2 steps when packets came but no frame decoded or loss is more than 15 %. The
ladder lowers the bitrate first, then the frame rate, then the size: native at 60 fps, half
bitrate, 30 fps, 1920 px at 4 Mbit/s, 1280 px at 3 Mbit/s, 1280 px at 1.5 Mbit/s. Before the
first frame, when packets come but no frame decodes for 10 s, it goes to the 3 Mbit/s step. It goes
one step up only after 45 s with no bad second, 80 % of the seconds good, and 5 s with no input
from the user. When a step up fails in 60 s, the next wait doubles, up to 10 minutes; 5 minutes
at a step resets it. The step and the wait stay in `sessionStorage` across the reconnects. Before
each reconnect the script sends `change` (`lower`, `raise` or `mode`), and the viewer shows the
reason in place of "Connecting". At the lowest step, or in High, Balanced or Low, a stall still
gives the error after 20 s. `scripts/remote-desktop-quality-e2e.ts` checks the steps through the
real gateway in a browser.

The same script also keeps keys from staying down on the host when the viewer runs on a Mac or an
iPad (#3766). macOS browsers often send no `keyup` for a key that is released while Cmd is held.
Moonlight then keeps the key down, and Sunshine repeats it 25 times each second until another key
goes down. The script sends a key pressed with Cmd as a tap: Moonlight gets the real `keydown`, and
then a `keyup` at the next task. When Cmd is released, the script releases each other key that it
still sees as held. When a held key goes down again without `repeat`, the script releases it
first, so the new press reaches the host. A held Cmd shortcut still repeats, because each browser
repeat is another tap. The script reads only trusted events and runs after the paste part, so the
paste key keeps its path. Other viewers do not change.

On Linux, the gateway accepts only an X11 session (`DISPLAY` set, no `WAYLAND_DISPLAY`, and
`XDG_SESSION_TYPE` not `wayland`). Sunshine then runs with X11 capture and software encoding, and
sends input through XTest, so a hosted server under Xvfb needs no uinput device and no extra
capability. On a server with an agent display, Sunshine runs on that display (see
[Agent display on a server](#agent-display-on-a-server)). Linux has no permission checks: an X11 session is ready.

### Sound

Earlier runtimes had no sound: the CodeBot patch took out Moonlight Web's audio
pipeline, and Sunshine ran with `stream_audio = disabled`. The first runtime commit gave no reason.
Now the patch keeps the WebRTC audio track (Opus) and the viewer's `<audio>` player. The WebSocket
transport stays out. `SunshineMoonlightRuntime` turns Sunshine audio on only when the installed
viewer has `static/stream/audio/audio_element.js`, so an older runtime does not capture sound that
it cannot send. The viewer asks Sunshine to keep playing the sound on the host (`play_audio_local`),
so a session does not mute the host's speakers or change its default output device. Sunshine
captures the sound as follows:

- macOS 14 or later: a Core Audio process tap. macOS asks once for "System Audio Recording"
  permission for Sunshine. No virtual audio driver is necessary. On older macOS there is no sound.
- Windows: a WASAPI loopback of the default output device.
- Linux: the monitor of the default PulseAudio or PipeWire sink. A server with no sound server has
  no sound.

When the capture fails, Sunshine streams without sound and the picture does not change. When the
audio track arrives, the viewer posts `viewer-audio` to the app. The app then shows a sound button
and posts `{ source: "codebot", type: "audio", muted }` to the viewer. The button and Settings ›
Notifications › "Remote desktop sound" change the same choice on this computer
(`remote-desktop-sound-preference.ts`). Sound is on by default. A released app does not send the
message; its viewer then plays sound after the first click in the viewer, as Moonlight Web does.

### Host controls

The host owner chooses in Server settings › Remote desktop which roles may start a session
(`owner`, `admins` or `members`; `members` by default) and whether the person at the computer must
allow each session. The section shows for the local server on every platform; the client setup
steps in it stay macOS only. `remote-control-policy-store.ts` keeps both settings in a JSON file in
userData, as the Private network setting does. The route checks the role on `sessions`, `setup`,
`test` and `display`: a new display restarts every open stream.

`remote-control-question.ts` asks with a sheet on the main window. A request is refused when
nobody allows it in 30 s, when a revoke or Stop all ends it, or when a client on a direct HTTP
connection drops it. A WebRTC client has no cancel frame, so its question stays until an answer or
the 30 s end. A released desktop client on direct HTTP stops waiting after 15 s. After Allow, the
runtime can take seconds to start; a revoke or Stop all in that time also refuses the request. A
host with no window refuses every session while the question is on. Both refusals are a 403 with a
localized message and no code: every released protocol rejects an error code it does not know.

The gateway's audit events show the sign: a notification at the first stream of a remote session,
and the tray item with the member's name and **Stop all remote control** while the session exists.
A session that a client leaves without a close stays until it is closed, revoked, or its team
session ends. A local test session does not count.

An extra server on the same computer (`local-server-child.ts`) runs its own gateway with its own
policy file and no question, tray or notification. Its members are not covered by the desktop's
settings.

### Remote desktop on the phone

The mobile app shows the host's own Moonlight Web viewer, as the desktop app does
(`apps/mobile/src/features/remote-desktop`). The viewer is code from the host, so it runs in a
plain `react-native-webview`, not in an Expo DOM component: the web view has no `onMessage`, loads
only its loopback address, and cannot call the app. The app calls the page with `injectJavaScript`.

- `modules/remote-viewer-proxy` is a native HTTP and WebSocket server on `127.0.0.1` (Swift and
  Kotlin). It answers 404 to a path without the session's random token and reads only HTTP and
  WebSocket frames. `viewer-proxy.ts` sends each request to the host as a Team API request, and
  rewrites `/v1/remote-screen` in HTML and JavaScript as `RemoteViewerProxy` does on desktop. It
  takes only the routes of its own session.
- The viewer's signaling socket goes over the peer's desktop channel. The hidden peer page
  (`remote-desktop-relay.ts`) relays it with the `remote-stream-v1` frames; the browser live view
  reads the same channel and leaves frames of other streams alone.
- The proxy reads the viewer's `viewer-state` reports on their way to the host, so the screen
  knows when the first frame arrives (the desktop's 60 s limit) and whether the video is direct or
  relayed. A failure report does not close the page: after a display change the host closes the
  stream socket with 4410, and the viewer loads again by itself. During a display change the screen
  says "Switching to <display>…" and keeps the old stream's end report. It shows that report, or a
  switch failure, only when the new stream shows no picture within 30 s.
- The app's page script sets Moonlight's `mlSettings` before the page starts: H.264, a stream no
  wider than 1920 px (Fast, 120 fps, 20 Mbit/s; Smooth, 60 fps, 10 Mbit/s) or 1280 px (Data saver,
  30 fps, 3 Mbit/s), and Moonlight's `mouseRelative` (Trackpad mode) or `pointAndDrag` touch mode.
  Sunshine on macOS captures no faster than the display, so Fast sends more frames only from a
  display of 120 Hz or more. The script also puts the app's background in place of Moonlight's blue
  page, which is a `body::before` layer, and hides Moonlight's stats overlay.
- Connection stats is a sheet. While it is open, the page posts Moonlight's stats once a second to
  `moonlight/codebot-phone-stats`. The proxy answers that one path itself and sends it to no host,
  so the page gets no other way to reach the app. Moonlight's WebRTC values named "…Ms" are running
  totals in seconds, so the sheet shows the time per frame from the change between two samples. Copy
  in the sheet's header copies the shown values and Moonlight's raw values.
  CodeBot's patch hides Moonlight's sidebar, so the app adds a key bar above the phone keyboard.
- Typing sends `keydown` and `keyup` of a US keyboard to the document, as the paste script does.
  Sunshine on macOS does not type text ("Unicode input not yet implemented for MacOS"), so only a
  character with no key goes through Moonlight's `sendText`, which Windows and Linux hosts type.
- Zoom is a transform of Moonlight's `.video-stream` element. That element is `position: fixed`, so
  a transform of a parent would move it out of view. Moonlight's page animates every transform for
  0.25 s, so the script turns off the video's transition: each pan step reads the video's place,
  and a place in mid-animation made the view drift. Moonlight maps a touch through the video's
  bounding box, so a touch lands where the finger is.
- Trackpad mode is Moonlight's `localCursor` touch mode: the finger moves the pointer as on a
  trackpad, and Moonlight sends the pointer's position, so the page knows it. While zoomed in, the
  view follows the pointer when the pointer moves near an edge or under the app's bars. A view that
  the fingers moved away from the pointer stays there until the pointer moves. Moonlight's own pointer drawing is hidden, because
  the computer's pointer is in the video. A pinch zooms and moves the view with the fingers; three
  fingers move the view. For a gesture that the view takes, the script calls Moonlight's
  `onTouchCancel`, so a finger that Moonlight saw first does not click. At any zoom, a two-finger
  drag scrolls the computer and a two-finger tap right-clicks.
- Before a session the phone asks for Face ID, Touch ID or the phone unlock. It ends the session
  when the app leaves the foreground, covers the screen in the app switcher, keeps the phone awake,
  and sets `FLAG_SECURE` on Android.

### Codex tool approvals

Codex saves an “Always allow” tool decision only when the MCP server is in a file-backed
configuration layer. A thread configuration alone does not satisfy this check. Before starting or
resuming a thread with Computer Use, CodeBot registers `computer_use` in the Codex user
configuration through `config/batchWrite`. The new entry contains only a placeholder command
(`codebot-mcp`) and `enabled = false`. The write uses the user layer's version, and an existing entry is left unchanged.
CodeBot does not save the driver socket, environment, or credentials in that entry.

The thread configuration enables the running driver and supplies its current command, arguments,
and environment. It also carries the saved per-tool settings, including `set_value.approval_mode`.
Saved tool settings are also in the session fingerprint. When an approval changes, the next turn
replaces a loaded provider session that holds the old policy.
An agent with Full access does not ask: CodeBot accepts each Computer Use tool consent once and
saves nothing, as it does for other MCP tools. A Workspace only or Ask first agent shows the card,
and Codex keeps "Always allow" per tool and per provider account.
When Computer Use is off for the agent or the driver is unavailable, the thread keeps the saved
entry disabled. A registration failure stops the thread with steps to repair the configuration or
turn off Computer Use. The application-access questions from the driver still use their existing
approval flow.

### Codex's own Computer Use

Codex loads its bundled Computer Use plugins by default (`computer-use@openai-bundled`, which starts
`node_repl` and `cua_node`, and `unified-computer-use@openai-bundled`). A session without Computer
Use sets `plugins.<id>.enabled = false` for both in the thread configuration: an agent with the
setting off, or a task thread beside the agent's own chat. Routine and channel threads keep the
agent's setting. The thread value wins over the
user's own Codex file. Codex (0.160 to 0.170) does not read `features.computer_use`, so CodeBot does not use it.
A loaded session keeps the plugins of its start, so the session fingerprint has a value for a
session without Computer Use. The next turn replaces a session from before, and a session whose
setting changed, with the usual handoff.

Every Codex session also sets `plugins.<id>.enabled = false` for Codex's bundled browser plugins
(`browser`, `chrome`, `chrome-dev` and `chrome-internal`, all `@openai-bundled`). These plugins need a
browser access host that only the ChatGPT desktop app gives to the sessions that it starts. In an
CodeBot session, each call fails with "The browser access host is unavailable" (openai/codex#57641).
Agents use the CodeBot browser, or the user's Chrome through the CodeBot extension. The value does
not change, so it is not in the session fingerprint: a resumed session gets it, and no session is
replaced.
