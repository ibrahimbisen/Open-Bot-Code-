#!/bin/bash
# Moves the crate into the tree in one step (Cargo.toml and src together), then the doc.
set -e
S=$HOME/Developer/staging/local-server
R=/Users/omerbisen/Developer/open-bot-code-rust
[ -e $R/crates/local-server ] && { echo "exists"; exit 1; }
rm -rf ~/Developer/.local-server-staging; mkdir -p ~/Developer/.local-server-staging
cp -R $S/Cargo.toml $S/src $S/tests $S/tools ~/Developer/.local-server-staging/
mv ~/Developer/.local-server-staging $R/crates/local-server

find $R/crates/local-server -type f | sort
