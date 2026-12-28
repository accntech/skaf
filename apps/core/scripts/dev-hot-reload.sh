#!/bin/sh
set -eu

cd "$(dirname "$0")/.."

dx_version=0.7.12
managed_dx="$HOME/.local/share/skaf-dev/bin/dx"

is_pinned_dx() {
    case $("$1" --version 2>/dev/null || true) in
        "dioxus $dx_version"|"dioxus $dx_version "*) return 0 ;;
        *) return 1 ;;
    esac
}

install_dx() (
    case "$(uname -s):$(uname -m)" in
        Darwin:arm64)
            triple=aarch64-apple-darwin
            checksum=02c02abcd10349756dac85b6413c51b19dd9835392a1a367a7ad49f4f38ba55f ;;
        Darwin:x86_64)
            triple=x86_64-apple-darwin
            checksum=86a8cbe06e785a7a2bf0376d0948fd666c8e835f4744a8240dbe55237b4486b3 ;;
        Linux:aarch64|Linux:arm64)
            triple=aarch64-unknown-linux-gnu
            checksum=4e624bfa5aa01814b184d84c940fa9853f53fb09f858a16375b47de2c80c5037 ;;
        Linux:x86_64)
            triple=x86_64-unknown-linux-gnu
            checksum=3b69ca89fee16282f3486a87e5f0fa6e2eb3e44f4fc72f0ac38dae5b86a20dcb ;;
        *)
            echo "Set DIOXUS_DX to a Dioxus CLI $dx_version executable for this platform." >&2
            exit 1 ;;
    esac

    bin_dir=$(dirname "$managed_dx")
    mkdir -p "$bin_dir"
    staging=$(mktemp -d "$bin_dir/.dx.XXXXXX")
    trap 'rm -rf "$staging"' EXIT
    trap 'exit 1' HUP INT TERM
    archive="$staging/dx.tar.gz"
    echo "Installing Dioxus CLI $dx_version in $bin_dir" >&2
    curl --fail --silent --show-error --location --retry 2 --proto '=https' \
        --proto-redir '=https' -o "$archive" \
        "https://github.com/DioxusLabs/dioxus/releases/download/v$dx_version/dx-$triple.tar.gz"
    if command -v sha256sum >/dev/null 2>&1; then
        printf '%s  %s\n' "$checksum" "$archive" | sha256sum -c - >/dev/null
    else
        printf '%s  %s\n' "$checksum" "$archive" | shasum -a 256 -c >/dev/null
    fi
    tar -xOzf "$archive" dx > "$staging/dx"
    chmod +x "$staging/dx"
    is_pinned_dx "$staging/dx"
    mv -f "$staging/dx" "$managed_dx"
)

offline=${CARGO_NET_OFFLINE:-false}
for arg in "$@"; do
    case "$arg" in
        --offline|--frozen) offline=true ;;
    esac
done

if [ -n "${DIOXUS_DX:-}" ]; then
    dx=$DIOXUS_DX
    if ! is_pinned_dx "$dx"; then
        echo "DIOXUS_DX must point to a Dioxus CLI $dx_version executable: $dx" >&2
        exit 1
    fi
elif is_pinned_dx "$managed_dx"; then
    dx=$managed_dx
elif is_pinned_dx dx; then
    dx=dx
elif [ "$offline" = true ]; then
    echo "Dioxus CLI $dx_version is unavailable offline. Set DIOXUS_DX or run once online." >&2
    exit 1
else
    install_dx
    dx=$managed_dx
fi

if [ "$offline" = true ]; then
    cargo xtask prepare --offline
else
    cargo xtask prepare
fi

# Dioxus puts its native link archive and app bundle in Cargo's target directory.
if [ -z "${CARGO_TARGET_DIR:-}" ] && [ -z "${CARGO_BUILD_TARGET_DIR:-}" ]; then
    checkout_key=$(pwd -P | cksum)
    CARGO_TARGET_DIR="${CARGO_HOME:-$HOME/.cargo}/skaf-hot-reload/${checkout_key%% *}"
    export CARGO_TARGET_DIR
fi

exec "$dx" serve --desktop --hot-patch --package skaf --features hot-reload \
    --locked --open false "$@"
