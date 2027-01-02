#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "${ROOT_DIR}"

APP_NAME="Cicada"
BUNDLE_ID="app.cicada.desktop"
VERSION="$(awk -F '"' '/^\[package\]/{p=1;next} /^\[/{p=0} p && /^version[[:space:]]*=/{print $2; exit}' Cargo.toml)"
VERSION="${VERSION:-0.1.0}"
ARCH="$(uname -m)"

if [ -z "${SIGN_IDENTITY+x}" ] || [ -z "${SIGN_IDENTITY}" ]; then
  DETECTED_ID="$(security find-identity -v -p codesigning 2>/dev/null \
    | sed -n 's/.*"\(Developer ID Application: [^"]*\)".*/\1/p' \
    | head -n 1 || true)"
  SIGN_IDENTITY="${DETECTED_ID:--}"
fi

REQUIRE_NOTARIZED="${REQUIRE_NOTARIZED:-0}"
APPLE_API_KEY="${APPLE_API_KEY:-}"
APPLE_API_ISSUER="${APPLE_API_ISSUER:-}"
APPLE_API_KEY_PATH="${APPLE_API_KEY_PATH:-}"
NOTARY_PROFILE="${NOTARY_PROFILE:-}"

DIST_DIR="${ROOT_DIR}/dist"
BUNDLE_DIR="${DIST_DIR}/${APP_NAME}.app"
CONTENTS="${BUNDLE_DIR}/Contents"
DMG_PATH="${DIST_DIR}/${APP_NAME}-${VERSION}-${ARCH}.dmg"
SHA_PATH="${DMG_PATH}.sha256"

echo "[1/6] Building release binary (v${VERSION}, ${ARCH})..."
cargo build --release

echo "[2/6] Assembling ${BUNDLE_DIR}..."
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

echo "[3/6] Signing bundle (identity: ${SIGN_IDENTITY})..."
xattr -cr "${BUNDLE_DIR}"
CODESIGN_EXTRA=()
DMG_SIGN_EXTRA=()
if [ "${SIGN_IDENTITY}" != "-" ]; then
  CODESIGN_EXTRA=(--options runtime --timestamp)
  DMG_SIGN_EXTRA=(--timestamp)
fi
if [ -f "${CONTENTS}/Resources/bin/mihomo" ]; then
  codesign --force "${CODESIGN_EXTRA[@]}" --sign "${SIGN_IDENTITY}" "${CONTENTS}/Resources/bin/mihomo"
fi
codesign --force "${CODESIGN_EXTRA[@]}" --sign "${SIGN_IDENTITY}" --identifier "${BUNDLE_ID}" "${BUNDLE_DIR}"
codesign --verify --deep --strict --verbose=2 "${BUNDLE_DIR}"

echo "[4/6] Creating and signing compressed DMG installer..."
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
if [ "${SIGN_IDENTITY}" != "-" ]; then
  codesign --force "${DMG_SIGN_EXTRA[@]}" --sign "${SIGN_IDENTITY}" "${DMG_PATH}"
  codesign --verify --strict --verbose=2 "${DMG_PATH}"
fi
hdiutil verify "${DMG_PATH}" >/dev/null

echo "[5/6] Notarizing DMG (if credentials provided)..."
NOTARY_ARGS=()
if [ -n "${APPLE_API_KEY}" ] && [ -n "${APPLE_API_ISSUER}" ] && [ -n "${APPLE_API_KEY_PATH}" ]; then
  if [ ! -f "${APPLE_API_KEY_PATH}" ]; then
    echo "ERROR: APPLE_API_KEY_PATH not found: ${APPLE_API_KEY_PATH}" >&2
    exit 1
  fi
  NOTARY_ARGS=(--key "${APPLE_API_KEY_PATH}" --key-id "${APPLE_API_KEY}" --issuer "${APPLE_API_ISSUER}")
elif [ -n "${NOTARY_PROFILE}" ]; then
  NOTARY_ARGS=(--keychain-profile "${NOTARY_PROFILE}")
fi

if [ "${#NOTARY_ARGS[@]}" -gt 0 ]; then
  if [ "${SIGN_IDENTITY}" = "-" ]; then
    echo "ERROR: Notarization requires a Developer ID Application signing identity." >&2
    exit 1
  fi
  xcrun notarytool submit "${DMG_PATH}" "${NOTARY_ARGS[@]}" --wait
  xcrun stapler staple "${DMG_PATH}"
  xcrun stapler validate "${DMG_PATH}"
  spctl -a -vv --type open --context context:primary-signature "${DMG_PATH}"
  VERIFY_MNT="$(mktemp -d)"
  hdiutil attach -nobrowse -readonly -mountpoint "${VERIFY_MNT}" "${DMG_PATH}" >/dev/null
  spctl -a -vv --type execute "${VERIFY_MNT}/${APP_NAME}.app" || true
  hdiutil detach "${VERIFY_MNT}" -quiet || hdiutil detach "${VERIFY_MNT}" -force -quiet || true
  rmdir "${VERIFY_MNT}" 2>/dev/null || true
elif [ "${REQUIRE_NOTARIZED}" = "1" ]; then
  echo "ERROR: REQUIRE_NOTARIZED=1 but no notary credentials provided (APPLE_API_KEY/APPLE_API_ISSUER/APPLE_API_KEY_PATH or NOTARY_PROFILE)." >&2
  exit 1
else
  echo "  Skipping notarization (no APPLE_API_KEY* or NOTARY_PROFILE set)."
fi

echo "[6/6] Writing SHA-256 checksum..."
(cd "${DIST_DIR}" && shasum -a 256 "$(basename "${DMG_PATH}")" > "$(basename "${SHA_PATH}")")

echo ""
echo "Done:"
echo "  App : ${BUNDLE_DIR} ($(du -sh "${BUNDLE_DIR}" | awk '{print $1}'))"
echo "  DMG : ${DMG_PATH} ($(du -sh "${DMG_PATH}" | awk '{print $1}'))"
echo "  SHA : ${SHA_PATH}"
