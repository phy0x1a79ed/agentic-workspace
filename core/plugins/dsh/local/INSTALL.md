# Local Qwen4 35B on capella

## Purpose & Contents

How the on-demand server for the uncensored Qwen4 35B runs on capella, and how to accept it. Strata serves the model on the RX 6900 XT. `gate.py` is the only thing a client talks to. It owns the key, the busy-card refusal and the idle stop. Decisions: `docs/dsh-local/DECISIONS.md`.

## Shape

- Capella is a WSL guest in NAT mode, so WSL cannot reach a Windows process on loopback, and the Windows firewall blocks WSL from most ports. Strata therefore listens on the Windows end of the WSL link (`172.25.176.1`, port 12162, inside the firewall rule `WSL` for 12000-13000). Only the Windows host and the WSL guest reach that address. Strata also requires the key.
- `gate.py` runs always, as the WSL user unit `qwen-gate.service`, and holds no GPU. It listens on the WSL address (`172.25.181.70`, port 12148). Capella's portproxy forwards ports 12100-12150 from every Windows interface to that address, which is how the mesh address `100.90.179.70:12148` reaches it. That forward and the firewall rule `WSL` accept any source. The Windows rule `awm: local model, tailnet only` blocks port 12148 from every address outside `100.64.0.0/10`, so a client needs the mesh and the key.
- A POST under `/v1/` runs `QWEN_START_CMD` if the engine is down, then streams the reply. Nothing else reaches the engine.
- `GET /status` returns `{"state": "stopped|starting|ready|busy", "reason", "active", "idle_seconds", "last_start_seconds"}` at once. `active` is true while a request is in flight. The reaper refreshes the busy reason every few seconds while the engine is down.
- A start with the card busy returns 503 with type `gpu_busy` and the reason.
- The engine stops after `QWEN_IDLE_SECONDS` with no request in flight, through `strata launch --stop`. Strata's own `idle-unload` stays off: one idle mechanism.
- `strata.sh` runs Strata's command line with every per-user folder inside `Q:\qwen\strata` and `STRATA_RDNA2_PERF=0`, which keeps generation near 150 tok/s.
- `gpu-busy.ps1` answers the busy probe from Windows' adapter counters: busy when the RX 6900 XT holds more than 1.5 GiB (the desktop uses about 650 MiB) or its 3D engine runs above 60 percent. The reason names the process.
- The gate passes its key to Strata as `LLAMA_API_KEY`. Strata prints the first characters of the key in its log, so the gate keeps that log at mode 600 under `~/.local/state/qwen-gate/`.

## Files on capella

- `Q:\qwen\strata`: the engine, its prepared files and state. `Q:\qwen\strata\m3` and `Q:\qwen\models` hold the same two model files as hard links. Source: `OS-Software/Qwen4-35B-A3B-Uncensored-Heretic-v3-GGUF`, `GSQ-RCO-IQ3_XXS`, both shards checked against the published SHA-256.
- `~/.config/qwen-gate/qwen.env` and `key`, mode 600. `~/.local/share/qwen-gate/gate.py`. `~/.config/systemd/user/qwen-gate.service`.

## Install

Copy `gate.py`, `qwen-gate.service` and `qwen.env.example` as above, and `strata.sh` and `gpu-busy.ps1` to `/mnt/q/qwen`. Write a new random key to `~/.config/qwen-gate/key`. Run `loginctl enable-linger`, then `systemctl --user enable --now qwen-gate`. The RX 6900 XT's LUID in `QWEN_BUSY_CMD` comes from `gpu-busy.ps1 -List`: it is the adapter whose memory does not match `nvidia-smi.exe`. A driver reset can change it.

## Test

`python3 -m unittest test_gate` runs the gate against a fake engine, no GPU. `check.py` runs the acceptance on capella (see its docstring): cold start, a tool-using task, speeds, memory at each step and after the idle stop.
