#!/usr/bin/env bash
set -euo pipefail

# Package a compiled macOS `skiff` binary into a self-contained Skiff.app bundle
# and archive it as a .tar.gz suitable for GitHub Releases and latest.json updates.
#
# Usage:
#   ./scripts/package-macos-app.sh <binary_path> <version> <output_tar_gz>

if [ "$#" -ne 3 ]; then
  echo "Usage: $0 <binary_path> <version> <output_tar_gz>" >&2
  exit 1
fi

BIN_PATH="$1"
VERSION="$2"
OUT_TAR_GZ="$3"

STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "$STAGE_DIR"' EXIT

APP_DIR="$STAGE_DIR/Skiff.app"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

cp "$BIN_PATH" "$APP_DIR/Contents/MacOS/skiff"
chmod +x "$APP_DIR/Contents/MacOS/skiff"

ICON_PNG="$(cd "$(dirname "$0")/.." && pwd)/assets/app-icon.png"
ICON_PLIST_ENTRY=""
if [ -f "$ICON_PNG" ] && command -v sips >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1; then
  ICONSET="$STAGE_DIR/AppIcon.iconset"
  mkdir -p "$ICONSET"
  for sz in 16 32 128 256 512; do
    sips -z "$sz" "$sz" "$ICON_PNG" --out "$ICONSET/icon_${sz}x${sz}.png" >/dev/null
    sz2=$((sz * 2))
    sips -z "$sz2" "$sz2" "$ICON_PNG" --out "$ICONSET/icon_${sz}x${sz}@2x.png" >/dev/null
  done
  iconutil -c icns "$ICONSET" -o "$APP_DIR/Contents/Resources/AppIcon.icns"
  ICON_PLIST_ENTRY="  <key>CFBundleIconFile</key>
  <string>AppIcon</string>"
fi

cat > "$APP_DIR/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleExecutable</key>
  <string>skiff</string>
${ICON_PLIST_ENTRY}
  <key>CFBundleIdentifier</key>
  <string>io.skiff.desktop</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>Skiff</string>
  <key>CFBundleDisplayName</key>
  <string>Skiff</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundleVersion</key>
  <string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key>
  <string>12.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key>
  <true/>
</dict>
</plist>
EOF

# Ad-hoc sign on macOS so Apple Silicon / Gatekeeper executes cleanly without a paid cert.
# If APPLE_SIGNING_IDENTITY is provided in CI, use it instead.
if command -v codesign >/dev/null 2>&1; then
  SIGN_ID="${APPLE_SIGNING_IDENTITY:--}"
  codesign --force --deep --sign "$SIGN_ID" "$APP_DIR"
fi

mkdir -p "$(dirname "$OUT_TAR_GZ")"
tar -C "$STAGE_DIR" -czf "$OUT_TAR_GZ" Skiff.app
echo "Packaged $OUT_TAR_GZ"
