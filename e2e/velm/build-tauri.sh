#!/bin/bash
set -euo pipefail
REPO=/Users/omerbisen/Developer/open-bot-code-rust
export PATH=/Users/omerbisen/Developer/tools/node-v24.24.0-darwin-arm64/bin:/Users/omerbisen/.bun/bin:$PATH
cd "$REPO"
BUILD=$REPO/.codebot-build/velm-tauri
DIST=$BUILD/web-dist
TARGET=${CARGO_TARGET_DIR:-$HOME/Developer/.cargo-target-obc}
mkdir -p "$BUILD"
echo "== $(date +%H:%M:%S) stage velm web"
bun scripts/stage-velm-web.ts
echo "== $(date +%H:%M:%S) tauri web -> $DIST"
node node_modules/vite/bin/vite.js build --config crates/tauri-shell/web/vite.config.ts --outDir "$DIST" --emptyOutDir --logLevel warn
test -f "$DIST/velm/boards.html"
echo "== $(date +%H:%M:%S) cargo build (velm-qa shell)"
TAURI_CONFIG="{\"identifier\":\"dev.codebot.velm-qa\",\"build\":{\"frontendDist\":\"$DIST\"}}" \
  cargo build --offline -p codebot-tauri-shell
cp "$TARGET/debug/codebot-tauri-shell" "$BUILD/codebot-velm-qa-shell.part"
mv "$BUILD/codebot-velm-qa-shell.part" "$BUILD/codebot-velm-qa-shell"
echo "== $(date +%H:%M:%S) cargo build (default shell again)"
cargo build --offline -p codebot-tauri-shell
echo "== $(date +%H:%M:%S) done"
