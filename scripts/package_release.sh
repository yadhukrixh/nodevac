#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
BUILD_DIR="$ROOT_DIR/build"
APP_BUNDLE="$BUILD_DIR/NodeVac.app"
DIST_DIR="$BUILD_DIR/dist"

VERSION="${1:-}"
if [[ -z "$VERSION" ]]; then
    VERSION="$(/usr/libexec/PlistBuddy -c "Print :CFBundleShortVersionString" "$ROOT_DIR/app/Resources/Info.plist" 2>/dev/null || echo "0.2.0")"
fi
VERSION="${VERSION#v}"

if [[ ! -d "$APP_BUNDLE" ]]; then
    "$ROOT_DIR/scripts/build.sh"
fi

rm -rf "$DIST_DIR"
mkdir -p "$DIST_DIR"

DMG_NAME="NodeVac-v${VERSION}-arm64.dmg"
ZIP_NAME="NodeVac-v${VERSION}-arm64.zip"
STAGE_DIR="$BUILD_DIR/dmg-stage"

rm -rf "$STAGE_DIR"
mkdir -p "$STAGE_DIR"
cp -R "$APP_BUNDLE" "$STAGE_DIR/"
ln -s /Applications "$STAGE_DIR/Applications"

echo "==> Creating $DMG_NAME..."
hdiutil create \
    -volname "NodeVac" \
    -srcfolder "$STAGE_DIR" \
    -ov \
    -format UDZO \
    "$DIST_DIR/$DMG_NAME" >/dev/null
rm -rf "$STAGE_DIR"

echo "==> Creating $ZIP_NAME..."
ditto -c -k --keepParent "$APP_BUNDLE" "$DIST_DIR/$ZIP_NAME"

echo "==> Generating SHA256SUMS.txt..."
(cd "$DIST_DIR" && shasum -a 256 "$DMG_NAME" "$ZIP_NAME" > SHA256SUMS.txt)

echo "==> Release artifacts ready in $DIST_DIR:"
ls -lh "$DIST_DIR"
cat "$DIST_DIR/SHA256SUMS.txt"
