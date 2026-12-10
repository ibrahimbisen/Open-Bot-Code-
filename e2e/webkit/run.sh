#!/bin/sh
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../.." && pwd)
if [ -n "${CODEBOT_E2E_NODE:-}" ]; then
  NODE="$CODEBOT_E2E_NODE"
elif [ -x "$HOME/Developer/tools/node-v24.24.0-darwin-arm64/bin/node" ]; then
  NODE="$HOME/Developer/tools/node-v24.24.0-darwin-arm64/bin/node"
else
  NODE=node
fi
cd "$REPO"
exec nice -n 19 "$NODE" "$REPO/node_modules/tsx/dist/cli.mjs" "$REPO/e2e/webkit/run.ts" "$@"
