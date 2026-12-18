# NodeVac Zsh Shell Integration
# Reversible wrapper functions for npm, pnpm, yarn, npx, pnpx, and node.
# Does not modify system executables. Remove via: nodevac shell-uninstall

_node_hibernate_find_bin() {
    if [[ -n "${NODEVAC_CLI_BIN:-}" && -x "${NODEVAC_CLI_BIN}" ]]; then
        echo "$NODEVAC_CLI_BIN"
        return 0
    fi
    if [[ -n "${NODEVAC_INSTALLED_CLI:-}" && -x "${NODEVAC_INSTALLED_CLI}" ]]; then
        echo "$NODEVAC_INSTALLED_CLI"
        return 0
    fi
    local candidates=(
        "$HOME/.local/bin/nodevac"
        "$HOME/.local/bin/node-hibernate"
        "/usr/local/bin/nodevac"
        "/usr/local/bin/node-hibernate"
        "$HOME/Applications/NodeVac.app/Contents/MacOS/node-hibernate"
        "/Applications/NodeVac.app/Contents/MacOS/node-hibernate"
    )
    local c
    for c in "${candidates[@]}"; do
        if [[ -x "$c" ]]; then
            echo "$c"
            return 0
        fi
    done
    if command -v node-hibernate >/dev/null 2>&1; then
        command -v node-hibernate
        return 0
    fi
    return 1
}

_node_hibernate_should_skip_args() {
    case "${1:-}" in
        -v|--version|-h|--help|help)
            return 0
            ;;
    esac
    return 1
}

_node_hibernate_intercept() {
    local bin_name="$1"
    shift

    if [[ -n "${NODE_HIBERNATE_ACTIVE:-}" ]]; then
        command "$bin_name" "$@"
        return $?
    fi

    if _node_hibernate_should_skip_args "$@"; then
        command "$bin_name" "$@"
        return $?
    fi

    # Fast pre-check: only invoke CLI if a package.json exists in PWD or an ancestor
    local dir="$PWD"
    local found_pkg=0
    while [[ "$dir" != "/" && -n "$dir" ]]; do
        if [[ -f "$dir/package.json" ]]; then
            found_pkg=1
            break
        fi
        dir="${dir:h}"
    done

    if [[ "$found_pkg" -eq 1 ]]; then
        local nh_bin
        if nh_bin="$(_node_hibernate_find_bin)"; then
            NODE_HIBERNATE_ACTIVE=1 "$nh_bin" _hook --cwd "$PWD" --cmd "$bin_name $*"
            local hook_rc=$?
            if [[ $hook_rc -ne 0 ]]; then
                return $hook_rc
            fi
        fi
    fi

    NODE_HIBERNATE_ACTIVE=1 command "$bin_name" "$@"
    return $?
}

npm() {
    _node_hibernate_intercept npm "$@"
}

pnpm() {
    _node_hibernate_intercept pnpm "$@"
}

yarn() {
    _node_hibernate_intercept yarn "$@"
}

npx() {
    _node_hibernate_intercept npx "$@"
}

pnpx() {
    _node_hibernate_intercept pnpx "$@"
}

node() {
    _node_hibernate_intercept node "$@"
}
