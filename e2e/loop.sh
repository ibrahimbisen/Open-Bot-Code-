#!/bin/sh
# QA-E2E loop step on the OBC-Finish Mac: new shell copy, then the Tauri scenario set against Electron flags off.
# Usage: e2e/loop.sh <run id>   -> runs <id> (explorer + the 9 port-* scenarios, loopback-only sandbox) and <id>b
# (browser alone). Logs: $OBC/logs/qa-e2e/<id>.log and <id>b.log; results: .codebot-build/e2e/runs/<id>[b]/.
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/.." && pwd)
. "$(cd "$REPO/.." && pwd)/tools/env.sh"
cd "$REPO"
ID=${1:?usage: e2e/loop.sh <run id>}
LOGS="$OBC/logs/qa-e2e"
mkdir -p "$LOGS"
if [ "${SKIP_BUILD:-0}" != 1 ]; then
  echo "== $(date +%H:%M:%S) build the shell"
  e2e/build-shell.sh --web "${TRIES:-4}" || echo "shell build failed: the runs use the last kept copy"
fi
# Other streams (QA-E2E-B, BOOT, VA) run e2e on this Mac too, and a second shell would hit the first one's
# single-instance socket. Wait until no e2e run or shell has been seen for 30 s in a row (at most WAIT_MAX s).
busy() { pgrep -f "e2e/run\.ts|tauri-session\.ts|e2e/velm/|codebot-tauri-shell" > /dev/null; }
waited=0; idle=0
while [ "$idle" -lt 30 ] && [ "$waited" -lt "${WAIT_MAX:-3600}" ]; do
  if busy; then idle=0; else idle=$((idle + 5)); fi
  sleep 5; waited=$((waited + 5))
done
[ "$waited" -gt 30 ] && echo "== $(date +%H:%M:%S) waited ${waited} s for other e2e runs"
if busy; then echo "== another e2e run or shell is still running after ${waited} s: the runs may be blocked"; fi
echo "== $(date +%H:%M:%S) run $ID (port scenarios)"
e2e/run.sh --tauri-only --tauri-mode app --run-id "$ID" \
  --tauri-scenarios explorer,port-prefs,port-projects,port-auth,port-servers,port-messaging,port-provider-admin,port-voice,port-connectors,port-catalog \
  > "$LOGS/$ID.log" 2>&1
echo "exit $?"
# The browser run has no sandbox (Chrome cannot start inside it); only the runtime downloads are blocked there. Skip
# it when the sandboxed run saw the shell reach for any outside URL other than the known bun download.
SHELL_LOG=".codebot-build/e2e/runs/$ID/tauri/shell.log"
OUTSIDE=$(grep -ohE "https?://[A-Za-z0-9._~:/?#@!$&'()*+,;=%-]+" "$SHELL_LOG" 2>/dev/null \
  | grep -vE "^https?://(127\.0\.0\.1|localhost|\[::1\]|tauri\.localhost|ipc\.localhost)" | sed 's/[.,)]*$//' | sort -u \
  | grep -vE "^https://registry\.npmjs\.org/@oven/bun-darwin-[a-z0-9]+/-/bun-darwin-[a-z0-9]+-[0-9.]+\.tgz$")
if [ ! -f "$SHELL_LOG" ] || [ -n "$OUTSIDE" ]; then
  echo "== skip ${ID}b (browser): no shell log, or the shell reached for new outside URLs:"
  echo "$OUTSIDE"
else
  echo "== $(date +%H:%M:%S) run ${ID}b (browser)"
  e2e/run.sh --tauri-only --tauri-mode app --run-id "${ID}b" --tauri-scenarios browser > "$LOGS/${ID}b.log" 2>&1
  echo "exit $?"
fi
echo "== $(date +%H:%M:%S) done"
