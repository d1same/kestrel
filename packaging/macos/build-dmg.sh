#!/usr/bin/env bash
set -euo pipefail

APP_NAME="Kestrel Desktop"
VERSION="${KESTREL_VERSION:-0.1.0}"
OUT_DIR="${1:-dist-installers}"
STAGE="$(mktemp -d)"

mkdir -p "$OUT_DIR"
APP_DIR="$STAGE/$APP_NAME.app"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

cp target/release/kestrel-desktop "$APP_DIR/Contents/MacOS/kestrel-desktop"
cp target/release/kestrel-agent "$APP_DIR/Contents/MacOS/kestrel-agent"
chmod +x "$APP_DIR/Contents/MacOS/kestrel-desktop" "$APP_DIR/Contents/MacOS/kestrel-agent"

cat > "$APP_DIR/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Kestrel Desktop</string>
  <key>CFBundleDisplayName</key><string>Kestrel</string>
  <key>CFBundleIdentifier</key><string>io.kestrel.desktop</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleExecutable</key><string>kestrel-desktop</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>LSMinimumSystemVersion</key><string>12.3</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
EOF

SIGN_IDENTITY="${APPLE_SIGN_IDENTITY:--}"
codesign --force --deep --options runtime --sign "$SIGN_IDENTITY" "$APP_DIR" 2>/dev/null || codesign --force --deep --sign - "$APP_DIR"

ln -s /Applications "$STAGE/Applications"
hdiutil create -volname "Kestrel ${VERSION}" -srcfolder "$STAGE" -ov -format UDZO "$OUT_DIR/Kestrel-macOS.dmg"
rm -rf "$STAGE"
echo "Created $OUT_DIR/Kestrel-macOS.dmg"
