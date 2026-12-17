# NodeVac

**A lightweight, native macOS menu-bar utility that automatically reclaims disk space from inactive `node_modules` directories—and transparently restores them when you come back.**

> **2.4 MB** total app bundle · **~10.8 MB** idle daemon RAM · **~0% CPU** · **Zero Electron or bundled runtimes**

---

## Table of Contents

- [The Problem](#the-problem)
- [Scope & Design Philosophy](#scope--design-philosophy)
- [How We Solved It](#how-we-solved-it)
- [Architecture & Directory Structure](#architecture--directory-structure)
- [Getting Started](#getting-started)
- [CLI Reference](#cli-reference)
- [Safety & Storage Guarantees](#safety--storage-guarantees)
- [Known Limitations](#known-limitations)
- [Measured Footprint & Benchmarks](#measured-footprint--benchmarks)
- [Testing & Troubleshooting](#testing--troubleshooting)

---

## The Problem

JavaScript and TypeScript developers commonly keep 10–30+ React, Next.js, Angular, and Node.js repositories on their machine. Each project carries its own `node_modules/` folder—frequently **300 MB to 1+ GB** apiece. Even when a repository sits untouched for days or weeks, its installed dependencies continue consuming tens of gigabytes of SSD space.

Existing workarounds force an uncomfortable tradeoff:
- **Manual cleanup (`rm -rf node_modules` / `npkill`)** frees space once, but gives no activity awareness and breaks your workflow when you switch back to a project.
- **Heavy desktop utilities** often ship Electron or embedded Node runtimes, defeating the goal of staying lightweight.
- **Naive activity heuristics** (such as checking whether VS Code or a terminal tab is open) either miss background dev servers or refuse to clean up projects that are merely open in an editor.

**NodeVac** solves this by treating `node_modules` as ephemeral, lockfile-reproducible state—safely vacuuming dependencies only when no build or dev server needs them, and restoring them automatically from your existing package manager cache when you run a command.

---

## Scope & Design Philosophy

NodeVac is intentionally focused as a **storage-optimization utility**, not a replacement package manager or cloud platform.

### Included in v1
- Native macOS **SwiftUI menu-bar app** + on-demand Dashboard window (`LSUIElement`, no Dock clutter).
- **Rust background engine** (`node-hibernated`) using macOS `FSEvents`, `libproc`/`sysctl`, and native `libsqlite3`.
- Support for **npm**, **pnpm**, **Yarn Classic**, and **Yarn Berry** via your existing system installations.
- **Filesystem-aware storage analytics** distinguishing logical size, allocated disk blocks, and true reclaimable space (accounting for hardlinks and symlinks).
- **Automatic inactivity vacuuming** with conservative process safety checks and configurable thresholds.
- **Reversible `zsh` shell integration** for automatic dependency restoration on command execution.
- **Internal and external SSD support** using macOS volume UUID detection (`UNAVAILABLE` state on disconnect).

### Explicitly Out of Scope (v1)
- No Electron, browser runtime, Docker, bundled Node.js, or bundled package managers.
- No custom dependency archive, centralized `node_modules` store, or cross-project deduplication.
- No automatic dependency upgrades or modifications to `package.json` or lockfiles.
- No kernel/filesystem extensions or cloud sync.
- Monorepo/workspace roots and conflicting-lockfile projects are detected and excluded from auto-hibernation rather than guessed.

---

## How We Solved It

### 1. Event-Driven Engine + Native Process Inspection
Instead of scanning the whole filesystem or relying on IDE window focus:
- **FSEvents** (`CoreServices`) watches registered development roots with 2-second coalescing while filtering out deep `node_modules/`, `.git/`, and `.next/` churn.
- **Process inspection** (`libproc` + `KERN_PROCARGS2` via a small C shim) inspects user-owned processes and associates protected tools (`node`, `npm`, `pnpm`, `yarn`, `vite`, `next`, `webpack`, `tsc`, `jest`, `vitest`, `eslint`, `prettier`, `nodemon`, `esbuild`, etc.) with exact project paths via `node_modules` executable paths, raw/canonicalized CWD and arguments, open file descriptors (`PROC_PIDLISTFDS`), and parent-process ancestry.
- Idle editor hosts (`Code Helper`, `Cursor`, `Electron`) and idle shells (`zsh`, `bash`) do **not** falsely mark a project as active.

### 2. Explicit State Machine & 14-Step Safe Hibernation
Every registered project tracks an explicit lifecycle state: `ACTIVE`, `IDLE`, `HIBERNATING`, `HIBERNATED`, `RESTORING`, `ERROR`, or `UNAVAILABLE`.

Before removing `node_modules`, `node-hibernated`:
1. Acquires a per-project exclusive operation lock (`OperationLocks`) so vacuum/hibernate and wake can never collide.
2. Confirms the project directory and its macOS volume UUID (`ATTR_VOL_UUID`) are still mounted.
3. Re-checks active processes **twice** (before entering `HIBERNATING` and immediately prior to removal).
4. Verifies `node_modules` is a real directory owned by the registered canonical project path (never following symlinks).
5. Deletes `node_modules` while leaving `package.json`, lockfiles, `.env*`, `.git`, and source files untouched.

### 3. Reproducible Auto-Restoration via Zsh Integration
When a developer `cd`s into a hibernated project and runs `npm run dev` (or `pnpm`, `yarn`, `npx`, `pnpx`, `node`):
1. The reversible `zsh` hook checks project state in milliseconds over a `0600` Unix Domain Socket (`daemon.sock`).
2. If the project is `HIBERNATED` and trusted, NodeVac restores dependencies using the exact lockfile command (`npm ci`, `pnpm install --frozen-lockfile`, `yarn install --frozen-lockfile`, or `yarn install --immutable`)—reusing your existing package manager cache.
3. Only after restoration exits `0` does the original command execute, preserving all arguments and exit codes (and guarding against recursion with `NODE_HIBERNATE_ACTIVE=1`).

### 4. Hardlink- & Symlink-Aware Storage Math
Summing file sizes blindly over-reports reclaimable disk space when `pnpm` hardlinks packages or dependencies contain symlinks. NodeVac walks `node_modules` with `lstat` (never following symlinks) and tracks `(st_dev, st_ino)` inodes to separate:
- **Logical Size**: Sum of apparent file sizes.
- **Allocated Disk Space**: `st_blocks * 512` counted once per unique inode.
- **Estimated Reclaimable Space**: Allocated blocks for unique inodes with `st_nlink == 1` (excluding shared hardlinks).

---

## Architecture & Directory Structure

| Component | Technology | Role |
|---|---|---|
| Native UI | SwiftUI + AppKit (`LSUIElement` menu-bar app + Dashboard) | Menu-bar popover, project table/details, settings, notifications |
| Background Engine | Rust (`node-hibernated`) | FSEvents watcher, `libproc`/`sysctl` monitor, auto-hibernation, IPC server |
| CLI Utility | Rust (`nodevac` / `node-hibernate`) | Scriptable CLI, shell-hook bridge, daemon control |
| Local IPC | Unix Domain Socket (`daemon.sock`, `0600`) | Newline-delimited JSON protocol between UI/CLI and daemon |
| Local Database | Native `libsqlite3` (WAL mode) | Project metadata, watch roots, config, operation logs |
| Background Startup | User `LaunchAgent` (`com.nodevac.daemon`) | Runs quietly at login with user-level permissions only |
| Auto-Wake | Reversible `zsh` integration (`nodevac.zsh`) | Intercepts PM/Node commands in zsh without altering system binaries |

```text
node-hibernate/
├── engine/
│   ├── Cargo.toml                  # Release workspace (opt-level="z", LTO, stripped)
│   ├── Cargo.lock                  # Locked crate versions for reproducible builds
│   └── crates/
│       ├── nh-core/                # Core Rust engine, SQLite FFI, C shim (c/macos_native.c), integration tests
│       ├── nh-daemon/              # Background monitoring daemon (node-hibernated)
│       └── nh-cli/                 # CLI utility & shell-hook bridge (nodevac / node-hibernate)
├── app/
│   ├── Package.swift               # SwiftPM manifest (zero third-party Swift packages)
│   ├── Resources/                  # Info.plist, AppIcon.icns, nodevac-logo.png, menubar icons
│   └── Sources/NodeHibernateApp/   # SwiftUI MenuBarExtra, Dashboard, Settings, IPC client
├── shell/
│   └── node-hibernate.zsh          # Reversible zsh wrapper functions
├── scripts/
│   ├── build.sh                    # Builds release Rust + SwiftUI binaries into build/NodeVac.app
│   ├── install.sh                  # Installs ~/Applications/NodeVac.app, CLI links, and LaunchAgent
│   ├── uninstall.sh                # Cleanly removes app, LaunchAgents, and shell integration
│   └── run_tests.sh                # Runs Rust integration suite + end-to-end tests 1–12
├── README.md
└── TROUBLESHOOTING.md
```

---

## Getting Started

### Prerequisites
- macOS 13+ (Apple Silicon or Intel; `build.sh` targets `arm64-apple-macosx13.0` by default)
- Xcode Command Line Tools (`/Library/Developer/CommandLineTools`)
- Rust toolchain (`cargo` / `rustc`)
- Existing Node.js + package manager(s) (`npm`, `pnpm`, and/or `yarn`)

### Build & Install

```bash
# 1. Build NodeVac.app (Rust release binaries + SwiftUI app)
./scripts/build.sh

# 2. Install to ~/Applications/NodeVac.app, link ~/.local/bin/nodevac,
#    and register the user LaunchAgent
./scripts/install.sh

# 3. Optional: enable automatic restoration in zsh
nodevac shell-install
source ~/.zshrc

# 4. Launch the menu-bar app
open ~/Applications/NodeVac.app
```

> **Note for fresh clones:** [scripts/build.sh](scripts/build.sh) passes `--offline` to `cargo build` when building from a local Cargo cache. On a fresh machine without cached crates, run `(cd engine && cargo fetch)` once before `./scripts/build.sh`.

### Uninstall

Uninstalling never touches your development projects or `node_modules` directories:

```bash
./scripts/uninstall.sh          # removes app, CLI links, LaunchAgents, and zsh hook
./scripts/uninstall.sh --purge  # also removes ~/Library/Application Support/NodeVac & Logs
```

---

## CLI Reference

```bash
nodevac scan ~/Documents --trust     # Discover projects in a directory
nodevac register ~/Work/my-app         # Register a single project manually
nodevac unregister my-app              # Remove from manager (files on disk untouched)
nodevac list                           # List registered projects, states, and disk usage
nodevac status                         # Show overview stats and daemon status
nodevac hibernate my-app               # Manually vacuum (remove node_modules)
nodevac wake my-app                    # Manually restore via lockfile
nodevac run -- npm run dev             # Explicit restore-then-run fallback wrapper
nodevac protect my-app 60              # Temporarily protect for 60 minutes (0 = clear)
nodevac exclude my-app                 # Exclude from auto-hibernation (--off to re-enable)
nodevac trust my-app                   # Mark project trusted for auto-restoration
nodevac threshold my-app 3600          # Per-project inactivity override in seconds (0 = default)
nodevac logs 30                        # Show recent operation logs
nodevac daemon start|stop|status       # Control background engine
nodevac shell-install|shell-uninstall  # Manage zsh integration
```

---

## Safety & Storage Guarantees

1. **Untouched Source & Lockfiles**: Never modifies `package.json`, `package-lock.json`, `pnpm-lock.yaml`, `yarn.lock`, `.git`, `.env*`, or source files.
2. **Symlink & Path Guardrails**: Refuses to hibernate symlinked `node_modules` or unsafe system/home paths.
3. **Monorepo & Conflict Protection**: Workspace roots (`workspaces`, `pnpm-workspace.yaml`, `lerna.json`, `nx.json`, `turbo.json`), nested workspace packages, and projects with conflicting lockfiles or mismatching `packageManager` fields are flagged and excluded from auto-hibernation.
4. **Trust Gate for Lifecycle Scripts**: Automatic shell restoration requires a project to be marked trusted before running package manager install scripts.
5. **External SSD Resilience**: Disconnected volumes transition projects to `UNAVAILABLE` without deleting records or attempting writes, resuming automatically when remounted.
6. **Crash Recovery**: On startup, `node-hibernated` reconciles any project left in `HIBERNATING` or `RESTORING` against actual disk state.

---

## Known Limitations

The reversible `zsh` integration intercepts `npm`, `pnpm`, `yarn`, `npx`, `pnpx`, and `node` invoked in interactive or scripted `zsh` sessions. It **cannot** intercept:
- Commands launched directly by IDE task runners (e.g., VS Code Tasks or Run buttons) outside a login/interactive `zsh` shell.
- Direct invocations via absolute path (`/opt/homebrew/bin/npm`, `./node_modules/.bin/vite`) or `command npm` / `env npm`.
- Non-`zsh` shells (`bash`, `fish`).

For those workflows, use `nodevac run -- <command>`, `nodevac wake <project>`, or click **Wake Up** in the menu-bar UI.

---

## Measured Footprint & Benchmarks

Measured on macOS 27.2.1 (arm64) via `./scripts/run_tests.sh` and live workspace usage:

| Metric | Engineering Target | Measured |
|---|---|---|
| `.app` bundle size (`NodeVac.app`) | < 20 MB | **2.4 MB** (including native `AppIcon.icns` & logo assets) |
| Idle engine RAM (`node-hibernated` RSS) | < 30 MB | **11,024 KB (~10.8 MB)** |
| Idle engine CPU | Near 0% | **0.1%** |
| SQLite database (`nodevac.db`) | Small local DB | **4.0 KB** initial schema |
| Background network usage | Zero | **Zero** during normal monitoring |
| Bundled Node.js / PMs / browser runtimes | None | **None** |
| Real workspace savings verified | — | **5.63 GB reclaimed** across 11 inactive projects while active projects remained untouched |

---

## Testing & Troubleshooting

Run the Rust integration test suite and end-to-end verification script (uses isolated `/tmp` fixtures without touching your registered projects):

```bash
./scripts/run_tests.sh
```

For common errors (conflicting lockfiles, daemon connection, LaunchAgent, or external volume states), see [TROUBLESHOOTING.md](TROUBLESHOOTING.md).
