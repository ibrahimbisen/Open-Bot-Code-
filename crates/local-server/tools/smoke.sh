#!/bin/bash
# Smoke run of the local server child: start -> READY -> requests (members, marketplace, publish) -> stop.
# Usage: crates/local-server/tools/smoke.sh <child executable> <data root>
#   <child executable>: the probe (target/debug/codebot-local-server-probe: the real child with fake services) or,
#   once main.rs has the take_child lines and the Team API listens, the Tauri shell binary.
#   <data root>: an empty test folder (e.g. $OBC/data/headless); never a real app profile.
# The desktop app's side is played here: the control lines go to the child's stdin, its lines come from its stdout.
set -u
EXE=${1:?child executable}; ROOT=${2:?data root}
mkdir -p "$ROOT"; ROOT=$(cd "$ROOT" && pwd -P)
RUN="$ROOT/run-$$"; rm -rf "$RUN"; mkdir -p "$RUN/user-data" "$RUN/agents" "$RUN/probe/triggers"
echo '{}' > "$RUN/probe/config.json"
mkfifo "$RUN/control"
fail() { echo "FAIL: $*"; echo "--- child output"; cat "$RUN/out"; echo "--- child stderr"; tail -20 "$RUN/err"; exit 1; }
# Waits up to $2 seconds for a child output line that starts with $1; prints it.
await() { for _ in $(seq 1 $(($2 * 10))); do line=$(grep -m1 "^$1" "$RUN/out" 2>/dev/null) && { echo "$line"; return 0; }; sleep 0.1; done; return 1; }
trigger() { echo "$2" > "$RUN/probe/$1.tmp" && mv "$RUN/probe/$1.tmp" "$RUN/probe/triggers/$1.json"; }
logged() { for _ in $(seq 1 50); do grep -q "$1" "$RUN/probe/log.jsonl" 2>/dev/null && return 0; sleep 0.1; done; return 1; }

env -i PATH="$PATH" HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" LANG="${LANG:-C}" \
  CODEBOT_LOCAL_SERVER_PROBE="$RUN/probe" CODEBOT_LOCAL_SERVER_CHILD=1 CODEBOT_LOCAL_SERVER_ROOT="$RUN/agents" \
  CODEBOT_LOCAL_SERVER_NAME="Smoke server" CODEBOT_LOCAL_SERVER_SECRET="smoke-secret" \
  CODEBOT_LOCAL_SERVER_RUNTIMES="$RUN/runtimes" \
  "$EXE" "--user-data-dir=$RUN/user-data" < "$RUN/control" > "$RUN/out" 2> "$RUN/err" &
PID=$!
exec 3> "$RUN/control"

ready=$(await "CODEBOT_LOCAL_SERVER_READY " 60) || fail "no READY"
echo "1 READY: ${ready#CODEBOT_LOCAL_SERVER_READY }"

trigger 01 '{"members":"smoke"}'
await "CODEBOT_LOCAL_SERVER_REQUEST members" 10 > /dev/null || fail "no members request"
echo '{"type":"members","members":[{"membershipId":"m-1","email":"m-1@example.com","name":"M","avatarUrl":null,"role":"member","status":"active","createdAt":1}]}' >&3
logged '"tag":"smoke","ok"' || fail "members answer not delivered"
echo "2 members request answered"

trigger 02 '{"marketplace":{"tag":"mk","path":"/v1/skills/s1"}}'
line=$(await "CODEBOT_LOCAL_SERVER_REQUEST marketplace " 10) || fail "no marketplace request"
id=$(printf '%s' "${line#CODEBOT_LOCAL_SERVER_REQUEST marketplace }" | sed -E 's/.*"id":"([^"]+)".*/\1/')
echo "{\"type\":\"marketplace\",\"id\":\"$id\",\"value\":{\"ok\":true}}" >&3
logged '"tag":"mk","ok"' || fail "marketplace answer not delivered"
echo "3 marketplace request answered"

echo '{"type":"publish","machineToken":"smoke-token"}' >&3
logged '"call":"publishLocalServer.done"' || fail "publish not run"
echo "4 publish ran"

exec 3>&-   # the control input ends: the stop request
for _ in $(seq 1 100); do kill -0 $PID 2>/dev/null || break; sleep 0.1; done
kill -0 $PID 2>/dev/null && { kill $PID; fail "the child did not stop within 10 s"; }
wait $PID; code=$?
[ "$code" -eq 0 ] || fail "exit code $code"
echo "5 stopped with exit 0 (data folder: $RUN/user-data)"
