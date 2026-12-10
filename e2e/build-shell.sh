#!/bin/sh
# QA-E2E: build the debug Tauri shell through $OBC/tools/heavy.sh and keep a copy for the e2e runs.
# Usage: e2e/build-shell.sh [--web] [tries]   (--web: build the page bundle crates/tauri-shell/web/dist first)
# The copy goes to .codebot-build/e2e/shell-bin/codebot-tauri-shell (the harness's "kept copy"); other streams
# rebuild the shell in the cargo slots, so the runs never read a slot directly. A failed build (another stream's
# crate mid-edit) is tried again after 2 minutes, up to [tries] times (default 3).
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/.." && pwd)
. "$(cd "$REPO/.." && pwd)/tools/env.sh"
cd "$REPO"
WEB=0
if [ "${1:-}" = "--web" ]; then WEB=1; shift; fi
TRIES=${1:-3}
LOGS="$OBC/logs/qa-e2e"
mkdir -p "$LOGS" .codebot-build/e2e/shell-bin
if [ "$WEB" = 1 ]; then
  "$OBC/tools/heavy.sh" node node_modules/vite/bin/vite.js build --config crates/tauri-shell/web/vite.config.ts \
    --logLevel warn > "$LOGS/shell-web.log" 2>&1 || { echo "web bundle failed: $LOGS/shell-web.log"; exit 1; }
fi
n=1
while [ "$n" -le "$TRIES" ]; do
  log="$LOGS/shell-build-$(date +%H%M%S).log"
  HEAVY_SLOT=${HEAVY_SLOT:-1} "$OBC/tools/heavy.sh" cargo build --offline -p codebot-tauri-shell > "$log" 2>&1
  rc=$?
  if [ "$rc" = 0 ]; then
    lane=$(sed -n 's/.*heavy.sh: lane \([0-9]\) .*/\1/p' "$log" | head -1)
    cp "$OBC/target/slot$lane/debug/codebot-tauri-shell" .codebot-build/e2e/shell-bin/codebot-tauri-shell.part
    mv .codebot-build/e2e/shell-bin/codebot-tauri-shell.part .codebot-build/e2e/shell-bin/codebot-tauri-shell
    echo "shell built (slot $lane, try $n), kept: .codebot-build/e2e/shell-bin/codebot-tauri-shell; log $log"
    shasum -a 256 .codebot-build/e2e/shell-bin/codebot-tauri-shell | cut -c1-12
    exit 0
  fi
  echo "try $n failed: $(grep -m3 -E '^error' "$log" | tr '\n' ' ')"
  grep -m1 -E 'could not compile' "$log"
  n=$((n + 1))
  [ "$n" -le "$TRIES" ] && sleep 120
done
exit 1
