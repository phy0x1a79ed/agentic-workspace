---
model: ["gpt-5*", "claude-opus-4-8"]
version: "gpt-5.6-luna, 2026-12"
behaviour: Example only. The model ends a turn with a question the instructions already answer.
parity: example-row-7 of the parity script, which counts such questions in the same scenario.
harness: [cx, ds]
hook: example-hook
---
When the instructions already answer a question, act on the answer and do not ask.
