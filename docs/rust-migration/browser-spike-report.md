# WP5 browser spike report (decision D1 input)

Measured on one Mac: Apple Silicon, macOS, 8 GB RAM, Chrome for Testing 158.0.8127.107 (mac-arm64), 2026-12-08.
Windows and Linux were NOT run (no hardware); see "Untested". Code: `crates/browser-spike` (measurement code, not production).
Run it: `spike fetch | check | diff | perf | soak <minutes>` (build with the shared heavy lock; data lives in `/Users/ibrahimbisen/CodeBot/browser-spike/`).

## Verdict

GO for "downloaded Chromium + CDP from Rust + screencast pane" on macOS. Every operation worked, with no CDP crate needed
(own ~100 line async client over tokio-tungstenite). The costs are disk size (larger than the plan assumed) and memory.
Windows/Linux remain to be proven, but nothing found so far is platform specific.

## Numbers (macOS)

| Item | Result |
| --- | --- |
| Download | 191 MiB zip, 6 s on this link; extracted install 375 MiB (plan assumed ~150 MB: wrong) |
| Hash pinning | SHA-256 pinned in `download.rs`; Google publishes no hashes, so the pin was recorded on first download (`fetch --record`). A mismatch deletes the file and fails. |
| Cold start | first launch after extract: 1.5 s to DevTools port, 2.4 s to a loaded page (Gatekeeper/disk cache). Warm: median 216 ms to DevTools, 553 ms to loaded page (fresh profile each time). |
| Profile size | 2 MiB after one visit |
| Profile persistence | cookie (max-age) and localStorage survived Browser.close and relaunch with the same `--user-data-dir`. |
| Proxy per profile | `--proxy-server` per launch: profile A saw "proxy-A", B saw "proxy-B", a no-proxy profile could not resolve the host. Authenticated proxy: 407 then `Fetch.authRequired` + `Fetch.continueWithAuth` worked (7 challenges, page loaded). Note `--proxy-bypass-list=<-loopback>` was used so localhost is not bypassed. |
| Navigate | load event in ~0.3 to 0.5 s for local fixtures |
| Snapshot | 15-55 ms per fixture, 38 ms median on a 260-item page (200 element cap hit). The TS code via bun: 75-266 ms per run including bun start (not comparable, startup dominated). |
| Screenshot 1280x800 | JPEG 34 ms (37 KiB), PNG 50 ms (58 KiB) headless; headful 51/67 ms |
| Screencast | 60 fps raw from Chromium on an animated page (jpeg q60), 5 KiB/frame at 1280 wide, 2.8 Mbit/s. Through the app's 33 ms pacer rule about 25-27 fps in my crude simulation (a real pacer holds and re-emits, so ~30). Headful: same. |
| Input latency | CDP ack of a key event 1.1 ms median; key to next screencast frame arriving in Rust 13 ms median (p95 17); click to next frame 14 ms (p95 16). This excludes network to the UI and JPEG decode in the pane. |
| Memory | browser process tree RSS 690-720 MiB with 1-2 tabs (ps RSS double counts shared pages, so real use is lower). Soak: 900 MiB at start, ~1.8 GB with continuous tab churn plus screencast, then 1.6 GB at the end. Not a steady leak over 10 min but heavy on an 8 GB machine. |
| Soak (10 min, not 30) | 699 iterations of open tab, navigate, snapshot, click, screenshot, close, plus a continuous 49 fps average screencast on a second tab. 0 errors. 19 processes steady. After close: 0 leftover processes. |

## Snapshot diff against the real TS code

`tools/ts-snapshot.ts` runs the real `collectBoundedSnapshot` from `src/backend/browser-cdp-snapshot.ts` (via bun) against the same
page in the same Chrome; the Rust port output is compared field by field (role, name, description, tag, value, states, disabled, text, truncated; refs/bounds/frame ignored).
10 fixtures in `crates/browser-spike/fixtures/` (form, links, hidden, aria roles, shadow DOM, iframe, 260-item list, offscreen, states/dialog, canvas/svg).

Result: 9 of 10 identical. Differences (2, one fixture):
- 06-iframe: the TS code lists the same-origin srcdoc iframe's button and text twice (once from the main-world traversal of `contentDocument`, once from a separate frame context, because the frame's security origin differs from the parent file origin). Rust gives 2 elements, TS 3. Likely a TS quirk on `file://` pages; real http pages should be checked.

Not ported (so not diffed): cross-origin frame contexts, the drawn-only fallback pass for canvas-only pages, the card scrub, the ref scheme, bounds. JS string slicing counts UTF-16 units, Rust counts chars (could differ on emoji at the 500/2000 limits).

## Platform notes (untested)

- Windows: pin `win64` zip exists in `pin_for_host` with hash `UNRECORDED`; `ps`-based RSS and process listing in `launch.rs` need a Windows version (`tasklist`/Job Objects; use a Job Object to kill the tree). Same CDP, same flags. Should be fine.
- Linux: pin `linux64` exists, hash unrecorded; Chrome needs user namespaces or `--no-sandbox` in containers; ARM64 has a build too. Screencast needs a display or headless.
- Headful on mac: the window appears on screen; a hidden or offscreen window mode was not tested (the app would use headless or an offscreen window plus screencast).
- First-run Gatekeeper/SmartScreen for a downloaded browser: files fetched by the app itself carry no quarantine flag on mac, so no prompt was seen. Windows SmartScreen untested.

## Alternatives (not measured, from general knowledge, unverified)

- CEF via cef-rs: true embedding (native child view) and no streamed pane; but the CEF framework is also ~250-300 MB on mac, ships inside the installer (big again), cef-rs is young, windowing glue per OS is on us, and CEF lags Chrome security releases unless we rebuild. CDP is available. Not recommended unless a streamed pane proves unacceptable.
- WebView2 with CDP only (Windows): runtime is preinstalled on Windows 11, so zero download; `CallDevToolsProtocolMethod` gives CDP incl. screencast; per profile user data folders and proxy via browser arguments. Windows only, so it cannot be the only answer; usable as a Windows optimisation later.
- Keep Electron only for the browser: defeats the size goal.

## Recommendation for D1

Adopt downloaded Chromium + CDP + screencast pane as the default. Budget 375 MiB on disk (cache it outside the installer, offer cleanup), and plan for ~1 GB RAM per active browser. Next, before committing: run the same spike on Windows and Linux, record their hashes, and test the UI side (JPEG decode in the pane, mouse/keyboard mapping, resize, IME). Optionally trim the install (locales, unused components) to cut disk size.
