#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
ENGINE_DIR="$ROOT_DIR/engine"
APP_SRC_DIR="$ROOT_DIR/app"
BUILD_DIR="$ROOT_DIR/build"
APP_BUNDLE="$BUILD_DIR/NodeVac.app"

CLT_BIN="/Library/Developer/CommandLineTools/usr/bin"
SDK_PATH="/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk"

if [[ -d "$CLT_BIN" ]]; then
    export DEVELOPER_DIR="/Library/Developer/CommandLineTools"
    export PATH="$CLT_BIN:$PATH"
    export CC="$CLT_BIN/clang"
    SWIFTC="$CLT_BIN/swiftc"
    STRIP_BIN="$CLT_BIN/strip"
else
    SWIFTC="$(command -v swiftc)"
    STRIP_BIN="$(command -v strip)"
fi

if [[ -z "${CARGO_HOME:-}" && ! -w "${HOME}/.cargo/registry" ]]; then
    export CARGO_HOME="/tmp/nh-cargo"
    mkdir -p "$CARGO_HOME/registry"
    [[ -d "$HOME/.cargo/registry/cache" ]] && ln -sfn "$HOME/.cargo/registry/cache" "$CARGO_HOME/registry/cache"
    [[ -d "$HOME/.cargo/registry/index" ]] && ln -sfn "$HOME/.cargo/registry/index" "$CARGO_HOME/registry/index"
fi

echo "==> Building Rust release binaries (node-hibernate, node-hibernated)..."
(cd "$ENGINE_DIR" && cargo build --release --offline)

echo "==> Compiling SwiftUI application (NodeVac)..."
mkdir -p "$BUILD_DIR"
MODULE_CACHE="${TMPDIR:-/tmp}/swift-module-cache"
mkdir -p "$MODULE_CACHE"

SWIFT_FLAGS=(
    -O
    -whole-module-optimization
    -parse-as-library
    -module-cache-path "$MODULE_CACHE"
    -target arm64-apple-macosx13.0
    -framework SwiftUI
    -framework AppKit
    -framework UserNotifications
    -framework Foundation
)
if [[ -d "$SDK_PATH" ]]; then
    SWIFT_FLAGS+=(-sdk "$SDK_PATH")
fi

"$SWIFTC" "${SWIFT_FLAGS[@]}" \
    "$APP_SRC_DIR"/Sources/NodeHibernateApp/*.swift \
    -o "$BUILD_DIR/NodeVac"

"$STRIP_BIN" -x "$BUILD_DIR/NodeVac"

echo "==> Assembling $APP_BUNDLE..."
rm -rf "$APP_BUNDLE" "$BUILD_DIR/NodeHibernate.app" "$BUILD_DIR/NodeHibernate"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources"

cp "$APP_SRC_DIR/Resources/Info.plist" "$APP_BUNDLE/Contents/Info.plist"
cp "$APP_SRC_DIR/Resources/AppIcon.icns" "$APP_BUNDLE/Contents/Resources/AppIcon.icns"
cp "$APP_SRC_DIR/Resources/nodevac-logo.png" "$APP_BUNDLE/Contents/Resources/nodevac-logo.png"
cp "$APP_SRC_DIR/Resources/menubar-icon.png" "$APP_BUNDLE/Contents/Resources/menubar-icon.png"
cp "$APP_SRC_DIR/Resources/menubar-icon@2x.png" "$APP_BUNDLE/Contents/Resources/menubar-icon@2x.png"
cp "$ROOT_DIR/shell/node-hibernate.zsh" "$APP_BUNDLE/Contents/Resources/nodevac.zsh"

cp "$BUILD_DIR/NodeVac" "$APP_BUNDLE/Contents/MacOS/NodeVac"
cp "$ENGINE_DIR/target/release/node-hibernate" "$APP_BUNDLE/Contents/MacOS/node-hibernate"
cp "$ENGINE_DIR/target/release/node-hibernated" "$APP_BUNDLE/Contents/MacOS/node-hibernated"

chmod +x "$APP_BUNDLE/Contents/MacOS/NodeVac" \
         "$APP_BUNDLE/Contents/MacOS/node-hibernate" \
         "$APP_BUNDLE/Contents/MacOS/node-hibernated"

if command -v codesign >/dev/null 2>&1; then
    codesign --force --deep --sign - "$APP_BUNDLE" >/dev/null 2>&1 || true
fi

echo "==> Build complete:"
du -sh "$APP_BUNDLE"
ls -lh "$APP_BUNDLE/Contents/MacOS/"
