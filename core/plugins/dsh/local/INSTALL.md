# Local Qwen4 35B on capella

## Purpose & Contents

How the on-demand server for the uncensored Qwen4 35B is built and put on capella, and how to accept it. The model sits behind `gate.py`, a small proxy that owns the key, the idle stop and the busy-card refusal. Decisions: `docs/dsh-local/DECISIONS.md`.

## Shape

- `gate.py` always runs, as the user unit `qwen-gate.service`, and holds no GPU. It listens on capella's mesh address only, refuses a wildcard bind, and requires `Authorization: Bearer <key>`.
- A POST under `/v1/` starts the engine if it is down, then streams the reply. Nothing else reaches the engine.
- `GET /status` returns `{"state": "stopped|starting|ready|busy", "reason", "idle_seconds", "last_start_seconds"}`. The model's chip reads it. `busy` carries the reason line from the busy probe.
- A start with the card busy returns 503 with type `gpu_busy` and the same reason.
- The engine stops after `QWEN_IDLE_SECONDS` with no request and no stream in flight.
- The engine is a Windows process, because the RX 6900 XT has no ROCm under WSL. WSL starts it through interop. `gpu-busy.ps1` answers the busy probe and stops the engine by port, since a Windows process outlives its WSL parent.
- The gate passes its key to the engine as `LLAMA_API_KEY`.

## Install (after capella is up)

1. Pick the engine, build and flags from the `qwen-local/dual-gpu` verdict. Put the engine, `gpu-busy.ps1` and the model under `Q:\qwen` (drive Q, never C). Fetch the model once and check its published hash.
2. Find how WSL reaches Windows loopback: `ssh capella 'cat /mnt/c/Users/*/.wslconfig; curl -s http://127.0.0.1:12162/health'` with an engine running. With mirrored networking set `QWEN_BACKEND_HOST=127.0.0.1`. Otherwise use the Windows address on the WSL link (`ip route show default`), make the engine bind it, and open no other interface.
3. Find the card's LUID. Load the 3060 Ti with nothing, then run `powershell.exe -File Q:/qwen/gpu-busy.ps1 -List`. The adapter whose memory does not match `nvidia-smi.exe` is the RX 6900 XT. Put its LUID in `QWEN_BUSY_CMD`.
4. Copy `gate.py` to `~/.local/share/qwen-gate/`, `qwen-gate.service` to `~/.config/systemd/user/`, and `qwen.env.example` to `~/.config/qwen-gate/qwen.env` (mode 600) with a new random key in `~/.config/qwen-gate/key`. Run `loginctl enable-linger` and `systemctl --user enable --now qwen-gate`.
5. Run `check.py` (see its docstring). It reports the cold and warm start, the tool-using task, speeds at 8k, 32k and the largest context, the card's memory at each step, and the card's memory after the idle stop.

## Test

`python3 -m unittest test_gate` runs the gate against a fake engine with no GPU.
