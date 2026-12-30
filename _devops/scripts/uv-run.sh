#!/usr/bin/env bash
# Run a `_tools/` script that a build can do without: `uv-run.sh <what> <script> [args]`.
#
# Skips it with a notice, and succeeds, when `uv` is not on PATH or KUBIQ_UV is `off`. When `uv` runs
# and the script fails, this fails. `uv-run.ps1` is the PowerShell port: keep the two in step.
set -euo pipefail

what="$1"
shift
if [ "${KUBIQ_UV:-auto}" = off ]; then
    echo "skipped: $what (KUBIQ_UV is off)" >&2
elif ! command -v uv >/dev/null 2>&1; then
    echo "skipped: $what (uv is not on PATH)" >&2
elif ! uv run "$@"; then
    echo "failed: $what. To build without it, use \`just uv=off <recipe>\`" >&2
    exit 1
fi
