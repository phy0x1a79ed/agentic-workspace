# T13. The uncensored Qwen4 35B on capella

You own `core/plugins/dsh/local/` (new: the server's script, unit and notes) and `docs/dsh-local/`.

Apply *T13. Local model* of the plan.

## Decided

- Model: `OS-Software/Qwen4-35B-A3B-Uncensored-Heretic-v3-GGUF`, starting with `IQ3_XXS` on the RX 6900 XT alone. The session `qwen-local/dual-gpu` is testing engines and cards, and its verdict picks the build, context size, engine and cards. The coordinator sends it to you.
- The server speaks the OpenAI chat API with tool calls. It starts on demand, stops when idle, requires a key and listens only on the mesh address. A local model must not hold the GPU when idle.
- The card also serves image work and games. When the card is busy the server refuses to start and says so, and the model's chip shows that reason.
- If no uncensored build passes the tool-using task, stop and report. Do not fall back to a censored one: Tony does not want it.

## Limits

- **WARNING** Do not start or wake capella. Tony allowed the coordinator to turn it on after 07:45 on 2026-12-17 if it was still off. Wait for the coordinator to say that it is up. Until then write the scripts and the test task.
- **WARNING** Never run `wsl --shutdown` on capella.
- Check the node and the card first with `ssh capella 'nproc; uptime'` and the GPU's memory use. If someone else's work is on the card, ask the coordinator.
- Download the model once, check its published hash, and keep it out of git.

## Done when

A tool-using task of several steps finishes on the real server. Your report gives prompt reading speed and generation speed at 8k, 32k and the largest context that fits, the GPU memory used, the start time, and proof that the idle stop frees the card.
