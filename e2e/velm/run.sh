#!/bin/bash
# The Velm QA runs. Electron: `e2e/velm/run.sh [out folder]`. Tauri: `e2e/velm/run.sh --tauri [out folder]`.
# Run it as is, not under the lock wrapper: each heavy step takes a lane of its own. `SKIP_BUILD=1` reuses the last
# build, `RUNS=2` drives the Tauri shell twice. On the OBC-Finish Mac (`$OBC`) the tools, the velmd build and the
# temp folders of the runs (`$OBC/data/velm`) are there; elsewhere the old `~/Developer` places.
set -uo pipefail
REPO=$(cd "$(dirname "$0")/../.." && pwd)
if [ -n "${OBC:-}" ] || [ -f /Users/ibrahimbisen/OBC-Finish/tools/env.sh ]; then
  OBC=${OBC:-/Users/ibrahimbisen/OBC-Finish}
  [ -n "${CARGO_HOME:-}" ] || . "$OBC/tools/env.sh"
  export OBC
  HEAVY=${HEAVY:-$OBC/tools/heavy.sh}
  # Every temp folder of a run (data folders, homes, the copied shell and velmd) in the stream's data folder.
  mkdir -p "$OBC/data/velm"
  export TMPDIR="$OBC/data/velm"
  # The velm-qa shell is built in a target folder of its own: the lanes' folders keep their default shell.
  export VELM_QA_TARGET=${VELM_QA_TARGET:-$OBC/target/velm-qa}
else
  export PATH=$HOME/Developer/tools/node-v24.24.0-darwin-arm64/bin:$HOME/.bun/bin:$PATH
  HEAVY=${HEAVY:-$HOME/Developer/heavy-lock.sh}
fi
export HEAVY
cd "$REPO"
if [ "${1:-}" = "--tauri" ]; then
  OUT=${2:-$REPO/.codebot-build/velm-tauri/run}
  mkdir -p "$OUT"
  if [ "${SKIP_BUILD:-0}" != 1 ]; then
    echo "== $(date +%H:%M:%S) build the velm-qa Tauri shell"
    e2e/velm/build-tauri.sh > "$OUT/build.log" 2>&1 || { echo "build failed"; tail -40 "$OUT/build.log"; exit 1; }
  fi
  for run in $(seq 1 "${RUNS:-1}"); do
    echo "== $(date +%H:%M:%S) drive the Tauri shell (run $run)"
    mkdir -p "$OUT/$run"
    "$HEAVY" node node_modules/tsx/dist/cli.mjs e2e/velm/tauri-app.ts "$OUT/$run"
  done
  exit 0
fi
OUT=${1:-$REPO/.codebot-build/velm-qa/run}
mkdir -p "$OUT"
if [ "${SKIP_BUILD:-0}" != 1 ]; then
  echo "== $(date +%H:%M:%S) stage velm web"
  bun scripts/stage-velm-web.ts > "$OUT/stage.log" 2>&1 || { echo "stage failed"; tail -20 "$OUT/stage.log"; exit 1; }
  echo "== $(date +%H:%M:%S) electron-vite build -> out-velm-qa"
  "$HEAVY" node node_modules/electron-vite/bin/electron-vite.js build --outDir out-velm-qa > "$OUT/build.log" 2>&1 || { echo "build failed"; tail -40 "$OUT/build.log"; exit 1; }
  node -e '
    const fs = require("fs"); const p = JSON.parse(fs.readFileSync("package.json","utf8"));
    fs.writeFileSync("out-velm-qa/package.json", JSON.stringify({name:p.name, productName:p.productName, version:p.version, main:"main/start.js", type:"module", private:true}, null, 2) + "\n");'
fi
echo "== $(date +%H:%M:%S) drive"
"$HEAVY" node node_modules/tsx/dist/cli.mjs e2e/velm/real-app.ts "$OUT"
