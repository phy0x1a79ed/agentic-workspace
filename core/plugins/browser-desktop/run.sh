#!/usr/bin/env bash
# Refresh the extension's Windows folder and Chrome's launch flag, then start the service.
set -o pipefail
here="$(cd "$(dirname "$0")" && pwd)"
ps=/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe
if [ -x "$ps" ]; then
    timeout 60 "$ps" -NoProfile -ExecutionPolicy Bypass -File "$(wslpath -w "$here/desktop.ps1")" -Source "$(wslpath -w "$here/extension")" 2>&1 | tr -d '\r' \
        || echo "browser-desktop: the Windows setup failed; seats still work where the extension is loaded"
fi
exec "${AWM_BIN_DIR:-$AWM_DIR/bin}/browser-desktop" "$@"
