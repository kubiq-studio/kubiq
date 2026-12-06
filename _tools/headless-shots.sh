#!/usr/bin/env bash
# Photograph the real window on a machine with no display: `just shots`.
# Prepares the two things a bare Linux container lacks, then runs crates/kubiq/tests/capture.rs.
#   1. A Vulkan driver. wgpu draws through Mesa's software one (lavapipe, `mesa-vulkan-drivers`).
#   2. The `libX11-xcb.so` link name. GPUI's Linux platform links `-lX11-xcb`, and a runtime-only
#      install has `libX11-xcb.so.1` alone. The link goes in target/headless-libs, never in /usr.
# Arguments pass to the test binary. PNGs go to $KUBIQ_SHOTS (default target/shots/).
set -euo pipefail
cd "$(dirname "$0")/.."

if [[ "$(uname)" == Linux ]]; then
    if ! ls /usr/share/vulkan/icd.d/lvp_icd*.json >/dev/null 2>&1; then
        if [[ $(id -u) == 0 ]] && command -v apt-get >/dev/null; then
            echo "headless-shots: installing mesa-vulkan-drivers (no Vulkan driver found)"
            apt-get install -y -q mesa-vulkan-drivers >/dev/null \
                || { apt-get update -q >/dev/null && apt-get install -y -q mesa-vulkan-drivers >/dev/null; }
        else
            echo "headless-shots: no Vulkan driver. Install Mesa's: sudo apt-get install mesa-vulkan-drivers" >&2
            exit 1
        fi
    fi

    if ! ldconfig -p | grep -q 'libX11-xcb\.so '; then
        lib=$(ldconfig -p | awk '/libX11-xcb\.so\.1 / {print $NF; exit}')
        if [[ -z "$lib" ]]; then
            echo "headless-shots: libX11-xcb is not installed: sudo apt-get install libx11-xcb1" >&2
            exit 1
        fi
        mkdir -p target/headless-libs
        ln -sf "$lib" target/headless-libs/libX11-xcb.so
        export LIBRARY_PATH="$PWD/target/headless-libs${LIBRARY_PATH:+:$LIBRARY_PATH}"
    fi
fi

cargo test -p kubiq --test capture -- --ignored --nocapture "$@"
echo "headless-shots: PNGs in ${KUBIQ_SHOTS:-target/shots}/"
