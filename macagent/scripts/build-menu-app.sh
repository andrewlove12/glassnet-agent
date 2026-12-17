#!/bin/sh
# Builds "GlassNet Agent.app": the menu-bar app (no Dock icon, LSUIElement) with the agent CLI inside Contents/Resources.
# Unsigned output for local testing. The release signing and notarization step is done on the Mac by hand.
set -eu
cd "$(dirname "$0")/.."
OUT="${OUT:-build/GlassNet Agent.app}"
swift build -c release --product GlassNetMenu
swift build -c release --product glassnet-agent
BIN_DIR="$(swift build -c release --show-bin-path)"
rm -rf "$OUT"
mkdir -p "$OUT/Contents/MacOS" "$OUT/Contents/Resources"
cp "$BIN_DIR/GlassNetMenu" "$OUT/Contents/MacOS/GlassNetMenu"
cp "$BIN_DIR/glassnet-agent" "$OUT/Contents/Resources/glassnet-agent"
cp "$(dirname "$0")/../Resources/Info.plist" "$OUT/Contents/Info.plist"
echo "built $OUT"
