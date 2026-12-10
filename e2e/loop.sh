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
echo "== $(date +%H:%M:%S) build the shell"
e2e/build-shell.sh --web "${TRIES:-4}" || echo "shell build failed: the runs use the last kept copy"
if pgrep -x codebot-tauri-shell > /dev/null; then echo "another codebot-tauri-shell runs (its single-instance socket would take the start): the runs may be blocked"; fi
echo "== $(date +%H:%M:%S) run $ID (port scenarios)"
e2e/run.sh --tauri-only --tauri-mode app --run-id "$ID" \
  --tauri-scenarios explorer,port-prefs,port-projects,port-auth,port-servers,port-messaging,port-provider-admin,port-voice,port-connectors,port-catalog \
  > "$LOGS/$ID.log" 2>&1
echo "exit $?"
echo "== $(date +%H:%M:%S) run ${ID}b (browser)"
e2e/run.sh --tauri-only --tauri-mode app --run-id "${ID}b" --tauri-scenarios browser > "$LOGS/${ID}b.log" 2>&1
echo "exit $?"
echo "== $(date +%H:%M:%S) done"
