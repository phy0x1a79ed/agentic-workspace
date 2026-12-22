#!/bin/bash
# Runs Strata's command line from capella's WSL with every per-user folder inside Q:\qwen\strata.
# STRATA_RDNA2_PERF=0 keeps the RX 6900 XT's code generation near 150 tok/s (100 with it on).
export PATH=$PATH:/mnt/c/Windows/System32:/mnt/c/Windows/System32/WindowsPowerShell/v1.0
W='Q:\qwen\strata'; R=/mnt/q/qwen/strata
export LOCALAPPDATA="$W\\local" APPDATA="$W\\roaming" PYTHONUTF8=1 PYTHONNOUSERSITE=1 STRATA_NO_OPEN=1 STRATA_RDNA2_PERF=0
export WSLENV="LOCALAPPDATA:APPDATA:PYTHONUTF8:PYTHONNOUSERSITE:STRATA_NO_OPEN:STRATA_RDNA2_PERF:LLAMA_API_KEY:$WSLENV"
cd $R/control && exec ./python/python.exe strata.py "$@" </dev/null
