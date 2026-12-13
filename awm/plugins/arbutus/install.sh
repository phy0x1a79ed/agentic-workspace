#!/usr/bin/env bash
# Build the arbutus plugin's own runtime: the conda env awm-arbutus, or AWM_ENV.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
AWM="${AWM_ROOT:-$(git -C "$HERE" rev-parse --show-toplevel)/awm}"
ENV="${AWM_ENV:-awm-arbutus}"

. "$AWM/plugin-env.sh"
run "$AWM/service_components/config" --no-deps
run "$AWM/../core/sdk/0.3.1/gatewayclient" --no-deps
run "$HERE"

bake_runtime_env

echo "Installed awm-arbutus into env '$ENV'."
