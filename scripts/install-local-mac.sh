#!/bin/sh
# Installs a local macOS build to ~/Applications and signs it with the owner's Developer ID.
# The keychain holds two certificates with the same Developer ID name, so electron-builder cannot pick one
# ("ambiguous"); codesign takes the certificate by its SHA-1 hash instead.
# The copy is signed outside the cloud-synced project folder, whose file attributes codesign refuses.
# Usage: scripts/install-local-mac.sh [path/to/OpenBot Code.app]
set -eu
source_app="${1:-dist/mac-arm64/OpenBot Code.app}"
identity="${CODEBOT_MAC_SIGN_IDENTITY:-E8F7BB41EE6B60F8B9812E30831D9770344D7EFD}"
target="$HOME/Applications/OpenBot Code.app"
mkdir -p "$HOME/Applications"
rm -rf "$target"
ditto "$source_app" "$target"
xattr -cr "$target"
# Inner code (helpers, frameworks, native modules) first with the inherited entitlements, then the app itself.
codesign --force --deep --timestamp --options runtime \
  --entitlements build/entitlements.mac.inherit.plist --sign "$identity" "$target"
codesign --force --timestamp --options runtime \
  --entitlements build/entitlements.mac.plist --sign "$identity" "$target"
codesign --verify --deep --strict "$target"
codesign -dv "$target" 2>&1 | grep -E "^Authority=Developer|^TeamIdentifier"
