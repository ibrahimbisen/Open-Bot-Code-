#!/bin/bash
set -uo pipefail
REPO=/Users/omerbisen/Developer/open-bot-code-rust
export PATH=/Users/omerbisen/Developer/tools/node-v24.24.0-darwin-arm64/bin:/Users/omerbisen/.bun/bin:$PATH
cd "$REPO"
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
