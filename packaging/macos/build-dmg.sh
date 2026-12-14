#!/usr/bin/env bash
set -euo pipefail

APP_NAME="Kestrel Console"
VERSION="${KESTREL_VERSION:-0.3.0}"
OUT_DIR="${1:-dist-installers}"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

mkdir -p "$OUT_DIR"
APP_DIR="$STAGE/$APP_NAME.app"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

cp target/release/kestrel-desktop "$APP_DIR/Contents/MacOS/kestrel-desktop"
chmod +x "$APP_DIR/Contents/MacOS/kestrel-desktop"

if [ -f assets/kestrel.icns ]; then
  cp assets/kestrel.icns "$APP_DIR/Contents/Resources/AppIcon.icns"
elif [ -f assets/kestrel-icon.png ] && command -v sips >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1; then
  ICONSET="$STAGE/AppIcon.iconset"
  mkdir -p "$ICONSET"
  for sz in 16 32 128 256 512; do
    sips -z "$sz" "$sz" assets/kestrel-icon.png --out "$ICONSET/icon_${sz}x${sz}.png" >/dev/null
    sz2=$((sz * 2))
    sips -z "$sz2" "$sz2" assets/kestrel-icon.png --out "$ICONSET/icon_${sz}x${sz}@2x.png" >/dev/null
  done
  iconutil -c icns "$ICONSET" -o "$APP_DIR/Contents/Resources/AppIcon.icns"
  rm -rf "$ICONSET"
fi

cat > "$APP_DIR/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Kestrel Console</string>
  <key>CFBundleDisplayName</key><string>Kestrel Console</string>
  <key>CFBundleIdentifier</key><string>io.kestrel.console</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleExecutable</key><string>kestrel-desktop</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>LSMinimumSystemVersion</key><string>12.3</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
EOF

SIGN_IDENTITY="${APPLE_SIGN_IDENTITY:--}"
codesign --force --deep --options runtime --sign "$SIGN_IDENTITY" "$APP_DIR" 2>/dev/null || codesign --force --deep --sign - "$APP_DIR"

ln -s /Applications "$STAGE/Applications"
hdiutil create -volname "Kestrel Console ${VERSION}" -srcfolder "$STAGE" -ov -format UDZO "$OUT_DIR/Kestrel-Console-macOS.dmg"
echo "Created $OUT_DIR/Kestrel-Console-macOS.dmg"
