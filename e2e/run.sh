#!/bin/sh
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/.." && pwd)
# OBC-Finish Mac: tools/env.sh gives Node 24, the cargo home and the cache folders inside $OBC.
OBC_ENV="$(cd "$REPO/.." && pwd)/tools/env.sh"
if [ -f "$OBC_ENV" ]; then
  . "$OBC_ENV"
fi
if [ -n "${CODEBOT_E2E_NODE:-}" ]; then
  NODE="$CODEBOT_E2E_NODE"
elif [ -x "$HOME/Developer/tools/node-v24.24.0-darwin-arm64/bin/node" ]; then
  NODE="$HOME/Developer/tools/node-v24.24.0-darwin-arm64/bin/node"
else
  NODE=node
fi
if [ -z "${CARGO_HOME:-}" ] && [ -f "$HOME/.cargo/env" ]; then
  . "$HOME/.cargo/env"
fi
if [ -n "${OBC:-}" ]; then
  # Every run keeps its temp profiles (HOME, user data, workspace) in its own folder $OBC/data/qa-e2e/<run id>.
  RUN_ID=""
  prev=""
  for arg in "$@"; do
    [ "$prev" = "--run-id" ] && RUN_ID="$arg"
    case "$arg" in --run-id=*) RUN_ID="${arg#--run-id=}" ;; esac
    prev="$arg"
  done
  if [ -z "$RUN_ID" ]; then
    RUN_ID="run-$(date +%Y%m%d-%H%M%S)"
    set -- "$@" --run-id "$RUN_ID"
  fi
  export TMPDIR="$OBC/data/${CODEBOT_E2E_DATA_DIR:-qa-e2e}/$RUN_ID"
  mkdir -p "$TMPDIR"
  # The Tauri runs use QA-E2E's own shell copy (e2e/build-shell.sh), never a cargo slot that other streams rebuild.
  if [ -z "${CODEBOT_E2E_SHELL_BIN:-}" ] && [ -x "$REPO/.codebot-build/e2e/shell-bin/codebot-tauri-shell" ]; then
    export CODEBOT_E2E_SHELL_BIN="$REPO/.codebot-build/e2e/shell-bin/codebot-tauri-shell"
  fi
  # The Electron of node_modules (already unpacked by bun install); no download from GitHub.
  if [ -z "${CODEBOT_E2E_ELECTRON:-}" ] && [ -x "$REPO/node_modules/electron/dist/Electron.app/Contents/MacOS/Electron" ]; then
    export CODEBOT_E2E_ELECTRON="$REPO/node_modules/electron/dist/Electron.app/Contents/MacOS/Electron"
  fi
fi
cd "$REPO"
exec "$NODE" "$REPO/node_modules/tsx/dist/cli.mjs" "$REPO/e2e/run.ts" "$@"
