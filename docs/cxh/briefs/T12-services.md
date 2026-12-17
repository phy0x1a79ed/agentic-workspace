# T12. The services around the sessions

You own `core/plugins/telemetry`, `core/plugins/telemetry-node`, `core/crates/awm-kb-transcripts`, the plugin `wake`, the gateway's standby code in `core/crates/awm-gateway` (that part only), and the board's chat notice in `core/plugins/channel` or where you find it.

Apply *T12. Surrounding services* of the plan.

## Decided

- A node's status report gains `harnesses`, the answer of `reflection models`. Refresh it every few minutes. T11 reads it under that name.
- Ask every harness through reflection or the `harness@1` contract. Remove each call that names `harness-cc`.
- A harness that did not answer is unknown, never empty. **WARNING** The transcript sweep deletes files after it archives them. When any harness does not answer `live_session_ids`, delete nothing for that harness. Write this test first.
- Transcript formats: Codex writes a rollout file per thread under `CODEX_HOME/sessions`. The fork keeps its own store, so read it through dsh's `transcript` row or its history route. Archive and search them. Do not delete the originals of Codex or the fork.
- A session's way in is its row's `open`.
- **`wait`.** Code reading suggests that `reflection wait` treats every session as a terminal one, so a background session is never parked. Prove it with a test against `core/plugins/reflection/src/waits.rs`. reflection belongs to the coordinator, so send the failing test and the fix you propose.

## Done when

Tests show the sweep keeps everything when a harness is silent, a Codex and a DeepSeek transcript are searchable, and a node report carries the catalogue and the allowance of each harness. The existing transcript and telemetry tests pass.
