# T11. Models and allowances on the board

You own `awm/services/trilium/awm/trilium/board/` (the New agent popup, the card and the harness headings) and the model check in `core/plugins/operations/src/approver.rs`.

Apply *T11. Board and allowances* of the plan.

## Decided

- The catalogue is `reflection models` on each node: `{harnesses: [{harness, platform, label, models: [Model], allowance: [Allowance], error?}]}`. The types are in `core/crates/awm-harness/src/contract/catalogue.rs`. T12 puts the same answer into each node's status report, and that report is your source. Agree the field name `harnesses` with no other change.
- The order payload is `{platform, model, effort, ...}`. reflection's `order_start` reads it.
- The fixed lists to remove are `MODELS` in `board.js` line 23, the popup at lines 490 to 508, and `AGENT_MODELS` in `approver.rs` line 95.
- `available: false` greys a chip out and shows its `reason`. `named_only: true` gets a small mark. Tony pressing a chip counts as naming the model.
- A card opens its session from `open`: `{kind: "url" | "command", value}`. A command is shown with a copy button.
- The approver runs on alcor and the orders are signed, so match the platform, model and effort exactly against the target node's report. A node whose report has no `harnesses` offers today's four Claude models.
- Test data from the live system: take one real `reflection models` answer in the shape above and write it by hand for Codex and DeepSeek.

## Done when

Screenshots of the popup with three sections, a greyed chip with its reason and the allowance bars, in both themes and at phone width. A test shows that an unlisted model, an effort the model lacks and a model of another harness are each refused.
