#!/usr/bin/env bash
# Assemble a runnable macOS .app around the release binary.
#
# Tauri's bundler does this normally, but the repository has no tauri-cli
# installed; this gives the local build a bundle so the Dock/Finder show the
# HS Control icon and the name instead of a bare executable. The identifier is
# unchanged, so the project data directory is untouched.
set -euo pipefail
cd "$(dirname "$0")/.."

NAME="HS Control"
VER="1.0.0"
OUT="${1:-app/src-tauri/target/release/bundle/macos}"
BIN="app/src-tauri/target/release/showcontrol"
ICNS="app/src-tauri/icons/icon.icns"
APP="$OUT/$NAME.app"

[ -x "$BIN" ] || { echo "missing release binary: $BIN (cargo build --release)"; exit 1; }
[ -f "$ICNS" ] || { echo "missing icon: $ICNS (python3 tools/make_icon.py)"; exit 1; }

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/showcontrol"
cp "$ICNS" "$APP/Contents/Resources/icon.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>$NAME</string>
  <key>CFBundleDisplayName</key><string>$NAME</string>
  <key>CFBundleIdentifier</key><string>com.showcontrol.app</string>
  <key>CFBundleExecutable</key><string>showcontrol</string>
  <key>CFBundleIconFile</key><string>icon.icns</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VER</string>
  <key>CFBundleVersion</key><string>$VER</string>
  <key>LSMinimumSystemVersion</key><string>10.15</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
</dict>
</plist>
PLIST
/usr/libexec/PlistBuddy -c "Merge app/src-tauri/Info.plist" "$APP/Contents/Info.plist"

# Ad-hoc signature: LaunchServices refuses to register an unsigned bundle in
# recent macOS versions, and an ad-hoc identity is enough for local use.
codesign --force --deep --sign - "$APP" >/dev/null 2>&1 || true
echo "$APP"
