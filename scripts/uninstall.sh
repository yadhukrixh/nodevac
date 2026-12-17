#!/usr/bin/env bash
set -euo pipefail

PURGE_DATA=0
if [[ "${1:-}" == "--purge" ]]; then
    PURGE_DATA=1
fi

LAUNCH_AGENTS_DIR="$HOME/Library/LaunchAgents"
BIN_DIR="$HOME/.local/bin"

echo "==> Stopping background daemon and removing LaunchAgents..."
for plist in \
    "$LAUNCH_AGENTS_DIR/com.nodevac.daemon.plist" \
    "$LAUNCH_AGENTS_DIR/com.nodevac.app.plist" \
    "$LAUNCH_AGENTS_DIR/com.nodehibernate.daemon.plist" \
    "$LAUNCH_AGENTS_DIR/com.nodehibernate.app.plist"; do
    if [[ -f "$plist" ]]; then
        launchctl unload -w "$plist" >/dev/null 2>&1 || true
        rm -f "$plist"
    fi
done

for bin in "$BIN_DIR/nodevac" "$BIN_DIR/node-hibernate"; do
    if [[ -x "$bin" ]]; then
        "$bin" daemon stop >/dev/null 2>&1 || true
        "$bin" shell-uninstall >/dev/null 2>&1 || true
        break
    fi
done

rm -f "$BIN_DIR/nodevac" "$BIN_DIR/node-hibernate"
rm -rf "$HOME/Applications/NodeVac.app" "/Applications/NodeVac.app" \
       "$HOME/Applications/NodeHibernate.app" "/Applications/NodeHibernate.app" 2>/dev/null || true

if [[ "$PURGE_DATA" -eq 1 ]]; then
    echo "==> Removing application metadata and logs..."
    rm -rf "$HOME/Library/Application Support/NodeVac" \
           "$HOME/Library/Application Support/NodeHibernate" \
           "$HOME/Library/Logs/NodeVac" \
           "$HOME/Library/Logs/NodeHibernate"
fi

echo "==> Uninstall complete. Registered development projects on disk were left untouched."
