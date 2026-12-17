#!/bin/sh
set -eu

cd "$(dirname "$0")/.."

dx=${DIOXUS_DX:-"$HOME/.local/share/baya-pdf-dev/bin/dx"}
if [ -z "${DIOXUS_DX:-}" ] && [ ! -x "$dx" ]; then
    dx="$HOME/.local/share/pdfox-dev/bin/dx"
    if [ ! -x "$dx" ]; then
        dx=dx
    fi
fi

case $("$dx" --version 2>/dev/null || true) in
    'dioxus '*) ;;
    *)
        echo 'Set DIOXUS_DX to the Dioxus CLI executable. See README.md.' >&2
        exit 1
        ;;
esac

cargo xtask prepare
CARGO_INCREMENTAL=0 exec "$dx" serve --hot-patch --package baya-pdf \
    --features hot-reload --locked --open false "$@"
