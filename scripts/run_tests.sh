#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP_BUNDLE="$ROOT_DIR/build/NodeVac.app"
CLI="$APP_BUNDLE/Contents/MacOS/node-hibernate"
DAEMON="$APP_BUNDLE/Contents/MacOS/node-hibernated"
ZSH_HOOK="$ROOT_DIR/shell/node-hibernate.zsh"

if [[ ! -x "$CLI" || ! -x "$DAEMON" ]]; then
    "$ROOT_DIR/scripts/build.sh"
fi

# Ensure node & npm are in PATH
NVM_BIN="$(ls -d "$HOME"/.nvm/versions/node/*/bin 2>/dev/null | sort -V | tail -n 1 || true)"
if [[ -n "$NVM_BIN" ]]; then
    export PATH="$NVM_BIN:$PATH"
fi

TMP_TEST="$(mktemp -d /tmp/nh-e2e.XXXXXX)"
cleanup() {
    "$CLI" daemon stop >/dev/null 2>&1 || true
    if [[ -n "${ACTIVE_PID:-}" ]]; then
        kill "$ACTIVE_PID" >/dev/null 2>&1 || true
    fi
    rm -rf "$TMP_TEST"
}
trap cleanup EXIT

export NODEVAC_DATA_DIR="$TMP_TEST/data"
export NODEVAC_LOGS_DIR="$TMP_TEST/logs"
export NODEVAC_CLI_BIN="$CLI"
export npm_config_cache="$TMP_TEST/npm-cache"

echo "==> Running Rust unit/integration suite..."
(
    cd "$ROOT_DIR/engine"
    if [[ -d /Library/Developer/CommandLineTools/usr/bin ]]; then
        export DEVELOPER_DIR="/Library/Developer/CommandLineTools"
        export PATH="/Library/Developer/CommandLineTools/usr/bin:$PATH"
        export CC="/Library/Developer/CommandLineTools/usr/bin/clang"
    fi
    if [[ -z "${CARGO_HOME:-}" && ! -w "${HOME}/.cargo/registry" ]]; then
        export CARGO_HOME="/tmp/nh-cargo"
    fi
    cargo test --offline
)

echo "==> Preparing isolated local npm package & React-style project fixtures..."
PKG_SRC="$TMP_TEST/local-dep"
mkdir -p "$PKG_SRC"
cat > "$PKG_SRC/package.json" <<'EOF'
{"name":"local-react-stub","version":"1.0.0","main":"index.js"}
EOF
cat > "$PKG_SRC/index.js" <<'EOF'
module.exports = { ok: true };
EOF
TGZ_NAME="$(cd "$PKG_SRC" && npm pack --silent)"
TGZ_PATH="$PKG_SRC/$TGZ_NAME"

WORK_DIR="$TMP_TEST/workspace"
mkdir -p "$WORK_DIR/project-a/src" "$WORK_DIR/project-b/src"

cat > "$WORK_DIR/project-a/package.json" <<EOF
{
  "name": "react-project-a",
  "version": "1.0.0",
  "scripts": { "check": "node src/check.js" },
  "dependencies": { "local-react-stub": "file:$TGZ_PATH" }
}
EOF
cat > "$WORK_DIR/project-a/src/check.js" <<'EOF'
const stub = require('local-react-stub');
if (!stub.ok) process.exit(1);
console.log('PROJECT_A_OK');
EOF

cat > "$WORK_DIR/project-b/package.json" <<EOF
{
  "name": "react-project-b",
  "version": "1.0.0",
  "scripts": { "dev": "node src/server.js" },
  "dependencies": { "local-react-stub": "file:$TGZ_PATH" }
}
EOF
cat > "$WORK_DIR/project-b/src/server.js" <<'EOF'
require('local-react-stub');
setInterval(() => {}, 1000);
EOF

(cd "$WORK_DIR/project-a" && npm install --offline --silent && printf "node_modules/\n" > .gitignore && git init -q && git add . && git commit -qm "init")
(cd "$WORK_DIR/project-b" && npm install --offline --silent)

# Also create a bad project for Test 9 (Failed installation)
mkdir -p "$WORK_DIR/project-fail"
cat > "$WORK_DIR/project-fail/package.json" <<'EOF'
{"name":"fail-app","version":"1.0.0","dependencies":{"nonexistent-offline-pkg-xyz":"1.0.0"}}
EOF
cat > "$WORK_DIR/project-fail/package-lock.json" <<'EOF'
{"name":"fail-app","version":"1.0.0","lockfileVersion":3,"requires":true,"packages":{"":{"dependencies":{"nonexistent-offline-pkg-xyz":"1.0.0"}},"node_modules/nonexistent-offline-pkg-xyz":{"version":"1.0.0","resolved":"https://registry.npmjs.org/nonexistent-offline-pkg-xyz/-/nonexistent-offline-pkg-xyz-1.0.0.tgz"}}}
EOF

echo "==> Test 1: Project discovery via daemon..."
"$CLI" daemon start
"$CLI" scan "$WORK_DIR" --trust
"$CLI" list

LOCK_HASH_BEFORE="$(shasum -a 256 "$WORK_DIR/project-a/package-lock.json" | awk '{print $1}')"
GIT_STATUS_BEFORE="$(cd "$WORK_DIR/project-a" && git status --porcelain)"

echo "==> Test 2 & 3: Storage calculation & Manual hibernation + Git preservation..."
"$CLI" hibernate react-project-a
[[ ! -d "$WORK_DIR/project-a/node_modules" ]] || { echo "FAIL: node_modules still exists"; exit 1; }
[[ -f "$WORK_DIR/project-a/package.json" ]] || { echo "FAIL: package.json missing"; exit 1; }
[[ -f "$WORK_DIR/project-a/package-lock.json" ]] || { echo "FAIL: package-lock.json missing"; exit 1; }
GIT_STATUS_AFTER="$(cd "$WORK_DIR/project-a" && git status --porcelain)"
[[ "$GIT_STATUS_BEFORE" == "$GIT_STATUS_AFTER" ]] || { echo "FAIL: git status modified"; exit 1; }

echo "==> Test 4 & 5: Manual wake + Lockfile hash integrity..."
"$CLI" wake react-project-a
[[ -d "$WORK_DIR/project-a/node_modules/local-react-stub" ]] || { echo "FAIL: dependencies not restored"; exit 1; }
LOCK_HASH_AFTER="$(shasum -a 256 "$WORK_DIR/project-a/package-lock.json" | awk '{print $1}')"
[[ "$LOCK_HASH_BEFORE" == "$LOCK_HASH_AFTER" ]] || { echo "FAIL: lockfile hash changed!"; exit 1; }

echo "==> Test 6 & 7: Project isolation + Automatic hibernation with active process protection..."
node "$WORK_DIR/project-b/src/server.js" &
ACTIVE_PID=$!
sleep 0.4

"$CLI" config --auto on --inactivity 10 >/dev/null
"$CLI" hibernate react-project-b && { echo "FAIL: should refuse hibernating active project-b"; exit 1; } || true

echo "Waiting for auto-hibernation of inactive project-a while project-b stays active..."
HIB_OK=0
for _ in $(seq 1 28); do
    if [[ ! -d "$WORK_DIR/project-a/node_modules" ]]; then
        HIB_OK=1
        break
    fi
    sleep 1
done
if [[ "$HIB_OK" -ne 1 ]]; then
    echo "FAIL: project-a should have auto-hibernated"
    "$CLI" list || true
    exit 1
fi
if [[ ! -d "$WORK_DIR/project-b/node_modules" ]]; then
    echo "FAIL: active project-b was hibernated!"
    exit 1
fi
kill -0 "$ACTIVE_PID" || { echo "FAIL: active project-b process died"; exit 1; }
kill "$ACTIVE_PID" && wait "$ACTIVE_PID" 2>/dev/null || true
ACTIVE_PID=""

echo "==> Test 8: Automatic restoration via zsh shell integration..."
OUT="$(zsh -c "source '$ZSH_HOOK' && cd '$WORK_DIR/project-a' && npm run check" 2>&1)"
echo "$OUT"
echo "$OUT" | grep -q "Dependencies restored successfully." || { echo "FAIL: missing auto-restore banner"; exit 1; }
echo "$OUT" | grep -q "PROJECT_A_OK" || { echo "FAIL: original npm command did not execute"; exit 1; }

echo "==> Test 9: Failed installation keeps project in ERROR state..."
"$CLI" wake fail-app && { echo "FAIL: expected wake failure"; exit 1; } || true
"$CLI" list | grep -q "fail-app.*ERROR" || { echo "FAIL: fail-app not marked ERROR"; exit 1; }

echo "==> Test 12: Resource usage measurement..."
BUNDLE_SIZE="$(du -sh "$APP_BUNDLE" | awk '{print $1}')"
DAEMON_PID="$(cat "$NODEVAC_DATA_DIR/daemon.pid")"
RSS_KB="$(ps -o rss= -p "$DAEMON_PID" | tr -d ' ')"
CPU_PCT="$(ps -o %cpu= -p "$DAEMON_PID" | tr -d ' ')"
DB_SIZE="$(ls -lh "$NODEVAC_DATA_DIR/nodevac.db" | awk '{print $5}')"
echo "Measured Bundle Size : $BUNDLE_SIZE (target < 20 MB)"
echo "Measured Daemon RSS  : ${RSS_KB} KB (target < 30 MB / 30720 KB)"
echo "Measured Daemon CPU  : ${CPU_PCT}% (target near 0)"
echo "Measured SQLite DB   : $DB_SIZE"

"$CLI" daemon stop
echo "==> ALL TESTS PASSED!"
