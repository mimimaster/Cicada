#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "${ROOT_DIR}"

APP_NAME="Cicada"
BUNDLE_ID="app.cicada.desktop"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)"
VERSION="${VERSION:-0.1.0}"
ARCH="$(uname -m)"
SIGN_IDENTITY="${SIGN_IDENTITY:--}"

DIST_DIR="${ROOT_DIR}/dist"
BUNDLE_DIR="${DIST_DIR}/${APP_NAME}.app"
CONTENTS="${BUNDLE_DIR}/Contents"
DMG_PATH="${DIST_DIR}/${APP_NAME}-${VERSION}-${ARCH}.dmg"
SHA_PATH="${DMG_PATH}.sha256"

echo "[1/5] Building release binary (v${VERSION}, ${ARCH})..."
cargo build --release

echo "[2/5] Assembling ${BUNDLE_DIR}..."
rm -rf "${BUNDLE_DIR}"
mkdir -p "${CONTENTS}/MacOS" "${CONTENTS}/Resources/bin"

cp "target/release/cicada" "${CONTENTS}/MacOS/cicada"
chmod 755 "${CONTENTS}/MacOS/cicada"

if [ -f "assets/AppIcon.icns" ]; then
  cp "assets/AppIcon.icns" "${CONTENTS}/Resources/AppIcon.icns"
fi

if [ -f "LICENSE" ]; then
  cp "LICENSE" "${CONTENTS}/Resources/LICENSE"
fi

MIHOMO_BIN="${MIHOMO_BIN:-$(command -v mihomo || true)}"
if [ -n "${MIHOMO_BIN}" ] && [ -f "${MIHOMO_BIN}" ]; then
  cp "${MIHOMO_BIN}" "${CONTENTS}/Resources/bin/mihomo"
  chmod 755 "${CONTENTS}/Resources/bin/mihomo"
  echo "  Bundled mihomo: $("${MIHOMO_BIN}" -v | head -n 1)"
else
  echo "  Warning: mihomo binary not found; app will rely on system/external kernel."
fi

cat > "${CONTENTS}/Info.plist" << EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>cicada</string>
  <key>CFBundleIdentifier</key><string>${BUNDLE_ID}</string>
  <key>CFBundleName</key><string>${APP_NAME}</string>
  <key>CFBundleDisplayName</key><string>${APP_NAME}</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
  <key>NSAppTransportSecurity</key>
  <dict>
    <key>NSAllowsLocalNetworking</key><true/>
  </dict>
</dict>
</plist>
EOF

echo "[3/5] Signing bundle (identity: ${SIGN_IDENTITY})..."
xattr -cr "${BUNDLE_DIR}"
if [ -f "${CONTENTS}/Resources/bin/mihomo" ]; then
  codesign --force --sign "${SIGN_IDENTITY}" "${CONTENTS}/Resources/bin/mihomo"
fi
codesign --force --sign "${SIGN_IDENTITY}" --identifier "${BUNDLE_ID}" "${BUNDLE_DIR}"
codesign --verify --deep --strict --verbose=2 "${BUNDLE_DIR}"

echo "[4/5] Creating compressed DMG installer..."
STAGING_DIR="$(mktemp -d)"
trap 'rm -rf "${STAGING_DIR}"' EXIT
cp -R "${BUNDLE_DIR}" "${STAGING_DIR}/${APP_NAME}.app"
ln -s /Applications "${STAGING_DIR}/Applications"
rm -f "${DMG_PATH}" "${SHA_PATH}"
hdiutil create \
  -volname "${APP_NAME} ${VERSION}" \
  -srcfolder "${STAGING_DIR}" \
  -ov \
  -format UDZO \
  -imagekey zlib-level=9 \
  "${DMG_PATH}" >/dev/null
hdiutil verify "${DMG_PATH}" >/dev/null

echo "[5/5] Writing SHA-256 checksum..."
(cd "${DIST_DIR}" && shasum -a 256 "$(basename "${DMG_PATH}")" > "$(basename "${SHA_PATH}")")

echo ""
echo "Done:"
echo "  App : ${BUNDLE_DIR} ($(du -sh "${BUNDLE_DIR}" | awk '{print $1}'))"
echo "  DMG : ${DMG_PATH} ($(du -sh "${DMG_PATH}" | awk '{print $1}'))"
echo "  SHA : ${SHA_PATH}"
