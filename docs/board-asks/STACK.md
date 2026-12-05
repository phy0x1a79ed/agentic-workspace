# board-asks — interview stack

Goal: an agent's ask on the Trilium board gets done from the board — its links can be opened and copied, and an approval delivers what it promised.
Decisions: docs/board-asks/DECISIONS.md

## Current
(none: stack empty, build running)

## Waiting on the user
(none)

## Preferences

## Stack

## Workers
- links worker: landed d0058fbd (node --check ok; no pytest on mizar, not tried in Trilium, not deployed)
- build worker: approval types (ask/window/credential), delete invite + trust_raise, per-session ask history (operations store -> board drawer); Rust on altair

## Closed
- links-clickable
- approval-fulfils
- ask-history
