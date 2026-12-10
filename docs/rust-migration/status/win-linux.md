# Windows and Linux readiness (WIN-LINUX)

Scope: the Rust workspace (`crates/*`) type-checks for Windows and Linux, and CI builds and tests it on
`windows-latest`, `ubuntu-latest` and `macos-latest`. Nothing here ran on a real Windows or Linux machine: this Mac
can only type-check (`cargo check --target`), and CI runs only after the user pushes `rust-rewrite`.

## Handoff (2026-12-10)

Done:
- rustup targets `x86_64-pc-windows-msvc` and `x86_64-unknown-linux-gnu` are installed (`rustup target add` worked).
- Full workspace type-check for both targets (`--all-targets`, all 39 crates). Errors filed to their owners in
  `integration-health.md` (WIN-LINUX entries, 2026-12-10). No crate without a stream had an error, so WIN-LINUX
  changed no Rust code.
- CI: `rust.yml`, `rust-contracts.yml` and `rust-shell-package.yml` changed (commits 6d0eb376f, 28669d5ad and
  the one that adds this line).
  `release.yml` is untouched. No workflow uses a secret.

Next steps, in order:
1. Owners fix the Windows errors (below). Then rerun the Windows check (command below) and file anything new.
2. Push `rust-rewrite` (the user). Read the first CI run of `Rust` (Windows and Linux jobs), fix or file each
   failure. Expect small fixes: these jobs never ran.
3. When a platform's `test` job is green once, remove `experimental: true` for it in `rust.yml` (two places:
   `test` and `stage`), so a red run blocks again.
4. Check the installers of `rust-shell-package.yml` (it starts by itself on the first push that adds this version,
   see below): NSIS, AppImage and deb. They are unsigned.
5. Real runs on the machines: start the app on Windows (Windows PC from HANDOFF.md, needs the user's setup) and on
   Linux (WSL2 or a VM). Type-checks and unit tests do not cover windows, tray, WebView2/WebKitGTK, key store or
   single instance.
6. Windows code signing (no certificate secret yet) and the Linux packages in `release.yml` (not in scope here).
7. Velm on Linux: HANDOFF decision "Mac + Windows first, Linux later". `codebot-velm-host` compiles on Linux and
   does not start velmd there.

## What type-checks, per target

Checked on 2026-12-10 against the shared tree (`cargo check --workspace --all-targets --target <t> --locked
--keep-going`, lane 4).

| Crate(s) | Windows (`x86_64-pc-windows-msvc`) | Linux (`x86_64-unknown-linux-gnu`) |
| --- | --- | --- |
| 34 crates: account, app-services, bridge, browser, browser-spike, catalog, claude, cloud-sync, connectors, contracts, db, host, host-admin, line-json, local-server, messaging, messaging-app, migrate, os, provider-admin, providers, remote, runtime, servers, services, team, velm-host, velm-tools, voice, whatsapp, workflow-app, workflows, workspace, workspace-app | clean (some Windows-only warnings, filed) | clean |
| `codebot-core` | clean (checked in a scratch copy with the 3 errors below patched; in the real tree it waits for them) | clean |
| `codebot-agent-host` | error: `providers/cli.rs:277` `process_group` (AGENT-PROV); test `mailbox_store.rs` unix permissions (AGENT-MAILBOX) | clean (test `lifecycle.rs:88` failed mid-edit, fixed by its owner since; not platform) |
| `codebot-app-catalog` | error: `custom_agents/command.rs:110` (CATALOG) | clean |
| `codebot-mcp` | test error: `shapes.rs:472/497` unix permissions (AGENT-ATTN) | clean |
| `codebot-tauri-shell` | error: `features/crash_note.rs:112` `WriteFile` needs feature `Win32_System_IO` (CORE3 + SHELL-FEAT); build script: `icons/icon.ico` missing (CORE3) | clean (`features/protocols.rs:257` failed mid-edit, fixed by its owner since; not platform) |

Not platform errors: `tauri-shell/src/features/protocols.rs:257` (a `match` of `Option` arms with an `Answer`
fallback) and `agent-host/tests/lifecycle.rs:88` (`removal::agent_browser_session_key` missing) have no `cfg` around
them; both files were edited by their owners after the check (04:35 and 04:41) and now read correctly.

### How the check works on this Mac (and its limit)

The Rust code is type-checked for real. The C parts of dependencies (ring, aws-lc-sys, bundled SQLite, blake3, psm)
and the Linux system libraries (GTK, WebKitGTK, libsoup, D-Bus, X11) are not available for the other targets here,
so their build scripts get stubs (all in `$OBC/tools/win-linux/`):
- `fake-tools/fakecc` (linked as `cl`, `lib`, `ml64`, `nasm`, `x86_64-linux-gnu-gcc`, ...): a fake C compiler,
  assembler, archiver and resource compiler that writes empty files. `cargo check` never links, so they are never used.
- `pc-linux-stub/*.pc`: pkg-config files with version 99.0 for each Linux library.
- `stub-icon.ico`: an icon given through `TAURI_CONFIG`, because `icons/icon.ico` is missing (filed).

So a C, linking or packaging problem on the real platform can still show up only in CI. Without the stubs only 9
crates (Windows) and 8 crates (Linux) are reached.

Commands (one at a time, lane 4, from `$OBC/repo`, after `. $OBC/tools/env.sh`; `F=$OBC/tools/win-linux/fake-tools`):

```sh
# Windows
PATH="$F:$PATH" CC_x86_64_pc_windows_msvc=$F/cl CXX_x86_64_pc_windows_msvc=$F/cl AR_x86_64_pc_windows_msvc=$F/lib \
  TAURI_CONFIG="{\"bundle\":{\"icon\":[\"$OBC/tools/win-linux/stub-icon.ico\",\"icons/icon.png\"]}}" \
  HEAVY_SLOT=4 $OBC/tools/heavy.sh cargo check --workspace --all-targets --target x86_64-pc-windows-msvc --locked \
  --keep-going --message-format=json > $OBC/logs/win-linux/check-windows-N.json
# Linux
PATH="$F:$PATH" CC_x86_64_unknown_linux_gnu=$F/x86_64-linux-gnu-gcc CXX_x86_64_unknown_linux_gnu=$F/x86_64-linux-gnu-gcc \
  AR_x86_64_unknown_linux_gnu=$F/x86_64-linux-gnu-ar PKG_CONFIG_ALLOW_CROSS=1 \
  PKG_CONFIG_LIBDIR=$OBC/tools/win-linux/pc-linux-stub PKG_CONFIG_PATH= PKG_CONFIG_SYSROOT_DIR=/ \
  HEAVY_SLOT=4 $OBC/tools/heavy.sh cargo check --workspace --all-targets --target x86_64-unknown-linux-gnu --locked \
  --keep-going --message-format=json > $OBC/logs/win-linux/check-linux-N.json
# Per crate: ok / ERR / not reached, then the errors
python3 $OBC/tools/win-linux/summarize.py $OBC/logs/win-linux/check-windows-N.json
```

Logs of this round: `$OBC/logs/win-linux/check-windows-{1..4}` and `check-linux-{1,2}` (4 = core and shell in the
patched scratch copy `$OBC/tmp/win-linux/tree`, a throwaway rsync of the repo, not a branch; recreate it with
`rsync -a --delete --exclude .git --exclude node_modules --exclude .codebot-build --exclude target --exclude staging`).

## macOS-only by design

No crate is macOS-only: none has a crate-level `cfg` or `compile_error!`, and all 39 crates type-check for Linux.
macOS-only code sits behind `cfg(target_os = "macos")` inside crates (26 files in `tauri-shell`, 7 in `os`, 1 in
`migrate`: island/dock/PiP overlays, AppKit glue, Keychain, quit on the main queue) with Windows and Linux branches
or stubs next to it. Deliberately not on Linux yet: Velm (velmd is not started on Linux).

## What CI covers

`rust.yml` (pull requests to `main`, pushes to `rust-rewrite`, by hand; paths `crates/**`, `Cargo.*`,
`rust-toolchain.toml`, `vendor/tauri-runtime-wry/**`, the stage scripts):
- `test` on macOS, Windows and Linux: `cargo test --workspace --locked --no-run`, then
  `cargo test --workspace --locked --no-fail-fast` (Linux under `xvfb-run -a dbus-run-session`). Debug info off
  (disk), Linux frees disk space first, Windows enables long paths, timeout 150 min. Linux libraries (from
  `cargo tree --target x86_64-unknown-linux-gnu`): `pkg-config libx11-dev libxss-dev libdbus-1-dev libssl-dev
  libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev libsoup-3.0-dev xvfb
  xauth dbus-x11`. Windows and Linux are `experimental` (shown red, do not block) until they pass once. Tests that need
  Chrome (`CB_BROWSER_ROOT`), velmd (`VELMD_BIN`) or the real key store (`CODEBOT_OS_KEYRING_TESTS`) skip
  themselves; `providers/tests/ts_compare.rs` runs where Node is on the runner (all three images have it).
- `cross-check`: from Ubuntu, `cargo check --target x86_64-pc-windows-msvc --all-targets` of the crates without C
  code (os, bridge, claude, contracts, line-json, velm-host, workflows, workspace-app). Blocking.
- `linux-secret-service`: the Secret Service tests against a real D-Bus and gnome-keyring (unchanged).
- `stage`: builds and stages the helper binaries per OS (now with the full Linux library list and long paths).

`rust-contracts.yml`: the generator check runs once on Linux (Bun); `cargo test -p codebot-contracts` now runs on
macOS, Windows and Linux.

`rust-shell-package.yml`: installers per OS (dmg, NSIS, AppImage + deb), unsigned. The `signed` input and every
secret are gone. Adds `build-essential file patchelf` on Linux and `APPIMAGE_EXTRACT_AND_RUN=1` for linuxdeploy.
A by-hand workflow can be started only once it is on the default branch, and none of the three Rust workflows is on
`codebot/main`; so it also starts on a push to `rust-rewrite` that changes the file or the shell's `tauri.conf.json`
/ `tauri.release.conf.json`. Its Windows build needs `icons/icon.ico` first (filed to CORE3).

Things to know before the first push:
- The macOS `test` job blocks and now covers the whole workspace, so it is red (and `stage` is skipped) as long as
  any crate or test in the shared tree is red on macOS.
- The `rust-shell-package.yml` push trigger was not asked for in the brief: the first push that contains this file
  starts three installer builds, and the Windows one fails until `icon.ico` exists. Drop the `push:` block if that
  is not wanted.
- The path filters of `rust.yml` cover `crates/**`, Cargo files, `vendor/tauri-runtime-wry/**` and the stage scripts,
  but some Rust tests read `../../src`, `../../packages` and `../../tests` (TypeScript sources and fixtures): a change
  only there does not start `rust.yml`.

Not verified: no workflow ran. The YAML parses (`yaml` package); `actionlint` is not installed here.

## Remaining Windows and Linux work, in order

1. Windows compile errors (filed 2026-12-10): AGENT-PROV `process_group`, CATALOG `where_exe`, AGENT-ATTN mcp test,
   AGENT-MAILBOX test, CORE3 `icon.ico` + `Win32_System_IO`. Then recheck `codebot-tauri-shell` for Windows: more
   errors can hide behind the import error.
2. Windows-only warnings (filed): `POLL_MS`, `STOP_GRACE`, test imports in catalog, providers, services, remote;
   `linux_desktop.rs` `hidden`; Linux-only `test_compat.rs` `json`.
3. First CI run: fix the Windows and Linux test failures; then drop `experimental`.
4. Installers from `rust-shell-package.yml` on Windows and Linux.
5. Real app runs on Windows and Linux (windows, tray, deep links, key store, notifications, single instance, voice
   runtime, browser engine lookup).
6. Signing for Windows; Linux packages; Velm on Linux.
