# dsh local model: decisions

## local-model — 2026-12-04

**Question.** Should dsh serve a local model on capella's GPU?

**Tony's words.** "I think a tiny but specialized model that is good at something will be better than trying to get a general model, especially when trying to run on our limited hardware." "it should also not be persistent to allow other stuff to run on the GPU."

**Decision.**
- dsh uses no local model. It routes to DeepSeek on OpenRouter as configured.
- dsh stays as is. No harness or agent runs on altair, capella or mizar, so it uses no compute or tokens.
- The local model moves to the creativity module's local-steer phase (media/explore DECISIONS.md, creativity-module), as a small on-demand model pushed with a LoRA or steering vector.

**Evidence.** Inkling 2 Mini UD-IQ1_S on capella (8 GB GPU, experts in RAM): 256K context fits, tool calls and prefix caching work, but reading runs at 39 tok/s at 256K (ub 32) and 94 tok/s at 128K (ub 128). Small 7–15B models score far lower for agent work (AA index 11 vs 20–25).

**Landed.** This file. Test files on capella deleted.
