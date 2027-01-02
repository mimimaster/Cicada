#!/usr/bin/env bash
set -euo pipefail

# Build and package Cicada for Linux (arm64 / amd64) as both .deb and portable .tar.gz.
# Usage:
#   ./scripts/bundle-linux.sh [arm64|amd64]

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

HOST_ARCH="$(uname -m)"
REQ_ARCH="${1:-}"
if [ -z "$REQ_ARCH" ]; then
  case "$HOST_ARCH" in
    aarch64|arm64) REQ_ARCH="arm64" ;;
    x86_64|amd64)  REQ_ARCH="amd64" ;;
    *) echo "Unsupported host arch: $HOST_ARCH" >&2; exit 1 ;;
  esac
fi

case "$REQ_ARCH" in
  arm64|aarch64)
    DEB_ARCH="arm64"
    RUST_TARGET="aarch64-unknown-linux-gnu"
    MIHOMO_ASSET_PATTERN='mihomo-linux-arm64-v.*\.gz$'
    ;;
  amd64|x86_64)
    DEB_ARCH="amd64"
    RUST_TARGET="x86_64-unknown-linux-gnu"
    MIHOMO_ASSET_PATTERN='mihomo-linux-amd64-compatible-v.*\.gz$'
    ;;
  *)
    echo "Usage: $0 [arm64|amd64]" >&2
    exit 1
    ;;
esac

VERSION="$(awk -F '"' '/^\[package\]/{p=1;next} /^\[/{p=0} p && /^version[[:space:]]*=/{print $2; exit}' Cargo.toml)"
DIST_DIR="$ROOT/dist"
CACHE_DIR="$DIST_DIR/.cache-linux-$DEB_ARCH"
mkdir -p "$DIST_DIR" "$CACHE_DIR"

echo "[1/5] Building Linux release binary (v${VERSION}, ${DEB_ARCH} / ${RUST_TARGET})..."
if [ "$HOST_ARCH" = "aarch64" ] && [ "$DEB_ARCH" = "arm64" ] || [ "$HOST_ARCH" = "x86_64" ] && [ "$DEB_ARCH" = "amd64" ]; then
  cargo build --release
  CICADA_BIN="$ROOT/target/release/cicada"
else
  if [ "$DEB_ARCH" = "amd64" ]; then
    export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER="${CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER:-x86_64-linux-gnu-gcc}"
    export CC_x86_64_unknown_linux_gnu="${CC_x86_64_unknown_linux_gnu:-x86_64-linux-gnu-gcc}"
    export AR_x86_64_unknown_linux_gnu="${AR_x86_64_unknown_linux_gnu:-x86_64-linux-gnu-ar}"
  elif [ "$DEB_ARCH" = "arm64" ]; then
    export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER="${CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER:-aarch64-linux-gnu-gcc}"
    export CC_aarch64_unknown_linux_gnu="${CC_aarch64_unknown_linux_gnu:-aarch64-linux-gnu-gcc}"
    export AR_aarch64_unknown_linux_gnu="${AR_aarch64_unknown_linux_gnu:-aarch64-linux-gnu-ar}"
  fi
  cargo build --release --target "$RUST_TARGET"
  CICADA_BIN="$ROOT/target/$RUST_TARGET/release/cicada"
fi

if [ ! -f "$CICADA_BIN" ]; then
  echo "ERROR: release binary not found at $CICADA_BIN" >&2
  exit 1
fi

echo "[2/5] Resolving mihomo binary (${DEB_ARCH})..."
MIHOMO_BIN="${MIHOMO_BIN:-$CACHE_DIR/mihomo}"
if [ ! -f "$MIHOMO_BIN" ]; then
  CURL_AUTH=()
  if [ -n "${GITHUB_TOKEN:-}" ]; then
    CURL_AUTH=(-H "Authorization: Bearer ${GITHUB_TOKEN}")
  fi
  URL="$(curl -fsSL -H 'User-Agent: Cicada-Builder' "${CURL_AUTH[@]}" \
    https://api.github.com/repos/MetaCubeX/mihomo/releases/latest \
    | python3 -c "
import sys, json, re
pat = re.compile(r'${MIHOMO_ASSET_PATTERN}')
data = json.load(sys.stdin)
for a in data.get('assets', []):
    if pat.search(a['name']):
        print(a['browser_download_url'])
        sys.exit(0)
# fallback without -compatible for amd64
for a in data.get('assets', []):
    if re.search(r'mihomo-linux-${DEB_ARCH}-v.*\.gz$', a['name']):
        print(a['browser_download_url'])
        sys.exit(0)
sys.exit(1)
")"
  echo "  Downloading $URL"
  curl -fsSL "$URL" -o "$CACHE_DIR/mihomo.gz"
  gzip -dc "$CACHE_DIR/mihomo.gz" > "$MIHOMO_BIN"
  chmod 755 "$MIHOMO_BIN"
fi
echo "  Mihomo binary: $MIHOMO_BIN ($(du -sh "$MIHOMO_BIN" | awk '{print $1}'))"

echo "[3/5] Building portable .tar.gz..."
TAR_STAGE="$DIST_DIR/Cicada-${VERSION}-linux-${DEB_ARCH}"
rm -rf "$TAR_STAGE"
mkdir -p "$TAR_STAGE/bin"
cp "$CICADA_BIN" "$TAR_STAGE/cicada"
cp "$MIHOMO_BIN" "$TAR_STAGE/bin/mihomo"
cp "$ROOT/assets/app-icon-144.png" "$TAR_STAGE/cicada.png"
chmod 755 "$TAR_STAGE/cicada" "$TAR_STAGE/bin/mihomo"

TAR_PATH="$DIST_DIR/Cicada-${VERSION}-linux-${DEB_ARCH}.tar.gz"
tar -czf "$TAR_PATH" -C "$DIST_DIR" "Cicada-${VERSION}-linux-${DEB_ARCH}"
rm -rf "$TAR_STAGE"

echo "[4/5] Building .deb package..."
DEB_ROOT="$DIST_DIR/.deb-${DEB_ARCH}"
rm -rf "$DEB_ROOT"
mkdir -p \
  "$DEB_ROOT/DEBIAN" \
  "$DEB_ROOT/usr/bin" \
  "$DEB_ROOT/usr/lib/cicada" \
  "$DEB_ROOT/usr/share/applications" \
  "$DEB_ROOT/usr/share/icons/hicolor/128x128/apps"

cp "$CICADA_BIN" "$DEB_ROOT/usr/bin/cicada"
cp "$MIHOMO_BIN" "$DEB_ROOT/usr/lib/cicada/mihomo"
cp "$ROOT/assets/app-icon-144.png" "$DEB_ROOT/usr/share/icons/hicolor/128x128/apps/app.cicada.desktop.png"
chmod 755 "$DEB_ROOT/usr/bin/cicada" "$DEB_ROOT/usr/lib/cicada/mihomo"

cat > "$DEB_ROOT/usr/share/applications/app.cicada.desktop.desktop" <<'EOF'
[Desktop Entry]
Name=Cicada
Comment=Lightweight native Mihomo proxy client and per-app traffic ledger
Exec=/usr/bin/cicada
Icon=app.cicada.desktop
Terminal=false
Type=Application
Categories=Network;Utility;
StartupWMClass=app.cicada.desktop
EOF

INSTALLED_KB="$(du -sk "$DEB_ROOT/usr" | awk '{print $1}')"
cat > "$DEB_ROOT/DEBIAN/control" <<EOF
Package: cicada
Version: ${VERSION}
Section: net
Priority: optional
Architecture: ${DEB_ARCH}
Installed-Size: ${INSTALLED_KB}
Depends: libc6, libxkbcommon0
Recommends: libdbus-1-3, polkitd | policykit-1
Maintainer: Cicada Authors <noreply@cicada.app>
Description: Ultra-lightweight native Rust proxy client and traffic ledger
 Cicada is a native Mihomo (Clash.Meta) desktop client with per-app traffic
 analytics, low-memory UI, system proxy switching, and privileged TUN mode.
EOF

DEB_PATH="$DIST_DIR/cicada_${VERSION}_${DEB_ARCH}.deb"
dpkg-deb --root-owner-group --build "$DEB_ROOT" "$DEB_PATH" >/dev/null
rm -rf "$DEB_ROOT"

echo "[5/5] Writing SHA-256 checksums..."
(cd "$DIST_DIR" && sha256sum "$(basename "$TAR_PATH")" > "$(basename "$TAR_PATH").sha256")
(cd "$DIST_DIR" && sha256sum "$(basename "$DEB_PATH")" > "$(basename "$DEB_PATH").sha256")

echo ""
echo "Done (${DEB_ARCH}):"
echo "  DEB : $DEB_PATH ($(du -sh "$DEB_PATH" | awk '{print $1}'))"
echo "  TAR : $TAR_PATH ($(du -sh "$TAR_PATH" | awk '{print $1}'))"
