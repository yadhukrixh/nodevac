#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP_BUNDLE="$ROOT_DIR/build/NodeVac.app"
INSTALL_APP_DIR="$HOME/Applications"
BIN_DIR="$HOME/.local/bin"
LAUNCH_AGENTS_DIR="$HOME/Library/LaunchAgents"
PLIST_PATH="$LAUNCH_AGENTS_DIR/com.nodevac.daemon.plist"
LEGACY_PLIST="$LAUNCH_AGENTS_DIR/com.nodehibernate.daemon.plist"
LEGACY_APP_PLIST="$LAUNCH_AGENTS_DIR/com.nodehibernate.app.plist"
LOGS_DIR="$HOME/Library/Logs/NodeVac"

if [[ "${1:-}" == "--system" ]]; then
    INSTALL_APP_DIR="/Applications"
fi

if [[ ! -d "$APP_BUNDLE" ]]; then
    "$ROOT_DIR/scripts/build.sh"
fi

# Cleanly migrate away from legacy NodeHibernate LaunchAgents/app
for old_plist in "$LEGACY_PLIST" "$LEGACY_APP_PLIST"; do
    if [[ -f "$old_plist" ]]; then
        launchctl unload -w "$old_plist" >/dev/null 2>&1 || true
        rm -f "$old_plist"
    fi
done
rm -rf "$HOME/Applications/NodeHibernate.app" "/Applications/NodeHibernate.app" 2>/dev/null || true

mkdir -p "$INSTALL_APP_DIR" "$BIN_DIR" "$LAUNCH_AGENTS_DIR" "$LOGS_DIR"

TARGET_APP="$INSTALL_APP_DIR/NodeVac.app"
echo "==> Installing app bundle to $TARGET_APP..."
rm -rf "$TARGET_APP"
cp -R "$APP_BUNDLE" "$TARGET_APP"

echo "==> Linking CLI binaries to $BIN_DIR/nodevac and $BIN_DIR/node-hibernate..."
ln -sfn "$TARGET_APP/Contents/MacOS/node-hibernate" "$BIN_DIR/nodevac"
ln -sfn "$TARGET_APP/Contents/MacOS/node-hibernate" "$BIN_DIR/node-hibernate"

echo "==> Installing user LaunchAgent ($PLIST_PATH)..."
cat > "$PLIST_PATH" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.nodevac.daemon</string>
    <key>ProgramArguments</key>
    <array>
        <string>$TARGET_APP/Contents/MacOS/node-hibernated</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>
    <key>StandardOutPath</key>
    <string>$LOGS_DIR/launchd-stdout.log</string>
    <key>StandardErrorPath</key>
    <string>$LOGS_DIR/launchd-stderr.log</string>
</dict>
</plist>
EOF

launchctl unload -w "$PLIST_PATH" >/dev/null 2>&1 || true
launchctl load -w "$PLIST_PATH"

echo "==> Installation complete."
echo "Ensure $BIN_DIR is in your PATH."
echo "Optional: run 'nodevac shell-install' to enable automatic zsh restoration."
