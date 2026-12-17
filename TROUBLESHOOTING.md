# Troubleshooting Guide

## 1. Background Engine (`node-hibernated`) Is Not Running

Check daemon status and logs:

```bash
nodevac daemon status
tail -n 50 ~/Library/Logs/NodeVac/nodevac.log
```

Start manually or reload the LaunchAgent:

```bash
nodevac daemon start
# or if installed via install.sh:
launchctl unload -w ~/Library/LaunchAgents/com.nodevac.daemon.plist
launchctl load -w ~/Library/LaunchAgents/com.nodevac.daemon.plist
```

---

## 2. Project Is Not Auto-Restoring in Terminal

1. Verify shell integration is installed and active in your current shell:
   ```bash
   nodevac shell-status
   type npm
   ```
   `type npm` should report `npm is a shell function`. If not, run `nodevac shell-install && source ~/.zshrc`.
2. Verify the project is **trusted**:
   Automatic restoration blocks untrusted projects so package lifecycle scripts (`preinstall`/`postinstall`) never run unexpectedly. Run `nodevac wake <project>` or `nodevac trust <project>` once.
3. If launching via an IDE button or `./node_modules/.bin/...`, use:
   ```bash
   nodevac run -- npm run dev
   ```

---

## 3. Project Shows `ERROR: Conflicting lockfiles or packageManager`

A project containing more than one lockfile (e.g., both `package-lock.json` and `pnpm-lock.yaml`) or a `"packageManager"` field in `package.json` that disagrees with its lockfile is flagged `ERROR` and excluded from auto-hibernation so NodeVac never guesses the wrong package manager.

**Resolution:** Remove the unused lockfile or align `"packageManager"` in `package.json`, then click **Refresh Stats** in the Dashboard or run:

```bash
nodevac register /path/to/project
```

---

## 4. Project Shows `ERROR: No supported lockfile found`

Reproducible restoration uses `npm ci`, `pnpm install --frozen-lockfile`, `yarn install --frozen-lockfile`, or `yarn install --immutable`. Projects without a lockfile cannot be restored deterministically. Generate a lockfile (`npm install --package-lock-only`, etc.) and re-register the project.

---

## 5. Project Shows `UNAVAILABLE` (External SSD)

The project's volume UUID or mount point is currently unreachable. Connect the external drive; `node-hibernated` detects the reconnected volume on the next monitoring tick and restores the project's `IDLE` or `HIBERNATED` state automatically.

---

## 6. Project Fails to Auto-Hibernate

Common reasons a project stays `IDLE` or `ACTIVE`:

- A protected process (`node`, `vite`, `next`, `tsc`, `jest`, etc.) is running in that directory, referencing its path in arguments, or holding an open file descriptor in `node_modules`.
- The project is a monorepo/workspace root or nested workspace package (`is_monorepo = true`).
- The project has **Exclude from automatic hibernation** or a temporary protection window enabled.
- `node_modules` is a symbolic link (refused for safety).

---

## 7. Failed Dependency Restoration (`ERROR`)

If `npm ci` / `pnpm install` / `yarn install` fails (for example, offline registry error or network timeout):

- NodeVac keeps the project in `ERROR` and does **not** mark it restored.
- Inspect the error message in the Dashboard or `nodevac logs`.
- Once resolved (e.g., network restored), click **Retry Wake Up** or run `nodevac wake <project>`.

---

## 8. File Locations

- SQLite database & IPC socket: `~/Library/Application Support/NodeVac/`
- Rotating engine logs (max 2 MB × 3 files): `~/Library/Logs/NodeVac/nodevac.log`
- Zsh hook script: `~/Library/Application Support/NodeVac/nodevac.zsh`
- LaunchAgent plist: `~/Library/LaunchAgents/com.nodevac.daemon.plist`
