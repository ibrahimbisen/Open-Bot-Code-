#!/bin/bash
# Record the SHA-256 pins of Chrome Headless Shell for `download::shell_pin_for` (run by hand when VERSION changes).
#
# For every platform the official Chrome for Testing metadata lists for the version, the zip is downloaded and checked
# against the MD5 that Google's storage publishes for it (`x-goog-hash: md5=`); only then are its SHA-256, size and
# program path printed. The metadata itself has no hashes.
#
# Usage: crates/browser/tools/record-shell-pins.sh 158.0.8127.107 [download folder]
set -euo pipefail
V="${1:?Chrome for Testing version, e.g. 158.0.8127.107}"
D="${2:-$(mktemp -d)}"
mkdir -p "$D"
meta=$(curl -fsS "https://googlechromelabs.github.io/chrome-for-testing/$V.json")
platforms=$(printf '%s' "$meta" | python3 -c 'import json,sys; print(" ".join(e["platform"] for e in json.load(sys.stdin)["downloads"]["chrome-headless-shell"]))')
for p in $platforms; do
  url="https://storage.googleapis.com/chrome-for-testing-public/$V/$p/chrome-headless-shell-$p.zip"
  f="$D/chrome-headless-shell-$p.zip"
  official=$(curl -fsSI "$url" | tr -d '\r' | sed -n 's/^x-goog-hash: md5=//Ip')
  curl -fsS -o "$f" "$url"
  got=$(openssl dgst -md5 -binary "$f" | base64)
  if [ -z "$official" ] || [ "$got" != "$official" ]; then
    echo "$p: MD5 $got does not match the published $official; not recorded" >&2
    exit 1
  fi
  sha=$(openssl dgst -sha256 "$f" | sed 's/.*= //')
  size=$(wc -c < "$f" | tr -d ' ')
  exe=$(unzip -Z1 "$f" | grep -E 'chrome-headless-shell(\.exe)?$' | head -1)
  echo "$p sha256=$sha size=$size exe=$exe"
done
