# MMO workspace task runner (OS-aware: macOS, WSL2 Linux server + Windows MSVC client, Linux, Windows).
# Install `just`: https://github.com/casey/just (`cargo install just`, `brew install just`, or `sudo apt install just`).

set positional-arguments
set windows-shell := ["powershell.exe", "-NoLogo", "-Command"]

win_target := "x86_64-pc-windows-msvc"
is_wsl := if os() == "linux" { if env("WSL_DISTRO_NAME", "") != "" { "true" } else { "false" } } else { "false" }

# List available recipes.
default:
    @just --list

# ---------------------------------------------------------------------------
# Run: Server & Client (OS-aware)
# ---------------------------------------------------------------------------

# Run headless Zone Server natively (on WSL2 defaults to 0.0.0.0:5000 + public WSL/loopback addrs).
[unix]
server *args:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ "{{is_wsl}}" == "true" ]]; then
        export MMO_BIND_ADDR="${MMO_BIND_ADDR:-0.0.0.0:5000}"
        if [[ -z "${MMO_PUBLIC_ADDRS:-}" ]]; then
            port="${MMO_BIND_ADDR##*:}"
            wsl_ip="$(just _wsl-host-ip)"
            if [[ "$wsl_ip" != "127.0.0.1" ]]; then
                export MMO_PUBLIC_ADDRS="${wsl_ip}:${port},127.0.0.1:${port}"
            else
                export MMO_PUBLIC_ADDRS="127.0.0.1:${port}"
            fi
        fi
        echo "[just] Starting Linux mmo-server on ${MMO_BIND_ADDR} (public_addrs=${MMO_PUBLIC_ADDRS})"
    fi
    exec cargo run -p mmo-server -- "$@"

[windows]
server *args:
    cargo run -p mmo-server -- {{args}}

# Run headless Zone Server in release mode.
[unix]
server-release *args:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ "{{is_wsl}}" == "true" ]]; then
        export MMO_BIND_ADDR="${MMO_BIND_ADDR:-0.0.0.0:5000}"
        if [[ -z "${MMO_PUBLIC_ADDRS:-}" ]]; then
            port="${MMO_BIND_ADDR##*:}"
            wsl_ip="$(just _wsl-host-ip)"
            if [[ "$wsl_ip" != "127.0.0.1" ]]; then
                export MMO_PUBLIC_ADDRS="${wsl_ip}:${port},127.0.0.1:${port}"
            else
                export MMO_PUBLIC_ADDRS="127.0.0.1:${port}"
            fi
        fi
        echo "[just] Starting Linux mmo-server (release) on ${MMO_BIND_ADDR} (public_addrs=${MMO_PUBLIC_ADDRS})"
    fi
    exec cargo run --release -p mmo-server -- "$@"

[windows]
server-release *args:
    cargo run --release -p mmo-server -- {{args}}

# Run desktop 3D client (on WSL2 builds Windows MSVC via cargo-xwin and runs natively on Windows).
[unix]
client *args:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ "{{is_wsl}}" == "true" ]]; then
        exec just _client-win-run debug "$@"
    else
        exec cargo run -p mmo-client -- "$@"
    fi

[windows]
client *args:
    cargo run -p mmo-client -- {{args}}

# Run desktop 3D client in release mode (OS-aware).
[unix]
client-release *args:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ "{{is_wsl}}" == "true" ]]; then
        exec just _client-win-run release "$@"
    else
        exec cargo run --release -p mmo-client -- "$@"
    fi

[windows]
client-release *args:
    cargo run --release -p mmo-client -- {{args}}

# Launch two desktop clients in parallel for 2-client smoke testing (OS-aware).
[unix]
two-clients *args:
    #!/usr/bin/env bash
    set -euo pipefail
    pids=()
    cleanup() {
        for pid in "${pids[@]}"; do
            kill "$pid" 2>/dev/null || true
        done
    }
    trap cleanup INT TERM EXIT

    if [[ "{{is_wsl}}" == "true" ]]; then
        cargo xwin build -p mmo-client --target {{win_target}}
        server_arg="$(just _wsl-default-server-arg "$@")"
        export WSLENV="${WSLENV:+${WSLENV}:}MMO_SERVER_ADDR:MMO_CLIENT_ID:MMO_DISPLAY_NAME:MMO_NETCODE_KEY_HEX:MMO_ASSETS_DIR/p:RUST_LOG"
        exe="./target/{{win_target}}/debug/mmo-client.exe"
        extra=()
        if [[ -n "$server_arg" ]]; then
            extra=(--server "$server_arg")
            echo "[just] Launching 2 Windows clients -> ${server_arg}"
        fi
        "$exe" "${extra[@]}" --name Hero-1 --client-id 101 "$@" &
        pids+=($!)
        "$exe" "${extra[@]}" --name Hero-2 --client-id 102 "$@" &
        pids+=($!)
    else
        cargo build -p mmo-client
        exe="./target/debug/mmo-client"
        "$exe" --name Hero-1 --client-id 101 "$@" &
        pids+=($!)
        "$exe" --name Hero-2 --client-id 102 "$@" &
        pids+=($!)
    fi
    wait

# ---------------------------------------------------------------------------
# Explicit Platform / Cross-Compilation Targets
# ---------------------------------------------------------------------------

# Build and launch the native Windows MSVC client from WSL2 via cargo-xwin.
[unix]
client-win *args:
    #!/usr/bin/env bash
    set -euo pipefail
    exec just _client-win-run debug "$@"

# Build and launch the native Windows MSVC client (release) from WSL2 via cargo-xwin.
[unix]
client-win-release *args:
    #!/usr/bin/env bash
    set -euo pipefail
    exec just _client-win-run release "$@"

# Build and run the Linux-native desktop client explicitly (requires Linux audio/input dev libs).
[unix]
client-linux *args:
    cargo run -p mmo-client -- "$@"

# Build headless server binary natively.
build-server *args:
    cargo build -p mmo-server {{args}}

# Cross-compile mmo-client for Windows MSVC via cargo-xwin without launching it.
build-client-win *args:
    cargo xwin build -p mmo-client --target {{win_target}} {{args}}

# Print detected host OS, WSL2 networking mode, and default client->server address.
[unix]
wsl-info:
    #!/usr/bin/env bash
    set -euo pipefail
    echo "os={{os()}} is_wsl={{is_wsl}}"
    if [[ "{{is_wsl}}" == "true" ]]; then
        mode="$(wslinfo --networking-mode 2>/dev/null || echo nat)"
        addr="$(just _wsl-default-server-arg)"
        echo "wsl_networking_mode=${mode}"
        echo "default_server_addr=${addr}"
    else
        echo "default_server_addr=127.0.0.1:5000"
    fi

# Check local toolchain prerequisites (Git LFS assets, cargo-xwin/MSVC target on WSL2, etc.).
[unix]
doctor:
    #!/usr/bin/env bash
    set -euo pipefail
    ok=true
    echo "os={{os()}} is_wsl={{is_wsl}}"
    if command -v git-lfs >/dev/null 2>&1; then
        echo "[ok] git-lfs: $(git lfs version)"
    else
        echo "[missing] git-lfs not installed (run: sudo apt install git-lfs && git lfs install && git lfs pull)"
        ok=false
    fi
    lfs_ptrs="$(find assets -name '*.glb' -exec grep -l '^version https://git-lfs.github.com/spec/v1' {} + 2>/dev/null || true)"
    if [[ -n "$lfs_ptrs" ]]; then
        echo "[missing] Git LFS assets are still pointer files (run 'git lfs pull'):"
        echo "$lfs_ptrs" | sed 's/^/  - /'
        ok=false
    else
        echo "[ok] assets/*.glb binary payloads present"
    fi
    if [[ "{{is_wsl}}" == "true" ]]; then
        for bin in cargo-xwin lld-link clang; do
            if command -v "$bin" >/dev/null 2>&1; then
                echo "[ok] $bin: $(command -v "$bin")"
            else
                echo "[missing] $bin not found in PATH"
                ok=false
            fi
        done
        if rustup target list --installed | grep -qx "{{win_target}}"; then
            echo "[ok] rustup target: {{win_target}}"
        else
            echo "[missing] rustup target {{win_target}} (run: rustup target add {{win_target}})"
            ok=false
        fi
        just wsl-info
    fi
    if [[ "$ok" != true ]]; then
        exit 1
    fi

# ---------------------------------------------------------------------------
# Formatting, Linting, Testing & Verification (matches AGENTS.md Section 5)
# ---------------------------------------------------------------------------

# Format all crates in the workspace.
fmt:
    cargo fmt --all

# Verify formatting without modifying files.
fmt-check:
    cargo fmt --all -- --check

# Type-check all targets (on WSL2: Linux for server/sim/protocol + Windows MSVC for client).
[unix]
check:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ "{{is_wsl}}" == "true" ]]; then
        cargo check --workspace --exclude mmo-client --all-targets
        cargo xwin check -p mmo-client --all-targets --target {{win_target}}
    else
        cargo check --workspace --all-targets
    fi

[windows]
check:
    cargo check --workspace --all-targets

# Type-check mmo-client for Windows MSVC via cargo-xwin.
check-win *args:
    cargo xwin check -p mmo-client --all-targets --target {{win_target}} {{args}}

# Run clippy with -D warnings (on WSL2: Linux for server/sim/protocol + Windows MSVC for client).
[unix]
clippy:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ "{{is_wsl}}" == "true" ]]; then
        cargo clippy --workspace --exclude mmo-client --all-targets -- -D warnings
        cargo xwin clippy -p mmo-client --all-targets --target {{win_target}} -- -D warnings
    else
        cargo clippy --workspace --all-targets -- -D warnings
    fi

[windows]
clippy:
    cargo clippy --workspace --all-targets -- -D warnings

# Run workspace tests (on WSL2: Linux tests for server/sim/protocol + Windows MSVC tests for client).
[unix]
test *args:
    #!/usr/bin/env bash
    set -euo pipefail
    if [[ "{{is_wsl}}" == "true" ]]; then
        cargo test --workspace --exclude mmo-client "$@"
        CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUNNER="${CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUNNER:-env}" \
            cargo xwin test -p mmo-client --target {{win_target}} "$@"
    else
        cargo test --workspace "$@"
    fi

[windows]
test *args:
    cargo test --workspace {{args}}

# Verify production builds without the `dev-auth` feature (no hardcoded DEV_PRIVATE_KEY).
[unix]
check-prod:
    #!/usr/bin/env bash
    set -euo pipefail
    cargo check -p mmo-protocol --no-default-features
    cargo check -p mmo-server --no-default-features
    if [[ "{{is_wsl}}" == "true" ]]; then
        cargo xwin check -p mmo-client --no-default-features --target {{win_target}}
    else
        cargo check -p mmo-client --no-default-features
    fi

[windows]
check-prod:
    cargo check -p mmo-protocol --no-default-features
    cargo check -p mmo-server --no-default-features
    cargo check -p mmo-client --no-default-features

# Verify mmo-server remains strictly headless (zero bevy_render, bevy_winit, or bevy_gltf deps).
[unix]
check-headless:
    #!/usr/bin/env bash
    set -euo pipefail
    tree_out="$(cargo tree -p mmo-server)"
    if grep -qE 'bevy_render|bevy_winit|bevy_gltf' <<<"$tree_out"; then
        echo "ERROR: mmo-server pulled in forbidden client/render dependencies:" >&2
        grep -E 'bevy_render|bevy_winit|bevy_gltf' <<<"$tree_out" >&2
        exit 1
    fi
    echo "[just] mmo-server headless check passed (zero bevy_render/bevy_winit/bevy_gltf deps)."

# Run the full AGENTS.md verification suite.
verify: fmt-check clippy test check-prod check-headless

# ---------------------------------------------------------------------------
# Internal helpers
# ---------------------------------------------------------------------------

[private]
[unix]
_wsl-host-ip:
    #!/usr/bin/env bash
    set -euo pipefail
    mode="$(wslinfo --networking-mode 2>/dev/null || echo nat)"
    if [[ "$mode" == "mirrored" ]]; then
        echo "127.0.0.1"
        exit 0
    fi
    ip="$(ip -4 -o addr show dev eth0 2>/dev/null | awk '{print $4}' | cut -d/ -f1 | head -n1 || true)"
    if [[ -z "$ip" ]]; then
        ip="$(hostname -I 2>/dev/null | awk '{print $1}' || true)"
    fi
    echo "${ip:-127.0.0.1}"

[private]
[unix]
_wsl-default-server-arg *args:
    #!/usr/bin/env bash
    set -euo pipefail
    for arg in "$@"; do
        if [[ "$arg" == "--server" || "$arg" == --server=* ]]; then
            exit 0
        fi
    done
    if [[ -n "${MMO_SERVER_ADDR:-}" ]]; then
        exit 0
    fi
    echo "$(just _wsl-host-ip):5000"

[private]
[unix]
_client-win-run profile *args:
    #!/usr/bin/env bash
    set -euo pipefail
    profile="$1"
    shift
    if [[ "$profile" == "release" ]]; then
        cargo xwin build --release -p mmo-client --target {{win_target}}
        exe="./target/{{win_target}}/release/mmo-client.exe"
    else
        cargo xwin build -p mmo-client --target {{win_target}}
        exe="./target/{{win_target}}/debug/mmo-client.exe"
    fi
    extra=()
    server_arg="$(just _wsl-default-server-arg "$@")"
    if [[ -n "$server_arg" ]]; then
        extra=(--server "$server_arg")
        echo "[just] Launching Windows client (${exe}) -> ${server_arg}"
    fi
    export WSLENV="${WSLENV:+${WSLENV}:}MMO_SERVER_ADDR:MMO_CLIENT_ID:MMO_DISPLAY_NAME:MMO_NETCODE_KEY_HEX:MMO_ASSETS_DIR/p:RUST_LOG"
    exec "$exe" "${extra[@]}" "$@"
