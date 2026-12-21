#!/usr/bin/env bash
# One-line installer for Graphite (Apple Silicon Macs).
#   curl -fsSL https://raw.githubusercontent.com/sergerprojects/graphite/main/scripts/install-release.sh | bash
# Downloads the latest release with curl, so macOS doesn't flag the app as
# "downloaded from the internet" and block the first launch.
set -euo pipefail

URL="https://github.com/sergerprojects/graphite/releases/latest/download/Graphite-macos-arm64.zip"
APP="/Applications/Graphite.app"

[ "$(uname -s)" = "Darwin" ] && [ "$(uname -m)" = "arm64" ] || { echo "Graphite needs a Mac with Apple Silicon (M1 or newer)."; exit 1; }

# Needs macOS 14.4+ (system-audio capture).
MACOS="$(sw_vers -productVersion)"
if [ "$(printf '%s\n14.4\n' "$MACOS" | sort -V | head -n1)" != "14.4" ]; then
  echo "Graphite needs macOS 14.4 or newer (this Mac has $MACOS)."; exit 1
fi

require_closed() {
  if pgrep -ix graphite >/dev/null; then
    echo "Graphite is open. Finish and save your recording, then quit Graphite and try again." >&2
    exit 1
  fi
}
require_closed

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

echo "Downloading Graphite (about 50 MB)..."
curl -fL --progress-bar -o "$TMP/Graphite.zip" "$URL"

echo "Installing..."
ditto -x -k "$TMP/Graphite.zip" "$TMP/out"
[ -d "$TMP/out/Graphite.app" ] || { echo "Download looks wrong: no Graphite.app inside."; exit 1; }
codesign --verify --deep --strict "$TMP/out/Graphite.app"
require_closed
if [ -d "$APP" ]; then mv "$APP" "$TMP/previous.app"; fi
if ! mv "$TMP/out/Graphite.app" "$APP"; then
  if [ -d "$TMP/previous.app" ]; then
    trap - EXIT
    mv "$TMP/previous.app" "$APP" || echo "Previous app retained in $TMP/previous.app" >&2
  fi
  exit 1
fi
xattr -cr "$APP"

echo "Done. Opening Graphite..."
echo "Tip: new setups use on-device AI by default. Choose your provider in Settings > AI Setup and connect a calendar in Settings > Calendar if you like."
open "$APP"
