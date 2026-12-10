#!/bin/bash
# Smoke run of the local server child: start -> READY -> requests (members, marketplace, publish) -> stop.
# Usage: crates/local-server/tools/smoke.sh <child executable> <data root>
#   <child executable>: the probe (target/debug/codebot-local-server-probe: the real child with fake services) or,
#   once main.rs has the take_child lines and the Team API listens, the Tauri shell binary.
#   <data root>: an empty test folder (e.g. $OBC/data/headless); never a real app profile.
# The desktop app's side is played here: the control lines go to the child's stdin, its lines come from its stdout.
# SMOKE_REAL=1 (the shell binary, real services): test mode with test keys and a HOME inside the run folder; the probe
# steps are replaced by what needs no trigger and no upstream server: an account directory nobody asked for, then the
# stop (no publish: it would reach the account and signal servers). The Team API at the READY address must answer.
set -u
REAL=${SMOKE_REAL:-0}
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

CHILD_HOME=$HOME; EXTRA=(); WRAP=()
if [ "$REAL" = 1 ]; then
  # The real child is a full core: it must reach no server but loopback (review W-18: it starts downloads such as the
  # Bun runtime). The profile of the e2e harness (`e2e/harness/shell.ts`, LOOPBACK_ONLY_PROFILE). macOS only.
  [ "$(uname)" = Darwin ] || { echo "SMOKE_REAL=1 needs macOS sandbox-exec (loopback-only); refusing to run"; exit 2; }
  WRAP=(/usr/bin/sandbox-exec -p '(version 1)(allow default)(deny network-outbound (remote ip))(allow network-outbound (remote ip "localhost:*"))')
  CHILD_HOME="$RUN/home"; mkdir -p "$CHILD_HOME"
  EXTRA=(CODEBOT_SHELL_TEST=1 CODEBOT_SAFE_STORAGE_TEST_PASSWORD=smoke-test-keys)
fi
env -i PATH="$PATH" HOME="$CHILD_HOME" TMPDIR="${TMPDIR:-/tmp}" LANG="${LANG:-C}" ${EXTRA[@]+"${EXTRA[@]}"} \
  CODEBOT_LOCAL_SERVER_PROBE="$RUN/probe" CODEBOT_LOCAL_SERVER_CHILD=1 CODEBOT_LOCAL_SERVER_ROOT="$RUN/agents" \
  CODEBOT_LOCAL_SERVER_NAME="Smoke server" CODEBOT_LOCAL_SERVER_SECRET="smoke-secret" \
  CODEBOT_LOCAL_SERVER_RUNTIMES="$RUN/runtimes" \
  ${WRAP[@]+"${WRAP[@]}"} "$EXE" "--user-data-dir=$RUN/user-data" < "$RUN/control" > "$RUN/out" 2> "$RUN/err" &
PID=$!
exec 3> "$RUN/control"

ready=$(await "CODEBOT_LOCAL_SERVER_READY " 60) || fail "no READY"
echo "1 READY: ${ready#CODEBOT_LOCAL_SERVER_READY }"

if [ "$REAL" = 1 ]; then
  api=$(printf '%s' "$ready" | sed -E 's/.*"apiUrl":"([^"]+)".*/\1/')
  status=$(curl -s -o /dev/null -w '%{http_code}' --max-time 5 "$api/v1/unknown-route") || status=none
  echo "2 Team API at $api answers (HTTP $status for an unknown route)"
  [ "$status" != none ] && [ "$status" != 000 ] || fail "the Team API does not answer"
  echo '{"type":"members","members":[{"membershipId":"m-1","email":"m-1@example.com","name":"M","avatarUrl":null,"role":"member","status":"active","createdAt":1}]}' >&3
  sleep 2
  echo "3 account directory sent (result in the child log below)"
  exec 3>&-
  for _ in $(seq 1 100); do kill -0 $PID 2>/dev/null || break; sleep 0.1; done
  kill -0 $PID 2>/dev/null && { kill $PID; fail "the child did not stop within 10 s"; }
  wait $PID; code=$?
  echo "--- child stderr (last lines)"; tail -15 "$RUN/err"
  [ "$code" -eq 0 ] || fail "exit code $code"
  echo "4 stopped with exit 0 (data folder: $RUN/user-data)"
  exit 0
fi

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
