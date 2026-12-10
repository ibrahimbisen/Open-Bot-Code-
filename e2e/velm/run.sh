#!/bin/bash
set -uo pipefail
REPO=/Users/omerbisen/Developer/open-bot-code-rust
export PATH=/Users/omerbisen/Developer/tools/node-v24.24.0-darwin-arm64/bin:/Users/omerbisen/.bun/bin:$PATH
cd "$REPO"
if [ "${1:-}" = "--tauri" ]; then
  OUT=${2:-$REPO/.codebot-build/velm-tauri/run}
  mkdir -p "$OUT"
  if [ "${SKIP_BUILD:-0}" != 1 ]; then
    echo "== $(date +%H:%M:%S) build the velm-qa Tauri shell"
    "$HOME/Developer/heavy-lock.sh" e2e/velm/build-tauri.sh > "$OUT/build.log" 2>&1 || { echo "build failed"; tail -40 "$OUT/build.log"; exit 1; }
  fi
  for run in $(seq 1 "${RUNS:-1}"); do
    echo "== $(date +%H:%M:%S) drive the Tauri shell (run $run)"
    mkdir -p "$OUT/$run"
    node node_modules/tsx/dist/cli.mjs e2e/velm/tauri-app.ts "$OUT/$run"
  done
  exit 0
fi
OUT=${1:-$REPO/.codebot-build/velm-qa/run}
mkdir -p "$OUT"
if [ "${SKIP_BUILD:-0}" != 1 ]; then
  echo "== $(date +%H:%M:%S) stage velm web"
  bun scripts/stage-velm-web.ts > "$OUT/stage.log" 2>&1 || { echo "stage failed"; tail -20 "$OUT/stage.log"; exit 1; }
  echo "== $(date +%H:%M:%S) electron-vite build -> out-velm-qa"
  node node_modules/electron-vite/bin/electron-vite.js build --outDir out-velm-qa > "$OUT/build.log" 2>&1 || { echo "build failed"; tail -40 "$OUT/build.log"; exit 1; }
  node -e '
    const fs = require("fs"); const p = JSON.parse(fs.readFileSync("package.json","utf8"));
    fs.writeFileSync("out-velm-qa/package.json", JSON.stringify({name:p.name, productName:p.productName, version:p.version, main:"main/start.js", type:"module", private:true}, null, 2) + "\n");'
fi
echo "== $(date +%H:%M:%S) drive"
node node_modules/tsx/dist/cli.mjs e2e/velm/real-app.ts "$OUT"
