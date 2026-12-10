#!/bin/bash
# The velm-qa Tauri shell for `run.sh --tauri`: the staged Velm bundle, the shell's web build with it, then a debug
# shell with the identifier `dev.codebot.velm-qa` (its own WebKit data, never the app's), copied out of the target.
# The heavy steps go through `$HEAVY` (run.sh sets it); `VELM_QA_SLOT` limits the cargo lanes (default: any).
#   VELM_QA_TARGET   a target folder of its own (run.sh sets `$OBC/target/velm-qa`): the lanes' target folders keep
#                    their default shell. Without it the QA shell is built in a lane's folder, and the default shell
#                    is built there again afterwards, so no other stream reads the QA variant from it.
#   VELM_QA_SRC      the Rust sources to build, when not this checkout: an export of a commit (`git archive HEAD`)
#                    while the shared working tree does not compile. The web part is always this checkout's.
#   CODEBOT_VELM_WEB_DIST  the Velm web bundle to stage (default: the Velm clone's `web/dist`); the shared stage is put
#                    back to the default afterwards.
set -euo pipefail
REPO=$(cd "$(dirname "$0")/../.." && pwd)
HEAVY=${HEAVY:-$HOME/Developer/heavy-lock.sh}
TARGET=${VELM_QA_TARGET:-}
SRC=${VELM_QA_SRC:-$REPO}
cd "$REPO"
BUILD=$REPO/.codebot-build/velm-tauri
DIST=$BUILD/web-dist
mkdir -p "$BUILD"
echo "== $(date +%H:%M:%S) stage velm web${CODEBOT_VELM_WEB_DIST:+ from $CODEBOT_VELM_WEB_DIST}"
bun scripts/stage-velm-web.ts
echo "== $(date +%H:%M:%S) tauri web -> $DIST"
"$HEAVY" node node_modules/vite/bin/vite.js build --config crates/tauri-shell/web/vite.config.ts --outDir "$DIST" --emptyOutDir --logLevel warn
test -f "$DIST/velm/boards.html"
if [ -n "${CODEBOT_VELM_WEB_DIST:-}" ]; then
  echo "== $(date +%H:%M:%S) stage velm web back to the default"
  env -u CODEBOT_VELM_WEB_DIST bun scripts/stage-velm-web.ts || echo "warning: the default Velm bundle was not staged again"
fi
export HEAVY_SLOT=${VELM_QA_SLOT:-1 2 3 4}
echo "== $(date +%H:%M:%S) cargo build (velm-qa shell${TARGET:+, target $TARGET}${VELM_QA_SRC:+, sources $SRC})"
cd "$SRC"
TAURI_CONFIG="{\"identifier\":\"dev.codebot.velm-qa\",\"build\":{\"frontendDist\":\"$DIST\"}}" \
  "$HEAVY" cargo build --offline ${TARGET:+--target-dir "$TARGET"} -p codebot-tauri-shell \
  --message-format=json-render-diagnostics > "$BUILD/cargo.json"
cd "$REPO"
SHELL_BIN=$(node -e '
  let found = "";
  for (const line of require("fs").readFileSync(process.argv[1], "utf8").split("\n")) {
    if (!line.startsWith("{")) continue;
    const message = JSON.parse(line);
    if (message.reason === "compiler-artifact" && message.target?.name === "codebot-tauri-shell" && message.executable) {
      found = message.executable;
    }
  }
  process.stdout.write(found);' "$BUILD/cargo.json")
test -n "$SHELL_BIN" && test -f "$SHELL_BIN"
cp "$SHELL_BIN" "$BUILD/codebot-velm-qa-shell.part"
mv "$BUILD/codebot-velm-qa-shell.part" "$BUILD/codebot-velm-qa-shell"
if [ -z "$TARGET" ]; then
  # The lane that built it (`<target>/slotN/debug/...`): the default shell goes back there.
  case "$SHELL_BIN" in */slot[0-9]*/debug/*) HEAVY_SLOT=$(printf '%s' "$SHELL_BIN" | sed -E 's#.*/slot([0-9]+)/debug/.*#\1#') ;; esac
  echo "== $(date +%H:%M:%S) cargo build (default shell again, lane $HEAVY_SLOT)"
  "$HEAVY" cargo build --offline -p codebot-tauri-shell || echo "warning: the default shell did not build again in lane $HEAVY_SLOT"
fi
echo "== $(date +%H:%M:%S) done: $SHELL_BIN"
