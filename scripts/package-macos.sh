#!/usr/bin/env bash
set -euo pipefail

APP_NAME="SpaceTopo"
BUNDLE_ID="io.spacetopo.app"
VERSION="${1:-0.1.0}"
BINARY_PATH="${2:-target/release/spacetopo}"
OUT_DIR="dist"
APP_DIR="${OUT_DIR}/${APP_NAME}.app"
DMG_PATH="${OUT_DIR}/${APP_NAME}-macos.dmg"

rm -rf "${APP_DIR}" "${DMG_PATH}" "${OUT_DIR}/dmg-root" "${OUT_DIR}/AppIcon.iconset"
mkdir -p "${APP_DIR}/Contents/MacOS" "${APP_DIR}/Contents/Resources" "${OUT_DIR}/AppIcon.iconset"

cp "${BINARY_PATH}" "${APP_DIR}/Contents/MacOS/spacetopo"
chmod +x "${APP_DIR}/Contents/MacOS/spacetopo"

# Generate macOS .icns from assets/icon.png using built-in sips + iconutil
ICON_SRC="assets/icon.png"
ICONSET="${OUT_DIR}/AppIcon.iconset"
for size in 16 32 128 256 512; do
  sips -z "${size}" "${size}" "${ICON_SRC}" --out "${ICONSET}/icon_${size}x${size}.png" >/dev/null
  size2=$((size * 2))
  sips -z "${size2}" "${size2}" "${ICON_SRC}" --out "${ICONSET}/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "${ICONSET}" -o "${APP_DIR}/Contents/Resources/AppIcon.icns"

cat > "${APP_DIR}/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>
  <string>${APP_NAME}</string>
  <key>CFBundleDisplayName</key>
  <string>${APP_NAME}</string>
  <key>CFBundleIdentifier</key>
  <string>${BUNDLE_ID}</string>
  <key>CFBundleVersion</key>
  <string>${VERSION}</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundleExecutable</key>
  <string>spacetopo</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>LSMinimumSystemVersion</key>
  <string>12.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>LSApplicationCategoryType</key>
  <string>public.app-category.utilities</string>
</dict>
</plist>
EOF

# Ad-hoc sign so Apple Silicon accepts the bundle cleanly
codesign --force --deep --sign - "${APP_DIR}"

# Build drag-to-Applications DMG
mkdir -p "${OUT_DIR}/dmg-root"
cp -R "${APP_DIR}" "${OUT_DIR}/dmg-root/"
ln -s /Applications "${OUT_DIR}/dmg-root/Applications"
hdiutil create -volname "${APP_NAME}" -srcfolder "${OUT_DIR}/dmg-root" -ov -format UDZO "${DMG_PATH}"

echo "Built ${DMG_PATH}"
